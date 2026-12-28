# 发布流程

## 版本规则

- 使用完整语义化版本 `MAJOR.MINOR.PATCH`（正式版）或 `MAJOR.MINOR.PATCH-beta.N`（预发布版），标签固定为 `v<version>`
- 版本号唯一来源为 `Cargo.toml`；`Cargo.lock` 同步更新
- `CHANGELOG.md` 必须有对应 `## X.Y.Z`（或 `## [X.Y.Z](比较链接) - YYYY-MM-DD`）段落，发布脚本会读取它生成 `RELEASE_NOTES.md` 与结构化 `release-notes.zh-CN.json`
- 正式版 README 中版本徽章与下载按钮固定到 `releases/download/vX.Y.Z`，避免旧版本 `latest/download` 404；预发布版不修改 README 正式下载地址

## 更新签名密钥（Ed25519 / Minisign）

应用内更新在 HTTPS + 大小 + BCrypt SHA-256 校验之外，支持纯 Rust 实现的 **Ed25519（Minisign 格式）** 更新签名，并将签名绑定到 `version:<ver>` 与 `kind:<installer|portable|notes>`。

首次启用签名只需执行一次：

```powershell
cargo run --bin glassview-signer -- keygen glassview-update.pub glassview-update.key
```

1. 将生成的单行公钥（`RW...`）写入 GitHub Repository Variables 的 `GLASSVIEW_UPDATE_PUBLIC_KEY`（或直接填进 `src/updater/signature.rs` 中的 `DEFAULT_UPDATE_PUBLIC_KEY` 并提交）。
2. 将 `glassview-update.key` 的内容存入 GitHub Repository Secrets 的 `GLASSVIEW_SIGNING_PRIVATE_KEY`（**切勿提交私钥进仓库**）。
3. `scripts/build_release.ps1` 与 `.github/workflows/release.yml` 检测到私钥后会自动为安装包、便携包与 `release-notes.zh-CN.json` 生成签名并立即自校验；公钥不匹配时会直接中止发布。

## 发布前检查

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo fmt --all -- --check
pwsh -NoProfile -File .\scripts\check_version.ps1
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --bin glassview --release --locked
pwsh -NoProfile -File .\scripts\check_target_size.ps1 -Prune
```

确认工作区只包含本次版本改动，`dist/` 不被提交（由 Release 资产承载）。

`scripts/check_version.ps1` 会校验 `Cargo.toml`、`Cargo.lock`、`CHANGELOG.md`、正式版 README 固定下载地址，
以及标签发布时的 `v<version>` 一致性与 `origin/main` 祖先关系（`-RequireOnMain`）。

## 本地打包

```powershell
pwsh -File .\scripts\build_release.ps1 -Offline
```

脚本会生成：

- `dist/GlassViewSetup-<version>-x64.exe`（支持全新安装、覆盖升级识别、防降级拦截与 `/PASSIVE_UPDATE` 应用内被动进度窗）
- `dist/GlassView-<version>-win64-portable.zip`
- `dist/latest.json`（兼容旧版客户端，含内联说明与签名）
- `dist/latest-v2.json`（精简分语言清单，客户端优先读取，404 自动回落 `latest.json`）
- `dist/release-notes.zh-CN.json`（结构化多版本更新说明 + 独立 Ed25519 签名）
- `dist/RELEASE_NOTES.md`
- `dist/SHA256SUMS.txt`

## 更新通道与 GitHub Release

1. 推送通过 CI 的 `main`
2. 创建并推送 `vX.Y.Z`（正式版）或 `vX.Y.Z-beta.1`（测试版）标签
3. `.github/workflows/release.yml` 按三阶段执行：
   - **`verify`**：校验标签、版本元数据与 `origin/main` 祖先关系
   - **`build-and-smoke`**：运行 `fmt` / `clippy` / `test` / 打包 / Ed25519 签名自检 / **静默安装、版本核对与静默卸载冒烟测试**
   - **`publish`**（`release-publication` 串行队列防覆盖）：
     - 正式版：随 Release 上传安装包、便携包、`release-notes.zh-CN.json`、`latest.json`、`beta.json`、`latest-v2.json`、`beta-v2.json`、`RELEASE_NOTES.md`、`SHA256SUMS.txt`
     - 测试版：标记 `--prerelease`；正式发布后通过 `scripts/publish_beta.ps1` 原子替换最新稳定 Release 上的 `beta.json` 与 `beta-v2.json`（仅 SemVer 更高时覆盖）
   - 默认冒烟通过后自动正式发布（正式版自动标记 `--latest`，测试版自动更新 `beta.json` / `beta-v2.json`）；如需先停在草稿复核，可在仓库 Variables 设置 `GLASSVIEW_AUTO_PUBLISH=false`
4. `.github/workflows/release-check.yml` 在 Release 正式发布后验证 `latest.json`、`latest-v2.json` 与所有资产哈希一致

## 回滚与撤回

- 应用内更新强制 HTTPS，缓存于 `%LOCALAPPDATA%\GlassView\updates` 并支持 `.part` 断点续传；安装前复核大小、SHA-256、Ed25519 签名与防符号链接句柄校验
- 若发布后发现严重问题，撤下或回退最新稳定 Release 上的清单资产后，客户端下次检查会自动清理已缓存的撤回版本并撤下安装入口
- 如需修复，始终发布更高版本号的新版本，不重写已发布标签
