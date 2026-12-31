"""Run the x64 Sogou lifecycle regression in a disposable Linux namespace."""
import argparse
import os
from pathlib import Path


def x64_pe(path):
    with path.open("rb") as f:
        if f.read(2) != b"MZ":
            return False
        f.seek(60)
        f.seek(int.from_bytes(f.read(4), "little"))
        return f.read(6) == b"PE\0\0\x64\x86"


def elf64(path):
    with path.open("rb") as f:
        return f.read(5) == b"\x7fELF\x02"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", type=Path, required=True, help="inactive, provisioned test prefix")
    parser.add_argument("--wine-root", type=Path, required=True, help="self-contained Wine installation")
    parser.add_argument("--client", type=Path, required=True, help="Linux test_grpc_candidates executable")
    host = parser.add_mutually_exclusive_group(required=True)
    host.add_argument("--bundle", type=Path, help="unified host or host64 single-ELF Winelib directory")
    host.add_argument("--exe", type=Path, help="standalone x64 Windows host")
    args = parser.parse_args()
    prefix = args.prefix.resolve(strict=True)
    tip = prefix / "drive_c/windows/system32/SogouTSF.ime"
    if (prefix == Path("/") or not (prefix / "system.reg").is_file()
            or not tip.is_file() or not tip.resolve().is_relative_to(prefix) or not x64_pe(tip)):
        parser.error("expected a provisioned x64 Sogou TSF fixture")

    # No host home, display, network, shared /tmp, wineserver socket or writable
    # prefix. Bind only the requested test artifacts, not the working tree.
    command = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
               "--ro-bind", "/usr", "/usr", "--dev", "/dev", "--proc", "/proc",
               "--tmpfs", "/tmp", "--tmpfs", "/home", "--dir", "/home/test",
               "--dir", "/run", "--dir", "/app", "--chdir", "/tmp",
               "--overlay-src", str(prefix), "--tmp-overlay", "/prefix"]
    for path in ("bin", "sbin", "lib", "lib32", "lib64"):
        command += ["--symlink", "usr/" + path, "/" + path]
    for path in ("/etc/ld.so.cache", "/etc/localtime", "/etc/passwd", "/etc/group", "/etc/hosts",
                 "/etc/nsswitch.conf", "/etc/fonts", "/etc/alternatives", "/var/cache/fontconfig"):
        if Path(path).exists():
            command += ["--ro-bind", path, path]
    wine = args.wine_root.resolve(strict=True)
    for tool in ("bin/wine", "bin/wineserver"):
        exe = wine / tool
        if (wine == Path("/") or not exe.is_file() or not os.access(exe, os.X_OK)
                or not exe.resolve().is_relative_to(wine)):
            parser.error("expected self-contained Wine with bin/wine and bin/wineserver")
    # Never mount an arbitrary parent directory as the runtime.
    for name in ("bin", "lib", "share"):
        folder = wine / name
        if not folder.is_dir() or folder.is_symlink():
            parser.error(f"expected a Wine installation with a local {name} directory")
        command += ["--ro-bind", str(folder), "/wine/" + name]
    mounts = {"/app/client": args.client,
              "/app/supervisor.py": Path(__file__).with_name("supervisor.py")}
    if args.bundle:
        for name in ("ime-host", "ime_winelib_x64.dll"):
            mounts["/app/" + name] = args.bundle / name
        wow64 = args.bundle / "ime_winelib_wow64.dll"
        if wow64.exists():
            mounts["/app/ime_winelib_wow64.dll"] = wow64
    else:
        mounts["/app/host.exe"] = args.exe
    for dest, src in mounts.items():
        if not src.is_file():
            parser.error(f"not a regular file: {src}")
        if dest == "/app/host.exe" and not x64_pe(src):
            parser.error(f"not an x64 PE: {src}")
        if dest.endswith(".dll") and not elf64(src):
            parser.error(f"not an ELF64 host payload: {src}")
        if dest in ("/app/client", "/app/ime-host", "/app/ime_winelib_x64.dll", "/app/ime_winelib_wow64.dll") and not os.access(src, os.X_OK):
            parser.error(f"not executable: {src}")
        command += ["--ro-bind", str(src.resolve(strict=True)), dest]
    for key, value in {
        "HOME": "/home/test", "USER": "test", "PATH": "/wine/bin:/usr/bin:/usr/sbin",
        "WINELOADER": "/wine/bin/wine", "WINESERVER": "/wine/bin/wineserver",
        "WINEPREFIX": "/prefix", "WINEARCH": "win64", "WINEDEBUG": "-all",
        "WINEDLLOVERRIDES": "msctf,imm32=b;mscoree,mshtml,winemenubuilder.exe,winedbg.exe=d",
        "GRPC_SERVER_ADDR": "http://127.0.0.1:50051", "IME_TEST_SUPERVISED": "1",
    }.items():
        command += ["--setenv", key, value]
    command += ["--", "/usr/bin/python3", "-I", "-u", "/app/supervisor.py"]
    os.execvp(command[0], command)


if __name__ == "__main__":
    main()
