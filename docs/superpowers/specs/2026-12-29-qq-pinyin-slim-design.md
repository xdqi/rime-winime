# QQ Pinyin 6.6.6304.400: offline x86 IMM package

## Goal and scope

Create a repeatable, local-only installation from the pinned NSIS file, with the native settings UI available on demand. Use one fresh win32 prefix for one dedicated host. Do not patch Wine, the IME or the host, redistribute binaries, import account data, migrate an existing installation, change the RPC contract or operate a deployed instance.

## Evidence and decisions

- On the installed fixture, removing QQPYConfig alone preserved partial conversion and let the server exit in about four seconds. Its delayed background path can sleep for 1–30 minutes. With a fresh profile and the whole extracted directory even QQPYUserCenter outlived the host. Do not kill helpers or assume a longer timeout handles every package. Start from a positive file list instead.
- Use the x86 `pureIME` image matching the existing IMM tests, not the different x86 file at the top level. Keep local dictionaries, candidate order, spelling, punctuation and small settings resources rather than minimize the byte count. A passing short conversion without the extended dictionary is not a coverage guarantee. Keep no vendor EXEs in the input directory.
- Follow the Sogou split: separate SHA-256 manifests for the runtime and native settings pair. Extract inside a private, network-isolated environment; never execute the installer. Create only a new destination; never prune or silently update. Provision only the machine install path and version. Do not copy ProgramData or a user profile. Keep the tools outside the prefix. While the service is stopped, present them through a disposable program-directory overlay on a private local X display. The owner profile and registry must persist. Offline provisioning does not isolate a subsequently launched service.

## Acceptance

Check installer and copied files, reject existing destinations, bad runtime/tools, wrong prefix and overlapping use. Exercise the actual x86 host: partial selection, paging, V mode, interleaved users, cancel/retype, exact commits, and server exit separately. Keep the known generic preedit assertion visible (`ni'hao`, not `nihao`). Compare first-page results against the full program directory without importing dictionaries. Change native punctuation or selection keys and exercise them after a headless restart. Check that tools are gone, the original manifests still match and the private server exits. No claims about personal dictionary migration, long-term learning, the cloud, system-wide integration, desktop applications or Windows hardware. Record actual results and remaining gaps in the setup guide.
