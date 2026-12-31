#!/usr/bin/python3 -I
"""Offline unit tests for the unified single-ELF launcher and ExecStop helper."""

from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
import os
from pathlib import Path
import struct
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


ime_host = load_script("ime_host_mod", "ime-host")
ime_stop = load_script("ime_host_stop_mod", "ime-host-stop.py")


def write_elf64(path, executable=True):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"\x7fELF\x02\x01\x01" + b"\0" * 57)
    path.chmod(0o755 if executable else 0o644)


def write_pe(path, machine):
    path.parent.mkdir(parents=True, exist_ok=True)
    dos = bytearray(64)
    dos[:2] = b"MZ"
    struct.pack_into("<I", dos, 60, 64)
    pe = b"PE\0\0" + struct.pack("<H", machine)
    path.write_bytes(bytes(dos) + pe)


class ImeHostLauncherTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.prefix = self.root / "prefix"
        (self.prefix / "drive_c/windows/system32").mkdir(parents=True)
        (self.prefix / "drive_c/windows/syswow64").mkdir(parents=True)
        (self.prefix / "dosdevices").mkdir(parents=True)
        os.symlink("../drive_c", self.prefix / "dosdevices/c:")
        (self.prefix / "system.reg").write_text("WINE REGISTRY Version 2\n", encoding="utf-8")
        self.bundle = self.root / "host"
        write_elf64(self.bundle / "ime_winelib_x64.dll")
        write_elf64(self.bundle / "ime_winelib_wow64.dll")
        self.base_env = {"WINEPREFIX": str(self.prefix)}

    def tearDown(self):
        self.tmp.cleanup()

    def test_auto_selects_x64_and_wow64_by_pe_machine(self):
        write_pe(self.prefix / "drive_c/windows/system32/SogouPY.ime", 0x8664)
        write_pe(self.prefix / "drive_c/windows/syswow64/QQPinyin.ime", 0x014C)

        payload, args, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "imm", "--ime-path", r"C:\Windows\System32\sogoupy.ime"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")
        self.assertEqual(args, ["--ime-type", "imm", "--ime-path", r"C:\Windows\System32\sogoupy.ime"])

        payload, args, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type=imm", r"--ime-path=C:\windows\syswow64\QQPinyin.ime"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_wow64.dll")
        self.assertEqual(args, ["--ime-type=imm", r"--ime-path=C:\windows\syswow64\QQPinyin.ime"])

    def test_auto_falls_back_to_syswow64_when_system32_absent(self):
        write_pe(self.prefix / "drive_c/windows/syswow64/QQPinyin.ime", 0x014C)
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-path", r"C:\windows\system32\QQPinyin.ime"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_wow64.dll")

    def test_auto_selects_tsf_by_tip_dll_and_single_registry_clsid(self):
        write_pe(self.prefix / "drive_c/windows/system32/SogouTSF.ime", 0x8664)
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            [
                "--ime-type",
                "tsf",
                "--tip-clsid",
                "{E7EA138E-69F8-11D7-A6EA-00065B844310}",
                "--tip-dll",
                r"C:\windows\system32\SogouTSF.ime",
                "--tsf-ui-less",
            ],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")

        (self.prefix / "system.reg").write_text(
            "WINE REGISTRY Version 2\n\n"
            "[Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{11111111-2222-3333-4444-555555555555}\\\\InProcServer32] 1\n"
            '@="C:\\\\windows\\\\syswow64\\\\sample.dll"\n',
            encoding="utf-8",
        )
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "tsf", "--tip-clsid", "11111111-2222-3333-4444-555555555555"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_wow64.dll")

    def test_auto_selects_tsf_by_tip_name_and_basename_dll(self):
        (self.prefix / "system.reg").write_text(
            "WINE REGISTRY Version 2\n\n"
            "[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{E7EA138E-69F8-11D7-A6EA-00065B844310}\\\\Category] 1\n"
            "[Software\\\\Classes\\\\CLSID\\\\{E7EA138E-69F8-11D7-A6EA-00065B844310}] 1\n"
            '@="\\x641c\\x72d7\\x62fc\\x97f3\\x8f93\\x5165\\x6cd5"\n'
            "[Software\\\\Classes\\\\CLSID\\\\{E7EA138E-69F8-11D7-A6EA-00065B844310}\\\\InProcServer32] 1\n"
            '@=str(2):"%SystemRoot%\\\\system32\\\\SogouTSF.ime"\n'
            "[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{11111111-2222-3333-4444-555555555555}\\\\LanguageProfile\\\\0x00000804\\\\{22222222-3333-4444-5555-666666666666}] 1\n"
            '"Description"="Legacy 32-bit Input"\n'
            "[Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{11111111-2222-3333-4444-555555555555}\\\\InProcServer32] 1\n"
            '@="C:\\\\windows\\\\syswow64\\\\LegacyTip.ime"\n',
            encoding="utf-8",
        )

        # CJK --tip-name from CLSID fallback + REG_EXPAND_SZ -> x64
        payload, args, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "tsf", "--tip-name", "搜狗"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")
        self.assertEqual(args, ["--ime-type", "tsf", "--tip-name", "搜狗"])

        # LanguageProfile description only in WoW64 -> wow64
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "tsf", "--tip-name", "legacy 32-bit"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_wow64.dll")

        # Basename --tip-dll resolves via registry without touching filesystem
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "tsf", "--tip-dll", "SogouTSF.ime"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")

        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "tsf", "--tip-dll", "legacytip.ime"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_wow64.dll")

        # Explicit --arch with basename --tip-dll does not fail PE cross-check
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--arch", "win64", "--ime-type", "tsf", "--tip-dll", "SogouTSF.ime"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")

        # GRPC_TIP_NAME env var works too
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "tsf"],
            dict(self.base_env, GRPC_TIP_NAME="搜狗"),
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")

        # Conflicting --tip-clsid and --tip-name fails closed
        with self.assertRaises(ime_host.LaunchError):
            ime_host.resolve_launch(
                self.bundle,
                [
                    "--ime-type",
                    "tsf",
                    "--tip-clsid",
                    "{E7EA138E-69F8-11D7-A6EA-00065B844310}",
                    "--tip-name",
                    "搜狗",
                ],
                self.base_env,
            )

    def test_dual_registered_tip_name_and_basename_dll_fail_closed(self):
        (self.prefix / "system.reg").write_text(
            "WINE REGISTRY Version 2\n\n"
            "[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}\\\\LanguageProfile\\\\0x00000804\\\\{BBBBBBBB-CCCC-DDDD-EEEE-FFFFFFFFFFFF}] 1\n"
            '"Description"="Dual TIP"\n'
            "[Software\\\\Classes\\\\CLSID\\\\{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}\\\\InProcServer32] 1\n"
            '@="C:\\\\windows\\\\system32\\\\DualTip.ime"\n'
            "[Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}\\\\InProcServer32] 1\n"
            '@="C:\\\\windows\\\\syswow64\\\\DualTip.ime"\n',
            encoding="utf-8",
        )
        with self.assertRaises(ime_host.LaunchError):
            ime_host.resolve_launch(
                self.bundle,
                ["--ime-type", "tsf", "--tip-name", "Dual TIP"],
                self.base_env,
            )
        with self.assertRaises(ime_host.LaunchError):
            ime_host.resolve_launch(
                self.bundle,
                ["--ime-type", "tsf", "--tip-dll", "DualTip.ime"],
                self.base_env,
            )
        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            ["--ime-type", "tsf", "--tip-name", "Dual TIP", "--tsf-wine-compat"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")

    def test_dual_registered_clsid_fails_closed_without_arch_or_compat(self):
        (self.prefix / "system.reg").write_text(
            "WINE REGISTRY Version 2\n\n"
            "[Software\\\\Classes\\\\CLSID\\\\{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}\\\\InProcServer32] 1\n"
            '@="C:\\\\windows\\\\system32\\\\tip64.dll"\n'
            "[Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}\\\\InProcServer32] 1\n"
            '@="C:\\\\windows\\\\syswow64\\\\tip32.dll"\n',
            encoding="utf-8",
        )
        with self.assertRaises(ime_host.LaunchError):
            ime_host.resolve_launch(
                self.bundle,
                ["--ime-type", "tsf", "--tip-clsid", "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}"],
                self.base_env,
            )

        payload, args, _ = ime_host.resolve_launch(
            self.bundle,
            [
                "--arch",
                "wow64",
                "--ime-type",
                "tsf",
                "--tip-clsid",
                "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}",
            ],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_wow64.dll")
        self.assertEqual(
            args,
            ["--ime-type", "tsf", "--tip-clsid", "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}"],
        )

        payload, _, _ = ime_host.resolve_launch(
            self.bundle,
            [
                "--ime-type",
                "tsf",
                "--tip-clsid",
                "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}",
                "--tsf-wine-compat",
            ],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")

    def test_explicit_arch_strips_flag_and_rejects_mismatch(self):
        write_pe(self.prefix / "drive_c/windows/syswow64/QQPinyin.ime", 0x014C)
        with self.assertRaises(ime_host.LaunchError):
            ime_host.resolve_launch(
                self.bundle,
                ["--arch=win64", "--ime-path", r"C:\windows\syswow64\QQPinyin.ime"],
                self.base_env,
            )

        payload, args, _ = ime_host.resolve_launch(
            self.bundle,
            ["--arch", "32", "--check-tsf"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_wow64.dll")
        self.assertEqual(args, ["--check-tsf"])

        # --check-tsf and --help must not fail due to an ambient GRPC_IME_PATH of opposite bitness.
        env_pe32 = dict(self.base_env, GRPC_IME_PATH=r"C:\windows\syswow64\QQPinyin.ime")
        payload, args, _ = ime_host.resolve_launch(
            self.bundle,
            ["--arch", "win64", "--check-tsf"],
            env_pe32,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")
        self.assertEqual(args, ["--check-tsf"])
        payload, args, _ = ime_host.resolve_launch(
            self.bundle,
            ["--arch", "win64", "--help"],
            env_pe32,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")
        self.assertEqual(args, ["--help"])

    def test_single_arch_bundle_rejects_opposite_pe_and_allows_missing_dll_passthrough(self):
        host64 = self.root / "host64"
        write_elf64(host64 / "ime_winelib_x64.dll")
        write_pe(self.prefix / "drive_c/windows/syswow64/QQPinyin.ime", 0x014C)
        with self.assertRaises(ime_host.LaunchError):
            ime_host.resolve_launch(
                host64,
                ["--ime-path", r"C:\windows\syswow64\QQPinyin.ime"],
                self.base_env,
            )

        payload, _, _ = ime_host.resolve_launch(
            host64,
            ["--ime-path", r"C:\windows\system32\Missing.ime"],
            self.base_env,
        )
        self.assertEqual(payload.name, "ime_winelib_x64.dll")

    def test_rejects_mixed_legacy_files_and_derives_wine_libdir(self):
        (self.bundle / "ime_winelib.exe.so").write_bytes(b"legacy")
        with self.assertRaises(ime_host.LaunchError):
            ime_host.resolve_launch(self.bundle, ["--arch", "win64"], self.base_env)
        (self.bundle / "ime_winelib.exe.so").unlink()

        wine = self.root / "wine"
        (wine / "bin").mkdir(parents=True)
        loader = wine / "bin/wine"
        loader.write_text("#!/bin/sh\n", encoding="utf-8")
        loader.chmod(0o755)
        (wine / "lib/wine/x86_64-unix").mkdir(parents=True)
        (wine / "lib/wine/x86_64-unix/ntdll.so").write_bytes(b"")

        env = dict(self.base_env, WINELOADER=str(loader))
        _, _, env_x64 = ime_host.resolve_launch(self.bundle, ["--arch", "win64"], env)
        self.assertEqual(env_x64["WINE_LIBDIR"], str(wine / "lib/wine"))
        self.assertNotIn("LD_LIBRARY_PATH", env_x64)

        _, _, env_wow = ime_host.resolve_launch(
            self.bundle, ["--arch", "wow64"], dict(env, WINEARCH="win64")
        )
        self.assertEqual(env_wow["WINE_LIBDIR"], str(wine / "lib/wine"))
        self.assertEqual(env_wow["LD_LIBRARY_PATH"], str(wine / "lib/wine/x86_64-unix"))
        self.assertEqual(env_wow["WINEARCH"], "wow64")

        # PATH-only Wine discovery when WINELOADER and WINE_LIBDIR are unset.
        path_env = dict(self.base_env, PATH=str(wine / "bin"))
        _, _, env_path_x64 = ime_host.resolve_launch(self.bundle, ["--arch", "win64"], path_env)
        self.assertEqual(env_path_x64["WINE_LIBDIR"], str(wine / "lib/wine"))
        self.assertNotIn("LD_LIBRARY_PATH", env_path_x64)
        _, _, env_path_wow = ime_host.resolve_launch(self.bundle, ["--arch", "wow64"], path_env)
        self.assertEqual(env_path_wow["WINE_LIBDIR"], str(wine / "lib/wine"))
        self.assertEqual(env_path_wow["LD_LIBRARY_PATH"], str(wine / "lib/wine/x86_64-unix"))


class ImeHostStopTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_single_elf_unified_and_single_arch_bundles(self):
        unified = self.root / "host"
        write_elf64(unified / "ime_winelib_x64.dll")
        write_elf64(unified / "ime_winelib_wow64.dll")
        sets = ime_stop.bundle_module_sets(unified)
        self.assertEqual(len(sets), 2)
        names = {next(iter(s.values())).name for s in sets}
        self.assertEqual(names, {"ime_winelib_x64.dll", "ime_winelib_wow64.dll"})

        host64 = self.root / "host64"
        write_elf64(host64 / "ime_winelib_x64.dll")
        sets64 = ime_stop.bundle_module_sets(host64)
        self.assertEqual(len(sets64), 1)
        self.assertEqual(next(iter(sets64[0].values())).name, "ime_winelib_x64.dll")

    def test_rejects_mixed_single_elf_and_legacy_bundle(self):
        mixed = self.root / "mixed"
        write_elf64(mixed / "ime_winelib_x64.dll")
        (mixed / "ime_winelib.exe.so").write_bytes(b"old")
        with self.assertRaises(RuntimeError):
            ime_stop.bundle_module_sets(mixed)

    def test_preserves_legacy_bundle_support(self):
        old64 = self.root / "old64"
        old64.mkdir()
        (old64 / "ime_winelib.exe.so").write_bytes(b"old")
        sets = ime_stop.bundle_module_sets(old64)
        self.assertEqual(len(sets), 1)
        self.assertEqual(next(iter(sets[0].values())).name, "ime_winelib.exe.so")


if __name__ == "__main__":
    unittest.main()
