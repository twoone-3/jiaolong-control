# 蛟龙控制中心 · JiaoLong Control

> 面向 **机械革命 蛟龙 16 Pro** 的 Rust 原生控制中心（实验性项目）。  
> 用 **Rust + GPUI Kit** 从零重写；技术栈与分层思路参考 [Ray-lea/Argus](https://github.com/Ray-lea/Argus)。界面按自己的设计发挥，不沿用原版/第三方控制台的布局。

![系统概览](docs/images/dashboard.png)

![自定义调参](docs/images/custom-tuning.png)

![频率调节](docs/images/clocks.png)

![设置](docs/images/settings.png)

## 项目边界

- **只针对机械革命 蛟龙 16 Pro**（本机：AMD Ryzen 7 7745HX / NVIDIA RTX 4060 Laptop GPU，主板识别 `Jiaolong Series MRID6`）。其他机型的传感器覆盖不在目标范围内。
- 控制通道使用固件自带的 **ACPI-WMI**（`MICommonInterface`）以及显卡时钟用的 `KaronOC.dll`（运行时加载，不随仓库分发；放到 exe 同目录或设置 `KARONOC_DLL` 环境变量）。
- 界面完全独立设计：**Fluent Design 2.0 风格**的深石板灰蓝界面（亚克力质感卡片）+ 极窄图标导航栏 + Bento Grid 模块化卡片；不需要兼容原版或第三方 UI。
- 旧版第三方 C#/WPF 控制台仅用于确认协议与行为，现已从本机移除；本项目完全独立。

## 当前状态

**v0.5.0 · 概览页风扇控制 + 频率调节页 + 设置页**。

### 界面设计

- 主背景 `#13161C`，卡片 `#1C212B` + 1px 半透明微光描边 `rgba(255,255,255,0.08)` + 12px 圆角
- 全局强调色只有两种：**电光青 `#00E5FF`** 与 **琥珀橙 `#FF9100`**（仅用于狂暴模式与高温警示）
- 左侧 64px 极窄图标导航栏（概览 / 自定义调参 / 频率调节 / 设置，带悬浮提示）
- 右侧 Bento Grid：CPU / GPU / 风扇卡片（风扇卡片内直接调节转速上限）+ 性能模式 / 内存 / 存储模块
- 图标使用 GPUI Kit `AllAssets` 的完整 Lucide 图标集
- 硬件读数使用无衬线等宽数字字体（Bahnschrift）、极细 3px 线性进度条与环形仪表盘；克制、通透，无斜切角与厚重渐变
- 字号整体放大：最小可见文字 13px、正文 13.5–14.5px、标题 15–23px，接近终端默认字号的可读性
- 操作反馈使用**应用中下方浮出的 Toast**（6 秒自动消失），不占用页面布局、不推动卡片

### 功能

- 原生 Windows 窗口（Rust + GPUI Kit，自绘标题栏，无 WebView / .NET 运行时依赖）
- 每 1 秒刷新系统遥测：CPU 使用率 / 频率、内存、主硬盘、供电与电池状态
- **NVIDIA GPU 实时遥测（NVML）**：GPU 使用率、温度、功耗、核心频率、显存占用（无需管理员权限）
- 通过厂商 **ACPI-WMI** 读取：固件当前模式、CPU 温度计（方法 22）、CPU / GPU 风扇转速、风扇转速上限（RPM）、供电接口类型、自定义功耗状态
- **点击模式卡片切换固件性能模式**（狂飙 / 游戏 / 办公）：
  - 仅交流电源下允许切换；USB-C 供电时拒绝切换
  - 写入后读回固件模式校验；失败时显示提示条，不假装成功
  - 在自定义模式下切换其他模式会先退出自定义并恢复默认显卡时钟
- **自定义调参页**（图标导航栏「自定义调参」或点击自定义模式卡片进入）：
  - CPU 温度墙：44–100 ℃
  - 长时功耗墙 SPL：R7 75–85 W / R9 95–105 W
  - 短时功耗墙 SPPT：105–120 W
  - 显卡核心时钟偏移：0–200 MHz（100 为默认；通过 `KaronOC.dll` 写入）
  - 步进按钮（− / +）与**可拖动滑块**调整，草稿持久化到 `%APPDATA%\JiaoLongControl\settings.json`
  - 「应用并进入自定义模式」/「应用更改」/「退出自定义模式」/「恢复默认」；退出时关闭自定义功耗并恢复默认显卡时钟
- **概览页风扇卡片**：
  - CPU 风扇环形 RPM 仪表 + GPU 风扇转速
  - 风扇转速上限直接在卡片上以 **RPM** 显示和调节（例如 5300 RPM；固件值每 1 代表 100 RPM），支持 − / + 步进（每次 100 RPM）与**拖动滑块**，松开即写入 `MaxFanSpeedSwitch=ON` 与 `MaxFanSpeed`（方法 20 / 21）并读回校验
  - **每个性能模式独立保存转速上限**（狂飙 / 自定义共用同一上限 5000–5800 RPM、游戏 3500–5000 RPM、办公 2200–3500 RPM；默认 5300 / 4300 / 2700 RPM，与旧版控制中心一致），切换模式（包括 Fn 快捷键等固件侧切换）时自动套用对应模式的保存值
  - 受管理员权限、交流电源、非 USB-C 供电校验，失败通过底部 Toast 提示
- **频率调节页**（图标导航栏「频率调节」）：
  - **显卡频率上限**：400–2450 MHz 滑块（步进 50 MHz），开启后执行 `nvidia-smi -lgc 0,max` 限制最高频率
  - **显卡锁定频率**：400–2450 MHz 滑块（默认 2300 MHz），开启后执行 `nvidia-smi -lgc lock,lock` 并读回 `clocks.gr` 校验；锁频优先于上限，关闭后按仍开启的上限回写或 `-rgc` 解除
  - **CPU 最高频率**：1500–5400 MHz 滑块（默认 3000 MHz），通过 Windows 电源方案处理器性能设置（`PROCFREQMAX`，AC/DC 同步）限制频率；关闭时写 0 解除限制
  - **关闭睿频**：通过处理器性能提升模式（`PERFBOOSTMODE`）关闭 / 恢复睿频
  - **Windows 电源模式**：最佳能效 / 平衡 / 最佳性能（Windows 11 电源覆盖方案 `powercfg /overlaysetactive`），启动时从注册表读取当前值
  - 所有开关与滑块松开立即生效并保存到 `settings.json`；显卡上限 / 锁频在下次启动时会自动重新应用；「恢复默认」解除显卡限制、取消 CPU 频率上限、恢复睿频并切回平衡模式
  - 缺少管理员权限时显卡锁频会提示「需要管理员权限才能修改显卡频率」
- **启动与托盘**（设置页「启动与托盘」）：
  - **开机自启**：启用 / 禁用计划任务「蛟龙」（登录后延迟 5 秒、最高权限）；启动时直接读取任务 XML 的实际状态
  - **静默启动**：为计划任务添加 / 移除 `--silent` 参数，自启动时不显示窗口、直接驻留系统托盘；启动期间采样线程处于暂停状态，不读取任何数据
  - **关闭时最小化到托盘**：开启后点击窗口关闭按钮仅隐藏到托盘；托盘期间采样线程与前端快照读取全部暂停（不读 sysinfo / NVML / 厂商 ACPI-WMI），从托盘恢复后立即恢复采样
  - **系统托盘**：左键双击显示并激活主窗口，右键菜单提供「显示主窗口」与「退出」
- **设置页**（图标导航栏「设置」）：
  - 采样刷新间隔：0.5 秒 / 1 秒 / 2 秒，**运行时立即生效**并保存
  - 查看配置文件路径、打开配置目录、恢复默认设置（只重置本地配置，不写固件）
  - 系统与权限信息：适配机型、版本、开机任务、固件接口、KaronOC.dll 加载状态、写入前提
- 界面精简：无独立风扇页，卡片只保留数值、单位与必要操作，说明文字不再重复堆叠
- 没有管理员权限时自动降级为“仅系统遥测”，并明确提示需要管理员权限

**还没做**（见 [路线图](docs/roadmap.md)）：显卡 / 显存超频（NVAPI）、温度曲线、键盘与氛围灯 RGB、独显直连 / Fn / 触摸板 / 数字键锁定等系统开关、音效与 OSD、风扇曲线编辑、安装包与代码签名。

## 技术栈

| 层 | 选型 |
|---|---|
| 语言 | Rust 1.100+（edition 2024） |
| UI | [GPUI Kit](https://gpui-kit.com/) 1.0（基于 Zed 的 GPUI，Apache-2.0） |
| Windows 接口 | `windows`（Win32 电源 API）、`wmi`（ACPI-WMI 协议） |
| 系统遥测 | `sysinfo`、`nvml-wrapper`（NVIDIA GPU 遥测） |
| 序列化 / 错误 | `serde` / `serde_json` / `thiserror` |
| 日志 | `tracing` / `tracing-subscriber` |

与 Argus 相似的地方：**纯 Rust 原生桌面进程、按层拆分 crate、采样线程产出不可变 `Arc<Snapshot>` 交给 UI**。  
不同的地方：Argus 是“只读任务管理器”，本项目未来涉及固件写入（模式、风扇、功耗墙），因此需要额外的安全门控与退出复位设计。

## 仓库结构

```text
jiaolong-control/
├─ crates/
│  ├─ jlc-core/          # 领域模型、系统遥测、厂商 ACPI-WMI 协议
│  ├─ jlc-view-logic/    # 纯展示逻辑：模式配色、单位格式化（无 OS / UI 依赖，可单测）
│  └─ jlc-app/           # 采样线程调度、不可变 Snapshot、设置持久化
├─ src-gpui/             # GPUI Kit 桌面外壳：标题栏、侧栏、概览页
├─ docs/                 # 架构、路线图、截图
├─ .github/workflows/    # Windows CI（fmt / clippy / test / build）
├─ Cargo.toml            # workspace
└─ LICENSE               # Apache-2.0
```

数据流：

```text
采样线程 (jlc-app::Sampler)
  ├─ sysinfo ───────────────► CPU / 内存 / 磁盘 Telemetry
  ├─ Win32 电源 API ────────► PowerStatus
  ├─ nvml-wrapper ──────────► NVIDIA GPU 使用率 / 温度 / 功耗 / 显存 / 时钟
  ├─ Win32_VideoController ─► GPU 名称（启动时一次）
  └─ ACPI-WMI MiInterface ──► VendorInfo（每 3 秒）
                 │
                 ▼
        Arc<Snapshot>（不可变）
                 │ 每 500ms 检查并替换
                 ▼
       GPUI Dashboard::render
```

更详细的分层与权限模型见 [docs/architecture.md](docs/architecture.md)。

## 构建与运行

前置条件：

- Windows 10 22H2 / Windows 11（x64）
- Rust stable（MSVC 工具链）：`rustup default stable-x86_64-pc-windows-msvc`
- Visual Studio Build Tools（“使用 C++ 的桌面开发”工作负载）与 Windows SDK
- 首次构建需要下载 GPUI Kit / GPUI 依赖，耗时较长

```powershell
# 开发运行
cargo run -p jiaolong-control

# 运行测试
cargo test --workspace

# 发布构建 → target\release\jiaolong-control.exe
cargo build --release -p jiaolong-control
```

> 发布构建使用了 LTO + strip，首次编译会比较慢；release 版本不显示控制台窗口，调试日志可通过 `RUST_LOG=debug` 在 debug 构建中查看。

### 读取固件状态需要管理员权限

厂商 ACPI-WMI 实例 `ACPI\PNP0C14\MIFS_0` 需要管理员权限；非管理员运行时 `MiInterface` 会返回 `0x80041003`（访问被拒绝）。此时界面显示“需要管理员权限”，但系统遥测仍然可用。请以管理员身份启动 `jiaolong-control.exe` 来读取固件模式与风扇状态。

> 以管理员身份运行后，点击模式卡片即可切换固件性能模式；在「自定义调参」页点击「应用并进入自定义模式」会通过 `CPUPower` 写入温度墙 / SPL / SPPT，并通过 `KaronOC.dll` 写入显卡核心时钟偏移。所有写入都会校验供电条件与参数范围。

### 显卡核心时钟与 KaronOC.dll

`KaronOC.dll` 不随仓库提交。启用显卡时钟偏移前，请把它复制到可执行文件所在目录（例如 `target\debug\` 或 `target\release\`），或者设置环境变量 `KARONOC_DLL` 指向它。缺失该 DLL 时，CPU 调参与模式切换仍可使用，只有修改显卡时钟会提示缺少 DLL；默认值 100 不需要该 DLL。

## 已验证环境

- 机型：机械革命 蛟龙 16 Pro（本机识别为 `Jiaolong Series MRID6`）
- CPU：AMD Ryzen 7 7745HX with Radeon Graphics
- GPU：NVIDIA GeForce RTX 4060 Laptop GPU
- 系统：Windows 11 Pro 11 (26300)

## 与旧版的关系

- 旧版是第三方魔改的 C#/WPF 控制台，本项目是独立的 Rust 实现，只面向蛟龙 16 Pro。
- 控制协议（ACPI-WMI 的方法号与字节布局）与原有行为一致，但界面、数据流和代码结构全部重写。
- Argus 采用 AGPL-3.0；本项目参考其公开的架构与工程思路，UI 技术栈使用 Apache-2.0 的 GPUI Kit / GPUI。

## 参与贡献

欢迎 Issue / PR。提交前请阅读 [CONTRIBUTING.md](CONTRIBUTING.md)，并确保 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 通过。

## 许可证

[Apache License 2.0](LICENSE) © JiaoLong Control contributors

---

### English summary

**JiaoLong Control** is an experimental Rust + **GPUI Kit** control center for the **Mechrevo JiaoLong 16 Pro** laptop. v0.5 adds **mode-aware fan speed control directly on the overview fan card** (RPM gauges, RPM stepping and maximum fan speed writing with read-back verification), a **clocks page** (GPU clock limit/lock via `nvidia-smi`, a CPU frequency cap, turbo boost toggle and the Windows power mode) and a **settings page** (live refresh interval, config folder actions, default reset, system/permission overview, startup & tray switches) with a **system tray icon** (close-to-tray, silent auto-start and paused sampling while hidden) on top of the **Fluent Design 2.0 inspired slate + acrylic Bento UI**, NVIDIA GPU telemetry via NVML, firmware performance-mode switching and the custom tuning page (CPU temperature wall, SPL, SPPT and GPU core clock offset via `KaronOC.dll`). Packaging is on the roadmap. Licensed under Apache-2.0.
