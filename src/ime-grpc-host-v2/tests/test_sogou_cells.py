"""Offline checks for the archive and import boundaries. No real Wine or network."""

from contextlib import redirect_stdout
from datetime import datetime, timedelta, timezone
import gzip
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch


script = Path(__file__).resolve().parents[1] / 'scripts' / 'sogou-cells.py'
spec = importlib.util.spec_from_file_location('cells', script)
cells = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cells)


def sample(key, version):
    header = bytearray(5440)
    header[:4] = b'@\x15\0\0'
    header[28:28 + len(key) * 2] = key.encode('utf-16le')
    struct.pack_into('<III', header, 284, version, 1, 1)
    table = struct.pack('<I', 413) + b''.join(struct.pack('<HHH', n, 2, 97) for n in range(413))
    group = struct.pack('<7H', 1, 2, 0, 2, 0x8bcd, 2, 1)
    return bytes(header) + table + group


def row(key, version, data):
    date = datetime.fromtimestamp(version, timezone(timedelta(hours=8)))
    md5 = hashlib.md5(data, usedforsecurity=False).hexdigest()
    return (f'patchupdate=0|{key}|{date:%Y-%m-%d %H:%M:%S}|{md5}|'
            f'http://pedict.gtimg.com/gz_files_en/{md5}.scel.gz\r\n').encode()


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.v = 1700000000
        self.data = {k: sample(k, self.v) for k in cells.INDEX}
        self.body = b''.join(row(k, self.v, b) for k, b in self.data.items())
        self.current = self.root / 'current.json'

    def fetch(self, *responses):
        with patch.object(cells, 'get', side_effect=responses), redirect_stdout(io.StringIO()):
            cells.fetch(self.root)

    def test_history_and_no_duplicates(self):
        self.fetch(self.body, *(gzip.compress(b) for b in self.data.values()))
        first = json.loads(self.current.read_bytes())
        self.fetch(self.body)  # No CDN request when both digests are unchanged.
        new = sample('4', self.v + 1)
        self.fetch(row('4', self.v + 1, new) + row('15117', self.v, self.data['15117']), gzip.compress(new))
        second = json.loads(self.current.read_bytes())
        self.assertEqual(cells.load_release(self.root, '4', first['4']), self.data['4'])
        self.assertEqual(cells.load_release(self.root, '4', second['4']), new)
        self.assertEqual(len(list(self.root.glob('*/*.scel'))), 3)
        self.assertEqual(len((self.root / 'checks.jsonl').read_text().splitlines()), 6)
        with self.assertRaisesRegex(cells.Invalid, 'downgrade'):
            self.fetch(self.body)
        self.assertEqual(second, json.loads(self.current.read_bytes()))

    def test_reject_partial_or_untrusted_catalog(self):
        for bad in [self.body.splitlines()[0], self.body * 2, self.body.replace(b'=0|', b'=1|'),
                    self.body.replace(b'gtimg.com', b'gtimg.com.example'),
                    self.body.replace(b'gz_files_en', b'../gz_files_en')]:
            with self.subTest(bad=bad[:18]), self.assertRaises(cells.Invalid):
                self.fetch(bad)
        self.assertFalse(self.current.exists())

    def test_failed_second_download_and_retry(self):
        first = gzip.compress(self.data['4'])
        with self.assertRaisesRegex(cells.Invalid, 'checksum'):
            self.fetch(self.body, first, first)
        self.assertFalse(self.current.exists())
        conflict = row('4', self.v, self.data['4'] + b'changed') + row('15117', self.v, self.data['15117'])
        with self.assertRaisesRegex(cells.Invalid, 'different checksum'):
            self.fetch(conflict)
        self.fetch(self.body, first, gzip.compress(self.data['15117']))
        path = next(self.root.glob('4-*/4.scel'))
        path.write_bytes(self.data['4'] + b'bad')
        with self.assertRaisesRegex(cells.Invalid, 'integrity'):
            self.fetch(self.body)

    def test_invalid_scel_even_with_vendor_digest(self):
        valid = self.data['4']
        for bad in [valid[:-1], self.data['15117'], sample('4', self.v - 1), valid[:5444] + b'\xff' * 30]:
            with self.subTest(size=len(bad)), self.assertRaises((cells.Invalid, struct.error)):
                self.fetch(row('4', self.v, bad) + row('15117', self.v, self.data['15117']), gzip.compress(bad))
        self.assertFalse(self.current.exists())

    def test_lock_conflict(self):
        with cells.exclusive(self.root), self.assertRaises(BlockingIOError):
            self.fetch(self.body)


class ImportTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.prefix = Path(tmp.name).resolve()
        self.home = self.prefix / 'drive_c' / 'profile'
        self.scd = self.home / 'scd'
        self.scd.mkdir(parents=True)
        self.pending = self.prefix / 'drive_c' / '.sogou-cells-pending'
        self.listing = self.home / 'scdlist.ini'
        self.original = '[scdlist]\nversion=2\n[scd0]\nid=123\nname=demo\n'
        self.listing.write_text(self.original, encoding='utf-16')
        self.index = self.home / cells.INDEX['4']
        self.source = self.scd / '4.scel'
        self.calls = []

    def tool(self, tool, action, *args):
        self.calls.append(action)
        if action == '-add':
            (self.scd / '15117.scel').write_bytes((self.pending / '15117.scel').read_bytes())
            self.listing.write_text(self.original + '[scd1]\nid=15117\n', encoding='utf-16')
        self.index.write_bytes(b'\x07\xdf\x32\x01' + b'0' * 64)
        if (self.scd / '15117.scel').exists():
            (self.home / cells.INDEX['15117']).write_bytes(b'CELL' + b'0' * 64)

    def install(self, version=1700000000, computing=False, tool=None):
        keys = cells.INDEX if computing else ('4',)
        desired = {k: sample(k, version) for k in keys}
        meta = {k: cells.inspect_scel(data, k) for k, data in desired.items()}
        with patch.object(cells, 'check_session', return_value=123), \
                patch.object(cells, 'run_tool', side_effect=tool or self.tool), redirect_stdout(io.StringIO()):
            cells.install(self.prefix, self.home, None, meta, desired)

    def test_import_selects_only_requested_ids(self):
        self.install()
        self.install()
        self.assertEqual(self.calls, ['-update'])
        self.assertEqual(self.listing.read_text(encoding='utf-16'), self.original)
        self.install(computing=True)
        self.install(computing=True)
        self.assertEqual(self.calls, ['-update', '-add', '-update'])
        self.assertEqual(set(cells.subscriptions(self.listing)), {'123', '15117'})
        self.install(1700000001, True)
        with self.assertRaisesRegex(cells.Invalid, 'rollback'):
            self.install()
        self.assertFalse(self.pending.exists())

    def test_unmanaged_source_and_symlink(self):
        self.source.write_bytes(b'custom')
        with self.assertRaisesRegex(cells.Invalid, 'unmanaged'):
            self.install()
        self.assertEqual(self.source.read_bytes(), b'custom')
        self.source.unlink()
        self.source.symlink_to(self.listing)
        with self.assertRaisesRegex(cells.Invalid, 'link'):
            self.install()
        self.assertFalse(self.calls)

    def test_prestaged_new_scel_cannot_skip_activation(self):
        self.install()
        self.source.write_bytes(sample('4', 1700000001))
        self.install(1700000001)
        self.assertEqual(self.calls, ['-update', '-update'])

    def test_failed_native_rebuild_blocks_retry(self):
        self.install()
        before = self.source.read_bytes()
        with self.assertRaises(OSError):
            self.install(1700000001, tool=OSError('lab failure'))
        self.assertEqual((self.pending / 'before' / '4.scel').read_bytes(), before)
        self.assertEqual((self.pending / 'before' / self.index.name).read_bytes(), self.index.read_bytes())
        with self.assertRaisesRegex(cells.Invalid, 'interrupted'):
            self.install(1700000001)

    def test_exit_zero_without_index_is_not_success(self):
        with self.assertRaisesRegex(cells.Invalid, 'missing compiled index'):
            self.install(tool=lambda *_: None)
        self.assertTrue(self.pending.exists())
        self.assertFalse((self.prefix / '.sogou-cells.json').exists())

    def test_prepare_failure_leaves_no_blocker(self):
        with patch.object(cells, 'atomic', side_effect=OSError('full disk')), self.assertRaises(OSError):
            self.install()
        self.assertFalse(self.pending.exists())
        self.assertFalse(self.source.exists())
        self.install()

    def test_concurrent_creation_during_preparation(self):
        write = cells.atomic

        def concurrent_write(path, *args):
            write(path, *args)
            if path.name == 'ready':
                self.source.write_bytes(b'custom')

        with patch.object(cells, 'atomic', side_effect=concurrent_write), \
                self.assertRaisesRegex(cells.Invalid, 'concurrent'):
            self.install()
        self.assertEqual(self.source.read_bytes(), b'custom')
        self.assertFalse(self.calls)

    def test_lost_server_between_add_and_update(self):
        def replace_server(*args):
            self.tool(*args)
            cells.check_session.return_value = 456

        with self.assertRaisesRegex(cells.Invalid, 'session changed'):
            self.install(computing=True, tool=replace_server)
        self.assertEqual(self.calls, ['-add'])
        self.assertTrue(self.pending.exists())

    def test_networked_import_refused(self):
        with patch.object(cells.socket, 'if_nameindex', return_value=[(1, 'lo'), (2, 'eth0')]), \
                self.assertRaisesRegex(cells.Invalid, 'loopback'):
            cells.check_session(self.prefix)


if __name__ == '__main__':
    unittest.main()
