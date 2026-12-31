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


def mapped(proc, candidate_sets):
    # On btrfs the maps device can differ from stat(). Resolve each candidate
    # in the owner's mount namespace, then compare both stat identities.
    remaining = [modules.copy() for modules in candidate_sets]
    with (proc / 'maps').open('rb') as maps:
        for line in maps:
            fields = line.rstrip(b'\n').split(None, 5)
            if len(fields) != 6 or not fields[5].startswith(b'/'):
                continue
            inode = int(fields[4])
            path = None
            for req in remaining:
                if inode not in req:
                    continue
                if path is None:
                    path = proc / 'root' / os.fsdecode(fields[5].lstrip(b'/'))
                if path.samefile(req[inode]):
                    del req[inode]
                    if not req:
                        return True
    return False


PAYLOADS = ('ime_winelib.dll', 'ime_winelib_x64.dll', 'ime_winelib_wow64.dll')
LEGACY = (
    'ime_winelib.exe.so',
    'ime_winelib.exe',
    'x86_64-unix/winelib_bridge.so',
    'i386-windows/winelib_bridge.dll',
    'i386-windows/ime_winelib.exe',
    'ime_companion.dll',
    '.winelib-files',
)


def bundle_module_sets(bundle):
    # Only single-ELF bundles are supported: one payload, no legacy multi-file layout.
    def present(path):
        return path.exists() or path.is_symlink()

    payloads = [bundle / name for name in PAYLOADS if present(bundle / name)]
    legacy = any(present(bundle / name) for name in LEGACY)
    if legacy:
        raise RuntimeError(
            'mixed single-ELF and legacy Winelib bundle' if payloads
            else 'legacy non-single-ELF Winelib bundles are not supported'
        )
    if not payloads:
        raise RuntimeError('expected a single-ELF host module in bundle')
    if len(payloads) != 1:
        raise RuntimeError('refusing bundle with multiple host payloads')
    path = payloads[0]
    if not path.is_file():
        raise RuntimeError(f'invalid single-ELF module: {path.name}')
    return [{path.stat().st_ino: path}]


def find_owner(group, bundle, prefix, stack):
    if not group.startswith('/') or '..' in Path(group).parts or not group.endswith('.service'):
        raise RuntimeError('expected a dedicated system service cgroup')
    procs = Path('/sys/fs/cgroup') / group.lstrip('/') / 'cgroup.procs'
    if not os.path.isabs(prefix):
        raise RuntimeError('expected an absolute WINEPREFIX')
    module_sets = bundle_module_sets(bundle)
    owners = []
    for pid in sorted(set(map(int, procs.read_text().split()))):
        proc = Path('/proc') / str(pid)
        try:
            # A recycled PID cannot redirect a later signal to a different process.
            fd = os.pidfd_open(pid)
            stack.callback(os.close, fd)
            if proc.stat().st_uid != os.geteuid() or service_group(proc) != group:
                continue
            if not mapped(proc, module_sets):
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
