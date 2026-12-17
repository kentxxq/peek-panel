# AGENTS.md

本文件面向在 `peek-panel` 仓库内协作的 AI Agent 与开发者，提供项目导航、模块边界约束与设计文档维护规范。项目整体架构由 [docs/design/architecture.md](docs/design/architecture.md) 维护，本文件不重复架构细节。

## 项目概览

- **项目名称**：`peek-panel`（Rust Edition 2024）
- **定位**：轻量级桌面 AI 编程工具额度/用量悬浮监控面板，提供桌面悬浮展板、系统托盘/菜单栏悬停卡片、Windows 任务栏内联状态条与独立设置窗口。
- **核心技术栈**：`gpui-kit`（单套 GPUI 0.3、Base Root、组件库与资源主题）+ `tokio` + `reqwest` + `rusqlite` + `serde`/`toml`；平台壳层在 Windows 使用 `windows` crate，在 macOS 使用 `objc2` / `objc2-app-kit`。
- **构建、运行与打包说明**：见 [README.md](README.md)。

## 文档导航

设计文档遵循单一事实来源原则，仅维护**当前有效设计**：

- [docs/design/architecture.md](docs/design/architecture.md)：整体架构、子系统边界、模块依赖方向、核心数据流、线程与并发模型、全局架构决策。
- [docs/design/providers-and-scheduling.md](docs/design/providers-and-scheduling.md)：核心领域模型、配置持久化与热重载、数据源抽象与内置/扩展实现规则、后台轮询调度与退避、版本更新检查。
- [docs/design/desktop-overlay-and-platform.md](docs/design/desktop-overlay-and-platform.md)：悬浮展板交互状态机、点击穿透与靠边吸附规则、Windows/macOS 壳层适配、GPUI 视图与动画机制。

> `docs/design/` 记录系统当前是什么、如何工作；`docs/notes/` 仅在确有长期历史取舍背景需要留存时按需创建，不主动写入开发日志或实现过程。

## 代码目录映射

| 路径 | 职责 | 对应设计文档 |
| --- | --- | --- |
| `src/main.rs` | 应用启动装配、CLI `--probe-providers` 诊断分支、窗口创建与单例设置窗监听 | `docs/design/architecture.md` |
| `src/core/` | 领域模型、TOML 配置、后台轮询调度与快照仓库、GitHub Release 更新检查 | `docs/design/providers-and-scheduling.md` |
| `src/providers/` | `QuotaProvider` 统一抽象、内置数据源（Codex / Antigravity / OpenCode）与通用扩展（Command / HTTP） | `docs/design/providers-and-scheduling.md` |
| `src/platform/` | 跨线程 `UiRuntimeState`、布局尺寸估算与实测缓存、Windows/macOS 平台壳层适配 | `docs/design/desktop-overlay-and-platform.md` |
| `src/ui/` | GPUI 视图（主展板、托盘悬停卡片、设置主窗口）与公共视觉组件 | `docs/design/desktop-overlay-and-platform.md` |
| `scripts/` | 零 npm 依赖的发布校验、产物暂存与 Release 发布脚本 | `docs/design/providers-and-scheduling.md` |
| `packaging/` | Windows MSI（WiX v5 源码与中文向导文案）与 macOS DMG（dmgbuild 配置与背景图）安装包资源 | `docs/design/providers-and-scheduling.md` |

## 架构与修改边界

### 模块依赖红线

1. **单向分层**：`ui` 只能通过 `platform` 暴露的跨平台接口与 `UiRuntimeState` 协作，禁止在 `src/ui/` 中直接引入 Win32 或 AppKit API。
2. **领域与平台隔离**：`src/core/` 与 `src/providers/` 不得依赖 `src/platform/` 或 `src/ui/`。
3. **跨平台条件编译**：任何平台特有依赖与逻辑必须收口在 `src/platform/windows/` 或 `src/platform/macos/` 下并通过 `#[cfg(target_os = ...)]` 隔离；通用契约放在 `src/platform/mod.rs`。
4. **只读外部数据**：数据源对第三方工具的本地文件（如 `~/.codex/auth.json`、`opencode.db`）严格保持只读，不得写入或修改上游工具状态。
5. **非激活浮窗原则**：主展板与托盘悬停卡片不得抢占前台焦点，也不得破坏点击穿透语义；Windows 侧展开/收起过渡应维持固定透明画布避免频繁重建 SwapChain。

### 设计文档同步规则

1. 进行实质性功能或结构改动前，先阅读对应的 `docs/design/` 文档，并与实际代码核对是否存在偏差；发现偏差时应明确指出，不擅自假设某一方正确。
2. 改动影响系统行为、架构、接口契约、数据模型、模块职责、数据流或关键设计决策时，必须在同一次变更中同步更新对应设计文档；纯内部实现调整不改设计文档。
3. 未经用户同意，不自动新增新的子系统设计文档或 `docs/notes/` 文件。
4. 设计文档抽象层级应高于代码，不记录函数级调用顺序、局部算法伪代码或临时状态；同一事实仅在权威文档维护一处，其余位置以引用关联。

## 协作与安全规范

- **回复与文档语言**：统一使用中文编写文档与注释（必要时附英文术语对照）。
- **MVP 原则**：仅实现必要变更，不擅自扩张需求范围。
- **禁止自动执行的操作**（除非用户明确要求）：
  - 启动程序；
  - 执行格式化（如 `cargo fmt`）；
  - 执行构建（如 `cargo build` / `cargo check`）；
  - 编写测试代码。
- **敏感信息处理**：文档、示例配置或脚本中不得出现真实凭据、密钥或私有地址，统一使用 `fake_key`、`fake_secret`、`fake_url`、`fake_token` 或 `REPLACE_ME` 等占位符。
- **临时文件**：临时脚本与调试中间产物统一放在根目录 `debug/`（已被 `.gitignore` 忽略），并使用带辨识度的前缀（如 `tmpfile-AI-xxxx`）。
- **进程清理**：命令执行结束后不得遗留挂起子进程或占用资源。
