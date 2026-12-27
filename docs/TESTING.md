# 测试说明

## 必跑门禁

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo fmt --all -- --check
pwsh -NoProfile -File .\scripts\check_version.ps1
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --release --locked
pwsh -NoProfile -File .\scripts\check_target_size.ps1 -Prune
```

CI、Release 工作流与 `scripts/build_release.ps1` 在 Windows runner 上执行相同门禁；发布脚本
额外校验 `CHANGELOG.md`、打包安装包/便携包并生成 `latest.json`、`RELEASE_NOTES.md` 与
`SHA256SUMS.txt`。

## 测试分层

- 纯逻辑：排序、文档检查点、更新清单校验、取色、对比布局、缩略图窗口、打印布局
- Windows 集成：WIC 解码/编码、EXIF、剪贴板、原子保存、Direct2D WARP 渲染、玻璃合成
- 回归：保存后撤销/重做、另存后复制、多页 TIFF、未保存导航、更新探测、版本注入、有界工作池淘汰与异常恢复、长图导出预算与超长截图验证、拼接半透明 PBGRA 白底公式、输入+输出工作内存预算、真实 PNG 拼接落盘重载、EXIF 方向 6 探测尺寸、SVG 探测/解码尺寸一致、动图首帧拼接
- 手工验收：安装包静默覆盖、便携版更新按钮、多实例更新中止、长图导出、多图拼接

## 临时数据与缓存

- 测试临时文件写入系统临时目录并在测试结束删除
- 每次构建/测试后运行 `check_target_size.ps1 -Prune` 清理重复 crate hash
- `target/` 硬上限 1 GB；禁止把测试图片、日志、个人配置提交到仓库
