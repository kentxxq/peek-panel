# 数据源与后台调度子系统设计

本文档覆盖 `src/core/`（领域模型、配置、调度与更新检查）与 `src/providers/`（内置及扩展数据源适配层），整体依赖关系见 [architecture.md](architecture.md)。

## 目标

围绕 Token 额度、股票行情、小说阅读、自定义 HTTP 源四个平行顶层数据源，将异构 AI 编程工具的配额与用量、自选行情、本地小说文本与远端 HTTP 提取值统一纳入配置驱动的后台调度与共享快照存储，供桌面展示层、Windows 任务栏、托盘与 CLI 诊断模式一致消费；同时提供打工人领域逻辑（`[work]`），按本机时间结合本地节假日/调休日历计算倒计时与今日已赚。

## 边界

### 负责

- 标准化额度数据模型（`QuotaSnapshot`、`QuotaWindow`、`ProviderStatus`）与重置倒计时格式化（含输出窗口统一按小时 → 周 → 月排序），以及自定义源快照、小说分页视图与四源内容布局统计（`ContentLayoutInfo`）。
- 应用配置 `AppConfig`（含 `[tokens]` / `[market]` / `[novel]` / `[custom]` 四源顶层配置与 `[work]` 打工人组件配置）的默认值定义、磁盘 TOML 持久化及数据源/打工人配置热重载。
- 打工人组件领域规则：上下班/午休时间、国家日历/固定计薪天数、下班/周末/发薪/节假日倒计时、今日已赚金额计算，以及启用时异步拉取并每周缓存当年/次年节假日与调休数据。
- 各行数据源的采集、鉴权读取、响应解析、异常归类及单源降级策略；Token 总开关关闭时停止 Provider 轮询并清空 Token 快照，但保留子源 `enabled` 记忆。
- 小说文件解码（UTF-8 BOM / 严格 UTF-8 / UTF-16 LE/BE BOM / GB18030，50MB 上限）、按字符偏移分页与自然断句、多书独立进度 JSON 持久化（2 秒防抖、切换/退出刷盘）、定时自动翻页，以及全局快捷键字符串解析与预设管理。
- 自定义 HTTP 源请求构造、12 秒超时、2MB 响应体上限、JSONPath/正则提取（捕获组缺失回退组 0）、规则脱敏日志与设置页测试请求执行。
- 后台并发调度、429 限流指数退避、按轮次结算的手动即时刷新、轮询日志落盘与失败旧值保留策略，以及应用内版本检查、流式下载、完整性校验、安全暂存（macOS 含解包）与后台自动就绪通知入队。
- 提供零第三方 Node 依赖的发布校验、应用更新包与用户安装包（Windows MSI / macOS DMG）打包及 Draft 核验发布脚本。

### 不负责

- 不管理 UI 展示状态、窗口几何或平台壳层刷新节奏（由 `platform` 与 `ui` 订阅 `SnapshotStore` 版本号自行驱动）。
- 不写入或刷新任何上游工具的凭据文件与数据库，也不做 OAuth 登录流程。
- 不直接覆盖当前可执行文件或重启进程（由 `platform` 壳层助手完成）。

## 规则

### 领域模型不变量

- **百分比归一化**：所有 `QuotaWindow` 的 `used_percent` 与 `remaining_percent` 必须约束在 `0.0..=100.0` 且互补（`used + remaining = 100`）。
- **主指标与明细分离**：每个 `QuotaSnapshot` 通过 `windows` 提供展开态与悬停卡片的完整窗口/模型列表（可附带结构化周期时长 `window_minutes`），并通过 `PrimaryMetricMode` 策略（`Highest` 最高值或 `FiveHour` 优先 5h；存在多个 5h 窗口时取最紧绷者，无 5h 窗口时优雅回退至最高值）动态选取单一代表窗口；`primary` 字段仍保留作为采集兜底与诊断输出基准。
- **状态语义**：`ProviderStatus` 明确区分四类状态：
  - `Ok`：采集成功；
  - `AuthMissing`：本地凭据缺失或上游返回 401/403 鉴权失败；
  - `RateLimited`：上游触发限流（如 HTTP 429 或明确限流标记），调度器据此触发指数退避；
  - `Error(String)`：网络错误、命令执行失败或响应解析失败等一般异常。
- **订阅套餐标签**：`QuotaSnapshot::plan` 为可选展示标签（`#[serde(default, skip_serializing_if = "Option::is_none")]` 保持旧配置与扩展快照向后兼容），统一经 `core::model::format_plan_tag` 规范化：去除首尾空白、空串返回 `None`；常见值大小写不敏感映射为 `Plus` / `Pro` / `Ultra` / `Free` / `Team` / `Teams` / `Enterprise` / `Edu` / `Go` / `Go Plus` / `Go Teams`；其余值按 `_`/`-`/空白分词后首字母大写拼接（保留短全大写缩写）并安全截断至最多 16 字符。各内置数据源提取与降级规则：
  - Codex：从 usage 响应 `plan_type` 提取并规范化；API Key 回退分支为 `None`，且不再将套餐写入 5h 窗口 `subtitle`（该字段仅保留干净的重置倒计时）。
  - OpenCode：Go 直连与 CLI 路径将外层响应与 `usage`/`go` 节点一并交由解析器，优先读取 `plan` / `plan_type` / `tier` 并规范化（兼容未来官方细分 `Go Plus` / `Go Teams`），缺省默认 `Go`；本地 SQLite 降级分支为 `None`。
  - Antigravity：仅当 `/command/data/{plan,plan_type,tier,subscription_tier}` 或顶层同名字段存在时按序提取并规范化，不存在时为 `None`，不做猜测。
  - 通用扩展：`CommandProvider` 完整快照 JSON 自动兼容 `plan`，简版 JSON 兼容可选 `plan` / `plan_type`；`HttpProvider` 固定为 `None`。
- **时间戳归一化**：外部来源的秒级/毫秒级 Unix 时间戳及 RFC3339 时间字符串统一归一化为 Unix 秒级时间戳。
- **顺序稳定性**：`SnapshotStore` 独立维护数据源展示顺序列表（按配置文件顺序），快照更新不改变数据源排列顺序；重载数据源列表时保留已有同 `id` 的历史快照，避免短时间闪空。
- **失败保留旧值**：`SnapshotStore::update` 在新快照状态非 `Ok` 且自身无数据（`windows` 为空且 `primary` 为 `None`）时，若同 `id` 已有含可展示数据的快照，则保留上一份 `primary`、`windows`、`plan` 与 `updated_at`，仅将 `status` 更新为本次失败状态并照常递增 `version`；首次启动即失败（无旧值）仍保持原错误徽标，`RateLimited` 仍照常触发指数退避。
- **保留旧值展示与黄色警示**：主展板与托盘悬停卡片共用的 `ui::theme`（`provider_status_badge` / `detailed_provider_card` / `detailed_provider_text_block`）对“非 `Ok` 且含可展示数据”的快照，正常渲染保留的 `windows`/`primary`/`plan` 数值、进度条与套餐标签，不再显示右侧错误文本，而是在数据源名称与套餐标签之后显示紧凑黄色警示三角图标（颜色跟随 `palette.color_warn`，约 11px）；底部“更新于”沿用保留的 `updated_at`，下次刷新成功后警示自动消失并更新数值，峰值与贴边色条按保留旧值继续计算。设置页数据源状态行仍按 `status` 展示，维持现状。

### 配置与热重载规则

- **持久化位置**：通过 `directories::ProjectDirs("dev", "peek-panel", app_identity::APP_SLUG)` 定位 `config.toml`（正式版 Windows 默认为 `%APPDATA%\peek-panel\peek-panel\config\config.toml`，DEV 构建隔离至 `peek-panel-dev` 目录）；首次启动或文件不可解析时自动生成并写回默认配置。
- **界面语言与主题偏好**：`AppConfig.language` 支持 `auto` / `zh_cn` / `en`，`AppConfig.theme` 支持 `auto` / `light` / `dark`，缺省与旧配置缺失均为 `auto`。`language = auto` 时系统语言为中文（`zh*`）取简体中文，否则取英文；`theme = auto` 时跟随系统应用深浅主题。设置页修改后立即持久化并递增 `UiRuntimeState` 版本即时刷新主展板、悬停卡片、设置页与托盘/任务栏菜单，无需重启；系统外观变化仅作用于 `auto` 主题，手动主题不被覆盖。任务栏状态条仍独立读取系统任务栏主题，不受应用主题设置影响。用户可见文案统一由 `locales/` 下的 rust-i18n 资源提供并同步 GPUI Kit 组件语言，保留产品名、数据源名、股票名、用户输入及上游原始错误文本，应用生成的错误前缀与状态文案按当前语言输出。
- **内置数据源目录与按需添加**：内置平台共 11 个（Codex、Antigravity、OpenCode、GLM、Kimi、MiniMax、OpenKodo、Command Go、Claude Code、GitHub Copilot、Gemini CLI）。`AppConfig::default()` 仍只启用原有 3 个源：`codex`（180s）、`agy`（180s，默认开启 `show_claude_pool` 以展示 `Claude/GPT` 共享池）与 `opencode`（60s，附带日费用/日 Token 参考预算），旧版 `config.toml` 无损升级；其余 8 个源由设置页「Token 额度」通过「添加数据源」选择器按需添加，自动生成唯一 `id`、支持同平台多实例与移除。Codex / Antigravity / OpenCode 为读取本机唯一登录态或 CLI 的单实例内置源，不可重复添加：「添加数据源」下拉框动态过滤当前配置中已存在的单实例平台，移除后自动重新出现；添加按钮与底层配置添加接口同样执行防重校验，拒绝任何路径重复添加单实例平台。全局展示指标策略 `primary_metric` 默认为 `highest`（可切换为 `five_hour`）。
- **内置扩展数据源规则**：
  - 全部 `QuotaWindow` 输出（含面板、纯文字模式、悬停详情与任务栏）统一按 **小时 → 周 → 月** 排序，其余模型桶保持原有相对顺序；`SnapshotStore::update` 与各 Provider 解析层共同保证该顺序。
  - 所有 `api_key` / Token 字段支持 `$ENV_VAR` / `${ENV_VAR}` 环境变量占位，解析失败或空值按 `AuthMissing` 处理；错误文本与日志统一脱敏 URL、`Bearer`、`key=value` 以及 `sk-` / `sk-ant-` / `ok_live_` / `user_` / `gho_` / `ghu_` / `ghp_` / `github_pat_` 等常见前缀。
  - API Key 原生模式（默认轮询 180s）：GLM / Z.ai（`glm`，`region = cn/global` 默认 `https://open.bigmodel.cn` / `https://api.z.ai`，`data.limits[]` 按 `unit=3/6/5` 等映射 5h/周/月并读取 `percentage` 或计数比例）；Kimi Code（`kimi`，默认 `https://api.kimi.com/coding/v1/usages`，兼容 `limits[].window.duration == 300` + `detail`、`usage` 周窗口与 `usages` 比值池，`user.membership.level` 去除 `LEVEL_` 前缀规范化套餐）；MiniMax（`minimax`，`region` 国内 `https://api.minimaxi.com/v1/api/openplatform/coding_plan/remains` / 海外 `https://api.minimax.io/v1/token_plan/remains`，自定义地址含完整路径时直接使用，兼容 `current_interval_*_remaining_percent`、`used_percent`、`remaining`/`used` 与计数形态，旧计数 `current_interval_usage_count` 按实际剩余量语义换算）；OpenKodo（`openkodo`，默认 `https://openkodo.ai/api/plugin/usage`，读取 `window_5h_used_pct`、`window_7d_used_pct`、`plan_used_pct` 及对应重置时间与 `plan`/`tier`）；Command Go（`commandgo`，默认 `https://api.commandcode.ai/alpha/billing/credits`，解析 `windowLimits.fiveHour/weekly` 的 `used`/`cap`/`resetAt` 并兼容 0..1 比例，若 `credits.monthlyCredits` 存在则在窗口 `subtitle` 展示剩余 Credits）。
  - 双模式凭据（手填优先，留空读取本地只读凭据）：Claude Code（`claude_code`，默认 600s，`GET https://api.anthropic.com/api/oauth/usage`，读取 `~/.claude/.credentials.json` 的 `claudeAiOauth.accessToken` / `access_token`，macOS 文件缺失时只读执行 `security find-generic-password -s "Claude Code-credentials" -w`，绝不写回上游凭据；401/403 归类 `AuthMissing`；429 解析 `Retry-After` 并至少冷却 300 秒，冷却期间跳过 HTTP 请求，若已有上次成功快照则继续返回上次快照避免界面闪红）；GitHub Copilot（`copilot`，默认 300s，`GET https://api.github.com/copilot_internal/user`，留空优先经静默命令层执行 `gh auth token`，不可用时回退读取本地 Copilot `hosts.json` / `apps.json`，解析 `quota_snapshots.premium_interactions` 与 `copilot_plan`）；Gemini CLI（`gemini`，默认 300s，`POST https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota`，留空读取 `~/.gemini/oauth_creds.json`，`expiry_date` 过期且有 `refresh_token` 时在内存中尝试刷新，兼容 `groups[].buckets[]` 与顶层 `buckets[]` 的 Pro / Flash / 5h / 7d 等桶）。
  - 设置页 Token 卡片支持标题行（名称、平台 Tag、Plan Tag、状态 Tag、轮询间隔、启用开关、展开/收起、移除）与展开配置区（显示名称、掩码 API Key / Token 输入与 `$ENV_VAR` 提示、GLM/MiniMax 区域选择、可选自定义地址（非空仅接受 `http://`/`https://` 有效地址，留空恢复默认，非法输入行内红字且不落盘）、独立异步「测试连接」并即时回显成功/状态/错误）；所有控件带无障碍标签。
- **主动告警配置与引擎规则**：`[alerts]` 缺省字段全部按默认值兼容旧配置，除两类总开关 `token_alerts_enabled` / `market_alerts_enabled` 外四类告警子条件默认全部关闭（总开关默认 `false`；`token_threshold_enabled` 阈值默认 `85%`、`token_delta_enabled` 默认 `10%` / `60s` 窗口、`market_change_enabled` 默认 `5%`、`market_move_enabled` 默认 `2%` / `60s` 窗口，`cooldown_secs` 默认 `300s`）。旧配置兼容：缺失 `token_alerts_enabled` 时若 `token_threshold_enabled || token_delta_enabled` 为真则推断开启，缺失 `market_alerts_enabled` 时若 `market_change_enabled || market_move_enabled` 为真则推断开启；显式写入的总开关值始终优先（显式 `false` 会抑制对应类别子项），序列化往返保留显式值。总开关关闭时引擎跳过对应类别评估并清空其基线/冷却，即使子项此前开启也不触发告警，同时保留子项配置，重新开启总开关后经热重载重置基线并按子项配置恢复生效。读取与持久化前统一规范化（阈值 `1..=100%` / 行情 `0.1..=100%`、窗口 `10..=3600s`、冷却 `10..=86400s`）。`core::alerts::AlertEngine` 以纯状态机按当前有效快照与行情评估：每个 Token 数据源窗口与自选标的首次观测只建立基线不告警；数据源非 `Ok`、快照 `updated_at <= 0`、报价过期/无昨收/缺少可靠时间或更新时间倒退时清空对应跟踪并重建基线；同一 `updated_at` / 报价时间重复 tick 去重不重复评估。Token 阈值告警在回落到阈值以下后再次越过时触发（持续高位不重复刷屏），Token 短时变化以观察窗口内最低使用率为基准计算增长幅度并受冷却约束；行情涨跌阈值按相对昨收的绝对涨跌幅判定并区分上涨/下跌方向，短时变化以窗口内最低/最高价为基准捕捉急涨/急跌，两者均受冷却约束；同一标的同一类告警共用冷却表避免轮询刷屏。后台调度器每秒在独立 Tokio 任务评估，配置热重载清空全部基线与冷却；产生的事件以日志单行摘要落盘并写入 `SnapshotStore` 待投递队列（上限 32 条，先进先出），由常驻 GPUI 通知宿主经 `Notification::system()` 跨平台投递本地化标题/正文，点击直达设置窗口，全部文案由 `locales/` 提供。设置页不提供独立主动提醒一级页面：Token 额度页与股票行情页最底部各自渲染「主动提醒」分组卡片（无标题 `SettingGroup`，不生成侧栏二级菜单），首行为该类别的「主动提醒」总开关，关闭时仅显示该行，开启后才在下方展开对应详细告警字段并共享同一 `cooldown_secs` 字段，任一处修改即时持久化并触发热重载；告警条目同时带分组名与条目标题搜索关键字，可通过设置页内置搜索检索。
- **老板键配置**：`[boss_key]` 缺省 `enabled = false`、`hotkey = "Ctrl+Alt+H"`，旧配置缺省兼容；运行时状态机与托盘/热键行为见 [desktop-overlay-and-platform.md](desktop-overlay-and-platform.md)。
- **轮询周期约束**：全部 Token 数据源按 `ProviderConfig::poll_interval_secs()` 确定基础周期，手改 TOML 低于 15 秒时按 15 秒调度，不回写原值。手动刷新仍可立即唤醒轮询。自定义源 `poll_interval_secs` 默认 60 秒、下限 15 秒，设置页拒绝非整数或小于 15 的值且不静默截断或回退默认。
- **Token 额度总开关与旧扩展兼容**：`AppConfig.tokens` 为 `TokensConfig { enabled }`，缺省 `enabled = true` 以无损兼容旧 `config.toml`。关闭时立即中止全部 Token Provider 轮询并清空 `SnapshotStore` 中 Token 快照、顺序列表与刷新目标，但保留 `providers` 列表中每个子源的 `enabled` 记忆，重新开启后按原配置恢复。旧 `ProviderConfig::Command` / `ProviderConfig::Http` 配置继续反序列化并参与额度采集。
- **小说阅读配置与规则**：`[novel]` 缺省 `enabled = false`，包含 `path`、`show_in_panel`（默认 `true`）、`show_in_taskbar`（默认 `true`）、`page_chars`（默认 `24`，范围 `8..=200`）、`auto_turn`（默认 `false`）、`auto_turn_secs`（默认 `10`，范围 `2..=120`）、`prev_hotkey`（默认 `"Alt+-"`）、`next_hotkey`（默认 `"Alt++"`）以及任务栏排版字段 `taskbar_width_mode`（默认 `remaining` 占满剩余安全空间，可设 `custom` 自定义宽度）、`taskbar_width_px`（默认 `260`，范围 `120..=800` 逻辑像素）、`taskbar_lines`（默认 `2`，可选 `1/2/3`）与 `taskbar_font_size`（默认 `12`，下限 `8`，上限按行数 `1/2/3` 分别为 `22/16/11`）；全部字段缺省兼容旧配置。切换行数导致字号超限时自动向下钳制并持久化。导入本地 `.txt`：通过 GPUI 原生 `prompt_for_paths` 选文件，也展示路径并支持打开所在目录；使用 `encoding_rs` 按 UTF-8 BOM / 严格 UTF-8 / UTF-16 LE/BE BOM / GB18030(兼容 GBK/GB2312) 顺序自动识别，文件大小上限 50MB，读取后规范连续空白为单个空格。
  - 分页以字符偏移量 `char_offset` 为唯一进度锚点并维护翻页偏移历史栈；每页在 `page_chars` 窗口末尾优先于标点/换行处自然断句。修改 `page_chars` 保留字符偏移并重置历史边界，不丢失阅读进度。Windows 任务栏启用时由任务栏真实 DirectWrite 测量回传精确 `fitted_chars`：`SnapshotStore::novel_candidate_slice` 从当前偏移起取候选文本，任务栏绘制前调用 `SnapshotStore::report_novel_taskbar_fit(char_offset, fitted_chars)` 上报；当前偏移存在 `fitted_chars > 0` 时，当前页文本与下一页步长严格使用 `fitted_chars` 并压入回退历史栈，桌面面板与悬停卡片同步展示同一段文本；仅上报值实际变化时递增版本刷新，避免绘制/上报死循环。配置或任务栏空间变化导致适配字数改变时清空/更新缓存并立即刷新；`show_in_taskbar == false` 或非 Windows 沿用 `page_chars`。
  - **完整显示红线与任务栏排版**：桌面面板与悬停卡片自动换行完整展示当前页全部文字，绝不截断/省略。Windows 任务栏中小说格优先排在首位：宽度模式为 `remaining` 时目标宽取 `AvoidancePlanner::max_available_slot_width` 计算出的真实剩余连续安全槽宽（严格扣除 `safe_left`、合并障碍物、`gap`、`pad_x * 2` 与 `extra_width`，不受旧 `bar_w / 3` 限制），为 `custom` 时取 `taskbar_width_px` 按 DPI 缩放后与剩余槽宽的较小值；绘制字号为 `taskbar_font_size * scale`（仅极端低任务栏高度下按可用高度做安全上限保护）。以 DirectWrite `CreateTextLayout` 二分查找 `fit_novel_text_to_box` 计算恰好放下的最大字符数：单行模式用 `DWRITE_WORD_WRAPPING_NO_WRAP` 满足 `width <= target_w`，多行模式用 `DWRITE_WORD_WRAPPING_WRAP` 满足 `lineCount <= taskbar_lines && height <= strip_h`，至少保留 1 字；文本采用 `DWRITE_TEXT_ALIGNMENT_LEADING` 左对齐与 `DWRITE_PARAGRAPH_ALIGNMENT_CENTER` 垂直居中绘制，不越界压住图标、不裁剪或使用省略号，也不会因超宽触发避让 `Hide`。
  - **进度持久化**：阅读进度按规范化文件路径保存在与 `config.toml` 同级的 `novel-progress.json`（多本书独立记忆，记录 `char_offset` 与 `history`）；翻页后 2 秒防抖写盘，切换文件、关闭/退出时强制刷盘，避免高频翻页改写 `config.toml`。
  - **翻页机制**：全局快捷键默认 `Alt+-`（上一页）与 `Alt++`（下一页）；解析层将 `-` 同时映射到主键盘 `VK_OEM_MINUS` 与小键盘 `VK_SUBTRACT`，将 `+` 同时映射到 `VK_OEM_PLUS` 与 `VK_ADD`，并附 `MOD_ALT | MOD_NOREPEAT`；设置页提供 `Alt+- / Alt++`、`Alt+[ / Alt+]`、`Alt+, / Alt+.`、`Ctrl+Alt+Left / Ctrl+Alt+Right` 常用无冲突预设，不提供额外老板键。`auto_turn = true` 时按 `auto_turn_secs` 自动翻页，每次手动热键/设置页按钮翻页或配置变化重置计时器，到达书末自动停止。
- **自定义 HTTP 源配置与规则**：`[custom]` 缺省 `enabled = false`，包含 `sources: Vec<CustomSourceConfig>`，每条字段包括 `id`、`name`、`enabled`、`taskbar`（Windows 任务栏置顶，默认 `false`；启用后默认仍在桌面面板与悬停卡片展示）、`url`（仅允许 `http://` / `https://` 且需有效主机名）、`method`（`GET`/`POST`/`PUT`/`PATCH`/`DELETE`）、`auth`（`None` / `Bearer { token }` / `ApiKey { header_name, value }`）、`headers`（Key/Value 列表）、`body`（仅 `POST`/`PUT`/`PATCH` 发送；未显式设置 `Content-Type` 且文本以 `{`/`[` 开头时自动补 `application/json`）、`extractor`（`JsonPath { expression }` 使用 `serde_json_path`；`Regex { pattern, group }` 使用 `regex`，默认 `group = 1`，无对应捕获组时自动回退完整匹配组 `0`）、`prefix`、`suffix`、`poll_interval_secs`（默认 60，下限 15）。设置页对受约束字段执行保存前校验：`url` 需为有效 http/https 地址、JSONPath 需可解析、正则需可编译、捕获组为非负整数、刷新间隔为不小于 15 的整数；非法输入仅显示行内红字且不写盘，不静默回退默认或钳制；名称、鉴权、请求头、请求体、前后缀等自由文本保留合法留空与原语义。
  - **内置预设注册表（`CUSTOM_PRESETS`）**：自定义源预设集中注册为静态定义 `CustomPreset` / `PresetEndpoint`，包含预设 ID、源 ID、名称/说明文案键、默认轮询间隔、默认配置与可选接口地址列表（每个地址绑定自身提取规则）。首个内置预设 `public_ip`（`preset-public-ip`，名称「本机公网 IP / Public IP」）默认关闭，仅存在用户自定义源，不写入默认配置；地址覆盖默认 `https://uni.kentxxq.com/tools/ip`（`$.ip` JSONPath，响应 `Content-Type: text/plain` 但直接解析 JSON body）、`https://api.ipify.org?format=json`（`$.ip`）、`https://ip.sb` 与 `https://ifconfig.me/ip`（IP 正则）；预设配置通过可选字段 `preset` 与 `preset_endpoint` 持久化并向后兼容旧源配置。`CustomConfig::set_preset_enabled` 首次开启自动补全预设源（重名自动追加后缀）并打开 `[custom].enabled`，关闭仅停用源不删除配置；`set_preset_endpoint` 切换地址时自动同步 URL 与提取规则；`set_preset_taskbar` 同步任务栏置顶。预设源由预设卡片独立管理（开启/关闭、地址下拉选择、任务栏置顶、测试请求与结果回显），不出现在通用自定义源编辑列表中；用户源排序/上移/下移/删除在同列表中按可见源索引执行。
  - **提取与响应解析**：JSONPath 提取直接尝试解析响应体，不因响应头 `Content-Type` 不是 `application/json` 而拒绝（兼容以 `text/plain` 返回 JSON 的接口）。
  - 请求超时 12 秒，响应体读取上限 2MB；HTTP 401/403 归类为 `AuthMissing` 鉴权错误，其他非 2xx 或提取失败归类为 `Error`。失败时按源 `id` 保留旧提取值与 `updated_at` 并仅更新失败状态，UI 以黄色警示三角标识（与 Token 保留旧值规则一致）；首次失败无旧值则显示错误状态。
  - **日志严格脱敏**：日志绝不打印 Bearer Token、请求头值、URL 敏感查询参数（写入前剥离 query/fragment 与用户信息）或原始响应体；错误原因同样经基础脱敏后记录。设置页「测试请求」在后台真实发送一次请求，即时展示状态码、耗时、提取值/具体报错及响应前 300 字符预览（仅 UI 展示，不写日志）。
- **热重载范围**：后台调度器响应显式重载及每 5 秒一次的配置文件修改时间检查。四源与打工人配置分别经独立 watch 通道同步：Token 开关或 Provider 配置改变时重建额度任务（总开关关闭时仅中止任务并清空快照）；行情、小说、自定义源、打工人配置变化分别取消旧任务/应用新配置，并回调界面状态同步磁盘配置。其余界面参数仍由 UI 或托盘操作生效。热重载遇到不完整配置时保留当前状态。
- **打工人配置 `[work]`**：缺失节段与旧配置按默认值无损兼容。`show_in_panel`（展板底部显示）与 `show_in_taskbar`（Windows 任务栏显示）默认均为 `false`；`countdown` 为 `off_work`（默认）/ `weekend` / `payday` / `holiday` 四选一，展板与任务栏共用；`work_start` / `work_end` 默认 `"09:00"` / `"18:00"`，`lunch_enabled` 默认 `true`、`lunch_start` / `lunch_end` 默认 `"12:00"` / `"13:00"`；`payday` 默认 `15`（1..=31，短月取月末）；`salary` 选填默认空（仅有限正数，序列化时为空则省略键）；`show_today_earned` 默认 `false`；`divisor_mode` 为 `calendar`（默认）/ `fixed`，`fixed_workdays` 正小数默认 `21.75`（仅固定模式使用与展示，上限 `31`）。展板倒计时（`show_in_panel`）、任务栏倒计时（`show_in_taskbar`）与今日已赚（`show_today_earned` 且有有效月薪）三者相互独立；`show_in_panel || show_in_taskbar || (show_today_earned && 有效月薪)` 视为组件启用，才触发日历异步刷新。设置页对 `[work]` 受约束输入按以下规则校验，非法值不写盘、不改变运行态并在字段旁显示行内红字，保留上次有效配置且不做静默钳制或回退默认：时间字段须为有效 `HH:MM`（`00:00..=23:59`）；上班时间必须早于下班时间；启用午休时午休开始须早于午休结束、午休起止须在工作时段内且有效工时大于 0；发薪日为 `1..=31` 整数；固定计薪天数为有限正数且不超过 `31`（支持 `21.75`）；月薪留空表示清除并同步关闭今日已赚，非空须为有限正数。午休关闭时仅校验午休时间格式并允许独立调整工作时间与午休时间；开启午休时若当前午休配置无效则拒绝开启并在开关行提示红字，用户修正后再开启。运行时对旧配置或手改 TOML 保留安全回退（非法时间回退默认、发薪日钳制 `1..=31`、固定计薪天数超出 `(0, 31]` 回退 `21.75`）。

### 股票行情

- `[market]` 缺省关闭，关闭时停止报价、搜索及分时请求。自选列表按配置顺序存储市场前缀代码、名称和 Windows 任务栏置顶标记，支持沪深 A 股/ETF（`SH:`/`SZ:` 6 位代码）、美股（`US:`）、港股（`HK:` 5 位补零代码，如 `HK:00700`）与加密货币（`CRYPTO:` + 主流币种大写代码，如 `CRYPTO:BTC`）。搜索使用腾讯 Smartbox（保留 `sh`/`sz`/`us`/`hk` 的 `GP`/`ETF` 标的）并叠加本地加密货币目录（BTC/ETH/SOL/BNB/DOGE/XRP 等主流币种的代码、中文名与英文别名，代码精确匹配优先），按规范代码去重；输入港股纯数字代码（可省略前导零或 `HK:` 前缀）与显式 `CRYPTO:` 代码时在格式校验后可直接通过报价接口验证，输入稳定 300 毫秒后异步查询。
- 报价按市场交易时段批量获取，默认间隔 10 秒，可选 5、10、15、30、60 秒。请求超时 5 秒，支持 GBK 响应。指定腾讯或新浪时只从指定源获取报价，分时源独立选择。自动模式先查腾讯，缺项由新浪补齐，连续两轮缺项后优先使用新浪 5 分钟；港股复用同一 `hk` 代码口径（`hk00700`）与腾讯/新浪报价解析（腾讯字段 `1/3/4/30`，新浪字段 `1/6/3/17/18`）。加密货币不经过腾讯/新浪：7×24 小时由独立会话按配置间隔轮询，主源为 Binance 批量 24h 行情（`lastPrice`/`prevClosePrice`/`closeTime`，缺昨收时回退 `openPrice` 或 `priceChangePercent`），批量失败、缺项或单币种不可用时逐币种回退 OKX `ticker`（`last`/`open24h`/`ts`）公开接口，均无需 API Key；时间戳按本地时区归一化到秒并取本地日期/分钟。报价时间按交易所本地日期、常规交易时段与分钟精度归一化后再比较：盘前与午休并入相邻交易时点（A 股午休并入 11:30，港股 12:00–13:00 并入 12:00），同日收盘后统一归一到收盘时点（A 股 15:00、美股 16:00、港股 16:00），加密货币保留原始本地时间；跨源秒级/分钟级精度差异不造成误判；盘中分钟倒退、跨日旧值及缺少可靠时间仍视为缺项，自动模式继续补查，仍无有效报价则保留最近有效价格并标记过期，首次失败显示双横线。
- 价格统一经 `format_price` 自适应小数位格式化：`>= 1000` 保留 2 位、`>= 10` 保留 3 位、`>= 1` 保留 4 位、`>= 0.01` 保留 5 位、`>= 0.0001` 保留 6 位、更小低价币保留 8 位，并去除尾部零，确保高价币与低价币精度清晰；涨跌幅仍为带符号两位小数百分比。港股与加密货币自动兼容展板、悬停卡片、Windows 任务栏 6 套股票样式、自选排序、任务栏置顶与行情告警。
- 手动立即刷新行情按轮次跟踪：以当前启用行情配置下的有效且去重自选标的为本轮目标（行情关闭、空列表或全无效时为无可刷新项），强制拉取全部目标报价并等待本轮批次结束后一次性按标的成功/失败结算；进行中的定时批次不并发打断也不计入本轮，待其结束后再执行本轮抓取；进行中的重复触发复用同一轮次；配置变化重载时按新自选列表同步增删目标并重置被中止的在途标的，本轮超时 15 秒将未结束标的计为失败；定时刷新与托盘触发的刷新不产生界面通知。
- 交易时钟按工作日和交易所时区运行，上海 09:30–11:30、13:00–15:00，香港 09:30–12:00、13:00–16:00（Asia/Hong_Kong），纽约 09:30–16:00 随夏令时调整；加密货币 7×24 小时常开不受股市开闭市限制。开盘、休市切换、启动、长时间休眠恢复及手动刷新触发同步。交易日由返回数据确认，分时按最新交易日隔离，不拼接不同日期的数据。未维护节假日日历。
- 任务栏展示保留涨跌配色方案、两位小数涨跌幅精度、自适应价格精度、过期 `*` 标记、`--` 无数据与已保留的历史有效行情；极简涨跌以方向箭头配合省略百分号的带符号数值展示，不改变底层行情请求节奏。
- 开图时启动拉取当日分时，交易中每 60 秒同步，快照只临时更新末端。港股复用 `hk` 分钟数据（腾讯主源，缺失时回退新浪），午休压缩为 12:00 与 13:00 两个相邻采样点（`last_minute = 331`）。加密货币使用 Binance 1 分钟 K 线（单页上限 1000 根，按 `endTime` 从当前分钟向本地当日 00:00 回溯分页补齐，不压缩午休，`last_minute = 1439`、时间轴 00:00–23:59，未来时段留白），Binance 未取得可用序列时回退 OKX 1 分钟 K 线（单页上限 300 根，按倒序时间与 `after` 游标同样回溯到本地零点）；分页按时间戳排序去重并检测游标无进展即停止，跨日仅保留最新本地交易日；单页部分失败时保留已获取的较新连续段，下一轮 60 秒同步仍从当前分钟重新回溯并合并补齐缺失的头部与末端。美股仅使用新浪一分钟 K 线，沪深优先腾讯分钟数据，缺失、单点、日期不符或末端倒退时再查新浪。所有市场均过滤非交易时段。仅合并最新请求返回的同交易日、末端未倒退的序列，保留本次缺失的历史分钟。禁图时清空序列并停止分时请求。搜索、行情和额度分别受控。

### 打工人组件与节假日日历

- **时间口径**：全部基于 `chrono::Local` 本机本地时间与本地日期计算；不维护加班、请假、历史记录或跨夜班次，上下班/午休只按当日 `HH:MM` 解析（旧配置或手改 TOML 的非法时间回退默认值；设置页输入校验见配置规则），午休仅扣除与班次重叠部分，班次结束不晚于开始视为当日无有效工时。
- **共享日历与缓存**：`core::work::WorkCalendar` 仅存储 `work-holidays.json`（与 `config.toml` 同级）中各年份的 `fetched_at` 与日期条目（`holiday` 布尔值与 `name`），不存任何薪资信息。仅在组件启用时异步 `GET https://timor.tech/api/holiday/year/{year}/`（只传年份路径，不带查询参数/配置/薪资），拉取当年与次年；每个年份缓存有效期 7 天，到期或缺失时刷新。请求失败/解析失败/空数据时保留该年份有效旧缓存不覆盖；无缓存时工作日判断回退普通周一至周五四休估算，节假日模式显示暂无数据。`holiday = false` 为补班工作日，`holiday = true` 为休息日，未列出日期按周一至周五工作日处理。
- **倒计时模式**（四选一共用，默认下班）：
  - 下班：工作日按当日有效工时计算，班前为剩余全天有效工时、0%，午休期间有效已工作秒数与进度暂停，下班后为已下班与 100%，休息日为休息中与 0%；
  - 周末：以本周（周一至周日）实际工作日（含 `holiday = false` 调休补班）中的最后一个工作日下班时间为目标，目标前显示距离目标的剩余时间并以周一 00:00 至目标时刻计算进度，到达后显示已周末与 100%，本周无工作日显示休息中与 0%；
  - 发薪：以上次发薪日 00:00 至下次发薪日 00:00 为区间计算进度与剩余时间，发薪日 `payday` 在短月钳制为月末，发薪日当天归入上次发薪日；
  - 节假日：将连续 `holiday = true` 日期合并为假期区间（名称取区间内出现次数最多的非空名称），显示下个假期名称与到其开始的剩余时间，进度按上个假期结束次日 00:00 至下个假期开始 00:00 计算；无有效日历或无后续假期时显示节假日暂无数据。
- **今日已赚**：独立于展板倒计时开关，仅在用户主动开启 `show_today_earned` 且有有效正数月薪时于展板底部显示（`show_in_panel == false` 时仅展示今日已赚行而不显示倒计时），金额四舍五入保留两位；月薪仅本地保存，不上传、不写日志。计算为 `月薪 / 当月计薪天数 * (当天有效已工作秒数 / 全天有效工时)`：班前与休息日为 0，午休暂停，下班封顶为全天有效工时；日历模式除数为当月实际排班天数（国家日历含调休，日内无缓存时按双休估算，至少为 1），固定模式除数仅为用户固定正小数天数（默认 21.75，有效范围 `(0, 31]`），固定模式只替换除数，不改变工时比例。薪资输入清空时删除保存值（`salary = None`）并同步关闭今日已赚显示。
- **后台刷新与展示触发**：`core::work::run` 在后台 Tokio 运行时中监听配置变化，仅在组件启用时刷新日历，成功写盘并通过 `SnapshotStore` 版本通知触发展示刷新；其余计算由视图/任务栏按本机当前时间实时求值，跨日、重启与系统唤醒后重新计算。展示层的分钟/秒重绘节流见 [desktop-overlay-and-platform.md](desktop-overlay-and-platform.md)。

### 调度与退避规则

- 每个已启用数据源在独立异步任务中轮询，互不阻塞；单次请求耗时计入周期内（按 `base_interval * backoff - elapsed` 等待）。
- 当抓取结果状态为 `ProviderStatus::RateLimited` 时，该数据源退避倍数按 `1 -> 2 -> 4 -> 8` 指数递增；一旦返回非限流状态立即重置为 `1`。
- 手动立即刷新额度采用轮次机制：以当前全部启用数据源为本轮目标，每个数据源通过带本轮标识的抓取结算成功（`Ok`）或失败（其他状态），全部目标结束后只产出一次结果（全部成功、部分失败的成功/失败数、全部失败或无可刷新项）；正在执行的定时抓取结果不串入本轮，待其完成后立即执行带本轮标识的抓取；同一时间只存在一个活动轮次，重复触发复用同一轮次而不重复抓取或重复提示；配置热重载时移除已停用数据源、将被中止的在途数据源重置为待执行并纳入新启用数据源；本轮 30 秒超时后将未结束数据源按失败结算。后台定时抓取、托盘触发的刷新与配置重载本身保持静默，仅设置页手动刷新消费轮次结果并提示一次。
- 所有外部 CLI 数据源（`agy`、`opencode` CLI 回退、`CommandProvider`）统一经 `providers::command::run_silent_command` 执行，禁止各自直接创建子进程；该接口返回退出码与 stdout/stderr 字节，超时统一归类为 `CommandError::Timeout`。
- **Windows 静默执行规则**：GUI 进程无附着控制台，`CREATE_NO_WINDOW` 仅作用于直接子进程，无法约束多层 MCP 孙进程或 `.cmd`/`.bat` 壳脚本，因此统一使用无头 ConPTY（`CreatePseudoConsole`，80×24）承载子进程控制台，并以 `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` 与仅含 `[stdin_r, stdout_w, stderr_w]` 的 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` 限制继承句柄；同时创建带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object，在子进程挂起创建后立即 `AssignProcessToJobObject` 再恢复执行。后台线程持续读取并丢弃 ConPTY 输出、并发收集 stdout/stderr；`CreateProcessW` 不附加 `CREATE_NO_WINDOW` 或 `DETACHED_PROCESS`。等待循环以 50ms 步长在 `spawn_blocking` 中轮询退出、超时截止时间与取消标志（外层异步 Drop 守卫保证调度器热重载 `abort()` 时立即触发清理）；退出、超时或取消后严格按序关闭 Job Object（原子终结整棵进程树）→ 关闭 `HPCON` 与 `pty_in_w` → `join` 三个读取线程。仅当 `CreatePseudoConsole` 本身失败时降级为 `tokio::process::Command` + `CREATE_NO_WINDOW` + `kill_on_drop(true)` + `tokio::time::timeout`。命令解析支持绝对/相对路径及 `PATH` + `PATHEXT` 查找（`.exe` / `.com` / `.cmd` / `.bat`），`.cmd`/`.bat` 经 `COMSPEC`（缺省 `cmd.exe`）`/d /s /c` 包装调用，`.exe` 参数按 `CommandLineToArgvW` 规则精确转义并拒绝含 `\0` 的非法参数。
- **非 Windows 执行规则**：使用 `tokio::process::Command` 并将 stdin 置空、stdout/stderr 管道读取、`kill_on_drop(true)`，外层配合 `tokio::time::timeout` 保持 macOS 兼容。

### 日志落盘与诊断规则

- **路径与降级**：`core::logging::logs_dir()` 基于 `directories::ProjectDirs::from("", "", app_identity::APP_SLUG)` 的 `data_local_dir().join("logs")` 定位日志目录（Windows 为 `%LOCALAPPDATA%\peek-panel\data\logs\`，DEV 构建隔离为 `peek-panel-dev`，定位失败回退临时目录下的同名目录）并尽力确保目录存在；日志目录不可用或写盘失败时静默降级，不影响主流程。
- **命名与滚动**：按本地日期写入 `peek-panel-YYYY-MM-DD.log`，每行单行可 grep，包含本地时间（含毫秒与时区）与级别（`INFO` / `WARN` / `ERROR`）；启动及跨天滚动时清理早于 7 天前的旧日志文件。
- **记录内容**：`main()` 启动早期初始化日志并记录版本、系统与日志路径；调度器配置重载记录一行配置文件路径与启用数据源列表；`run_provider_loop` 在每次 `provider.fetch().await` 后记录一条轮询日志，包含 provider id、结果（`ok` / `auth_missing` / `rate_limited` / `error`）与耗时 ms，成功附主指标 `used_percent` 与窗口摘要，失败附脱敏后的错误原因。
- **错误原因增强**：HTTP 错误（Codex / OpenCode 直连 / 通用 `HttpProvider`）统一展开 `std::error::Error::source()` 链，以在日志中暴露 `error sending request` 背后的 DNS / 连接 / TLS / 代理 / 超时等底层原因；OpenCode 直连失败与 CLI 回退失败两段原因合并进入最终错误；CLI 型数据源（`agy`、`opencode` CLI 回退、`CommandProvider`）失败时保留退出码与 stderr 单行摘要。
- **安全边界**：日志绝不记录凭据、token（包括 `auth.json` 中的 access token）、请求头或请求/响应 body。HTTP 请求与响应读取、解析失败时先移除请求 URL，再展开错误链。Token 轮询错误原因在写入日志前统一脱敏，覆盖文本中的 URL、Bearer、敏感键值和常见凭据前缀。stderr 摘要另行折叠空白并截断。
- **日志目录入口**：设置页「关于与更新」的「关于」分组（内置 `GroupBox`/`Form`）包含“运行日志”行与内置 `Button`“打开日志目录”，点击经 `platform::open_directory` 打开 `logging::logs_dir()`，失败仅写日志不崩溃。`open_directory` 会先 `create_dir_all` 确保目录存在；Windows 在名为 `peek-panel-open-dir` 的独立短生命周期线程中执行 `CoInitializeEx`（仅初始化成功时退出前配对 `CoUninitialize`）与 `ShellExecuteW`，返回码 `<= 32` 时回退 `explorer.exe` 并在仍失败时记录错误日志，macOS 保持 `open`；`open_external_url` 校验 `https://` / `http://` 前缀后，Windows 同样在 `peek-panel-open-url` 后台线程中执行 `CoInitializeEx` + `ShellExecuteW` 并记录失败日志，避免同步系统调用重入 GPUI 主线程导致闪退。

### 更新清单与安全下载规则

- **清单地址与契约**：客户端读取 `https://github.com/{repo}/releases/latest/download/latest.json`（超时 20 秒，HTTP 404 归类为 `NoReleaseYet`），避免匿名 GitHub REST API 限流。清单包含 `version`、`tag`、`notes`、`pub_date` 与 `platforms`；平台键为 `windows-x86_64`（Windows）或 `darwin-aarch64`（macOS），条目提供 `asset`、`url`、`sha256`、`size`。`platforms` 始终只指向对应版本的应用内更新包（`peek-panel-vX.Y.Z-windows-x64.exe` / `peek-panel-vX.Y.Z-macos-arm64.tar.gz`），与用户安装包（`peek-panel-vX.Y.Z-windows-x64.msi` / `peek-panel-vX.Y.Z-macos-arm64.dmg`）并存；清单与校验文件固定名称为 `latest.json` / `SHA256SUMS.txt`，内部资产名称与下载地址指向当前版本产物，客户端按清单中的 `asset` / `url` 下载，保持旧版本更新兼容。
- **版本与安全校验**：`version` 必须为合法 SemVer，仅当高于当前编译版本时进入 `Available`，否则 `UpToDate`；缺失当前平台返回 `PlatformUnsupported`；`sha256` 必须为 64 位十六进制；`url` 必须以 `https://github.com/{repo}/releases/download/` 开头，拒绝 HTTP、任意外域或仓库前缀不匹配的地址。HTTP 客户端配置自定义重定向策略，生产入口拒绝任何降级为非 `https` 的跳转。
- **状态机与互斥**：`UpdateManager` 维护 `Idle / Checking / UpToDate / Available / Downloading / Ready / Installing / Error` 状态及 `UpdateErrorCode`，内部以 `tokio::sync::Mutex<()>` 保证检查、下载、安装严格互斥（并发请求返回 `Busy`）；每次状态变化递增 `revision`，操作失败清理临时文件。就绪通知队列维护 `pending_ready_notification: Option<UpdateReadyNotification { version, tag }>` 与 `last_notified_version`：仅后台自动检查发现新版本并自动下载校验进入 `Ready`、且该版本与上次已通知版本不同时入队并递增 `revision`，由常驻 GPUI 通知宿主通过 `has_pending_ready_notification` / `take_ready_notification` 一次性消费并投递系统通知；设置页手动检查/下载只更新状态与结果提示，不写入系统通知队列。
- **缓存保护**：已下载校验并暂存到 `staged_path` 的更新若版本与最新清单一致，后续定时/手动检查不清空或覆盖它；安装失败同样保留已下载包以支持重试，仅当清单出现更新版本时清理旧暂存目录。
- **流式下载与校验**：缓存目录为 `directories::ProjectDirs::from("", "", app_identity::APP_SLUG)` 的 `cache_dir()/updates/<tag>`（正式版为 `peek-panel`，DEV 构建隔离至 `peek-panel-dev`，定位失败回退临时目录下的同名目录）；分块下载写入 `download.tmp` 并增量计算 SHA256，按 150ms 节流更新 `downloaded_bytes` 与 `revision`；结束后核对 `size`（若提供）与 `sha256`（大小写不敏感严格一致），不匹配立即删除临时文件并报 `HashMismatch`。
- **安全暂存与解包**：Windows 直接发布单文件 `peek-panel-vX.Y.Z-windows-x64.exe`，下载校验后将该文件暂存为 `peek-panel.exe`（检查非空且不超过大小上限，无 zip 解包）；macOS 从 `peek-panel-vX.Y.Z-macos-arm64.tar.gz` 提取 `Peek Panel.app` 到暂存目录，校验所有条目路径并拒绝 `..`、绝对路径、盘符/流路径、符号链接/硬链接等逃逸条目，且限制解压文件大小并验证目标二进制非空。
- **后台检查与清理**：Release 构建启动后延迟 15 秒静默执行 `auto_check_and_download`，随后每 1 小时执行一次：检查发现 `Available` 时记录日志并立即下载暂存，下载进入 `Ready` 且该版本尚未通知过则写入待发就绪通知并更新 `last_notified_version`（下载失败记录警告且不通知，下轮检查可恢复重试）；检查结果已是 `Ready`（同版本已暂存）时直接返回，不重复下载也不重复提示；检查失败且非 `Busy` / `NoReleaseYet` 时记录警告。Debug 构建不自动联网检查（仍支持手动检查）。启动时清理缓存目录中早于当前版本的遗留更新目录。

### 发布与清单生成规则

- `.github/workflows/release.yml` 仅监听 `push v*` 标签与 `workflow_dispatch`，结构为 `validate（校验正式发布）→ build（单轮双平台编译检查、测试、Release 构建与打包）→ release（发布版本及更新清单）`：`build` 在 Windows x64 与 macOS arm64 上原地执行 `cargo check --all-targets --locked`、`cargo test --locked`、`cargo build --release --locked` 与打包；Windows 额外安装锁定版本 `5.0.2` 的 WiX Toolset v5（含 `WixToolset.UI.wixext` / `WixToolset.Util.wixext`），macOS 通过 `astral-sh/setup-uv@v10.4.2`（关闭缓存）安装 `uv`，使用与打包同一版本命名规则解析版本化 DMG 路径并以 `hdiutil attach -nobrowse -readonly` 挂载校验 DMG 内的可执行文件、`AppIcon.icns`、`/Applications` 符号链接与非空 `.DS_Store`，退出时以 trap 确保卸载；`workflow_dispatch` 留空 `release_run_id` 仅构建双平台 artifacts，填写已有标签构建运行 ID 时跳过构建重试发布。
- 发布产物按平台同时包含应用内更新包（`updater`）与用户安装包（`installers`），统一命名为 `peek-panel-vX.Y.Z-windows-x64.exe/.msi` 与 `peek-panel-vX.Y.Z-macos-arm64.dmg/.tar.gz`：`windows-x64` 输出 `peek-panel-vX.Y.Z-windows-x64.exe` 与由 `packaging/windows/peek-panel.wxs` + `zh-CN.wxl` 生成的每用户 MSI 安装包 `peek-panel-vX.Y.Z-windows-x64.msi`（中文产品显示名、默认安装目录名、开始菜单/桌面快捷方式名与退出勾选文案使用「桌贴」，默认安装到 `%LOCALAPPDATA%\Programs\桌贴\`，中文精简向导跳过许可协议，支持选择安装目录与桌面/开始菜单快捷方式、安装后立即启动，升级/卸载通过 `util:CloseApplication` 优雅关闭运行实例，各 Per-User 组件以 `HKCU` 注册表值作为 KeyPath）；`macos-arm64` 输出 `peek-panel-vX.Y.Z-macos-arm64.tar.gz` 与由 `sips` + `iconutil` 生成 `AppIcon.icns`、在 `Contents/Resources/zh-Hans.lproj/InfoPlist.strings` 与 `en.lproj/InfoPlist.strings` 写入本地化 `CFBundleDisplayName` / `CFBundleName`（`桌贴` / `Peek Panel`）并完成 ad-hoc `codesign --force --deep --sign -` 后经 `uvx --from dmgbuild dmgbuild` 与 `packaging/macos/dmg-settings.py` / `dmg-background.png` 制作的拖拽式 `peek-panel-vX.Y.Z-macos-arm64.dmg`（`UDZO`、600×380 窗口、`Peek Panel.app` 与 `Applications` 符号链接，通过 `icon` 参数将 `AppIcon.icns` 设为卷图标 `.VolumeIcon.icns`，不依赖 PyObjC/Quartz）；应用包目录名 `Peek Panel.app`、可执行文件名 `peek-panel(.exe)`、发布包文件名与升级/卸载标识保持不变。
- `scripts/release-utils.mjs` 与 `scripts/release.mjs` 仅使用 Node.js 原生模块：`releaseAssetNames` / `releasePlatforms` 按版本统一生成四类产物名称；`validate` 校验标签 `vX.Y.Z`、与 `Cargo.toml` 版本一致、属于 `origin/main` 祖先、远端标签 SHA 一致且版本严格高于已发布正式版本；`stage` 正式标签构建使用校验过的标签版本，手动构建使用 `Cargo.toml` 的 `package.version`，在 Windows 复制单文件 `peek-panel-vX.Y.Z-windows-x64.exe` 并调用 `wix build`（从 `PATH` 或 `%USERPROFILE%\.dotnet\tools\wix.exe` 定位，传入 `ProductVersion=${version}.0`、`ExePath`、`IconPath`、`zh-CN.wxl`、`-culture zh-CN` 与 UI/Util 扩展）生成版本化 `.msi`，在 macOS 生成含 `AppIcon.icns`、`CFBundleIconFile` 与中英文 `InfoPlist.strings` 显示名本地化的 `Peek Panel.app`（`Info.plist` 默认值保持 `Peek Panel`）、完成 ad-hoc 签名后打版本化 `.tar.gz` 与 `.dmg`，并在正式标签构建输出 `${platform}.json`（`version/tag/sha` 及 `updater`、`installers` 各自的版本化 `asset/sha256/size`，`updater` 含 `target`）；`publish` 再次校验并按标签版本重新生成同一组名称、核对双平台元数据与全部 4 个版本化产物的 SHA256/size、生成固定名称且仅指向当前版本 `updater` 的 `latest.json` 与包含 4 个版本化产物校验和的 `SHA256SUMS.txt`，下载页脚与重试发布使用同一组名称。
- `publish` 从 `CHANGELOG.md` 按 `### vX.Y.Z (` 标题截取对应章节（未命中回退 `--generate-notes`），附加固定下载直链页脚（主推版本化 `.msi` 与 `.dmg`，同时列出便携 `.exe` 与 `.tar.gz`）；先创建 Draft Release 上传 4 个版本化产物、`latest.json` 与 `SHA256SUMS.txt`，通过 `gh api` 逐件核验附件数量、字节数与 `sha256` digest 后取消草稿，并同步 `latest (vX.Y.Z)` 标题与 `latest` git tag。

## 模块职责

| 模块 | 职责 |
| --- | --- |
| `core::app_identity` | 统一应用身份：以 `IS_DEV` 区分 Debug/Release 构建，提供按当前语言与构建类型返回显示名的 `app_name()`（中文 `桌贴` / `桌贴 DEV`，英文 `Peek Panel` / `Peek Panel DEV`，仅用于无独立徽标的纯文本位置）、不含 DEV 后缀的基础名 `app_name_base()`（中文 `桌贴` / 英文 `Peek Panel`，供旁边有独立 `DEV` 徽标的主展板与悬停卡片顶栏使用）、`APP_SLUG`、`APP_USER_MODEL_ID`、设置窗口标题与托盘菜单文案，作为配置/缓存目录隔离、系统通知身份隔离及全端 DEV 标识的唯一来源 |
| `core::model` | 定义 `ProviderStatus`、`PrimaryMetricMode`、`QuotaWindow`（含周期时长与 5h/每周识别）、`QuotaSnapshot`（含策略化主指标与任务栏单/双指标选取、可选 `plan` 标签）、`DockEdge`、`BoardDisplayState`（`DockedEdge` / `Expanded` 两态）、`format_plan_tag` 及倒计时文本格式化 |
| `core::taskbar` | 为 Windows 任务栏状态条与设置样式预览提供共享的 Token/股票展示数据与几何规则：Token 单指标按 5h → 周 → 最高选取、双指标同时保留 5h 与周并在缺一时简化为单层、均无周期回退最高，双进度条复用周期标签与各周期用量数据，双环角度及尺寸常量由状态条与设置预览共用；股票提供现价、保留精度与过期标记的涨跌幅、极简方向文案、已有分时点位及浅色任务栏高对比涨跌色映射，不发起额外请求 |
| `core::config` | 定义 `AppConfig` 及 `[language]`/`[theme]`/`[tokens]`（`TokensConfig`）/`[alerts]`/`[boss_key]`（`BossKeyConfig` 与 `BOSS_HOTKEY_PRESETS`）/`[overlay]`（含 `primary_metric`）/`[dock]`/`[hover]`（仅 `animation_style`）/`[tray]`/`[taskbar]`（含 `token_style`、`stock_style`、`text_size` 及缺省兼容默认值；旧 `rounded_capsule`/`signal_bars` Token 样式反序列化兼容映射为 `rings`，旧股票 `rounded_capsule` 兼容映射为 `compact_single`）/`[update]`/`[market]`/`[novel]`/`[custom]`/`[work]`（`WorkConfig`，缺省关闭与旧配置兼容）/`[[providers]]`（含 `Agy` 的 `show_claude_pool` 与旧 `Command`/`Http` 变体）配置结构与 TOML 读写 |
| `core::alerts` | 定义 `AlertConfig`（`[alerts]` 默认全关闭与规范化）、结构化 `AlertEvent`（本地化通知标题/正文与日志摘要）与纯状态机 `AlertEngine`（首次/异常/过期基线与跨源去重、Token 阈值锁存、Token 窗口最小增长率、行情绝对涨跌方向与窗口极值急拉急跌、按目标与类型冷却去重）及每秒评估后台循环（配置热重载重置基线与冷却、事件入队 `SnapshotStore`） |
| `core::logging` | 轻量线程安全文件日志：定位并确保日志目录、按本地日期滚动写入带毫秒时区与级别的单行日志、启动/跨天清理 7 天前旧日志，目录不可用或写盘失败时静默降级 |
| `core::market` | 管理自选行情配置、交易时钟、报价及分时调度，覆盖 A 股/美股/港股/加密货币四类市场与自适应价格格式化；`feed` 负责 Smartbox + 加密货币目录搜索、腾讯/新浪港股与美股/A 股报价解析、Binance/OKX 加密货币报价与分时及各自兜底；手动刷新按可刷新标的轮次收集本轮批次成败、复用进行中轮次并响应配置变化与超时 |
| `core::novel` | 定义 `NovelConfig`（含任务栏宽度模式/宽度/行数/字号与行数上限钳制）、文件编码自动识别与 50MB 校验、空白规范化、自然断句分页与历史栈阅读器（Windows 任务栏开启时按上报的 `fitted_chars` 切片与步进、支持候选切片与重复上报去噪）、`novel-progress.json` 多书持久化、2 秒防抖刷盘，以及快捷键字符串解析（主机/小键盘映射）与常用预设列表 |
| `core::custom` | 定义 `CustomConfig`/`CustomSourceConfig`/`CustomSnapshot` 与 `CUSTOM_PRESETS` 预设注册表（`CustomPreset`/`PresetEndpoint`、公网 IP 预设与 4 个地址提取规则、预设启停/地址切换/任务栏置顶辅助方法）、URL 校验、鉴权与请求头拼装（Bearer/API Key/自动 JSON Content-Type）、JSONPath/正则提取（不依赖响应 Content-Type）、12 秒超时与 2MB 响应上限、401/403 归类、测试请求结果、日志脱敏与自定义源后台轮询驱动 |
| `core::work` | 定义 `WorkConfig`/`WorkCountdown`/`WorkDivisorMode`/`WorkCalendar` 与本地节假日缓存读写、`parse_hhmm`/`format_hhmm`、四个倒计时模式与今日已赚计算、timor 年度响应解析与后台 `run` 每周刷新驱动（仅启用时联网、失败保留有效缓存） |
| `core::scheduler` | 维护 `SnapshotStore`（Token 快照字典/顺序/递增版本号/按主指标策略计算可选全局峰值与失败保留旧值；自定义源快照顺序与失败保留旧值；小说阅读器视图、候选切片 `novel_candidate_slice`、任务栏适配上报 `report_novel_taskbar_fit` 与自动翻页 epoch；打工人配置 watch、节假日日历缓存共享与快照/今日已赚按需计算；四源与打工人组件 `ContentLayoutInfo` 统计；初始占位快照 `plan` 为 `None`；额度/行情手动刷新轮次状态与一次性结果；告警事件待投递队列与 `take_alert_events`；告警与老板键配置 watch 通道）并托管独立后台 Tokio 轮询（Token、行情、自定义源、主动告警、打工人日历刷新）、小说自动翻页与进度防抖落盘循环、带轮次标识抓取、轮询日志记录与配置热重载循环（含告警/老板键配置同步与打工人配置热重载） |
| `core::updater` | 常驻 `UpdateManager`：校验并解析 `latest.json`、SemVer 对比、HTTPS/重定向与 SHA256 校验、流式下载与安全暂存/解包、状态机互斥与缓存保护，提供后台自动下载校验就绪后的按版本去重入队与一次性消费接口（含静默手动入口与带完成回调的设置页入口），并启动 Release 后台每 1 小时自动检查/下载线程 |
| `providers::mod` | 定义 `QuotaProvider` Trait、根据配置构建实例的 `build_providers` 工厂与单源 `build_provider`（供测试连接忽略 `enabled`）、`resolve_secret_value` 环境变量占位展开、扩展凭据脱敏、`sort_quota_windows` 小时 → 周 → 月排序、通用时间戳解析、错误 `source()` 链展开与 stderr 单行脱敏摘要辅助 |
| `providers::common` | 提供 HTTP 数据源共享能力，包括 12 秒超时客户端、2xx/401/403/429 状态分类、JSON 响应读取与请求错误翻译、常见百分比/计数字段提取与快照收尾排序 |
| `providers::command` | 统一异步静默命令执行层：暴露 `CommandOutput` / `CommandError` 与 `run_silent_command`，负责超时分类、Windows 路径与 `PATHEXT` 解析、`.cmd`/`.bat` 包装、`CommandLineToArgvW` 参数转义以及 Windows 无头 ConPTY + `HANDLE_LIST` + `KILL_ON_JOB_CLOSE` Job Object（旧系统降级 `CREATE_NO_WINDOW`）的进程树生命周期管理 |
| `providers::codex` | 读取本地 Codex 凭据（默认 `~/.codex/auth.json`）请求 ChatGPT usage 接口，提取并标注 5h/7d/Code Review 窗口，从 `plan_type` 提取套餐标签；若仅配置 `OPENAI_API_KEY` 则回退展示“API Key 模式”提示（`plan` 为 `None`） |
| `providers::agy` | 调用本地 `agy usage --json`（可自定义二进制路径），解析分组模型桶及扁平兼容格式，标注周期时长并按 `show_claude_pool` 过滤 `Claude/GPT` 共享池（全被过滤时输出空窗口集且不污染峰值）；按常见路径提取可选套餐标签 |
| `providers::opencode` | 采用三级降级策略获取 OpenCode 用量（详见下方流程），在 Go 订阅态标注 5h/每周/每月窗口周期并提取或默认 `Go` 套餐标签，在本地 SQLite 降级态按今日/7日预算换算百分比（`plan` 为 `None`） |
| `providers::glm` / `kimi` / `minimax` / `openkodo` / `commandgo` | 实现 5 个 API Key 原生模式内置数据源，各自负责区域/自定义地址解析、端点请求与平台响应解析，统一输出已用百分比且清理缺失窗口 |
| `providers::claude_code` | 实现 Claude Code OAuth / 本地凭据双模式采集与内置 429 冷却门控（`Retry-After` 至少 300 秒，冷却期间跳过请求并保留上次成功快照） |
| `providers::copilot` | 实现 GitHub Copilot PAT / `gh auth token` / 本地 `hosts.json` / `apps.json` 回退凭据解析与 `premium_interactions` 额度采集 |
| `providers::gemini` | 实现 Gemini CLI OAuth / `~/.gemini/oauth_creds.json` 凭据读取与过期内存刷新，兼容分组与顶层桶并归一化模型/周期窗口 |
| `providers::generic` | `CommandProvider` 解析外部命令 stdout（支持完整 `QuotaSnapshot` JSON 或简约 JSON，均兼容可选 `plan`）。`HttpProvider` 按自定义请求头发起请求，401/403 返回 `AuthMissing`，429 返回 `RateLimited`，其他非 2xx 返回 `Error`。仅对 2xx 响应按点路径提取 `used_percent` 与可选 `reset_at`（`plan` 为 `None`） |

## 流程

### 后台采集、退避与热重载流程

```mermaid
flowchart TD
    Start["加载 config.toml"] --> Tokens{"tokens.enabled?"}
    Tokens -- 是 --> Build["build_providers (仅实例化 enabled=true)"]
    Tokens -- 否 --> Empty["空 Provider 列表 (保留 providers enabled 记忆)"]
    Build --> Reset["SnapshotStore.reset_providers (保留已有同 id 快照)"]
    Empty --> Reset
    Reset --> Spawn["为每个 Provider 启动独立轮询任务"]
    Start --> Custom["启动 custom::run: 启用的自定义源独立轮询"]
    Start --> Novel["启动主动告警评估、打工人日历刷新、小说自动翻页/防抖落盘循环"]

    Spawn --> Fetch["provider.fetch()"]
    Fetch --> Log["记录单行轮询日志（结果 / 耗时 / 错误原因）"]
    Log --> Update["SnapshotStore.update()（失败保留旧值）并递增 version"]
    Update --> CheckRL{"status == RateLimited?"}
    CheckRL -- 是 --> BackoffUp["退避倍数 x2 (上限 8x)"]
    CheckRL -- 否 --> BackoffReset["退避倍数重置为 1x"]
    BackoffUp --> Wait["等待退避后周期 或 refresh_notify"]
    BackoffReset --> Wait
    Wait --> Fetch

    Custom --> CustomFetch["12s 超时 / 2MB 上限请求 + 提取"]
    CustomFetch --> CustomStore["update_custom (失败保留旧值) + 脱敏日志"]

    Reset --> Watch["监听 reload_notify 或每 5s 检测 config.toml mtime"]
    Watch -->|触发重载| Abort["中止全部现有 Token 轮询任务"]
    Abort --> Start
```

### 四源全关闭空态判定流程

`SnapshotStore::content_layout(scope)` 汇总四个顶层数据源与打工人组件在指定入口（`Panel` / `Taskbar`）的可展示项：Token 总开关开启且存在 Token 快照行数、行情启用且存在自选数（任务栏仅计入 `taskbar = true`）、小说启用且对应入口显示开关开启且当前页文本非空、自定义源启用且存在启用的源数，以及打工人展板倒计时开关、独立今日已赚布局状态与任务栏显示开关（`work_panel` / `work_earned` / `work_taskbar`）。主展板在四源统计与 `work_panel`、`work_earned` 均为空时显示「暂无内容」，仅倒计时或仅今日已赚启用时改为底部渲染打工人卡片（倒计时与今日已赚独立组合）；`TrayCardView` 忽略打工人组件，四源为空即显示「暂无内容」；任务栏状态条在无任何数据源格与打工人倒计时格时生成仅占一格的紧凑「暂无内容」文本并保留悬停/右键交互；该统计同时参与布局结构指纹与高度估算。

### 主动告警触发与投递流程

```mermaid
flowchart LR
    Store["SnapshotStore (Token 快照 / 行情报价 / market 配置)"] --> Engine["core::alerts::AlertEngine (每秒评估)"]
    Cfg["[alerts] watch (热重载重置基线)"] --> Engine
    Engine -->|有效新数据 + 阈值/短时变化 + 冷却通过| Queue["SnapshotStore.alert_events 队列 + 日志摘要"]
    Queue --> Host["GPUI 常驻通知宿主 (Notification::system())"]
    Host --> Click["点击打开设置窗口"]
```

### OpenCode 三级降级采集流程

```mermaid
flowchart TD
    OCStart["定位本地 opencode.db"] --> Cred{"存在有效未过期凭据?"}
    Cred -- 是 --> Direct["直连 /zen/go/v1/usage"]
    Cred -- 否 --> Cli["回退执行 opencode api experimental.usage.limits"]

    Direct -->|成功| GoSnap["输出 Go 三窗口快照 (5h / 每周 / 每月)"]
    Direct -->|429| RL["返回 RateLimited"]
    Direct -->|403/404 或无 usage| LocalDB["降级只读查询本地 SQLite"]
    Direct -->|401 或其他错误| Cli

    Cli -->|成功| GoSnap
    Cli -->|429| RL
    Cli -->|未订阅/无 go 数据| LocalDB
    Cli -->|401| AuthErr["返回 AuthMissing"]
    Cli -->|失败且本地 db 存在| LocalDB
    Cli -->|失败且无本地 db| Err["返回 Error"]

    LocalDB --> Agg["优先聚合 session_v2，缺失时回退 legacy message 表"]
    Agg --> LocalSnap["按日/周费用或 Token 预算换算百分比输出快照"]
```

## 关键决策

1. **统一 `QuotaProvider` Trait 与多态配置结合通用扩展**
   - 内置数据源以 Rust 原生实现确保低开销与精细容错，同时通过 `Command` 与 `Http` 两种通用 `ProviderConfig` 变体支持用户在不改动代码的前提下通过 `config.toml` 接入新平台或本地脚本。
2. **OpenCode 采用“直连 API -> 官方 CLI -> 本地只读 SQLite”三级降级**
   - 优先使用本地数据库中已存在的有效凭据直连官方接口（无子进程开销）；当凭据过期或直连失败时回退官方 CLI 以复用其自身的令牌刷新逻辑；对非 Go 订阅用户或离线场景，进一步降级到只读 SQLite 聚合（使用 `SQLITE_OPEN_READ_ONLY` 与 `busy_timeout` 避免与运行中的 OpenCode 产生写锁冲突），保证免费/按量用户也能获得有参考意义的进度条。
3. **更新检查采用常驻 `UpdateManager` 与清单直链**
   - 更新状态需在设置窗口关闭重开后保留下载进度与待安装包，且托盘菜单与 tooltip 需轻量读取发现新版本/已就绪状态，因此使用跨 `core`/`ui`/`platform` 共享的常驻 `Arc<UpdateManager>` 与递增 `revision` 快照；Release 后台检查每 1 小时自动检查并下载暂存新版本，仅后台自动下载校验就绪后按版本去重入队通知；通知由常驻隐藏 GPUI Root 宿主以 `gpui_kit::component::Notification::system()` 跨平台投递（启动早期 `set_app_identity` 按 `APP_USER_MODEL_ID` 区分 DEV/正式），点击直达设置窗「关于与更新」；下载与校验操作在独立线程运行时执行，不阻塞调度器或 GPUI 渲染线程。
4. **保留 `--probe-providers` 无 GUI 诊断入口**
   - 桌面常驻程序在 Windows 下（Debug/DEV 与 Release 非测试构建）均链接为 GUI 子系统、无控制台窗口（`all(target_os = "windows", not(test))` 启用 `windows_subsystem = "windows"`，`cargo test` 仍保留控制台输出），提供独立 CLI 探针模式可直接验证各数据源的凭据、网络与 JSON 标准化输出，便于排障而不依赖图形界面。
5. **发布采用 Draft 上传后逐件核验再公开**
   - 正式发布先以 Draft Release 上传产物、校验和与清单，通过 GitHub API 核对全部附件的数量、字节数与 SHA256 digest 后才取消草稿并同步 `latest` 标记，避免不完整或损坏的资产短暂暴露给客户端更新器。
6. **内置 Token 数据源采用按需添加与手填/本地只读凭据双模式**
   - 保持默认配置仅启用原有三个源以维持升级零打扰，其余 8 个内置平台通过设置页从固定目录按需添加，允许同平台多实例与删除，凭据保存在本地 `config.toml` 且支持 `$ENV_VAR` 占位避免强制明文；对 Claude Code / Copilot / Gemini / Command Go 支持留空时只读回退本地文件或 CLI 凭据，对上游本地文件与 SQLite 保持严格只读，绝不写回或刷新上游状态。
   - Claude Code 的 10 分钟轮询周期与 429 冷却门控（优先 `Retry-After`、至少 300 秒）在 Provider 内完成，冷却期间跳过实际 HTTP 并在已有成功快照时继续沿用旧快照，配合调度器失败保留旧值规则避免界面闪红与无意义刷接口。
7. **打工人日历按需拉取与本地隐私边界**
   - 节假日/调休日历采用本地 JSON 缓存与每周 TTL，仅在展板倒计时、任务栏倒计时或今日已赚任一启用时请求公开年度接口且仅传年份，失败保留有效旧缓存、无缓存回退普通双休；月薪仅保存在本机 `config.toml` 并仅用于本地今日已赚计算，不上传、不写日志、不进入任务栏或托盘悬停卡片。全部时间计算以本机 `Local` 实时求值，状态跨日、重启与唤醒后自然重算，不维护历史与跨夜状态。
