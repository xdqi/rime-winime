# Ordered Winelib service stop

## Goal and constraints

Give the native RPC owner time to finish IME persistence before Wine infrastructure disappears. Support the already running x64 deployment without changing Wine, the bundle, the protocol or private dictionary files. Assume one dedicated service account, one non-delegated cgroup v2 service, one absolute WINEPREFIX, and one installed bundle per unit. Limit the first implementation to Linux with pidfds and Python 3.11+.

## Decision

Use a synchronous systemd ExecStop running as the service user. Discover the unique owner inside the unit using both installed module file identities, the effective uid and prefix. Pin it with a pidfd before inspecting it. Send TERM only to that process and wait for exit. Leave the unit's finite timeout and control-group cleanup in place for residual helpers and exceptional failures. Never pick an arbitrary owner on a mismatch. A read-only preflight checks the existing unit before a planned stop. Do not replace mapped files before stopping the owner.

The launcher can be start.exe, so signaling MAINPID alone or switching to KillMode=mixed is insufficient. Simultaneous termination of Wine helpers and the owner can lose learned preferences even with a longer timeout. DestroySession alone is not a durable save. A new server RPC or explicit PID publication would require replacing the running process before protecting it.

## Acceptance and limits

Check owner identification without sending signals. Compare a learned non-default selection before and after a real isolated systemd stop and cold start. Confirm dictionary replacement, unit status and no leaked owner. Before the authorized live stop, back up existing configuration and user files, verify the reloaded hook and unchanged process identity. Check disk changes before restart and validate both listeners afterward. Do not record personal text. Failure to identify or drain must be visible; systemd can still terminate the group on error or timeout. Owner exit alone cannot prove a vendor save. Power loss, crashes, mid-session checkpoints, multiple owners, delegated cgroups and unrelated IMEs remain outside this change.
