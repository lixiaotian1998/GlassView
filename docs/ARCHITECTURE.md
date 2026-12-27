# 架构说明

## 总览

GlassView 是一个单进程 Windows 桌面应用：

```text
Win32 窗口 / 消息循环 (src/app/window.rs)
  ├─ Direct2D + DirectComposition 渲染 (src/render)
  ├─ WebView2 透明 UI 覆盖层 (src/webview + ui/index.html)
  ├─ 解码与格式路由 (src/decode)
  ├─ 非破坏性标注文档 (src/editor)
  ├─ 导出 / 剪贴板 / 打印 / 回收站 (src/io)
  └─ 更新器 (src/updater)
```

## 模块职责

| 模块 | 职责 | 关键契约 |
| --- | --- | --- |
| `app/window.rs` | 窗口生命周期、快捷键、导航、UI 消息分发、保存与更新流程 | 主线程状态机；模态弹窗期间吞掉冲突快捷键 |
| `app/workers.rs` | 有界后台任务池 | 固定 worker 数、满队列淘汰最旧任务并执行取消回调；worker panic 被隔离 |
| `app/update_flow.rs` | 更新检查/下载编排 | 后台 I/O 与 SHA-256 校验；UI 按 `UpdateJob` 丢弃过期事件 |
| `app/config.rs` | JSON 配置读写与范围约束 | 便携模式由可执行文件旁 `.portable` 决定 |
| `app/folder_nav.rs` | 文件夹扫描、自然排序、删除后邻位选择 | 排序只读文件元数据，结果可复现 |
| `app/preload.rs` | 邻图预解码缓存 | 有界 LRU，当前图不被淘汰 |
| `editor/document.rs` | 标注、裁剪、旋转/翻转、撤销/重做 | `SavedCheckpoint` 决定 `dirty`；浏览态变换不标脏 |
| `decode/` | 按魔数与扩展名路由解码；WIC、GIF/WebP、SVG、EXIF、缩略图 | 输出 premultiplied BGRA8；保留原始尺寸 |
| `io/export.rs` | 离屏 Direct2D 合成与原子保存 | 先写同目录临时文件，再替换；EXIF Orientation 归一为 1；导出像素/内存预算与 checked 运算 |
| `io/clipboard.rs` | PNG / DIB / HDROP 读写 | 对外使用 straight alpha，对内使用 premultiplied BGRA |
| `io/stitch.rs` | 原尺寸多图拼接、头部尺寸探测与预算校验 | 最多 20 张；画布 12000 万像素、输出 512 MB、输入+输出工作内存 768 MB；PBGRA 白底/透明合成；来源文件只读 |
| `render/device.rs` | D3D11/WARP 设备、分块上传、画布、对比、取色、打印目标 | 设备丢失可重建；单张位图超限时走分块 |
| `updater/` | 清单解析、HTTPS 下载、大小与 SHA-256 校验、静默覆盖 | 更新失败必须删除受损下载；有其他未保存窗口时中止 |
| `webview/host.rs` | WebView2 初始化、消息解析与脚本注入 | 版本占位符在导航前替换为 `CARGO_PKG_VERSION` |

## 关键状态流

### 打开图片

1. UI / 拖放 / 命令行产生 `PendingNav::OpenPath`
2. 有未保存修改时先弹确认；确认后才更新文件夹索引
3. 发起 `load_seq`，命中预解码缓存则直接展示，否则后台解码
4. 解码结果按序号过滤，上传 GPU 后重置文档并渲染

### 保存与复制

1. 动图、SVG、多页 TIFF 进入静态化提示；多页 TIFF 强制另存
2. 无修改且非风险格式时直接跳过重写
3. `composite_document` 生成最终像素，`save_frame_atomic_with` 原子落盘
4. `mark_saved()` 建立完整检查点；之后撤销/重做按检查点重算 `dirty`
5. 复制始终走 `has_edits()`，不依赖 `dirty`，避免保存后复制丢失标注

### 多图拼接

1. 欢迎页、右键菜单、多选打开或拖入多文件进入拼接弹窗；先做头部尺寸探测，不整图解码
2. 弹窗内继续添加、拖放或 `Ctrl+V` 时，文件探测在后台线程执行，过期结果按序号丢弃
3. 用户调整顺序、方向与背景；`layout` 在解码前校验 20 张上限、输出 512 MB 和输入+输出 768 MB 工作内存预算
4. 确认后后台线程解码首帧、合成新画布；忙碌期间锁定变更操作，关闭弹窗会递增序号使结果失效
5. 成功后作为无路径图片进入标注模式；首次保存走另存为，接管目标路径后后续保存直接覆盖

### 自动更新

1. 后台拉取 `latest.json`，校验 HTTPS、最低 Windows build、大小和 SHA-256 格式
2. 非便携版下载安装包，校验实际大小与 SHA-256
3. 便携版打开清单中的便携 ZIP 地址
4. 安装版在覆盖前探测所有兄弟窗口，向干净实例发优雅关闭事件并等待退出
5. 任一窗口有未保存修改/弹窗/未响应则中止更新，不传强制关闭参数

## 演进与待偿还债务

- `window.rs` 仍偏大，后续应继续把拼接会话、拖放与对话框流程拆成独立模块
- `ui/index.html` 为单文件内嵌，后续可按样式/脚本拆分并在构建时组装，发行仍保持单文件
- 渲染路径已直接借用当前帧；解码、预加载、缩略图、SVG 重栅格化、对比与文件夹扫描已统一进入有界工作池
- 文件夹扫描已带请求序号与目录校验；更新下载已独立为 `app/update_flow.rs`，过期事件按 `UpdateJob` 丢弃
