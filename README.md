# LovelyShell

基于 Rust、CPUI 0.4.3、`alacritty_terminal 0.26.0` 与 `portable-pty 0.9.0` 构建的 Windows 原生终端模拟器。

## 核心能力

- **经典流式终端**：完整兼容 `nvim`、`lazygit`、`btop`、`fzf`、`tmux` 等全屏 TUI 应用，支持 24-bit TrueColor、CJK 宽字符、Windows IME 与 SGR 1006 鼠标回报。
- **Arc / Zed 垂直标签工作区**：可折叠左侧栏（工作区与垂直标签 / 命令片段 / 智能历史 / SSH 主机 / AI 对话，底部集成原生 CPU / 内存资源监控条）、极简无边框自定义顶栏（支持 Win11 Snap Layouts）与底部信息状态栏（CWD、Git 分支状态、Shell、上条命令耗时/退出码、行列尺寸）。
- **递归分屏与会话管理**：任意层级水平/垂直分屏、拖拽调节比例、窗格缩放（`Ctrl+Shift+Z`）、广播输入（`Ctrl+Shift+B`）及退出自动保存/恢复会话。
- **零侵入 OSC 133 / OSC 7 集成**：按配置独立开关，通过 `%TEMP%\lovelyshell-init\v1\` 临时脚本注入（不修改 `$PROFILE` / `.bashrc` / `.zshrc`），提供命令槽状态圆点、上/下命令跳转、复制输出、失败诊断与长命令后台通知；自动发现 PowerShell 7 / Windows PowerShell / CMD / WSL2 / Git Bash / NuShell。
- **内置彩色命令行提示符**：开箱即用的 Starship / Powerlevel10k 风格提示符美化器，提供 `彩块` / `简约` / `极简` / `原生` 四种样式、可自由定制的 `路径前缀`（快捷预设与任意符号/文字/Emoji）及 Git 分支、执行耗时、退出码与明暗主题自适应，支持跨 PowerShell 5.1/7、Git Bash、WSL2 Bash/Zsh 与 CMD 免重启热重载；终端画布原生矢量绘制 Powerline 分隔符、Git 分支与文件夹/时钟图标，无需额外安装 Nerd Font。
- **实时正则搜索、日志高亮与智能链接**：支持正则/大小写搜索高亮、可自定义日志高亮规则（全屏 TUI 自动暂停）、`Ctrl+Click` 打开 URL / Windows 与 WSL 文件路径（支持 `file:line:col` 跳转编辑器）。
- **原生 AI 助手**：支持 `OpenAI 兼容`、`Anthropic 兼容` 与 `Ollama` 流式协议，内置接口地址智能补全（末尾 `#` 按原样请求）、远程 `/models` 模型列表拉取与自动补全、一键 `测试连接`、`自动` 温度与思考模型 HTTP 400 容错重试，提供 `Ctrl+K` 命令生成/解释、失败命令一键诊断与侧栏多轮对话。
- **Win11 外观与桌面集成**：内置 `薄雾暮色`、`薄雾晨霜`、`Catppuccin`、`Tokyo Night`、`Nord`、`Rosé Pine` 7 套主题即时切换，内嵌自定义萌系吉祥物应用图标（`.exe` 多尺寸图标、任务栏 / Alt+Tab、系统托盘与顶栏左上角），支持 `Mica` / `Mica Alt` / `亚克力` / `纯色` 多材质连续即时切换与 DWM 圆角/不透明度、单实例与全局 Quake 唤出（``Ctrl+` ``）。
- **系统字体热重载与自定义壁纸**：枚举 Windows 已安装系统字体，支持 `终端字体` / `中文回退` / `界面字体` 三槽搜索筛选与运行期免重启热重载；支持加载自定义本地图片（`PNG` / `JPG` / `JPEG` / `WebP`）作为 `整窗` 或 `仅终端` 背景壁纸，并提供 `填充` / `适应` / `拉伸` / `平铺` 缩放模式及 `可见度`、`模糊度` 实时调节。

## 构建与运行

环境要求：Windows 10/11 (x86_64 MSVC)，Rust 1.89+。

```powershell
# 开发运行
cargo run --bin lovelyshell

# 发布构建（输出至 target\release\lovelyshell.exe）
cargo build --release --bin lovelyshell

# 运行全部测试
cargo test --workspace

# 代码静态检查
cargo clippy --workspace --all-targets -- -D warnings
```

支持传入启动目录作为参数（已运行实例会自动接管并新建标签）：

```powershell
.\target\release\lovelyshell.exe E:\Projects\MyApp
```

## 默认快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl+Shift+P` | 命令面板 |
| `Ctrl+,` | 设置 |
| `Ctrl+K` | AI 快捷命令（生成 / 解释） |
| `Ctrl+Shift+F` | 实时正则搜索 |
| `Ctrl+B` | 切换左侧栏 |
| `Ctrl+Shift+T` | 新建标签 |
| `Ctrl+Shift+W` | 关闭窗格 / 标签 |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | 下一个 / 上一个标签 |
| `Ctrl+1` .. `Ctrl+9` | 切换至标签 1–9 |
| `Alt+Shift+Plus` | 左右分屏 |
| `Alt+Shift+Minus` | 上下分屏 |
| `Alt+方向键` | 切换焦点窗格 |
| `Ctrl+Shift+Z` | 缩放窗格 |
| `Ctrl+Shift+B` | 广播输入 |
| `Ctrl+Up` / `Ctrl+Down` | 上一条 / 下一条命令（OSC 133） |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | 复制 / 粘贴（有选区时 `Ctrl+C` 亦自动复制） |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 放大 / 缩小 / 重置字号 |
| ``Ctrl+` `` | 全局唤出 / 隐藏终端（Quake 模式） |

## 配置与便携模式

- **标准模式**：配置文件与会话数据存放于 `%APPDATA%\LovelyShell\`：
  - `config.toml`：全部外观、终端、Shell、快捷键、日志高亮、AI 与桌面配置，支持与图形设置界面双向热重载。
  - `session.json`、`history.json`、`snippets.json`、`ssh_hosts.json`、`logs\lovelyshell.log`。
- **便携模式**：在 `lovelyshell.exe` 同级目录创建空文件或文件夹 `portable`，数据将自动读写至 `<exe_dir>\portable-data\`。
- **AI 密钥环境变量**：除写入 `config.toml` 外，也可通过 `LOVELYSHELL_AI_API_KEY`、`OPENAI_API_KEY` 或 `ANTHROPIC_API_KEY` 提供。

## 工作区结构

- `crates/lovely-config`：配置模型、主题调色板、快捷键映射、持久化存储与 TOML 热重载。
- `crates/lovely-term`：终端模拟器（`alacritty_terminal` + `portable-pty`）、OSC 133/7、搜索、日志高亮、链接解析、Git 状态与递归分屏树。
- `crates/lovely-ai`：OpenAI 兼容 SSE、Anthropic 兼容 Messages SSE 与 Ollama NDJSON 流式客户端、模型发现与连接测试。
- `crates/lovely-win`：Win11 DWM 外观、原生 CPU/内存监控、Shell/SSH 自动发现、单实例、系统托盘、全局快捷键与桌面通知。
- `crates/lovely-ui`：CPUI 0.4.3 界面组件、终端画布、分屏视图、壁纸渲染缓存、命令面板、设置弹窗与 `LovelyApp` 控制器。
- `crates/lovely-app`：`lovelyshell.exe` 入口与端到端 `cpui-test` 集成测试。
