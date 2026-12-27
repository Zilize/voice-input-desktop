# Voice Input 自动化测试体系说明

本项目采用四层自动化测试体系，将桌面端原生能力拆分为可在云端 CI（GitHub Actions `ubuntu-latest` + `windows-latest`）全自动回归的层级，以及面向真实桌面手感的真机验收清单。

## 1. 测试分层总览

| 层级 | 运行环境 | 覆盖范围 | 触发方式 |
| --- | --- | --- | --- |
| **L1 核心引擎与百炼协议** | `ubuntu-latest` & `windows-latest` | `SessionCoordinator` 状态机全分支（未配置锁定、二次热键确认、`Esc` 取消、切窗保护、静音超时、润色超时降级、ASR 失败恢复、空文本跳过、注入异常兜底）、WAV 48kHz→16kHz 重采样与 RMS 振幅、Mock 百炼 WebSocket 双工协议与 Qwen HTTP 客户端 | 每次 `push` / `PR` 自动运行 |
| **L2 前端与悬浮圆圈动画** | `ubuntu-latest`（Playwright Chromium） | `#/settings` 凭证门槛阻断、密钥显隐、模拟音频切换、保存启用与暂停恢复；`#/orb` 无焦点淡入、Canvas 同心环状波纹像素级渲染校验、润色旋转光弧、剪贴板兜底气泡、`fade-out` 后准确回传一次 `orb_fade_out_done`（并上传截图 Artifact） | 每次 `push` / `PR` 自动运行 |
| **L3 Windows 原生系统层** | `windows-latest`（真实 Win32 API） | DPAPI（`CryptProtectData` / `CryptUnprotectData`）加密落盘且无明文泄漏；Windows 剪贴板 UTF-16 读写、切窗兜底与原剪贴板无损还原；真实 `CreateWindowExW` 校验 `WS_EX_NOACTIVATE \| WS_EX_TOPMOST \| WS_EX_TOOLWINDOW \| WS_EX_LAYERED \| WS_EX_TRANSPARENT` 与 `SPI_GETWORKAREA` 右下角定位且不抢前台焦点；`WH_KEYBOARD_LL` 钩子纯逻辑状态机与真实挂载/卸载 | 每次 `push` / `PR` 自动运行 |
| **L4 真实百炼联调 & 桌面验收** | `windows-latest`（手动触发） + 无影/本地 Windows | 使用真实阿里云百炼凭证对内置 `.wav` 进行实时流式 WebSocket 识别与 Qwen 书面语润色契约验证；下载 CI 产出的 `.exe`/`.msi` 安装包在真实桌面验证跨应用上屏与高 DPI 观感 | GitHub Actions 手动 `workflow_dispatch` |

## 2. 如何触发「真实阿里云百炼手动联调」

日常 `push` 默认全部使用本地 Mock 服务端，**不消耗任何百炼 API 额度**。

当你需要对真实阿里云百炼服务做端到端联调校验时：

1. 打开 GitHub 仓库页面，进入 **Settings → Secrets and variables → Actions → New repository secret**，新增两项机密：
   - `BAILIAN_API_KEY`：你的阿里云百炼 API Key
   - `BAILIAN_WORKSPACE_ID`：你的阿里云百炼业务空间 ID（例如 `llm-xxxxxxxx`）
2. 进入仓库 **Actions** 页面，在左侧选择 **Live Bailian Smoke Test**。
3. 点击右上角 **Run workflow**，选择地域（`beijing` / `singapore`）及可选模型名后点击运行即可。

## 3. 在无影云电脑 / 本地 Windows 快速验收

每次 `CI & Windows Native Test + Build` 运行完成后，在对应 Run 页面底部的 **Artifacts** 区域可直接下载：
- `voice-input-windows-bundle`：包含 `.exe`（NSIS）与 `.msi` Windows 安装包；
- `ui-e2e-screenshots-and-report`：包含设置页与右下角悬浮圆圈各状态的 Playwright 渲染截图与 HTML 报告。
