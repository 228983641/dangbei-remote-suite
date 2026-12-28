<div align="center">

<img src="assets/app.png" alt="Dangbei Remote Suite" width="88" />

# 当贝无线麦与截图套件 · Dangbei Remote Suite

**纯 Rust 原生 Windows 效率二合一工具**  
把 **当贝蓝牙语音遥控器** 变成 **无线语音输入麦克风 + 14 键快捷遥控器 + 双电脑跨屏语音输入神器**，  
并内置 **免登录微信/QQ 的极速截图、原位选字 OCR、原位覆盖翻译、置顶贴图、长截图与录 GIF**。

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

[📦 下载最新版 (Releases)](https://github.com/228983641/dangbei-remote-suite/releases/latest) · [🖼️ 界面预览](#-界面预览) · [🚀 单机快速上手](#-单机快速上手) · [📡 双电脑跨屏语音教程](#-双电脑跨屏语音教程配合-oink-键鼠共享) · [❓ 常见问题](#-常见问题与避坑指南) · [❤️ 赞赏支持](#-%E8%B5%9E%E8%B5%8F%E4%B8%8E%E6%94%AF%E6%8C%81)

</div>

---

## ✨ 一眼看懂：它能帮你解决什么？

| 痛点 | 本套件的解决方案 |
| :--- | :--- |
| **当贝遥控器连电脑按语音键没声音** | 突破 Windows 蓝牙驱动限制，免接收器、免刷固件，直接把当贝蓝牙遥控器变成 40ms 低延迟无线麦克风，按住说话、松手自动上屏（支持微信输入法 / 豆包 / 搜狗 / 讯飞 / `Win+H`）。 |
| **两台电脑来回切蓝牙太折腾** | 配合 **Oink** 键鼠共享，遥控器永远只连主电脑；鼠标滑到哪台电脑，按住语音键就自动在哪台电脑弹出输入法并打字（局域网/Tailscale 实时直传，延迟 `< 3ms`）。 |
| **为了截图/OCR/翻译必须挂着微信或 QQ** | 内置原生极速截图工作台：零延迟画笔与橡皮擦、**微信同款原位选字 OCR**、**微信同款原位覆盖翻译**、**Snipaste/PixPin 同款置顶贴图**、防吸顶栏长截图、纯 Rust 录 GIF 与全局划词翻译。 |
| **传统效率工具吃内存、弹广告** | 100% 纯 Rust 原生编写，无任何广告或登录要求；关闭设置界面即完全释放显存，托盘常驻合计仅 **~15 MB** 内存。 |

---

## 🖼️ 界面预览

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
      <b>截图、贴图、长截图、录 GIF、OCR 与翻译</b><br/><br/>
      <img src="docs/screenshots/ui_capture.png" alt="截图OCR翻译工作台" />
    </td>
  </tr>
</table>

---

## 🚀 单机快速上手（3 分钟配好）

### 第 1 步：下载与安装
1. 前往 **[Releases 页面](https://github.com/228983641/dangbei-remote-suite/releases/latest)** 下载最新的 **`dangbei-remote-suite-vX.Y.Z-win-x64.zip`** 并解压。
2. 双击运行 **`release\install.cmd`**（按提示点一次管理员授权），脚本会自动完成安装、开启蓝牙语音底层监听任务并启动软件。
3. **首次安装请重启一次 Windows**（使系统蓝牙完整语音包开关生效，之后永久免重启）。

### 第 2 步：配对当贝遥控器
打开 Windows **设置 → 蓝牙和其他设备**，配对你的当贝蓝牙语音遥控器（设备名通常为 `Dangbei`，硬件 ID `1D5A:C081`）。

### 第 3 步：安装并设置免费虚拟麦克风（VB-Cable）
1. 下载安装免费虚拟声卡 **[VB-Audio Virtual Cable](https://vb-audio.com/Cable/)**。
2. 按 `Win + R` 输入 `mmsys.cpl` 回车：
   - 切到 **「录制」** → 把 **`CABLE Output (VB-Audio Virtual Cable)`** 设为**默认设备**；
   - 双击 `CABLE Output` → **「高级」** → 默认格式改为 **`1 通道，16 位，48000 Hz (DVD 音质)`** → 确定（**必做**，微信输入法依赖此格式）；
   - 切到 **「播放」** → 确保默认扬声器仍是你的真实音箱/耳机（不要设成 `CABLE Input`）。
3. 打开软件「设备」页确认 4 项诊断全绿，再打开「语音」页选择你的输入法（默认微信输入法 `Left Alt + Z`），按住遥控器语音键说话即可！

---

## 📡 双电脑跨屏语音教程（配合 Oink 键鼠共享）

如果你平时用 **Oink** 在两台 Windows 电脑之间共享键鼠，只需要**两台电脑下载同一个 Release 压缩包**，即可实现「遥控器只连电脑 A，鼠标滑到哪台就在哪台语音打字」：

> **安装包说明**：主电脑（电脑 A）与副电脑（电脑 B）使用的是**同一个程序**（前往 [Releases](https://github.com/228983641/dangbei-remote-suite/releases/latest) 下载同一个 `dangbei-remote-suite-vX.Y.Z-win-x64.zip`），只需在软件「语音」页底部切换不同的工作模式即可，无需单独下载其他客户端。

### 主电脑（电脑 A）与副电脑（电脑 B）配置对照

| 配置项 | 主电脑（电脑 A · 连着遥控器） | 副电脑（电脑 B · 接收语音） |
| :--- | :--- | :--- |
| **下载与运行** | 解压后运行 `release\install.cmd` 正常安装 | 解压后**直接双击 `dangbei-suite.exe`** 运行即可（**不需要**运行 `install.cmd`，无需管理员权限、无需连蓝牙） |
| **虚拟声卡 VB-Cable** | 安装 VB-Cable，把 `CABLE Output` 设为默认麦并改为 `1 通道 16 位 48000 Hz` | **同样**安装 VB-Cable，把 `CABLE Output` 设为默认麦并改为 `1 通道 16 位 48000 Hz` |
| **套件「语音」页设置** | 向下滚动到「双机局域网语音直传」→ 选 **`发射端（主电脑）`** → 填入副电脑的局域网或 Tailscale IP（端口默认 `39821`）→ 点「应用双机设置」 | 向下滚动到「双机局域网语音直传」→ 选 **`接收端（副电脑）`**（端口保持 `39821`）→ 点「应用双机设置」（首次弹出 Windows 防火墙点「允许」） |
| **输入法热键** | 例如微信输入法 `Left Alt + Z` | 在「语音」页选择与本机一致的输入法（例如微信输入法 `Left Alt + Z`） |
| **Oink 设置（关键）** | 仅开启键鼠/剪贴板共享，**关闭 Oink 自带的音频/麦克风共享**（防止抢占 VB-Cable） | 同左，关闭 Oink 音频/麦克风共享 |

配好后无需任何手动切换：
- 鼠标在 **电脑 A** → 按住遥控器语音键，直接触发电脑 A 输入法并上屏；
- 鼠标滑到 **电脑 B** → 自动感知 Oink 焦点切换，语音流与语音键信号 `< 3ms` 直达电脑 B，直接触发电脑 B 输入法并上屏！

---

## 🎯 功能亮点详解

### 1. 无线麦 & 14 键效率遥控
- **7 种语音输入法一键切换**：微信输入法 (`WeType`)、豆包、搜狗、讯飞、Windows 原生听写 (`Win+H`)、纯无线麦模式、自定义热键；支持 `0 ~ +30 dB` 增益与 5 秒试听自检。
- **14 键三态映射（单击 / 双击 / 长按）**：支持 38 种效率动作（原生切窗口、全屏纯黑模拟息屏、硬件息屏、撤销/粘贴/回车发送、一键呼出截图/OCR/翻译/贴图），并支持「按真遥控器一键校准键码」。
- **防误触拦截**：自动屏蔽语音键 `F5` 刷新网页、浏览器主页键及 `F6/F7` 误触。

### 2. 免登录极速截图、原位 OCR 与原位翻译
- **零延迟标注与中文输入**：拖动绘制画笔/矩形/圆角/椭圆/箭头/曲线/高亮/聚光/马赛克/模糊/遮挡/序号/标尺/激光笔实时顺滑无卡顿；原生支持中文拼音输入法文字标注；内置**橡皮擦（`E`）**且所有操作均可撤销重做。
- **微信式原位 OCR 选字**：截图内点 **`OCR`**（或按 `O`），画面与选框保持原地不动，直接在原图文字上单击、拖框多选或双击选整段，`Ctrl+C` 即刻复制。
- **微信式原位覆盖翻译**：截图内点 **`翻译`**（或按 `T`），画面保持不动，自动匹配底色与字色、自动缩放折行防重叠，直接把译文覆盖在原文对应位置；支持一键对照原文，**贴图/保存/复制均直接带译文输出**。
- **置顶贴图（Snipaste / PixPin 同款操作）**：鼠标悬停右上角浮现 **`[标注]` `[复制]` `[100%]` `[×]`**；标注模式底部自带画笔/箭头/矩形/马赛克/模糊/橡皮/撤销/重做/清空；支持中键还原 100%、`Shift+双击` 折叠缩略图、旋转翻转、滚轮缩放与透明度调节。
- **滚动长截图 & 纯 Rust 录 GIF**：截图工具栏一键发起长截图（自动跳过网页顶部固定导航栏防重复拼接）与纯 Rust 区域录 GIF（支持全局 `F8` 暂停/继续、`F9` 完成保存，静止画面自动合并瘦身）。
- **离线 OCR & 多后端翻译**：支持离线 PP-OCRv4（一键下载，闲置 90 秒自动卸载释放内存）+ Windows 内置 WinRT OCR 免下载兜底；翻译支持本地模型接口、OpenAI 兼容接口与免费接口自动切换。

---

## ⌨️ 常用快捷键速查

| 场景 | 快捷键 / 手势 | 功能 |
| :--- | :--- | :--- |
| **全局** | `Ctrl + Alt + A` / `O` / `T` / `D` | 区域截图 / 截图 OCR / 截图翻译 / 全局划词翻译 |
| **截图遮罩** | `O` / `T` / `P`（或 `F3`） / `E` / `X` | 原位 OCR / 原位翻译 / 置顶贴图 / 橡皮擦 / 文字标注 |
| **截图遮罩** | `右键` | 分层回退（退文字 → 退原位 → 退工具 → 清选区 → 退截图，防止误关丢图） |
| **截图遮罩** | `方向键` / `Ctrl+方向键` / `Shift+方向键` / `滚轮` | 1px 移动 / 扩大 / 缩小选区 / 实时调画笔粗细 |
| **截图遮罩** | `Ctrl + C` / `Ctrl + S` / `Ctrl + Z` / `Ctrl + Shift + Z` | 复制（图或选中文字）/ 保存 PNG / 撤销 / 重做 |
| **贴图窗口** | `双击` 或 `Esc` 或右上角 `×` / `中键` / `Shift+双击` | 关闭贴图 / 还原 100% / 折叠为缩略图 |
| **贴图窗口** | `Space` / `R` / `H` / `V` / `滚轮` / `1–9, 0` | 开关原地标注 / 旋转 90° / 水平翻转 / 垂直翻转 / 缩放 / 透明度 |
| **录 GIF** | 全局 `F8` / 全局 `F9` / `Esc` | 暂停或继续 / 完成并保存 GIF / 取消 |

---

## ❓ 常见问题与避坑指南

1. **微信输入法提示「声音太小」或识别不出字？**
   - 99% 是因为 `CABLE Output` 录音格式不是 `1 通道 16 位 48000 Hz`（VB-Cable 默认或 Oink 音频插件安装后会将其改为 2 声道 24-bit 或 16 声道）。
   - **解决**：按 `Win + R` 运行 `mmsys.cpl` → 录制 → 双击 `CABLE Output` → 高级 → 改为 **`1 通道，16 位，48000 Hz`**；如装了 Oink 请关闭 Oink 的音频/麦克风共享。
2. **副电脑（电脑 B）收不到主电脑转发的语音？**
   - 检查三项：① 两台电脑在同一个局域网或 Tailscale 网络中，主电脑填写的副电脑 IP 正确；② 副电脑防火墙放行了 UDP `39821` 端口；③ 副电脑的 `CABLE Output` 已设为默认麦克风且为 `1 通道 16 位 48000 Hz`。
3. **如何彻底卸载并还原系统设置？**
   - 运行解压目录中的 `release\uninstall.ps1` 即可完整移除程序、后台计划任务并还原相关注册表项。

<details>
<summary><b>🔧 点击展开：权限隔离架构与从源码编译说明</b></summary>

### 进程权限隔离与内存占用

| 进程 | 权限 | 职责与常驻内存 |
| :--- | :--- | :--- |
| `dangbei-etw.exe` | `SYSTEM` 计划任务 | 仅订阅 Windows 蓝牙 `BthPort` 实时 ETW 流并通过本地受限命名管道转发数据包（**~3–6 MB**）。 |
| `dangbei-suite.exe` | 普通用户 | 托盘常驻、纯 Rust SBC 解码、WASAPI 推流、双机 UDP 转发/接收、按键映射、原生截图与贴图（**~8–10 MB**）。 |
| `dangbei-suite.exe --ui` | 普通用户（按需） | Material Design 3 设置界面，关闭即退出并释放 100% 显存与内存。 |
| `dangbei-suite.exe --ocr-worker` | 普通用户（按需） | 仅在调用离线 PP-OCRv4 时拉起，闲置 90 秒自动退出（平时 **0 MB**）。 |

### 从源码构建（Windows 10/11 x64 + Rust 1.85+ MSVC）

```powershell
# 运行全工作区测试（103/103）
cargo test --workspace -- --test-threads=1

# 打包发行版（dist\dangbei-remote-suite-v<ver>-win-x64.zip）
.\release\package-release.ps1

# 安装到 %ProgramFiles%\DangbeiRemoteSuite
.\release\install.ps1
```

</details>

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
