# 截图

- `dashboard.png`：v0.5 概览页（Fluent 2.0 深石板灰蓝背景、图标导航栏、Bento 卡片、环形仪表盘；非管理员模式下降级显示需要管理员权限，GPU 数据来自 NVML）。
- `custom-tuning.png`：自定义调参页（温度墙 89 ℃、SPL 82 W、SPPT 105 W、显卡核心时钟 100 MHz）。
- `clocks.png`：频率调节页（显卡频率上限 / 锁定频率、CPU 最高频率 / 关闭睿频、Windows 电源模式）。
- `settings.png`：设置页（刷新间隔、配置文件操作、启动与托盘开关、系统与权限信息）。

重新截图（需要先 `cargo build -p jiaolong-control`）：

```powershell
cargo run -p jiaolong-control
# 可选：$env:JLC_START_PAGE = 'overview' | 'custom' | 'clocks' | 'settings'
```

若要截取管理员模式下的完整厂商接口数据与自定义模式运行状态，请以管理员身份启动程序后再截图。
