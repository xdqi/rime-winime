# QQ Pinyin 6.6.6304.400: offline x86 IMM and native settings

Use this package with the project's **32-bit Winelib host**, not as a system-wide input method. The [helper](../src/ime-grpc-host-v2/scripts/qqpinyin.sh) creates a new Wine prefix from a local installer. It never runs the installer or modifies a previous installation. No vendor binaries, user profiles or dictionaries are distributed here.

| Local file set | Files | Size | Contents |
|---|---:|---:|---|
| Extracted `$_35_` directory | 127 | 213.61 MiB | Reference only, not an installed prefix |
| [Runtime](qqpinyin-6.6.6304.400-runtime.sha256) | 51 | 65.34 MiB | One x86 IMM image in `windows/system32`, 50 data files in the version directory |
| [Settings](qqpinyin-6.6.6304.400-settings.sha256) | 2 | 12.05 MiB | `QQPYConfig.exe` and `qqpyconfig.cupf` outside the prefix |

The two sets total 77.39 MiB, 63.8% less than the extracted program directory. This excludes Wine, the host and generated data. The selected `pureIME/QQPinyin.ime` matches the x86 regression fixture. The other x86 image at the top of `$_35_` has the same name but a different hash. Do not substitute it. The list preserves the full `dict` and `CDict` sets, double-pinyin schemes, candidate ordering, phrases, punctuation and small resources including the skins read by the settings panel. It is not a minimum.

## Create a package

Use a dedicated non-root account on a merged-`/usr` Linux system. Install Wine with win32 support (tested with `/opt/wine-staging`), Bash, GNU coreutils and findutils, `cmp`, `flock`, `ps`, `7z` with NSIS support, `localedef` with `zh_CN` locale sources, Chinese fonts and bubblewrap with unprivileged user namespaces and `--tmp-overlay`. Use a trusted local checkout, installer and parent directory. Run from the repository root. The **destination must not exist**.

```bash
set -euo pipefail
export QQ_INSTALLER="$PWD/QQPinyin_Setup_6.6.6304.400.exe"
package="$HOME/qqpinyin-6.6.6304.400"
src/ime-grpc-host-v2/scripts/qqpinyin.sh create "$QQ_INSTALLER" "$package"
```

The expected installer SHA-256 is `46b588c34945e9a46e43758cd0689811c88c0c1ce6428fcfd4186d470694db89`. The helper uses a private network, PID namespace and temporary extraction directory. It checks both file manifests, sets only `InstallDir` and `Version` under `HKLM\Software\Tencent\QQPinyin` for QQ, and waits for the private server. It writes `.qqpinyin-ready` only on success. If creation fails, do not use the partial package or fake the marker. Inspect the failure and retry with a new destination.

To recheck the listed files while the package is idle:

```bash
m="$PWD/docs/qqpinyin-6.6.6304.400"
(cd "$package/prefix/drive_c" && sha256sum --check --strict --quiet "$m-runtime.sha256")
(cd "$package/settings" && sha256sum --check --strict --quiet "$m-settings.sha256")
```

## Use the headless host

**The helper's network isolation ends when it exits.** Enforce [IPv4 and IPv6 isolation](SETUP_AND_USAGE.md#network-isolation-iptables) separately for the service. Omitting EXEs does not prevent network access by the engine. Use a private test listener with no active service or shared writable dictionary. Build the [x86 Linux bundle](SETUP_AND_USAGE.md#1-build-the-linux-host) with `make BITS=32`. In that isolated environment, with `zh_CN.UTF-8` available:

```bash
export WINEPREFIX="$HOME/qqpinyin-6.6.6304.400/prefix" WINEARCH=win32
export LANG=zh_CN.UTF-8 WINEDEBUG=-all
export WINEDLLOVERRIDES='msctf,imm32=b;mscoree,mshtml,winemenubuilder.exe,winedbg.exe=d'
src/ime-grpc-host-v2/target/host32/ime-host --bind 127.0.0.1:50051 \
  --ime-type imm --ime-path 'C:\windows\system32\QQPinyin.ime'
```

Run the [partial-selection test](SETUP_AND_USAGE.md#isolated-lifecycle-regressions) with a fresh test dictionary. Stop the actual Winelib owner by PID, verify the listener closes and check `wineserver -w` separately in the same environment. Never use a global kill command. For upgrades or rollback, keep the old prefix intact, back up the entire package while idle and switch paths only after stopping the previous service. No profile migration is performed.

## Change settings

1. Back up the idle package. Stop the service, **prevent automatic restarts**, and stop all Wine use under this account. The helper checks for visible servers at startup and locks against a second settings invocation. The host does not participate in this lock. A private socket directory or PID namespace can hide a running service.
2. Use a **private local X11 display** with `DISPLAY` set to a local name such as `:99`, a local socket and a readable `XAUTHORITY` file. Do not expose your daily desktop. A standalone Xvfb server does not provide an interactive viewer.
3. Run `src/ime-grpc-host-v2/scripts/qqpinyin.sh settings "$HOME/qqpinyin-6.6.6304.400"`. Use the package directory, not its `prefix` subdirectory. The command checks the completion marker, architecture, drive mapping, both manifests and the exact file list in the version directory. Only the two settings files are mounted from `settings/`. They are added to a disposable overlay on that version directory. **The rest of the prefix is writable**, including the registry and `ProgramData/Tencent/QQPinyin/users`.
4. In `按键 → 二三候选`, select the semicolon and single-quote option. In `常用 → 初始状态`, the English punctuation checkbox is `中文状态下使用英文标点`. Click `确定`. Wait for the command to return successfully before restarting. If the server does not exit within 20 seconds after the tool returns, the command fails; do not assume the changes were saved.

## Local verification and limits

2026-12-29, changes on `89d925e`, Debian 13.8 x86_64, kernel 7.3.8+deb13-amd64, 7-Zip 25.01, bubblewrap 0.12.0, Wine Staging 12.0-rc3 win32 without ntsync. Fresh prefixes, cached release i686 Winelib/PE bundle (Rust 1.94, MinGW-w64 GCC 14), Linux v2 clients, private loopback and no display for input. The settings test used a separate test namespace and private Xvfb. No cold host rebuild.

- All 100 sampled first pages matched the extracted full program directory on separate fresh profiles, using the same system image and cancelling each composition. This is not a comparison with an upgraded personal dictionary. The full-directory partial-selection control still had a user-center process after 13 seconds. The five fresh slim host runs exited 0, refused new TCP connections and completed the independent server wait in 4.07–4.13 seconds. No host or Wine shutdown changes were needed.
- `nihaoshijie` → select `你好` then `世界` delivered `你好世界` once. Closing a peer, paging/highlighting and V mode passed. The generic suite remains **3/4**: it expects `nihao`, while QQ displays `ni'hao`, also observed before slimming. A separate QQ-specific check preserved `ni'hao` and `shi'jie` across two sessions, committed `你号` and `世界` once each, then passed Backspace, Escape and retyping `你好`.
- Both native options remained selected after closing and reopening the panel. Before changing them, `ni` then `;` or `'` did not commit immediately. After a headless restart they committed the second and third entries of the current page (`尼`, `呢`). Idle comma and period delivered ASCII both before and after; a change to punctuation behavior was **not** demonstrated. In separate full-directory and slim controls, `write item failed !` appeared zero times before editing and twice after saving in each. The messages have not been attributed to a particular setting. Only the observed persistence and input behavior are claimed. Both manifests still matched and no tools remained in the runtime.
- Negative checks covered a wrong installer, existing destination, incomplete package, altered engine or settings data, extra program file, symlinked tool, remapped `C:`, wrong architecture, a second settings launch and active-server refusal. Do not rely on these checks to sandbox an untrusted or externally modified Wine prefix.

No validation of account features, online services, updates, other panels, learning across upgrades, native Windows, remote deployment or end-to-end Rime delivery. See the [design](superpowers/specs/2026-12-29-qq-pinyin-slim-design.md) for the scope of the split.
