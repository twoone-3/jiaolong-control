# 架构

## 设计目标

1. **原生、轻量**：纯 Rust 桌面进程 + GPUI Kit，不依赖 .NET / WebView2。
2. **分层清晰**：OS 与硬件访问只出现在 `jlc-core`；展示逻辑可单测；GPUI 只消费纯数据结构。
3. **安全优先**：任何硬件写入都必须可回滚；读不到数据时诚实地显示“未知/需要权限”，不伪造数值。
4. **可移植的工程结构**：参考 Argus 的多 crate workspace，方便逐模块替换实现。

## 分层

| 目录 | 职责 | 依赖 |
|---|---|---|
| `crates/jlc-core` | 领域模型（模式、供电、遥测）、Win32 电源 API、WMI 查询、厂商 ACPI-WMI 协议、NVML GPU 遥测、`nvidia-smi` 显卡调频、Windows 电源方案调频 | `sysinfo`、`wmi`、`nvml-wrapper`、`windows`、`libloading` |
| `crates/jlc-view-logic` | 模式配色与文案、单位换算/格式化等纯展示规则 | 无（可在任意平台单测） |
| `crates/jlc-app` | 采样线程、不可变 `Snapshot`、设置持久化、控制命令通道 | `jlc-core`、`jlc-view-logic`、`serde` |
| `src-gpui` | GPUI Kit 桌面外壳：Fluent 2.0 主题、图标导航栏、Bento 卡片、环形仪表、概览页风扇卡片、频率调节页、设置页、Toast、刷新订阅 | `gpui-kit`、`jlc-app`、`jlc-view-logic` |

### 界面主题（v0.4）

`src-gpui/src/theme.rs` 定义 Fluent Design 2.0 风格的深石板灰蓝调色板：主背景 `#13161C`、卡片 `#1C212B`（90% 不透明，透出底层极淡的环境光斑）、1px `rgba(255,255,255,0.08)` 描边、12px 圆角。强调色只有电光青 `#00E5FF` 与琥珀橙 `#FF9100`；琥珀橙仅用于狂暴模式与高温警示（CPU ≥ 90 ℃、GPU ≥ 85 ℃、错误提示）。硬件数字使用 `Bahnschrift`（无衬线等宽感数字），环形仪表来自 GPUI Kit 的 `ProgressCircle`，线性进度条为 3px 细条。界面最小可见文字为 13px，正文 13.5–14.5px，标题 15–23px。操作反馈通过 `notice_toast` 以绝对定位浮层显示在应用底部居中，不参与布局流。

`jlc-core` 不依赖任何 UI 或 `jlc-app`；`jlc-view-logic` 不依赖 OS 接口与 GPUI。改动界面不会碰到硬件代码，反之亦然。

## 数据流

`jlc-app::Sampler` 启动一个后台线程，独占以下非线程安全资源：

- `sysinfo::System` / `sysinfo::Disks`
- `wmi::WMIConnection`（COM 连接绑定到创建它的线程）
- `nvml_wrapper::Nvml`（NVIDIA 驱动提供的 NVML，无需管理员权限）

每个采样周期：

1. `SystemSampler::sample()` 刷新 CPU、内存、磁盘，读取 Win32 电源状态，并通过 NVML 读取 GPU 使用率、温度、功耗、显存、核心时钟（没有 NVIDIA 显卡或驱动时字段为空）。
2. 每 3 秒调用一次 `VendorWmi::read_info()` 读取固件状态（含 CPU 温度计方法 22）。
3. 组装不可变 `Arc<Snapshot>`，写入 `RwLock<Arc<Snapshot>>`。

GPUI 视图在 `Dashboard::new` 中启动一个 120ms 的轻量循环：先处理托盘命令字；窗口隐藏到托盘或静默启动时直接跳过快照读取（采样线程同步暂停）；可见时只有 `sampled_at_unix_ms` 变化才更新本地 `Arc<Snapshot>` 并 `cx.notify()`。

## 厂商 ACPI-WMI 协议

命名空间 `ROOT\WMI`，类 `MICommonInterface`，实例 `ACPI\PNP0C14\MIFS_0`，方法 `MiInterface`。

请求包为 32 字节：

| 偏移 | 含义 |
|---|---|
| `0..1` | 保留（0） |
| `1` | 方法类型：`250` = Get，`251` = Set |
| `2` | 保留（0） |
| `3` | 方法号 |
| `4..31` | 负载 / 参数 |

响应包为 `OutData` 字节数组，数据从偏移 `4` 开始。

使用的方法：

| 方法号 | 名称 | 读写 | 解析 |
|---|---|---|---|
| 8 | `SystemPerMode` | Get / Set | `OutData[4]` / 负载 `[mode]`：`0` 游戏 / `1` 狂飙 / `2` 办公 |
| 13 | `CPUGPUFanSpeed` | Get | 偏移 `4–5` 为 CPU RPM（小端 u16），偏移 `6–7` 为 GPU RPM；`0xFFFF` 表示无数据 |
| 19 | `SystemAcType` | Get | `OutData[4]`：`1` USB-C / `2` 圆口 |
| 21 | `MaxFanSpeed` | Get / Set | `OutData[4]`：最高风扇转速（固件单位 100 RPM，如 35 表示 3500 RPM，与旧版界面 `MaxFanSpeed + "00"` 一致） |
| 22 | `CPUThermometer` | Get | `OutData[4]`：CPU 温度（℃），超出 1–125 视为无效 |
| 23 | `CPUPower` | Get / Set | Get：`OutData[4]` 自定义状态（`0` 关闭 / `1` 开启）；Set 负载 `[sub, value]`：`0`/`1` 关闭/开启自定义模式，`2` SPL，`3` SPPT，`4` 温度墙 |

v0.3 / v0.4 已开放：`SystemPerMode`（模式切换）、`CPUPower`（自定义功耗配置）与 `CPUThermometer`（只读温度）。v0.5 开放了风扇转速上限写入：先写 `MaxFanSpeedSwitch=1`，再写 `MaxFanSpeed=固件值`（22–58，对应 2200–5800 RPM），然后 `read_info()` 读回校验。界面通过 `jlc_view_logic::fan_level_rpm()` 换算并直接显示为 RPM（数值 × 100）。范围随当前模式变化：狂飙 / 自定义 5000–5800 RPM、游戏 3500–5000 RPM、办公 2200–3500 RPM（纯函数 `validate_fan_change` 有单元测试覆盖）。

`AppSettings` 的 `fan` 字段保存三个模式各自的转速上限（`fastest` / `playing` / `work`，默认 53 / 43 / 27（即 5300 / 4300 / 2700 RPM），与旧版控制中心一致）。在概览页风扇卡片点击 − / + 会立即写入并保存到当前模式，拖动滑块时界面本地预览 RPM，松开鼠标后写入一次（与 − / + 走同一校验与读回流程）；自定义调参页四个参数同样使用滑块，拖动时只更新本地草稿，松手后若处于自定义模式则调用 `update_custom`，否则保存草稿；通过模式卡片切换、进入 / 退出自定义模式时，程序在固件切换成功后自动写入目标模式保存的转速上限；若外部（Fn 快捷键 / OSD）改变 `SystemPerMode`，轮询发现模式变化后同样会自动套用对应模式保存的上限。自定义模式与狂飙模式共用 `fastest` 槽位。

### 设置与采样间隔

`AppSettings` 保存在 `%APPDATA%\JiaoLongControl\settings.json`，包含 `refresh_interval_ms`、`custom` 草稿、每模式风扇上限 `fan`、频率控制 `clocks`、`silent_start` 与 `close_to_tray`。设置页的 0.5 / 1 / 2 秒选项通过 `Sampler::set_refresh_interval()` 发送 `Command::SetRefreshInterval`，采样线程立即更新本地的 `interval` 并继续按新间隔轮询；无需重启程序。

### 自定义调参（v0.3）

- 温度墙范围 44–100 ℃；SPL 按 CPU 型号：R7 75–85 W / R9 95–105 W；SPPT 105–120 W。
- 进入自定义模式：`CPUPower` 写入 `1`（开启）→ 温度墙 `[4, v]` → SPL `[2, v]` → SPPT `[3, v]`；随后读回 `CPUPower` 状态确认 `custom_mode == Some(true)`。
- 退出自定义模式：`CPUPower` 写入 `0`，并通过 `KaronOC.dll` 把显卡核心时钟恢复为 100。
- 在自定义模式下切换其他固件模式时，worker 会先执行退出自定义（含 GPU 时钟复位），再进行模式切换和读回校验。
- 参数值持久化在 `%APPDATA%\JiaoLongControl\settings.json` 的 `custom` 字段；旧版只有 `refresh_interval_ms` 的配置也能读取（serde 默认值）。

### 频率调节（v0.5）

- **显卡频率（`jlc-core::gpu_tune`）**：调用 `nvidia-smi`（`CREATE_NO_WINDOW`）。上限：`-lgc 0,<max>`；锁定：`-lgc <lock>,<lock>`（锁频优先，锁定后会轮询 `--query-gpu=clocks.gr` 校验当前时钟与目标误差 ≤20 MHz，失败返回读回错误）；两者都关闭：`-rgc`。范围 400–2450 MHz，步进 50 MHz。`nvidia-smi` 报权限错误时映射为「需要管理员权限才能修改显卡频率」。保存的显卡上限 / 锁频在 `Sampler::start_with_gpu_clocks` 启动时自动重新应用（驱动锁频不跨重启）。
- **CPU 最高频率与睿频（`jlc-core::cpu_tune`）**：不再通过 PowerShell 调 `powercfg`，而是直接调用 PowrProf：`PowerGetActiveScheme` + `PowerRead/WriteAC/DCValueIndex` + `PowerSetActiveScheme`，同时写交流与直流值并读回校验。`PROCFREQMAX`（`75b0ae3f-…`）写 1500–5400 MHz，0 表示不限制；`PERFBOOSTMODE`（`be337238-…`）写 0 关闭睿频、2 恢复。这些值保存在当前 Windows 电源方案中，天然跨重启与退出保留。
- **Windows 电源模式**：`powercfg /overlaysetactive OVERLAY_SCHEME_MIN | overlay_scheme_none | OVERLAY_SCHEME_MAX`，读回并校验注册表 `ActiveOverlayAcPowerScheme`（最佳能效 / 平衡 / 最佳性能）。启动时读取当前值作为初始状态。
- **命令通道**：`Command::SetGpuClock`、`SetCpuMaxFrequency`、`SetTurboDisabled`、`SetWindowsPowerMode`；UI 在成功后更新 `settings.clocks` 并保存，失败时回滚到已确认状态并弹出 Toast。拖拽滑块只预览数值，松手才写入硬件；「恢复默认」在 UI 侧逐项解除（仅对当前生效的项发送命令），部分失败时保留成功项并汇总报错。

### 系统托盘、自启动与暂停采样

- **托盘（`src-gpui/src/tray.rs`）**：独立线程创建隐藏消息窗口 `JiaoLongControlTrayClass`，用 `Shell_NotifyIconW` 添加 GDI 绘制的圆形闪电图标，支持左键双击显示主窗口、右键菜单「显示主窗口 / 退出」，并处理 `TaskbarCreated` 以在资源管理器重启后重新添加图标。托盘线程不触碰任何 GPUI/`Rc` 状态，只设置共享原子命令字（`PENDING_SHOW` / `PENDING_EXIT`）并直接 `ShowWindow` 主窗口；GPUI 主循环每 120ms 取走命令字。`TrayHandle` 在 `Dashboard` 释放时向托盘窗口发送 `WM_CLOSE`，移除图标。
- **关闭到托盘**：`main.rs` 通过 `window.on_window_should_close` 调用 `Dashboard::on_close_requested`；`close_to_tray` 开启时用 `ShowWindow(SW_HIDE)` 隐藏 HWND 并返回 `false`（不销毁窗口），同时设置 `in_tray = true` 并调用 `Sampler::set_paused(true)`。恢复时托盘线程显示窗口，主循环调用 `resume_from_tray()` 解除暂停并立即刷新快照。
- **静默启动**：计划任务在「静默启动」开启时带有 `--silent` 参数；`main` 读取设置与参数后以 `WindowOptions { show: false, focus: false }` 创建隐藏窗口，`Sampler::start_with_gpu_clocks_paused` 以暂停状态启动，`Dashboard` 初始 `in_tray = true`。若托盘创建失败会退回到显示主窗口，避免出现不可见的僵尸进程。
- **暂停语义**：`Sampler` 内部有 `paused: Arc<AtomicBool>`；worker 暂停时只等待 / 处理命令，不调用 `SystemSampler::sample()`、NVML 或 `VendorWmi::read_info()`；恢复后的第一个 tick 强制刷新厂商数据。
- **开机自启（`jlc-core::autostart`）**：通过 `schtasks /query /tn 蛟龙 /xml ONE` 解析任务状态（`<Enabled>false</Enabled>` 表示禁用，`<Arguments>` 是否含 `--silent`）；启用 / 禁用使用 `schtasks /change /enable|/disable`；修改静默参数使用 PowerShell `Set-ScheduledTask`（因为 `schtasks /change /tr` 会清空工作目录），并读回校验参数与工作目录。若当前进程非管理员则返回权限错误并回滚 UI 开关。

### 显卡核心时钟（KaronOC.dll）

- 通过 `libloading` 在运行时加载 `KaronOC.dll`，查找顺序：`KARONOC_DLL` 环境变量 → 可执行文件目录 → 当前目录。
- 调用 `GetPstatesLevel0Settings` / `ChangePstatesLevel0Settings`，重试 3 次；`reset()` 把值写回 100。
- DLL 不随仓库分发；缺失时 100 为无操作（不需要 DLL），修改为其他值会返回“未找到 KaronOC.dll”错误。

## 控制命令通道（v0.2 / v0.3）

`VendorWmi` 的 WMI 连接绑定在采样线程上，因此写操作也必须在同一线程执行：

```text
GPUI 点击模式卡片 / 调参页按钮
   │ Sampler::set_system_mode() / enter_custom() / update_custom() / leave_custom()
   │   （同步等待，5 秒超时）
   ▼
mpsc::Sender<Command> ──► 采样线程
                            ├─ validate_mode_change()      // 管理员 / AC / 非 USB-C
                            ├─ validate_custom_values()    // 范围 + CPU 型号 + GPU DLL
                            ├─ vendor.set_system_mode() / CPUPower 写入
                            ├─ KaronOC.apply_core_offset() / reset()
                            ├─ vendor.read_info()          // 读回校验
                            └─ publish_vendor()            // 立即更新快照
   ◄── Result<(), ControlError> ──────────┘
```

纯规则函数 `validate_mode_change()` 与 `validate_custom_values()` 有单元测试覆盖。UI 在失败时显示提示条；成功后以读回快照为准。非管理员点击调参页的「应用」会显示“厂商 ACPI-WMI 接口不可用”。

### 权限

- 访问 `MICommonInterface` 需要管理员权限；非管理员会收到 `WBEM_E_ACCESS_DENIED (0x80041003)`。
- 采样器会捕获该错误并标记 `VendorInfo::available = false`，界面显示“需要管理员权限”并保留系统遥测。
- 不静默吞掉错误：`VendorInfo::error` 保留原始信息，方便排查。

## 写入控制的安全要求

v0.3 的模式切换、自定义功耗配置与退出复位已实现第 1–5 条中的主要路径；剩余待办是程序退出/注销时的自动复位与审计日志：

1. **AC / Type-C 门控**（已用于模式切换与自定义调参）：非 AC 不切换性能模式；USB-C 供电时不切换。
2. **退出复位**（自定义模式已实现）：退出自定义模式或切换到其他模式时关闭 `CPUPower` 自定义状态并恢复显卡核心时钟 100；程序直接退出/注销时的自动复位仍待补充。
3. **写前校验**（已实现）：范围与 CPU 功耗墙能力匹配（R7 75–85 W / R9 95–105 W）。
4. **失败回滚**（已实现）：写入后读回真实模式/自定义状态；失败时 UI 不能假装成功。
5. **不留下“半写入”状态**（已实现）：进入自定义前先确认 GPU DLL 可用并写入 GPU 时钟；退出时同步复位。
6. **审计日志**：每次写入记录方法号、参数、结果（不记录隐私数据）——待补充。

## 与 Argus 的对照

| 方面 | Argus | JiaoLong Control |
|---|---|---|
| UI | GPUI Kit | GPUI Kit |
| Windows 绑定 | `windows-rs` | `windows` + `wmi` |
| 分层 | `argus-core` / `argus-app` / `argus-view-logic` / `src-gpui` | `jlc-core` / `jlc-app` / `jlc-view-logic` / `src-gpui` |
| 数据发布 | 采样线程 → `Arc<Snapshot>` | 相同 |
| 提权 | 可选特权服务 + PawnIO | 当前直接要求管理员读取 ACPI-WMI；后续可评估独立特权 helper |
| 写入硬件 | 基本只读（进程操作除外） | 已接入固件模式切换、自定义功耗/GPU 时钟与风扇转速上限写入 |

Argus 使用 AGPL-3.0 许可；本项目仅参考其公开文档中的架构描述，未复制其源代码。
