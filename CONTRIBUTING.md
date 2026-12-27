# 参与贡献

## 开发环境

- Windows 10 1903+ / Windows 11 x64
- Rust stable（MSVC 工具链）
- Windows SDK（`rc.exe`，用于图标与版本资源）
- Inno Setup 6（仅打包安装包时需要）

## 本地验证

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo test --locked
cargo build --release --locked
pwsh -NoProfile -File .\scripts\check_target_size.ps1 -Prune
```

已有依赖缓存时可追加 `--offline`。构建或测试结束后请运行 `check_target_size.ps1 -Prune`，保持 `target/` 小于 1 GB。

## 修改原则

- 保持 Rust + Direct2D + WebView2 + WIC + Inno Setup 技术栈，不轻易引入新依赖
- 修改前先补回归测试；修复优先找根因，避免用提示文案掩盖状态错误
- 非破坏性编辑、撤销/重做、保存检查点与来源文件保护属于核心契约
- 用户可见文本保持简洁中文，英文文档同步维护
- 不提交 `target/`、`dist/`、个人配置、测试图片或日志

## 提交与 PR

1. 从 `main` 创建分支，提交信息使用 `feat:` / `fix:` / `docs:` / `chore:` 前缀
2. PR 描述写清用户可见变化、根因、测试证据与风险
3. 涉及 UI 的改动附截图；涉及更新/安装包的改动附校验结果
4. 合并前必须通过 CI 的测试与发布构建

## 发布

维护者按 [docs/RELEASE.md](docs/RELEASE.md) 执行标签、草稿 Release、资产验收与正式发布。版本说明写入 `CHANGELOG.md`，不要在脚本里硬编码。
