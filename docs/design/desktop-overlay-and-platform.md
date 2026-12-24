# 桌面悬浮交互与平台适配子系统设计

本文档覆盖 `src/platform/`（跨线程运行时状态、布局几何与 Windows/macOS 系统壳层适配）与 `src/ui/`（GPUI 视图与视觉组件），整体依赖关系见 [architecture.md](architecture.md)。

## 目标

在保持低视觉侵入与不抢占前台焦点的前提下，提供流畅的桌面悬浮展板交互（点击穿透、修饰键拖拽、QQ 风格靠边隐藏、高刷弹簧展开/收起）、托盘/菜单栏/任务栏快捷入口与独立的设置主窗口；展板底部与 Windows 任务栏支持可选的打工人倒计时组件。

## 边界

### 负责

- 跨线程 UI 状态总线 `UiRuntimeState`：统一维护桌面展板总开关、一键隐匿（老板键）运行时状态、展板形态、靠边自动隐藏开关与当前停靠边、点击穿透、整体与背景透明度、标题栏/纯文字外观、Token 顶层总开关镜像、全局快捷键状态（小说翻页与老板键冲突警告）、系统主题缓存、动画效果与响应延迟参数、全局主展示指标模式、任务栏开关与避让策略（避让开关、左界探测模式、水平偏移）、悬停卡片可见性与立即收起请求、数据源专属池过滤开关、实测高度缓存、设置窗唤起与退出请求，并将用户改动同步持久化至 `config.toml`。
- 桌面窗口几何与 DPI 缩放计算：多显示器工作区适配、靠边吸附判定、固定透明画布定位与悬停卡片锚点定位。
- 平台壳层集成：Windows 托盘图标与菜单、Windows 任务栏分层子窗口状态条（含第三方插件碰撞避让与图标区安全边界探测）、Windows 登录自启与系统深浅主题感知；macOS 菜单栏 `NSStatusItem` 与 `NSWindow` 悬浮管理。
- GPUI 视图渲染：基于 GPUI Kit 1.0.0（单套 GPUI 0.3、内置资源主题与 Root）渲染主展板两态与弹簧动画、托盘悬停卡片、四源完整展示与展板底部打工人卡片（含统一空态与仅组件态），以及基于 `gpui-kit::component::setting::Settings` 模板的设置主窗口（常规与外观分组、数据源分组含「打工人」等 5 个一级直达页、系统分组）与统一视觉组件；设置页全部通用控件使用内置模板与字段；统一通过 gpui-kit 原生 `Notification` 提供设置页默认 Toast 与常驻 Root 系统通知投递。

### 不负责

- 不负责数据源抓取逻辑与网络轮询调度（仅只读消费 `SnapshotStore`，并在用户显式操作时发出刷新/重载信号）。
- 不在 `src/ui/` 中直接调用任何 Win32 或 AppKit API。

## 规则

### 窗口焦点与点击穿透规则

- **绝不抢占焦点**：主展板与托盘悬停卡片始终以非激活方式显示与移动（Windows 使用 `WS_EX_NOACTIVATE`、`WS_EX_TOOLWINDOW`、`WM_MOUSEACTIVATE -> MA_NOACTIVATE`、`SW_SHOWNOACTIVATE`；macOS 使用浮动窗口层级与透明背景）。
- **透明区域强制穿透**：在 Windows 固定透明画布模式下，画布中除当前可见面板以外的空白透明区始终保持点击穿透；仅当光标位于可见面板内且处于拖拽解锁、关闭点击穿透或命中标题栏设置按钮热区时接收鼠标输入。
- **拖拽解锁优先**：按住配置的 `drag_modifier`（`alt` / `ctrl` / `shift` / `ctrl_alt`）或正处于拖拽中时，临时解除点击穿透并高亮展板边框（非纯文字模式为蓝色，纯文字模式为高对比中性灰）；松开修饰键且未拖拽时恢复穿透状态。仅当 `overlay.click_through == true`（需按键拖动）且光标悬停主展板时，顶栏显示本地化「按住{key}拖动」提示（key 取当前 `drag_modifier` 的实际按键名 `Alt` / `Ctrl` / `Shift` / `Ctrl+Alt`）；按住正确修饰键进入拖拽解锁态后切换为「拖动模式」，松开且仍悬停时恢复提示，离开主展板隐藏两种文字；`click_through == false`（无需按键即可拖动）时始终不显示这两种文字。观察循环每 `16ms` 轮询光标、修饰键与拖拽态，鼠标静止时的按下/释放也会改变 UI 版本立即唤醒重绘。
- **标题栏设置按钮热区豁免**：当 `overlay.show_header == true` 且展板处于非贴边展开态（`Expanded`）时，最右侧设置按钮上报窗口内逻辑热区；光标命中该热区时临时解除点击穿透（Windows 临时移除 `WS_EX_TRANSPARENT`，macOS 临时取消 `ignoresMouseEvents`）并豁免窗口拖拽拦截（Windows `WM_LBUTTONDOWN` 放行给 GPUI，macOS 临时关闭背景拖拽），移出热区即恢复穿透；当关闭标题栏或处于 `DockedEdge` 贴边态时，热区强制清空/失效，绝不误拦截底层窗口点击。

### 四数据源统一展示与空态规则

- **四源与打工人组件无展示项空态**：以 `SnapshotStore::content_layout(ContentScope::Panel)` 判定当前是否存在可展示项（Token 总开关开启且有快照、行情启用且有自选、小说启用且 `show_in_panel` 开启且有当前页文本、自定义源启用且有启用的源；另含 `work_panel` 表示展板倒计时开关启用，`work_earned` 表示独立今日已赚参与布局）。主展板仅当四源都为空且 `work_panel == false`、`work_earned == false` 时视为空态：
  - 桌面主展板 `BoardView` 在内容区显示简洁居中的「暂无内容」（普通与纯文字模式、浅/深主题均取 `ThemePalette`），并同步更新结构指纹（`board_layout_signature_with_content`）与高度估算（`EMPTY_CONTENT_HEIGHT`）；仅倒计时或仅今日已赚启用时跳过空态并在底部渲染对应组件内容。
  - 托盘悬停卡片 `TrayCardView` 显示居中的「暂无内容」，结构指纹采用 `tray_layout_signature_with_content`；打工人组件不进入悬停卡片，因此仅组件启用（包括仅今日已赚）时悬停卡片仍为空态。
  - Windows 任务栏状态条在 `taskbar.enabled == true` 时不再因无格子而隐藏，而是显示紧凑的「暂无内容」单元格，并保留悬停卡片、左键贴边切换与右键菜单交互；仅打工人倒计时在任务栏启用（`show_in_taskbar == true`）时由组件倒计时格替代空态，仅今日已赚不产生任务栏格。
- **Token 关闭/无有效百分比的视觉退化**：主展板贴边细条不再按 0% 渲染，而使用柔和中性信息色 `palette.text.color_info`（纯文字单色调色板遵循去彩灰阶）；托盘 tooltip 仅在存在有效 Token 百分比时显示 `({pct}%)`，否则仅显示应用名称（就绪更新后缀照常追加）。
- **小说阅读展示**：`[novel].enabled && show_in_panel` 且当前页文本非空时，主展板与悬停卡片以完整自动换行卡片展示整页文字，绝不截断/省略/隐藏；Windows 任务栏开启时当前页文本与翻页步长由任务栏真实 DirectWrite 回传的 `fitted_chars` 统一决定，主展板/悬停卡片与任务栏同步展示同一段文本，`show_in_taskbar` 独立控制是否在任务栏显示，关闭或非 Windows 时沿用 `page_chars`。
- **自定义源展示**：`[custom].enabled` 时每个启用的源在主展板与悬停卡片展示名称与 `prefix + 提取值 + suffix` 完整换行文本；`taskbar = true` 的源额外进入 Windows 任务栏。请求失败且保留旧值时在名称旁显示黄色警示三角（纯文字/单色调色板映射为次级文字色）；首次失败无旧值时显示鉴权/错误状态文案。
- **底部更新时间口径**：主展板展开态与悬停卡片底部时间戳取 Token 快照与自定义源快照 `updated_at` 的最大值，并随 `ContentLayoutInfo.latest_updated_at` 参与高度估算。

### 打工人组件展示与重绘规则

- **展板底部卡片（倒计时与今日已赚独立组合）**：主展板处于 `Expanded` 态时，在数据源/小说/自定义源之后、底部更新时间之前按 `[work]` 独立开关渲染于底部区域；普通模式为带卡片底色的紧凑卡片，`overlay.text_only == true` 时无卡片底色且不渲染进度条底轨与填充，颜色全部取自当前 `ThemePalette`（深浅主题与纯文字去彩一致）。四种组合为：① `show_in_panel == false` 且今日已赚不可见：不渲染；② 仅 `show_in_panel == true`：展示倒计时卡片（模式标题、剩余时间或状态、进度百分比与 **2px 细进度条**，纯文字隐藏条）；③ `show_in_panel == false` 但今日已赚可见：不显示倒计时标题/剩余时间/百分比/细条，仅在底部渲染「今日已赚」行；④ `show_in_panel == true` 且今日已赚可见：同一底部卡片内展示倒计时与进度细条并追加「今日已赚」行。若其他数据源全部关闭，上述任一可见组合都会让展板跳过「暂无内容」空态。
- **今日已赚独立且仅展板**：`[work].show_today_earned` 默认关闭，独立于 `show_in_panel`；仅当该开关开启且 `salary` 为有效正数时在展板底部显示「今日已赚」行并以两位小数 `¥x.xx` 展示（`show_in_panel == false` 时为仅计薪模式）。无月薪时设置页开关禁用，清空月薪时同步删除保存值并关闭该开关与显示。今日已赚严禁进入 Windows 任务栏或托盘悬停卡片。
- **Windows 任务栏紧凑格与隔离**：仅当 `[work].show_in_taskbar == true` 时生成单元格，只显示倒计时文本/状态（节假日模式含下个假期名称），不显示百分比、进度条、图标或今日已赚；`show_in_panel` 与 `show_today_earned` 的任意组合都不影响任务栏单元格是否存在或其内容。单元格顺序为小说首位 → 打工人倒计时优先占一格 → 自定义源置顶 → 股票置顶 → Token，计入 `taskbar.max_items`（1..=5）上限，仅倒计时格存在时不再输出「暂无内容」空态格；仅今日已赚而不开任务栏倒计时时任务栏不显示打工人内容。
- **按分钟/秒刷新与隐藏停用**：主展板 `BoardView` 仅在展板可见且处于非贴边 `Expanded` 态并存在可见打工人内容时唤醒自身：今日已赚可见（含仅计薪模式或与倒计时同时可见）时对齐到下一整秒重绘，仅倒计时可见时对齐到下一整分钟重绘；展板隐藏、仅计薪/倒计时均不可见或贴边收起时不触发重绘请求，所有数值每次以本机当前时间重新计算，跨日、重启与系统唤醒后自然重算。Windows 任务栏在自身既有点检重绘中比对可见单元格内容，仅倒计时文本变化时触发一次绘制；任务栏禁用或未显示倒计时时不产生额外重绘，且不受今日已赚秒级刷新影响。

### 桌面展板总开关规则

- `overlay.enabled`（默认 `true`，缺省字段按 `true` 兼容旧配置）是桌面悬浮展板总开关，可在设置「常规」的「桌面悬浮展板」、设置「展板与贴边」的「显示桌面展板」或托盘右键菜单「隐藏桌面展板 / 显示桌面展板」切换。
- 关闭后桌面展板立即隐藏：不创建可见启动窗口、不触发悬停/贴边/拖拽、不响应修饰键解锁，并清空标题栏设置按钮热区与 `drag_unlocked`；关闭状态持久化到 `config.toml`，重启后保持隐藏。任务栏状态条、托盘图标、悬停详情卡片与设置窗口继续独立工作。
- 关闭期间托盘图标或任务栏状态条左键单击不切换展板形态；双击打开设置、右键菜单与悬停卡片保持正常；悬停卡片右上角设置按钮打开/激活设置窗口时同时请求立即收起卡片。
- 重新开启后按原有位置与贴边状态恢复显示且不抢占前台焦点。

### 一键隐匿（老板键）规则

- **配置与默认**：`[boss_key]` 默认 `enabled = false`、`hotkey = "Ctrl+Alt+H"`，设置页「常规」提供启用开关与常用预设快捷组（`Ctrl+Alt+H` / `Ctrl+Shift+H` / `Alt+H` / `Ctrl+Alt+B`，手改配置为预设外组合时显示「自定义」标签），修改后立即持久化并递增 UI 版本触发热键同步。
- **运行时隐匿与无损恢复**：`UiRuntimeState::all_hidden` 仅作为运行时原子状态，不写入 `config.toml`，也绝不调用 `set_overlay_enabled` / `set_taskbar_enabled`。有效展示判定统一收口为 `is_overlay_effectively_enabled()`（`overlay.enabled && !all_hidden`）与 `is_taskbar_effectively_enabled()`（`taskbar.enabled && !all_hidden`）：隐匿时桌面主展板（含贴边细条与展开态）、Windows 任务栏状态条与悬停卡片统一隐藏/跳过悬停，拖拽态与设置按钮热区清除并请求立即收起卡片；再次切换后按用户原持久化展板/任务栏开关与原有贴边/展开形态恢复显示，不抢占焦点（例如仅开任务栏未开展板时恢复后仍只显示任务栏）。
- **入口与托盘同步**：Windows 托盘线程 `WM_HOTKEY` 收到老板键 ID 区间（`0x300` 起步）时调用 `toggle_all_hidden()`；托盘/任务栏共用右键菜单在 UI 设置组的任务栏开关之后增加「隐藏全部面板 / 恢复全部面板」快捷项（文案随 `is_all_hidden()` 实时切换），点击直接切换运行时状态且保持静默。
- **热键生命周期与跨平台**：Windows 托盘线程以统一 `sync_hotkeys` 注销旧 ID 后按最新配置重新注册小说翻页（`[novel].enabled`）与老板键（`[boss_key].enabled`）热键，冲突/非法组合写入 `HotkeyStatus.boss_warnings` 供「常规」页即时警告，退出或 `WM_TRAY_QUIT` 时统一注销全部热键；外部 `config.toml` 热重载同步老板键配置到 `UiRuntimeState` 并重新注册。macOS 不注册全局老板键（仅编译保留配置与运行时隐匿状态，展板/卡片按有效判定隐藏），确保非 Windows 构建无裸 Win32 依赖。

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

### Windows 托盘菜单与更新状态规则

- **托盘与状态条共用右键菜单**：系统托盘图标与任务栏状态条的右键菜单共用同一份菜单构建与处理逻辑。
- **托盘右键菜单分组顺序**：由纯函数 `build_tray_menu_entries` 组装固定 4 组、组间以 `MF_SEPARATOR` 分隔（共 3 条分隔线）：
  1. 快捷操作组：`立即刷新额度`；
  2. UI 设置组：`隐藏桌面展板` / `显示桌面展板`、`靠边自动隐藏 ✓` / `靠边自动隐藏`、`临时关闭点击穿透` / `开启点击穿透`、`隐藏任务栏状态条` / `显示任务栏状态条`、`隐藏全部面板` / `恢复全部面板`（切换运行时一键隐匿）；
  3. 功能设置组：`开机自启 ✓` / `开机自启`（`!is_autostart_available()` 时置灰禁用）、`打开设置` 与常驻更新项；
  4. 退出组：`退出`（DEV 构建为 `退出 桌贴 DEV`，来自 `app_identity::tray_quit_label()`）。
- **打开设置菜单项**：位于功能设置组中动态更新项正上方，点击复用托盘/状态条双击的 `request_open_settings` 入口打开或激活设置窗口。
- **常驻更新菜单项**：更新项文案随 `UpdateManager` 状态变化：`Ready` 显示 `安装新版本 v{ver}`、`Available` 显示 `发现新版本 v{ver}`、`Downloading` 显示 `正在下载更新 v{ver}...`（无版本号时省略版本）、`Checking` 显示 `正在检查更新...`、`Installing` 显示 `正在安装更新...`，其余（`Idle` / `UpToDate` / `Error`）显示 `检查更新`；版本号展示统一去除已有 `v` 前缀避免重复 `vv`。点击该菜单项始终请求打开/切换设置窗到「关于与更新」，且当 phase 为 `Idle` / `UpToDate` / `Error` 且 `!update_manager.is_busy()` 时同步调用 `spawn_check` 立即开始检查。
- **托盘 tooltip 就绪后缀**：`format_tray_tooltip` 在基础 `{应用显示名} ({pct}%)` 之外，仅当 phase 为 `Ready` 时追加 ` · 新版本 v{ver} 已就绪`；应用显示名由 `app_identity::app_name()` 按当前语言返回（中文 `桌贴` / `桌贴 DEV`，英文 `Peek Panel` / `Peek Panel DEV`），当无有效 Token 百分比数据或 `tokens.enabled == false` 时基础部分仅显示 `{应用显示名}`（不显示 `(0%)`），就绪后缀规则不变。
- **托盘操作静默边界**：托盘/状态条右键菜单的所有操作一律静默，包括「立即刷新额度」、各开关切换、点击更新项触发的检查及其后续结果或失败，不在托盘侧弹出 Toast 或系统通知；后台定时刷新同样静默。Windows 旧 `NIF_INFO` 托盘气泡通知已移除，观察线程仅在 `UpdateManager::revision()` 变化时刷新托盘 tooltip/图标。
- **更新就绪系统通知与点击直达**：仅后台自动检查发现新版本并自动下载校验暂存进入 `Ready` 后按版本去重入队的通知，由 `main` 中启动即常驻的不可见、离屏透明最小 GPUI Root 通知宿主消费（不依赖设置窗口），经 gpui-kit 原生 `Notification::system()` 跨平台投递（Windows/macOS 通用）；Windows/macOS 共享同一标题 `{应用显示名} 更新已就绪` 与正文 `新版本 v{version} 已下载完成，点击前往更新页面安装。`，启动早期以 `set_app_identity` 注册 DEV/正式隔离身份。点击通知触发 `request_open_settings_about()` 打开或置顶设置窗口「关于与更新」页，不显示或激活隐藏的主展板；macOS 需从受信任的 `.app` 包运行以显示系统通知。

### 任务栏状态条样式与渲染规则

- **独立样式与兼容持久化**：`TaskbarConfig.token_style`、`stock_style` 与 `text_size` 分别选择 Token/股票样式与文字大小档位，字段缺省时按默认值兼容旧配置。Token 提供 5 套设置选择卡：共用紧凑单行、双行、大数字（小标识大数值）3 套，以及专属双进度条、双环（默认）；股票提供 6 套：共用紧凑单行、双行、大数字 3 套，专属价格行情（默认）、分时走势、极简涨跌。`text_size` 支持 `large`（默认，含字段缺省）与 `small` 两档，Token 与股票共用，即时生效并持久化。旧配置 `token_style = "rounded_capsule"` 或 `"signal_bars"` 兼容映射为 `rings`，旧 `stock_style = "rounded_capsule"` 兼容映射为内容等价的 `compact_single`，其余有效选择保持不变。设置页卡片展示按真实样式与当前文字大小档位绘制的效果预览，点击立即生效、持久化并触发状态条重绘。
- **Token 指标选取与双指标**：单指标样式优先选取 5h 窗口，其次每周窗口，再回退至最高值；双指标样式同时展示 5h 与每周已用比例并独立填充，只有其一存在时简化为单层展示，二者均无周期时回退至最高值单层。双环（默认）在同一圆周、相同半径上以上下两段独立进度弧展示用量，扣除左右各 25° 间隙后的可用圆弧按上 1/3 分配给 5h、下 2/3 分配给每周额度（取消等长半圆），上弧以 12 点方向居中、下弧以 6 点方向居中，左右留出计入圆端后的可见小间隙，按主题使用底轨与圆端，底轨与进度分别使用各自弧长并按自身百分比填充，中心显示该数据源真实 App 图标且不再外置重复图标，不采用内外同心环；单周期时延续单环居中图标。普通双行样式逐行显示“周期 百分比”；双进度条在每条进度条左侧仅保留周期标签（中性色）并按各自用量阈值着色条形，不显示百分比数字，单周期同样仅保留单标签与单条并收回原百分比及多余标签空位，无数据/错误沿用回退文案，设置预览同步省略百分比数字并按用量着色条形。Token 大数字保持图标在左、百分比在右横排放大。双环在存在有效数据时仅绘制图形（不附数字），无数据时回退为图标加状态文本；保留阈值配色、历史有效值与首次异常 `!`、正常无数据 `--` 语义。任务栏绘制与设置页预览共用 `core::taskbar` 的角度与尺寸常量。Token 专属双指标/图形样式不重复显示数字，悬停详情卡片保留精确数值与窗口明细。
- **股票专属样式**：紧凑单行显示名称与涨跌幅；大数字为紧凑单行的放大横排版，名称在左、涨跌幅在右、同一行垂直居中，名称与涨跌幅均使用大数字字号并保留涨跌色；价格行情同时显示名称、现价与涨跌幅；分时走势显示名称涨跌幅并使用当日已有分时点位绘制迷你曲线，不触发额外请求；极简涨跌显示简称、方向箭头与省略百分号的带符号数值。共用与专属样式均保留红涨绿跌配色方案、浅色任务栏下提高对比的涨跌色、两位小数精度、过期 `*` 标记与无数据 `--`。
- **数据源与打工人单元格顺序与小说排版渲染**：Windows 任务栏状态条按优先级组装单元格：小说格（`enabled && show_in_taskbar` 且当前页非空）优先排首位 → 打工人倒计时格（`[work].show_in_taskbar`，仅紧凑倒计时文本）优先占现有项目上限中的一格 → 自定义源中 `taskbar = true` 的启用源 → 股票自选中 `taskbar = true` 项 → Token 单元格；合计受 `max_items`（1..=5）限制，全部无内容时生成单个紧凑「暂无内容」单元格。小说格由 `AvoidancePlanner::max_available_slot_width` 基于与 `plan()` 相同的 `base_right`、`safe_left`、已合并障碍物与 `gap` 计算真实剩余连续安全槽宽 `remaining_slot_w`（严格扣除 `pad_x * 2` 与 `extra_width`，`extra_width` 含 DEV 徽标槽位）：宽度模式为默认 `remaining` 时目标宽即 `remaining_slot_w`（不受旧 `bar_w / 3` 限制），为 `custom` 时取 `taskbar_width_px * scale` 与 `remaining_slot_w` 的较小值；绘制字号为 `clamped_taskbar_font_size * scale`，仅在极端低任务栏高度下按 `strip_h` 做安全上限保护。绘制前调用 `CreateTextLayout` 二分查找 `fit_novel_text_to_box` 计算目标宽/行数/字号下恰好放下的最大字符数（单行 `DWRITE_WORD_WRAPPING_NO_WRAP` 约束 `width <= target_w`，多行 `WRAP` 约束 `lineCount <= taskbar_lines && height <= strip_h`，至少 1 字），随后调用 `report_novel_taskbar_fit` 上报驱动当前页与翻页步长同步；文本采用 `DWRITE_TEXT_ALIGNMENT_LEADING` 左对齐与 `DWRITE_PARAGRAPH_ALIGNMENT_CENTER` 垂直居中渲染，禁止固定宽度裁剪、`…` 省略号隐藏或让超宽文本触发避让 `Hide`；`compute_raw_placement` 的 `max_strip_w` 允许首个单元格含内边距/徽标后完整落入 `safe_left..base_right` 而正常显示。Lightweight 模式对居左与居中任务栏均按保守最大图标组宽度预留应用图标区（居中值在中线右侧叠加半个图标组宽度与 `gap` 并受系统托盘左界钳制），避免 Win11 XAML 图标群超出 `ReBarWindow32` 矩形时被遮挡。DEV 徽标固定绘制在状态条最左侧 `pad_x` 处，单元格起点为 `pad_x + DEV 徽标宽度 + item_gap`，与小说文字不重叠。自定义源格按 `prefix + 提取值 + suffix` 测量渲染，保留旧值的失败状态在末尾绘制黄色警示三角。
- **透明背景、文字大小档位与按项测宽**：状态条常态与悬停均不绘制整条圆角胶囊或灰底，透明区域通过不可见命中层保持悬停、点击与右键交互。100% 逻辑像素下状态条上下留白 1、左右留白 2；文字大小大档普通名称/数值/双行字号 14、大数字字号 18、图标 18，相邻普通数据项实际内容间距约 4px；小档普通字号 12、大数字字号 16、图标 16，相邻内容间距约 8px。双环为纯图形，环框 32 且环内图标 16 的尺寸在两档间保持不变，项间距跟随档位；任务栏可用高度不足时按可用高度等比缩小字号、图标与双环。测量、绘制、避让规划与渲染资源缓存刷新共用同一组物理像素指标、项宽与间距（避让呼吸间距 `gap` 独立于数据项内容间距）；空间不足时只裁剪尾部的完整项，不挤压或裁切半项，保留股票置顶与数据源顺序、最大展示数量与悬停详情卡片，不修改桌面展板。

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
  - 处于拖拽解锁态（`drag_unlocked == true`）时，即使 `background_opacity == 0.0` 仍临时显示微弱半透明底与高亮边框（非纯文字模式为蓝色 `BORDER_DRAG`，纯文字模式改为高对比中性灰主文字色边框），确保全透明状态下可清晰定位拖拽边界；松开后恢复原透明度。
  - `DockedEdge` 静止状态色条仅受 `opacity` 控制，不受 `background_opacity` 归零影响；托盘悬停卡片（`TrayCardView`）随应用解析后的浅/深主题使用共享调色板，继续传递 `text = false` 与彩色调色板，不受主展板透明/纯文字配置影响。
- **统一顶栏、底部更新时间与主展板外观开关**：
  - 主展板（`BoardView`）与托盘/任务栏悬停卡片（`TrayCardView`）共用同一顶栏结构：左侧本地化基础应用显示名 `app_identity::app_name_base()`（中文 `桌贴` / 英文 `Peek Panel`，不含 `DEV` 后缀，`12.0px`，主文字色；DEV 构建下紧随统一 `DEV` 徽标作为唯一 DEV 标识，避免出现 `桌贴 DEV [DEV]` 重复展示，主展板在需按键拖动且光标悬停时再紧跟本地化拖动提示：未解锁显示「按住X拖动」（次要文字色），按住配置键解锁或拖拽中显示「拖动模式」（信息强调色），`click_through == false` 或移出主展板时隐藏），右侧仅排布 `20×20` 设置齿轮图标按钮（顶栏不再展示峰值文本）；两者共用 `ui::theme::settings_icon_button`，主展板贴边色条继续使用 `ui::theme::peak_from_snapshots` 按全局主指标策略计算峰值。
  - 两者底部均右对齐展示本地化的最近更新时间（存在有效 `updated_at > 0` 时渲染，`10.0px`，弱化文字色，共用 `ui::theme::updated_at_footer` / `ui::theme::updated_at_footer_with_dev`）。主展板在 `Expanded` 态展示该时间戳，`DockedEdge` 贴边细条不展示；关闭 `show_header` 仅隐藏顶栏与设置按钮热区，底部时间戳仍保留；DEV 构建下关闭 `show_header` 时在同一底部时间戳行内（不新增行高）展示 `DEV` 徽标。托盘悬停卡片设置按钮点击后唤起设置窗口并立即收起卡片。
  - `overlay.show_header`（默认 `true`）控制是否显示主展板顶部标题栏（仅在非贴边展开态 `Expanded` 渲染；关闭时不渲染、不占高度）。
  - `overlay.text_only`（默认 `false`）开启纯文字极简模式，展开态省略进度条、子卡片底框与行情分时图，仅渲染对齐文字；整块展板（顶栏标题、DEV 徽标、拖动提示、数据源纯文字块、贴边色条与行情纯文字行）应用单色去彩调色板，完全不含红/绿/黄/蓝等彩色。
- **面板内额度行展示排序**：主展板展开态卡片、纯文字模式与托盘/任务栏悬停卡片对每个数据源内部所有额度行在展示层做稳定排序；其他数据源全局按小时 → 周 → 月 → 未知周期排序，同周期保留原始顺序；Agy 按池优先分组（保持池首次出现的顺序，不按固定池名重排），池内按小时 → 周 → 月 → 未知周期稳定排序，缺失周期不补位。周期分类优先依据 `window_minutes`（小时 `< 24h`、周约 `7d`、月 `>= 28d`），缺失时回退匹配 `id`/`label` 中的 `5h`、`7d`、`weekly`、`monthly`、`30d` 等标识；Agy 池依据标识/标签区分 Gemini 与 Claude/GPT。仅影响展示顺序，不修改源数据、数据源顺序、过滤、主指标选取或任务栏选取。
- **订阅套餐标签（`ui::theme::plan_tag`）**：
  - 桌面展板展开态与托盘/任务栏悬停卡片的 `detailed_provider_card`、纯文字展开态的 `detailed_provider_text_block`，以及设置「数据源」页数据源行，均在数据源名称右侧紧跟展示可选的 `QuotaSnapshot::plan` 标签（无套餐时不渲染）。
  - 胶囊标签与 `dev_badge` 共用内部 `compact_badge` 骨架统一尺寸：`px(4.5)`、`py(1.5)`、`rounded(4.0px)`、`text_size(9.5px)`、`line_height(10.0px)`、`whitespace_nowrap()`、`flex_shrink_0()`；`plan_tag` 使用 `FontWeight::MEDIUM` 与低侵入中性配色，`TextPalette::DARK` 背景为 `rgba(0x0F172A_14)`，其余（含设置页 `TextPalette::LIGHT`）背景为 `rgba(0x94A3B8_24)`，文字色统一为 `rgb(palette.text_secondary)`。
  - 名称与标签组合在 `flex().items_center().gap(5.0px).min_w(0.0).overflow_hidden()` 行内，右侧状态徽标保持 `flex_shrink_0()` 不被挤压。
- **共享浅/深调色板与文字配色规则**：
  - `ui::theme::ThemePalette` 统一维护浅色与深色两套外观调色板，包含主展板/悬停卡片背景、子卡片背景、边框、文字与状态色、进度条、提示底色与图标配色；主展板（含行情卡片与提示）与托盘悬停卡片共用同一调色板。
  - 主展板文字配色与托盘悬停卡片统一跟随「常规 → 主题」解析后的应用主题（`auto` 跟随系统、`light` 固定浅色、`dark` 固定深色）：浅色主题使用浅色背景与深色字，深色主题使用深色背景与浅色字，不再按 `background_opacity < 0.35` 绕开应用主题。移除 `OverlayTextTheme` 枚举、`OverlayConfig.text_theme` 字段、`UiRuntimeState` 的文字配色状态与设置项；旧 `config.toml` 中残留的 `text_theme = "dark" / "light" / "auto"` 字段由 serde 静默忽略并正常加载。
  - 纯文字模式（`overlay.text_only == true`）通过 `TextPalette::monochrome()` / `ThemePalette::monochrome()` 在选定明暗主题上调色板彻底去彩：保留当前主题 `text_primary` / `text_secondary` / `text_muted` 黑白灰三阶对比度；`color_ok` / `color_warn` / `color_crit` 统一映射为 `text_primary`（用量数值、峰值与贴边色条），`color_info` 与状态文字、警告图标映射为 `text_secondary`；`dev_badge` 去掉琥珀底与琥珀字，改用与 `plan_tag` 一致的中性灰阶底色与 `text_secondary` 文字；行情纯文字行价格与涨跌幅不调用 `stock_color` 而改用 `text_primary`，过期标记改用 `text_muted`，且不渲染分时图。
  - 浅色调色板使用高对比深色文字与状态色阶（告警/危急/涨跌色在浅色卡片与透明桌面上保持可读对比度），深色调色板保持原有高亮色阶；行情卡片在浅色表面采用高对比红涨绿跌映射。
- **用量状态色标与口径一致性**（`ui::theme` 与 Windows 托盘/任务栏共用同一阈值规则）：
  - `< 60%`：正常（绿）；
  - `60% .. < 85%`：预警（黄）；
  - `>= 85%` 或异常/限流：危急（红）。
  - 浅色调色板下状态色与警告色同步采用高对比度色阶，保证浅色背景上的告警、危急与涨跌色对比度。
  - Windows 任务栏状态条独立跟随系统任务栏主题（`SystemUsesLightTheme`），不受应用主题或主展板浅/深设置影响；浅色任务栏采用高对比用量色：`< 60%` 为 `#008A45`，`60% .. < 85%` 为 `#B45309`，`>= 85%` 及异常/错误为 `#DC2626`；深色任务栏保持原有高亮色阶。股票保留红涨绿跌语义，在浅色任务栏与浅色面板使用更高对比色，深色保持原色。
  - 贴边色条、任务栏状态条、托盘悬浮提示峰值及 macOS 菜单栏摘要统一遵循全局 `primary_metric` 策略（`Highest` / `FiveHour`）选取各数据源代表窗口；切换模式后通过 `UiRuntimeState` 版本递增即时同步全端渲染，无需等待网络重抓。
- **结构指纹与实测高度缓存**：托盘卡片通过 `platform::tray_layout_signature_with_content` / `snapshots_layout_signature` 校验数据源结构与内容统计（快照数量、窗口行数——数据源状态正常但无可用窗口时按 1 行空态提示计入、状态类型、时间戳有无、`ContentLayoutInfo` 的空态/Token 行数/行情行数/小说字数/自定义源行数与字数及打工人布局标志），主展板通过 `platform::board_layout_signature_with_content` 额外纳入外观结构（`show_header`、`text_only`）校验实测高度缓存，避免周期性数值刷新引起高度抖动，并在外观或内容结构切换后自动失效旧缓存。`BoardView`（仅在非动画且非贴边态）与 `TrayCardView` 均在稳态通过 `on_children_prepainted` 上报实测逻辑高度；无实测值时回退到 `estimate_board_logical_height_with_content` / `estimate_tray_card_logical_height_with_content` 估算值（空态、小说换行高度、自定义源行数、行情行数、主展板打工人卡片与今日已赚行均参与，悬停卡片高度估算忽略打工人组件，并受当前显示器工作区可用高度钳制）。高度估算在存在有效 `latest_updated_at > 0` 时统一追加底部时间戳行高度（普通模式 `+24`、纯文字模式 `+20`），主展板与悬停卡片共用同一逻辑，不重复叠加。
- **全局图标统一（Windows）**：应用唯一图标源位于 `assets/icon.svg` 与多分辨率 `assets/icon.ico`，构建期通过 `build.rs`（`winresource`）以固定资源 ID `1` 嵌入可执行文件，Windows 托盘图标与设置主窗口标题栏/任务栏图标均直接加载该内嵌资源（`LR_SHARED`），保证托盘、设置窗口、可执行文件与快捷方式视觉一致；托盘数据更新仅刷新悬浮提示文本。DEV 构建下 `build.rs` 读取 `assets/icon.ico` 全部 PNG 帧（`16/24/32/48/64/256` 六档），解码为 RGBA8 后在每帧右下角按 `scale = max(min(w, h) / 16, 1)` 绘制 `#F59E0B` 底色 `#111827` 像素字样的 `3×5` `DEV` 角标，重新编码为标准 ICO 写入 `OUT_DIR/icon-dev.ico` 并仍以资源 ID `1` 嵌入；正式版直接嵌入原始 `assets/icon.ico` 保持不变。macOS 安装包使用由同一 SVG 图形精确生成的 1024×1024 RGBA `assets/icon.png`，发布时经 `sips` + `iconutil` 转换为 `AppIcon.icns` 并作为 DMG 卷图标（`.VolumeIcon.icns`）。

### 全局快捷键与平台壳层规则（Windows）

- **托盘线程统一注册**：全局快捷键通过 Win32 `RegisterHotKey` / `UnregisterHotKey` 挂在 `tray` 线程消息循环，由 `WM_HOTKEY` 按 ID 区间分别驱动小说翻页（`SnapshotStore::novel_prev_page` / `novel_next_page`）与老板键（`UiRuntimeState::toggle_all_hidden()`），不新增额外线程。统一 `sync_hotkeys` 先注销全部旧 ID 再按最新配置重建：小说翻页仅在 `[novel].enabled == true` 时注册，老板键仅在 `[boss_key].enabled == true` 时注册；禁用或退出（`WM_TRAY_QUIT`/消息循环结束）时注销全部已注册 ID。配置或 UI 版本变化时观察线程向托盘线程投递同步消息，按最新 `prev_hotkey` / `next_hotkey` / `hotkey` 重建注册。
- **默认组合与小键盘兼容**：小说默认 `"Alt+-"` 同时注册主键盘 `VK_OEM_MINUS` 与 `VK_SUBTRACT`，`"Alt++"` 同时注册主键盘 `VK_OEM_PLUS` 与 `VK_ADD`，修饰符附带 `MOD_NOREPEAT`；常用预设还包括 `Alt+[ / Alt+]`、`Alt+, / Alt+.`、`Ctrl+Alt+Left / Ctrl+Alt+Right`。老板键默认 `"Ctrl+Alt+H"`，预设组合见上一节。
- **冲突状态反馈**：任一组合解析失败或 `RegisterHotKey` 失败（如被其他程序占用）时，将本地化冲突警告写入 `UiRuntimeState` 的 `HotkeyStatus`：小说翻页写入 `warnings` 并在设置「小说阅读」页展示，老板键写入 `boss_warnings` 并在设置「常规」页展示；对应功能禁用或全部成功时清空对应警告。

### 设置窗口布局、主题与交互规则

- **统一身份与目录隔离**：`core::app_identity::IS_DEV` 以 Debug 构建为真；应用显示名由 `app_name()` 按当前语言区分（中文 `桌贴` / `桌贴 DEV`，英文 `Peek Panel` / `Peek Panel DEV`），仅用于无独立徽标的纯文本位置（设置窗口标题、托盘 tooltip、系统通知来源、日志等）；基础名 `app_name_base()` 固定返回不含 `DEV` 后缀的 `桌贴` / `Peek Panel`，供主展板与悬停卡片顶栏在独立 `DEV` 徽标旁使用；DEV 版设置窗口标题按当前语言使用 `桌贴 DEV 设置` / `Peek Panel DEV Settings`，托盘提示使用 `桌贴 DEV` / `Peek Panel DEV` 及 `({pct}%)` 后缀，配置与更新缓存目录隔离至 `peek-panel-dev`，后台自动更新与开机自启在 Debug 构建禁用（自启查询固定 `false`、写入空操作，托盘菜单项置灰且不读写 `HKCU\...\Run\PeekPanel`）；GPUI 启动早期调用 `set_app_identity(APP_USER_MODEL_ID, app_name())`，以独立应用标识区分 DEV 与正式版的系统通知身份。
- **Windows 原生壳层标识**：DEV 构建下托盘回调窗口类名/标题改为 `PeekPanelDevTrayHost` / `PeekPanelDevTray`，任务栏状态条子窗口类名/标题改为 `PeekPanelDevTaskbarStrip` / `PeekPanelDevTaskbar`，托盘右键菜单退出项在中文下使用 `退出 桌贴 DEV` / `退出`（英文为 `Quit Peek Panel DEV` / `Quit`）；正式版类名、标题与中文菜单文案保持不变。任务栏状态条在 DEV 版额外以 `extra_width` 预留紧凑 `DEV` 徽标槽位（徽标本体宽度加当前档位项间距）参与避让与总宽计算，状态条外围叠加琥珀色圆角描边（`rgba(245, 158, 11, 210)`、向内缩半个线宽），并在状态条最左侧垂直居中绘制 `#F59E0B` 橙底 `#111827` 加粗小号 `DEV` 圆角徽标，数据源格统一从徽标右侧按当前项间距起始排列，避免与图标或百分比重叠；正式版 `extra_width == 0`，布局与绘制保持不变。
- **macOS 菜单栏前缀**：初始标题在 DEV 版为 `Peek DEV`（正式版 `Peek`）；`format_menubar_summary` 在 DEV 版空态返回 `Peek DEV`，非空时统一添加 `DEV · ` 前缀，正式版摘要格式保持不变。
- **全端 GPUI `DEV` 徽标**：`ui::theme::dev_badge(palette)` 渲染半透明琥珀底（`rgba(0xF59E0B_33)`）的 `9.5px` 加粗 `DEV` 徽标（`px(4.5)` / `py(1.5)` / `rounded(4px)` / 行高 `10px`），浅色字色板下文字为 `#FBBF24`，深色字色板下为 `#B45309`；纯文字单色调色板下改用与 `plan_tag` 一致的中性灰底与 `text_secondary` 文字，不含琥珀色。主展板顶栏（基础应用名后、拖动提示前）、主展板关闭标题栏时的底部时间戳行与托盘悬停卡片顶栏左侧按 `IS_DEV` 条件展示；有该徽标处标题固定使用 `app_name_base()` 基础名，纯文字单色模式下同样仅保留这一处 DEV 标识，关闭标题栏时则由底部时间戳行徽标承担唯一标识。设置「关于与更新」页标题通过 `title_suffix` 与当前版本号右侧按 `IS_DEV` 条件展示内置 `Tag` 渲染的 `DEV` 徽标。常规页「开机自启」在 `platform::is_autostart_available() == false` 时渲染不可点击的弱化禁用开关且不添加额外说明文案。

### 设置窗口布局、主题与交互规则

- **窗口宿主与主题**：应用启动时初始化 GPUI Kit 内置资源包与组件层（`gpui_kit::init` + `assets::Assets`），解析 `AppConfig.language` / `AppConfig.theme` 并同步 rust-i18n 资源、GPUI Kit 语言与主题；所有窗口通过 Base `Root` 承载。设置窗口与内置控件跟随 GPUI Kit 主题：`theme = auto` 时响应系统外观变化，手动 `light` / `dark` 时严格保持所选主题且不被系统变化覆盖；语言切换即时刷新设置页、应用误差文案、托盘/任务栏菜单、更新提示与窗口标题，无需重启。主展板与托盘卡片同样经由 Root 承载，但因内置 `WindowStateHost` 会向根表面施加主题背景，二者在 Root 实例上显式覆盖透明背景，仅由视图自身按状态、共享浅/深调色板与透明度绘制内容，保持固定透明画布、圆角与悬停卡片的透明合成，不因 Root 接入而出现整块底色填充或改变非激活/穿透语义。
- **设置窗口原生标题栏主题同步**：设置主窗口创建时按解析后的应用主题 `ui_state.is_app_light_theme()` 初始化原生标题栏与圆角；`SettingsView` 记录 `last_applied_titlebar: Option<(bool, u32)>`，在 `render` 中将当前 `is_app_light_theme()` 与 `cx.theme().background` 转出的 `0xRRGGBB` 与该记录比对，变化时统一收敛 `theme::apply_gpui_theme` 与 `platform::sync_settings_window_theme(window, light, Some(bg_rgb))`，确保切换「常规 → 主题」或「跟随系统」下系统主题变化时内容区与原生标题栏实时联动。Windows 侧跨平台入口调用 `desk::apply_settings_window_theme`：设置 `DWMWA_USE_IMMERSIVE_DARK_MODE` 为 `BOOL::from(!light)`，将 `caption_rgb` 由 `0xRRGGBB` 转为 Win32 `COLORREF`（`0x00BBGGRR`）设置 `DWMWA_CAPTION_COLOR`（Win11 生效、Win10 忽略不支持错误，`None` 回退 `DWMWA_COLOR_DEFAULT`），并以 `SetWindowPos(... SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED)` 配合 `RedrawWindow(RDW_FRAME | RDW_INVALIDATE)` 立即重绘标题栏；macOS 侧通过 `platform::macos::sync_settings_window_theme` 同步 `NSWindow` 的 `NSAppearance`（`NSAppearanceNameAqua` / `NSAppearanceNameDarkAqua`）。`src/ui/` 仅调用 `platform::sync_settings_window_theme`，不直接接触 Win32/AppKit API。
- **侧栏导航与搜索**：设置窗口直接渲染标准 `Settings`（侧栏宽 `220px`、启用内置搜索框），由 `Entity<SettingsState>` 承载当前页面与搜索状态。侧栏按三个 `SettingSection` 分组：「常规与外观」包含常规、展板与贴边及 Windows 下追加的 Windows 任务栏；「数据源」包含 5 个并列一级直达页：`Token 额度`、`股票行情`、`小说阅读`、`自定义源`、`打工人`（不提供独立「主动提醒」侧栏页，告警设置分别内嵌于 Token 额度页与股票行情页最底部的无标题 `SettingGroup` 分组卡片中，卡片首行为「主动提醒」总开关、关闭时仅显示该行、开启时展开详细设置，避免产生侧栏二级子菜单）；「系统」包含关于与更新。关于页下标 Windows 为 `8`、非 Windows 为 `7`。全部页面默认使用无标题 `SettingGroup` 保持侧栏一级直达，点击页面即显示内容、不生成二级子菜单与展开箭头；各页仍通过多个独立圆角分组卡片区隔内容。各页使用内置 `IconName` 图标，页面统一禁用页面级重置按钮以保持原有设置页行为；托盘直达「关于与更新」通过 `SelectIndex` 切换页面并在下一帧清空可能残留的搜索词，避免目标页被搜索过滤隐藏。内置搜索可按页面、条目标题与自定义条目关键字过滤并沿用标准键盘导航。
- **页面分组与标准字段**：各页由 `SettingGroup` / `SettingItem` / `SettingField` 组合，开关类设置使用内置 `SettingField::switch`，数值阈值与窗口使用内置 `SettingField::number_input`（实时夹紧到合法区间），写入回调通过 `WeakEntity` 立即通知视图重绘；2~5 项短单选选项统一经 `components::option_button_group` 基于内置 `ButtonGroup` / `Button` 提供选中态与带设置名上下文的无障碍名，避免 `SettingField::dropdown` / `DropdownMenuPopover` 在 Windows UIA 上缺少 `Invoke` / `Expand`；数据源刷新周期的 6 项选项与自定义源预设接口地址下拉均使用内置 `Select`（`Role::ComboBox`）。常规页含外观（语言、主题单选，切换语言即时生效）、启动（开机自启开关，无自启能力时禁用）、显示（桌面悬浮展板、托盘悬停卡片开关）与一键隐匿（老板键启用开关、4 项无冲突预设组合单选、非预设组合「自定义」标签及独立冲突警告条）；展板页含「外观」「交互」「贴边动画与延迟」，透明度（`20%..=100%`，步长 `5%`）与背景透明度（`0%..=100%`，步长 `5%`）及三条延迟滑块通过 `SettingField::render` 嵌入 `slider_control`（宽 `210px`、右对齐数值、支持拖拽与点击轨道实时生效），拖拽解锁键、响应速度预设与动画效果使用短选项按钮组，延迟不匹配三档预设时预设组右侧显示本地化「自定义」；任务栏页分基础、Token 样式、股票样式、位置避让四块无标题分组卡片，最大展示数量、文字大小、探测模式使用短选项按钮组，Token 5 套与股票 6 套样式为独立自适应换行预览网格并在网格上方以简洁小标题区隔两组，每张卡片调用共享 `selectable_card`（基于 `Button`，保留可调用与按下/选中无障碍状态，选中标题与边框取主题主色、未选中标题固定主题前景色，无障碍名带「Token 样式 / 股票样式」分组上下文消除重名），深色任务栏模拟槽底色收口为命名常量 `PREVIEW_TASKBAR_BG`，真实预览保留原绘制与字号并避免大数字贴边裁切；Token 额度页含顶层「启用 Token 额度」总开关、额度展示与数据源（默认指标单选、立即刷新、各数据源启停/刷新周期下拉选择/Antigravity 专属池与状态，总开关切换立即触发配置重载并同步清空/恢复 Token 快照），最底部为独立的「主动提醒」分组卡片：首行即「主动提醒」总开关（关闭时卡片仅显示该行、不展开详细项），开启后才在下方展开额度比例阈值开关与阈值百分比、额度短时变化开关/幅度/观察窗口秒数与同类告警冷却秒数，全部使用内置数值输入框与开关并即时持久化及热重载；股票页含行情设置（启用行情及启用后展开的数据源、刷新间隔、涨跌配色短选项、分时图与立即刷新）、自选列表（启用行情时显示，搜索框复用带 `aria_label` 与可清空的内置 `Input`，支持港股与加密货币搜索，保留 300ms 异步搜索、拖拽排序、任务栏置顶与删除，并新增上移/下移小图标按钮作为非鼠标排序兜底）以及位于页面最底部的「主动提醒」分组卡片：首行即「主动提醒」总开关（关闭时仅显示该行），开启后才展开行情涨跌阈值开关与幅度、行情短时变化开关/幅度/观察窗口秒数与共享的同类告警冷却秒数；两页的冷却时间项绑定同一 `cooldown_secs` 配置字段，一处修改经 `SnapshotStore` 告警配置 watch 与 UI 版本递增即时同步到另一页；告警总开关分别绑定 `token_alerts_enabled` / `market_alerts_enabled`，关闭时保留子项配置但不触发对应类别告警；全部告警条目带分组名与条目标题搜索关键字，设置页内置搜索可按「主动提醒」或条目名检索；**小说阅读页**含总开关、文件行（路径/未配置展示、GPUI 原生 `cx.prompt_for_paths` 选择 `.txt` 文件、打开所在目录、加载字数或错误提示）、面板/悬停卡片与任务栏独立显示开关；Windows 且任务栏显示开启时依次展示任务栏宽度模式按钮组（占满剩余空间/自定义宽度）、仅自定义宽度显示的自定义宽度滑块（`120..=800px`，步长 `10`，默认 `260`）、任务栏字体大小滑块（范围 `8..=当前行数上限`，右侧展示当前值与行数上限）与任务栏行数按钮组（`1 行/2 行/3 行`，默认 `2 行`，切换行数立即联动字号滑块最大上限并自动向下钳制超限字号），此时原手动每页字数滑块替换为自动适配当前约 XX 字的只读提示，关闭任务栏显示后恢复原每页字数滑块（`8..=200`）；另含上一页/下一页按钮（带无障碍标签，翻页重置自动翻页计时）、定时自动翻页开关与间隔滑块（`2..=120s`）、快捷键预设单选（无冲突时不重复展示快捷键纯文本）与仅冲突时显示的警告条；**自定义源页**含总开关、按 `CUSTOM_PRESETS` 注册表渲染的内置预设卡片（预设名称/说明/标签、启用开关、接口地址 `Select` 下拉、预设源存在时的任务栏置顶开关与测试请求及结果回显）、新增源按钮与每个用户自定义源的完整编辑卡（名称、URL、请求方法 5 项单选、鉴权 3 项单选及 Bearer/API Key 条件字段、可增删的请求头 Key/Value 列表、仅 `POST`/`PUT`/`PATCH` 显示的请求体、提取方式 2 项单选及 JSONPath/正则条件字段、前缀、后缀、刷新周期、启用与任务栏置顶开关；Bearer Token 与 API Key Value 输入使用 `InputState::masked(true)` 掩码与 `Input::mask_toggle()` 可见切换按钮），并提供上移/下移/删除按钮及「测试请求」按钮，点击后在后台真实请求并即时展示状态码、耗时、提取值/错误与响应前 300 字符预览。**打工人页**含展板底部显示与 Windows 任务栏显示两个独立开关（默认均关闭）、4 项倒计时短选项按钮组（下班默认/周末/发薪/节假日）、上班/下班时间输入（默认 `09:00`/`18:00`）、午休开关与始终展示的午休开始/结束时间输入（默认 `12:00`/`13:00`；未启用午休时仅校验时间格式，启用时校验午休起止顺序、位于工作时段内且有效工时为正，启用开关拒绝无效午休配置并在开关行显示红字，用户可先修正时间再开启）、发薪日输入（1..=31 默认 `15`）；月薪选填输入默认空且使用 `InputState::masked(true)` 掩码与 `Input::mask_toggle()` 查看，清空即删除保存值并关闭今日已赚，独立「显示今日已赚」开关默认关闭、独立于展板倒计时开关且无有效月薪时禁用（填薪并开启后即使展板倒计时关闭也可仅显示今日已赚）；计薪天数 2 项短选项按钮组（国家日历默认/固定天数）及仅固定模式显示的固定计薪天数输入（有限正数、默认 `21.75`、不超过 `31`）。全部输入带设置标题无障碍名。关于页分应用信息与软件更新两块无标题分组，保留更新全流程、说明滚动、进度、错误提示与日志目录入口。全部旧配置项与默认值保持不变；中英文文案由统一 rust-i18n 资源提供，产品名、数据源名、股票名、用户输入与上游原始错误保持原样。
- **配置输入校验与错误反馈**：受约束的配置输入统一在输入变化后短暂防抖校验、失焦或回车立即校验并提交；非法输入不写盘、不改变运行态且保留上次有效配置，在对应字段旁显示主题错误色行内红字，修正为有效值后清除错误并正常生效；输入状态重建或文本已变化时隐藏过期红字。自由文本字段保留合法留空与原有即时保存语义；各字段业务约束见 [providers-and-scheduling.md](providers-and-scheduling.md)。
- **统一通知与反馈规则**：设置页通过设置窗口 Root 上的 gpui-kit 原生 `Notification` 默认 Toast 反馈（跟随当前主题，中英文案按当前语言生成，不自定义样式与投递方式）：手动检查更新、手动下载更新与各类操作失败（含更新安装失败、打开日志目录失败与普通开关持久化/开机自启设置失败）均给出结果或失败 Toast；普通开关成功后保持静默不提示。设置页「立即刷新」额度与行情分别启动/复用手动刷新轮次（核心轮次规则见 [providers-and-scheduling.md](providers-and-scheduling.md)），等待本轮全部启用数据源或可刷新行情标的结束后仅投放一次结果 Toast：全部成功、部分失败（成功与失败数）、全部失败或无可刷新项；重复点击同一活动轮次不重复抓取或重复提示；托盘右键操作与后台定时刷新不产生任何通知。关于与更新侧栏项在 `UpdatePhase::Ready` 时显示小圆点标记并持续保留，查看该页不清除，离开 `Ready` 或安装流程开始/完成后消失；内置搜索过滤与键盘导航保持不变。
- **无障碍与图标复用**：优先依托标准控件自动生成无障碍名称、角色与状态；短选项按钮组每项带「设置名: 选项」上下文无障碍名，纯图标按钮（标题栏设置齿轮、自选/自定义源上移/下移）、复杂内容卡片（任务栏样式选择卡补充 `toggled` 与分组上下文名）、列表中多行同名操作（数据源刷新周期/启停与 Agy 专属池、股票添加/删除/置顶、小说上一页/下一页、自定义源新增/删除/删除请求头/测试请求/启用/任务栏置顶、更新下载进度）以及全部新 `Input`、`Switch`、`Slider`/`Progress` 显式补充含上下文的 `aria_label`/`accessibility_label`；仅支持鼠标拖拽的排序同时提供轻量按钮兜底。通用图标统一使用默认 `Assets` 内置的 `IconName`，陈旧数据警示三角直接复用 `IconName::TriangleAlert`，不手写重复内嵌 SVG，也不为单个图标切换 `AllAssets`。
- **动效与滚动**：页面切换、分组滚动与控件动效沿用 `Settings` 模板及 GPUI Kit 默认过渡与滚动条，更新说明区域独立滚动。

### 跨平台能力现状边界

- **Windows（完整支持）**：支持固定透明画布主展板、修饰键自定义拖拽与松手贴边吸附、统一内嵌应用图标的系统托盘（动态刷新含更新就绪后缀的悬浮提示、4 组静默右键菜单）、托盘/任务栏双锚点悬停卡片、`Shell_TrayWnd` 任务栏内联状态条（含 Explorer 重启重建与深浅主题适配）、注册表登录自启、单例设置窗口唤起与按应用主题实时同步明暗/底色的原生标题栏；更新就绪系统通知由常驻 GPUI Root 以原生 Windows Toast 投递并支持点击直达更新页。
- **macOS（基础支持）**：支持 `NSStatusItem` 菜单栏摘要文本、菜单栏悬停毛玻璃卡片、桌面悬浮主展板穿透/拖拽与 `DockedEdge <-> Expanded` 两态切换，并提供 `sync_settings_window_theme` 同步设置窗口 `NSWindow` 的 `NSAppearance`；常驻 GPUI Root 以 `Notification::system()` 投递更新就绪系统通知，点击可经设置窗监听器打开「关于与更新」页；当前尚未接入菜单栏右键入口、拖拽后自动贴边吸附落盘及登录自启实现。

## 模块职责

| 模块 | 职责 |
| --- | --- |
| `platform::mod` | 定义 `UiRuntimeState`（含 `overlay_enabled` 总开关、一键隐匿运行时 `all_hidden` 与 `is_overlay_effectively_enabled` / `is_taskbar_effectively_enabled` 有效判定、`tray_card_hide_requested` 一次性收起请求、`animation_style`、`primary_metric`、`app_language` / `app_theme` 偏好与解析后的应用主题、`taskbar_avoid_overlap`、`taskbar_bounds_mode`、`taskbar_offset_x`、Antigravity 池开关状态同步与告警/老板键配置持久化更新、`update_work_config` 持久化与状态刷新）、`HotkeyStatus`（含 `warnings` 与 `boss_warnings`）、精简后的 `BoardLayoutMetrics`（仅展开态尺寸）与 `BoardMeasuredHeights`（仅展开态实测高度）、结构指纹与展开态逻辑高度估算函数（统一包含底部时间戳高度，打工人组件仅参与主展板空态/签名/高度估算而不进入悬停卡片），跨平台设置窗口标题栏主题同步入口 `sync_settings_window_theme(window, light, caption_rgb)`，以及跨平台自启能力判定 `is_autostart_available()`（仅 Windows 正式版可用）与外部链接/目录打开入口（Windows 在独立后台线程内执行 `ShellExecuteW` 并带 `explorer.exe` 回退） |
| `platform::windows::desk` | 从 GPUI 窗口提取 `HWND`，配置无边框置顶/透明/DWM 外观，按 `overlay_enabled` 初始化主展板可见性，管理动态 `WS_EX_TRANSPARENT` 切换、主展板拖拽（开始处于 `DockedEdge` 直接切至 `Expanded`，松手未贴边落定 `Expanded`）与安全取消/松手贴边收敛，并为设置主窗口绑定统一内嵌应用图标、按应用主题初始化与实时同步 DWM 标题栏明暗模式与底色并立即重绘 |
| `platform::windows::dock` | 计算 DPI 缩放、显示器工作区、固定透明画布矩形（`canvas_rect`）、可见面板矩形（`visible_rect`）、三边吸附判定与悬停卡片锚点定位；统一以展开态尺寸计算画布与贴边单轴尺寸，并简化自由悬浮靠右/靠底钳制逻辑 |
| `platform::windows::observer` | 统一观察循环：按版本号增量同步快照与配置，按当前主指标策略（无有效 Token 百分比时传 `None`）联动托盘提示/任务栏/UI 刷新，UI 版本变化时向托盘线程请求快捷键同步，监听 `UpdateManager::revision()` 变化刷新托盘 tooltip，退出时强制刷盘小说进度，跟踪桌面展板显隐切换（关闭时取消拖拽、隐藏并设置穿透、跳过展板修饰键与悬停逻辑，开启时重算并同步画布后无焦点显示），探测修饰键与光标位置，仅驱动贴边态 `DockedEdge <-> Expanded` 延时滑出/收回与独立于展板开关的悬停卡片显隐，并消费卡片立即收起请求；通过 Shell 鼠标回调序号确认托盘图标真实悬停，避免隐藏图标时误命中 `^` 按钮 |
| `platform::windows::tray` | 独立 Win32 消息循环：加载与可执行文件同源的内嵌系统托盘图标并更新含 `app_identity::app_name()`（按当前语言返回中文 `桌贴` / 英文 `Peek Panel`，DEV 带 `DEV` 后缀；仅在存在有效 Token 百分比时附 `({pct}%)`）与本地化就绪版本后缀的悬浮提示、通过定时防抖区分单击（仅桌面展板有效开启且 `dock_edge() != DockEdge::None` 时在 `DockedEdge <-> Expanded` 间切换）与双击（打开设置）、统一 `sync_hotkeys` 按 `[novel]` 注册/注销全局翻页热键（`Alt+-` 与 `Alt++` 同时覆盖主键盘与小键盘、含 `MOD_NOREPEAT`，其余预设支持方括号/逗号句号/Ctrl+Alt+方向键）并按 `[boss_key]` 注册老板键（默认 `Ctrl+Alt+H`，独立 ID 区间）、处理 `WM_HOTKEY` 驱动翻页或切换一键隐匿并把冲突分别写入 `HotkeyStatus.warnings` / `boss_warnings`、提供固定 4 组本地化静默右键菜单（快捷操作 / UI 设置（含任务栏开关后的「隐藏全部面板 / 恢复全部面板」） / 含自启、打开设置与常驻更新项的功能设置 / 退出，按 `IS_DEV` 区分窗口类名/标题/退出文案，DEV 或无自启能力时置灰禁用自启项，点击打开设置复用双击入口，点击更新项打开/切换「关于与更新」并在空闲/已是最新/错误且不忙碌时触发立即检查且不产生反馈通知，所有操作成功或失败均静默），以 `S_OK` 校验 `Shell_NotifyIconGetRect` 结果同时转发本图标 `WM_MOUSEMOVE` 悬停序号，并处理 `WM_CLOSE` / `WM_QUERYENDSESSION` / `WM_ENDSESSION` 触发优雅退出 |
| `platform::windows::taskbar` / `taskbar_avoid` | 独立 Win32 线程：在 `Shell_TrayWnd` 内创建分层子窗口（DEV 使用独立类名与标题）、锚定于 `TrayNotifyWnd` 左侧并避让其他任务栏插件与图标区，在线程内复用 WIC + Direct2D + DirectWrite 按 `TaskbarConfig` 的 Token/股票样式与文字大小档位将 `assets/providers/` 官方内嵌图标位图、紧凑单行/双行/大数字/双进度条/双环（默认）、股票紧凑单行/双行/横排大数字/行情/已有分时曲线/极简涨跌渲染至 32bpp 预乘 DIB 并通过 `UpdateLayeredWindow` 提交；单元格顺序为小说首位 → 打工人倒计时优先占一格（仅紧凑倒计时文本） → 自定义源 `taskbar` 置顶 → 股票置顶 → Token，全空时显示紧凑「暂无内容」单元格，且仅当可见单元格内容变化时重绘以支持按分钟刷新倒计时；`AvoidancePlanner::max_available_slot_width` 按 `base_right`/`safe_left`/合并障碍物/`gap` 计算真实连续安全槽宽，`compute_safe_left_in_shell` 的 Lightweight 回退在居左与居中模式下均按保守最大图标组宽度预留应用图标区；小说格按 `taskbar_width_mode`（默认占满剩余安全槽宽 / `custom` 自定义宽度）与 `taskbar_lines`/`taskbar_font_size` 用 DirectWrite `CreateTextLayout` 二分 `fit_novel_text_to_box` 找出恰好放下的最大字符数，左对齐垂直居中渲染并在绘制前通过 `report_novel_taskbar_fit` 上报以同步当前页与翻页步长；`compute_raw_placement` 允许占满剩余槽宽的首项正常显示而不被旧 `bar_w / 3` 拒为 `Hide`；自定义源格渲染 `prefix + 值 + suffix` 并在保留旧值失败时绘制黄色警示三角；状态条无整条常态/悬停灰底，以不可见命中层保留透明区交互，独立读取系统任务栏主题（`SystemUsesLightTheme`）而不受应用主题影响，浅色任务栏使用指定高对比用量色与增强股票涨跌色，测量与绘制共用按 DPI、可用高度与文字档位适配的指标及项间距；每项独立测宽并让避让规划共用项宽与单元间距，空间不足裁剪完整尾项，保留顺序数量与悬停详情；监听 `TaskbarCreated` 应对 Explorer 重启；左键单击仅在桌面展板开启且处于贴边态时在 `DockedEdge <-> Expanded` 间切换；DEV 版通过 `LayoutQuery::extra_width` 预留左下 `DEV` 徽标槽位并叠加琥珀描边与橙底加粗 `DEV` 徽标，正式版 `extra_width == 0` 行为不变；另按需启动后台低频 UIA 线程缓存图标区右界 |
| `platform::windows::autostart` | 正式版读写 `HKCU\...\Run\PeekPanel` 登录自启注册表项；DEV 构建查询固定返回 `false` 且写入为空操作，绝不触碰正式版注册表项；同步查询 `SystemUsesLightTheme` 任务栏主题与 `AppsUseLightTheme` 应用深浅主题 |
| `platform::macos` | 通过 `objc2` / `objc2-app-kit` 在 GPUI 主线程协程内按全局主指标策略更新 `NSStatusItem` 文本（DEV 版初始为 `Peek DEV`、摘要带 `DEV · ` 前缀）、检测系统外观主题并维护主展板/菜单栏卡片 `NSWindow` 属性、按钮热区与位置；通过 `sync_settings_window_theme` 同步设置窗口 `NSWindow` 的 `NSAppearance`；同步维护桌面展板总开关显隐（隐藏时 `orderOut` 并跳过展板悬停，恢复时同步尺寸位置并 `orderFrontRegardless`）、仅贴边态 `DockedEdge <-> Expanded` 两态切换与悬停卡片收起请求 |
| `ui::notifications` | 提供常驻系统通知宿主视图 `NotificationHostView` 与基于 gpui-kit 原生 `Notification` 的通知辅助：设置页默认 Toast（Info/Success/Warning/Error，主题与语言跟随）及更新就绪 `Notification::system()` 跨平台投递（固定通知标识，点击回调直达关于与更新） |
| `ui::theme` | 集中维护共享浅/深外观调色板 `ThemePalette`（背景、子卡片、边框、文字与状态色、进度条、提示底色与涨跌色）及其去彩单色转换 `ThemePalette::monochrome` / `TextPalette::monochrome`、GPUI Kit 主题/语言同步辅助、`dev_badge` 统一 DEV 徽标（单色模式中性灰阶）与 `plan_tag` 订阅套餐标签（共用 `compact_badge` 胶囊骨架）、基于内置 `Progress` 且透传无障碍标签的进度条、基于内置 `Button` 且带无障碍标签的标题栏设置按钮、使用默认 `Assets` `IconName::TriangleAlert` 的陈旧警示图标、展开明细卡片组件（含本地化状态文案、空可用池提示、数据源名称右侧套餐标签与额度行稳定展示排序：Agy 按池分组且池内按小时/周/月/未知，其他数据源按全局周期排序）、纯文字极简块组件、统一「暂无内容」空态组件，以及供贴边色条等场景使用的可选峰值计算（`peak_from_snapshots_opt`）与合并 Token/自定义源更新时间的底部时间戳组件 |
| `ui::novel` / `ui::custom` | 主展板与悬停卡片的小说页完整换行卡片（绝不截断文字），以及自定义源卡片（名称、完整换行 `prefix + 值 + suffix`、保留旧值失败黄色警示三角与首次失败状态文案）；不直接调用任何平台 API |
| `ui::work` | 主展板底部打工人卡片：独立支持仅倒计时（模式标题、剩余时间/状态、进度百分比、普通模式 2px 细进度条、纯文字隐藏进度条）、仅今日已赚（不渲染倒计时标题/时间/百分比/细条）或两者同卡（今日已赚追加行、两位小数 `¥x.xx`）；统一复用 `ThemePalette` 浅/深与去彩色板，并校验仅在显式满足条件时显示今日已赚；不直接调用任何平台 API |
| `ui::board` | `BoardView` 桌面主展板（Root 承载）：事件驱动唤醒、按策略同步峰值色标（无有效 Token 百分比或总开关关闭时贴边色条使用中性信息色）、文字配色统一跟随应用解析后的主题（纯文字模式使用单色去彩调色板与中性灰拖拽边框）、本地化顶栏（标题、DEV 徽标、需按键拖动时随悬停/解锁态切换的「按住X拖动」/「拖动模式」提示、设置按钮）与底部更新时间（关闭标题栏时 DEV 徽标并入时间戳行）、四源全空且倒计时与今日已赚均未启用时居中「暂无内容」（仅倒计时/仅今日已赚/两者启用时在底部渲染对应内容）、设置按钮热区上报、支持顺滑/疾速临界阻尼弹簧及无动画单帧直达、画布锚边对齐、背景透明/无标题/纯文字渲染、非贴边统一展开态明细（定宽使用 `expanded_width`）与稳态实测高度上报；内置按分钟（仅倒计时）/按秒（今日已赚可见）对齐本机时钟的局部重绘循环，展板隐藏、两项均不可见或贴边态时不触发重绘 |
| `ui::tray_card` | `TrayCardView` 悬停详情卡片（Root 承载）：事件驱动唤醒、按应用解析后的浅/深主题使用共享调色板绘制明细卡片，复用统一本地化顶栏（标题后 DEV 徽标与设置按钮，点击设置立即请求收起卡片）、全量数据源明细（含名称右侧套餐标签、小说与自定义源完整展示）、不展示打工人组件与今日已赚、四源全空时居中「暂无内容」与底部更新时间，并通过 `on_children_prepainted` 上报实测内容高度 |
| `ui::settings::alerts` / `ui::settings::general` / `ui::settings::novel` / `ui::settings::custom` | 主动提醒分组构建辅助（不再注册独立页面；为 Token 额度页与股票行情页最底部分别构造以「主动提醒」总开关为首行的 `SettingGroup`，关闭总开关时仅渲染首行、开启时才追加对应告警开关/数值输入项与共享冷却时间项，并为条目补充分组名与标题搜索关键字）、常规页一键隐匿（老板键开关、预设组合单选与 `boss_warnings` 冲突警告）、小说阅读页（文件选择/打开目录/路径视图、显示开关、任务栏宽度模式/自定义宽度/字体大小/行数联动控件与自动适配字数提示、面板模式每页字数与自动翻页间隔滑块、上下页按钮、快捷键预设与冲突警告）与自定义源页（预设卡片含启用开关/接口地址 `Select` 下拉/任务栏置顶/测试请求与结果展示，用户源增删改、上移/下移、任务栏置顶、启用开关与后台测试请求结果即时展示），复用标准 `Settings`/`SettingField`/`Button`/`Input`/`Switch`/`Slider`/`Select` 与主题 token，受约束输入复用统一校验并在字段旁显示行内红字且非法值不写盘，并完整补充无障碍标签 |
| `ui::settings::work` | 打工人设置页（位于数据源分组）：展板底部倒计时与 Windows 任务栏独立开关、4 项倒计时短选项按钮组、HH:MM 时间与发薪日输入、始终展示的午休开始/结束时间输入、月薪掩码输入（`mask_toggle` 查看、清空删除并关闭显示）、独立于展板倒计时开关且默认关闭/无月薪禁用的今日已赚开关、计薪天数短选项按钮组与仅固定模式显示的固定天数输入；受约束输入经统一防抖校验并在失焦/回车立即提交，非法值不写盘并在字段旁显示红字，保留上次有效配置；进入页时展示的输入值取自已保存配置，不输出额外说明文案 |
| `ui::settings` | 单例设置窗口直接使用 `gpui-kit::component::setting::Settings` 模板与 `SettingsState`（侧栏 `220px`、三个分组、内置搜索与键盘导航），窗口标题随语言更新，`render` 依据 `last_applied_titlebar` 统一收敛 GPUI 主题与原生标题栏主题/底色同步；全部页面（Windows 9 页 / 非 Windows 8 页）使用无标题 `SettingGroup` 保持侧栏一级直达（不生成二级子菜单），各页以独立圆角分组卡片区隔内容且卡片网格可在 `SettingItem` 内放简洁小标题；通用组件与各页拆分：常规（语言/主题短选项按钮组、启动自启开关、显示展板与托盘悬停卡片开关、一键隐匿老板键开关与热键预设）、展板与贴边（外观、交互与贴边动画与延迟三分组卡片，透明度与延迟为 `210px` 单行滑块，拖拽键/响应预设/动画效果为短选项按钮组）、Windows 任务栏（基础、Token/股票独立自适应真实预览网格与带分组上下文无障碍名的共享选中卡片、位置避让、短选项按钮组）、Token 数据（默认指标按钮组、按轮次结算的立即刷新、数据源 `Select` 刷新周期/启停与 Agy 专属池及无障碍标签，以及页面底部首行为总开关、开启后展开详细项并可折叠收起的 Token 主动提醒与共享冷却分组卡片）、股票行情（行情设置短选项按钮组、按轮次结算的立即刷新、内置输入框异步搜索（含港股/加密货币）、自选拖拽与上移/下移/置顶/删除，以及自选列表之后页面底部首行为总开关、开启后展开详细项并可折叠收起的行情主动提醒与共享冷却分组卡片）、打工人（位于数据源分组，含显示开关、倒计时模式、上下班与午休时间、发薪日、月薪与今日已赚、计薪天数与国家日历/固定天数条件输入）、关于与更新（DEV 页标题徽标、版本/仓库/日志、更新全流程、说明滚动、带无障碍标签的进度、错误与动作、`Ready` 侧栏小圆点）；`components` 提供共享选项按钮组、选中卡片、滑块控件及带防抖校验与行内错误提示的键值输入/错误表辅助；设置页统一经后台轮询把刷新轮次结果、手动更新完成回调与操作/开关失败转为原生 Toast，手动检查/下载成功与失败均有反馈；托盘直达关于页通过 `SelectIndex` 切换并清空残留搜索，全部页面禁用页面级重置按钮。 |

### 行情展示

桌面展板和悬停卡片按自选顺序在额度之后追加行情卡片，允许只显示股票，兼容港股与加密货币并使用自适应价格小数位。自然高度参与实测，超过屏幕工作区后可滚动。桌面纯文字模式省略分时图。默认红涨绿跌，可反转。Windows 任务栏优先展示置顶股票，简称或代码和涨跌幅按所选股票样式展示，按文本宽度参与避让，与额度共享最多五格。

分时图使用 GPUI Canvas，A 股与港股压缩午休并保留 11:30/13:00 或 12:00/13:00 两个相邻采样点，美股为 390 分钟常规时段，加密货币按 24 小时 `00:00–23:59` 全轴不压缩，并为未来留白，纵轴以昨收为中心对称缩放。56px 高的图内以 1.5px 单调三次曲线连接连续分钟，缺失处断开，渐变填充并标记昨收。路径按数据和尺寸缓存，末端圆点随动画开关选择 250ms 缓动或立即定位。未返回正式分钟数据时，快照可在曲线末尾追加临时点。同一分钟的正式数据优先，悬停提示只吸附正式分钟点并避开指针。窗口隐藏、不可见或退出时停止请求动画帧。穿透展板通过平台观察循环获取相对坐标，保持非激活窗口语义。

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
   - 状态条采用无整条底色的透明布局（上下留白 1、左右 2，大/小文字档分别使用约 4px/8px 普通项内容间距），以不可见命中层保持透明区交互；100% 逻辑像素下大档普通字号 14、大数字 18、图标 18，小档普通字号 12、大数字 16、图标 16，双环纯图形环框 32 且环内图标 16 保持尺寸、间距跟随档位，按任务栏可用高度等比适配且测量、绘制、避让与缓存共享指标；浅色任务栏使用 `#008A45` / `#B45309` / `#DC2626` 用量色并增强股票涨跌色对比，深色保持不变。优先依据 `ProviderConfig` 类型精确映射图标（Codex / Antigravity / OpenCode 使用 `assets/providers/` 官方原版 PNG 并适配浅/深色任务栏，自定义扩展回退矢量脉搏图标）；渲染管线采用线程内复用的 WIC 解码并缓存 Direct2D `ID2D1Bitmap`、Direct2D `ID2D1DCRenderTarget`（`B8G8R8A8_UNORM` + `PREMULTIPLIED`）绑定 32bpp DIB 与 DirectWrite 灰度抗锯齿数字（优先 `Segoe UI Variable Text`，回退 `Segoe UI`），兼顾原版品牌辨识度、零每帧解码开销与 96 DPI 锐利清晰度。
4. **设置主窗口采用按需单例与 GPUI Kit 内置控件体系**
   - 设置窗口作为普通可缩放窗口由 `main.rs` 监听 `UiRuntimeState` 请求标记按需创建；已打开时再次触发仅激活并恢复置顶，关闭窗口时仅释放视图不退出常驻监控进程。
   - 窗口交互控件采用 GPUI Kit 1.0.0 内置组件与主题，删除旧手写开关/分段/步进/滑块/输入法实现，保证系统深浅主题、原生键盘焦点反馈与可访问性一致；同时集中保留所有旧配置项、任务栏真实预览绘制与更新流程。设置页淡入与滚动位置等自定义逻辑仅服务交互连续性，不改变任何业务规则。
5. **靠边自动隐藏开关与停靠边状态正交分离**
   - 将用户偏好开关（`dock.enabled`）与空间位置状态（`dock.edge`）解耦，避免拖回屏幕中央时意外关闭自动隐藏能力，同时通过移除冗余的手动「贴边方向」选项让三边吸附交互完全符合直觉。
6. **主展板背景透明度解耦、文字配色统一跟随应用主题与纯文字彻底去彩**
   - 将背景透明度从整体透明度拆出并配合可隐藏标题栏与纯文字模式，既支持极简无框桌面文字挂件，又确保常规卡片模式与拖拽操作不丢失可读性和视觉边界。
   - 主展板与托盘悬停卡片统一跟随应用解析后的浅/深主题；纯文字模式通过单色调色板彻底去彩，移除设置项与 `overlay.text_theme` 仍兼容旧配置静默忽略。
7. **界面语言与应用主题统一资源并即时切换**
   - 应用文案与内置组件语言由 rust-i18n 资源统一提供，设置页语言/主题切换即时持久化到 `config.toml` 并刷新全部界面与壳层提示；主展板与悬停卡片共享浅/深调色板，设置页沿用 GPUI Kit 主题，任务栏状态条保持独立跟随系统任务栏主题。
