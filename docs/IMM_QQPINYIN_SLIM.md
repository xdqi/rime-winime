# QQ Pinyin 6.6 and 6.7: offline x86 IMM and native settings

Use a **new win32 prefix** with the project's **32-bit Winelib host**. This is not a system-wide Windows installation. Choose one of the two recipes below. The [checked-in helper](../src/ime-grpc-host-v2/scripts/qqpinyin.sh) accepts **6.6.6304.400 only**. For 6.7.6800.400 use a separate copy with the matching version, installer digest and manifests. Do not disable the hash checks or install over an existing prefix.

| Version | Extracted `$_35_` | Runtime (51 files) | Settings (2 files) | Combined |
|---|---:|---:|---:|---:|
| [6.6.6304.400](#qq-pinyin-66) | 127 files, 213.61 MiB | [65.34 MiB](qqpinyin-6.6.6304.400-runtime.sha256) | [12.05 MiB](qqpinyin-6.6.6304.400-settings.sha256) | 77.39 MiB |
| [6.7.6800.400](#qq-pinyin-67) | 146 files, 213.20 MiB | [65.00 MiB](qqpinyin-6.7.6800.400-runtime.sha256) | [12.05 MiB](qqpinyin-6.7.6800.400-settings.sha256) | 77.05 MiB |

Sizes exclude Wine, the host and generated data. No vendor binaries, user profiles or dictionaries are distributed here.

## What to keep

The helper extracts the pinned NSIS installer with 7-Zip in a temporary directory inside a private network and PID namespace. It never runs the installer. Both versions use the same selection rules:

| Source under `$_35_` | Destination | Purpose |
|---|---|---|
| `pureIME/QQPinyin.ime` | `prefix/drive_c/windows/system32/QQPinyin.ime` | The tested x86 IMM image. Do **not** substitute the different top-level `QQPinyin.ime` or an ARM or x64 image. |
| 50 files from the runtime manifest | `prefix/drive_c/Program Files/Tencent/QQPinyin/<version>/` | Keep `dict`, `CDict`, `CandOrder`, `Skin` and the listed data files, including double-pinyin schemes, phrases and punctuation. This is a conservative set, not a minimum. |
| `QQPYConfig.exe`, `qqpyconfig.cupf` | `settings/` **outside** the prefix | Expose these two files only while running the native panel. |

Do not copy the whole version directory, install vendor services or import `ProgramData` from an existing installation. No QQ executables are needed in the normal input directory. Even without a settings window, the full directory can start `QQPYConfig.exe` and `QQPYUserCenter.exe`, keeping the private Wine server alive after the host exits.

Apart from the version directory name, all 53 relative paths match. Five files changed contents in 6.7: `pureIME/QQPinyin.ime`, `CDict/s4.qcel`, `celldict.json`, `license.ini` and `QQPYConfig.exe`. Never mix releases, even if most hashes match.

## Create a package

Use a dedicated non-root account on a merged-`/usr` Linux system. Install Wine with win32 support (tested with `/opt/wine-staging`), Bash, GNU coreutils and findutils, `sed`, `cmp`, `flock`, `ps`, `7z` with NSIS support, `localedef` with `zh_CN` locale sources, Chinese fonts and bubblewrap with unprivileged user namespaces and `--tmp-overlay`. Use trusted local paths and a trusted checkout. Run from the repository root in a fresh Bash shell. Set `QQ_INSTALLER` to the absolute path of the matching local installer. **The destination must not exist.**

### QQ Pinyin 6.6

Use `QQPinyin_Setup_6.6.6304.400.exe` (SHA-256 `46b588c34945e9a46e43758cd0689811c88c0c1ce6428fcfd4186d470694db89`). No script changes are needed.

```bash
set -euo pipefail
version=6.6.6304.400
helper="$PWD/src/ime-grpc-host-v2/scripts/qqpinyin.sh"
package="$HOME/qqpinyin-$version"
"$helper" create "${QQ_INSTALLER:?set the 6.6 installer path}" "$package"
```

### QQ Pinyin 6.7

The [official PC history](https://qq.pinyin.cn/history_pc.php) lists 6.7.6800.400 dated 2026-12-16. The [versioned installer](https://cdn.qq.ime.sogou.com/QQPinyin_Setup_6.7.6800.400.exe) used here was 59,626,976 bytes. The digest below identifies the tested download, not a separate publisher signature verification.

The following commands reproduce the tested helper without editing the checkout. Keep the new helper directory for later settings changes. Its layout matters: the script locates `docs` relative to its own path. The final script checksum checks that the local copy matches the tested 6.7 variant; if it differs, review the source rather than bypass the check.

```bash
set -euo pipefail
version=6.7.6800.400
hash=4f19db5af3780c46f3729337058d798297fa9ea21b6a92e73c71964c4336e47a
package="$HOME/qqpinyin-$version"
work="$HOME/qqpinyin-$version-helper"
script=src/ime-grpc-host-v2/scripts/qqpinyin.sh
helper="$work/$script"
: "${QQ_INSTALLER:?set the 6.7 installer path}"
mkdir -m 700 -- "$work"
mkdir -p -- "$work/docs" "$(dirname "$helper")"
cp -- docs/qqpinyin-"$version"-{runtime,settings}.sha256 "$work/docs/"
sed -e "s/^version=.*/version=$version/" \
    -e "s/^installer_hash=.*/installer_hash=$hash/" "$script" > "$helper"
printf '%s  %s\n' 18ddc662c793082c7c8ab9a643965abb1bd8591d30b37c58912109d65176d44a "$helper" | sha256sum --check --strict
chmod 700 "$helper"
"$helper" create "$QQ_INSTALLER" "$package"
```

### Verify either package

The helper checks the installer, both file manifests and the exact version-directory file list. For QQ it sets only `InstallDir` (`C:\Program Files\Tencent\QQPinyin`) and `Version` under `HKLM\Software\Tencent\QQPinyin`. It waits for the private server and writes `.qqpinyin-ready` only on success. If creation fails, do not use the partial package or fake the marker. Inspect the failure and retry with a new destination.

Use the variables from your chosen recipe. To recheck the files while idle:

```bash
grep -Fxq "${version:?}" "${package:?}/.qqpinyin-ready"
m="$PWD/docs/qqpinyin-$version"
(cd "$package/prefix/drive_c" && sha256sum --check --strict --quiet "$m-runtime.sha256")
(cd "$package/settings" && sha256sum --check --strict --quiet "$m-settings.sha256")
```

## Use the headless host

**The helper's network isolation ends when it exits.** Enforce [IPv4 and IPv6 isolation](SETUP_AND_USAGE.md#network-isolation-iptables) separately for the service. Omitting EXEs does not prevent network access by the engine. Use a private test listener with no active service or shared writable dictionary. The `qqpinyin.sh` helper creates a legacy `WINEARCH=win32` prefix; run that `win32` prefix with the fallback 32-bit Windows EXE (`make exe BITS=32`), or stage the extracted files (`QQPinyin.ime` under `C:\windows\syswow64\`, `Program Files (x86)\Tencent\QQPinyin\`, and `Wow6432Node\Tencent\QQPinyin`) into a **new** `WINEARCH=wow64` prefix for the direct Winelib single-ELF host (`make` -> `target/host/ime-host`, or `make BITS=32` -> `target/host32/ime-host`). In that isolated environment, with `zh_CN.UTF-8` available:

```bash
# Direct Winelib single-ELF (requires a provisioned WINEARCH=wow64 prefix)
export WINEPREFIX="${wow64_prefix:?}" WINEARCH=wow64
export LANG=zh_CN.UTF-8 WINEDEBUG=-all
export WINEDLLOVERRIDES='msctf,imm32=b;mscoree,mshtml,winemenubuilder.exe,winedbg.exe=d'
src/ime-grpc-host-v2/target/host/ime-host --bind 127.0.0.1:50051 \
  --ime-type imm --ime-path 'C:\windows\syswow64\QQPinyin.ime'
```

Run the [partial-selection test](SETUP_AND_USAGE.md#isolated-lifecycle-regressions) with a fresh test dictionary. Stop the actual Winelib owner by PID, verify the listener closes and check `wineserver -w` separately in the same environment. Never use a global kill command. For upgrades or rollback, keep the old prefix intact, back up the entire package while idle and switch paths only after stopping the previous service. No profile migration is performed.

## Change settings

1. Back up the idle package. Stop the service, **prevent automatic restarts**, and stop all Wine use under this account. The helper checks for visible servers at startup and locks against a second settings invocation. The host does not participate in this lock. A private socket directory or PID namespace can hide a running service.
2. Use a **private local X11 display** with `DISPLAY` set to a local name such as `:99`, a local socket and a readable `XAUTHORITY` file. Do not expose your daily desktop. A standalone Xvfb server does not provide an interactive viewer.
3. Run exactly one command below. Use the package directory, not its `prefix` subdirectory. Only the version directory gets a disposable overlay with the two verified tools. **The rest of the prefix is writable**, including the registry and `ProgramData/Tencent/QQPinyin/users`.

   ```bash
   # 6.6: repository helper
   src/ime-grpc-host-v2/scripts/qqpinyin.sh settings "$HOME/qqpinyin-6.6.6304.400"
   ```

   ```bash
   # 6.7: local helper from the 6.7 recipe
   "$HOME/qqpinyin-6.7.6800.400-helper/src/ime-grpc-host-v2/scripts/qqpinyin.sh" settings "$HOME/qqpinyin-6.7.6800.400"
   ```

4. In `按键 → 二三候选`, select the semicolon and single-quote option. In `常用 → 初始状态`, the English punctuation checkbox is `中文状态下使用英文标点`. Click `确定`. Wait for the command to return successfully before restarting. If the server does not exit within 20 seconds after the tool returns, the command fails; do not assume the changes were saved.

## Local verification and limits

2026-12-29, Debian 13.8 x86_64, kernel 7.3.8+deb13-amd64, 7-Zip 25.01, bubblewrap 0.12.0, Wine Staging 12.0-rc3 win32 without ntsync. Fresh prefixes, cached release i686 Winelib/PE bundle (Rust 1.94, MinGW-w64 GCC 14), Linux v2 clients, private loopback and no display for input. Settings ran in a separate test namespace and private Xvfb. No cold host rebuild.

| Version and baseline | First pages vs. same-version full directory | Full-directory server wait | Slim server wait after host exit |
|---|---|---|---|
| 6.6, changes on `89d925e` | 100/100 matched | User center still present after 13 s in the partial-selection control | 5/5 fresh runs, 4.07–4.13 s |
| 6.7, local copy on `c67d039` | 100/100 matched | 3/3 exceeded 13 s with user center present, two also had QQPYConfig | 6/6 including a run after settings changes, 4.071–4.074 s |

- Each comparison used the same system image within a version, separate fresh profiles and cancellation after each sample. The full control used the extracted program directory, not a desktop installation. Across versions the only sampled difference was the version string offered for `banben`. Slim hosts exited 0 and refused new TCP connections before the server wait. No host or Wine shutdown changes were needed.
- `nihaoshijie` → select `你好` then `世界` delivered `你好世界` once. Closing a peer, paging/highlighting and V mode passed. The generic suite remains **3/4** on both versions: it expects `nihao`, while QQ displays `ni'hao`, also observed before slimming. A separate QQ-specific check preserved `ni'hao` and `shi'jie` across two sessions, committed `你号` and `世界` once each, then passed Backspace, Escape and retyping `你好`.
- Both native options remained selected after closing and reopening the panel. Before changing them, `ni` then `;` or `'` did not commit immediately. After a headless restart they committed the second and third entries of the current page (`尼`, `呢`). Idle comma and period delivered ASCII both before and after; a change to punctuation behavior was **not** demonstrated. Saving printed `write item failed !` twice on both slim versions and on the 6.6 full-directory control. The messages have not been attributed to a particular setting. Both manifests still matched and no tools remained in the runtime.
- On 6.6, negative checks covered a wrong installer, existing destination, incomplete package, altered engine or settings data, extra program file, symlinked tool, remapped `C:`, wrong architecture, a second settings launch and active-server refusal. The stock 6.6 helper rejected the 6.7 installer. The 6.7 copy also refused a second settings launch. Do not rely on these checks to sandbox an untrusted or externally modified Wine prefix.

No validation of account features, online services, updates, other panels, learning across upgrades, native Windows, remote deployment or end-to-end Rime delivery. See the [original design](superpowers/specs/2026-12-29-qq-pinyin-slim-design.md) for the scope of the split.
