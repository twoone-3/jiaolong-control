# 截图

- `dashboard.png`：v0.4 Fluent 2.0 概览页（深石板灰蓝背景、图标导航栏、Bento 卡片、环形仪表盘；非管理员模式下降级显示需要管理员权限，GPU 数据来自 NVML）。
- `custom-tuning.png`：v0.4 自定义调参页（温度墙 89 ℃、SPL 82 W、SPPT 105 W、显卡核心时钟 100 MHz）。

重新截图（需要先 `cargo build -p jiaolong-control`）：

```powershell
cargo run -p jiaolong-control
```

若要截取管理员模式下的完整厂商接口数据与自定义模式运行状态，请以管理员身份启动程序后再截图。
