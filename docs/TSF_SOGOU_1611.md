# 官网搜狗 16.11：在未修改的 Wine 上运行 TSF host

适用于 `tsf-backend` 衍生分支的 x64 Rust host，实测 Windows 版搜狗拼音 16.11.0.6387、Wine staging 11.5。**不需要修改 Wine、复制 Windows 系统 DLL、手工写入 COM 注册表或让搜狗的 TIP 注册成功。** 这条路径只在本进程托管指定的 TIP，不会把它安装成其它 Wine 应用可用的系统输入法。

For a dedicated x64 Wine service, see the [offline runtime, optional settings and validation limits](TSF_SOGOU_1611_SLIM.md). The instructions below use the full official installation as a baseline.

## 构建和运行

1. 在隔离网络、独立显示器（例如 Xvfb）和新建的 64 位 Wine 前缀中使用官方安装包。测试环境使用中文 locale，仅允许 loopback，未复用旧版搜狗的数据。测试安装包 SHA-256 为 `dd07708de02883dc155cccb7bc61f44bd9bdad635bc7ae87930b7f804891d743`。不分发输入法二进制。
2. 原版 Wine 的 `RegisterProfile` 尚未实现，安装程序可能报错后回滚 TSF 注册。确认 `C:\windows\system32\SogouTSF.ime` 为 x64、版本正确，配套程序和词库均已安装。版本目录里的 32 位 `SogouTSF.dll` 是语言栏组件，不能替代 TIP。
3. Prepare the [Linux host](SETUP_AND_USAGE.md#1-build-the-linux-host) in `src/ime-grpc-host-v2` and mount the full `target/host` (or `make BITS=64` `target/host64`) single-ELF bundle at `/app` in the isolated namespace. Use one provisioned prefix and endpoint per engine. Earlier EXE results do not imply Winelib coverage for all versions.

```sh
make
cargo build --locked --example tsf_probe
```

在上述隔离环境中执行。示例中的 `/app` 表示只读挂载编译产物的目录。明确指定 DLL 路径和 CLSID，未注册时通过 `DllGetClassObject` 激活。`--tsf-ui-less` 使应用接管候选 UI，宿主窗口默认隐藏。

```sh
/app/ime-host --ime-type tsf \
  --tip-clsid '{E7EA138E-69F8-11D7-A6EA-00065B844310}' \
  --tip-dll 'C:\windows\system32\SogouTSF.ime' --tsf-ui-less
```

Mount the separately built `target/debug/examples/tsf_probe` as `/app/tsf_probe`. Run the probe from another terminal in the same isolated network namespace. It connects to `127.0.0.1:50051`. With the [service account firewall rules](SETUP_AND_USAGE.md#network-isolation-iptables), use a different user for the probe and gRPC tests: the service user cannot initiate IPv4 loopback connections. `<` means Backspace and `!` means Escape.

```sh
/app/tsf_probe --strict 'nihao ' nihao2 'ni<!' 'nihao shijie '
```

### Multiline input

Use a dedicated Wine prefix, desktop and clipboard. With x64 Wine Staging 12.0-rc3, leave `DISPLAY` and `WAYLAND_DISPLAY` unset or empty on the **server**. When creating a desktop EDIT fails, the host can use the message-only EDIT without `--show-window`. A hidden top-level window on a graphical desktop does not automatically take focus. On a private virtual display only, use `--show-window` to opt into a visible editor. Wine can filter Unix variables such as `WAYLAND_DISPLAY` from its Windows environment; do not rely on them to enforce isolation. Never share the service desktop or clipboard with a daily session.

For UI-less Sogou without `--show-window` or `--tsf-wine-compat`, an idle worker can keep its thread and activated TIP after verified teardown. The next session gets a new native document and store, not the previous preedit or delivery slot. The first document uses the normal focus path. Later documents on the same worker use explicit native focus instead of retaining more HWND association entries, and omit the additional proxy `ITfThreadMgrEventSink::OnSetFocus` notification. Other profiles do not use this exception. Check incomplete input and an undelivered commit against a still-composing peer with `--ignored --exact reopened_session_gets_a_clean_document_not_just_an_empty_snapshot` in `test_grpc_candidates`.

Run `/app/tsf_probe --strict` for the full sequence. For a cold start or two interleaved sessions, run the build-specific regression against a fresh isolated 16.11.0.6387 host:

```sh
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- \
  --ignored --exact sogou_multiline_commit_follows_the_confirming_session
```

The system phrase dictionary loads asynchronously. An early `banben` menu may have a different second item and will not necessarily refresh. Only the regression cancels and retypes, allowing five seconds for both menus to offer the version label. The server neither sleeps for the dictionary nor sends warm-up keys.

Run the following Windows library tests individually under Wine in the same kind of isolated headless prefix, with no running service:

- `--ignored --exact win_tsf::worker::tests::unavailable_editor_preserves_composition` temporarily disables one session's EDIT and checks that the key is refused without ending the composition, then re-enables the EDIT and confirms normally.
- `--ignored --exact win_tsf::worker::tests::document_pumps_wait_for_the_active_job` holds the desktop permit to simulate a job whose RPC was cancelled and checks that neither opening nor destroying another document can bypass it.

## 宿主补齐的行为

- 代理记录成功的 `Activate`/`ActivateEx`，仅在 `GetActiveFlags` 返回 `E_NOTIMPL` 时从本地激活状态得出标志。应用通过 `ITfSource` 订阅 `ITfUIElementSink`，选择 `pbShow=FALSE`。实测线程标志为 `0x80000004`，未注册 TIP 激活为 `0x0c`（UI-less + COM-less）。
- 保留 Wine 的线程管理器、原生文档/上下文栈、外层编辑锁和 compartment。原生 `ITfContext` 缺少 `ITfContextComposition` 时，`host_context.rs` 在原生 Push 后向 TIP 提供单文档视图。相同 client 的同步嵌套编辑共享外层 grant，避免覆盖 Wine 的单个当前 session；不允许从读锁升级到写锁。
- `TS_DEFAULT_SELECTION` 和索引 0 都是有效选区。`ITfRangeACP` 的副本拥有独立端点，但引用同一 UTF-16 文档：文本替换时更新所有存活范围。否则 `nihao` 只会留下首字母，取消后也可能残留旧文本。
- `ITfContextView` 将位置和 HWND 请求转交给 TextStore。上下文支持订阅 `ITfTextLayoutSink`，在最外层编辑结束后发出 `TF_LC_CHANGE`。没有这一层时只看到无效 ID 的 UI 更新；补齐后可见 `BeginUIElement`、`UpdateUIElement` 和 `EndUIElement`。候选来自 `ITfCandidateListUIElement::GetString`，不依赖截屏或私有消息。

## 会话、翻页和鼠标选择

同一个搜狗 TIP 切换 `ITfDocumentMgr` 和活动上下文后仍可能把两个文档的输入拼成 `nishihao`。每个 gRPC session 因此独占一条 STA 线程、一个 TIP 实例、一个文档和一组 UI 元素。线程间仅发送请求和结果，窗口消息、COM 调用、解除焦点和停用 TIP 都在所属 STA 执行。首个实例在服务启动时预热；最多同时打开 32 个会话，客户端用完要调用 `DestroySession`。这隔离的是编辑状态，不是词库或用户配置。

- `SelectCandidateOnCurrentPage` 的索引相对于当前可见页。有 `ITfCandidateListUIElementBehavior` 时优先使用它。搜狗 16.11 不提供此接口，宿主用方向键逐项移动，检查仍为同一候选对象、同一页、同一组合且真实高亮按预期变化，再按空格确认。不会把索引转换为数字键，也不把候选标签当作提交。完整上屏以 TextStore 或专用 EDIT 实际写入为准；部分选词可以留下未完成的组合。
- 候选表提供完整页边界时按其切片；搜狗只提供当前页，`GetCurrentPage()` 始终为 0，因此按会话记录翻页前后候选变化。实测 `ni` 每页 5 项，PageDown / PageUp、`=` / `-` 都在页码 0 和 1 间往返。向前翻页无变化或出现较短尾页时才推断末页；不预先探测全部页面。
- Rime 侧使用 `4b42fbb` 的选择和清空通知。必须同时重新构建并加载本分支的 `rime-remote` 插件；旧插件不会把鼠标点击发送给服务端。

在隔离环境中启动隐藏窗口的 TSF 服务后，从同一网络命名空间运行：

```sh
GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --locked --test test_grpc_candidates -- --nocapture
```

覆盖关闭其它会话、待取提交隔离、真实高亮和翻页、越界选择、V 模式末页及选择、两个未完成组合交替续写。测试使用实时输入法，会影响测试前缀中的词频。不要连接日常服务。

## 验收和边界

- `--strict` 检查按键是否被处理、每步拼音和非空候选、选中项与上屏是否匹配、退格和取消，以及再次读取是否为空。`--commits` 仅检查上屏路径。整页标签都统一附带单个 ASCII 展示空格时，RPC 菜单去掉这一个空格。版本号标签仍有省略号。提交内容不做此处理。
- 实测 `nihao ` → `你好`，`nihao2` → 当时的第二项 `👋`，`ni<!` → `ni` 退回 `n` 再清空且不上屏。同一会话 `nihao shijie ` 先后提交 `你好` 和 `世界`。候选顺序可能因词库发生变化。
- `banben2` displays an abbreviated version label but leaves an empty TextStore on confirmation. The TIP sends Shift+Insert. TSF document focus alone cannot route it: the host restores Win32 focus to the confirming session's EDIT and checks focus before and after dispatch. Only text actually inserted during that key can supplement an empty TextStore. The host does not read the clipboard, inject paste keys or synthesize the result.
- GTK3 → Fcitx 5.1.12 → fcitx5-rime 5.1.10 → librime 1.13.1 → rime-remote 实测：鼠标点击 `nihao` 第二项后可接着输入 `shijie `，得到当次第二项加“世界”；`ni` 第二页点第三项得到“逆”，`v123` 点 `b` 得到“壹佰贰拾叁”。还验证了键盘退格、取消、数字选词、中文标点和 V 模式计算。
- **gRPC 会话隔离不等于 GTK 切窗续写。** 本机 Fcitx5-Rime 默认 `InputState=All` 复用一个会话。沙箱内将 `conf/rime.conf` 设为 `InputState=No` 后，两窗口各有独立会话，但失焦仍会清空 Rime 组合并向后端发送 Escape。`PreeditMode=Composing text` 时 GTK 会留下原始拼音，`PreeditMode=Do not show` 可避免这一点，但都不会自动恢复组合。不要忽略客户端发出的清空请求来模拟恢复。
- 旧 `test_grpc_punctuation` 只对首个“你好”作断言。直连时仅按下 Shift 不会提交 `ssh`，残留组合会影响后续 `1..`，修改前后均可复现。不能把该测试的退出码当成所有标点场景通过。
- 这是针对实际调用路径的有限适配，不是完整 TSF。范围属性按精确区间保存，富文本、单个 TIP 内多个同时活动文档、多个前台编辑器同时粘贴及异步重入不在验收范围。未验证其它 TIP 和原生 Windows。
