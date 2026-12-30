#!/usr/bin/python3 -I
"""Synchronous ExecStop for one Winelib host in a dedicated systemd unit."""

import argparse
from contextlib import ExitStack
import os
from pathlib import Path
import select
import signal
import sys


def service_group(proc):
    for line in (proc / 'cgroup').read_text().splitlines():
        if line.startswith('0::/'):
            return line[3:]
    raise RuntimeError('cgroup v2 is required')


def mapped(proc, required):
    # On btrfs the maps device can differ from stat(). Resolve each candidate
    # in the owner's mount namespace, then compare both stat identities.
    remaining = required.copy()
    with (proc / 'maps').open('rb') as maps:
        for line in maps:
            fields = line.rstrip(b'\n').split(None, 5)
            if len(fields) != 6 or not fields[5].startswith(b'/'):
                continue
            inode = int(fields[4])
            if inode not in remaining:
                continue
            path = proc / 'root' / os.fsdecode(fields[5].lstrip(b'/'))
            if path.samefile(remaining[inode]):
                del remaining[inode]
                if not remaining:
                    return True
    return False


def find_owner(group, bundle, prefix, stack):
    if not group.startswith('/') or '..' in Path(group).parts or not group.endswith('.service'):
        raise RuntimeError('expected a dedicated system service cgroup')
    procs = Path('/sys/fs/cgroup') / group.lstrip('/') / 'cgroup.procs'
    # Fail closed on ambiguous bundles. The direct native launcher is a
    # script, not a mapped object. Its ELF module identifies the Wine owner.
    native = bundle / 'ime_winelib.exe.so'
    mixed = bundle / 'x86_64-unix/winelib_bridge.so'
    legacy = bundle / 'ime_companion.dll'
    if mixed.is_file():
        if native.exists() or legacy.exists():
            raise RuntimeError('mixed Winelib bundle')
        paths = (mixed, bundle / 'i386-windows/winelib_bridge.dll', bundle / 'i386-windows/ime_winelib.exe')
    elif legacy.is_file():
        paths = (native, legacy)
    else:
        paths = (native,)
    modules = {path.stat().st_ino: path for path in paths}
    if len(modules) != len(paths) or not os.path.isabs(prefix):
        raise RuntimeError('expected distinct host modules and an absolute WINEPREFIX')
    owners = []
    for pid in sorted(set(map(int, procs.read_text().split()))):
        proc = Path('/proc') / str(pid)
        try:
            # A recycled PID cannot redirect a later signal to a different process.
            fd = os.pidfd_open(pid)
            stack.callback(os.close, fd)
            if proc.stat().st_uid != os.geteuid() or service_group(proc) != group:
                continue
            if not mapped(proc, modules):
                continue
            if b'WINEPREFIX=' + os.fsencode(prefix) not in (proc / 'environ').read_bytes().split(b'\0'):
                raise RuntimeError('host prefix differs from service configuration')
            owners.append((pid, fd))
        except (FileNotFoundError, ProcessLookupError):
            continue  # A short-lived Wine process exited during enumeration.
    if len(owners) != 1:
        raise RuntimeError(f'expected one Winelib owner, found {len(owners)}')
    return owners[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('bundle', type=Path)
    parser.add_argument('--check', metavar='CONTROL_GROUP', help='inspect only; never signal')
    args = parser.parse_args()
    group = args.check if args.check is not None else service_group(Path('/proc/self'))
    with ExitStack() as stack:
        pid, fd = find_owner(group, args.bundle, os.environ.get('WINEPREFIX', ''), stack)
        print(f'ime-host-stop: owner pid={pid}', flush=True)
        if args.check is not None:
            return
        signal.pidfd_send_signal(fd, signal.SIGTERM)
        # Keep ExecStop active until exit. TimeoutStopSec bounds this wait; systemd
        # can then clean up any remaining Wine helpers with KillMode=control-group.
        poller = select.poll()
        poller.register(fd, select.POLLIN)
        poller.poll()
        print('ime-host-stop: owner exited', flush=True)


if __name__ == '__main__':
    try:
        main()
    except (OSError, RuntimeError) as exc:
        print(f'ime-host-stop: {exc}', flush=True)
        sys.exit(1)
