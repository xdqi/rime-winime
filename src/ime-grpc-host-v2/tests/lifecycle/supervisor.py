"""Private side of run.py. All host and client processes live in this PID namespace."""
import os
from pathlib import Path
import select
import signal
import socket
import subprocess as sp
import time


ADDRESS = ("127.0.0.1", 50051)
EXE = Path("/app/host.exe").is_file()
IMAGES = ["/app/host.exe"] if EXE else [os.environ.get("HOST_IMAGE", "/app/ime_winelib.dll")]


def prepare():
    if (os.environ.get("WINEPREFIX") != "/prefix" or os.getenv("DISPLAY") or os.getenv("WAYLAND_DISPLAY")
            or sp.check_output(["findmnt", "-nro", "FSTYPE", "-T", "/prefix"]).strip() != b"overlay"
            or [name for _, name in socket.if_nameindex()] != ["lo"]):
        raise RuntimeError("use run.py with a private prefix overlay and loopback")
    for family in ("-4", "-6"):
        if sp.check_output(["ip", family, "route", "show"]).strip():
            raise RuntimeError("unexpected external route")
    Path("/run/ime").mkdir(mode=0o700)
    Path("/tmp/locale").mkdir()
    sp.run(["localedef", "--no-archive", "-i", "zh_CN", "-f", "UTF-8", "/tmp/locale/zh_CN.UTF-8"], check=True)
    os.environ.update(XDG_RUNTIME_DIR="/run/ime", LANG="zh_CN.UTF-8", LOCPATH="/tmp/locale")
    sp.run(["/wine/bin/wine", "--version"], check=True)


def listening():
    with socket.socket() as s:
        s.settimeout(0.2)
        return s.connect_ex(ADDRESS) == 0


def mapped(proc):
    try:
        maps = (proc / "maps").read_text(errors="replace")
    except FileNotFoundError:
        return False
    return all(image in maps for image in IMAGES)


class Host:
    def __init__(self):
        if listening():
            raise RuntimeError("test port in use")
        cmd = ["/wine/bin/wine", "/app/host.exe"] if EXE else ["/app/ime-host"]
        self.launcher = sp.Popen(cmd + ["--bind", "%s:%d" % ADDRESS, "--ime-type", "tsf",
                                       "--tip-clsid", "{E7EA138E-69F8-11D7-A6EA-00065B844310}",
                                       "--tip-dll", r"C:\windows\system32\SogouTSF.ime", "--tsf-ui-less"],
                                 stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL)
        deadline = time.monotonic() + 20
        while not listening():
            if self.launcher.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError(f"test host failed to start: {self.launcher.poll()}")
            time.sleep(0.02)
        # Wine can launch the real owner in a different process.
        self.proc, = [p for p in Path("/proc").glob("[0-9]*") if mapped(p)]
        self.pidfd = os.pidfd_open(int(self.proc.name))
        print("test owner", self.proc.name)

    def check_tip(self):
        maps = (self.proc / "maps").read_text(errors="replace").lower()
        if "/prefix/drive_c/windows/system32/sogoutsf.ime" not in maps:
            raise RuntimeError("expected the fixture's Sogou TSF module")

    def stop(self):
        if self.launcher.poll() is not None or not mapped(self.proc):
            raise RuntimeError("expected a live test owner")
        signal.pidfd_send_signal(self.pidfd, signal.SIGTERM)
        if not select.select([self.pidfd], [], [], 8)[0]:
            raise RuntimeError("owner did not exit")
        os.close(self.pidfd)
        status = self.launcher.wait(timeout=5)
        print("launcher exit", status)
        expected = (-15 if self.launcher.pid == int(self.proc.name) else 1) if EXE else 0
        if status != expected or listening():
            raise RuntimeError("unexpected host exit or listener still open")

    def sample(self, count):
        memfds = 0
        for fd in (self.proc / "fd").iterdir():
            try:
                memfds += os.readlink(fd).startswith("/memfd:")
            except FileNotFoundError:
                pass
        lines = (self.proc / "smaps_rollup").read_text().splitlines()
        dirty = next(int(line.split()[1]) for line in lines if line.startswith("Private_Dirty:"))
        print(count, "empty sessions:", memfds, "memfds,", dirty, "KiB private dirty")
        return memfds, dirty


def main():
    # On failure, exiting this private namespace also reaps any test helpers.
    signal.alarm(180)
    prepare()
    host = Host()
    client = sp.Popen(["/app/client", "--ignored", "--exact", "lifecycle::restart_and_empty_turnover",
                       "--nocapture"], text=True, stdin=sp.PIPE, stdout=sp.PIPE)
    for stage in ("restart", "composing", "200", "600", "1000"):
        for line in client.stdout:
            if line.startswith("checkpoint "):
                break
        else:
            raise RuntimeError(f"missing checkpoint {stage}")
        if line.strip() != "checkpoint " + stage:
            raise RuntimeError(f"unexpected checkpoint: {line}")
        if stage in ("restart", "composing"):
            host.check_tip()
        if stage == "restart":
            host.stop()
            host = Host()
        elif stage == "200":
            baseline = host.sample(stage)
        elif stage in ("600", "1000"):
            memfds, dirty = host.sample(stage)
            # Detect the historical +1 memfd and ~1 MiB per empty activation.
            # These wide guard bands are not a general leak or input workload test.
            if memfds - baseline[0] >= 32 or dirty - baseline[1] >= 64 * 1024:
                raise RuntimeError("empty-session resource regression")
        print(stage, file=client.stdin, flush=True)
    output, _ = client.communicate(timeout=10)
    if client.returncode or "1 passed; 0 failed" not in output:
        raise RuntimeError(f"lifecycle test failed: {output}")
    host.stop()
    sp.run(["/wine/bin/wineserver", "-w"], check=True, timeout=15)
    print("lifecycle: PASS")


if __name__ == "__main__":
    main()
