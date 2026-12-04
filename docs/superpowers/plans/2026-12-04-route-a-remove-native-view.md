# Route A 实施计划与详细技术文档：移除 `native-view` 并统一为 Rust VT + WebView `termgrid`

- **分支**：`feat/route-a-remove-native-view`（基于 `main` / `v0.4.0` `95cd9db`）
- **Worktree 路径**：`/home/ioe/.gemini/antigravity/worktrees/tabby_refactor/route-a-remove-native-view`
- **日期**：2026-12-04
- **状态**：已完成代码实施与主门禁验证（注：保留了 `termgrid/webviewDrawBarrier.ts` 及其单测用于纯 WebView 首帧绘制就绪等待 `waitForInitialDraw()`）

---

## 1. 背景、目标与架构决策（Route A）

### 1.1 决策结论

AeroTab 终端渲染架构全面收口为 **Route A**：

- **默认与主渲染管线**：**Rust VT (`alacritty_terminal` / `src-tauri/src/terminal/engine/`) + WebView `termgrid` (`apps/ui/src/lib/termgrid/`，优先 `WebGL + GlyphAtlas`，自动/可选 `Canvas2D` 回退)**。
- **彻底移除范围**：删除 OS 原生子窗口栈 `native-view`（`src-tauri/src/terminal/native_host/`）以及围绕它的跨进程/跨句柄几何同步、遮挡 `MutationObserver`、双向事务回滚、焦点接力、剪贴板事件回传、Win32/GTK E2E 注入 Harness 与构建 feature `native-view`。
- **明确保留回退**：保留 `xterm.js` 回退路径（`dom` / `canvas` / `webgl`），特别是 **Windows 窗口透明度 `<100%` 时自动切换 `xterm-dom` (`allowTransparency: true`)** 的能力以及用户在设置中手动选择旧版渲染器的入口。

### 1.2 性能基线与架构依据

- **吞吐基准实测**（Debug 构建运行 `cargo run -p aerotab-bench -- term-throughput`）：
  - 终端吞吐达到 **238,906 lines/s**（基准阈值 `>= 500 lines/s`）；
  - `frame_build` 中位耗时 **0.24 ms**、P95 **0.35 ms**、最大 **0.39 ms**。
  - 这证明性能核心在共享的 Rust VT 帧生成器与 WebView `termgrid` 差量帧/GlyphAtlas 渲染，而非 OS 原生子窗口叠加层。
- **双轨维护失衡**：
  - `native-view` 在 macOS 上本就处于禁用状态（`src-tauri/src/terminal/native_host/capabilities.rs`），在 `aerotab-web`（Browser 模式）不可用，仅在 Windows/Linux 桌面端部分工作；
  - 却为此维护约 9,000+ 行平台 GPU / Win32 HWND / GTK 子窗口代码（`wgpu`、`glyphon`、`pollster`、`gtk`、`glib`、`glow`、`webkit2gtk`、`objc2*`）与 30+ 个前后端状态协同/防护文件。

### 1.3 预期收益

1. **Rust 代码净减 ~9,600+ 行**：删除 `src-tauri/src/terminal/native_host/`（17 个文件，8,026 行）、`src-tauri/src/windows_ui_e2e.{rs,js}`（220 行）及 `src-tauri/src/bin/aerotab-app.rs` 中约 1,550 行命令/E2E/钩子代码。
2. **前端精简 ~30+ 文件**：删除 12 个纯 `native-view` 运行时辅助模块及 ~26 个相关前端单测文件；`NativeTerminalView.svelte`（1,036 行）预计瘦身至 ~350–450 行，消除绝大部分脆弱的状态切换边界。
3. **Cargo 依赖与 CI 显著瘦身**：移除 `wgpu`、`glyphon`、`pollster`、`objc2`、`objc2-foundation`、`objc2-app-kit`、`gtk`、`glib`、`glow`、`webkit2gtk` 与 `tauri/unstable`，桌面端不再依赖 Tauri `unstable` feature。
4. **交互稳定性提升**：彻底消除因原生子窗口覆盖 WebView 引起的模态弹窗遮挡失效、浮动面板降级闪切、Alt-Tab/子句柄抢焦点、剪贴板快捷键双份处理等跨层 Bug 来源。

---

## 2. 明确的非目标与必须保留的组件（护栏清单）

执行任何阶段前，必须严格遵守以下 **11 项护栏**，严禁误删或破坏：

1. **`src-tauri/src/terminal/engine/`（Rust VT 引擎）**：Route A 核心，保持原样不动。
2. **`apps/ui/src/lib/termgrid/` 核心 WebView 渲染器**：
   - 保留 `webgl.ts`、`glyphAtlas.ts`、`canvas2d.ts`、`frame.ts`、`palette.ts`、`fontMetrics.ts`、`cellStyle.ts`、`keyEncoder.ts`、`mouseEncoder.ts`、`renderer.ts`、`tauriChannel.ts`、`resizeDiagnostics.ts`，以及 `controller.ts` 中的 WebView 渲染/输入/选区/滚动路径。
   - **保持 `NativeTerminalView.svelte` 组件文件名不改名**，仅剥离内部 `native-surface` / `nativeViewHost` / `transaction` / `occlusion` 逻辑，避免无谓的组件重命名 diff。
3. **`xterm.js` 回退路径**：`TerminalPane.svelte` 中 `dom` / `canvas` / `webgl` 分支，以及 Windows `<100%` 透明窗口自动切换 `dom` + `allowTransparency` 的行为必须完整保留。
4. **`src-tauri/src/native_terminal/` 与 `apps/ui/src/lib/nativeTerminal.ts`**：用于启动外部独立终端（Alacritty / Kitty / Ghostty detached 或 embed）及 `nativeTerminal.*` RPC，与 `native-view`（内置 OS 子窗口渲染）**完全无关，严禁误删**。
5. **`src-tauri/src/bin/aerotab-app.rs` 中的 `mod focus_guard` 与 `apps/ui/src/lib/desktopFocus.ts`**：
   - 实查确认 `focus_guard`（Win32 outer frame `SetWindowSubclass` + `AeroTabRestoreWebviewFocus` 消息 + `LAST_EMIT` 去重）主要修复 Windows Tauri/WebView2 Alt-Tab 返回时外框持焦点导致 WebView2 键盘假死、以及反复 `LostFocus`/`GotFocus` 撕裂 CJK IME 组合窗的问题。
   - 对纯 WebView2 模式同样必不可少！**必须保留**（仅可清理注释或日志中残余的 native child 描述）。
6. **`third_party/tao`（根 `Cargo.toml` `[patch.crates-io]`）**：修复 `tao 0.35.2` Windows 键盘重入死锁问题，与 `native-view` 无绑定，Route A 暂予保留（待未来上游升级 `tao >= 0.36` 时另行评估）。
7. **底层平台 Crate 保留/清理边界**：
   - `windows`：**保留**（仍被 `ssh/pageant.rs`、`native_terminal/embed.rs`、`aerotab-app.rs` 使用）。
   - `windows-sys`：**保留**（仍被 `aerotab-app.rs` 的 `mod focus_guard` 使用）。
   - `raw-window-handle`：**保留**（仍被 `aerotab-app.rs` 窗口句柄提取使用）。
   - `x11rb`：当前 `src-tauri/src`（`native_host` 之外）无直接引用（仅 `src-tauri/Cargo.toml:109` 声明），可在 Phase 1 移除并通过 `cargo check --features desktop` 验证。
8. **`preparePasteText` 粘贴规范化函数**：
   - 当前寄存在 `apps/ui/src/lib/nativePasteBridge.ts:43-63`，被 `TerminalPane.svelte` 常规 WebView 粘贴路径调用（CRLF→LF 归一化、尾随空格裁剪、单行展平、>200 字符多行粘贴确认）。
   - 删除 `nativePasteBridge.ts` 前**必须先抽出**纯函数 `preparePasteText(raw, policy)` 到 `apps/ui/src/lib/terminalPaste.ts`（去掉 `valid`、`tracePaste`、`sanitizeNativePaste` 耦合），并配套迁移精简单测 `terminalPaste.test.mjs`。
9. **`apps/ui/src/lib/modalFocus.ts`**：保留模态框焦点守护（`isModalOverlayActive`、`isOverlayBlockingInput`、`scheduleModalFieldFocus`），仅移除其中的 `waitForNativeOsFocusHandoff` 导入与调用；保留 `focusWebviewDesktop()`。
10. **通用 Windows 冒烟/布局测试**：`apps/ui/src/lib/windowsSmoke.test.mjs`、`apps/ui/src/lib/windowsUiRegression.test.mjs`、`apps/ui/src/lib/workbench.blockers.test.mjs` 不依赖 `native-view`，**必须保留**。
11. **与主工作区未提交重构的合并关系**：
    - 当前主工作区 `/home/ioe/projects/tabby_refactor` 存有未提交的 Step 2（删除 5 个空 Cargo feature 与 4 个 spike 目录）与 Step 3A（`commands.rs` 拆分为 `src-tauri/src/commands/*`）。
    - 本 worktree 从 `main` (`95cd9db`) 干净拉出，二者改动面基本正交，仅在 `src-tauri/Cargo.toml` 末尾 `[features]` 处邻近，后续 merge/rebase 时保留双删结果并重新生成 `Cargo.lock` 即可。

---

## 3. 完整受影响文件清单（Delete / Modify / Keep）

### 3.1 Phase 1：CI、构建脚本与 Cargo 配置

| 操作 | 文件路径 | 精确变更内容 |
| :--- | :--- | :--- |
| Modify | `src-tauri/Cargo.toml` | 删除 `[features]` 中 `native-view = [...]`；删除 `[target.'cfg(windows)'.dependencies]` 下的 `wgpu`、`glyphon`、`pollster`；删除整段 `[target.'cfg(target_os = "macos")'.dependencies]`（仅含 `objc2*`、`wgpu`、`glyphon`、`pollster`）；删除 `[target.'cfg(target_os = "linux")'.dependencies]` 下的 `x11rb`、`gtk`、`glib`、`glow`、`webkit2gtk`（若整个 Linux target 块为空则一并删除）。**保留** `desktop`、`alacritty_terminal`、`raw-window-handle`、`windows`、`windows-sys`。 |
| Modify | `.github/workflows/ci.yml` | 第 148 行：`cargo tauri build --bundles deb --features native-view` → `cargo tauri build --bundles deb --features desktop`；第 153 行：`cargo tauri build --bundles nsis --features native-view` → `cargo tauri build --bundles nsis --features desktop`。 |
| Modify | `tools/build-windows-xwin.sh` | 第 27 行：`--features native-view` 改为 `--features desktop`（或省略以使用 default feature `desktop`）。 |
| Update | `Cargo.lock` | 删除不再依赖的 crate 条目（执行 `cargo check --features desktop` 自动刷新或确认 diff 干净）。 |

### 3.2 Phase 2：Rust 后端、原生宿主与 E2E Harness 移除

| 操作 | 文件路径 | 精确变更内容 |
| :--- | :--- | :--- |
| Delete | `src-tauri/src/terminal/native_host/` | 整目录删除（全部 17 个文件，8,026 行，含 `capabilities.rs`、`macos_policy.rs`、`windows_policy.rs`、`shortcut.rs` 等）。 |
| Delete | `src-tauri/src/windows_ui_e2e.rs` | 删除（150 行，仅调试 `NativeHost` 的 Windows UI E2E 命令）。 |
| Delete | `src-tauri/src/windows_ui_e2e.js` | 删除（70 行，注入 WebView 执行原生视图验收的脚本）。 |
| Modify | `src-tauri/src/terminal/mod.rs` | 删除第 12–15 行：`#[cfg(feature = "native-view")] pub mod native_host;` 与 `#[path = "native_host/capabilities.rs"] pub mod native_view_capabilities;`。 |
| Modify | `src-tauri/src/bin/aerotab-app.rs` | 1. 第 50–54 行：删除 `windows_ui_e2e` 模块声明与 `use windows_ui_e2e::windows_native_e2e;`。<br>2. 第 742–893 行：清理 `rpc()` 与 `terminal_frames()` 内所有 `#[cfg(all(debug_assertions, feature = "native-view", ...))]` E2E 统计与 barrier 注入（`E2E_WRITE_COUNT`、`E2E_CORE_CALLS`、`windows_ui_e2e::*`、`E2E_ACK_BARRIER`、`E2E_WEBVIEW_CAPTURES`、`E2E_SNAPSHOT_FAULT`、`E2E_CHANNELS`、`E2E_SESSION_CHANNELS`）。<br>3. 第 905–2413 行：整段删除 `native_main`、`native_view_capabilities`、`native_caller`、`native_view_attach`、`native_view_update`、`native_view_detach`、`native_view_focus`、`native_view_state`、`start_windows_native_host_smoke`、`start_native_host_smoke`、`take_key_arm`、`wait_writer_barrier`、`writer_barrier_real_async_lifecycle`、`ack_barrier_matches`、`inject_e2e_gdk`、`native_ui_e2e_report`、`native_ui_e2e_paste`、`native_ui_e2e_buffer`、`snapshot_fault_matching_once_and_transparency`、`start_native_ui_e2e`、`observe_native_ui_e2e` 及 `E2E_*` 静态状态。<br>4. 第 3026–3096、3248–3275 行：删除 `main()` 中所有 `#[cfg(all(..., feature = "native-view", ...))]` 初始化、smoke 与 E2E 启动钩子。<br>5. 第 3365–3383 行：从 `tauri::generate_handler![]` 中移除 `native_view_capabilities`、`windows_native_e2e`、`native_ui_e2e_*`、`native_view_focus`、`native_view_attach`、`native_view_update`、`native_view_detach`、`native_view_state`。<br>6. **保留** `mod focus_guard`（第 130–555 行）、`desktop_focus_webview`、`desktop_focus_trace`、`terminal_frames`、`run_isolated_smoke`、`local_*` / `pick_*` / `session_info` / `runtime_diagnostic_snapshot`。 |

### 3.3 Phase 3：前端 UI、组件与状态机精简

#### 3.3.1 先行抽取与新增文件
| 操作 | 文件路径 | 精确变更内容 |
| :--- | :--- | :--- |
| Add | `apps/ui/src/lib/terminalPaste.ts` | 从 `nativePasteBridge.ts` 抽取纯函数 `preparePasteText(raw, policy)`，保留 CRLF→LF 归一化、`trim`、`flatten` 与 `warn`（>200 字符且含换行触发确认）逻辑；不引入任何 native trace 或 `sanitizeNativePaste`。 |

#### 3.3.2 直接删除的前端辅助模块（共 12 个）
| 操作 | 文件路径 | 作用说明（移除原因） |
| :--- | :--- | :--- |
| Delete | `apps/ui/src/lib/nativeViewHost.ts` | OS 原生宿主 RPC 封装、几何计算、`NATIVE_VIEW_OCCLUSION_EVENT` |
| Delete | `apps/ui/src/lib/nativeViewTransaction.ts` | native-surface 双向事务状态机与回滚 |
| Delete | `apps/ui/src/lib/nativeFocusHandoff.ts` | WebView 与 OS 原生子窗口焦点接力等待器 |
| Delete | `apps/ui/src/lib/nativePasteBridge.ts` | HWND 粘贴事件网关与 font delta 监听（`preparePasteText` 已抽至 `terminalPaste.ts`） |
| Delete | `apps/ui/src/lib/nativePasteTrace.ts` | 原生粘贴诊断环形缓冲 |
| Delete | `apps/ui/src/lib/nativeActivation.ts` | 原生子窗口激活路由器 |
| Delete | `apps/ui/src/lib/nativeInputBridge.ts` | 原生子窗口反向输入队列与排空器 |
| Delete | `apps/ui/src/lib/nativeFloatFallback.ts` | 浮窗遮挡时的原生表面回退状态机 |
| Delete | `apps/ui/src/lib/paneLayoutBarrier.ts` | 原生表面几何同步前等待布局稳定屏障 |
| Delete | `apps/ui/src/lib/terminalViewChoice.ts` | 每窗格 `native-surface` / `native` 切换策略与能力探测 |
| Delete | `apps/ui/src/lib/viewCausalTrace.ts` | 原生视图与事务因果日志缓冲 |
| Delete | `apps/ui/src/lib/termgrid/webviewDrawBarrier.ts` | native ↔ WebView 切换期绘制确认屏障 |

#### 3.3.3 修改核心前端模块与组件
| 操作 | 文件路径 | 精确变更内容 |
| :--- | :--- | :--- |
| Modify | `apps/ui/src/lib/termgrid/controller.ts` | 移除 `opts.nativeSurface`、`stagingWebview`、`webviewHandoff`、`webviewDrawBarrier`、`nativePaste` 授权分支、`tracePaste`/`traceView` 调用；保留 WebView `WebGL + GlyphAtlas` / `Canvas2D` 渲染、resize 诊断、滚动、选区、键鼠编码与 `tauriChannel` 订阅。 |
| Modify | `apps/ui/src/lib/termgrid/index.ts` | 移除 `webviewDrawBarrier` 或 `nativeSurface` 相关类型/导出（如有）。 |
| Modify | `apps/ui/src/components/NativeTerminalView.svelte` | 移除 `backend`、`occluded`、`writeNativeBytes`、`onNativePaste`、`onRecovered` props，以及 `hostAdapter`、`stagingNative`、`committedNative`、`reverseEpoch`、`pasteGate`、occlusion 监听、layout barrier、transaction 回滚、`NATIVE_INPUT_EVENT`/`NATIVE_FONT_DELTA_EVENT` 监听；保留 `<canvas>`、隐藏 `<textarea>`（IME/键盘输入）、滚动条轨道与拖拽、`NativeTerminalController` 挂载、尺寸同步与聚焦方法。 |
| Modify | `apps/ui/src/components/TerminalPane.svelte` | 1. 将 `preparePasteText` 导入改为 `../lib/terminalPaste`。<br>2. 删除 `rendererOverride` 中的 `'native-surface'` 选项、`nativeSurfaceOccluded` prop、`nativeBackend` state，以及 `nativeViewTransaction`/`viewCausalTrace` 导入与原生表面回滚逻辑。<br>3. 保留 `useNative`（Rust VT + WebView `termgrid`）与 `xterm.js`（`dom`/`canvas`/`webgl` + Windows 透明窗口 DOM 自动回退）。 |
| Modify | `apps/ui/src/components/PaneGrid.svelte` | 移除 `terminalViewChoices`、`nativeSurfaceOccluded` props，以及 `nativeActivationRouter`、`registerPaneLayoutBarrier` 调用。 |
| Modify | `apps/ui/src/App.svelte` | 1. 删除 `terminalViewChoices`、`nativeSurfaceBlocked`、`chooseTerminalView`、`native_view_capabilities` invoke、`completeNativeFocusHandoff`/`expectNativeFocusHandoff`、`listenNativeEvent`、`NATIVE_VIEW_OCCLUSION_EVENT`。<br>2. 删除 `MutationObserver` 中所有 `nativeViewOccluded` 与 `data-native-view-blocker` 探测逻辑（**保留 `syncAerotabOverlayMarker` / `document.body.dataset.modalOverlay`**，供 `modalFocus.ts` 判断弹窗状态）。<br>3. 移除资源工作区容器上的 `data-native-view-blocker` 属性。<br>4. Footer 状态栏：将原调用 `toggleTerminalFrontend()`（依赖 `native_view_capabilities` 在 `native-surface` 与 `native` 间切换）的交互改为只读指示徽标，展示当前活动窗格渲染模式（`native` / `xterm-*`）。 |
| Modify | `apps/ui/src/lib/terminalUi.svelte.ts` | `TerminalFrontendKind` 移除 `'native-surface'`，删除 `traceView` 导入与调用。 |
| Modify | `apps/ui/src/lib/terminalRendererSwitch.ts` | 删除 `traceView` 导入与调用，保留 settings reload 合并去抖逻辑。 |
| Modify | `apps/ui/src/lib/modalFocus.ts` | 删除 `waitForNativeOsFocusHandoff` 导入及 `scheduleModalFieldFocus` 中 `await waitForNativeOsFocusHandoff();`；保留 `focusWebviewDesktop()` 与延时重聚焦逻辑。 |
| Modify | `apps/ui/public/runtime-diagnostics.js` | 移除 `nativeOccluded` 字段及 `[data-native-view-blocker]` 选择器查询，保留 `[data-aerotab-modal], [data-aerotab-menu-open]`。 |
| Modify | `apps/ui/src/lib/i18n.svelte.ts` | 删除或简化 `app.footer.terminalFrontendToggle`（中英文第 186、1361 行），确保 footer 文案与只读指示一致（不再提及 "Native GPU ↔ WebView 兼容切换"）。 |

### 3.4 Phase 4：前端测试清理与更新

| 操作 | 文件路径 | 处理方式与理由 |
| :--- | :--- | :--- |
| Add | `apps/ui/src/lib/terminalPaste.test.mjs` | 新增精简单测，覆盖 `preparePasteText`（CRLF→LF、trim、flatten、大段多行确认弹窗审批/拒绝）。 |
| Delete | `apps/ui/src/lib/nativeActivation.test.mjs`<br>`apps/ui/src/lib/nativeDrawHarness.test.mjs`<br>`apps/ui/src/lib/nativeFloatFallback.test.mjs`<br>`apps/ui/src/lib/nativeFocusHandoff.test.mjs`<br>`apps/ui/src/lib/nativeInputBridge.test.mjs`<br>`apps/ui/src/lib/nativePasteBridge.test.mjs`<br>`apps/ui/src/lib/nativePasteHarness.test.mjs`<br>`apps/ui/src/lib/nativePasteTrace.test.mjs`<br>`apps/ui/src/lib/nativeReverseTransaction.test.mjs`<br>`apps/ui/src/lib/nativeShortcut.test.mjs`<br>`apps/ui/src/lib/nativeShortcutDom.test.mjs`<br>`apps/ui/src/lib/nativeSurfaceSync.test.mjs`<br>`apps/ui/src/lib/nativeViewFailure.test.mjs`<br>`apps/ui/src/lib/nativeViewHost.test.mjs`<br>`apps/ui/src/lib/nativeViewRollbackStatus.test.mjs`<br>`apps/ui/src/lib/nativeViewTransaction.test.mjs`<br>`apps/ui/src/lib/paneLayoutBarrier.test.mjs`<br>`apps/ui/src/lib/paneNativeFocus.test.mjs`<br>`apps/ui/src/lib/terminalViewChoice.test.mjs`<br>`apps/ui/src/lib/viewCausalTrace.test.mjs`<br>`apps/ui/src/lib/viewLayoutTrace.test.mjs`<br>`apps/ui/src/lib/viewPendingRace.test.mjs`<br>`apps/ui/src/lib/windowsNativeHarness.test.mjs`<br>`apps/ui/src/lib/termgrid/controller.nativePaste.test.mjs`<br>`apps/ui/src/lib/termgrid/controller.reverse.test.mjs`<br>`apps/ui/src/lib/termgrid/webviewDrawBarrier.test.mjs` | 删除上述 **26 个**仅测试 `native-view` 宿主/事务/注入/反向屏障的单测文件。 |
| Modify | `apps/ui/src/lib/workspaceNavigation.test.mjs` | 删除第 13–20 行关于 `data-native-view-blocker` 的断言；保留 `workspace-hidden`、`tabVisible`、`legacy transfer` 与 `focusActivePane` 保护测试。 |
| Modify | `apps/ui/src/lib/terminalRendererSwitch.test.mjs` | 删除 `nativeViewTransaction` 测试块（第 118 行附近）；保留 settings reload 竞态与合并测试。 |
| Modify | `apps/ui/tests/WorkbenchHarness.svelte` | 删除第 36 行 `data-native-view-blocker` 断言；保留 `NativeTerminalView` WebView 控制器在浮窗打开时的渲染、聚焦与键入验证。 |
| Check/Modify | `apps/ui/src/lib/desktopFocus.test.mjs`<br>`apps/ui/src/lib/paneWebviewFocus.browser.test.mjs`<br>`apps/ui/src/lib/sessionEndedHotkeys.test.mjs`<br>`apps/ui/src/lib/termgrid/controller.draw.test.mjs`<br>`apps/ui/src/lib/termgrid/controller.resize.test.mjs`<br>`apps/ui/src/lib/termgrid/controller.webviewFocus.test.mjs` | 执行全量测试，剔除其中对 `nativeSurface`/`nativeView` 的残留 stub，确保针对 WebView `termgrid` 的断言全部通过。 |
| Keep | `apps/ui/src/lib/windowsSmoke.test.mjs`<br>`apps/ui/src/lib/windowsUiRegression.test.mjs`<br>`apps/ui/src/lib/workbench.blockers.test.mjs` | 验证无任何 `native-view` 耦合，原样保留并通过测试。 |

### 3.5 Phase 5：文档与全量残留清理

| 操作 | 文件路径 | 精确变更内容 |
| :--- | :--- | :--- |
| Modify | `docs/architecture.md` | 更新第 60–62 行：移除 `native-surface` / `nativeViewHost` / 原生 GPU 切换事务描述，明确架构为 **Rust VT (`terminal::engine`) + WebView `termgrid`（WebGL+GlyphAtlas / Canvas2D）+ `xterm.js` 回退（Windows `<100%` 透明）**。 |
| Modify | `docs/release.md` | 更新第 17 行：移除 `native-surface drag path` 等 `native-view` 相关描述。 |
| Modify | `AGENTS.md` | 检查并清理任何过期的 `native-view` 说明；确认 `xterm.js` 透明说明与 `native_terminal`（外部终端）边界表述准确。 |

---

## 4. 分阶段实施顺序与门禁检查点（Commit Checkpoints）

建议在 worktree `/home/ioe/.gemini/antigravity/worktrees/tabby_refactor/route-a-remove-native-view` 内按以下 **5 个原子 Phase** 推进，每完成一个 Phase 运行门禁命令确认通过后再进入下一阶段：

### Phase 1：CI、构建脚本与 Cargo Feature 解绑
1. 修改 `.github/workflows/ci.yml` 与 `tools/build-windows-xwin.sh`，去掉 `--features native-view`，改用 `--features desktop`。
2. 暂不删除 Rust 源码前先确认脚本与工作流语法；或在与 Phase 2 合并提交前调整 `src-tauri/Cargo.toml`。
   > 注意：由于 `src-tauri/Cargo.toml` 移除 optional 依赖与 `native_view` feature 后，`src-tauri/src/terminal/mod.rs` 中的 `native_view_capabilities`（目前未加 `cfg` 门控！）会引用 `native_host/capabilities.rs`，因此 **Phase 1 的 Cargo.toml 依赖移除应紧接 Phase 2 代码移除后一起跑 `cargo check`**。

### Phase 2：Rust 后端移除 `native_host`、`windows_ui_e2e` 与 `aerotab-app.rs` 原生宿主页钩子
1. 删除 `src-tauri/src/terminal/native_host/`、`src-tauri/src/windows_ui_e2e.rs`、`src-tauri/src/windows_ui_e2e.js`。
2. 修改 `src-tauri/src/terminal/mod.rs`、`src-tauri/src/bin/aerotab-app.rs`、`src-tauri/Cargo.toml`。
3. **Phase 2 门禁命令**（在 worktree 根目录执行）：
   ```bash
   /home/ioe/.cargo/bin/cargo fmt --all
   /home/ioe/.cargo/bin/cargo fmt --all -- --check
   /home/ioe/.cargo/bin/cargo clippy --workspace --all-targets --features desktop -- -D warnings
   /home/ioe/.cargo/bin/cargo clippy -p aerotab-core --no-default-features --bin aerotab-web -- -D warnings
   /home/ioe/.cargo/bin/cargo test --lib --features desktop terminal:: -- --test-threads=1
   ```
4. **验收标准**：`desktop` 与 `aerotab-web` 均零警告编译通过，`terminal::*` 单测全绿，且 `git grep -n "native_host\|native-view\|native_view" src-tauri/` 为空。

### Phase 3：前端抽取 `terminalPaste.ts`、删除原生宿主页模块并瘦身组件
1. 新建 `apps/ui/src/lib/terminalPaste.ts` 并将 `TerminalPane.svelte` 的 `preparePasteText` 导入切换过去。
2. 简化 `apps/ui/src/lib/termgrid/controller.ts`（剥离 `nativeSurface`、`stagingWebview`、`webviewHandoff`、`webviewDrawBarrier`、`nativePaste`）。
3. 简化 `NativeTerminalView.svelte`、`TerminalPane.svelte`、`PaneGrid.svelte`、`App.svelte`、`modalFocus.ts`、`terminalUi.svelte.ts`、`terminalRendererSwitch.ts`、`runtime-diagnostics.js`、`i18n.svelte.ts`。
4. 删除 12 个废除的前端 `.ts` 辅助模块。
5. **Phase 3 门禁命令**（从 `apps/ui` 目录执行）：
   ```bash
   cd apps/ui && npm run check && npm run build
   ```
6. **验收标准**：`svelte-check` 0 errors / 0 warnings，`vite build` 成功生成产物，确认无任何已删模块的悬空 import。

### Phase 4：清理过期单测、补充 `terminalPaste.test.mjs` 并修复混合测试
1. 删除 26 个纯 `native-view` 测试文件。
2. 新增 `apps/ui/src/lib/terminalPaste.test.mjs`。
3. 更新 `workspaceNavigation.test.mjs`、`terminalRendererSwitch.test.mjs`、`WorkbenchHarness.svelte` 及 `termgrid/*.test.mjs` 等混合测试。
4. **Phase 4 门禁命令**（从 `apps/ui` 目录执行）：
   ```bash
   cd apps/ui && npm run check && npm run build
   cd apps/ui && node --test src/lib/*.test.mjs src/lib/termgrid/*.test.mjs
   ```
5. **验收标准**：所有剩余 `.test.mjs` 100% 通过（需注意：必须在 `cd apps/ui` 目录内运行，避免 Vite SSR 组件测试解析路径错误）。

### Phase 5：文档同步、全仓扫描与性能/打包终验
1. 更新 `docs/architecture.md`、`docs/release.md`、`AGENTS.md`。
2. 执行全仓关键词残留扫描：
   ```bash
   git grep -nE "native-view|native_view|native_host|native-surface|nativeSurface|nativeViewHost|data-native-view-blocker|windows_ui_e2e"
   ```
   确认仅存在合理的历史说明（如有必要），代码中为零残留（且 `src-tauri/src/native_terminal/` 完整健在）。
3. 运行吞吐基准回归：
   ```bash
   /home/ioe/.cargo/bin/cargo run -p aerotab-bench -- term-throughput
   ```
   确认吞吐与 `frame_build` 无明显退化。
4. （可选/发版前）验证交叉编译打包与 Windows 冒烟：
   ```bash
   ./tools/build-windows-xwin.sh
   ./tools/install-windows-smoke.sh
   ```

---

## 5. 全链路验收矩阵（Verification Matrix）

| 维度 | 验证项 / 命令 | 期望结果 |
| :--- | :--- | :--- |
| Rust 格式 | `/home/ioe/.cargo/bin/cargo fmt --all -- --check` | 退出码 0 |
| Rust Lint（桌面） | `/home/ioe/.cargo/bin/cargo clippy --workspace --all-targets --features desktop -- -D warnings` | workspace 0 warnings |
| Rust Lint（Web） | `/home/ioe/.cargo/bin/cargo clippy -p aerotab-core --no-default-features --bin aerotab-web -- -D warnings` | 0 warnings |
| Rust 单测 | `/home/ioe/.cargo/bin/cargo test --lib --features desktop terminal:: -- --test-threads=1` | 全部 PASS |
| 性能基准 | `/home/ioe/.cargo/bin/cargo run -p aerotab-bench -- term-throughput` | 保持高吞吐、低延迟，无退化 |
| 前端类型检查 | `cd apps/ui && npm run check` | 0 errors, 0 warnings |
| 前端构建 | `cd apps/ui && npm run build` | 构建成功 |
| 前端单测 | `cd apps/ui && node --test src/lib/*.test.mjs src/lib/termgrid/*.test.mjs` | 全部 PASS |
| 手工交互回归 | 1. 本地/SSH 会话输入、高速输出、滚轮与历史滚动条拖拽、选区复制<br>2. 多行/CRLF 文本粘贴触发确认框（>200 字符）与裁剪<br>3. 打开 Settings/Modal/CommandPalette 后关闭，键盘焦点自动回到终端<br>4. 中文 IME 组合输入与 Alt-Tab 切窗回来不卡死（Windows）<br>5. 透明度 `<100%` 自动回退 `xterm-dom`（Windows）<br>6. 外部独立终端（`native_terminal`）启动不受影响 | 全部行为正常 |

---

## 6. 风险点、常见坑与回滚策略

### 6.1 高风险坑点清单

1. **误删 `data-modal-overlay`（导致模态框被终端抢焦点）**：
   - `App.svelte` 中的 `MutationObserver` 同时处理两件事：`data-modal-overlay`（给 `modalFocus.ts` 保护弹窗焦点用）和 `nativeViewOccluded`（给原生子窗口避让弹窗用）。
   - **要求**：只删 `nativeViewOccluded` / `data-native-view-blocker`，**严禁删除 `syncAerotabOverlayMarker` 与 `data-modal-overlay`**。
2. **误删 `mod focus_guard`（导致 Windows Alt-Tab 键盘假死与 IME 撕裂）**：
   - `aerotab-app.rs` 的 `focus_guard` 修复了 WebView2 自身的外框焦点滞留问题。
   - **要求**：完整保留 `mod focus_guard` 及 `desktopFocus.ts`。
3. **误删 `preparePasteText`（导致 Windows 粘贴回车错乱或失去大段粘贴保护）**：
   - **要求**：必须在删除 `nativePasteBridge.ts` 前抽离至 `terminalPaste.ts`。
4. **混淆 `native_host` 与 `native_terminal`**：
   - `src-tauri/src/terminal/native_host/` 是要删除的内置渲染子窗口；
   - `src-tauri/src/native_terminal/` 是外部终端启动器，**绝不能动**。
5. **与主工作区未提交重构合流时的冲突**：
   - 主工作区当前有未提交的 Step 2（删 5 个空 Cargo feature + 4 个 spike 目录）与 Step 3A（`commands.rs` 拆分为 `commands/*.rs`）。
   - 后续合并时注意在 `src-tauri/Cargo.toml` 同时保留两边删掉的 feature，并执行 `cargo check --features desktop` 统一刷新 `Cargo.lock`。

### 6.2 回滚策略

- 本次工作全部在独立 worktree `/home/ioe/.gemini/antigravity/worktrees/tabby_refactor/route-a-remove-native-view`（分支 `feat/route-a-remove-native-view`）开展，对 `main` 及主工作区未提交代码 **零污染**。
- 按 Phase 1–5 分批提交：任意阶段验证失败可直接 `git reset --hard <上一Phase>` 或 `git revert`，极端情况可直接移除该 worktree 与分支，零风险回退。
