<div align="center">

<img src="assets/icon.png" width="108" alt="LovelyShell" />

# LovelyShell

轻量原生 Windows 终端 · 基于 Rust & CPUI

![Windows 10/11](https://img.shields.io/badge/Windows-10%20%2F%2011-5B8DEF?style=flat-square)
![Rust 1.89+](https://img.shields.io/badge/Rust-1.89%2B-8B7CE8?style=flat-square)
![CPUI 0.4.3](https://img.shields.io/badge/UI-CPUI%200.4.3-4EA898?style=flat-square)
![License AGPL-3.0](https://img.shields.io/badge/License-AGPL--3.0-6B7280?style=flat-square)

<br />

<img src="assets/preview.png" alt="LovelyShell 预览" />

</div>

## 快速开始

直接运行 `lovelyshell.exe` 即可使用，自动识别系统中的 PowerShell 7、Windows PowerShell、CMD、WSL2、Git Bash 与 NuShell；也支持在终端中传入目录直接打开新标签：

```powershell
.\target\release\lovelyshell.exe E:\Projects\MyApp
```

如需从源码编译（需 Windows 10/11 x64 与 Rust 1.89+）：

```powershell
cargo build --release --bin lovelyshell
```

## 日常怎么用

- **标签、工作区与分屏**：点顶栏 `+` 新建默认终端，点旁边 `▾` 切换不同 Shell；支持多工作区、垂直标签、任意方向分屏、缩放单窗格（`Ctrl+Shift+Z`）与广播输入（`Ctrl+Shift+B`）；左侧栏底部实时显示本机 CPU 与内存占用。
- **外观、字体与壁纸**：按 `Ctrl+,` 打开 **外观**，内置 7 套低饱和度深/浅色主题与 4 种 Win11 背景材质即时切换；`终端字体 / 中文回退 / 界面字体` 可直接搜索选择任意已安装系统字体并免重启生效；支持加载本地 `PNG / JPG / WebP` 图片作为 `整窗` 或 `仅终端` 壁纸并调节可见度与模糊度。
- **彩色命令行前缀（Prompt）**：按 `Ctrl+,` 打开 **终端 → 命令行提示符**，自带 `彩块 / 简约 / 极简 / 原生` 4 种样式与可自由定制的 **路径前缀**（快捷预设或任意文字/符号），支持 PowerShell 5.1/7、Git Bash、WSL2 与 CMD，修改后在已打开终端按一次回车即生效，无需安装 Nerd Font。
- **系统默认终端与右键菜单**：按 `Ctrl+,` 打开 **桌面 → 默认终端**，支持一键注册系统默认终端（外部命令行自动在当前窗口新建标签页托管）、一键添加/移除资源管理器右键菜单（「在 LovelyShell 中打开」及管理员模式），并可在系统 **执行别名** 中将 `wt.exe` 切换至 LovelyShell 以接管 `Win + X` 终端入口。
- **TUI 体验优化**：内置像素级矢量框线、盲文、方块与波浪诊断线，支持 Kitty 键盘协议（`Shift+Enter` 换行）、`OSC 8` 超链接，以及全屏 TUI 单 `Ctrl` 快捷键穿透与壁纸自动增强对比度。
- **流畅滚动与可拖拽滚动条**：支持悬停展开并拖拽右侧滚动条或点击轨道快速浏览历史输出，滚轮翻页跟手流畅。
- **自动更新与版本**：状态栏右下角显示当前版本，支持自动检查并在 **桌面 → 更新** 中一键下载校验更新。
- **AI 助手与报错诊断**：按 `Ctrl+K` 用自然语言生成或解释命令；命令执行失败时点击左侧红点或底部退出码徽章即可一键诊断。按 `Ctrl+,` 打开 **AI 助手**，支持 `OpenAI 兼容 / Anthropic 兼容 / Ollama`，填好地址即可自动补全接口路径（末尾加 `#` 按原样请求），支持一键 **获取模型** 与 **测试连接**。
- **顺手小功能**：`Ctrl+Shift+P` 打开命令面板；`Ctrl+Shift+F` 实时正则搜索；按住 `Ctrl` 点击输出中的网址、路径或 `file:line:col` 直接跳转打开；``Ctrl+` `` 全局随时呼出/隐藏终端；左侧栏还内置命令片段、历史记录与 SSH 主机快速连接。

## 常用快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl+Shift+P` | 命令面板 |
| `Ctrl+,` | 打开设置 |
| `Ctrl+K` | AI 生成 / 解释命令 |
| `Ctrl+Shift+F` | 终端内容搜索（支持正则） |
| `Ctrl+B` | 折叠 / 展开左侧栏 |
| `Ctrl+Shift+T` / `Ctrl+Shift+W` | 新建标签 / 关闭当前窗格 |
| `Alt+Shift+Plus` / `Alt+Shift+Minus` | 左右分屏 / 上下分屏 |
| `Alt+方向键` | 切换分屏焦点 |
| `Ctrl+Shift+Z` / `Ctrl+Shift+B` | 缩放窗格 / 广播输入 |
| `Ctrl+Up` / `Ctrl+Down` | 跳到上一条 / 下一条命令 |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | 放大 / 缩小 / 重置字号 |
| ``Ctrl+` `` | 全局呼出 / 隐藏终端 |

## 配置与便携模式

- **配置文件**：默认保存于 `%APPDATA%\LovelyShell\config.toml`，与设置界面双向热重载，手动编辑保存即时生效。
- **便携模式**：在 `lovelyshell.exe` 同级目录新建名为 `portable` 的空文件或文件夹，所有配置、历史与会话将自动存入同级 `portable-data\` 目录。
- **AI 密钥**：除写在设置界面外，也支持读取 `LOVELYSHELL_AI_API_KEY`、`OPENAI_API_KEY` 或 `ANTHROPIC_API_KEY` 环境变量。

## 开源协议

本项目基于 [GNU AGPL-3.0](LICENSE) 协议开源。
