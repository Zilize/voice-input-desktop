# 桌面端语音输入产品（题目一）V1 设计与架构文档

## 1. 产品目标与 V1 范围

本产品是一款运行在 Windows 上的系统级语音输入工具。用户在任意桌面应用中短按全局快捷键即可进入语音输入态，口述完成后按 `Enter` 退出，系统将语音实时转写并整理为书面表达，直接插入当前活跃的输入框。

V1 定位为极简纯净版，集中打磨核心输入闭环的响应速度、稳定性、无焦点悬浮交互与防冲突保护。

| 分类 | 内容 |
| --- | --- |
| 目标平台 | 仅 Windows 10 / 11（64 位） |
| 技术栈 | Tauri v2（Rust 后端 + React / TypeScript 前端） |
| 识别与润色 | 阿里云百炼（DashScope）一站式流式 ASR + Qwen 书面语润色 |
| V1 核心能力 | 纯净设置与引导页、托盘静默常驻、全局热键与 `Enter`/`Esc` 拦截、右下角圆形波纹悬浮窗、双模音频源（真实麦克风 + 音频文件模拟流式输入）、防冲突保护、剪贴板保护式上屏 |
| 留待 V2 能力 | 按活跃应用自动切换语气、个人专有词典与热词管理、选中文本语音指令改写、多云端/本地离线模型切换、完整历史记录检索 |

---

## 2. 界面与交互规范

### 2.1 纯净主界面（设置与使用说明）

用户点击桌面图标或托盘菜单打开主界面。主界面保持单页极简结构，只承载启动必需配置和清晰指引，不做录音转文字工作台。

- **未配置阻断提示**：首次打开或尚未保存有效配置时，页面顶部显示状态提示，明确告知用户需先填写阿里云百炼 API Key 与 Workspace ID 并通过保存/校验后，方可启用全局语音输入。未启用前，全局键盘钩子不激活。
- **核心配置项**：
  - **服务地域**：默认华北 2（北京），可选新加坡；支持高级折叠项自定义 Base URL。
  - **Workspace ID** 与 **API Key**：掩码输入，提供“测试连通并保存”按钮，校验通过后自动切换为已启用状态。
  - **唤出快捷键**：默认提供低冲突键位（如 `Alt + Space` 或右 `Alt` 短按），支持自定义录制。
  - **音频输入源**：可在“真实麦克风（系统默认/指定设备）”与“模拟流式音频（开发调试用 `.wav` 文件）”之间切换。
- **简洁使用说明**：在表单下方以三步卡片展示完整用法：
  1. 填写百炼凭证并启用语音输入。
  2. 关闭本窗口，程序自动常驻右下角系统托盘待命。
  3. 在任意输入框中短按热键开始说话，按 `Enter` 润色上屏，按 `Esc` 取消。
- **关闭行为**：启用后点击窗口右上角关闭按钮仅隐藏到托盘，不退出进程。系统托盘右键菜单提供“打开设置”、“暂停/恢复热键”与“退出程序”。

### 2.2 右下角悬浮圆圈（Floating Orb）

唤出语音模式后，屏幕右下角工作区安全边距内（自动避开 Windows 任务栏）浮现一个极简圆形悬浮指示器。该窗口全程不抢占输入焦点，且开启鼠标穿透，不干扰用户原有操作。

- **视觉结构**：窗口画布设为 `160 × 160 px`（逻辑像素），核心圆圈直径 `56 px` 居中显示，中心放置简洁麦克风图标。四周预留 `52 px` 透明缓冲区域，防止波纹向外扩散时被窗口边界裁切。
- **音频驱动环状波纹**：后端每 `33–50 ms` 推送归一化音量包络值 `level`（范围 `0.0–1.0`）。前端依据 `level` 动态生成并驱动多层同心圆环向外扩散，声音越大，扩散半径、环数与不透明度变化越明显；静音间隙维持低幅度柔和呼吸态。
- **丝滑 Fade In / Fade Out 机制**：
  - **唤出淡入**：Rust 端以透明不可见态定位并展示窗口（不激活焦点），随即发送 `orb:show` 事件；前端从 `opacity: 0, scale(0.9)` 经 `220 ms` 缓动过渡到 `opacity: 1, scale(1)`。
  - **退出淡出**：结束或取消时，Rust 端不直接隐藏窗口，而是先发送 `orb:hide` 事件；前端播放 `200 ms` 的 `opacity: 1 → 0, scale(0.94)` 淡出动画，动画完成后回传 `orb:fade-out-done` 命令，Rust 端收到后再调用隐藏，杜绝生硬闪断。
- **极简状态微反馈**：
  - `Listening`：麦克风图标 + 音频驱动同心环状波纹。
  - `Polishing`：按 `Enter` 后波纹收敛，圆圈边缘转为柔和旋转光环，提示正在整理书面语。
  - `Done`：上屏成功时短促柔和微闪后自动淡出。
  - `Fallback / Error`：若触发剪贴板兜底或网络失败，在圆圈正上方短暂浮出单行轻提示气泡（如“已复制到剪贴板”），停留 `1.4 s` 后随圆圈一起淡出。

---

## 3. 核心状态机与防冲突保护

### 3.1 状态流转

```text
Unconfigured ──(保存有效百炼配置)──► Idle（托盘静默待命）
                                      │
                        短按激活热键松开（记录 Target HWND）
                                      ▼
                                  Listening
                   ┌──────────────────┼──────────────────┐
          按 Esc（拦截）     切窗 / 静音超时        按 Enter（拦截）或再按热键
                   │                  │                  │
                   ▼                  ▼                  ▼
                 Idle        停止流并暂存剪贴板       Finalizing（等待 ASR 终稿）
                                 └─► Feedback            │
                                       │                 ▼
                                       │             Polishing（Qwen 书面化）
                                       │                 │
                                       │                 ▼
                                       │             Injecting（校验 HWND + 粘贴）
                                       │                 │
                                       └─────────◄─── Feedback ──(淡出完成)──► Idle
```

### 3.2 四类 Windows 冲突防护

1. **短按激活去误触**：低级键盘钩子仅在“按下到松开期间未触发其他键、且按住时长 `< 350 ms`”时认定为有效短按。若热键包含 `Alt`，钩子在消费该次按键时同步阻断 Windows 菜单栏默认聚焦行为。
2. **语音态按键隔离**：仅在 `Listening` 状态期间拦截 `Enter` 和 `Esc`，防止 `Enter` 透传给聊天窗口误发半截消息或误提交表单。处于 `Idle` 或其他状态时，钩子对 `Enter` 和 `Esc` 零干预。
3. **绑定目标窗口与切窗保护**：进入 `Listening` 时调用 `GetForegroundWindow()` 记录 `target_hwnd`。后台轮询或通过事件监听前台窗口变更；若用户中途切换窗口，立即停止音频推流并将已识别文本存入剪贴板，避免错贴进新窗口。
4. **静音超时与软焦点兜底**：连续静音超过阈值（默认 `20 s`）自动结束会话，避免忘关麦持续消耗额度。系统不做“未检测到标准 Caret 就禁止唤出”的硬拦截，而是统一允许录入；若上屏阶段检测到无法注入（例如目标窗口无焦点或属于更高权限的管理员进程），保留文本在剪贴板并通过悬浮轻气泡告知用户。

---

## 4. 系统架构与模块划分

### 4.1 进程与窗口拓扑

Tauri v2 应用采用单后端进程 + 双前端窗口（共享同一 Vite 构建产物，按路由区分 `#/settings` 与 `#/orb`）架构：

- **Rust Core（主进程）**：承载系统托盘、全局键盘钩子、音频采集/模拟流、百炼 WebSocket 客户端、Qwen HTTP 客户端、状态机编排与文本注入。
- **Settings Window（主设置窗）**：默认启动展示；已配置且设为开机/后台常驻时可隐藏，仅在用户需要修改配置或查看指引时打开。
- **Orb Window（右下角浮窗）**：启动时预创建并保持隐藏，避免首次按热键时 WebView 冷启动造成延迟；唤出时只做无焦点显示与动画触发。

### 4.2 Rust 后端目录与核心抽象

```text
src-tauri/src/
├── main.rs                  # 应用入口与窗口/托盘初始化
├── config/
│   └── store.rs             # 配置模型、本地持久化与 API Key 保护
├── state/
│   └── machine.rs           # 核心状态机编排（SessionCoordinator）
├── platform/windows/
│   ├── hotkey.rs            # WH_KEYBOARD_LL 全局热键与 Enter/Esc 拦截
│   ├── overlay.rs           # WS_EX_NOACTIVATE / 穿透属性与右下角工作区定位
│   ├── focus.rs             # GetForegroundWindow 前台窗口追踪与切窗检测
│   └── injector.rs          # 剪贴板备份/写入/SendInput Ctrl+V/还原
├── audio/
│   ├── mod.rs               # AudioSource Trait（统一输出 16kHz Mono PCM16 + RMS）
│   ├── microphone.rs        # WASAPI / cpal 真实麦克风采集与重采样
│   └── simulator.rs         # 本地 .wav 文件 1x 实时帧率模拟流式音频源
└── ai/
    ├── mod.rs               # AsrProvider 与 TextPolisher Trait
    ├── bailian_asr.rs       # 阿里云百炼实时 WebSocket 流式识别客户端
    └── bailian_polish.rs    # 阿里云百炼 OpenAI 兼容接口书面语润色客户端
```

四个核心 Trait 解耦底层实现，保证无麦开发测试及后续扩展：

- `AudioSource`：输出标准 `AudioFrame { pcm_16k_mono: Vec<u8>, rms_level: f32 }` 流。真实麦克风与 `.wav` 模拟源对上游完全透明。
- `AsrProvider`：管理双工会话生命周期（`start`、`send_pcm`、`finish`、`abort`），产出最终识别文本。
- `TextPolisher`：输入原始口语转写稿，输出适合书面表达的精炼文本。
- `TextInjector`：给定 `target_hwnd` 与文本，返回 `Injected` 或 `CopiedFallback`。

### 4.3 前后端 IPC 契约

| 方向 | 名称 | 用途与载荷 |
| --- | --- | --- |
| Command | `get_config` / `save_config` | 读取或保存配置（返回脱敏状态与是否已启用） |
| Command | `test_bailian_connection` | 校验百炼 API Key 与 Workspace ID 可用性 |
| Command | `list_audio_devices` | 列出系统可用麦克风及内置/自定义模拟音频样本 |
| Command | `set_service_enabled` | 手动启用或暂停全局语音热键 |
| Command | `orb_fade_out_done` | 悬浮窗淡出动画结束回调，通知 Rust 安全隐藏窗口 |
| Event | `orb:state` | 推送状态切换（`show` / `listening` / `polishing` / `done` / `fallback` / `error` / `hide`）与可选轻提示文案 |
| Event | `orb:audio-level` | 录音期间推送实时归一化振幅 `{ level: f32 }`（约 25–30 FPS） |
| Event | `app:config-status` | 通知设置页服务运行状态（未配置 / 待命中 / 录音中） |

---

## 5. Windows 原生层实现要点

### 5.1 全局键盘钩子（`WH_KEYBOARD_LL`）

Windows 低级键盘钩子必须在拥有消息循环（`GetMessageW`）的独立线程中安装，回调处理必须极轻，避免超过系统 `LowLevelHooksTimeout` 导致钩子被静默摘除。

- 回调内部只读取原子状态标记（当前是否处于 `Listening`）与按键虚拟键码，决策“是否拦截（返回非零值）”后立即通过无锁通道将事件发给 Tokio 异步状态机。
- 收到 `VK_RETURN` 且处于 `Listening` 时直接返回 `1` 吞掉按键并触发确认流程；收到 `VK_ESCAPE` 同理触发取消。

### 5.2 无焦点透明悬浮窗

Orb 窗口在创建后由 Rust 调用 Win32 `SetWindowLongPtrW(GWL_EXSTYLE)` 附加以下扩展样式：

- `WS_EX_NOACTIVATE`：显示窗口绝不激活、不夺取当前应用的输入焦点。
- `WS_EX_TOPMOST`：始终置顶于普通应用窗口之上。
- `WS_EX_TOOLWINDOW`：不在任务栏和 `Alt+Tab` 切换列表中出现。
- `WS_EX_LAYERED | WS_EX_TRANSPARENT`：支持 Alpha 透明通道与完整鼠标点击穿透。

定位采用 `SystemParametersInfoW(SPI_GETWORKAREA)` 获取主显示器扣除任务栏后的可用矩形，再按当前显示器 DPI 缩放将 `160 × 160` 窗口锚定在右下角距边缘 `20 px` 处。唤出时使用 `ShowWindow(hwnd, SW_SHOWNOACTIVATE)` 配合 `SetWindowPos(..., SWP_NOACTIVATE | SWP_SHOWWINDOW)`。

### 5.3 跨应用文本注入与剪贴板保护

直接向任意应用注入文本兼容性最高的方案是“带快照恢复的剪贴板粘贴”：

1. 校验当前前台窗口是否仍等于 `target_hwnd`；若不一致则直接走剪贴板兜底。
2. 备份用户当前剪贴板文本快照（若原本为非文本格式如图片，记录标记避免误破坏；V1 优先保障文本快照无损还原，后续可按需扩展多格式快照）。
3. 将润色后的 UTF-16 文本写入 Windows 剪贴板。
4. 先确保修饰键处于释放状态，再通过 `SendInput` 发送 `Ctrl` 按下 → `V` 按下 → `V` 抬起 → `Ctrl` 抬起序列。
5. 等待 `180 ms`（给目标 Electron/浏览器应用完成粘贴读取留出余量）后，将原剪贴板快照写回。
6. 若目标窗口运行在更高完整性级别（例如管理员权限终端，受 Windows UIPI 隔离限制），`SendInput` 无法投递时保留文本在剪贴板并触发 `Fallback` 轻提示。

---

## 6. 双模音频源与阿里云百炼全链路接入

### 6.1 双模音频源设计

两类音频源统一产出 `16 kHz`、单声道、`16-bit signed little-endian PCM`，按 `100 ms` 切片（每帧 `3200 bytes`），并同步计算帧 RMS 振幅经平滑滤波后映射到 `0.0–1.0` 驱动波纹。

- **真实麦克风模式**：通过 `cpal` 采集系统默认或指定 WASAPI 输入设备，内部线性/高质量重采样至 `16 kHz` 单声道。
- **模拟流式音频模式**：读取本地 `16 kHz Mono PCM16` 格式 `.wav` 文件（V1 随仓库提供覆盖口头禅、中途改口、中英混排等场景的测试脚本/样本），用 Tokio 定时器严格每隔 `100 ms` 推送 `3200 bytes`。用户按热键开始推流，按 `Enter`（或文件播完）触发结束。无麦克风电脑可完整验证热键、波纹动画、流式识别、书面润色和跨应用上屏。

### 6.2 阿里云百炼流式 ASR 协议

依据阿里云百炼官方实时语音识别 WebSocket 协议，华北 2（北京）与新加坡接入地址采用工作空间域名：

- **北京地域**：`wss://{WorkspaceId}.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference`
- **新加坡地域**：`wss://{WorkspaceId}.ap-southeast-1.maas.aliyuncs.com/api-ws/v1/inference`
- **鉴权请求头**：`Authorization: Bearer <API_KEY>`

默认模型选用专为语音输入法与短段口述优化的 `qwen-audio-3.1-asr-flash-message`（支持近场拾音 `vad_model: "near_meeting_16k"` 与 `disfluency_removal_enabled: true`），同时在高级配置中兼容 `fun-asr-realtime`、`qwen-audio-3.1-asr-flash-streaming` 与 `paraformer-realtime-v2`。

双工交互时序如下：

1. 建立 TLS WebSocket 连接，发送 `run-task` 文本指令（`format: "pcm"`、`sample_rate: 16000`）。
2. 收到服务端 `task-started` 后，持续发送二进制音频帧（每 `100 ms` 一帧）。
3. 持续接收 `result-generated` 事件，按句子时间戳更新缓冲中的识别文本（最终结果覆盖中间结果，忽略 `heartbeat` 心跳包）。
4. 用户按下 `Enter` 时，停止发帧并立即发送 `finish-task` 文本指令。
5. 等待服务端返回剩余 `result-generated` 与 `task-finished` 事件后关闭连接，汇总全部已确认句子进入润色阶段。

### 6.3 阿里云百炼 Qwen 书面语润色

共用同一个 API Key 与 Workspace ID，调用百炼 OpenAI 兼容接口：

- **北京地域**：`https://{WorkspaceId}.cn-beijing.maas.aliyuncs.com/compatible-mode/v1/chat/completions`
- **默认模型**：低延迟轻量模型（如 `qwen-turbo` 或 `qwen-flash`），`temperature: 0.1`，设置 `6 s` 请求超时。
- **润色规则约束**：系统提示词严格限定模型只做口语书面化——删除“嗯、那个、就是”等无意义填充词；保留说话人中途更正后的最终意图；补充准确中文标点与必要分段；规范常见英文术语大小写与中英文间距；严禁添油加醋、回答问题或编造原话没有的信息。
- **超时降级**：若润色请求超时或失败，直接降级使用 ASR 原始终稿上屏，确保用户输入不中断、不丢字。

---

## 7. 安全、持久化与容错策略

- **本地凭证保护**：配置文件存放在 Windows 用户应用数据目录（`%APPDATA%\voice-input\config.json`）。API Key 通过 Windows DPAPI（`CryptProtectData`）加密后落盘，日志中严格脱敏，绝不明文输出完整 Key。
- **失败不丢字**：每次识别完成的文本（原始稿与润色稿）在内存中保留最近 N 条缓冲；凡发生目标窗口失效、权限受限或上屏异常，统一回退写入系统剪贴板。
- **网络异常恢复**：WebSocket 握手失败（如 401/403）或推流中断时，立即释放麦克风句柄并回到 `Idle`，在悬浮圆圈上方给出清晰短提示，不残留挂死状态。

---

## 8. 实施里程碑与验证计划

| 里程碑 | 核心交付 | 验证方式 |
| --- | --- | --- |
| M1 工程骨架 | 初始化 Tauri v2 + React/TS + Tailwind 工程、配置模块与核心状态机 | 云端沙箱 `cargo check` / `pnpm build` 与状态机单测 |
| M2 音频与百炼引擎 | 实现 `AudioSource`（真实麦 + `.wav` 模拟流）、百炼 WebSocket ASR 与 Qwen 润色客户端 | 云端沙箱单测 + Mock/真实百炼接口端到端链路测试 |
| M3 Windows 原生层 | 实现低级键盘钩子、`WS_EX_NOACTIVATE` 无焦点穿透浮窗、切窗监听与剪贴板保护粘贴 | 条件编译校验 + Windows 本机实测热键与跨应用上屏 |
| M4 前端 UI 与交付 | 实现纯净设置与三步引导页、右下角圆形波纹与 fade-in/out 浮窗、托盘菜单与 Windows 构建说明 | 前端构建检查 + Windows 本机完整闭环验收 |
