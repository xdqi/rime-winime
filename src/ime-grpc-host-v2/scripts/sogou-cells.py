#!/usr/bin/python3 -I
"""Archive public Sogou SCEL releases or import them into a disconnected live prefix."""

import argparse
import configparser
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
import errno
import fcntl
import gzip
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import pwd
import re
import shutil
import socket
import stat
import struct
import subprocess
import sys
import tempfile


VERSION = "16.11.0.6387"
TOOL_SHA256 = "220f278258f8ee0ed416e052e993665098d89f28652f3567224f5abdf399d7ff"
INDEX = {"4": "sgim_hot_ext.bin", "15117": "sgim_gd_cell.bin"}
LIMIT = 8 * 1024 * 1024
CATALOG = (
    "/dict/upt_cell_dict6.5.php?id=|4|15117&scdv=|0|0"
    f"&appversion={VERSION}&d=0&wizard=1&cs=1&patchup=1"
)
CDN = "pedict.gtimg.com"


class Invalid(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise Invalid(reason)


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encode(value):
    return (json.dumps(value, sort_keys=True) + "\n").encode()


def read(path, limit=LIMIT):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as file:
        require(stat.S_ISREG(os.fstat(fd).st_mode), "expected a regular file")
        data = file.read(limit + 1)
        require(len(data) <= limit, "oversized file")
        return data


def atomic(path, data, mode=0o600):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as file:
        temp = Path(file.name)
        try:
            file.write(data)
            file.flush()
            os.fchmod(file.fileno(), mode)
            os.fsync(file.fileno())
            temp.replace(path)
        finally:
            temp.unlink(missing_ok=True)


@contextmanager
def exclusive(directory):
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def inspect_scel(data, key):
    """Validate both the fixed header and the declared variable-length record region."""
    require(5444 <= len(data) <= LIMIT and data[:4] == b'@\x15\0\0', "invalid SCEL header")
    require(data[28:92].decode('utf-16le').rstrip('\0') == key, "wrong dictionary ID")
    version, groups, records = struct.unpack_from('<III', data, 284)
    require(version and 0 < groups <= records <= 200_000, "invalid record counts")
    cursor = io.BytesIO(data)
    cursor.seek(5440)

    def word():
        return struct.unpack('<H', cursor.read(2))[0]

    def text(limit):
        size = word()
        require(0 < size <= limit and size % 2 == 0, "invalid text size")
        value = cursor.read(size)
        require(len(value) == size, "truncated text")
        return value.decode('utf-16le')

    count = word()
    require(count in (413, 439) and word() == 0, "unexpected pinyin table")
    for i in range(count):
        require(word() == i, "invalid pinyin index")
        text(32)
    total = 0
    for _ in range(groups):
        n, size = word(), word()
        require(0 < n < 4096 and 0 < size < 1024 and size % 2 == 0, "invalid word group")
        for _ in range(size // 2):
            require(word() < 439, "unknown syllable")
        total += n
        require(total <= records, "too many records")
        for _ in range(n):
            text(1024)
            extra = word()
            require(2 <= extra <= 128 and len(cursor.read(extra)) == extra, "invalid extension")
    # ID 4 also carries a vendor trailer, not more word groups.
    require(total == records, "incorrect record count")
    return {"id": key, "version": version, "records": records, "bytes": len(data), "sha256": sha(data)}


def get(host, path, limit):
    # No redirects, cookies, proxy credentials, user-specific version or device fields.
    connection = http.client.HTTPSConnection(host, timeout=10)
    try:
        connection.request('GET', path)
        response = connection.getresponse()
        require(response.status == 200, f"HTTPS request failed ({response.status})")
        body = response.read(limit + 1)
        require(0 < len(body) <= limit, "invalid response size")
        return body
    finally:
        connection.close()


def catalog(raw):
    result = {}
    for line in raw.decode('ascii').splitlines():
        kind, key, date, md5, url = line.strip().split('|')
        require(kind == 'patchupdate=0' and key in INDEX and key not in result, "unexpected release")
        require(re.fullmatch('[0-9a-f]{32}', md5), "missing release checksum")
        match = re.fullmatch(
            r'https?://pedict\.gtimg\.com(/gz_files_(?:en|6\.5)/[0-9a-f]{32}\.scel\.gz'
            r'(?:\?v=[A-Za-z0-9._%-]*&h=[A-Za-z0-9._%-]*)?)', url)
        require(match, "unexpected download location")
        stamp = datetime.strptime(date, '%Y-%m-%d %H:%M:%S')
        version = int(stamp.replace(tzinfo=timezone(timedelta(hours=8))).timestamp())
        result[key] = version, md5, match[1]
    require(result.keys() == INDEX.keys(), "incomplete release list")
    return result


def release_dir(root, info):
    key, version, digest = info['id'], info['version'], info['sha256']
    require(key in INDEX and type(version) is int and 0 < version < 2**32
            and re.fullmatch('[0-9a-f]{64}', digest), "invalid archive reference")
    path = root / f'{key}-{version}-{digest}'
    require(not path.is_symlink(), "unexpected release link")
    return path


def load_release(root, key, info):
    directory = release_dir(root, info)
    require(json.loads(read(directory / 'metadata.json', 4096)) == info, "inconsistent metadata")
    data = read(directory / f'{key}.scel')
    actual = inspect_scel(data, key)
    require(all(info[field] == value for field, value in actual.items()), "archive integrity failure")
    return data


def archive(root, key, entry, previous):
    version, md5, path = entry
    # A partial fetch may already have archived a release not yet in current.json.
    for path in root.glob(f'{key}-{version}-*'):
        require(not path.is_symlink(), "unexpected release link")
        saved = json.loads(read(path / 'metadata.json', 4096))
        require(release_dir(root, saved) == path and saved['md5'] == md5,
                "same version with different checksum")
    if previous:
        require(version >= previous['version'], "catalog downgrade")
        if version == previous['version']:
            require(md5 == previous['md5'], "same version with different checksum")
            load_release(root, key, previous)
            return previous
    compressed = get(CDN, path, LIMIT)
    with gzip.GzipFile(fileobj=io.BytesIO(compressed)) as stream:
        data = stream.read(LIMIT + 1)
    require(len(data) <= LIMIT and hashlib.md5(data, usedforsecurity=False).hexdigest() == md5,
            "vendor checksum mismatch")
    info = inspect_scel(data, key)
    require(info['version'] == version, "release date differs from SCEL header")
    directory = release_dir(root, info)
    if directory.exists():
        # A previous attempt may have finished this ID but failed before publishing the pair.
        saved = json.loads(read(directory / 'metadata.json', 4096))
        require(load_release(root, key, saved) == data and saved['md5'] == md5, "archive collision")
        return saved
    info.update(md5=md5, retrieved=now())
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        staging = Path(tmp) / 'release'
        staging.mkdir(mode=0o750)
        atomic(staging / f'{key}.scel', data, 0o640)
        atomic(staging / 'metadata.json', encode(info), 0o640)
        staging.rename(directory)
    return info


def fetch(root):
    root.mkdir(mode=0o750, parents=True, exist_ok=True)
    with exclusive(root):
        current = root / 'current.json'
        previous = json.loads(read(current, 8192)) if current.exists() else {}
        entries = catalog(get('config.pinyin.sogou.com', CATALOG, 8192))
        releases = {}
        for key in INDEX:
            info = archive(root, key, entries[key], previous.get(key))
            releases[key] = info
            status = 'unchanged' if info == previous.get(key) else 'verified'
            with (root / 'checks.jsonl').open('ab') as log:
                log.write(encode(dict(checked=now(), status=status, **info)))
            print(f"ID {key}: {status}, version {info['version']}, {info['records']} records")
        if releases != previous:
            atomic(current, encode(releases), 0o640)


def check_session(prefix):
    # Wine Staging 12.0-rc3 uses the prefix device and inode under the UID's /tmp.
    # A socket alone is not evidence of a live server after an unclean shutdown.
    require({name for _, name in socket.if_nameindex()} == {'lo'}, "expected loopback-only networking")
    uid = os.getuid()
    info = prefix.stat()
    require(uid != 0 and info.st_uid == uid and (prefix / 'system.reg').is_file()
            and (prefix / 'user.reg').is_file(), "expected a provisioned prefix owned by this user")
    server = Path(f'/tmp/.wine-{uid}/server-{info.st_dev:x}-{info.st_ino:x}')
    sock = server / 'socket'
    require(sock.is_socket() and sock.stat().st_uid == uid, "live prefix socket not visible; check PrivateTmp")
    with (server / 'lock').open('rb') as lock:
        try:
            os.lockf(lock.fileno(), os.F_TEST, 1)
        except OSError as exc:
            if exc.errno in (errno.EACCES, errno.EAGAIN):
                return sock.stat().st_ino
            raise
    raise Invalid('wineserver lock is not held')


def subscriptions(path):
    if not path.exists():
        return {}
    parser = configparser.ConfigParser(interpolation=None)
    parser.read_string(read(path, 1024 * 1024).decode('utf-16'))
    require(parser.get('scdlist', 'version') == '2', "unexpected subscription format")
    entries = {}
    for section in parser.sections():
        if section == 'scdlist':
            continue
        fields = dict(parser[section])
        key = fields.get('id')
        require(key and key not in entries, "ambiguous subscriptions")
        entries[key] = fields
    return entries


def index_state(path, key):
    if not path.exists():
        return None
    data = read(path, 64 * 1024 * 1024)
    require(len(data) >= 64 and data[:4] == (b'CELL' if key == '15117' else b'\x07\xdf\x32\x01'),
            "unexpected compiled index")
    return sha(data)


def run_tool(tool, *args):
    subprocess.run(['/opt/wine-staging/bin/wine', str(tool), '--appid=scdreg', *args],
                   stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                   cwd='/', timeout=25, check=True)


def install(prefix, home, tool, releases, desired):
    scd = home / 'scd'
    listing = home / 'scdlist.ini'
    pending = prefix / 'drive_c' / '.sogou-cells-pending'
    receipt = prefix / '.sogou-cells.json'
    require(not pending.exists(), "interrupted import: inspect .sogou-cells-pending before retrying")
    for path in (home, scd, listing, receipt, pending):
        require(path.resolve() == path, "unexpected profile link")
    require(home.is_dir(), "initialize this user's Sogou TSF profile first")
    old = subscriptions(listing)
    previous = json.loads(read(receipt, 8192)) if receipt.exists() else {}
    sources = {key: scd / f'{key}.scel' for key in desired}
    indexes = {key: home / INDEX[key] for key in desired}
    server = check_session(prefix)
    changed = []
    original = {}
    for key, source in sources.items():
        require(not source.is_symlink() and not indexes[key].is_symlink(), "unexpected dictionary link")
        current = original[key] = read(source) if source.exists() else None
        last = previous.get(key)
        if current is not None and current != desired[key]:
            require(last and last['sha256'] == sha(current), f"ID {key}: unmanaged dictionary; refusing overwrite")
        if last:
            require(releases[key]['version'] > last['version'] or (
                releases[key]['version'] == last['version'] and releases[key]['sha256'] == last['sha256']),
                f"ID {key}: refusing rollback or conflicting release")
        if (not last or current != desired[key] or last['sha256'] != releases[key]['sha256']
                or last['index'] != index_state(indexes[key], key)):
            changed.append(key)
    register = '15117' in desired and '15117' not in old
    if not changed and not register:
        print('Selected releases already imported; not launching Wine')
        return

    # Do not roll back live mappings by copying old indexes over them. Leave a private
    # recovery snapshot and block later imports if the native operation fails or dies.
    def same_session():
        require(server == check_session(prefix), "Wine session changed during import")

    def unchanged(key):
        path = sources[key]
        require(not path.is_symlink() and (read(path) if path.exists() else None) == original[key],
                f"ID {key}: concurrent dictionary change")

    saved = [listing, *sources.values(), *indexes.values()]
    with tempfile.TemporaryDirectory(dir=pending.parent) as tmp:
        stage = Path(tmp) / 'import'
        backup = stage / 'before'
        backup.mkdir(parents=True, mode=0o700)
        for path in saved:
            if path.exists():
                atomic(backup / path.name, read(path, 64 * 1024 * 1024))
        for key, source in sources.items():
            copy = backup / source.name
            require((read(copy) if copy.exists() else None) == original[key], "source changed during backup")
            if key in changed or (register and key == '15117'):
                atomic(stage / source.name, desired[key])
            unchanged(key)
        require(subscriptions(listing) == old, "subscriptions changed during backup")
        atomic(stage / 'ready', encode([str(p.relative_to(home)) for p in saved]))
        same_session()
        stage.rename(pending)
    backup = pending / 'before'
    scd.mkdir(mode=0o700, exist_ok=True)
    for key in changed:
        if key == '15117' and register:
            continue
        unchanged(key)
        staged = pending / sources[key].name
        if original[key] is None:
            # Do not clobber a file created since the initial check.
            os.link(staged, sources[key])
            staged.unlink()
        else:
            staged.replace(sources[key])
    if register:
        unchanged('15117')
        require(subscriptions(listing) == old, "subscriptions changed before registration")
        same_session()
        run_tool(tool, '-add', r'C:\.sogou-cells-pending\15117.scel', '-s')
    same_session()
    run_tool(tool, '-update')
    same_session()
    expected = set(old) | ({'15117'} if register else set())
    after = subscriptions(listing)
    require(set(after) == expected and all(after[k] == v for k, v in old.items()), "subscription mismatch")
    for key, source in sources.items():
        require(read(source) == desired[key], f"ID {key}: staged file changed")
        digest = index_state(indexes[key], key)
        require(digest, f"ID {key}: missing compiled index")
        if key in changed and (backup / INDEX[key]).exists():
            require(indexes[key].stat().st_mtime_ns >= (pending / 'ready').stat().st_mtime_ns,
                    f"ID {key}: stale compiled index")
        previous[key] = dict(version=releases[key]['version'], sha256=sha(desired[key]), index=digest)
    atomic(receipt, encode(previous))
    shutil.rmtree(pending)
    print('Native import verified for IDs ' + ', '.join(desired))


def apply(root, tool, computing):
    raw = os.environ.get('WINEPREFIX', '')
    require(Path(raw).is_absolute(), 'set an absolute WINEPREFIX')
    prefix = Path(raw).resolve(strict=True)
    tool = tool.resolve(strict=True)
    require(tool.name == 'SGTool.exe' and prefix not in tool.parents
            and sha(read(tool, 32 * 1024 * 1024)) == TOOL_SHA256, "expected the external 16.11.0.6387 SGTool")
    user = pwd.getpwuid(os.getuid()).pw_name
    home = prefix / 'drive_c' / 'users' / user / 'AppData' / 'LocalLow' / 'SogouPY'
    version = prefix / 'drive_c' / 'Program Files (x86)' / 'SogouInput' / VERSION
    require(version.is_dir() and not (version / 'SGTool.exe').exists(), "expected the slim 16.11 runtime")
    with exclusive(prefix):
        check_session(prefix)
        releases = json.loads(read(root / 'current.json', 8192))
        keys = INDEX if computing else ['4']
        desired = {k: load_release(root, k, releases[k]) for k in keys}
        install(prefix, home, tool, releases, desired)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='action', required=True)
    download = commands.add_parser('fetch', help='check and archive both full releases')
    download.add_argument('archive', type=Path)
    importer = commands.add_parser('apply', help='import ID 4 in the running offline Wine session')
    importer.add_argument('archive', type=Path)
    importer.add_argument('tool', type=Path, help='external SGTool.exe from the settings package')
    importer.add_argument('--computing', action='store_true', help='also subscribe to and import 15117')
    args = parser.parse_args()
    if args.action == 'fetch':
        os.umask(0o027)
        fetch(args.archive)
    else:
        os.umask(0o077)
        apply(args.archive, args.tool, args.computing)


if __name__ == '__main__':
    try:
        main()
    except Invalid as exc:
        sys.exit(f'sogou-cells: {exc}')
    except (OSError, ValueError, EOFError, KeyError, TypeError, struct.error, http.client.HTTPException,
            configparser.Error, subprocess.SubprocessError) as exc:
        # Never print native output, configuration contents or signed CDN query strings.
        sys.exit(f'sogou-cells: {type(exc).__name__}')
