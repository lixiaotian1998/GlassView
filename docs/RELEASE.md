# 发布流程

## 版本规则

- 使用语义化版本 `MAJOR.MINOR.PATCH`，标签固定为 `vX.Y.Z`
- 版本号唯一来源为 `Cargo.toml`；`Cargo.lock` 同步更新
- `CHANGELOG.md` 必须有对应 `## X.Y.Z` 段落，发布脚本会读取它作为更新说明
- README 中版本徽章与下载按钮固定到 `releases/download/vX.Y.Z`，避免旧版本 `latest/download` 404

## 发布前检查

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --release --locked
pwsh -NoProfile -File .\scripts\check_target_size.ps1 -Prune
```

确认工作区只包含本次版本改动，`dist/` 不被提交（由 Release 资产承载）。

## 本地打包

```powershell
pwsh -File .\scripts\build_release.ps1 -Offline
```

脚本会生成：

- `dist/GlassViewSetup-X.Y.Z-x64.exe`
- `dist/GlassView-X.Y.Z-win64-portable.zip`
- `dist/latest.json`
- `dist/RELEASE_NOTES.md`
- `dist/SHA256SUMS.txt`

`latest.json` 中安装包与便携包 URL 都固定到 `releases/download/vX.Y.Z`，包含各自大小与 SHA-256。

## 标签与 GitHub Release

1. 推送通过 CI 的 `main`
2. 创建并推送 `vX.Y.Z` 标签
3. `.github/workflows/release.yml` 自动测试、构建、打包并创建 **draft** Release，上传安装包、便携包、`latest.json`、`RELEASE_NOTES.md`、`SHA256SUMS.txt`
4. 维护者下载草稿资产，核对版本号、大小、SHA-256、安装与便携启动
5. 正式发布 Release
6. `.github/workflows/release-check.yml` 验证 `releases/latest/download/latest.json` 与最新 Release 一致

## 回滚

- 应用内更新只下载 HTTPS 资产并校验摘要；失败时删除临时安装包
- 安装包使用 Inno Setup 按用户覆盖安装，不请求管理员权限
- 如需回滚，发布一个更高版本号并指向上一版行为，避免重写已发布标签
- GitHub Release 可临时撤下资产，但不要删除已推送标签；修复后以新补丁版本发布
