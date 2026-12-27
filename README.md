# Voice Input（题目一：Windows 桌面端语音输入产品 · V1）

一款基于 **Tauri v2（Rust + React/TypeScript）** 打造的 Windows 系统级书面语语音输入工具，原生兼容 **阿里云百炼（DashScope）** 与 **OpenRouter API**。

用户在任意桌面应用中短按快捷键即可进入语音输入态，口述完成后按 `Enter` 自动整理为适合书面表达的文本并插入当前活跃输入框。

---

## 核心特性（V1 极简纯净版）

- **自定义无外框纯净窗口**：去除系统默认标题栏与硬边框，采用自定义圆角拖拽标题栏与按需 Hover 悬浮提示；未配置有效 API Key 与 Base URL 前不可启用热键，启用后关闭窗口静默驻留 Windows 系统托盘。
- **右下角圆形波纹浮窗（Floating Orb）**：无焦点（`WS_EX_NOACTIVATE`）、鼠标穿透（`WS_EX_TRANSPARENT`）、自动避开任务栏；中心为麦克风图标，外圈随实时音频振幅动态扩散同心环状波纹，并具备完整 `fade-in / fade-out` 过渡握手。
- **防冲突输入状态机**：
  - 短按热键（默认 `Alt + Space`，可选右 `Alt` / 右 `Ctrl` / `Ctrl + Shift + Space`）松开进入语音模式；
  - 语音态精准拦截 `Enter`（确认润色上屏）与 `Esc`（放弃取消），绝不透传给聊天窗或表单；
  - 绑定初始前台窗口，中途切窗自动停止并转存剪贴板；支持静音超时自动保护与剪贴板快照无损还原。
- **双服务商单 Key 全链路**：
  - **阿里云百炼**：直接配置 Base URL（支持北京 / 新加坡标准域名或业务空间专属域名，无需 Workspace ID），自动推导流式 WebSocket ASR（默认 `qwen-audio-3.1-asr-flash-message`，兼容 `fun-asr-realtime` / `paraformer-realtime-v2`）与 Qwen 润色；
  - **OpenRouter**：单 Key 统一调用 `/audio/transcriptions`（默认 `openai/gpt-4o-mini-transcribe`）与 `/chat/completions`（默认 `openai/gpt-4o-mini`），润色超时自动降级保留原文。
- **双模音频输入（无实体麦可完整闭环测试）**：Rust 层抽象 `AudioSource`，支持 **WASAPI 真实麦克风** 与 **本地 `.wav` 1x 实时帧率模拟流式音频**（仓库内置 `samples/demo_speech_16k_mono.wav`）。

---

## 目录结构

```text
voice-input/
├── crates/core/          # 跨平台核心引擎（配置、双模音频、百炼 ASR/润色、状态机与单元测试）
├── src-tauri/            # Tauri v2 桌面壳、托盘、Windows DPAPI 加密与 Win32 原生层
├── src/                  # React + TypeScript + Tailwind 前端（#/settings 与 #/orb）
├── samples/              # 默认 16kHz 单声道模拟测试音频
├── docs/                 # V1 设计与架构文档
└── .github/workflows/    # Windows .exe / .msi 自动构建工作流
```

---

## 在 Windows 本机运行与构建

### 环境要求

- Windows 10 / 11（64 位），已安装 Microsoft Edge WebView2 Runtime（Win11 自带）
- [Node.js 22+](https://nodejs.org/) 与 `pnpm`
- [Rust Toolchain](https://rustup.rs/)（含 Visual Studio C++ Build Tools）

### 开发运行

```powershell
pnpm install
pnpm tauri dev
```

### 构建 Windows 安装包（`.exe` / `.msi`）

```powershell
pnpm tauri build
```

产物位于 `src-tauri/target/release/bundle/nsis/` 与 `src-tauri/target/release/bundle/msi/`。

### 运行核心引擎单元测试

```powershell
cargo test -p voice-input-core
```

---

## 无实体麦克风调试指南

1. 在设置界面选择 **阿里云百炼**（默认已填 Base URL，支持一键切换北京/新加坡或自定义专属域名）或 **OpenRouter**，填入对应 **API Key**，并将音频输入源切换为 **「模拟音频」**（可使用自带 `samples/demo_speech_16k_mono.wav`，或换成任意口语 `.wav` 文件）。
2. 点击 **「保存并启用」**，关闭设置窗口让软件常驻右下角托盘。
3. 打开记事本、微信或 VS Code 的任意输入框，短按 `Alt + Space` 松开——右下角会淡入圆形麦克风并随模拟音频振幅扩散波纹；随后按 `Enter` 即可看到润色后的书面文本自动插入输入框。
