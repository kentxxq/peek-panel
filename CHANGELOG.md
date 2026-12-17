# Changelog

## 变更日志

### v0.6.0 (2026-12-17)

#### 中英文切换与浅深色主题

- 设置常规新增外观组，支持语言（跟随系统、简体中文、英文）与主题（跟随系统、浅色、深色）即时切换并持久化；旧配置缺省均为 `auto`，启动时按系统语言与应用外观初始化。
- 接入 `rust-i18n` 统一中英文资源并同步 GPUI Kit 组件语言，覆盖设置各页、主展板、悬停卡片、托盘与任务栏菜单、更新提示及应用错误文案。
- 主展板与悬停卡片共享浅/深调色板，设置页跟随 GPUI Kit 主题，Windows 任务栏状态条仍独立跟随系统任务栏主题。

#### 任务栏状态条与 Agy 分组

- Windows 任务栏去除整条常驻灰底与 Token 圆角胶囊，Token 提供 5 套样式（默认双环）、股票提供 6 套样式（默认价格行情），大数字改为横排放大；双进度条仅保留周期标签与着色条，并同步预览、测宽与避让。
- 新增任务栏大/小两档文字大小并联动内容间距，提升浅色任务栏用量色与股票涨跌色对比，普通双行仍显示周期与百分比。
- Agy 面板、纯文字模式与悬停卡片按池优先稳定分组，池内按小时、周、月排序且缺周期不补位。

#### 设置页与透明浮窗修复

- 接入 GPUI Kit 1.0.0（单套 GPUI 0.3、Base Root、资源主题与内置组件），设置页迁移为内置控件与原生 `SidebarMenu` 导航，左栏仅保留组间空白，修正股票行情文案与预览卡片留白并保留现有配置与功能。
- 修复透明展板与托盘悬停卡片接入 Root 后出现的整块白色遮挡，显式隔离透明窗口根背景。

### v0.5.0 (2026-12-16)

#### 自选股票行情与分时图

- 新增 `[market]` 股票行情配置（默认关闭、支持热重载）：支持中文、拼音或代码搜索沪深 A 股、ETF 与美股，自选列表可拖拽调整顺序并设置 Windows 任务栏置顶，过期数据保留最近读数并标记 `*`。
- 报价支持腾讯、新浪双源：自动模式优先腾讯、缺项由新浪补齐，也可固定 `tencent` 或 `sina`，支持红涨绿跌/绿涨红跌配色与 5/10/15/30/60 秒独立刷新间隔，按交易所交易时段轮询并过滤盘前盘后与跨日旧值。
- 新增自选分时图：沪深优先腾讯、由新浪补查，美股固定使用新浪一分钟 K 线；按交易日隔离、过滤非交易时段，横轴压缩午休并为未来留白，支持昨收基准线、悬停提示与路径缓存，展板和悬停卡片展示，桌面纯文字模式隐藏。
- 展板与悬停卡片按自选顺序在额度下方显示行情卡片，关闭全部 Token 数据源时可只看自选股；任务栏置顶股票优先展示并与额度共享最多 5 项。

#### 设置页分组与任务栏样式

- 设置窗口按「应用设置」（常规、展板与贴边、Windows 任务栏）、「数据源」（Token 数据、股票行情）与「关于与更新」分组导航，拆分独立设置页并新增股票行情搜索、自选与独立刷新页面。
- Windows 任务栏新增 Token 与股票各 7 套样式（共用紧凑单行、双行、圆角胶囊、大数字，Token 专属双层信号柱/双进度条/双环，股票专属价格行情/分时走势/极简涨跌），设置页提供真实效果预览并即时生效与持久化，缺省字段兼容旧配置；按项独立测宽并仅裁剪尾部完整项。
- 托盘与任务栏状态条共用右键菜单，在更新项上方新增「打开设置」并复用双击打开设置的入口。
- 主展板、纯文字模式与托盘/任务栏悬停卡片对每个数据源的额度行按小时 → 周 → 月 → 未知周期稳定排序，同周期保留原始顺序；同步更新 README 与设计文档。

### v0.4.2 (2026-12-16)

#### 发布工作流修复

- 修复 v0.4.1 发布工作流中 `astral-sh/setup-uv` 版本引用无效导致双平台 Release 构建在 Set up job 阶段失败的问题，将 `setup-uv` 升级为可用版本 `astral-sh/setup-uv@v10.4.2`（保持关闭缓存）。
- 同步更新 `providers-and-scheduling.md` 中 `setup-uv` 版本说明。

### v0.4.1 (2026-12-16)

#### 任务栏状态条显示修复

- 任务栏状态条优先渲染 `select_primary` 的有效用量数值及调度器保留的上次有效值，失败状态只要存在有效数据仍按正常用量显示。
- 首次失败且无历史数据时统一显示 `!`，正常无数据保持 `--`，不再显示 `429`。

#### 发布工作流与跨平台编译清理

- 发布工作流升级 `actions/setup-node@v7` 与 `astral-sh/setup-uv@v10`（关闭缓存），减少发布运行环境告警。
- 清理跨平台编译警告并同步 `providers-and-scheduling.md` 中 `setup-uv` 版本说明。

### v0.4.0 (2026-12-15)

#### 日志目录与外链闪退修复

- 修复 Windows 下点击“打开日志目录”及“前往 Releases”在 GPUI 主线程同步调用 `ShellExecuteW` 触发 `WndProc` 重入导致 `0xc0000409` 闪退的问题，改为独立后台线程初始化 COM（`CoInitializeEx` / `CoUninitialize`）调用，目录打开失败时自动回退 `explorer.exe`。

#### 托盘与任务栏右键菜单重构

- Windows 托盘与任务栏状态条右键菜单重构为 4 组分隔（快捷操作 / UI 设置 / 功能设置 / 退出），移除冗余“打开设置”项（双击托盘图标与展板/卡片齿轮保持不变）。
- 常驻动态“检查更新”入口（覆盖发现新版本、下载中、安装新版本等状态），并支持空闲/错误态点击即时检查。

#### 定时自动下载更新与系统通知

- Release 构建后台检查间隔由 6 小时调整为 1 小时，发现新版本后自动流式下载、校验 SHA256 并暂存。
- 下载完成后弹出 Windows 原生系统通知（`NIF_INFO`），点击通知（`NIN_BALLOONUSERCLICK`）直接唤起并置顶设置窗「关于与更新」页安装，同版本自动去重；托盘悬浮提示同步展示更新就绪状态。

#### 文档与代码质量

- 同步更新 `architecture.md`、`desktop-overlay-and-platform.md` 与 `providers-and-scheduling.md`，补充 8 个单元测试并清理新版 Clippy 告警。

### v0.3.0 (2026-12-15)

#### 日志与失败展示

- 新增 `core::logging`，按本地日期滚动写入运行日志（保留 7 天），记录启动、配置重载与每次轮询结果、耗时及错误原因，并展开 HTTP 错误 source 链。
- 快照刷新失败且本次无数据时保留同源旧 `primary` / `windows` / `plan` / `updated_at`，主展板与托盘卡片在数据源名称旁显示黄色警示三角替代红色错误文本。
- 设置页“关于与更新”新增“打开日志目录”按钮及跨平台 `open_directory` 能力。
- 同步更新设计文档 `providers-and-scheduling.md` 与 `architecture.md`。

#### Windows 静默执行修复

- 新增 `src/providers/command.rs` 统一静默外部命令执行器，Windows 下通过无头 ConPTY（`CreatePseudoConsole`）、`PROC_THREAD_ATTRIBUTE_HANDLE_LIST` 句柄继承白名单与 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object 承载并回收整棵子孙进程树，解决 `agy usage --json` 等多层 MCP/shim 孙进程弹出控制台黑框的问题（仅 `CreatePseudoConsole` 不可用时降级 `CREATE_NO_WINDOW`）。
- 将 `agy`、`opencode` CLI 回退路径与 `CommandProvider` 统一接入 `run_silent_command`，并在 `Cargo.toml` 增补所需 Windows features。
- 同步更新 `docs/design/providers-and-scheduling.md` 调度规则与模块职责。

### v0.2.0 (2026-12-15)

#### 安装包与发布

- 新增 Windows WiX v5 每用户中文安装向导（`packaging/windows/peek-panel.wxs`、`zh-CN.wxl`）：支持选择安装目录、创建桌面/开始菜单快捷方式、安装后立即启动，以及安装前优雅关闭运行中的进程。
- 新增 macOS 1024px 应用图标源图（`assets/icon.png`）与 dmgbuild 拖拽式安装镜像配置（`packaging/macos/dmg-settings.py`、`dmg-background.png`）。
- 升级 `scripts/release.mjs`、`scripts/release-utils.mjs` 与 `.github/workflows/release.yml`：支持双平台安装包（`.msi` / `.dmg`）与应用内更新包（`.exe` / `.tar.gz`）并行产出、校验与发布，并新增 macOS DMG 挂载结构校验。
- Windows 托盘消息循环补充 `WM_CLOSE`、`WM_QUERYENDSESSION`、`WM_ENDSESSION` 优雅退出处理。

#### 界面与数据源

- 0.x 阶段界面调整：移除主展板紧凑态，统一为展开态；主展板与平台层精简为贴边细条 / 展开两态，贴边细条对齐展开尺寸实现单轴滑出，托盘与任务栏左键单击收敛为贴边态切换；移除 `DefaultViewMode`、`compact_*`、`expand_on_hover` 等配置与设置项，旧版 `config.toml` 保持无损兼容。
- 新增订阅套餐 Tag 展示：`QuotaSnapshot` 增加 `plan` 字段与 `format_plan_tag` 规范化方法，Codex `plan_type` 从 5h 窗口副标题移至名称右侧 Tag，OpenCode Go 订阅展示 Go Tag，Antigravity 与通用数据源预留兼容提取；展开态卡片、纯文字块、托盘悬停卡片与设置页数据源列表统一接入 `theme::plan_tag`。

### v0.1.0 (2026-12-15)

#### 核心与数据源

- 首个正式版本，实现标准额度快照模型（`QuotaSnapshot` / `QuotaWindow` / `ProviderStatus`）、主指标策略（最高值 / 5h 窗口）与重置倒计时格式化。
- 内置 Codex、Antigravity（`agy usage --json`）与 OpenCode（直连 API / 官方 CLI / 本地只读 SQLite 三级降级）数据源，支持 Antigravity 的 Claude/GPT 池子过滤。
- 支持零代码扩展数据源：`command` 命令行 stdout JSON 与 `http` 点路径提取 JSON。
- 实现后台独立异步轮询、429 指数退避（最高 8x）、手动立即刷新、配置 TOML 持久化与约 5 秒 `mtime` 热重载；提供 `--probe-providers` 无 GUI 诊断入口。

#### 桌面展板与外观

- 实现基于 GPUI 的非激活悬浮主展板：固定透明画布、点击穿透、修饰键拖拽解锁、左/右/上三边靠边自动隐藏与三态展示（贴边色条 / 紧凑 / 展开）。
- 支持默认视图模式（简洁 / 明细）、悬停展开、顺滑/疾速/关闭三档动画与标准/快速/极速响应预设。
- 支持整体透明度、背景透明度、可隐藏标题栏、纯文字模式、自动/浅色/深色文字配色与防撞色规则，以及标题栏设置按钮热区穿透豁免。
- 解耦动画效果与响应速度预设：响应速度预设仅联动悬停触发、移出收起与托盘弹窗三条延迟，动画效果独立控制；延迟不匹配预设时显示「自定义」选中态，兼容已有配置。
- 支持默认展示指标（最高值 / 5h 窗口）全局同步到展板、托盘卡片、任务栏状态条与 macOS 菜单栏摘要。
- 统一应用图标源（`assets/icon.svg`、`assets/icon.ico`），构建期嵌入资源并在托盘、设置窗口与可执行文件间保持一致。

#### 托盘、任务栏与设置窗口

- Windows 系统托盘：悬浮提示峰值、单击切换展板展开/紧凑、双击打开设置、右键快捷菜单（刷新、靠边自动隐藏、点击穿透、任务栏状态条、开机自启、退出及新版本入口）。
- 托盘/任务栏/菜单栏悬停详情卡片：展示峰值、全部数据源明细与最近更新时间，支持触发与收起延时，并通过事件唤醒与实测高度缓存减少抖动。
- 统一桌面展板与悬停卡片内容：抽取顶栏峰值、设置按钮与底部更新时间共享组件；新增 `overlay.enabled` 总开关，可通过设置页与托盘菜单关闭或开启桌面展板。
- Windows 任务栏内联状态条：嵌入 `Shell_TrayWnd`，展示 1–5 个数据源格的官方图标、百分比与进度条；采用 WIC + Direct2D + DirectWrite 渲染，适配深浅主题与 DPI，响应 Explorer 重启。
- 任务栏状态条支持自动避让其他任务栏插件（双通道扫描、轻量估算 / UIA 精准应用图标区边界探测、水平偏移、缩格与临时隐藏降级、迟滞防抖与防互推振荡冷却）。
- 单例设置主窗口：包含常规、展板与贴边、数据源、高级、关于与更新五个分区，设置实时写盘并联动重载。
- Windows 登录自启、系统深浅主题感知，以及 `dist/install.ps1` / `dist/uninstall.ps1` 安装卸载脚本。

#### 应用内更新与发布

- 新增常驻 `UpdateManager`：校验 `latest.json`、SemVer 比较、HTTPS 与仓库下载前缀校验、流式下载进度、文件大小与 SHA256 校验、安全解包（阻止路径穿越/链接逃逸/超限文件）、状态机互斥与缓存保护。
- 新增 Windows PowerShell 与 macOS `/bin/sh` 原地替换助手：可写性探测、等待退出、备份覆盖、失败回滚与重启新版；Release 构建启动 15 秒后首次静默检查，随后每 6 小时一次，Debug 构建仅手动检查。
- 新增 GitHub Actions 双平台 CI/CD 工作流与零依赖 Node.js 发布脚本，支持主干双平台检查测试、`vX.Y.Z` 标签校验与发布、Windows x64 / macOS arm64 产物打包、`latest.json` 与 `SHA256SUMS.txt` 生成、Draft Release 逐件校验后公开及手动重试发布。
- 精简 Release 流水线为 `validate → build → release` 三阶段，移除 `pull_request`、`script-tests` 与 `ci` Job，删除 `scripts/release-utils.test.mjs`，并同步更新 README 与设计文档。

#### 主要修复

- 将 `winresource` 移至通用 `build-dependencies` 并保留 `CARGO_CFG_TARGET_OS` 目标平台判断，修复非 Windows 平台构建脚本依赖解析失败的问题。
- 优化 Release 工作流触发条件：移除 `push main` 触发，将发布脚本测试与双平台 CI 接入 `v*` 标签发布流程，避免推送 `main` 与标签时重复运行。
- 修复托盘图标隐藏在任务栏溢出区时，悬停 `^` 展开箭头误触发悬停卡片的问题：严格校验 `Shell_NotifyIconGetRect` 的 `S_OK` 有效矩形，并仅在收到本托盘图标 `WM_MOUSEMOVE` 回调确认后才启用悬停命中。
- 修复任务栏状态条 GDI ClearType 渲染导致的笔画横向拉粗与黑边问题，升级为 Direct2D + DirectWrite 抗锯齿渲染。
- 修复主展板外观切换与数值刷新导致的高度抖动问题，引入结构指纹与实测高度缓存。
- 修复标题栏设置按钮点击被窗口拖拽拦截的问题，并为设置按钮热区增加临时解除点击穿透的豁免。
- 修复设置界面长文本默认换行与横向撑宽问题：为滚动区、卡片、设置行及长文本补充布局约束；设置主窗口默认尺寸调大为 860×640、最小尺寸调大为 680×480，更新说明滚动区最大高度调大为 220px。
