# Type2translate

一款轻量、低延迟的 Windows 实时打字翻译与查词悬浮窗助手，支持 **中文输入法（IME）上屏即时捕获**、**紧跟输入光标（Caret）**、**单词查词 + 句子翻译自动分流**、**一键智能替换上屏** 以及 **免费接口 + 大模型 API 双模切换**。

仓库同时提供 **Rust 原生 Win32 版（主力推荐，单文件仅 ~2.8 MB）** 与 **Python + PyQt6 原型版**。

---

## 核心特性

- **中文输入法（IME）上屏实时捕获**：基于 Windows UI Automation (`IUIAutomation`)，自动跳过未上屏拼音组合串（如 `ce'shi`），候选词一上屏即刻触发。
- **单词查词 + 句子翻译双流自动分派**：
  - 输入单个英文词或 1–4 字中文词 → 自动走 **有道词典免 Key 接口**，展示蓝色 `词典` 徽章、**美/英音标**与多条核心释义（中文查词也会自动补全译出英文单词的音标）。
  - 输入短语或句子 → 自动走当前翻译引擎。
- **多引擎免 Key / 大模型自由切换**：
  - **Edge / Bing 免费**（默认，国内直连稳定，免 Key）
  - **Google 免费**（3 级端点自动降级防 429）
  - **OpenAI 兼容 API**（支持 DeepSeek / Qwen / OpenAI / 本地 Ollama）
- **智能分层一键替换上屏**：
  - 默认热键 **双击 Alt（`Alt+Alt`）**（纯净双击检测，自动忽略 `Alt+Tab` 与长按重复；支持在设置中切换为双击 Ctrl、`Ctrl+Shift+Space`、`Alt+Space`、`Alt+R`、`Alt+Enter` 或自定义组合键）。
  - 单行/聊天输入框执行全选替换；多行编辑器（VS Code / Word / PPT / 记事本等）仅替换光标所在当前行（绝不 `Ctrl+A` 误删全文），全程自动备份并恢复原剪贴板。
- **高分屏多屏适配、开机自启 & 隐私保护**：
  - 原生 Per-Monitor V2 DPI 与多显示器（含副屏负坐标）精准定位，默认位于光标正上方避开输入法候选框，支持 **30%–100% 透明度滑块**。
  - 支持 **开机自动启动**（托盘菜单与设置窗口一键开关，写入当前用户注册表，无需管理员权限）。
  - 自动屏蔽密码框（`IsPassword`）与黑名单进程（默认屏蔽常见密码管理器）；内置智能降噪，自动跳过 URL、文件路径、代码片段与纯数字。

---

## 版本对比

| 指标 | Rust 原生 Win32 版 (`Rust version/`) | Python + PyQt6 版 (`Python version/`) |
| :--- | :--- | :--- |
| **单文件 `.exe` 体积** | **~2.8 MB** | ~55 MB |
| **冷启动速度** | **毫秒级秒开** | 3–5 秒（PyInstaller 解压） |
| **运行时依赖** | 零外部依赖（纯 Win32 + `rustls`） | 内嵌 Python + PyQt6 |
| **配置文件** | 同级目录 `config.json`（与 Python 版互通） | 同级目录 `config.json` |

---

## 快速开始

### 直接下载（推荐）
前往本仓库右侧 [Releases](../../releases) 下载最新 `Type2translate.exe`（Rust 原生单文件），双击即可运行，右下角托盘会出现蓝色「译」字图标。

### 快捷键速查
- **双击 `Alt`**（可在设置中自定义）：一键将当前译文替换上屏
- **`Alt + Q`**（可在设置中自定义）：强制提取翻译（适用于微信 PC 4.x 等关闭 UIA 的软件，以及任意划词选中文本；弹出译文后可直接双击 `Alt` 替换上屏）
- **`Alt + C`**：一键复制当前译文到剪贴板
- **`Esc`**：立即隐藏悬浮窗
- **`Ctrl + Alt + T`**：全局暂停 / 恢复实时翻译
- **托盘图标右键 / 双击**：切换引擎、翻译方向或打开 GUI 设置窗口（填写大模型 API Key、调节透明度、修改热键与黑名单）

---

## 本地编译

### Rust 原生版（推荐）
需要安装 Rust 工具链（`x86_64-pc-windows-msvc`）：
```powershell
cd "Rust version"
cargo test
.\build_exe.bat
# 产物输出至: Rust version\dist\Type2translate.exe
```

### Python 版
需要 Python 3.10+：
```powershell
cd "Python version"
pip install -r requirements.txt
python main.py
# 手动打包 exe:
.\build_exe.bat
```

### 调试模式
如需排查特定应用的 UIA 行为，可在终端加 `--debug` 参数运行：
```powershell
.\Type2translate.exe --debug
```
