# 截图

- `dashboard.png`：v0.3 概览页（非管理员模式下的降级显示；此时模式卡片显示为“只读预览”，点击会提示需要管理员权限）。
- `custom-tuning.png`：v0.3 自定义调参页（默认值：温度墙 89 ℃、SPL 82 W、SPPT 105 W、显卡核心时钟 100 MHz）。

重新截图（需要先 `cargo build -p jiaolong-control`）：

```powershell
cargo run -p jiaolong-control
```

若要截取管理员模式下的完整厂商接口数据与自定义模式运行状态，请以管理员身份启动程序后再截图。
