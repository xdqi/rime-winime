#!/usr/bin/python3 -I
"""Offline unit tests for the single-ELF ExecStop helper."""

from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True

SCRIPTS = Path(__file__).resolve().parent.parent / "scripts"


def load_script(name, filename):
    path = SCRIPTS / filename
    loader = SourceFileLoader(name, str(path))
    spec = spec_from_loader(name, loader)
    mod = module_from_spec(spec)
    loader.exec_module(mod)
    return mod


ime_stop = load_script("ime_host_stop_mod", "ime-host-stop.py")


def write_elf64(path, executable=True):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"\x7fELF\x02\x01\x01" + b"\0" * 57)
    path.chmod(0o755 if executable else 0o644)


class ImeHostStopTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def bundle(self, name="bundle"):
        path = self.root / name
        path.mkdir()
        return path

    def test_accepts_each_single_elf_payload_and_returns_its_inode(self):
        for name in ("ime_winelib.dll", "ime_winelib_x64.dll", "ime_winelib_wow64.dll"):
            with self.subTest(name=name):
                bundle = self.bundle(name)
                payload = bundle / name
                write_elf64(payload)
                self.assertEqual(ime_stop.bundle_module_sets(bundle), [{payload.stat().st_ino: payload}])

    def test_follows_payload_symlink_to_a_regular_file(self):
        bundle = self.bundle()
        target = self.root / "real.dll"
        write_elf64(target)
        (bundle / "ime_winelib.dll").symlink_to(target)
        sets = ime_stop.bundle_module_sets(bundle)
        self.assertEqual(sets, [{target.stat().st_ino: bundle / "ime_winelib.dll"}])

    def test_rejects_non_regular_payload(self):
        bundle = self.bundle()
        (bundle / "ime_winelib.dll").mkdir()
        with self.assertRaisesRegex(RuntimeError, "invalid single-ELF module"):
            ime_stop.bundle_module_sets(bundle)

    def test_rejects_multiple_payloads(self):
        pairs = (
            ("ime_winelib_x64.dll", "ime_winelib_wow64.dll"),
            ("ime_winelib.dll", "ime_winelib_x64.dll"),
            ("ime_winelib.dll", "ime_winelib_wow64.dll"),
        )
        for names in pairs:
            with self.subTest(names=names):
                bundle = self.bundle("-".join(names))
                for name in names:
                    write_elf64(bundle / name)
                with self.assertRaisesRegex(RuntimeError, "multiple host payloads"):
                    ime_stop.bundle_module_sets(bundle)

    def test_rejects_missing_or_empty_bundle(self):
        with self.assertRaisesRegex(RuntimeError, "expected a single-ELF host module"):
            ime_stop.bundle_module_sets(self.bundle())
        with self.assertRaises(RuntimeError):
            ime_stop.bundle_module_sets(self.root / "missing")

    def test_rejects_legacy_bundles(self):
        legacy_names = (
            "ime_winelib.exe.so",
            "ime_winelib.exe",
            "x86_64-unix/winelib_bridge.so",
            "i386-windows/winelib_bridge.dll",
            "i386-windows/ime_winelib.exe",
            "ime_companion.dll",
            ".winelib-files",
        )
        for name in legacy_names:
            for with_payload in (False, True):
                with self.subTest(name=name, with_payload=with_payload):
                    bundle = self.bundle(f"{name.replace('/', '_')}-{with_payload}")
                    legacy = bundle / name
                    legacy.parent.mkdir(parents=True, exist_ok=True)
                    legacy.write_bytes(b"legacy")
                    if with_payload:
                        write_elf64(bundle / "ime_winelib.dll")
                        with self.assertRaisesRegex(RuntimeError, "mixed single-ELF and legacy"):
                            ime_stop.bundle_module_sets(bundle)
                    else:
                        with self.assertRaisesRegex(RuntimeError, "legacy non-single-ELF"):
                            ime_stop.bundle_module_sets(bundle)

    def test_rejects_dangling_legacy_symlink(self):
        bundle = self.bundle()
        (bundle / "ime_companion.dll").symlink_to(self.root / "nowhere")
        with self.assertRaisesRegex(RuntimeError, "legacy non-single-ELF"):
            ime_stop.bundle_module_sets(bundle)

    def test_rejects_dangling_payload_symlink(self):
        bundle = self.bundle()
        (bundle / "ime_winelib.dll").symlink_to(self.root / "nowhere")
        with self.assertRaisesRegex(RuntimeError, "invalid single-ELF module"):
            ime_stop.bundle_module_sets(bundle)


if __name__ == "__main__":
    unittest.main()
