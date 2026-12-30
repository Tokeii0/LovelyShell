# LovelyShell 设计规范与架构契约 (`DESIGN_SPEC.md`)

> 版本：0.1.0 · 目标平台：Windows 10/11 (x86_64 MSVC) · 技术栈：Rust (Edition 2024) + CPUI 0.4.3 + `alacritty_terminal` 0.26.0 + `portable-pty` 0.9.0

---

## 1. 产品定位与核心原则

1. **经典流式下一代 Windows 终端**
   - 保持传统终端自由字符流，**100% 兼容全屏 TUI 应用**（`nvim` / `vim` / `lazygit` / `btop` / `htop` / `fzf` / `tmux` / `claude` / `codex` 等），完整支持 Alternate Screen、SGR 1006 鼠标回报、Bracketed Paste、TrueColor (24-bit RGB)、CJK 宽字符与 Windows IME 组合输入。
   - 在不破坏经典流式交互的前提下，以非侵入方式叠加现代化工作区、语义命令追踪（OSC 133/7）、日志高亮、SSH 管理、命令片段、智能历史与原生 AI 助手能力。
2. **纯简体中文界面（仅简体中文）**
   - 所有界面文案、菜单、标签、设置项、命令面板动作、右键菜单、托盘菜单、桌面通知与状态提示统一使用简洁自然的**简体中文**。
   - 仅保留行业通用专有名词与快捷键键帽（如 `SSH`、`Git`、`AI`、`OSC 133`、`WSL2`、`UTF-8`、`TOML`、`OpenAI`、`Ollama`、内置配色名 `Catppuccin` / `Tokyo Night` / `Nord` / `Rosé Pine`，以及 `Ctrl+Shift+P` 等按键标识）。

---

## 2. 界面美学铁律（STRICT UI CONSTITUTION）

**核心铁律：整体界面极致简洁，不要有多余的副标题文字，不要有防御性描述。**

所有 UI 实现与验收（含截图审核）必须严格遵守以下条目：

| 规则 | 正确示例 | 禁止示例 |
| :--- | :--- | :--- |
| **禁止副标题堆砌** | 弹窗或分区只保留主标题：`设置`、`外观`、`SSH 主机` | `设置` 下再写一行 `自定义您的终端主题、字体与快捷键偏好` |
| **禁止防御性描述与免责说明** | 直接渲染控件：`背景材质 [Mica ▾]`、`命令集成 [开]` | `注：若当前系统不支持 Mica 将自动降级为半透明背景`、`说明：CMD 不支持 OSC 133 注入` |
| **禁止大段引导/提示段落** | 紧凑标签 + 图标 + 快捷键徽章：`新建终端` `Ctrl+Shift+T` | `提示：您可以按下 Ctrl+K 呼出 AI 助手来生成或解释命令...` |
| **极简空状态** | 图标 + 2–4 字短文案 + 单一操作按钮：`暂无片段` `[+ 新建]` | 多行欢迎语、功能介绍卡片或长篇引导文案 |
| **克制的配色与留白** | 低饱和度柔和护眼色板、1px 精细分割线、轻圆角 | 高饱和荧光霓虹渐变、紫色 AI 发光特效、emoji 充当图标、无意义呼吸动画 |
| **短平快状态反馈** | `已复制`、`连接失败`、`配置已重载` | `抱歉，未能连接到 AI 接口，请检查网络或前往设置检查 API Key` |

---

## 3. 视觉风格与主题体系

### 3.1 Win11 柔和半透明视觉语言
- **圆角体系**：窗口外框 Win11 DWM 原生圆角（8px）；弹窗/命令面板/浮层卡片 8–10px；标签项/按钮/输入框 6px；徽章/快捷键键帽 4px。
- **边框与层次**：统一使用 1px 细腻边框区分表面层级（`chrome` / `surface` / `elevated` / `overlay`），避免厚重阴影。
- **透明与材质**：通过 `lovely-win` 适配 Win11 DWM `Mica` / `MicaAlt` / `Acrylic` / `None` 及窗口整体不透明度（`0.70`–`1.00`）；不支持时静默回退至纯色或半透明着色，不在界面输出降级提示。
- **字体栈**：
  - 终端等宽主字体：`Cascadia Mono` → `Cascadia Code` → `JetBrains Mono` → `Consolas`，中文回退 `Microsoft YaHei UI` / `NSimSun`。
  - UI 界面字体：`Microsoft YaHei UI` → `Segoe UI`。

### 3.2 内置主题预设
默认提供低饱和度护眼的深/浅双默认主题及 5 套主流开发配色，全部定义于 `lovely-config::theme`：

| 主题 ID | 显示名称 | 模式 | 背景基调 | 前景文字 | 强调色 |
| :--- | :--- | :---: | :---: | :---: | :---: |
| `mist-dusk`（默认深色） | **薄雾暮色** | 深色 | `#1A1D23` / Chrome `#14171C` | `#E2E6EE` | `#6EA8FE` |
| `mist-frost`（默认浅色） | **薄雾晨霜** | 浅色 | `#F6F7F9` / Chrome `#ECEFF4` | `#23272F` | `#2F6FEB` |
| `catppuccin-mocha` | Catppuccin Mocha | 深色 | `#1E1E2E` | `#CDD6F4` | `#89B4FA` |
| `catppuccin-latte` | Catppuccin Latte | 浅色 | `#EFF1F5` | `#4C4F69` | `#1E66F5` |
| `tokyo-night` | Tokyo Night | 深色 | `#1A1B26` | `#C0CAF5` | `#7AA2F7` |
| `nord` | Nord | 深色 | `#2E3440` | `#ECEFF4` | `#88C0D0` |
| `rose-pine` | Rosé Pine | 深色 | `#191724` | `#E0DEF4` | `#C4A7E7` |

每套主题完整包含：UI 语义色（`chrome_bg`, `surface_bg`, `elevated_bg`, `panel_bg`, `hover_bg`, `active_bg`, `border`, `border_focus`, `fg_primary`, `fg_secondary`, `fg_muted`, `accent`, `accent_fg`, `success`, `warning`, `error`）与终端 16 色 ANSI 调色板 + 光标色 + 选区色 + 搜索高亮色。

---

## 4. 界面布局结构（Arc / Zed 垂直标签工作区）

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ [☰] [默认工作区 ▾] [+]         pwsh · LovelyShell       [⌘][✨][◫][⊞][⚙] — □ × │  ← 极简自定义顶栏 (34px)
├──────────────────┬─────────────────────────────────────────────────────────┤
│ [工作区][片段][历史]│ [●] PS E:\LovelyShell> cargo check --workspace         │  ← 左侧可折叠侧栏 (232px)
│ [SSH]  [AI]      │     Finished `dev` profile in 1.24s                     │     + 主视口递归分屏
│ ──────────────── │ ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄ │     (含 4px 拖拽分割条)
│ 固定             │ [●] PS E:\LovelyShell> git status                       │
│  ▸ PowerShell    │     On branch main                                      │
│ ──────────────── │                                                         │
│ 标签             │                                                         │
│ ● PowerShell 7   │                                                         │
│   WSL · Ubuntu   │                                                         │
│   SSH · prod-01  │                                                         │
│                  │                                                         │
│ [+ 新建标签]      │                                                         │
├──────────────────┴─────────────────────────────────────────────────────────┤
│ 📁 E:\LovelyShell   ⎇ main *   PowerShell 7      ✓ 1.2s  120×36  UTF-8    │  ← 底部信息状态栏 (26px)
└────────────────────────────────────────────────────────────────────────────┘
```

### 4.1 顶栏（34px）
- **左区**：侧栏折叠按钮（`Ctrl+B`）、工作区下拉切换器、新建标签按钮（点击新建默认 Profile，下拉箭头选择已发现的 Shell / SSH）。
- **中区**：当前活动窗格标题（优先 OSC 0/2 标题，回退 `Shell · 目录名`），支持拖拽移动窗口与双击最大化。
- **右区**：紧凑图标按钮——命令面板（`Ctrl+Shift+P`）、AI 快捷栏（`Ctrl+K`）、左右分屏、上下分屏、广播输入指示器（仅开启时高亮）、设置（`Ctrl+,`），以及自定义窗口控制按钮（最小化 / 最大化 / 关闭）。

### 4.2 左侧可折叠侧栏（默认 232px，拖拽范围 180–360px）
顶部 5 个紧凑图标切换栏（悬浮 tooltip 显示简体中文名）：
1. **工作区与垂直标签**：工作区切换/新建/重命名、固定标签区、普通垂直标签列表（显示 Shell 图标、标题/目录、命令状态点、分屏数量徽章、悬停关闭 `×`）、底部 `+ 新建标签`。支持右键菜单（固定/取消固定、重命名、复制标签、关闭其他）。
2. **命令片段（Snippets）**：搜索框、标签过滤、片段列表，悬停快捷操作（插入到当前终端 / 直接执行 / 编辑 / 删除）、`+ 新建`。
3. **智能历史（Smart History）**：跨会话命令历史，模糊过滤，展示退出状态点、耗时、工作目录短名，点击插入或回车执行。
4. **SSH 主机**：自动读取 `~/.ssh/config` 与应用自定义主机合并展示，搜索过滤、一键新标签启动原生 `ssh.exe`、`+ 新建` / 编辑 / 删除。
5. **AI 对话**：流式多轮对话列表、代码块一键操作（`复制` / `插入` / `执行`）、顶部紧凑开关 `上下文`（携带当前窗格目录/Shell/近期输出）与 `清空`、底部输入框。

### 4.3 主终端视口与浮层
- **递归分屏**：支持任意层级的水平/垂直拆分、拖拽分割线调整比例、窗格缩放（`Ctrl+Shift+Z`）与广播输入（`Ctrl+Shift+B`）。
- **OSC 133 左侧命令槽（Gutter，~16px）**：每条已追踪命令首行左侧绘制极简状态圆点（运行中强调色、退出码 0 柔和绿、非 0 柔和红）；点击弹出紧凑动作菜单：`复制命令`、`复制输出`、`重新执行`、`AI 诊断`（仅失败命令）。
- **窗格内实时正则搜索条（`Ctrl+Shift+F`）**：右上角浮层，包含输入框、正则 `.*`、大小写 `Aa`、计数 `2/14`、上/下跳转、`×`。
- **AI 行内命令浮层（`Ctrl+K`）**：视口上方居中紧凑胶囊；模式切换 `生成` / `解释`；流式生成预览卡片附带 `执行`（Enter）、`插入`（Tab）、`复制`、`取消`（Esc）。
- **全屏浮层**：命令面板（`Ctrl+Shift+P`）与设置弹窗（`Ctrl+,`）。

### 4.4 底部状态栏（26px）
- **左侧**：当前工作目录（OSC 7，点击复制或右键在资源管理器打开）、Git 分支与脏状态（`main * +1`）、当前 Shell Profile 标签。
- **右侧**：上条命令退出状态与耗时（如 `✓ 0.4s` / `✗ 1 · 2.1s`，失败时点击直接触发 AI 诊断）、`广播中` / `缩放中` 徽章（仅激活时显示）、终端行列尺寸（`120×36`）、编码（`UTF-8`）。

---

## 5. 全功能规格清单

1. **分屏与会话管理**
   - 递归二叉分屏树（水平/垂直拆分、关闭窗格、方向键切换焦点、拖拽调节比例）。
   - 窗格缩放（`Ctrl+Shift+Z`）、同标签广播输入（`Ctrl+Shift+B`）。
   - 工作区与会话持久化（`session.json`）：退出时保存工作区、标签顺序、固定状态、分屏树及比例、Profile ID、最后 CWD，下次启动自动恢复（可在设置中开关）。
2. **零侵入 OSC 133 / OSC 7 Shell 集成**
   - 按 Profile 独立开关（`shell_integration: bool`，默认开启），临时初始化脚本写入 `%TEMP%\lovelyshell-init\`，**绝不修改用户 `$PROFILE` / `.bashrc` / `.zshrc`**，且完整加载用户原有配置。
   - 支持 PowerShell 7 (`pwsh.exe`)、Windows PowerShell 5.1 (`powershell.exe`)、Git Bash (`bash.exe`)、WSL2 (`wsl.exe`)；`cmd.exe` 自动静默回退为经典模式。
   - 能力：命令边界追踪（A/B/C/D）、退出码、起止耗时、命令文本与输出切片采集、上/下条命令跳转（`Ctrl+Up` / `Ctrl+Down`）、复制命令输出、长命令后台完成通知。
3. **智能 Ctrl+Click 链接与路径跳转**
   - 识别 HTTP/HTTPS URL、Windows 绝对路径（`C:\dir\file.rs:42:10`）、相对路径（基于当前窗格 CWD 校验存在性）、WSL 路径（`/home/...` 映射为 `\\wsl$\<distro>\...`）及 `file:line:col`。
   - 按住 `Ctrl` 悬停时显示下划线高亮与手型光标；点击调用默认浏览器/编辑器或系统打开。
4. **实时正则搜索与日志语法高亮**
   - 搜索基于 `alacritty_terminal` 网格+回滚缓冲区实时高亮全部匹配项与当前焦点匹配项。
   - 日志高亮支持用户自定义正则规则（默认内置 `ERROR/FATAL`、`WARN`、`INFO`、`DEBUG`、ISO 时间戳、HTTP 4xx/5xx、JSON 键名、IPv4/URL 等）；进入 `ALT_SCREEN` 全屏 TUI 时自动暂停，不污染 TUI 配色。
5. **Windows Shell 自动发现**
   - 启动时自动扫描：`pwsh.exe`（PATH 及 Program Files）、`powershell.exe`、`cmd.exe`、WSL2 发行版（`wsl.exe -l -q`，正确处理 UTF-16LE 输出）、Git Bash（注册表与常见安装目录）、`nu.exe`（NuShell）。
6. **Windows 桌面增强（`lovely-win`）**
   - 单实例（二次启动将目录/命令参数转发至已运行主实例并唤起窗口）。
   - 系统托盘图标与简体中文菜单（显示/隐藏、新建标签、设置、退出）。
   - Quake 全局快捷键（默认 ``Ctrl+` ``）快速滑出/隐藏主窗口。
   - 后台长命令完成桌面通知（窗格未聚焦且命令耗时 ≥ `notify_threshold_secs`，默认 10 秒）。
7. **SSH 主机管理**
   - 自动解析 `%USERPROFILE%\.ssh\config` 中的 `Host` 条目，并支持在应用配置中新增/编辑/收藏自定义主机；连接时直接启动 Windows 原生 `ssh.exe`（兼容 OpenSSH 密钥、Agent、ProxyJump）。
8. **AI 原生能力套件（`lovely-ai`）**
   - OpenAI 兼容接口（`/v1/chat/completions` SSE 流式）与 Ollama（`/api/chat` 或 OpenAI 兼容端点），使用纯 Rust TLS（`ureq` + `rustls`/`ring`），零 OpenSSL/Perl 外部依赖。
   - `Ctrl+K` 自然语言转命令 / 命令解释；OSC 133 失败命令一键诊断与修复建议；侧栏流式对话（支持附带当前窗格上下文）。
9. **配置系统与双向热重载（`lovely-config`）**
   - 配置目录：若可执行文件同目录存在 `portable` 标记文件则使用 `<exe_dir>\portable-data\`，否则使用 `%APPDATA%\LovelyShell\`。
   - `config.toml` 为单一事实来源：GUI 设置修改原子写回 TOML；外部编辑器保存 `config.toml` 后通过 `notify` 防抖热重载并即时刷新界面。
   - 快捷键默认对齐 Windows Terminal / VS Code 习惯，支持全量自定义。

---

## 6. 默认快捷键映射（Windows Terminal / VS Code 习惯）

| 动作 ID (`Action`) | 默认快捷键 | 中文名称 |
| :--- | :--- | :--- |
| `NewTab` | `Ctrl+Shift+T` | 新建标签 |
| `ClosePaneOrTab` | `Ctrl+Shift+W` | 关闭窗格 |
| `NextTab` / `PrevTab` | `Ctrl+Tab` / `Ctrl+Shift+Tab` | 下一个/上一个标签 |
| `SwitchTab(1..9)` | `Ctrl+1` .. `Ctrl+9` | 切换至指定标签 |
| `SplitHorizontal` | `Alt+Shift+Plus` | 左右分屏 |
| `SplitVertical` | `Alt+Shift+Minus` | 上下分屏 |
| `FocusPaneDir` | `Alt+Arrow` | 切换焦点窗格 |
| `ToggleZoomPane` | `Ctrl+Shift+Z` | 缩放窗格 |
| `ToggleBroadcast` | `Ctrl+Shift+B` | 广播输入 |
| `ToggleSidebar` | `Ctrl+B` | 切换侧栏 |
| `OpenCommandPalette` | `Ctrl+Shift+P` | 命令面板 |
| `OpenSearch` | `Ctrl+Shift+F` | 搜索 |
| `OpenAiInline` | `Ctrl+K` | AI 快捷命令 |
| `OpenSettings` | `Ctrl+,` | 设置 |
| `Copy` / `Paste` | `Ctrl+Shift+C` / `Ctrl+Shift+V` | 复制 / 粘贴 |
| `PrevCommand` / `NextCommand` | `Ctrl+Up` / `Ctrl+Down` | 上一条/下一条命令 |
| `ZoomIn` / `ZoomOut` / `ZoomReset` | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 放大/缩小/重置字号 |
| `ToggleQuake`（全局） | ``Ctrl+` `` | 唤出/隐藏终端 |

---

## 7. 多 Crate 依赖图与职责划分

### 7.1 无环依赖图（DAG）

```text
                ┌───────────────┐
                │ lovely-config │  (独立：配置/主题/键位/片段/SSH/热重载)
                └───────┬───────┘
         ┌──────────────┼──────────────┐
         ▼              ▼              ▼
  ┌─────────────┐ ┌───────────┐ ┌────────────┐
  │ lovely-term │ │ lovely-ai │ │ lovely-win │
  └──────┬──────┘ └─────┬─────┘ └─────┬──────┘
         └──────────────┼─────────────┘
                        ▼
                 ┌─────────────┐
                 │  lovely-ui  │  (CPUI 0.4.3 视图/画布/状态管理/交互)
                 └──────┬──────┘
                        ▼
                 ┌─────────────┐
                 │ lovely-app  │  (bin: lovelyshell，装配与入口)
                 └─────────────┘
```

### 7.2 已锁定的工作区依赖版本（`Cargo.toml`）

| 类别 | Crate | 版本与关键特性 |
| :--- | :--- | :--- |
| UI 框架 | `cpui`, `cpui-desktop`, `cpui-notify`, `cpui-icons`, `cpui-test` | `0.4.3`（`cpui` 启用 `png`） |
| 终端内核 | `alacritty_terminal`, `portable-pty`, `vte` | `0.26.0`, `0.9.0`, `0.15.0` (`std`, `ansi`) |
| 并发与文本 | `parking_lot`, `unicode-width`, `regex` | `0.12.5`, `0.2.2`, `1.13.2` |
| 配置与工具 | `serde`, `serde_json`, `toml`, `notify`, `directories`, `chrono`, `uuid` | `1.0.230`, `1.0.157`, `1.2.3`, `8.2.2`, `6.0.0`, `0.4.46`, `1.30.0` |
| AI HTTP | `ureq` | `2.12.1`（`default-features = false`, `["tls", "gzip", "json"]`，纯 Rust `rustls+ring`） |
| Windows | `windows-sys` | `0.59`（与 `cpui`/`alacritty_terminal` 共享同一版本，零重复编译） |
| 日志与错误 | `tracing`, `tracing-subscriber`, `thiserror`, `anyhow` | `0.1.45`, `0.3.24`, `2.0.27`, `1.0.105` |

---

## 8. 跨 Crate 核心接口契约（Wave 2 并行开发协议）

> 各 crate 在不破坏下列公开边界类型语义的前提下自由组织内部子模块；如需扩展字段请保持向后兼容（`#[serde(default)]` 与 builder/辅助方法）。

### 8.1 `lovely-config`
- **路径与持久化 (`paths`, `store`)**：
  - `AppPaths::resolve() -> AppPaths`：自动检测便携模式（`<exe_dir>/portable`）或 `%APPDATA%\LovelyShell`，提供 `config_file()`, `session_file()`, `history_file()`, `snippets_file()`, `logs_dir()`。
  - `ConfigManager`：封装加载、校验、原子保存（写 `.tmp` 后 rename）、以及 `notify` 文件监控（带防抖，推送 `ConfigEvent::Reloaded(AppConfig)` / `ConfigEvent::Error(String)`）。
- **核心配置模型 (`model`)**：
  - `AppConfig`（全字段 `#[serde(default)]`）：`appearance: AppearanceConfig`, `terminal: TerminalConfig`, `window: WindowConfig`, `profiles: Vec<ShellProfile>`, `default_profile_id: Option<String>`, `keybindings: Vec<KeybindingEntry>`, `log_highlights: Vec<LogHighlightRule>`, `ssh_hosts: Vec<SshHostEntry>`, `ai: AiConfig`, `notifications: NotificationConfig`。
  - `AppearanceConfig`：`theme_id: String`（默认 `"mist-dusk"`）, `backdrop: BackdropMode` (`Mica` | `MicaAlt` | `Acrylic` | `None`), `window_opacity: f32`（`0.70..=1.0`, 默认 `0.94`）, `font_family: String`（默认 `"Cascadia Mono"`）, `cjk_font_family: String`（默认 `"Microsoft YaHei UI"`）, `font_size: f32`（默认 `13.5`）, `line_height: f32`（默认 `1.28`）, `sidebar_width: f32`（默认 `232.0`）, `sidebar_visible: bool`（默认 `true`）, `inactive_pane_dim: f32`（默认 `0.12`）。
  - `TerminalConfig`：`scrollback_lines: usize`（默认 `10_000`）, `cursor_style: CursorStyle` (`Bar` | `Block` | `Underline`), `cursor_blink: bool`, `copy_on_select: bool`, `right_click_paste: bool`, `shell_integration_default: bool`（默认 `true`）, `log_highlight_enabled: bool`（默认 `true`）, `restore_session: bool`（默认 `true`）。
  - `ShellProfile`：`id`, `name`, `shell_kind: ShellKind` (`Pwsh` | `PowerShell5` | `Cmd` | `Wsl` | `GitBash` | `NuShell` | `Custom`), `program`, `args`, `working_dir: Option<String>`, `env: BTreeMap<String, String>`, `shell_integration: bool`, `icon: String`, `auto_discovered: bool`。
  - `AiConfig`：`provider: AiProvider` (`OpenAiCompatible` | `Ollama`), `base_url: String`, `api_key: String`, `model: String`, `temperature: f32`, `include_terminal_context: bool`, `max_context_lines: usize`。
  - `LogHighlightRule`：`id`, `name`, `pattern`, `enabled`, `fg: Option<String>`, `bg: Option<String>`, `bold: bool`, `whole_line: bool`。
  - `SnippetEntry`、`HistoryEntry`、`SshHostEntry`、`SessionState`（含 `WorkspaceState`、`TabState`、`SplitNodeState`）。
- **主题库 (`theme`)**：
  - `ThemePalette`（含 RGB/RGBA 颜色工具方法与 ANSI 16 色表）、`builtin_themes() -> Vec<ThemePalette>`、`resolve_theme(id: &str) -> ThemePalette`。
- **快捷键 (`keybindings`)**：
  - `KeyAction` 枚举、`KeyChord`（解析 `"Ctrl+Shift+P"` 等）、`KeybindingMap::match_chord(&self, chord) -> Option<KeyAction>`。

### 8.2 `lovely-term`
- **会话引擎 (`session`)**：
  - `PaneId(Uuid)`、`TerminalSession`：封装 `alacritty_terminal::Term`（受 `parking_lot::Mutex` 保护）+ `portable-pty` 子进程与读写线程 + OSC 133/7/633 流式拦截器。
  - 构造：`TerminalSession::spawn(profile, cols, rows, options, wakeup_cb: Arc<dyn Fn(TermWakeupEvent) + Send + Sync>) -> Result<Self>`。
    - `wakeup_cb` 在后台 PTY 读线程收到输出、标题变化、命令开始/结束、CWD 更新、铃声或进程退出时调用，用于零轮询唤醒 CPUI 主循环重绘。
  - 核心方法：`write_bytes(&self, bytes: &[u8])`、`send_paste(&self, text: &str)`（自动识别 `BRACKETED_PASTE`）、`resize(&self, cols: u16, rows: u16)`、`scroll_display(&self, delta_lines: i32)`、`scroll_to_bottom(&self)`、`kill(&self)`、`snapshot(&self) -> TerminalSnapshot`、`is_alt_screen(&self) -> bool`。
- **渲染快照契约 (`snapshot`)**：
  - `TerminalSnapshot`：解耦 `lovely-ui` 与 `alacritty_terminal` 内部锁；包含 `cols`, `rows`, `display_offset`, `history_size`, `cursor: CursorSnapshot`, `cells: Vec<RenderCell>`（行优先，含字符、前景/背景 `TermColor`、样式位flags、宽字符标记、是否处于选区、是否命中搜索高亮、是否被日志规则着色）、`gutter_marks: Vec<GutterCommandMark>`、`mode_flags`。
- **语义命令追踪 (`osc`)**：
  - `OscInterceptor`：按字节流状态机在送入 `alacritty_terminal` 前解析 OSC 133 (A/B/C/D)、OSC 7 (`file://...`)、OSC 633；维护 `Vec<CommandRecord>`（绝对行号范围、命令文本、开始/结束时间、退出码、输出文本采集），支持 `prev_command_line()` / `next_command_line()` / `copy_command_output(id)`。
- **零侵入 Shell 注入 (`shell_integration`)**：
  - `prepare_launch(profile: &ShellProfile) -> LaunchSpec`：根据 `ShellKind` 与 `profile.shell_integration` 生成位于 `%TEMP%\lovelyshell-init\` 的临时脚本与启动参数，保留用户原配置并静默处理 `Cmd`。
- **选区、搜索、链接、高亮与输入编码**：
  - `search`：`SearchState`（实时正则搜索，返回所有可见/缓冲匹配与上/下跳转）。
  - `links`：`detect_link_at(line_text, col, cwd, wsl_distro) -> Option<DetectedLink>`（URL / Win 路径 / WSL 路径 / `file:line:col`）。
  - `highlight`：`LogHighlighter`（预编译 `Vec<LogHighlightRule>`，对非 `ALT_SCREEN` 行输出字符区间着色）。
  - `input`：`encode_key(...) -> Option<Vec<u8>>`、`encode_mouse_sgr(...) -> Option<Vec<u8>>`。
  - `git`：`GitStatusMonitor`（后台轻量轮询/按 CWD 变更查询 `git status --porcelain=v2 --branch`，绝不阻塞 UI 线程）。
- **递归分屏树模型 (`split`)**：
  - `SplitAxis` (`Horizontal` | `Vertical`)、`SplitNode` (`Leaf(PaneId)` | `Split { axis, ratio, first, second }`)，提供 `split_pane`, `close_pane`, `resize_ratio`, `neighbor_in_direction`, `layout_rects(bounds) -> Vec<(PaneId, RectF)>` 与分割条命中矩形计算。

### 8.3 `lovely-ai`
- **统一客户端 (`client`)**：
  - `AiClient`（线程安全，内部使用 `ureq::Agent`），支持 `OpenAiCompatible` 与 `Ollama`。
  - 流式事件：`AiStreamEvent` (`Delta(String)` | `Done` | `Error(String)`)，通过 `std::sync::mpsc::Receiver<AiStreamEvent>` + 可选 `on_event: Arc<dyn Fn() + Send + Sync>` 唤醒回调驱动 UI 实时增量渲染，支持 `CancellationFlag` (`Arc<AtomicBool>`) 随时取消请求。
- **三大场景接口 (`prompts`, `tasks`)**：
  - `generate_or_explain_command(config, mode: InlineAiMode, input, ctx: TerminalContext, wakeup) -> AiRequestHandle`（`Ctrl+K`）。
  - `diagnose_failed_command(config, record: FailedCommandContext, wakeup) -> AiRequestHandle`（OSC 133 失败命令诊断与修复建议）。
  - `stream_chat(config, messages: &[ChatMessage], ctx: Option<TerminalContext>, wakeup) -> AiRequestHandle`（侧栏对话）。
- **安全与隐私**：
  - 仅在用户主动触发或显式开启“上下文”时收集当前目录、Shell 名称与截断后的最近输出，不在后台静默上传终端内容。

### 8.4 `lovely-win`
- **Win11 DWM 与窗口外观 (`dwm`)**：
  - `apply_window_appearance(hwnd: isize, dark_mode: bool, backdrop: BackdropMode, opacity: f32)`：设置 Win11 圆角（`DWMWA_WINDOW_CORNER_PREFERENCE`）、暗色标题栏标志（`DWMWA_USE_IMMERSIVE_DARK_MODE`）、背景材质（`DWMWA_SYSTEMBACKDROP_TYPE`）与分层窗口不透明度；所有失败静默回退并仅写入 `tracing::debug!`。
- **Shell 自动发现 (`discovery`)**：
  - `discover_shells() -> Vec<ShellProfile>`：发现 `pwsh`、`powershell`、`cmd`、WSL2 发行版、Git Bash、`nu`，生成稳定 ID 以便与用户自定义 Profile 合并。
  - `parse_ssh_config() -> Vec<SshHostEntry>`：解析 `%USERPROFILE%\.ssh\config`。
- **桌面集成 (`desktop`)**：
  - 基于 `cpui-desktop` 0.4.3 封装：`SingleInstanceGuard`（含二次启动参数回传）、`TrayManager`（托盘图标与简体中文菜单事件）、`GlobalHotkeyManager`（Quake 快捷键 ``Ctrl+` ``）、窗口显示/隐藏与置顶切换。
- **系统通知 (`notify`)**：
  - 基于 `cpui-notify` 0.4.3 封装：`send_command_finished_toast(title, body, pane_id)`，支持点击通知激活主窗口并定位到对应标签/窗格。
- **系统打开 (`shell_open`)**：
  - `open_url_or_path(target: &str)`、`reveal_in_explorer(path: &Path)`。

### 8.5 `lovely-ui`
- **顶层状态与控制器 (`app_state`)**：
  - `LovelyAppState`：汇总 `ConfigManager`、`Vec<Workspace>`、分屏布局、当前侧栏视图、命令面板/搜索栏/AI 浮层/设置弹窗状态、历史与片段缓存、活动 AI 流接收器与后台唤醒队列。
- **核心 UI 模块**：
  - `titlebar`：极简自定义顶栏与窗口拖拽/控制按钮。
  - `sidebar`：可折叠侧栏（工作区垂直标签、片段、智能历史、SSH 主机、AI 对话）。
  - `terminal_view`：CPUI `Canvas` 自绘等宽终端画布（背景、选区、搜索匹配、日志着色、字符与 CJK 宽字、光标、OSC 133 左侧命令槽圆点与弹窗、Ctrl+Click 链接悬停高亮、IME 与键盘/鼠标事件转发）。
  - `split_view`：递归分屏布局与 4px 拖拽分割条、缩放与广播视觉态。
  - `statusbar`：底部状态栏（CWD、Git、Shell、退出状态与耗时、维度、编码）。
  - `overlays`：命令面板（`Ctrl+Shift+P`）、窗格搜索条（`Ctrl+Shift+F`）、AI 行内浮层（`Ctrl+K`）、设置弹窗（`Ctrl+,`，双向联动 `config.toml`）。
- **测试支撑**：暴露无头驱动入口供 `cpui-test` 0.4.3 执行交互测试与全窗口 PNG 截图验证。

### 8.6 `lovely-app`（二进制 `lovelyshell`）
- 初始化 `tracing-subscriber` 日志与 `AppPaths`。
- 协调单实例检查、配置加载与自动发现 Shell 合并、会话恢复、`cpui-desktop` 托盘/全局快捷键、`cpui-notify` 通知通道。
- 启动 `cpui::App` 主事件循环，在窗口创建后通过 `lovely-win::apply_window_appearance` 应用 Win11 材质与圆角，并将跨线程 `wakeup` 回调绑定到 CPUI 唤醒机制。

---

## 9. 并发模型与性能预算

- **零轮询事件驱动**：PTY 读线程、Git 状态查询、配置文件监控（`notify`）、AI SSE 流线程均运行在独立 `std::thread` 中，结果通过 `std::sync::mpsc` 通道投递并触发 CPUI 唤醒，空闲时 CPU 占用趋近于 0%。
- **无锁/短锁渲染**：终端画布每帧仅持锁一次生成 `TerminalSnapshot`（微秒级），随后的 CPUI 软件光栅化完全不阻塞 PTY 字节吞吐。
- **构建优化**：`Cargo.toml` 中对 `cpui` 与 `cpui-render` 启用 `profile.dev.package.*.opt-level = 2`，保证开发与测试期软件渲染依然丝滑流畅。
