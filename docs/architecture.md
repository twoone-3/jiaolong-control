# 架构

## 设计目标

1. **原生、轻量**：纯 Rust 桌面进程 + GPUI Kit，不依赖 .NET / WebView2。
2. **分层清晰**：OS 与硬件访问只出现在 `jlc-core`；展示逻辑可单测；GPUI 只消费纯数据结构。
3. **安全优先**：任何硬件写入都必须可回滚；读不到数据时诚实地显示“未知/需要权限”，不伪造数值。
4. **可移植的工程结构**：参考 Argus 的多 crate workspace，方便逐模块替换实现。

## 分层

| 目录 | 职责 | 依赖 |
|---|---|---|
| `crates/jlc-core` | 领域模型（模式、供电、遥测）、Win32 电源 API、WMI 查询、厂商 ACPI-WMI 协议 | `sysinfo`、`wmi`、`windows` |
| `crates/jlc-view-logic` | 模式配色与文案、单位换算/格式化等纯展示规则 | 无（可在任意平台单测） |
| `crates/jlc-app` | 采样线程、不可变 `Snapshot`、设置持久化 | `jlc-core`、`serde` |
| `src-gpui` | GPUI Kit 桌面外壳：标题栏、侧栏、概览卡片、刷新订阅 | `gpui-kit`、`jlc-app`、`jlc-view-logic` |

`jlc-core` 不依赖任何 UI 或 `jlc-app`；`jlc-view-logic` 不依赖 OS 接口与 GPUI。改动界面不会碰到硬件代码，反之亦然。

## 数据流

`jlc-app::Sampler` 启动一个后台线程，独占以下非线程安全资源：

- `sysinfo::System` / `sysinfo::Disks`
- `wmi::WMIConnection`（COM 连接绑定到创建它的线程）

每个采样周期：

1. `SystemSampler::sample()` 刷新 CPU、内存、磁盘，并读取 Win32 电源状态。
2. 每 3 秒调用一次 `VendorWmi::read_info()` 读取固件状态。
3. 组装不可变 `Arc<Snapshot>`，写入 `RwLock<Arc<Snapshot>>`。

GPUI 视图在 `Dashboard::new` 中启动一个 500ms 的轻量循环：只有 `sampled_at_unix_ms` 变化时才更新本地 `Arc<Snapshot>` 并 `cx.notify()`，不阻塞 UI 线程。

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

v0.1 使用的只读方法：

| 方法号 | 名称 | 解析 |
|---|---|---|
| 8 | `SystemPerMode` | `OutData[4]`：`0` 游戏 / `1` 狂飙 / `2` 办公 |
| 13 | `CPUGPUFanSpeed` | 偏移 `4–5` 为 CPU RPM（小端 u16），偏移 `6–7` 为 GPU RPM；`0xFFFF` 表示无数据 |
| 19 | `SystemAcType` | `OutData[4]`：`1` USB-C / `2` 圆口 |
| 21 | `MaxFanSpeed` | `OutData[4]`：最高风扇档位（如 35） |

写入方法定义在 `jlc-core::vendor::VendorWmi`（`set_system_mode`、`set_max_fan_level`、`set_max_fan_switch`）。v0.2 只开放了 **`SystemPerMode`（方法 8）** 的切换；其余写入方法尚未被 UI 调用。

## 控制命令通道（v0.2）

`VendorWmi` 的 WMI 连接绑定在采样线程上，因此写操作也必须在同一线程执行：

```text
GPUI 点击模式卡片
   │ Sampler::set_system_mode(mode)   （同步等待，5 秒超时）
   ▼
mpsc::Sender<Command::SetSystemMode> ──► 采样线程
                                          ├─ validate_mode_change()
                                          │    ├─ 厂商接口可用？
                                          │    ├─ 当前为交流电源？
                                          │    └─ 不是 USB-C 供电？
                                          ├─ vendor.set_system_mode(mode)
                                          ├─ vendor.read_info() 读回校验
                                          └─ publish_vendor() 立即更新快照
   ◄── Result<(), ControlError> ──────────┘
```

纯规则函数 `validate_mode_change()` 有单元测试覆盖（不可用 / 电池 / 电源未知 / USB-C / 交流+圆口）。UI 在失败时显示提示条；成功后以读回快照中的固件模式为准。

### 权限

- 访问 `MICommonInterface` 需要管理员权限；非管理员会收到 `WBEM_E_ACCESS_DENIED (0x80041003)`。
- 采样器会捕获该错误并标记 `VendorInfo::available = false`，界面显示“需要管理员权限”并保留系统遥测。
- 不静默吞掉错误：`VendorInfo::error` 保留原始信息，方便排查。

## 写入控制的安全要求

v0.2 的模式切换已实现第 1、4 条；其余写入（风扇、功耗墙、显卡时钟）在接入前必须满足全部要求：

1. **AC / Type-C 门控**（已用于模式切换）：非 AC 不切换性能模式；USB-C 供电时不切换狂飙/游戏/办公模式。
2. **退出复位**：风扇上限、显卡核心时钟、自定义功耗墙在程序退出、用户注销/关机时必须恢复默认（参考原版 `ShutdownButton` 的复位序列）。
3. **写前校验**：滑块范围与固件能力匹配（如 SPL 范围取决于 CPU：R7 75–85 W / R9 95–105 W）。
4. **失败回滚**（已用于模式切换）：写入后读回真实模式；失败时 UI 不能假装成功。
5. **不留下“半写入”状态**：自定义模式退出时同步恢复显卡核心时钟与风扇策略。
6. **审计日志**：每次写入记录方法号、参数、结果（不记录隐私数据）。

## 与 Argus 的对照

| 方面 | Argus | JiaoLong Control |
|---|---|---|
| UI | GPUI Kit | GPUI Kit |
| Windows 绑定 | `windows-rs` | `windows` + `wmi` |
| 分层 | `argus-core` / `argus-app` / `argus-view-logic` / `src-gpui` | `jlc-core` / `jlc-app` / `jlc-view-logic` / `src-gpui` |
| 数据发布 | 采样线程 → `Arc<Snapshot>` | 相同 |
| 提权 | 可选特权服务 + PawnIO | 当前直接要求管理员读取 ACPI-WMI；后续可评估独立特权 helper |
| 写入硬件 | 基本只读（进程操作除外） | v0.2 已接入固件模式切换；其余写入按上面的安全清单推进 |

Argus 使用 AGPL-3.0 许可；本项目仅参考其公开文档中的架构描述，未复制其源代码。
