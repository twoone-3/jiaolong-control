# 参与贡献

感谢你愿意改进 JiaoLong Control！

## 开发环境

- Windows 10 22H2 / Windows 11 x64
- Rust stable（MSVC）：`rustup default stable-x86_64-pc-windows-msvc`
- Visual Studio Build Tools（“使用 C++ 的桌面开发”工作负载）+ Windows SDK

## 提交前检查

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p jiaolong-control
```

## 约定

- 硬件相关代码只放在 `crates/jlc-core`，并用安全 API 包住 `unsafe`。
- 界面逻辑（颜色、文案、格式化）放在 `crates/jlc-view-logic`，并补单元测试。
- 任何硬件写入都必须有配套的复位/回滚方案；缺少这一点的 PR 不会被合并。
- 不要提交厂商 DLL、驱动、原版图标或反编译代码。
- UI 文案默认中文，可在 `jlc-view-logic` 中补充英文。
- 提交信息用简短英文或中文说明“改了什么、为什么”。

## 报告问题

请附上：

- Windows 版本、机型、CPU / GPU
- 是否以管理员身份运行
- 界面截图或 `RUST_LOG=debug` 输出
- 复现步骤

安全问题请勿在公开 Issue 中披露，请先私下联系维护者。
