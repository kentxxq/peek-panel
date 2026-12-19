# 桌贴（Peek Panel）整体架构设计

## 目标

`peek-panel` 是一个常驻桌面的 AI 编程工具额度与用量监控面板，旨在以低打扰方式持续汇总多个本地或远端数据源的配额状态，并在桌面悬浮层、系统托盘/菜单栏、任务栏状态条与独立设置窗口中保持一致呈现。

系统同时提供无 GUI 的命令行诊断入口（`--probe-providers`），用于单次拉取已启用数据源并输出标准化 JSON。

## 边界

### 负责

- 围绕四个平行顶层数据源统一采集与呈现：
  - **Token 额度**：11 个内置平台（Codex、Antigravity、OpenCode、GLM、Kimi、MiniMax、OpenKodo、Command Go、Claude Code、GitHub Copilot、Gemini CLI；默认仅启用原有前 3 个，其余由设置页按需添加）与旧版兼容扩展（CLI 命令、HTTP JSON），受 `[tokens].enabled` 总开关控制；
  - **股票行情**：自选沪深/美股/港股/加密货币报价与分时序列（`[market]`）；
  - **小说阅读**：本地 `.txt` 导入、编码识别、自然断句分页、独立进度持久化与定时/热键翻页（`[novel]`）；
  - **自定义 HTTP 源**：多条可配置 HTTP 源、内置预设注册表（含默认关闭的本机公网 IP 预设及多接口下拉切换）、JSONPath/正则提取、前缀后缀展示、任务栏置顶与测试请求（`[custom]`，完整配置键为 `[custom].sources`）。
- 提供独立的**打工人组件**（`[work]`）：按本机时间与共享节假日/调休日历计算下班/周末/发薪/节假日倒计时及可选的今日已赚展示，展板底部倒计时、Windows 任务栏倒计时与今日已赚各自独立且默认关闭（填薪并开启今日已赚即可仅显示今日已赚）；支持其他数据源全部关闭时仅展示组件。
- 按配置周期性采集内置数据源与旧版扩展额度快照、自定义 HTTP 源结果，并统一为标准指标模型；提供四源与打工人组件均关闭/无展示项时的统一空态。
- 提供跨数据源的**主动提醒（告警）引擎**：基于 Token 使用率与行情变化评估阈值/短时变化告警，带总开关与子项门控、基线抑制、数据有效性保护与冷却去重，经 `SnapshotStore` 事件队列由常驻 GPUI 通知宿主投递跨平台系统通知（`[alerts]`）。
- 提供多入口桌面呈现：非激活悬浮展板（支持点击穿透、修饰键拖拽与靠边自动隐藏）、托盘/菜单栏悬停详情卡片、Windows 任务栏内联状态条与单例设置主窗口；支持全局快捷键一键隐匿全部面板（老板键，`[boss_key]`，运行时隐藏不覆盖持久化配置）并从托盘右键菜单快捷切换。
- 管理本地 TOML 配置文件的持久化、数据源与打工人配置热重载、小说进度与节假日日历缓存持久化，以及基于 GitHub Releases `latest.json` 的应用内检查、下载校验、安全暂存/解包与原地替换重启。

### 不负责

- 不托管或刷新第三方账号体系，也不修改上游工具的本地凭据或数据库（对外部本地存储保持只读）。
- 不代理或拦截 AI 模型请求，不参与上游工具的实际调用链路。
- 不负责在运行期内构建或上传 Release 产物（由仓库内 GitHub Actions、零依赖 Node.js 发布脚本与 WiX / dmgbuild 工具链完成）。

## 整体架构与模块依赖

系统按“装配入口 + 四大子系统”分层，核心数据与渲染通过跨线程共享状态总线解耦：

```mermaid
flowchart TB
    Main["main.rs (启动装配与生命周期编排)"]

    subgraph UI["ui (GPUI 视图渲染层)"]
        Board["BoardView (桌面主展板)"]
        TrayCard["TrayCardView (悬停详情卡片)"]
        Settings["SettingsView (单例设置主窗口)"]
        Theme["theme (GPUI Kit 主题、共享组件与卡片)"]
    end

    subgraph Platform["platform (运行时状态与平台壳层)"]
        UiState["UiRuntimeState & 布局/高度契约"]
        Win["windows (desk / dock / observer / tray / taskbar / autostart / updater)"]
        Mac["macos (NSStatusItem / NSWindow 宿主 / updater 助手)"]
    end

    subgraph Core["core (领域模型与后台调度)"]
        Identity["app_identity (DEV/正式版身份常量)"]
        Model["model (QuotaSnapshot / 状态枚举)"]
        Config["config (AppConfig TOML 持久化)"]
        Logging["logging (运行日志落盘)"]
        Scheduler["scheduler (SnapshotStore & Tokio 轮询)"]
        Market["market (沪深/美股/港股/加密货币行情、交易时段与分时)"]
        Scheduler --> Market
        Alerts["alerts (告警引擎、冷却去重与事件队列)"]
        Scheduler --> Alerts
        Novel["novel (text decode, pagination, progress JSON, hotkeys)"]
        Custom["custom (custom HTTP sources, presets, extractors, redaction)"]
        Work["work (打工人倒计时、排班日历缓存与今日已赚)"]
        Scheduler --> Novel
        Scheduler --> Custom
        Scheduler --> Work
        Updater["updater (UpdateManager 清单/下载/校验/暂存)"]
    end

    subgraph Providers["providers (数据源适配层)"]
        Trait["QuotaProvider & 工厂"]
        Builtins["11 个内置平台（默认启用 Codex / Agy / OpenCode）"]
        Generic["Command / Http 通用扩展"]
    end

    Main --> Core
    Main --> Platform
    Main --> UI
    UI --> Core
    UI --> Platform
    Platform --> Core
    Scheduler --> Trait
    Providers --> Model
    Providers --> Config
```

### 子系统职责与权威文档

| 子系统 | 职责概要 | 依赖边界 | 详细设计 |
| --- | --- | --- | --- |
| `main.rs` | 启动配置加载与应用级多语言/主题初始化、GPUI Kit 初始化（内置资源包、主题与 Root）、`--probe-providers` 诊断模式、创建常驻窗口并交给平台层挂载、维护单例设置窗口监听与常驻通知宿主（消费更新就绪与主动告警事件并投递系统通知） | 装配全部子系统，不承载具体业务或绘制逻辑 | 本文档 |
| `core` | 通过 `core::app_identity` 提供统一应用身份与 DEV/正式版隔离常量，定义独立的额度、行情、小说、自定义源与打工人模型、任务栏样式展示数据、配置结构（含语言、主题、四源顶层开关、告警与老板键配置与 `[work]`）与持久化、跨模块多语言资源 `i18n`、快照存储与后台轮询调度（含自定义源轮询、主动告警评估、打工人日历刷新与小说自动翻页/进度防抖落盘）、运行日志落盘、常驻 `UpdateManager` 更新引擎 | 仅 `scheduler` 依赖 `providers` 抽象与工厂；`logging` 仅依赖 `app_identity` 与本机文件系统；`updater` 不依赖 `platform` 与 `ui` | [providers-and-scheduling.md](providers-and-scheduling.md) |
| `providers` | 实现 `QuotaProvider` 接口，将不同上游来源归一化为 `QuotaSnapshot` | 仅依赖 `core::model` 与 `core::config` | [providers-and-scheduling.md](providers-and-scheduling.md) |
| `platform` | 维护跨线程交互状态 `UiRuntimeState`（含 Token 总开关镜像、一键隐匿运行时状态、小说与老板键快捷键状态与警告），数据源与打工人组件内容布局指纹与高度估算/实测缓存，封装 Windows/macOS 原生窗口、托盘、任务栏（含小说原文完整渲染与自定义源格、打工人倒计时格、空态单元格、港股/加密货币股票格）、Windows 全局热键注册（托盘线程 `RegisterHotKey`/`UnregisterHotKey`，同时覆盖小说翻页与老板键）、自启能力、外部链接/目录打开能力（Windows 在独立短生命周期线程内调用 `ShellExecuteW` 避免重入 GPUI 消息循环），以及更新可写性探测与替换重启助手 | 依赖 `core`；通过 `raw-window-handle` 绑定窗口，不反向依赖 `ui` 视图 | [desktop-overlay-and-platform.md](desktop-overlay-and-platform.md) |
| `ui` | 基于 GPUI Kit 1.0（单套 GPUI 0.3、内置组件与资源主题）渲染主展板（含底部打工人卡片）、托盘悬停卡片与设置主窗口（含「打工人」页与「关于与更新」状态卡片），设置页采用内置通用控件与 Root 宿主，驱动弹簧过渡、设置页淡入动画、应用主题切换与共享浅/深调色板 | 依赖 `core` 与 `platform` 跨平台接口，不直接调用 OS 原生 API | [desktop-overlay-and-platform.md](desktop-overlay-and-platform.md) |

## 核心数据流

系统存在两条主要闭环：**额度及行情采集与展示流**（上游 -> UI/壳层）和**用户配置与交互控制流**（UI/壳层 -> 运行时状态与磁盘配置）。

```mermaid
flowchart LR
    ConfigFile["config.toml"] -->|启动加载 / mtime 热重载| Scheduler["core::scheduler (Tokio 后台)"]
    Upstream["上游 API / CLI / SQLite"] -->|并发轮询| Providers["providers::QuotaProvider"]
    Providers -->|标准化 QuotaSnapshot| Store["SnapshotStore (四源快照 + version)"]

    Scheduler -->|行情配置与独立刷新| Quotes["core::market"]
    Feed["腾讯 / 新浪"] -->|批量报价与分时| Quotes
    Quotes -->|独立行情快照| Store
    Scheduler -->|自定义源配置与后台任务| Custom["core::custom"]
    HttpTarget["自定义 HTTP 接口"] -->|超时 12s / 响应上限 2MB| Custom
    Custom -->|提取值/失败保留旧值| Store
    Scheduler -->|小说配置、自动翻页计时与进度防抖落盘| Novel["core::novel"]
    NovelFile["本地 .txt 文件"] --> Novel
    Novel -->|分页视图/字符位置| Store
    Novel <-->|novel-progress.json| ProgressFile["与 config.toml 同级的进度文件"]
    Scheduler -->|仅在组件启用时按年异步 GET / 每周缓存| Work
    Work <-->|work-holidays.json| HolidayFile["与 config.toml 同级的节假日缓存"]
    Work -->|倒计时进度/今日已赚| Store
    Hotkeys["Windows 托盘线程全局热键 (小说翻页 / 老板键)"] -->|上一页/下一页| Novel
    Hotkeys -->|一键隐匿切换| UiState

    Store -->|Token/行情快照与配置| Alerts["core::alerts 评估引擎"]
    Alerts -->|告警事件队列| Host["常驻 GPUI 通知宿主 (系统通知)"]
    Host -->|点击打开设置| UiState

    Store -->|版本变化通知| Observer["platform 观察循环"]
    Observer -->|提示/状态条刷新 + notify_ui| Shell["系统托盘 / 任务栏 / 菜单栏"]
    Observer -->|notify_ui & 布局状态| UiState["UiRuntimeState (状态 + ui_version + Notify)"]

    Store -->|读取快照列表/内容布局统计| Views["GPUI 视图 (Board / TrayCard / Settings)"]
    UiState -->|驱动形态与参数| Views

    Views -->|用户修改设置| UiState
    Shell -->|托盘/任务栏操作 (含隐藏/恢复全部面板)| UiState
    UiState -->|持久化写回| ConfigFile
    Views -->|数据源变更触发重载/刷新| Store
    Shell -->|手动刷新| Store
```

Token、行情、小说、自定义源与打工人日历共用后台 Tokio 运行时和快照版本通知；`SnapshotStore` 统一提供数据源与打工人组件内容布局统计（`ContentLayoutInfo`）供空态判定、结构指纹与高度估算复用。Token 总开关关闭时停止 Provider 轮询并清空 Token 快照；小说与自定义源分别独立存储；打工人日历缓存仅在展板倒计时、任务栏倒计时或今日已赚任一启用时拉取并本地缓存。额度峰值、边条色标和 CLI 额度诊断只消费额度快照。四源与打工人组件均无展示项时，展板、悬停卡片与 Windows 任务栏统一进入紧凑空态；仅打工人组件启用时展板底部与 Windows 任务栏单独展示组件，悬停卡片不展示打工人内容。

应用内更新为独立闭环：`UpdateManager`（`core`）拉取 `latest.json`、流式下载并校验暂存后写入自身状态快照与 `revision`；Release 构建的后台检查周期会自动检查并在发现新版本时下载校验暂存，将「更新已就绪」通知载荷按版本去重入队；`main` 创建常驻隐藏 GPUI Root 通知宿主（不依赖设置窗口），消费该队列并以 `gpui_kit::component::Notification::system()`（Windows/macOS 通用，启动早期 `set_app_identity` 按 DEV/正式身份隔离）投递系统通知，点击通知请求打开设置窗「关于与更新」页而不显示或激活隐藏展板；Windows 托盘不再使用 `NIF_INFO` 气泡通知。`SettingsView` 与 Windows 托盘菜单 / tooltip 读取该快照展示状态与菜单文案，观察线程在 `revision` 变化时刷新托盘提示；用户点击托盘更新菜单项可直达设置窗「关于与更新」页且其触发的检查保持静默；用户点击「安装并重启」后，`ui` 通过 `platform` 检查可写性并拉起平台替换助手，随后请求优雅退出，由助手完成备份覆盖、回滚与重启。设置页内手动检查更新、下载、操作失败与刷新结果使用 gpui-kit 原生 Notification 默认 Toast（跟随主题与语言），托盘右键操作与后台定时刷新均保持静默。

## 线程与并发模型

系统在 GUI 模式下同时运行多类执行上下文，所有跨线程交互均通过原子状态、锁保护共享结构或异步通知完成，避免跨线程直接操作 GUI/OS 窗口对象：

| 执行上下文 | 所在模块 | 职责 | 跨线程同步方式 |
| --- | --- | --- | --- |
| GPUI 主线程 | `main.rs`、`ui/*` | 渲染主展板（含底部打工人卡片）、托盘卡片、设置窗口与高刷动画；监听设置窗打开、退出请求、后台更新就绪与主动告警系统通知；常驻通知宿主独立于设置窗口投递系统通知 | 读取 `SnapshotStore` 与 `UiRuntimeState`；`BoardView` 与 `TrayCardView` 由 `UiRuntimeState::ui_notify` 事件唤醒，`SettingsView` 与设置窗监听协程按短周期轮询版本号、刷新轮次结果、手动更新回调与请求标志 |
| 后台调度运行时 | `core::scheduler` | 独立 OS 线程承载多线程 Tokio 运行时，为每个已启用 Token 数据源与自定义源并发调度抓取、驱动行情/小说/打工人日历任务、每秒评估主动告警并监听配置变更；打工人日历仅在启用时按年刷新，小说自动翻页计时循环与 2 秒防抖进度落盘也在此运行 | 写入 `SnapshotStore` 并递增 `version`；通过 `Notify`/watch 通道接收刷新、配置变更（含告警/老板键/打工人）与四源更新信号；告警事件写入共享队列 |
| Windows 原生宿主线程组 | `platform::windows` | 拆分为 3 个专用线程：`tray`（Win32 托盘消息循环，处理 `WM_CLOSE` / `WM_QUERYENDSESSION` / `WM_ENDSESSION` 时请求优雅退出，并处理 `RegisterHotKey`/`UnregisterHotKey`、`WM_HOTKEY` 翻页与老板键切换）、`taskbar`（任务栏分层子窗口消息、数据源与打工人单元格渲染、一键隐匿有效开关与重绘）、`observer`（光标/修饰键探测、状态流转、版本同步与热键同步请求，按一键隐匿有效判定同步展板/卡片显隐） | 读写 `UiRuntimeState` 与 `SnapshotStore`，线程间通过 `PostMessageW` 投递自定义 `WM_APP` 消息 |
| macOS 原生宿主协程 | `platform::macos` | 运行在 GPUI 主线程异步循环中，确保所有 AppKit API 严格在主线程执行 | 读写 `UiRuntimeState` 与 `SnapshotStore` |
| 更新管理与后台检查 | `core::updater` | 常驻 `Arc<UpdateManager>` 维护状态机与操作互斥；Release 构建在独立线程中执行后台静默检查（启动 15 秒后首次、随后每 1 小时）并在发现新版本时自动下载校验暂存、按版本去重入队就绪通知，Debug 构建关闭自动检查；手动检查/下载在一次性后台线程执行，设置页入口可回调最终状态投递 Toast，托盘等静默入口不回调 | 通过互斥锁保护状态快照、递增 `revision` 与一次性通知载荷，供 `SettingsView` 120ms 轮询、常驻通知宿主轮询、Windows 托盘菜单/tooltip 及观察线程读取；后台线程执行避免阻塞 GPUI 渲染线程 |
| 更新替换助手子进程 | `platform::windows::updater` / `platform::macos` | 用户确认安装后拉起独立 PowerShell / `/bin/sh` 助手，等待原进程退出、备份替换（失败回滚）并重启新版 | 路径等参数通过命令行传递而非脚本拼接；主进程调用 `UiRuntimeState::request_quit()` 优雅退出 |

## 关键架构决策

0. **开发版（DEV）与正式版通过统一身份常量构建期隔离**
   - `core::app_identity` 是应用显示名、目录标识（`APP_SLUG`）、系统通知应用标识（`APP_USER_MODEL_ID`）与窗口/托盘文案的唯一事实来源：显示名由 `app_name()` 按当前语言与构建类型返回（中文 `桌贴` / `桌贴 DEV`，英文 `Peek Panel` / `Peek Panel DEV`），仅用于无独立徽标的纯文本位置（窗口标题、托盘 tooltip、系统通知来源、日志等）；旁边已渲染独立 `DEV` 徽标的主展板与悬停卡片顶栏统一使用 `app_name_base()`（中文 `桌贴`，英文 `Peek Panel`，不含 DEV 后缀），避免出现 `桌贴 DEV [DEV]` 重复标识。以 `cfg!(debug_assertions)` 区分 Debug 构建（`IS_DEV == true`，目录标识 `peek-panel-dev`）与 Release 构建（目录标识 `peek-panel`）；GPUI 启动早期调用 `set_app_identity` 注册对应身份以隔离 DEV 与正式版系统通知。
   - 环境隔离边界：`core::config::AppConfig::config_path()` 与 `core::updater::updates_root_dir()` 均按 `APP_SLUG` 分目录，DEV 配置与更新缓存不污染正式版，正式版路径与原有完全一致；Debug 构建保留 `#[cfg(debug_assertions)]` 跳过 `UpdateManager` 后台自动检查；`platform::is_autostart_available()` 在非 Windows 或 Debug 构建返回 `false`，DEV 构建下开机自启查询固定为 `false`、写入为空操作，且托盘菜单项置灰禁用，绝不读写正式版注册表项 `HKCU\...\Run\PeekPanel`。
   - 视觉区分由构建脚本与各端视觉规则共同完成：Windows 构建期生成叠加橙色 `DEV` 像素角标的 `icon-dev.ico` 并嵌入资源 ID `1`，托盘/任务栏窗口使用独立 DEV 类名与标题，macOS 菜单栏带 `DEV` 前缀，GPUI 界面按统一规则渲染 `DEV` 徽标，详见 [desktop-overlay-and-platform.md](desktop-overlay-and-platform.md)。

1. **GPUI 负责界面渲染，原生壳层负责窗口语义与系统集成**
   - GPUI Kit 1.0.0 统一封装 GPUI 0.3、Base Root、资源包与组件库，提供一致的主题、内置图标和通用控件，但桌面级非激活穿透浮窗、多显示器贴边几何、系统托盘图标与悬浮提示、Windows 任务栏嵌入依赖 OS 原生能力。
   - 因此由 `main.rs` 初始化 GPUI Kit 资源、主题并用 Root 承载窗口，其中透明浮窗（主展板与托盘悬停卡片）显式覆盖 Root 透明背景以隔离内置组件的默认主题底色，设置窗口沿用主题背景；随后提取原生窗口句柄（Win32 `HWND` / AppKit `NSWindow`），交由 `platform` 层接管窗口扩展样式与壳层交互，避免在 UI 层泄漏平台细节。

2. **以版本号 + 共享存储解耦采集层与渲染层**
   - `SnapshotStore` 与 `UiRuntimeState` 各自维护单调递增版本号（`version` / `ui_version`），采集线程和平台观察线程不直接持有 GPUI 视图句柄。
   - 视图层仅在版本号变化时重绘或刷新缓存，既降低锁竞争，也隔离了后台网络 I/O 波动对渲染帧率的影响。

3. **常驻无焦点浮窗与按需单例设置窗分离**
   - 主展板与托盘悬停卡片在启动时常驻创建（均不抢焦点、不占任务栏）；设置窗口仅在用户显式触发时按需创建且保持单例，关闭设置窗口不会终止后台监控进程，真正退出由托盘菜单或退出信号触发。主展板与托盘卡片同样通过 Root 承载，但保持透明背景与非激活语义，不引入焦点抢占或点击拦截。应用另常驻一个不可见、离屏透明的最小 GPUI Root 通知宿主窗口，仅用于投递更新就绪系统通知，不受设置窗口开关与桌面展板显隐影响。

4. **跨平台能力分层演进**
   - Windows 与 macOS 共用全部 `core`、`providers`、`ui` 代码及 `platform/mod.rs` 状态契约；系统壳层能力按平台特性独立实现（Windows 侧重任务栏状态条与托盘图标，macOS 侧重菜单栏 `NSStatusItem`）。
   - 当前 Windows 侧为完整参考实现，macOS 侧已具备基础悬浮展板与菜单栏卡片能力，部分高级特性（如设置窗口唤起、拖拽吸附、开机自启）尚待对齐，详见 [desktop-overlay-and-platform.md](desktop-overlay-and-platform.md)。

5. **应用内更新采用“核心下载校验 + 平台壳层替换重启”分层**
   - `core::updater` 只负责清单契约、HTTPS/仓库白名单校验、流式下载、SHA256 校验与安全暂存/解包，保持纯跨平台且不依赖 `platform`/`ui`。
   - `platform` 只负责可写性探测、拉起等待退出的独立替换助手与回滚重启，不解析更新清单；`ui` 只展示状态并在用户确认后协调两步调用。

6. **发布流水线零 Node 依赖且先草稿校验后公开**
   - `.github/workflows/release.yml` 仅监听 `push v*` 标签与 `workflow_dispatch`，结构为 `validate（校验正式发布）→ build（单轮双平台编译检查、测试、Release 构建与打包）→ release（发布版本及更新清单）`；`scripts/release.mjs` 与 `scripts/release-utils.mjs` 仅使用 Node.js 原生模块，不引入 `package.json`/`node_modules`。
   - 应用内更新包与用户安装包并存：Windows 通过 WiX Toolset v5 生成每用户 `.msi` 安装包与便携单文件 `.exe`，macOS 经 `sips`/`iconutil`、ad-hoc `codesign` 与 `dmgbuild` 生成拖拽式 `.dmg` 镜像与 `.tar.gz`；四个产物统一按版本命名为 `peek-panel-vX.Y.Z-windows-x64.exe/.msi` 与 `peek-panel-vX.Y.Z-macos-arm64.dmg/.tar.gz`，`latest.json` 的 `platforms` 仅指向对应版本的 `.exe` / `.tar.gz` 更新包，`latest.json` 与 `SHA256SUMS.txt` 保持固定文件名以兼容旧版本更新。
   - 发布任务先创建 Draft Release 上传双平台更新包与安装包共 4 个产物、`latest.json` 与 `SHA256SUMS.txt`，通过 GitHub API 逐件核验附件数量、字节数与 digest 后才公开并同步 `latest (vX.Y.Z)` 与 `latest` 标签，详细规则见 [providers-and-scheduling.md](providers-and-scheduling.md)。

7. **界面语言与应用主题由配置统一驱动并即时生效**
   - `AppConfig` 的 `language` 与 `theme` 缺省均为 `auto`（旧配置缺省同样按 `auto` 解析）；应用启动时解析系统语言与系统外观，初始化 rust-i18n 资源与 GPUI Kit 语言/主题，设置页切换后即时持久化并刷新全部 GPUI 视图、托盘提示与菜单，无需重启。
   - `ui` 与 `platform` 共享同一套浅/深视觉调色板与多语言资源；任务栏内联状态条仍独立跟随系统任务栏主题，不随应用主题手动设置变化。

8. **四数据源统一壳层与完整显示、安全脱敏红线**
   - `AppConfig` 顶层并列 `[tokens]`、`[market]`、`[novel]`、`[custom]` 四个数据源配置、独立组件配置 `[work]` 及跨源功能配置 `[alerts]`、`[boss_key]`，设置侧栏「数据源」分组按 Token 额度、股票行情、小说阅读、自定义源、打工人 5 个一级直达页排列，主动提醒设置分别内嵌在 Token 额度页与股票行情页最底部的「主动提醒」分组卡片中（首行为总开关，关闭时仅显示该行，开启后才展开详细项；共享冷却时间字段）；旧 `[[providers]]` 的 `Command`/`Http` 变体与缺失新节段的老配置保持无损兼容。
   - 四源全关闭且打工人组件无展示项（倒计时与今日已赚均未启用）时，桌面展板、悬停卡片与 Windows 任务栏统一呈现「暂无内容」空态；仅打工人组件启用时（仅倒计时、仅今日已赚或两者同时），展板底部可单独展示对应内容，Windows 任务栏仅展示倒计时开关控制的倒计时格，悬停卡片不展示；小说与自定义源在面板/悬停卡片中完整换行显示，不截断文本，任务栏小说格优先首位并基于真实 DirectWrite 宽度/高度完整渲染整页文字（超宽自动换行并等比缩放字号，不使用省略号裁剪或固定宽度隐藏）。
   - 自定义 HTTP 源日志严格脱敏：绝不输出 Bearer Token、请求头值、URL 敏感查询参数或原始响应体；测试请求的响应预览仅限设置页即时展示。打工人月薪仅本地保存于本机 `config.toml`，不上传、不写日志、不随节假日请求发送，今日已赚严禁进入 Windows 任务栏或托盘悬停卡片。

9. **主动告警与一键隐匿独立于数据源采集和持久化开关**
   - 告警作为跨 Token 与行情数据的纯状态机挂在后台调度运行时，按“只评估有效新数据 + 首次/异常/过期重建基线 + 同类冷却”抑制误报与刷屏，仅通过事件队列复用常驻 GPUI 通知宿主投递跨平台系统通知，不在采集层直接触碰 UI/系统通知；告警配置默认全关闭并支持热重载。
   - 一键隐匿（老板键）仅在 `UiRuntimeState` 保存运行时 `all_hidden` 标志，有效展示判定统一收口为持久化开关与运行态的组合，Windows 全局热键与托盘菜单共同驱动且不写回用户配置；非 Windows 保留运行时隐藏判定并条件编译隔离平台热键实现。
