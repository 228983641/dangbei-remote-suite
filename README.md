<div align="center">

<img src="assets/app.png" alt="Dangbei Remote Suite" width="88" />

# 当贝无线麦与截图套件 · Dangbei Remote Suite

**纯 Rust 原生 Windows x64 二合一桌面效率套件**  
把当贝蓝牙语音遥控器变成 **超低延迟无线麦 + 14 键 AI 效率控制器 + 双机跨屏语音输入神器**，  
并内置 **免登录微信/QQ 的极速截图、原位 OCR、原位覆盖翻译、置顶贴图、长截图与纯 Rust 录 GIF**。

<p>
  <a href="https://github.com/228983641/dangbei-remote-suite/releases/latest">
    <img src="https://img.shields.io/github/v/release/228983641/dangbei-remote-suite?style=flat-square&color=0B57D0&label=Release" alt="Latest Release" />
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D6?style=flat-square" alt="Windows x64" />
  <img src="https://img.shields.io/badge/Language-100%25%20Pure%20Rust-DEA584?style=flat-square" alt="Pure Rust" />
  <img src="https://img.shields.io/badge/Idle%20RAM-~15%20MB-16A34A?style=flat-square" alt="Idle RAM" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-64748B?style=flat-square" alt="MIT License" />
  </a>
</p>

**零 Python · 零 FFmpeg · 零常驻 WebView2 · 后台常驻仅 ~15 MB · Material Design 3 原生界面**

[立即下载最新版 (Releases)](https://github.com/228983641/dangbei-remote-suite/releases/latest) · [界面预览](#-界面预览) · [双机无缝语音](#-双机无缝跨屏语音配合-oink-键鼠共享) · [快速上手](#-快速上手) · [赞赏支持](#-%E8%B5%9E%E8%B5%8F%E4%B8%8E%E6%94%AF%E6%8C%81)

</div>

---

## ✨ 为什么做这个项目？

1. **彻底解放当贝蓝牙语音遥控器（Realtek `HBG RC` / `VID 0x1D5A, PID 0xC081`）**：
   - 当贝遥控器不走通用 ATVV 协议，而是把 60 字节加密语音藏在标准 HID 服务 `0x1812` 内，Windows 原生驱动会静默丢弃。
   - 本项目通过 **权限隔离的极轻 `SYSTEM` ETW 监听进程（`< 5 MB`）** 在驱动丢弃前毫秒级截取完整 60B 语音帧，纯 Rust 实时解密 `DecryptionSBC2` + 定点 SBC 解码为 16 kHz PCM，经 WASAPI 推送至 VB-Cable 虚拟麦克风，无缝驱动微信输入法、豆包、搜狗、讯飞与 `Win+H`。
2. **一台遥控器无缝控制两台电脑语音输入（v2.3.0 新增）**：
   - 配合 **Oink** 等局域网键鼠共享工具，遥控器只需连接主电脑；鼠标滑到哪台电脑，按住语音键就自动在哪台电脑弹出输入法并实时打字（局域网/Tailscale UDP 直传，延迟 `< 3 ms`）。
3. **免登录 QQ / 微信的原生全能截图、原位 OCR 与原位翻译**：
   - 融合 **Snipaste / PixPin / 微信截图** 的高频体验：零延迟标注与橡皮擦、原位 OCR 框选复制、微信式原位覆盖翻译、置顶贴图（悬停关闭/原地标注/擦除/旋转/缩略图折叠）、防吸顶栏长截图、纯 Rust 区域录 GIF 与全局划词翻译。

---

## 🖼️ 界面预览

采用 **Google Material Design 3** 规范打造原生客户端（关闭设置窗口即彻底释放 UI/GPU 显存，后台常驻仅保留极轻托盘进程）：

<table>
  <tr>
    <td width="50%" align="center">
      <b>设备状态与五步实时诊断</b><br/><br/>
      <img src="docs/screenshots/ui_device.png" alt="设备状态与五步诊断" />
    </td>
    <td width="50%" align="center">
      <b>1:1 实体遥控器与 14 键三态可视化映射</b><br/><br/>
      <img src="docs/screenshots/ui_keys.png" alt="14键可视化映射" />
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <b>7 种语音输入法预设与双机语音直传</b><br/><br/>
      <img src="docs/screenshots/ui_voice.png" alt="语音输入与双机直传" />
    </td>
    <td width="50%" align="center">
      <b>截图、置顶贴图、长截图、录 GIF、OCR 与翻译</b><br/><br/>
      <img src="docs/screenshots/ui_capture.png" alt="截图OCR翻译工作台" />
    </td>
  </tr>
</table>

---

## 🚀 核心功能矩阵

### 1. 无线语音麦克风与 14 键效率遥控
- **40 ms 低延迟语音流**：纯 Rust `DecryptionSBC2` + 定点 SBC 解码，支持 `0 ~ +30 dB` 数字增益、松手收尾延迟调节、话筒 5 秒试听自检、语音结束自动回车发送。
- **内置 7 种语音输入法预设**：微信输入法 (`WeType` `Left Alt+Z`)、豆包 (`Right Alt`)、搜狗 (`Right Ctrl`)、讯飞 (`F6`)、Windows 原生听写 (`Win+H`)、纯无线麦模式、自定义热键。
- **14 键三态自定义（单击 / 双击 260ms / 长按 550ms）**：支持 38 种动作（原生窗口切换、全屏纯黑模拟息屏、硬件息屏、粘贴/撤销/发送、一键呼出截图/OCR/翻译/贴图等），并支持**按真遥控器一键校准未知键码**。
- **防误触守护**：`WH_KEYBOARD_LL` 低级钩子自动拦截语音键 `F5` 刷新、屏蔽浏览器主页键与 `F6/F7` 误触。

### 2. 📡 双机无缝跨屏语音（配合 Oink 键鼠共享）
- **遥控器只需连接主电脑（电脑 A）**：无需来回重配蓝牙，也无需开启 Oink 音频插件（彻底避免虚拟声卡格式冲突）。
- **自动感知 Oink 鼠标焦点**：
  - 鼠标在 **电脑 A** 时：触发电脑 A 本机输入法并写入电脑 A 虚拟麦；
  - 鼠标滑到 **电脑 B** 时：电脑 A 自动检测 Oink 远端焦点（`OinkCursorCover`），通过局域网/Tailscale UDP（仅 ~34 KB/s，延迟 `< 3 ms`）发送 `VoiceStart / PCM / VoiceStop` 信令，由 **电脑 B 直接触发本机输入法并精准上屏**。
- **副电脑零门槛**：电脑 B 仅需运行用户态接收端（约 **6 MB** 内存，无需蓝牙、无需 ETW 管理员服务）。

### 3. 📸 原生极速截图、原位 OCR/翻译、贴图、长截图与录 GIF
- **零延迟原生标注**：DXGI Desktop Duplication 多屏抓图（含全黑首帧自动过滤与 GDI 无缝回退），拖动绘制画笔/矩形/圆角/椭圆/箭头/曲线/高亮/聚光/马赛克/模糊/遮挡/序号/标尺/激光笔采用原生 Win32 GDI 零拷贝预览（`< 0.1 ms`），高分屏丝滑无卡顿。
- **原生中文文字标注 + 可撤销橡皮擦**：原生 Win32 `EDIT` 控件完美支持中文输入法候选框，ClearType 抗锯齿渲染；一级工具栏内置**橡皮擦（`E`）**，所有添加/擦除/清空均可 `Ctrl+Z` / `Ctrl+Shift+Z` 撤销重做。
- **微信式原位 OCR 与原位覆盖翻译**：
  - 点击 **`OCR`（`O`）**：画面与选框保持不动，直接在原图文字上单击/拖框多选/双击选段，`Ctrl+C` 即刻复制；
  - 点击 **`翻译`（`T`）**：画面保持不动，自动采样原图背景色并自适应浅/深字色、自动缩放折行与防重叠，将译文精准覆盖在原文对应位置；支持一键对照原文，**贴图/保存/复制均直接带译文输出**。
- **置顶贴图（Snipaste / PixPin 同款手感）**：
  - 鼠标悬停贴图右上角浮现 **`[标注]` `[复制]` `[100%]` `[×]`**，一键关闭或原地标注（含画笔/箭头/矩形/马赛克/模糊/橡皮/撤销/重做/清空）；
  - 支持双击/`Esc` 关闭、**鼠标中键还原 100%**、`Shift+双击` 折叠为迷你缩略图、`R`/`Shift+R` 旋转 90°、`H`/`V` 翻转、滚轮缩放、`Ctrl+滚轮` 或数字键 `1–9, 0` 调透明度。
- **长截图 & 纯 Rust 区域录 GIF**：
  - 截图工具栏一键发起**滚动长截图**（自动探测并剔除网页顶部 Sticky Header 吸顶栏）；
  - 一键发起**区域录 GIF**（纯 Rust 编码，零 FFmpeg，支持全局 `F8` 暂停/继续、`F9` 完成保存，相邻静止帧自动合并瘦身）。
- **离线 OCR & 多引擎翻译**：支持 RapidOCR PP-OCRv4（ONNX Runtime 动态加载，闲置 90 秒自动卸载归零内存）+ Windows 内置 WinRT OCR 兜底；翻译支持本地 Magpie → OpenAI 兼容 LLM → 免费翻译自动回退。

---

## 🏗️ 权限隔离与极低内存架构

| 进程 | 权限级别 | 职责与内存占用 |
| :--- | :--- | :--- |
| `dangbei-etw.exe` | `SYSTEM` 计划任务 | 仅订阅 `BthPort` ETW 并通过受限 SDDL 本地命名管道转发帧数据。常驻 **~3–6 MB**。 |
| `dangbei-suite.exe` | 普通用户 (`asInvoker`) | 托盘常驻、语音解码、WASAPI、双机 UDP 转发/接收、按键映射、原生截图与贴图。常驻 **~8–10 MB**。 |
| `dangbei-suite.exe --ui` | 普通用户（按需子进程） | Material Design 3 设置界面，**关闭窗口即退出释放 100% 显存与内存**。 |
| `dangbei-suite.exe --ocr-worker` | 普通用户（按需子进程） | 仅在调用 RapidOCR ONNX 时拉起，闲置 90 秒自动退出，平时 **0 MB**。 |

---

## ⚡ 快速上手

1. **下载安装**：前往 **[Releases](https://github.com/228983641/dangbei-remote-suite/releases/latest)** 下载最新 `dangbei-remote-suite-vX.Y.Z-win-x64.zip`，解压后双击运行 `release\install.cmd`（按提示点一次 UAC 授权，自动完成安装、注册 ETW 任务与启动）。
2. **配对蓝牙遥控器**：在 Windows「蓝牙和其他设备」中配对当贝遥控器（`Dangbei` / `1D5A:C081`）。
3. **安装并设置 VB-Cable**（[免费下载 VB-Cable](https://vb-audio.com/Cable/)）：
   - 按 `Win + R` 输入 `mmsys.cpl` 回车 → 切到 **「录制」** → 将 **`CABLE Output (VB-Audio Virtual Cable)`** 设为默认麦克风；
   - 双击 `CABLE Output` → **「高级」** → 将默认格式改为 **`1 通道，16 位，48000 Hz (DVD 音质)`**（重要：微信输入法强依赖单声道 16-bit 48kHz）；
   - 切到 **「播放」**，确保默认扬声器仍为你的真实音箱/耳机（不要设成 `CABLE Input`）。
4. **首次重启**：首次写入 `EtwLogSensitiveData = 1` 后重启一次 Windows 即可开启完整 60B 蓝牙语音流，之后开箱即用。

---

## ⌨️ 常用快捷键速查

| 场景 | 快捷键 / 手势 | 功能 |
| :--- | :--- | :--- |
| **全局** | `Ctrl + Alt + A` / `O` / `T` / `D` | 区域截图 / 截图 OCR / 截图翻译 / 全局划词翻译 |
| **截图遮罩** | `O` / `T` / `P`（或 `F3`） / `E` / `X` | 原位 OCR / 原位翻译 / 置顶贴图 / 橡皮擦 / 文字标注 |
| **截图遮罩** | `右键` | 分层回退（退文字 → 退原位 → 退工具 → 清选区 → 退截图，绝不误删） |
| **截图遮罩** | `方向键` / `Ctrl+方向键` / `Shift+方向键` / `滚轮` | 1px 移动 / 扩大 / 缩小选区 / 实时调画笔粗细 |
| **截图遮罩** | `Ctrl + C` / `Ctrl + S` / `Ctrl + Z` / `Ctrl + Shift + Z` | 复制（图或选中文字）/ 保存 PNG / 撤销 / 重做 |
| **贴图窗口** | `双击` 或 `Esc` 或右上角 `×` / `中键` / `Shift+双击` | 关闭贴图 / 还原 100% / 折叠为缩略图 |
| **贴图窗口** | `Space` / `R` / `H` / `V` / `滚轮` / `1–9, 0` | 开关原地标注 / 旋转 90° / 水平翻转 / 垂直翻转 / 缩放 / 透明度 |
| **录 GIF** | 全局 `F8` / 全局 `F9` / `Esc` | 暂停或继续 / 完成并保存 GIF / 取消 |

---

## 🛠️ 从源码编译与测试

环境要求：Windows 10/11 x64、Rust MSVC 工具链（`1.85+`）、Visual Studio Build Tools（MSVC & Windows SDK）。

```powershell
# 运行全工作区单元测试（103/103）
cargo test --workspace -- --test-threads=1

# 打包发行版（dist\dangbei-remote-suite-v<ver>-win-x64.zip）
.\release\package-release.ps1

# 安装到 %ProgramFiles%\DangbeiRemoteSuite
.\release\install.ps1
```

---

## ❤️ 赞赏与支持

如果 **当贝无线麦与截图套件** 帮你省下了麦克风的钱、告别了为了截图登录微信/QQ 的烦恼、或大幅提升了双机 AI 语音输入效率，欢迎请作者喝杯咖啡 ☕！

<div align="center">
<table>
  <tr>
    <td align="center" width="320">
      <b>微信赞赏 / 收款码</b><br/><br/>
      <img src="assets/donate_wechat.png" alt="微信赞赏与收款码" width="260" />
    </td>
    <td align="center" width="320">
      <b>支付宝收款码</b><br/><br/>
      <img src="assets/donate_alipay.jpg" alt="支付宝收款码" width="260" />
    </td>
  </tr>
</table>
</div>

---

## 📄 开源协议

本项目基于 [MIT License](LICENSE) 开源，欢迎 Star ⭐、提 Issue 或提交 PR！
