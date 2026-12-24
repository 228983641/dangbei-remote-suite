# 当贝无线麦与截图套件 (`dangbei-remote-suite`)

纯 Rust 原生 Windows x64（`x86_64-pc-windows-msvc`）桌面套件：**零 Python、零 FFmpeg、零 WebView2**。将当贝蓝牙语音遥控器变成免驱无线语音输入麦克风 + 14 键 AI 编程/效率快捷键控制器，并内置原生 DXGI/GDI 区域截图、标注、置顶贴图、离线 PP-OCRv4/WinRT 文字识别与多引擎翻译工作台。

---

## 核心特性

1. **蓝牙无线麦克风桥接 (`HbgDecoder` + WASAPI)**
   - 直接订阅 Windows `Microsoft-Windows-BTH-BTHPORT` ETW 实时蓝牙流（40 ms 主动刷新），还原 `3×20B` 加密语音帧与固定点 SBC（16 kHz mono, 128 samples/frame），通过 WASAPI 推送至 VB-Cable `CABLE Input`。
   - 内置 **7 种语音输入法热键预设**：微信输入法 (`WeType` `lalt+z`)、豆包 (`ralt`)、搜狗 (`rctrl`)、讯飞 (`f6`)、Windows 系统语音听写 (`lwin+h`)、纯无线麦克风模式、自定义热键。
   - 非阻塞 `WH_KEYBOARD_LL` 钩子自动拦截 `F5`、`F6`、`F7` 与 `AC Home`/`AC Back`（配合 `HKCU\...\AppKey\7`），避免浏览器误刷新或弹出主页。

2. **14 键遥控器自定义与交互学习**
   - 支持单击、双击（260 ms）、长按（550 ms）三态触发，涵盖 32 个动作（发送消息、原生 Win32 零延迟窗口切换、全屏纯黑模拟息屏、硬件息屏、区域截图、截图 OCR、截图翻译、置顶贴图等）。
   - 设置界面提供 1:1 可点击遥控器图示与「学习 / 校准硬件键码」模式。

3. **原生极速截图、标注与置顶贴图 (`capture-win`)**
   - 多显示器 DXGI Desktop Duplication 拼接（支持负坐标与混合 DPI `PerMonitorV2`）+ 静态画面超时自动回退 GDI `BitBlt`，截图后立即释放 D3D11/DXGI GPU 资源。
   - DWM 窗口自动吸附、4 倍像素放大镜与 RGB/HEX 取色（`C` 复制 HEX）、矩形/椭圆/箭头/画笔/高亮/马赛克/步骤序号标注及撤销重做。
   - 浮动置顶贴图（`Pin`）：滚轮缩放（`0.25x..4.0x`）、`Ctrl+滚轮` 透明度调节（`20%..100%`）、`Ctrl+C` 复制、`Esc`/双击关闭。

4. **离线 OCR 与多后端翻译 (`ocr-engine` + `translator`)**
   - 支持 RapidOCR PP-OCRv4（`ort` `load-dynamic` 加载 ONNX Runtime `v1.22.0`，提供 HuggingFace / ModelScope 一键下载与 SHA-256 校验）以及 Windows 内置 `WinRT OCR` 免下载兜底。
   - 翻译路由默认 `auto`：150 ms 极速探测本地 Magpie (`127.0.0.1:3425`) -> OpenAI 兼容 LLM -> 免费免密接口（MyMemory / Google GTX）。

---

## 权限隔离与低内存架构

| 进程 | 权限级别 | 职责与内存生命周期 |
| :--- | :--- | :--- |
| `dangbei-etw.exe` | `SYSTEM` / 最高权限计划任务 | **仅**订阅 `BthPort` ETW 并通过受限 SDDL 命名管道 (`\\.\pipe\DangbeiRemoteSuiteEtw` + `PIPE_REJECT_REMOTE_CLIENTS`) 转发数据包。空闲常驻 < 5 MB。 |
| `dangbei-suite.exe` | 普通用户 (`asInvoker`) | 托盘常驻、语音解码推流、WASAPI、热键/按键映射、原生截图与置顶贴图、`\\.\pipe\DangbeiRemoteSuiteControl`。空闲目标 10–15 MB（合计 **≤ 20 MB**）。 |
| `dangbei-suite.exe --ui` | 普通用户（按需子进程） | `eframe`/`glow` 五标签设置与 OCR/翻译工作台，运行时加载系统微软雅黑/宋体字体；**关闭窗口即调用 `exit(0)`，100% 释放 UI/GPU/字体内存**。 |
| `dangbei-suite.exe --ocr-worker` | 普通用户（按需子进程） | 仅在调用 RapidOCR ONNX 时按需拉起，通过 `\\.\pipe\DangbeiRemoteSuiteOcr` 提供服务，**闲置 `idle_unload_secs`（默认 90 秒）后自动退出**，闲置占用 0 MB。 |

---

## 首次使用引导（重要）

1. **配对蓝牙遥控器**：在 Windows「蓝牙和其他设备」中配对当贝蓝牙遥控器（设备标识通常包含 `Dangbei` 或 `VID_1D5A` / `PID_C081`）。
2. **安装并配置 VB-Cable**：
   - 安装 [VB-Audio Virtual Cable](https://vb-audio.com/Cable/)。
   - 打开「Windows 声音设置 → 录制 → `CABLE Output` → 属性 → 高级」，将默认格式设为 **`1 声道，16 位，48000 Hz`**（与输入法录音格式匹配，可在套件「设备」与「语音」页自动核验）。
   - 将语音输入法或 Windows 默认麦克风设为 `CABLE Output`。
3. **启用 ETW 完整蓝牙语音日志与后台任务**：
   - 运行 `release\install.ps1`（或在设置界面「引导与支持」中点击 **安装并启动 ETW 任务**，触发一次 UAC）。
   - 该操作会写入 `HKLM\SYSTEM\CurrentControlSet\Services\BthPort\Parameters\EtwLogSensitiveData = 1` 并注册 `DangbeiRemoteSuiteETW` 计划任务。
   - **首次开启 `EtwLogSensitiveData = 1` 后请重启一次 Windows**，否则系统蓝牙驱动会截断 60 字节语音数据包。

---

## 默认全局快捷键与遥控器按键

### 全局快捷键（可在「截图/OCR/翻译」页修改）
- `Ctrl + Alt + A`：区域截图（支持标注、置顶贴图、保存 PNG、复制剪贴板）
- `Ctrl + Alt + O`：截图识别文字（离线 OCR 并自动复制结果，弹出工作台）
- `Ctrl + Alt + T`：截图并翻译（OCR + 翻译并自动复制译文，弹出工作台）

### 遥控器默认映射（14 键）
| 按键 | 单击默认动作 | 双击 (260 ms) | 长按 (550 ms) |
| :--- | :--- | :--- | :--- |
| `voice`（语音键） | 按住说话 / 语音推流（锁定） | — | — |
| `power`（电源键） | 全屏纯黑模拟息屏切换 | — | — |
| `up` / `down` | 向上翻页 (`PageUp`) / 向下翻页 (`PageDown`) | — | — |
| `left` / `right` | 原生切换到上一个 / 下一个软件窗口 | — | — |
| `ok`（确认键） | 发送消息 (`Enter`) | — | — |
| `back`（返回键） | 返回 / 取消 (`Esc`) | — | — |
| `home`（主页键） | 全屏纯黑模拟息屏切换（已屏蔽浏览器主页） | — | — |
| `menu`（菜单键） | 粘贴 (`Ctrl+V`) | — | — |
| `vol_up` / `vol_down` | 保持系统音量默认 | — | — |
| `side_red`（侧边红键） | 撤销重说 (`Ctrl+Z`) | QQ 截图 (`Ctrl+Alt+A`) | 清空输入框 |
| `side_white`（侧边白键） | 微信输入法常用词 (`V3`) | 系统剪贴板 (`Win+V`) | 窗口置顶切换 |

---

## OCR 与翻译配置说明

- **配置文件**：`%LOCALAPPDATA%\DangbeiRemoteSuite\config.json`（首次运行且不存在时自动只读迁移旧版 `DangbeiRemoteMic\config.json` 中的键码与语音配置）。
- **PP-OCRv4 模型目录**：`%LOCALAPPDATA%\DangbeiRemoteSuite\models\ppocr-v4\`，包含 `onnxruntime.dll` (`v1.22.0`)、`ch_PP-OCRv4_det_infer.onnx`、`ch_ppocr_mobile_v2.0_cls_infer.onnx`、`ch_PP-OCRv4_rec_infer.onnx` 与 `ppocr_keys_v1.txt`，可在界面一键从 HuggingFace 或 ModelScope 下载。
- **在线更新**：内置 GitHub Release 更新检查（直接读取 `/releases/latest` 重定向，无 60 次/小时 API 限流），下载 `dangbei-remote-suite-vX.Y.Z-win-x64.zip` 后自动校验 `PK` 与 PE `MZ` 头并完成双权限替换。

---

## 开发构建、测试与打包

环境要求：Windows 10/11 x64、Rust MSVC 工具链（`%USERPROFILE%\.cargo\bin`）、MSVC Build Tools & Windows SDK。

```powershell
# 1. 确保 cargo 在 PATH 中
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

# 2. 运行全工作区测试
cargo test --workspace

# 3. 编译 Release 二进制 (target\release\dangbei-suite.exe & dangbei-etw.exe)
cargo build --release --workspace

# 4. 打包 dist\dangbei-remote-suite-v<ver>-win-x64.zip
.\release\package-release.ps1

# 5. 安装到 %ProgramFiles%\DangbeiRemoteSuite（按需触发一次 UAC）
.\release\install.ps1

# 6. 卸载并清理计划任务与注册表项
.\release\uninstall.ps1
```
