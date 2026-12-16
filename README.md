# 蛟龙控制中心 · JiaoLong Control

> 用 **Rust + GPUI Kit** 重写的蛟龙游戏控制中心（实验性项目）。  
> 技术栈与分层思路参考了 [Ray-lea/Argus](https://github.com/Ray-lea/Argus)，但本项目是独立的 Rust 实现，不包含 Argus 或厂商原版的任何代码与二进制文件。

![系统概览](docs/images/dashboard.png)

## 当前状态

**v0.2.0 早期预览 · 模式切换已接入**。

- 原生 Windows 窗口（Rust + GPUI Kit，自绘纯黑标题栏，无 WebView / .NET 运行时依赖）
- 每 1 秒刷新系统遥测：CPU 使用率 / 频率、内存、主硬盘、供电与电池状态
- 设备信息：处理器、显卡、操作系统、核心 / 线程数、主机名、运行时间
- 通过厂商 **ACPI-WMI**（`MICommonInterface` / `MiInterface`）读取：固件当前模式、CPU / GPU 风扇转速、风扇上限档位、供电接口类型
- **点击模式卡片切换固件性能模式**（狂飙 / 游戏 / 办公）：
  - 仅交流电源下允许切换；USB-C 供电时拒绝切换（沿用原版控制中心规则）
  - 写入后读回固件模式校验；失败会回滚 UI 并显示提示条
  - 非管理员或接口不可用时给出明确错误提示，不会假装切换成功
- 四个性能模式（狂飙 / 游戏 / 办公 / 自定义）的配色：红 `#FF5252`、橙 `#FF8A5B`、蓝 `#4CC2FF`、紫 `#A78BFA`
- 没有管理员权限时自动降级为“仅系统遥测”，并在界面上给出明确提示

**还没做**（见 [路线图](docs/roadmap.md)）：风扇上限/曲线写入、自定义调参、托盘常驻、开机自启、安装包与代码签名。v0.2 唯一会写入硬件的是 `SystemPerMode`（模式切换）。

## 技术栈

| 层 | 选型 |
|---|---|
| 语言 | Rust 1.100+（edition 2024） |
| UI | [GPUI Kit](https://gpui-kit.com/) 1.0（基于 Zed 的 GPUI，Apache-2.0） |
| Windows 接口 | `windows`（Win32 电源 API）、`wmi`（ACPI-WMI 协议） |
| 系统遥测 | `sysinfo` |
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
  ├─ sysinfo  ──────────────► Telemetry
  ├─ Win32 电源 API ────────► PowerStatus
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

> 以管理员身份运行后，点击模式卡片即可切换固件性能模式（会校验 AC / USB-C 供电条件并读回固件状态）。风扇上限、功耗墙、显卡时钟等其余设置目前仍是只读。

## 已验证环境

- 机型：Jiaolong Series MRID6（同方 / 机械革命模具）
- CPU：AMD Ryzen 7 7745HX with Radeon Graphics
- GPU：NVIDIA GeForce RTX 4060 Laptop GPU
- 系统：Windows 11 Pro 11 (26300)
- 其他机型通常没有 `MICommonInterface`，此时自动降级为系统遥测。

## 关于原版与合规

- 原版控制中心是闭源 .NET/WPF 应用。本项目是**从零编写的 Rust 实现**，没有复制原版的 C# 源码、BAML、图标或第三方 DLL。
- 厂商接口信息（ACPI-WMI 方法号、字节布局）来自对设备接口的互操作观察，仅用于让本机硬件在开源软件中可读/可控。
- 本项目不包含 `KaronOC.dll`、`NvAPIWrapper`、`WinRing0` 等驱动或厂商二进制；后续若接入显卡超频/风扇曲线，会优先使用厂商公开接口或有明确再分发许可的方案。
- Argus 采用 AGPL-3.0，本项目**只参考其公开文档中的架构与工程思路**，没有复制其代码；GPUI Kit 与 GPUI 均为 Apache-2.0。

## 参与贡献

欢迎 Issue / PR。提交前请阅读 [CONTRIBUTING.md](CONTRIBUTING.md)，并确保 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 通过。

## 许可证

[Apache License 2.0](LICENSE) © JiaoLong Control contributors

---

### English summary

**JiaoLong Control** is an experimental Rust rewrite of a gaming-laptop control center for Mechrevo JiaoLong laptops, built with **GPUI Kit** (the same native Rust UI stack used by Argus) and `windows-rs` / `wmi`. v0.2 adds **firmware performance-mode switching** (with AC / USB-C safety gates and read-back verification) on top of the read-only telemetry preview: system metrics, device info, power state and vendor ACPI-WMI status (firmware mode, fan RPM, fan limit, adapter type; admin required). Fan control, custom tuning, tray support and packaging are on the roadmap. Licensed under Apache-2.0.
