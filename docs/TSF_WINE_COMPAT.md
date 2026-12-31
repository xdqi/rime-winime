# 微信输入法与 Google 日文输入法：Wine TSF 宿主兼容模式

实测 x64 Wine Staging 12.0-rc3、微信输入法 3.0.5.10、Google Japanese Input 3.35.6350.0。使用独立 Wine 前缀、隔离显示和仅 loopback 的网络环境。宿主默认隐藏，测试不需要前台 EDIT。

`--tsf-wine-compat` (`GRPC_TSF_WINE_COMPAT=true`) is an opt-in host option, not a Wine setting. It is available in the native x64 Winelib bundle and the x64 Windows EXE. The direct host rejects IMM, WoW64 and other TIP CLSIDs in this mode. `--tsf-ui-less` separately requests application-managed candidate UI. Leave compatibility off for [Sogou 16.11](TSF_SOGOU_1611.md).

## 启动与验证

Prepare the [Linux host](SETUP_AND_USAGE.md#1-build-the-linux-host) in `src/ime-grpc-host-v2` and mount the full `target/host64` bundle at `/app` in the isolated namespace. Use one provisioned prefix and endpoint per engine. Use a private, headless Wine desktop and loopback-only networking. Keep the entire installed engine available, including the WeType core and its server or the Japanese converter. These examples use trusted explicit x64 DLLs, not TIP name resolution.

```sh
# 微信输入法，中文环境。使用 x64 TIP，不是 ARM64 的 wetype_tip.dll。
/app/ime-host --ime-type tsf --tsf-ui-less --tsf-wine-compat \
  --tip-clsid '{86598FB9-66A2-463E-B9C2-AEB906D477AD}' \
  --tip-dll 'C:\Program Files\Tencent\WeType\3.0.5.10\wetype_tip_x64.dll'

# Google 日文输入法，日文环境。
/app/ime-host --ime-type tsf --tsf-ui-less --tsf-wine-compat \
  --tip-clsid '{D5A86FD5-5308-47EA-AD16-9C4EB160EC3C}' \
  --tip-dll 'C:\Program Files (x86)\Google\Google Japanese Input\GoogleIMEJaTIP64.dll'
```

在同一隔离网络下运行与服务对应的一条 Linux 测试。用独立测试词库，候选排序会随使用改变。

```sh
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact wetype_mouse_confirmation_clears_the_native_engine
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact japanese_conversion_replaces_the_same_composition
```

For the Google Japanese Input 3.35 UI-less selection cases, run **one** command per fresh isolated host and dictionary, inside its loopback namespace. Each case first types `.` and presses Return to commit `。`, then enters `nihonn` and presses Space twice. The preceding punctuation is test input, not an activation step for clients. The fresh test dictionary exposes nine items per page on the first two pages, with zero-based highlights 1 and 0 respectively. These are fixture expectations, not a page-size policy for other IMEs.

```sh
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact japanese_return_commits_the_highlight
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact japanese_highlight_click_can_be_cancelled
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact japanese_click_preserves_the_next_conversion
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact japanese_second_page_click_waits_for_return
```

In this fixture, Return with the list open commits the highlighted item. A valid selection RPC instead returns `success=true`, closes the list and leaves an editable conversion, even for the current highlight. Older hosts can return `false` for the same edit. Two Escapes cancel it. Choosing `二本` then typing `toukyou` and Space keeps `二本東京` in preedit until Return. On page two an out-of-range index must leave the context intact; selecting the second item changes preedit, and a separate Return commits it once. Check `GetCommit` and then `GetContext` even on `success=false`. Do not retry, insert the display label or automatically send Return.

### Direct Winelib checks and limits

The native x64 path was exercised through the Linux v2 client, with both flags and the explicit DLLs above. The WeType test checks `nihao`, selection of the second candidate, one commit of the selected text, an empty document and `shijie` + Space → `世界`. Candidate ranking is dictionary-dependent. The five Japanese tests cover conversion, Return, cancellation, continuation and the second page. These checks are not Windows hardware tests or a guarantee for other versions.

For a separate last-close check, run the matching command on a new isolated host. Each test opens and closes three documents in sequence, not concurrently:

```sh
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact wetype_reopens_after_last_close
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --ignored --exact japanese_reopens_after_last_close
```

Check the service log separately from the client result. Google Japanese Input 3.35 retained `GetSelection` ranges after TIP deactivation (29 in the conversion test, 12 per `nihonn` session in the last-close test). The direct x64 host now disconnects these selection handles at document close. In the three-document test, live editors and internal selection anchors both returned to zero at each worker join, while outstanding public handles grew from 12 to 24 to 36. `TSF disconnected selection anchors` reports detached anchors, not completed COM releases. Other outstanding object types can still trigger `TSF retained document references`. Input correctness and a clean process exit do **not** establish bounded memory use for a long-running service. WeType's two-second first-start grace is not a readiness handshake. Keep to one active document. Headless runs included failures before listen as well as a host fail-fast during a subsequent open, even though other runs completed all three conversions. Wine also reported an independent write fault in `wetype_update.exe` with both hosts. Do not attribute every fault in the shared log to the RPC owner. A joined host does not prove vendor helpers exited or saved their state.

## 兼容范围

Wine 12.0-rc3 的 `TF_CreateCategoryMgr` 和 `TF_CreateLangBarItemMgr` 入口不能满足这两款 TIP 的激活需求。兼容模式在创建 TIP 后、激活前，仅在当前进程内调整已知 TIP 模块的导入绑定。Google 直接导入两个工厂；微信动态查询系统 MSCTF，宿主对这两个名字返回兼容实现，其余查询交还原有 Win32 接口。类别管理器由 Wine 的 COM 类提供，语言栏管理器使用当前 STA 的宿主代理。最后一个使用者销毁时恢复绑定。不替换系统或前缀 DLL，不写入输入法文件，不修改 ntdll。版本不匹配或无法唯一识别绑定时应停止初始化，而不是继续调用缺失的入口。

- **微信**：初次监听前等待约 2 秒，让首个 STA 处理消息，降低外部引擎冷启动丢键的概率；这不是引擎就绪握手。实测 `nihao` 对应预编辑 `ni'hao`，空格上屏“你好”，点击第二候选后继续输入 `shijie` 得到“👋世界”。微信 `Finalize` 会残留前一段拼音，因此按原生方向键逐步检查高亮后用空格确认，不重试已经执行的选择。
- **微信限制**：当前按单活动会话使用。两条独立线程交替输入时，原有会话的 `ni` 可能丢失，续写只得到 `hao`；另一例中后续确认未返回原应提交的“是”。`v123` 也未产生搜狗式候选菜单。搜狗的四条共用回归在微信上仅翻页和高亮选择通过。不要把每个会话独立的 COM 对象当作外部引擎也已隔离的证据。
- **Google**：在线程级打开输入模式，保留同一组合，支持 `FindComposition` 的空范围查询。`nihonn` → `にほん` → 空格 `日本` → 回车提交；再次空格时可读候选。鼠标选择「二本」后仍可继续组合，回车才提交「二本東京」。不把候选标签或组合消失视为已上屏。

若全新前缀出现 `0x80040154`，先确保 `wineboot` 完成且 `wineserver -w` 已让注册表写回。检查 `TF_ThreadMgr` 的 `InprocServer32` 指向 `C:\windows\system32\msctf.dll`，而非旧备份。不要在 Wine 运行目录内保存 DLL 备份，包校验不会报告额外文件。
