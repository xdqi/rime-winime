# Sogou 16.11.0.6387: offline input and on-demand settings

This setup is for the project's x64 TSF host on Wine Staging 12.0-rc3, not a system-wide Windows IME. **Build a new prefix from verified files. Never prune a running installation.** Keep the settings tools outside the prefix until you need them. The repository provides manifests and verification instructions, not Sogou binaries, fonts or user dictionaries.

| File set | Files | Size | Location |
|---|---:|---:|---|
| Full official installation (baseline) | 249 | 687.74 MiB | Program directory and Sogou files in the Windows system directories, excluding test artifacts such as crash reports |
| [TSF runtime](sogou-16.11.0.6387-runtime.sha256) | 81 | 69.30 MiB | Paths relative to the new prefix's `drive_c`; used for headless input |
| [Settings tools](sogou-16.11.0.6387-settings.sha256) | 2 | 20.61 MiB | Separate directory; available in the version directory only while changing settings |

Together the two sets occupy 89.91 MiB, about 86.9% less than the baseline. These sizes exclude Wine, the host, the rest of the prefix and user data. Both manifests verify individual files. The IME, SGTool, Wine and resource DLLs remain unmodified. This is a conservative tested set, not a minimum.

**Removing files does not block network traffic.** The full installation launched SGTool, SogouCloud and Crashpad. The engine itself still imports networking APIs. Keep the [IPv4 and IPv6 outbound restrictions](SETUP_AND_USAGE.md#network-isolation-iptables) in place. Allow only loopback traffic during installation and testing.

## Create a verification copy

For internal verification, install the [official release](TSF_SOGOU_1611.md#构建和运行) in a separate source prefix. The installer tested here had SHA-256 `dd07708de02883dc155cccb7bc61f44bd9bdad635bc7ae87930b7f804891d743`. Do not use the live prefix or import the 16.3 registry.

Run the following from the repository root as the intended service user, with an isolated network and desktop. Set `SOURCE_PREFIX` to the complete 16.11 installation and `LAB` to a new, empty directory. Use absolute paths for both. The commands create a fresh x64 prefix and a sibling settings directory.

```bash
set -euo pipefail
: "${SOURCE_PREFIX:?}" "${LAB:?}"
src=$SOURCE_PREFIX/drive_c
export WINEPREFIX=$LAB/prefix WINEARCH=win64
v='Program Files (x86)/SogouInput/16.11.0.6387'
m=$PWD/docs/sogou-16.11.0.6387
(cd "$src" && sha256sum --check --strict --quiet "$m-runtime.sha256")
(cd "$src/$v" && sha256sum --check --strict --quiet "$m-settings.sha256")
mkdir -m 700 "$WINEPREFIX" "$LAB/settings"
wineboot -u
wineserver -w
cut -c67- "$m-runtime.sha256" | rsync -r --files-from=- "$src/" "$WINEPREFIX/drive_c/"
cp "$src/$v/"{SGTool.exe,Config.cupf} "$LAB/settings/"
(cd "$WINEPREFIX/drive_c" && sha256sum --check --strict --quiet "$m-runtime.sha256")
(cd "$LAB/settings" && sha256sum --check --strict --quiet "$m-settings.sha256")
key='HKLM\Software\WOW6432Node\SogouInput'
wine reg add "$key" /ve /t REG_SZ /d 'C:\Program Files (x86)\SogouInput' /f
wine reg add "$key" /v Version /t REG_SZ /d 16.11.0.6387 /f
wineserver -w
```

Start the matching x64 host with the [TSF launch options](TSF_SOGOU_1611.md#构建和运行) in the new prefix. Run IPv4 probes as a different user in the same isolated network namespace: the service account's firewall rules reject even new loopback connections. No SGTool installation step, system TIP registration or Sogou service is required. The procedure copies files from an installed release; it does not establish that extracting selected files directly from the installer works.

## Refresh offline cell dictionaries

Unlike the settings UI below, a dictionary refresh uses the **running** Wine session. The [Linux helper](../src/ime-grpc-host-v2/scripts/sogou-cells.py) has two separate commands. It needs Python 3.11+ and the pinned external `SGTool.exe`, not the settings UI or an X server. This is opt-in; installing the host does not enable updates.

- `fetch ARCHIVE` sends a fixed list of public IDs (4 and 15117) and zero versions to the official HTTPS catalog to request full snapshots, not patches. It never needs Wine or the user profile. It checks the download origin, compressed and decompressed sizes, vendor MD5, ID, release time and record structure. MD5 is a vendor consistency check, **not** a signature. The downloader and its archive must be trusted. Only distinct releases need a full download.
- `apply ARCHIVE /absolute/path/to/SGTool.exe` selects **only ID 4** (network vocabulary). `--computing` also selects **15117** (computing vocabulary). The latter uses native `scdreg -add ... -s` for the first subscription. Only changed selections need `scdreg -update`. Omitting the option never unsubscribes an existing pack. The helper does not change the default profile, edit `env.ini`, send private notifications, manipulate engine memory or restart the host.

### Example system units for the ime profile

Review the [service templates](../src/ime-grpc-host-v2/scripts/systemd/) before installation. They target a dedicated `ime64.service` with the [documented account, Wine paths and PrivateTmp setting](SETUP_AND_USAGE.md#service-management), running **16.11 x64 TSF**, a matching Wine Staging installation with 32-bit support, and `zh_CN.UTF-8`. Check the runtime and settings manifests above, back up the prefix while stopped, then verify input on a disposable copy first. The ime profile uses `/opt/ime/.wine64-16.11`, `/opt/ime-16.11/host64` and an external, read-only `/opt/ime-16.11/settings/SGTool.exe`. Do not use the older `.wine64` prefix. The [ordered stop helper](../src/ime-grpc-host-v2/scripts/ime-host-stop.py) must already be installed: `ExecStartPre` uses its read-only `--check` mode to verify the running owner. For the private `LOCPATH`, provision `/opt/ime-16.11/locale/zh_CN.UTF-8` with `localedef --no-archive -i zh_CN -f UTF-8` in a new empty locale directory, or remove `LOCPATH` if the system already provides this locale. Use an initialized prefix with a normal profile under the account name, no profile symlinks and no concurrent GUI, installer or other dictionary updater. Keep the host's own network restrictions in place: isolating the importer does not isolate an already running host.

The fetch service uses a separate unprivileged account and group. The importer gets group read access to the archive, **not** the reverse. `PrivateTmp=yes` and `JoinsNamespaceOf=ime64.service` make the existing Wine socket visible. On systemd 257, joining also exposed the host network even with `PrivateNetwork=yes`. The unit instead restricts socket families and uses `unshare --map-current-user --net` **after** joining, so the interpreter and Wine run in a fresh loopback-only namespace. Unprivileged user namespaces and util-linux `unshare` are required. Do not add a networked namespace to the importer or point it at a separate prefix. The helper checks for a loopback-only namespace and rechecks the live Wine socket and lock before native commands. The importer unit masks the server executables to prevent fallback startup. Verify these paths for the installed Wine build; a `WINESERVER` override alone was insufficient in the fixture. `Requisite=` does not start an inactive host. The prefix lock cooperates with the settings helper, not arbitrary writers: never run another dictionary writer concurrently. The `ime` example explicitly enables 15117; remove `--computing` before installation for the shared baseline.

Example installation after qualifying the actual paths and accounts (systemd 257, system manager, from the repository root):

```bash
s=src/ime-grpc-host-v2/scripts
# Once, if not already provisioned. Do not reuse an unrelated account.
sudo useradd --system --user-group --no-create-home --shell /usr/sbin/nologin sogou-cells
sudo install -D -o root -g root -m 0644 "$s/sogou-cells.py" /usr/local/libexec/sogou-cells.py
sudo install -o root -g root -m 0644 "$s"/systemd/sogou-cells-* /etc/systemd/system/
sudo systemd-analyze verify ime64.service sogou-cells-{fetch,apply}.service sogou-cells-fetch.timer
sudo systemctl daemon-reload
# Starting fetch also queues a live import on success. Test on an isolated system first.
sudo systemctl start sogou-cells-fetch.service
sudo journalctl -u sogou-cells-fetch.service -u sogou-cells-apply.service -n 30
sudo systemctl enable --now sogou-cells-fetch.timer
```

The persistent timer checks at 21:00 Asia/Shanghai and can catch up after downtime. An unchanged successful check also queues the importer so a missed activation can catch up. If the host was down, start `sogou-cells-apply.service` separately after it is ready. A matching receipt and installed files skip Wine. Check both units, not just the timer. Disabling `sogou-cells-fetch.timer` stops future scheduled checks; it does not remove an installed dictionary.

### History and recovery

`/var/lib/sogou-cells/` retains one directory per ID/version/SHA-256 with the full `.scel` and `metadata.json` (UTC retrieval time, catalog ID, header version, record count, size and checksums). `checks.jsonl` records successful per-ID checks, including unchanged ones. `current.json` is replaced only after both IDs verify. There is no automatic pruning; monitor disk space. Do not commit or redistribute the archive. The prefix-local `.sogou-cells.json` is a separate import receipt, not a server version or a guarantee of candidate order.

On an import error, do not force a restart or copy indexes over live mappings. Inspect the journal. A failed or interrupted native operation leaves `drive_c/.sogou-cells-pending/` and blocks automatic retry. `before/` contains pre-import copies of selected files that existed; `ready` lists their profile-relative paths, including any previously absent files. Without `ready` the snapshot may be incomplete. This is not a transaction over all native writes. Disable the timer, stop the host **in order** in a maintenance window, back up the failed state, and recover on a separate copy using the last known good prefix and receipt. Preserve newer personal data. Only move the pending directory aside after reconciling the profile and verifying input. Never clear the marker blindly. A different, unmanaged existing SCEL needs manual reconciliation, not a forced overwrite.

Run `python3 -I -B src/ime-grpc-host-v2/tests/test_sogou_cells.py` for synthetic, offline script checks. For live verification use a disconnected disposable prefix. Keep `molinai` pending across the update and continue with `bai` (expect `茉莉奶白` on the tested release), or complete `niha` with `o` and Space (exactly one `你好`). Check the optional `quyansezhi` / `取颜色值` separately, then run the importer again and confirm it skips Wine. These checks do not establish Windows, Rime end-to-end or systemd deployment behavior.

## Change keys and punctuation

1. Back up the prefix. Stop the service, prevent automatic restarts and make sure no Wine processes are running under the same account. Never share a writable dictionary with a live host. The helper does not manage the service. It refuses root, a detected wineserver for the same user, a second settings session on the same prefix, a runtime that already contains either settings file, or a manifest mismatch.
2. As the prefix owner, use a **private local X11 desktop** with a readable Xauthority file. For example, run from a terminal on a protected virtual desktop with `DISPLAY=:99` and `XAUTHORITY` set. You need to see and interact with the desktop; Xvfb alone does not provide remote access. Do not share your daily desktop or expose VNC. The helper does not accept TCP or SSH-forwarded display names.
3. Install Wine Staging with 32-bit support, Chinese fonts and bubblewrap with `--tmp-overlay` and user namespace support. Provide `zh_CN.UTF-8` or install `localedef` and the Chinese locale source. From the repository root, run [sogou-settings.sh](../src/ime-grpc-host-v2/scripts/sogou-settings.sh):

   ```bash
   src/ime-grpc-host-v2/scripts/sogou-settings.sh "$LAB/prefix" "$LAB/settings"
   ```

4. Under `常用 → 标点符号`, change `中文时使用英文标点` (English punctuation in Chinese mode). Under `高级 → 快捷键 → 二三候选`, select `分号单引号` (semicolon and single quote). Close the window and wait for the command to return before restarting the host.

Only the version directory uses a temporary overlay. The two settings files do not remain there. **The underlying prefix, including the user profile and registry, is writable.** The helper sets a Chinese locale for the settings process to avoid missing glyphs in English environments.

In the test, `SGTool.exe --appid=config` opened the dialog and saved changes to files including `SogouPY/env.ini` under the user's LocalLow directory. After the tool and wineserver exited, the host restarted headlessly.

| Input | Before | After |
|---|---|---|
| Semicolon during composition | First candidate plus `；` | Second candidate on the current page |
| Single quote during composition | Not recorded | Third candidate on the current page |
| Comma or period while idle | `，` or `。` | `accepted=false`, no commit; the frontend must pass the key through, not expect an ASCII commit from the server |

A comma during composition can stay in the composition. That is different from idle pass-through. If the frontend intercepts shortcuts, verify them separately through the full frontend-to-host path.

## Validation and limits

- Three environments used the same verified in-memory copy of a personal dictionary, with separate writable layers. For each of 545 inputs, the test read the first page and cancelled the composition. All inputs produced results. Relative to the official installation, removing only the 18 EXEs changed the first candidate once and the first page three times. The new 81-file prefix changed the first candidate once and the first page 35 times. Every original first choice remained on the first page. Comparisons excluded the `正在请求云` placeholder and trailing label spaces. Default state and warm-up differed between prefixes, so the differences cannot all be attributed to file removal. Matching first choices does not establish lossless dictionary coverage.
- After `wineboot -u`, the new 81-file prefix passed strict checks for pinyin, candidates, commits, backspace, cancellation and repeated commits, plus four Sogou regressions covering sessions, paging, selection and V mode. The wineserver exited after the tests.
- The 81-file prefix also produced version output with two CRLFs without a display server, using the hidden message-only EDIT. See the [isolation requirements and multiline regression](TSF_SOGOU_1611.md#multiline-input).
- A 46-file, 61.41 MiB experiment passed basic regressions but omitted `Resource.dll`, some models, double-pinyin schemes and other optional data. It is not the recommended set. A separate 69.47 MiB intermediate build showed selection promotion within a session and file writes. **Long-term learning across restarts was not established for the final set.** Persisting manual settings is a different test.
- These tests did not upgrade 16.3 in place. For a cutover, shut down the old service cleanly, back up the entire prefix and migrate a copy of the user data. Do not share writable dictionaries. Retain the old host, original prefix and rollback procedure.

## Why these files were selected

The decisions below use PE descriptions, directory layout, observed accesses and controlled removal tests. A successful start does not prove that all features work, and an observed access does not necessarily mean a file is required.

| Group | Decision | Evidence and trade-offs |
|---|---|---|
| x64 input entry point and engine | Keep both `SogouTSF.ime` and `SogouPY.ime` in `system32`. | The process mapped both. With only the TSF entry point the service listened but returned `accepted=false` for every key in `nihao`. With both IMEs but no dictionaries, space committed the raw pinyin. |
| Models, dictionaries and preferences | Keep 57 `.bin` files, two files with frequency-version suffixes, `model.legacy.xnet`, correction, fuzzy pinyin, punctuation, eight double-pinyin schemes, static skin data and `Resource.dll`. | Basic input did not require `Resource.dll`, but settings loaded it. Keep small files for less common modes that were not fully tested. |
| `Data/sysmodel.bin` | Omit this 322.37 MiB installation backup. Keep the original runtime dictionaries. | Use the original installer and independent prefix backups instead of vendor recovery. See the evidence below. |
| Generated configuration | Do not copy `Data/runtime.ini`, `Data/integrity.ini` or `ThirdPassport.ini`. | These varied across installations. The new prefix passed the tests with just the path and version registry values. Do not transplant account state or all of HKLM. |
| `SGTool.exe` and `Config.cupf` | Store the 32-bit multipurpose tool and its settings UI resources separately. **Keep 32-bit Wine support.** | Local key and punctuation settings worked. Other launch modes, online settings, the symbol picker and import/export remain unverified. |
| Other 17 EXEs in the version directory | Omit installation and update tools (`Install64`, `PinyinUp`, `SGDownload`, `SogouImeRepair`, `SGIGuideHelper`), desktop tools (`SGBizLauncher`, `SGKaomoji`, `SGMyInput`, `SGSmartAssistant`, `SGWebRender`, `SGWizard`, `SogouToolkits`, `screencapture`), cloud and sync (`SogouCloud`, `userNetSchedule`) and feedback (`crashrpt`, `sgfeedbackhelper`). | No automatic updates, repair, font wizard, management center, web tools, screenshots, cloud candidates, account sync or feedback. Prepare and validate a separate prefix for updates. |
| Other 26 DLLs in the version directory | Omit `SearchCand*`, `networkbase`, `SGCurlHelper`, `sogou_torrent`, `shiply`, `qimei*`, `beacon_sdk*`, `Sogoulog*`, `HWSignature`, `UserExportDll*`, `ZipLib*`, `UIPlugin`, `ImageMagik`, `SogouTSF.dll` and related components. | These cover search, networking, device identifiers, logging, user data tools, compression, skins and the language bar. Some loaded with tools in the full installation; names alone do not prove network activity. The 32-bit language bar DLL is not the x64 TIP. |
| Desktop integration | Omit `Components`, `SogouExe`, `bugly`, previews and plugins, uninstaller, bundled fonts and certificates, both SysWOW64 IMEs, Metro proxies and Windows 10 migration tools. | No Sogou services, extension manager, Crashpad, skin preview or system-wide IME. Other 32-bit applications cannot load this IME directly. The system supplies fonts. |

### Evidence for treating sysmodel.bin as an installation backup

The official 16.11.0.6387 NSIS file list had no standalone `sysmodel.bin`. During a reinstall in a fresh, loopback-only Wine prefix, the trace recorded source file opens and 22 replacements of `Data/sysmodel.bin` by `Data/sysmodel.bin.tmp`. The file grew 21 times and stayed the same size once. In read order, the first increase matched the source length plus 192 bytes. Each subsequent increase matched the corresponding source length plus 152 bytes.

| Inputs matching the observed increases | Bytes |
|---|---:|
| Six system dictionary files: `sgim_sys.bin`, `sgim_py.bin`, two `.630211129` files, `sgim_gd_bigram.bin`, `sgim_gd_cagram.bin` | 22,617,468 |
| 13 EXEs and DLLs: HWSignature, ImeFunc, Resource, PinyinUp, SGDownload, SGTool, SogouCloud, SogouImeRepair, userNetSchedule, ZipLib, ZipLib64, crashrpt, ImageMagik | 90,494,336 |
| Original installer EXE | 224,784,904 |
| `Skin.dat` | 130,560 |
| Inferred overhead: 192 + 20 × 152 | 3,232 |
| **Total, exactly matching the final size** | **338,030,500** |

At 113,114,732 bytes the installer reopened its original EXE. The next replacement reached 337,899,788 bytes, an increase of exactly 224,784,904 + 152. Opening `Skin.dat` then added 130,560 + 152. Another test prefix had an incomplete `.tmp` next to a 113,114,732-byte file, consistent with this intermediate state. Equal-sized containers from different installs had different hashes. Do not use one sample's checksum as a universal manifest. This interpretation relies on file events, sizes and call paths, not extraction or verification of individual backup entries.

The following addresses are relative virtual addresses in the respective PE files for this build only:

- **SetupLib.dll (x86):** IDA 9.3 showed `BackupSysDict` (`0x99610`), `BackupExe` (`0x99920`) and `BackupOtherFile` (`0x99F40`) calling `0x1113F0` to construct the `sysmodel.bin` path. `BackupExe` has an `installbak.exe` branch and an `installbak.sgz` branch with compression at `0x117C10` and handling at `0x111BC0`. The presence of a compression branch does not show it ran in this installation.
- **SGTool.exe (x86):** The path through `0x55AB00` constructs the `installbak.exe` path and calls `0x11D7B0`. One branch reaches `0x12AF40`, which references `sysmodel.bin` and has an `InstallBak ExtractAndUncompress: lock sysmodel failed` error path. It requests `installbak.sgz` via `0x11B920`. The success path calls `0x12ABC0`, which handles Zstandard stream decompression and destination file write errors. Another branch at `0x11D2A0` references both `sysmodel.bin` and `installbak.exe`. These call paths provide stronger evidence than nearby strings alone.
- **SogouPY.ime (x64):** `0x1F5A40` references `sysmodel.bin` and `Local\sgim_dicexmutex`. The engine also contains `sgrepairbackup` and `installbak.sgz`. **PinyinUp.exe** constructs the path near `0xBAE75`. References do not imply per-key reads.
- **Runtime comparison:** Input traces showed no open or mapping of the file in the original installation, a copy with only EXEs removed, or an independent test prefix retaining the large file. Moving only this file out left identical first pages and nonempty candidates for 38 inputs including long sentences, pinyin and English. The tests did not run self-repair, extract or run a backup installer, or enumerate the container contents. Other uses remain possible.

### What the 16.3 community package tells us

The sources were the `☆使用说明` instructions in the 2026-03-27 community package, its original batch script and the [project's installation record](SETUP_AND_USAGE.md#sogou-163-green-package-installation). The forum post returned HTTP 403. The instructions came from a local copy of the same package, not an inference from 16.11 filenames. The deployed 16.3 x64 IME, SGTool and Resource files matched the local copies by hash. No complete official 16.3 directory of the same build was available, so a cross-version diff cannot identify exactly which files the packager removed.

- The package aimed to reduce network access, pop-ups and extra components while retaining local desktop input, settings, skins, symbols and cell dictionary installation. Cloud candidates, accounts and dictionary sync were outside the base feature set. An add-on restored some features. The instructions described binary changes to older programs and resources; this 16.11 setup does not reuse them.
- An option prevented SGTool from staying resident; it did **not** remove SGTool. The tool still handled settings, IME management, symbols, skins and `.scel` imports. Disabling residency removed some shortcuts. The 16.3 deployment still contained about 15 MiB of SGTool, settings, context menu and on-screen keyboard resources, compression libraries and dictionary tools. Not all of them serve the pinyin engine.
- The package distinguished the single-file edition from an archive with extra dictionaries. No `.scel` in the deployed version directory does not imply a lack of built-in or personal dictionaries. Do not remove newer bigram files based on the old layout or copy the newer `Data` tree over an old prefix. The old installer also wrote default user settings and triggered dictionary conversion. It is not a migration script.
