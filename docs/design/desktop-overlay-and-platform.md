# 桌面悬浮交互与平台适配子系统设计

本文档覆盖 `src/platform/`（跨线程运行时状态、布局几何与 Windows/macOS 系统壳层适配）与 `src/ui/`（GPUI 视图与视觉组件），整体依赖关系见 [architecture.md](architecture.md)。

## 目标

在保持低视觉侵入与不抢占前台焦点的前提下，提供流畅的桌面悬浮展板交互（点击穿透、修饰键拖拽、QQ 风格靠边隐藏、高刷弹簧展开/收起）、托盘/菜单栏/任务栏快捷入口与独立的设置主窗口。

## 边界

### 负责

- 跨线程 UI 状态总线 `UiRuntimeState`：统一维护桌面展板总开关、展板形态、靠边自动隐藏开关与当前停靠边、点击穿透、整体与背景透明度、标题栏/纯文字/文字配色外观、系统主题缓存、动画效果与响应延迟参数、全局主展示指标模式、任务栏开关与避让策略（避让开关、左界探测模式、水平偏移）、悬停卡片可见性与立即收起请求、数据源专属池过滤开关、实测高度缓存、设置窗唤起与退出请求，并将用户改动同步持久化至 `config.toml`。
- 桌面窗口几何与 DPI 缩放计算：多显示器工作区适配、靠边吸附判定、固定透明画布定位与悬停卡片锚点定位。
- 平台壳层集成：Windows 托盘图标与菜单、Windows 任务栏分层子窗口状态条（含第三方插件碰撞避让与图标区安全边界探测）、Windows 登录自启与系统深浅主题感知；macOS 菜单栏 `NSStatusItem` 与 `NSWindow` 悬浮管理。
- GPUI 视图渲染：主展板两态与弹簧动画、托盘悬停卡片、五分区设置主窗口及统一视觉主题组件。

### 不负责

- 不负责数据源抓取逻辑与网络轮询调度（仅只读消费 `SnapshotStore`，并在用户显式操作时发出刷新/重载信号）。
- 不在 `src/ui/` 中直接调用任何 Win32 或 AppKit API。

## 规则

### 窗口焦点与点击穿透规则

- **绝不抢占焦点**：主展板与托盘悬停卡片始终以非激活方式显示与移动（Windows 使用 `WS_EX_NOACTIVATE`、`WS_EX_TOOLWINDOW`、`WM_MOUSEACTIVATE -> MA_NOACTIVATE`、`SW_SHOWNOACTIVATE`；macOS 使用浮动窗口层级与透明背景）。
- **透明区域强制穿透**：在 Windows 固定透明画布模式下，画布中除当前可见面板以外的空白透明区始终保持点击穿透；仅当光标位于可见面板内且处于拖拽解锁、关闭点击穿透或命中标题栏设置按钮热区时接收鼠标输入。
- **拖拽解锁优先**：按住配置的 `drag_modifier`（`alt` / `ctrl` / `shift` / `ctrl_alt`）或正处于拖拽中时，临时解除点击穿透并高亮展板边框；松开修饰键且未拖拽时恢复穿透状态。
- **标题栏设置按钮热区豁免**：当 `overlay.show_header == true` 且展板处于非贴边展开态（`Expanded`）时，最右侧设置按钮上报窗口内逻辑热区；光标命中该热区时临时解除点击穿透（Windows 临时移除 `WS_EX_TRANSPARENT`，macOS 临时取消 `ignoresMouseEvents`）并豁免窗口拖拽拦截（Windows `WM_LBUTTONDOWN` 放行给 GPUI，macOS 临时关闭背景拖拽），移出热区即恢复穿透；当关闭标题栏或处于 `DockedEdge` 贴边态时，热区强制清空/失效，绝不误拦截底层窗口点击。

### 桌面展板总开关规则

- `overlay.enabled`（默认 `true`，缺省字段按 `true` 兼容旧配置）是桌面悬浮展板总开关，可在设置「常规」的「桌面悬浮展板」、设置「展板与贴边」的「显示桌面展板」或托盘右键菜单「隐藏桌面展板 / 显示桌面展板」切换。
- 关闭后桌面展板立即隐藏：不创建可见启动窗口、不触发悬停/贴边/拖拽、不响应修饰键解锁，并清空标题栏设置按钮热区与 `drag_unlocked`；关闭状态持久化到 `config.toml`，重启后保持隐藏。任务栏状态条、托盘图标、悬停详情卡片与设置窗口继续独立工作。
- 关闭期间托盘图标或任务栏状态条左键单击不切换展板形态；双击打开设置、右键菜单与悬停卡片保持正常；悬停卡片右上角设置按钮打开/激活设置窗口时同时请求立即收起卡片。
- 重新开启后按原有位置与贴边状态恢复显示且不抢占前台焦点。

### 贴边吸附与两态展示规则

- **功能开关与停靠边解耦**：
  - `dock.enabled` 是用户显式控制的「靠边自动隐藏」能力总开关，仅由设置窗口或托盘菜单切换；面板被拖离边缘恢复自由悬浮时，**不得修改 `dock.enabled`**。
  - `dock.edge`（`None` / `Left` / `Right` / `Top`）仅记录面板当前实际停靠的边缘，由面板位置与拖拽松手检测决定，不反向修改 `dock.enabled`。
  - 设置界面仅保留「靠边自动隐藏」开关，不提供独立的「贴边方向」手动选择项；托盘右键菜单与该总开关语义保持一致。
- **可吸附边缘与触发规则**：
  - 仅支持工作区左（`Left`）、右（`Right`）、顶（`Top`）三边吸附，底部预留给系统任务栏/Dock。
  - 当 `dock.enabled == true`：开启瞬间若面板当前已处于左/右/上任意边缘吸附阈值内，则立即吸附隐藏，否则保持原地自由悬浮；用户将面板拖至左/右/上任意一边松手且距对应工作区边缘 `<= snap_threshold_px`（按 DPI 缩放）时，自动吸附到该边并进入 `DockedEdge`；拖回屏幕中间松手则设 `dock.edge = None` 并落定 `Expanded` 自由悬浮（总开关维持开启）。
  - 当 `dock.enabled == false`：禁止拖拽触发吸附；关闭瞬间若面板正处于贴边状态，立即将 `dock.edge` 置为 `None` 并恢复 `Expanded` 自由悬浮态。
- **展示两态规则**：
  - 展板仅有 `DockedEdge` 与 `Expanded` 两态，非贴边时固定展开。旧配置中未使用的字段由 serde 忽略。
  - `DockedEdge`：贴边收起态，仅在吸附边露出 `peek_strip_px` 细条，颜色映射全部有效数据源的最高已用百分比；左/右贴边尺寸为 `(peek_strip_px, expanded_h)`，顶贴边尺寸为 `(expanded_width, peek_strip_px)`，动效为单轴平滑滑出/收回。拖拽开始或关闭靠边自动隐藏时立即切回 `Expanded`。
  - `Expanded`：自由悬浮与贴边滑出的唯一明细形态，统一使用 `expanded_width` / `expanded_height` 与展开态定宽内容，展示各数据源全部窗口/模型明细、副标题与重置倒计时。
  - 主展板仅保留贴边态 `DockedEdge <-> Expanded` 的滑出与收回；自由悬浮态不再响应悬停切态，始终维持 `Expanded`。
  - 托盘图标与任务栏状态条左键单击仅在桌面展板开启且 `dock_edge() != DockEdge::None` 时在 `DockedEdge <-> Expanded` 间切换；自由悬浮态左键单击不再切换展板形态。
- **动画效果与响应延迟**：
  - 动画效果 `hover.animation_style` 支持三档：`Smooth`（顺滑临界阻尼弹簧）、`Snappy`（高频疾速弹簧）与 `None`（关闭动画，单帧直达目标尺寸并取消渐隐过渡）；设置页「动画效果」仅控制该字段，不修改响应延迟。
  - 状态流转防抖仅使用有效延迟字段：贴边滑出 `dock.show_delay_ms`（设置页「贴边滑出延迟」）、贴边收回与托盘/任务栏悬停卡片隐藏 `dock.hide_delay_ms` + `tray.hide_delay_ms`（「移出收起延迟」）、托盘/任务栏悬停弹窗 `tray.hover_delay_ms`（「托盘弹窗延迟」），默认均为 `0ms`（可配置范围：触发/弹窗 `0..=2000ms`、收起 `0..=5000ms`）；在「展板与贴边」设置中通过「标准（`90ms` / `260ms` / `120ms`）/ 快速（`40ms` / `150ms` / `50ms`）/ 极速（全 `0ms`）」响应预设一键联动三条延迟或被任一 3 条滑动条调节（触发 `0..=300ms`、收起 `0..=500ms`、托盘弹窗 `0..=300ms`，步长 `10ms`，支持点击轨道与按住拖动实时生效，配置文件手动超出滑块上限时保持真实数值显示；处于拖拽解锁态时不触发自动收起）。响应速度预设与动画效果互相独立且不改配置结构，已有配置按延迟值自动映射到对应预设；延迟值与三档预设均不匹配（例如单独拖动滑动条或手动改配置）时，预设行显示「自定义」选中态，避免出现无选中项的悬空状态。

### 托盘悬停卡片触发规则

- **仅本图标触发**：Windows 托盘悬停卡片仅在光标真正位于 `peek-panel` 自身托盘图标上时触发；光标经过任务栏“显示隐藏的图标”箭头 `^` 或其他系统托盘图标时不得触发。
- **真实悬停确认**：托盘图标矩形由 `Shell_NotifyIconGetRect` 查询，仅接受 `S_OK` 且宽高有效的矩形（`S_FALSE` 表示图标已隐藏）。针对 Windows 11 在图标隐藏于溢出区且浮层未展开时仍可能返回 `S_OK` 及任务栏 `^` 按钮矩形的情况，观察循环还必须先收到 Shell 投递到本托盘回调窗口的 `WM_MOUSEMOVE`（`TrayHandle::hover_seq` 递增）才确认矩形命中；光标离开该矩形或矩形发生变化时立即清除确认状态。
- **溢出浮层展开态**：用户点击 `^` 展开隐藏图标浮层并将光标移动到其中真正的 `peek-panel` 图标上时，Shell 投递本图标鼠标移动事件且 `Shell_NotifyIconGetRect` 返回浮层内的真实图标矩形，按正常悬停显示卡片；浮层收起后恢复为拒绝 `^` 按钮矩形。

### Windows 托盘优雅关闭规则

- 托盘消息窗口收到 `WM_CLOSE` 时调用 `UiRuntimeState::request_quit()` 并返回 `0`，交由主退出流程销毁托盘图标、任务栏状态条并退出，不直接销毁窗口或结束进程。
- 收到 `WM_QUERYENDSESSION` 时返回 `1` 允许系统继续注销/关机；收到 `WM_ENDSESSION` 时仅当 `wParam != 0`（会话确实结束）调用 `UiRuntimeState::request_quit()` 并返回 `0`。
- 该规则保证 MSI 升级/卸载通过 `util:CloseApplication` 投递的关闭消息以及系统关机时均能优雅退出并清理托盘与任务栏资源。

### Windows 托盘菜单与更新通知规则

- **托盘与状态条共用右键菜单**：系统托盘图标与任务栏状态条的右键菜单共用同一份菜单构建与处理逻辑。
- **托盘右键菜单分组顺序**：由纯函数 `build_tray_menu_entries` 组装固定 4 组、组间以 `MF_SEPARATOR` 分隔（共 3 条分隔线）：
  1. 快捷操作组：`立即刷新额度`；
  2. UI 设置组：`隐藏桌面展板` / `显示桌面展板`、`靠边自动隐藏 ✓` / `靠边自动隐藏`、`临时关闭点击穿透` / `开启点击穿透`、`隐藏任务栏状态条` / `显示任务栏状态条`；
  3. 功能设置组：`开机自启 ✓` / `开机自启`（`!is_autostart_available()` 时置灰禁用）、`打开设置` 与常驻更新项；
  4. 退出组：`退出`（DEV 构建为 `退出 Peek Panel DEV`，来自 `app_identity::TRAY_QUIT_LABEL`）。
- **打开设置菜单项**：位于功能设置组中动态更新项正上方，点击复用托盘/状态条双击的 `request_open_settings` 入口打开或激活设置窗口。
- **常驻更新菜单项**：更新项文案随 `UpdateManager` 状态变化：`Ready` 显示 `安装新版本 v{ver}`、`Available` 显示 `发现新版本 v{ver}`、`Downloading` 显示 `正在下载更新 v{ver}...`（无版本号时省略版本）、`Checking` 显示 `正在检查更新...`、`Installing` 显示 `正在安装更新...`，其余（`Idle` / `UpToDate` / `Error`）显示 `检查更新`；版本号展示统一去除已有 `v` 前缀避免重复 `vv`。点击该菜单项始终请求打开/切换设置窗到「关于与更新」，且当 phase 为 `Idle` / `UpToDate` / `Error` 且 `!update_manager.is_busy()` 时同步调用 `spawn_check` 立即开始检查。
- **托盘 tooltip 就绪后缀**：`format_tray_tooltip` 在基础 `{APP_NAME} ({pct}%)` 之外，仅当 phase 为 `Ready` 时追加 ` · 新版本 v{ver} 已就绪`。
- **系统通知与点击直达**：观察线程监听 `UpdateManager::revision()` 变化刷新托盘 tooltip，并检测 `has_pending_ready_notification()` 后通过 `TrayHandle::request_update_notification()` 投递 `WM_TRAY_NOTIFY_UPDATE`（宿主 `HWND` 尚未就绪时返回 `false` 并在后续 tick 重试，避免启动瞬间丢失通知）；托盘线程消费 `take_ready_notification()` 后以 `NIF_INFO` 修改托盘图标，标题为 `{APP_NAME} 更新已就绪`，正文为 `新版本 v{version} 已下载完成，点击前往更新页面安装。`，优先加载内嵌大图标并设置 `NIIF_USER | NIIF_LARGE_ICON`，加载失败回退 `NIIF_INFO`。收到 `NIN_BALLOONUSERCLICK` 时调用 `AllowSetForegroundWindow(当前进程 PID)` 并请求 `request_open_settings_about()`，直接打开/置顶设置窗口的「关于与更新」页以便点击「安装并重启」。

### 任务栏状态条样式与渲染规则

- **独立样式与兼容持久化**：`TaskbarConfig.token_style` 与 `TaskbarConfig.stock_style` 分别选择 Token 与股票状态条样式，字段缺省时按默认值兼容旧配置。Token 与股票各提供 7 套设置选择卡：共用紧凑单行、双行、圆角胶囊、大数字（小标识大数值）4 套，以及各自 3 套专属样式。Token 专属为组合双层信号柱（默认）、双进度条、双环；股票专属为价格行情（默认）、分时走势、极简涨跌。设置页卡片展示按真实样式绘制的效果预览，点击立即生效、持久化并触发状态条重绘。
- **Token 指标选取与双指标**：单指标样式优先选取 5h 窗口，其次每周窗口，再回退至最高值；双指标样式同时展示 5h（上层或上半圆）与每周（下层或下半圆）已用比例并独立填充，只有其一存在时简化为单层展示，二者均无周期时回退至最高值单层。组合双层信号柱采用 iPhone 双卡式上下两层独立信号柱组：每层为 4 根从左到右逐级升高的竖向圆角柱，按已用比例从左到右依次填充并为未满一柱的进度做部分填充，上层为 5h、下层为周额度，单周期时仅居中显示单层，且与横向双进度条明显区分。双环样式在同一圆周、相同半径上以上下两段独立进度弧展示用量，扣除左右各 25° 间隙后的可用圆弧按上 1/3 分配给 5h、下 2/3 分配给每周额度（取消等长半圆），上弧以 12 点方向居中、下弧以 6 点方向居中，左右留出计入圆端后的可见小间隙，浅色底轨与圆端，底轨与进度分别使用各自弧长并按自身百分比填充，中心显示该数据源真实 App 图标且不再外置重复图标，不采用内外同心环；单周期时延续单环居中图标。任务栏绘制与设置页预览共用 `core::taskbar` 的角度计算。Token 专属双指标/图形样式不重复显示数字，悬停详情卡片保留精确数值与窗口明细；保留阈值配色、历史有效值与首次异常 `!`、正常无数据 `--` 语义。
- **股票专属样式**：价格行情同时显示名称、现价与涨跌幅；分时走势显示名称涨跌幅并使用当日已有分时点位绘制迷你曲线，不触发额外请求；极简涨跌显示简称、方向箭头与省略百分号的带符号数值。共用与专属样式均保留红涨绿跌配色方案、两位小数精度、过期 `*` 标记与无数据 `--`。
- **按项测宽与完整项裁剪**：Direct2D/DirectWrite 按每项样式与文本独立测量宽度，避让规划使用同一组项宽与真实窗口宽度；空间不足时只裁剪尾部的完整项，不挤压或裁切半项，保留股票置顶与数据源顺序、最大展示数量与悬停详情卡片，不修改桌面展板。

### 任务栏状态条避让与稳定性规则

- **双通道第三方插件识别**：开启「自动避让其他任务栏插件」后，以约 `600ms` 为周期扫描主任务栏占用区间：
  - 通道 A 枚举 `Shell_TrayWnd` 直接子窗口（如内嵌式监控条），排除系统原生任务栏控件与自身窗口；
  - 通道 B 枚举顶层可见悬浮窗口，结合 `DWMWA_CLOAKED`、`DWMWA_EXTENDED_FRAME_BOUNDS`、无标题栏/浮窗样式与任务栏垂直覆盖度过滤，排除最大化窗口阴影擦边、隐藏窗及任务栏上方输入法浮窗。
- **双模式应用图标区左边界探测**：
  - `Lightweight`（默认）：读取系统 `TaskbarAl` 对齐注册表与 `ReBarWindow32` 边界，居左时以 `ReBarWindow32` 右界为基础参考，居中时在中线右侧保留保守安全区；
  - `Uia`：仅在启用状态条、开启避让且选中 `Uia` 时激活独立低频后台线程（`2.5s` 刷新、独立多线程 COM 上下文），通过 UI Automation 查询 `TaskbarFrame` 应用按钮并集右界（排除系统托盘按钮）并写入原子缓存；任意失败均安全回退到 `Lightweight`。
- **向右紧贴、向左顺延与空间不足降级**：以 `TrayNotifyWnd` 左侧留白并叠加手动水平偏移 `offset_x` 为基准右锚点，遇障碍物区间则向左顺延跳过并保留间距；若左界侵入应用图标安全区，先逐级缩减展示格数至 `1`，仍无法容纳时临时隐藏状态条并在空间恢复后自动重显。
- **迟滞防抖与防互推**：向左避让即时生效以防遮挡，向右回收需跨越移动死区并持续稳定满足延时才允许回移；悬停状态条或展示 `TrayCard` 期间冻结位置回收；短周期内发生往返互推振荡时自动锁定右移退让冷却期；日常仅在位置或尺寸变化时移动窗口，避免无意义抢占 `HWND_TOP`。

### 视觉色标、透明外观与动态高度规则

- **背景与前景透明度分离**：
  - `overlay.opacity`（`0.2..=1.0`）控制整体前景（文字、进度条、贴边色条）可见度；`overlay.background_opacity`（`0.0..=1.0`）独立控制主展板外框底色、外边框及展开态子卡片底色/边框的透明度，设为 `0.0` 时完全透明无底框，仅保留文字与状态色。
  - 处于拖拽解锁态（`drag_unlocked == true`）时，即使 `background_opacity == 0.0` 仍临时显示微弱半透明底与蓝色高亮边框，确保全透明状态下可清晰定位拖拽边界；松开后恢复原透明度。
  - `DockedEdge` 静止状态色条仅受 `opacity` 控制，不受 `background_opacity` 归零影响；托盘悬停卡片（`TrayCardView`）固定保持常规深色卡片外观，不受主展板透明/纯文字配置影响。
- **统一顶栏、底部更新时间与主展板外观开关**：
  - 主展板（`BoardView`）与托盘/任务栏悬停卡片（`TrayCardView`）共用同一顶栏结构：左侧 `"Peek Panel"`（`12.0px`，主文字色；DEV 构建下紧随统一 `DEV` 徽标，主展板在拖拽解锁态再紧跟 `"拖动模式"` 提示），右侧横向排布按全局主指标策略计算的 `峰值 N%`（`11.0px`、状态色、不换行）与 `20×20` 设置齿轮图标按钮；两者共用 `ui::theme::peak_from_snapshots` 与 `ui::theme::settings_icon_button`。
  - 两者底部均右对齐展示最近更新时间 `更新于 HH:MM:SS`（存在有效 `updated_at > 0` 时渲染，`10.0px`，弱化文字色，共用 `ui::theme::updated_at_footer` / `ui::theme::updated_at_footer_with_dev`）。主展板在 `Expanded` 态展示该时间戳，`DockedEdge` 贴边细条不展示；关闭 `show_header` 仅隐藏顶栏与设置按钮热区，底部时间戳仍保留；DEV 构建下关闭 `show_header` 时在同一底部时间戳行内（不新增行高）展示 `DEV` 徽标。托盘悬停卡片设置按钮点击后唤起设置窗口并立即收起卡片。
  - `overlay.show_header`（默认 `true`）控制是否显示主展板顶部标题栏（仅在非贴边展开态 `Expanded` 渲染；关闭时不渲染、不占高度）。
  - `overlay.text_only`（默认 `false`）开启纯文字极简模式，展开态省略进度条与子卡片底框，仅渲染对齐文字与状态色。
- **面板内额度行展示排序**：主展板展开态卡片、纯文字模式与托盘/任务栏悬停卡片对每个数据源内部所有额度行在展示层做稳定排序：所有小时项优先，其次周项，再月项，未知周期最后；同一周期保留原始顺序。优先依据 `window_minutes`（小时 `< 24h`、周约 `7d`、月 `>= 28d`），缺失时回退匹配 `id`/`label` 中的 `5h`、`7d`、`weekly`、`monthly`、`30d` 等标识。Agy 的 Gemini 与 Claude/GPT 等跨分组合并参与同一排序；仅影响展示顺序，不修改源数据、数据源顺序、过滤、主指标选取或任务栏选取。
- **订阅套餐标签（`ui::theme::plan_tag`）**：
  - 桌面展板展开态与托盘/任务栏悬停卡片的 `detailed_provider_card`、纯文字展开态的 `detailed_provider_text_block`，以及设置「数据源」页 `render_provider_row`，均在数据源名称右侧紧跟展示可选的 `QuotaSnapshot::plan` 标签（无套餐时不渲染）。
  - 胶囊标签与 `dev_badge` 尺寸对齐：`px(4.5)`、`py(1.5)`、`rounded(4.0px)`、`text_size(9.5px)`、`FontWeight::MEDIUM`、`line_height(10.0px)`、`whitespace_nowrap()`、`flex_shrink_0()`；采用低侵入中性配色，`TextPalette::DARK` 背景为 `rgba(0x0F172A_14)`，其余（含设置页 `TextPalette::LIGHT`）背景为 `rgba(0x94A3B8_24)`，文字色统一为 `rgb(palette.text_secondary)`。
  - 名称与标签组合在 `flex().items_center().gap(5.0px).min_w(0.0).overflow_hidden()` 行内，右侧状态徽标保持 `flex_shrink_0()` 不被挤压。
- **文字配色与系统主题自适应**：
  - `overlay.text_theme` 支持 `auto`（默认）、`light`（浅色字）、`dark`（深色字）。
  - 在 `auto` 模式下遵循防撞色规则：仅当背景接近透明（`background_opacity < 0.35`）时跟随系统应用深浅主题自动切换（浅色系统用深色字、深色系统用浅色字）；当背景仍为较深卡片（`background_opacity >= 0.35`）时保持浅色文字以维持对比度。手动选择 `light` 或 `dark` 时严格按所选渲染。
- **用量状态色标与口径一致性**（`ui::theme` 与 Windows 托盘/任务栏共用同一阈值规则）：
  - `< 60%`：正常（绿）；
  - `60% .. < 85%`：预警（黄）；
  - `>= 85%` 或异常/限流：危急（红）。
  - 深色字色板下状态色同步采用适配浅色桌面的高对比度色阶。
  - 贴边色条、任务栏状态条、托盘悬浮提示峰值及 macOS 菜单栏摘要统一遵循全局 `primary_metric` 策略（`Highest` / `FiveHour`）选取各数据源代表窗口；切换模式后通过 `UiRuntimeState` 版本递增即时同步全端渲染，无需等待网络重抓。
- **结构指纹与实测高度缓存**：托盘卡片通过 `platform::snapshots_layout_signature` 校验数据源结构（数量、窗口行数——数据源状态正常但无可用窗口时按 1 行空态提示计入、状态类型、时间戳有无），主展板通过 `platform::board_layout_signature` 额外纳入外观结构（`show_header`、`text_only`）校验实测高度缓存，避免周期性数值刷新引起高度抖动，并在外观切换后自动失效旧缓存。`BoardView`（仅在非动画且非贴边态）与 `TrayCardView` 均在稳态通过 `on_children_prepainted` 上报实测逻辑高度；无实测值时回退到 `estimate_board_logical_height` / `estimate_tray_card_logical_height` 估算值，并受当前显示器工作区可用高度钳制。高度估算在存在有效 `updated_at > 0` 时统一追加底部时间戳行高度（普通模式 `+24`、纯文字模式 `+20`），主展板与悬停卡片共用同一逻辑，不重复叠加。
- **全局图标统一（Windows）**：应用唯一图标源位于 `assets/icon.svg` 与多分辨率 `assets/icon.ico`，构建期通过 `build.rs`（`winresource`）以固定资源 ID `1` 嵌入可执行文件，Windows 托盘图标与设置主窗口标题栏/任务栏图标均直接加载该内嵌资源（`LR_SHARED`），保证托盘、设置窗口、可执行文件与快捷方式视觉一致；托盘数据更新仅刷新悬浮提示文本。DEV 构建下 `build.rs` 读取 `assets/icon.ico` 全部 PNG 帧（`16/24/32/48/64/256` 六档），解码为 RGBA8 后在每帧右下角按 `scale = max(min(w, h) / 16, 1)` 绘制 `#F59E0B` 底色 `#111827` 像素字样的 `3×5` `DEV` 角标，重新编码为标准 ICO 写入 `OUT_DIR/icon-dev.ico` 并仍以资源 ID `1` 嵌入；正式版直接嵌入原始 `assets/icon.ico` 保持不变。macOS 安装包使用由同一 SVG 图形精确生成的 1024×1024 RGBA `assets/icon.png`，发布时经 `sips` + `iconutil` 转换为 `AppIcon.icns` 并作为 DMG 卷图标（`.VolumeIcon.icns`）。

### DEV 与正式版视觉标识及壳层隔离规则

- **统一身份与目录隔离**：`core::app_identity::IS_DEV` 以 Debug 构建为真；DEV 版设置窗口标题使用 `Peek Panel DEV 设置`，托盘提示使用 `Peek Panel DEV` / `Peek Panel DEV ({pct}%)`，配置与更新缓存目录隔离至 `peek-panel-dev`，后台自动更新与开机自启在 Debug 构建禁用（自启查询固定 `false`、写入空操作，托盘菜单项置灰且不读写 `HKCU\...\Run\PeekPanel`）。
- **Windows 原生壳层标识**：DEV 构建下托盘回调窗口类名/标题改为 `PeekPanelDevTrayHost` / `PeekPanelDevTray`，任务栏状态条子窗口类名/标题改为 `PeekPanelDevTaskbarStrip` / `PeekPanelDevTaskbar`，托盘右键菜单退出项使用 `退出 Peek Panel DEV`（正式版为 `退出`）；正式版类名、标题与菜单文案保持不变。任务栏状态条在 DEV 版额外以 `extra_width = round(28 * scale)` 预留紧凑 `DEV` 徽标槽位参与避让与总宽计算，胶囊背景外叠加琥珀色圆角描边（`rgba(245, 158, 11, 210)`、向内缩半个线宽），并在胶囊最左侧垂直居中绘制 `#F59E0B` 橙底 `#111827` 加粗小号 `DEV` 圆角徽标，数据源格统一从徽标右侧起始排列，避免与图标或百分比重叠；正式版 `extra_width == 0`，布局与绘制保持不变。
- **macOS 菜单栏前缀**：初始标题在 DEV 版为 `Peek DEV`（正式版 `Peek`）；`format_menubar_summary` 在 DEV 版空态返回 `Peek DEV`，非空时统一添加 `DEV · ` 前缀，正式版摘要格式保持不变。
- **全端 GPUI `DEV` 徽标**：`ui::theme::dev_badge(palette)` 渲染半透明琥珀底（`rgba(0xF59E0B_33)`）的 `9.5px` 加粗 `DEV` 徽标（`px(4.5)` / `py(1.5)` / `rounded(4px)` / 行高 `10px`），浅色字色板下文字为 `#FBBF24`，深色字色板下为 `#B45309`；主展板顶栏（标题后、拖动模式前）、主展板关闭标题栏时的底部时间戳行、托盘悬停卡片顶栏左侧、设置侧栏 DEV 双行品牌区版本号右侧、设置「关于与更新」当前版本号右侧均按 `IS_DEV` 条件展示。设置侧栏 DEV 品牌区采用紧凑双行（首行 `Peek Panel`，次行 `v{CURRENT_VERSION}` + `DEV` 徽标）避免在 `164px` 宽度内截断；常规页「开机自启」在 `platform::is_autostart_available() == false` 时渲染不可点击的弱化禁用开关且不添加额外说明文案。

### 跨平台能力现状边界

- **Windows（完整支持）**：支持固定透明画布主展板、修饰键自定义拖拽与松手贴边吸附、统一内嵌应用图标的系统托盘（动态刷新含更新就绪后缀的悬浮提示、4 组右键菜单与更新就绪原生系统通知点击直达更新页）、托盘/任务栏双锚点悬停卡片、`Shell_TrayWnd` 任务栏内联状态条（含 Explorer 重启重建与深浅主题适配）、注册表登录自启、单例设置窗口唤起与深色标题栏。
- **macOS（基础支持）**：支持 `NSStatusItem` 菜单栏摘要文本、菜单栏悬停毛玻璃卡片、桌面悬浮主展板穿透/拖拽与 `DockedEdge <-> Expanded` 两态切换；当前尚未接入菜单栏右键/设置窗唤起入口、拖拽后自动贴边吸附落盘及登录自启实现。

## 模块职责

| 模块 | 职责 |
| --- | --- |
| `platform::mod` | 定义 `UiRuntimeState`（含 `overlay_enabled` 总开关、`tray_card_hide_requested` 一次性收起请求、`animation_style`、`primary_metric`、`taskbar_avoid_overlap`、`taskbar_bounds_mode`、`taskbar_offset_x` 与 Antigravity 池开关状态同步）、精简后的 `BoardLayoutMetrics`（仅展开态尺寸）与 `BoardMeasuredHeights`（仅展开态实测高度）、结构指纹与展开态逻辑高度估算函数（统一包含底部时间戳高度），以及跨平台自启能力判定 `is_autostart_available()`（仅 Windows 正式版可用）与外部链接/目录打开入口（Windows 在独立后台线程内执行 `ShellExecuteW` 并带 `explorer.exe` 回退） |
| `platform::windows::desk` | 从 GPUI 窗口提取 `HWND`，配置无边框置顶/透明/DWM 外观，按 `overlay_enabled` 初始化主展板可见性，管理动态 `WS_EX_TRANSPARENT` 切换、主展板拖拽（开始处于 `DockedEdge` 直接切至 `Expanded`，松手未贴边落定 `Expanded`）与安全取消/松手贴边收敛，并为设置主窗口绑定统一内嵌应用图标 |
| `platform::windows::dock` | 计算 DPI 缩放、显示器工作区、固定透明画布矩形（`canvas_rect`）、可见面板矩形（`visible_rect`）、三边吸附判定与悬停卡片锚点定位；统一以展开态尺寸计算画布与贴边单轴尺寸，并简化自由悬浮靠右/靠底钳制逻辑 |
| `platform::windows::observer` | 统一观察循环：按版本号增量同步快照与配置，按当前主指标策略联动托盘提示/任务栏/UI 刷新，监听 `UpdateManager::revision()` 变化刷新托盘 tooltip 并在存在待发就绪通知时投递（`host_hwnd` 未就绪时后续 tick 重试），跟踪桌面展板显隐切换（关闭时取消拖拽、隐藏并设置穿透、跳过展板修饰键与悬停逻辑，开启时重算并同步画布后无焦点显示），探测修饰键与光标位置，仅驱动贴边态 `DockedEdge <-> Expanded` 延时滑出/收回与独立于展板开关的悬停卡片显隐，并消费卡片立即收起请求；通过 Shell 鼠标回调序号确认托盘图标真实悬停，避免隐藏图标时误命中 `^` 按钮 |
| `platform::windows::tray` | 独立 Win32 消息循环：加载与可执行文件同源的内嵌系统托盘图标并更新含 `APP_NAME` 与就绪版本后缀的额度悬浮提示、通过定时防抖区分单击（仅桌面展板开启且 `dock_edge() != DockEdge::None` 时在 `DockedEdge <-> Expanded` 间切换）与双击（打开设置）、提供固定 4 组右键菜单（快捷操作 / UI 设置 / 含自启、打开设置与常驻更新项的功能设置 / 退出，按 `IS_DEV` 区分窗口类名/标题/退出文案，DEV 或无自启能力时置灰禁用自启项，点击打开设置复用双击入口，点击更新项打开/切换「关于与更新」并在空闲/已是最新/错误且不忙碌时触发立即检查）、通过 `WM_TRAY_NOTIFY_UPDATE` 投递带内嵌大图标回退的 `NIF_INFO` 更新就绪系统通知并处理 `NIN_BALLOONUSERCLICK` 直达更新页，以 `S_OK` 校验 `Shell_NotifyIconGetRect` 结果同时转发本图标 `WM_MOUSEMOVE` 悬停序号，并处理 `WM_CLOSE` / `WM_QUERYENDSESSION` / `WM_ENDSESSION` 触发优雅退出 |
| `platform::windows::taskbar` / `taskbar_avoid` | 独立 Win32 线程：在 `Shell_TrayWnd` 内创建分层子窗口（DEV 使用独立类名与标题）、锚定于 `TrayNotifyWnd` 左侧并避让其他任务栏插件与图标区，在线程内复用 WIC + Direct2D + DirectWrite 按 `TaskbarConfig` 的 Token/股票样式将 `assets/providers/` 官方内嵌图标位图、数值/双层信号柱/双进度条/双环、股票行情/已有分时曲线/极简涨跌渲染至 32bpp 预乘 DIB 并通过 `UpdateLayeredWindow` 提交；每项独立测宽并让避让规划共用项宽，空间不足裁剪完整尾项，保留顺序数量与悬停详情；监听 `TaskbarCreated` 应对 Explorer 重启；左键单击仅在桌面展板开启且处于贴边态时在 `DockedEdge <-> Expanded` 间切换；DEV 版通过 `LayoutQuery::extra_width` 预留左下 `DEV` 徽标槽位并叠加琥珀描边与橙底加粗 `DEV` 徽标，正式版 `extra_width == 0` 行为不变；另按需启动后台低频 UIA 线程缓存图标区右界 |
| `platform::windows::autostart` | 正式版读写 `HKCU\...\Run\PeekPanel` 登录自启注册表项；DEV 构建查询固定返回 `false` 且写入为空操作，绝不触碰正式版注册表项；同步查询 `SystemUsesLightTheme` 任务栏主题与 `AppsUseLightTheme` 应用深浅主题 |
| `platform::macos` | 通过 `objc2` / `objc2-app-kit` 在 GPUI 主线程协程内按全局主指标策略更新 `NSStatusItem` 文本（DEV 版初始为 `Peek DEV`、摘要带 `DEV · ` 前缀）、检测系统外观主题并维护主展板/菜单栏卡片 `NSWindow` 属性、按钮热区与位置；同步维护桌面展板总开关显隐（隐藏时 `orderOut` 并跳过展板悬停，恢复时同步尺寸位置并 `orderFrontRegardless`）、仅贴边态 `DockedEdge <-> Expanded` 两态切换与悬停卡片收起请求 |
| `ui::theme` | 集中维护深/浅两套文字与状态色板、`dev_badge` 统一 DEV 徽标、`plan_tag` 订阅套餐标签、进度条、展开明细卡片组件（含空可用池提示、数据源名称右侧套餐标签与额度行按小时/周/月/未知的稳定展示排序）、纯文字极简块组件，以及主展板与悬停卡片共享的齿轮图标常量、峰值计算、设置按钮与底部更新时间组件（支持同一行内附带 DEV 徽标） |
| `ui::board` | `BoardView` 桌面主展板：事件驱动唤醒、按策略同步峰值色标、统一顶栏（标题、DEV 徽标、拖动模式、峰值、设置按钮）与底部更新时间（关闭标题栏时 DEV 徽标并入时间戳行）、设置按钮热区上报、支持顺滑/疾速临界阻尼弹簧及无动画单帧直达、画布锚边对齐、背景透明/无标题/纯文字渲染、非贴边统一展开态明细（定宽使用 `expanded_width`）与稳态实测高度上报 |
| `ui::tray_card` | `TrayCardView` 悬停详情卡片：事件驱动唤醒、固定深色明细卡片外观，复用统一顶栏（标题后 DEV 徽标、峰值与设置按钮，点击设置立即请求收起卡片）、全量数据源明细（含名称右侧套餐标签）与底部更新时间，并通过 `on_children_prepainted` 上报实测内容高度 |
| `ui::settings` | 单例设置窗口按导航、通用组件和各页拆分。应用设置组包含常规（自启、桌面和托盘悬停开关）、展板与贴边（外观、交互、动画、延迟）、Windows 任务栏（开关、数量、避让、边界探测、偏移及 Token/股票各 7 套带真实效果预览的样式选择卡）。数据源组包含 Token 数据（额度源、默认指标、刷新）和股票行情（搜索、自选拖排、置顶及独立刷新）。关于与更新固定在底部，保留红点与托盘跳转。 |

### 行情展示

桌面展板和悬停卡片按自选顺序在额度之后追加行情卡片，允许只显示股票。自然高度参与实测，超过屏幕工作区后可滚动。桌面纯文字模式省略分时图。默认红涨绿跌，可反转。Windows 任务栏优先展示置顶股票，简称或代码和涨跌幅占两行，省略进度条，按文本宽度参与避让，与额度共享最多五格。

分时图使用 GPUI Canvas，整日横轴压缩午休，分别保留 11:30 和 13:00 两个相邻采样点，并为未来留白，纵轴以昨收为中心对称缩放。56px 高的图内以 1.5px 单调三次曲线连接连续分钟，缺失处断开，渐变填充并标记昨收。路径按数据和尺寸缓存，末端圆点随动画开关选择 250ms 缓动或立即定位。未返回正式分钟数据时，快照可在曲线末尾追加临时点。同一分钟的正式数据优先，悬停提示只吸附正式分钟点并避开指针。窗口隐藏、不可见或退出时停止请求动画帧。穿透展板通过平台观察循环获取相对坐标，保持非激活窗口语义。

## 流程

### 主展板交互状态机

```mermaid
stateDiagram-v2
    [*] --> DockedEdge : 启用贴边且 edge != None
    [*] --> Expanded : 未启用贴边或 edge == None

    DockedEdge --> Expanded : 光标移入边条超 dock.show_delay / 托盘或任务栏单击 / 拖拽开始 / 关闭靠边自动隐藏
    Expanded --> DockedEdge : 贴边态移出超 dock.hide_delay 且未解锁 / 托盘或任务栏单击 / 开关开启且拖拽松手或开启瞬间命中左或右或上边缘
```

### 悬停详情卡片触发与高度收敛流程

```mermaid
flowchart LR
    Cursor["光标命中任务栏状态条或托盘/菜单栏图标（Windows 托盘图标需 WM_MOUSEMOVE 确认）"] -->|停留 >= hover_delay| Calc["优先取指纹匹配的实测高度，否则用估算高度"]
    Calc --> Show["按锚点定位并无焦点显示 TrayCard 窗口"]
    Show --> Paint["GPUI 渲染明细并通过 on_children_prepainted 回报实测高度"]
    Paint -->|高度变化| Adjust["观察循环即时微调卡片窗口尺寸与锚点位置"]
    Show -->|光标离开锚点与卡片 >= hide_delay| Hide["无焦点隐藏卡片"]
```

## 关键决策

1. **Windows 主展板采用“固定最大透明画布 + 内部对齐动画”**
   - 直接在动画每帧调用 Win32 `SetWindowPos` 改变窗口尺寸会频繁触发 DirectComposition / GPU SwapChain 重建，导致严重卡顿与闪烁。
   - 因此 Windows 主展板一次性将 `HWND` 固定为足以容纳展开态的透明画布（关闭 DWM 圆角阴影避免透明框外露），在 GPUI 内部按锚定边对齐并缩放可见面板，同时由观察线程根据 `visible_rect` 动态切换穿透区域，兼顾无闪烁满帧动画与透明区点击穿透。
2. **展开/收起支持多档动画效果与单帧直达**
   - `BoardView` 关闭非激活窗口的 30fps 节流，支持通过 `request_animation_frame()` 结合临界阻尼弹簧解析解推进宽高过渡（提供 `Smooth` 顺滑与高频 `Snappy` 疾速两档），也支持设置为 `None` 关闭动画实现单帧直达目标尺寸并跳过透明度渐隐过渡；同时在「展板与贴边」提供「标准 / 快速 / 极速」一键响应预设联动触发与收起延迟，并与「动画效果」解耦，确保选项语义、选中态与实际生效配置一致。
3. **Windows 任务栏状态条通过 Direct2D + DirectWrite 与 `UpdateLayeredWindow` 实现清晰分层绘制与插件避让**
   - 嵌入 `Shell_TrayWnd` 并仅在初始化、Explorer 重启或被 XAML 宿主层遮挡时置于 `HWND_TOP`，以兼容 Windows 11 XAML 任务栏层；锚定于 `TrayNotifyWnd` 左侧，结合双通道障碍物扫描、可切换的轻量/异步 UIA 边界探测、缩格降级与迟滞防抖避让其他任务栏插件及应用图标；
   - 额度单元格采用「官方原版内嵌图标 + 百分比数值 + 底部细进度条」紧凑布局（纯额度时单格逻辑宽度为 `42px`），按全局 `primary_metric` 策略选取代表窗口并优先依据 `ProviderConfig` 类型精确映射图标（Codex / Antigravity / OpenCode 使用 `assets/providers/` 官方原版 PNG 并适配浅/深色任务栏，自定义扩展回退矢量脉搏图标）；渲染管线采用线程内复用的 WIC 解码并缓存 Direct2D `ID2D1Bitmap`、Direct2D `ID2D1DCRenderTarget`（`B8G8R8A8_UNORM` + `PREMULTIPLIED`）绑定 32bpp DIB 与 DirectWrite 灰度抗锯齿数字（优先 `Segoe UI Variable Text`，回退 `Segoe UI`），兼顾原版品牌辨识度、零每帧解码开销与 96 DPI 锐利清晰度。
4. **设置主窗口采用按需单例模式**
   - 设置窗口作为普通可缩放窗口由 `main.rs` 监听 `UiRuntimeState` 请求标记按需创建；已打开时再次触发仅激活并恢复置顶，关闭窗口时仅释放视图不退出常驻监控进程。
5. **靠边自动隐藏开关与停靠边状态正交分离**
   - 将用户偏好开关（`dock.enabled`）与空间位置状态（`dock.edge`）解耦，避免拖回屏幕中央时意外关闭自动隐藏能力，同时通过移除冗余的手动「贴边方向」选项让三边吸附交互完全符合直觉。
6. **主展板背景透明度与文字配色按需解耦**
   - 将背景透明度从整体透明度拆出并配合可隐藏标题栏、纯文字模式与 `auto` 防撞色文字主题，既支持极简无框桌面文字挂件，又确保常规卡片模式与拖拽操作不丢失可读性和视觉边界。
