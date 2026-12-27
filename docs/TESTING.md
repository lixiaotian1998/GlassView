# 测试说明

## 必跑门禁

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo test --locked
cargo build --release --locked
pwsh -NoProfile -File .\scripts\check_target_size.ps1 -Prune
```

CI 在 Windows runner 上执行相同命令。v0.2.2 完成格式化与 Clippy 清理后，CI 增加：

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
```

## 测试分层

- 纯逻辑：排序、文档检查点、更新清单校验、取色、对比布局、缩略图窗口、打印布局
- Windows 集成：WIC 解码/编码、EXIF、剪贴板、原子保存、Direct2D WARP 渲染、玻璃合成
- 回归：保存后撤销/重做、另存后复制、多页 TIFF、未保存导航、更新探测、版本注入
- 手工验收：安装包静默覆盖、便携版更新按钮、多实例更新中止、长图导出、多图拼接

## 临时数据与缓存

- 测试临时文件写入系统临时目录并在测试结束删除
- 每次构建/测试后运行 `check_target_size.ps1 -Prune` 清理重复 crate hash
- `target/` 硬上限 1 GB；禁止把测试图片、日志、个人配置提交到仓库
