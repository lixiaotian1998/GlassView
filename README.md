<div align="center">

<h1>琉璃看图 · GlassView</h1>

**ImageGlass 不能标注，FastStone 太丑，ShareX 太重** —— GlassView 把「看图」和「标注」装进一个小而美的原生 Windows 应用：打开就看，顺手标完，另存走人。

[English](README.en.md) | **简体中文**

[![Stars](https://img.shields.io/github/stars/lixiaotian1998/GlassView?color=0284c7&logo=github&logoColor=white)](https://github.com/lixiaotian1998/GlassView/stargazers)
[![Downloads](https://img.shields.io/github/downloads/lixiaotian1998/GlassView/total?color=0284c7&logo=github&logoColor=white)](https://github.com/lixiaotian1998/GlassView/releases)
[![License](https://img.shields.io/badge/license-MIT-0284c7)](LICENSE)
![version](https://img.shields.io/badge/version-0.3.3-0284c7)
![platform](https://img.shields.io/badge/platform-Windows%2010%2B%20x64-0284c7)
![built with](https://img.shields.io/badge/built%20with-Rust%20%2B%20Direct2D-0284c7)

[![下载安装版](https://img.shields.io/badge/%E2%AC%87%20%E4%B8%8B%E8%BD%BD%E5%AE%89%E8%A3%85%E7%89%88-v0.3.3%20%C2%B7%20exe-0284c7?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/lixiaotian1998/GlassView/releases/download/v0.3.3/GlassViewSetup-0.3.3-x64.exe)
[![下载便携版](https://img.shields.io/badge/%E2%AC%87%20%E4%B8%8B%E8%BD%BD%E4%BE%BF%E6%90%BA%E7%89%88-v0.3.3%20%C2%B7%20zip-0f172a?style=for-the-badge)](https://github.com/lixiaotian1998/GlassView/releases/download/v0.3.3/GlassView-0.3.3-win64-portable.zip)

最新版 **v0.3.3** · 安装包约 3.3 MB · 便携版约 1.4 MB · [全部版本与更新说明](https://github.com/lixiaotian1998/GlassView/releases)

</div>

## 核心功能

1. **打开就看**：同文件夹上下张切换（`←` `→`），相邻图片后台预解码，切图几乎秒开；缩放 / 旋转 / 适应窗口、GIF 与动态 WebP 逐帧播放；`T` 唤出缩略图胶片条，`I` 查看尺寸、体积、格式、色彩空间、解码耗时以及相机、镜头、光圈、快门、ISO、焦距、拍摄时间等 EXIF 信息；右键「排序方式」可按名称自然序（`img2` 排在 `img10` 前）/ 修改时间 / 文件大小升降序整理文件夹。放大到 800% 及以上自动显示 1px 像素网格（`G` 开关，设置面板可调）；`K` 开启画布取色吸管，跟随光标显示图像坐标、`#RRGGBB` / `RGBA` 与 7×7 像素放大镜，左键复制色值；大图解码超过 120 ms 时画布中央显示「正在解码…」流光胶囊。
2. **顺手标注**：画笔 / 荧光笔、箭头、矩形、文字（支持中文 IME）、马赛克、序号气泡、可视化裁剪，标注是非破坏性的，浏览时自动隐藏，`Ctrl+Z` / `Ctrl+Y` 随时撤销重做。
3. **截图闭环**：`Ctrl+V` 直接把剪贴板里的截图粘贴进来标注，`Ctrl+C` 复制成品图（保留透明通道），`Ctrl+Shift+S` 另存为 PNG / JPEG（质量滑块）/ WebP，写回时保留 EXIF；保存后继续撤销/重做不会误报或丢失“未保存”状态。
4. **双图对比与打印**：`V` 与下一张图片卷帘对比（可拖动分割线，`X` 交换 A/B），右键「双图对比」可切到并排模式，左右两图同步缩放与平移；`Ctrl+P` 直接调用 Windows 原生打印，按可打印区域等比居中输出当前成品（含裁剪、旋转与标注）。
5. **原尺寸拼接**：欢迎页、右键菜单、多选打开或拖入多张图片进入拼接弹窗；支持纵向/横向、白底/透明、排序与删除，支持拖放和 `Ctrl+V` 追加。最多 20 张，保持原始像素尺寸，动图仅取首帧并明确提示；后台合成后直接进入标注模式，不修改来源文件。
6. **沉浸放映**：`F11` 无边框全屏（鼠标静置自动隐藏控件，退出精确还原窗口位置与最大化状态）；`F5` 幻灯片放映（2 / 3 / 5 秒间隔，`Space` 暂停继续，遇到弹窗、编辑或对比自动暂停）。
7. **格式够全**：PNG / JPEG / WebP / GIF / SVG / PSD / TGA / QOI 等内置解码，HEIC / AVIF / RAW 借助系统 WIC 扩展；ICC 色彩管理与超大图分块加载。
8. **液态玻璃界面**：Direct2D 画布内实时毛玻璃合成，深色 / 浅色双主题（右上角一键切换），双栏设置页与 3 步首次引导，窗口透明度可调，顶栏、工具栏、浮层与右键菜单统一通透质感。
9. **轻巧省心**：安装包约 3.3 MB，原生液态玻璃单窗口向导按用户安装、不需要管理员权限、支持智能覆盖升级；Win10 亚克力回退、D3D11 WARP 软渲染兜底，内置稳定/测试双通道、断点续传与 Ed25519 + SHA-256 校验的自动更新；便携版点击更新会下载对应版本的便携 ZIP。

## 截图

| 缩略图胶片条（浅色主题） | 文件信息 / EXIF 浮层（深色主题） |
| --- | --- |
| <img src="docs/screenshots/01-filmstrip-light.png" width="360" alt="胶片条"> | <img src="docs/screenshots/02-exif-dark.png" width="360" alt="EXIF 浮层"> |
| **标注编辑与自定义取色器** | **画布右键菜单** |
| <img src="docs/screenshots/03-annotate-light.png" width="360" alt="标注与取色器"> | <img src="docs/screenshots/04-context-menu-dark.png" width="360" alt="右键菜单"> |
| **双图卷帘对比（v0.2）** | **并排同步对比（v0.2）** |
| <img src="docs/screenshots/05-compare-split-dark.png" width="360" alt="双图卷帘对比"> | <img src="docs/screenshots/06-compare-side-dark.png" width="360" alt="并排同步对比"> |
| **画布取色吸管与 7×7 像素放大镜（v0.2）** | **设置面板：像素网格 / 文件夹排序 / 幻灯片（v0.2）** |
| <img src="docs/screenshots/07-eyedropper-dark.png" width="360" alt="画布取色吸管"> | <img src="docs/screenshots/08-settings-p3-dark.png" width="360" alt="设置面板 v0.2 卡片"> |

## 安装

### 安装版（推荐）

1. 点上面的「下载安装版」，或打开 [Releases](https://github.com/lixiaotian1998/GlassView/releases/latest) 下载最新的 `GlassViewSetup-<版本>-x64.exe`；
2. 双击运行安装向导（中文界面，浅色玻璃风格）。按用户安装（`PrivilegesRequired=lowest`），**不需要管理员权限**，默认装到 `%LOCALAPPDATA%\Programs\GlassView`；
3. 向导里可选：创建桌面快捷方式、添加资源管理器右键「使用琉璃看图打开」、注册为 Windows 默认图片查看器；
4. 支持静默安装 / 覆盖升级：`GlassViewSetup-<版本>-x64.exe /VERYSILENT`。

### 便携版

点上面的「下载便携版」下载 `GlassView-<版本>-win64-portable.zip`，解压到任意目录后直接运行 `glassview.exe` 即可（压缩包内含 `.portable` 标记文件，用于区分便携模式）。

### 系统要求

- Windows 10 1903（build 18362）及以上，或 Windows 11，x64
- WebView2 Runtime（Windows 11 自带；Windows 10 缺失时启动会给出安装引导）

## 用法与快捷键

- 双击图片文件，或把图片拖进窗口，或运行 `glassview.exe <图片路径>` 直接打开；
- 欢迎页可直接点「`Ctrl+V` 粘贴图片」把剪贴板里的截图变成一张待标注的图；
- 欢迎页、右键菜单「拼接多张图片…」、多选打开或一次拖入多张图片可进入拼接弹窗；弹窗内可继续添加、拖放、`Ctrl+V` 粘贴、排序与切换方向/背景；
- 画布右键菜单：打开、粘贴、复制图片、拼接多张图片、标注编辑、向右旋转 90°、适应窗口 / 实际大小、取色吸管、像素网格、排序方式、双图对比、图片信息、缩略图胶片条、幻灯片播放、全屏、在资源管理器中显示、另存为、打印、移入回收站。
- 看图模式下 `V` 与下一张图片卷帘对比（再按退出）、`X` 交换 A/B；`F5` 幻灯片放映、`F11` 无边框全屏；`Ctrl+P` 打印。

### 快捷键

| 快捷键 | 作用 |
| --- | --- |
| `Ctrl+O` | 打开图片 |
| `Ctrl+V` | 粘贴剪贴板图片 |
| `Ctrl+C` | 复制成品图（保留透明通道） |
| `Ctrl+S` | 保存（覆盖原文件；剪贴板图片会转为另存为） |
| `Ctrl+Shift+S` | 另存为（PNG / JPEG / WebP） |
| `Ctrl+P` | 打印当前成品（Windows 原生打印对话框） |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做 |
| `Ctrl+,` | 打开设置 |
| `E` | 进入 / 退出标注编辑 |
| `T` | 显示 / 隐藏缩略图胶片条（看图模式） |
| `I` | 显示 / 隐藏文件信息（EXIF）浮层（看图模式） |
| `K` | 开启 / 关闭画布取色吸管（看图模式）：悬停看坐标与色值，左键复制 `#RRGGBB` |
| `G` | 开启 / 关闭高倍像素网格（≥800% 时显示 1px 像素边界细线） |
| `V` | 与下一张图片进入双图卷帘对比（再按退出；看图模式） |
| `X` | 交换对比中的 A / B 图（对比模式） |
| `F5` | 开始 / 退出幻灯片放映（看图模式） |
| `F11` | 进入 / 退出无边框全屏（任意模式） |
| `C` | 裁剪模式 |
| `R` | 顺时针旋转 90° |
| `←` / `→` | 上一张 / 下一张（看图模式） |
| `Space` | 播放 / 暂停动图（看图模式）；幻灯片放映中暂停 / 继续 |
| `+` / `-` / `0` | 放大 / 缩小 / 适应窗口（100%） |
| `Del` | 标注模式：删除选中的标注；看图模式：把当前图片移入回收站（带确认弹窗，删空后回到欢迎页） |
| `Esc` | 逐层关闭：取色吸管 → 浮层 / 菜单 → 双图对比 → 幻灯片 → 全屏 → 退出当前模式（绝不误关窗口） |

标注模式下的工具键：`V` 选择、`P` 画笔、`A` 箭头、`R` 矩形、`M` 马赛克、`T` 文字、`B` 序号气泡。

## 支持格式

| 类别 | 扩展名 | 说明 |
| --- | --- | --- |
| 常见位图 | `png` `jpg` `jpeg` `jfif` `bmp` `ico` `tif` `tiff` | 内置解码（WIC） |
| 现代格式 | `gif` `webp`（含动图） | 内置解码，支持逐帧播放 |
| 矢量 | `svg` `svgz` | 纯 Rust 光栅化（resvg） |
| 设计 / 游戏素材 | `psd`（合成预览）`tga` `qoi` `ppm` `pgm` | 内置解码 |
| 系统扩展格式 | `heic` `heif` `avif` `wdp` `jxr` | 需系统安装对应 WIC 编解码器（缺失时会给出提示） |
| 相机 RAW | `dng` `cr2` `cr3` `nef` `arw` `rw2` | 需系统安装对应 RAW 编解码器 |

## 从源码构建

### 环境

- Rust stable（MSVC 工具链，`x86_64-pc-windows-msvc`）
- Windows SDK（`rc.exe`，用于编译图标与版本资源；缺失时会跳过）
- [Inno Setup 6](https://jrsoftware.org/isinfo.php)（仅打包安装包时需要）

### 常用命令

```powershell
cargo test                       # 运行单元 / 集成测试
cargo build --release            # 编译 target\release\glassview.exe
pwsh -File scripts\build_release.ps1   # 测试 → 发布构建 → target 体积守卫 → 安装包 → 便携版 → latest.json
pwsh -File scripts\build_release.ps1 -Offline   # 本地离线复现（已有 Cargo 依赖缓存时）
```

`build_release.ps1` 会读取 `Cargo.toml` 的版本号，在 `dist\` 下生成：

- `GlassViewSetup-<版本>-x64.exe`（Inno Setup 安装包）
- `GlassView-<版本>-win64-portable.zip`（便携版）
- `latest.json`（自动更新清单，含安装包与便携包 URL、大小、SHA-256 和中文更新说明）
- `RELEASE_NOTES.md`（来自 `CHANGELOG.md` 的版本说明，供 GitHub Release 使用）
- `SHA256SUMS.txt`（安装包与便携包的摘要清单）

参数：`-ReleaseNotesZh "更新说明"` 覆盖 `CHANGELOG.md` 中的版本说明，`-BaseDownloadUrl <地址>` 指定下载前缀（默认固定到 `releases/download/v<version>`）。

标准发布流程见 [docs/RELEASE.md](docs/RELEASE.md)，架构说明见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)，测试说明见 [docs/TESTING.md](docs/TESTING.md)，后续版本规划见 [ROADMAP.md](ROADMAP.md)。

### 项目结构

```
src/
  app/        窗口、配置、文件夹导航、单实例
  decode/     PNG/JPEG/WIC/SVG/GIF/WebP/PSD/TGA/QOI/EXIF 解码与缩略图
  editor/     非破坏性标注文档模型、命中测试、撤销/重做
  io/         剪贴板读写、导出（PNG/JPEG/WebP + EXIF）、原尺寸多图拼接、回收站
  render/     D3D11 设备与 WARP 回退、Direct2D 画布、玻璃合成、标注渲染
  updater/    latest.json 解析、SHA-256 校验、静默覆盖更新
  webview/    WebView2 宿主与前后端消息协议
ui/           WebView2 界面（单文件 index.html）
assets/       图标、清单、版本资源
installer/    Inno Setup 脚本、中文语言文件、向导图片
scripts/      发布构建与体积守卫脚本
docs/         README 用截图
```

### 配置

用户配置保存在 `%APPDATA%\GlassView\config.json`（主题、透明度、胶片条开关、导出质量、更新源等）。

## 为什么做这个

在 Windows 上想「看张图，顺手标一下再发出去」，通常得在两三个工具之间接力：

- **ImageGlass** 是很好用的看图工具，但它只能看，想加个箭头、打个码得另开编辑器；
- **FastStone** 功能够全，界面却还停留在上一个年代；
- **ShareX** 截图很强，但它首先是截图 / 上传工具，太重，也不是你会拿来顺手浏览图片的那个窗口。

琉璃看图想做的是把这几件事收进同一个窗口：**打开快、看着舒服，看到哪张图就能直接在上面标注、裁剪、打码，另存或复制走人**。所以它没有插件、不需要账号，安装包只有约 3.8 MB；界面用 Direct2D 在原生层合成液态玻璃质感，交互交给系统自带的 WebView2，不需要管理员权限，更新也是静默的。

## 技术细节

### 画布内 D2D 真毛玻璃合成

高斯模糊 + 噪点 + 边缘高光全部在画布内实时合成（不是贴图，也不是 CSS 模拟），随背景内容实时变化；深色 / 浅色两套主题。顶栏、工具栏、浮层、右键菜单均为毛玻璃质感，窗口透明度可调。

### 渲染与系统兼容

- **D3D11 WARP 软渲染兜底**：硬件设备不可用时自动改用 WARP，并支持**设备丢失后自动重建**。
- **Win10 亚克力回退**：系统不支持时逐级回退到可用的半透明效果，不黑屏、不闪退。
- **WebView2 缺失引导**：启动时检测 WebView2 Runtime，缺失时给出安装指引。
- **ICC 色彩管理**：WIC 解码并做 ICC 转换（广色域 Display P3 → sRGB）。
- **超大图分块**：16384 px 以上图片自动分块解码与渲染，超出单张位图上限也能打开。

### 标注与导出

- 标注模型是非破坏性的，带命中测试与撤销 / 重做，看图时自动隐藏；
- 自定义取色器（色盘 + 色相条 + Hex 输入）、独立字号，字号不受线宽影响；
- `Ctrl+C` 复制成品图保留透明通道（PNG 写入标准直通 Alpha）；
- 导出 PNG / JPEG（质量滑块）/ WebP，可覆盖原文件或另存；**保留 EXIF**（写回时自动把方向纠正为 1，避免二次旋转）；
- 对动图（GIF / 动态 WebP）和 SVG 另存前给出**静态化提示**，避免误把动图存成静帧。

### 看图增强（v0.2）

- **像素网格**：只在当前可见视口内按图像像素边界画 1px 细线，按底图亮度自适应取浅线 / 深线（半透明不遮图）；`zoom ≥ 800%` 自动出现。
- **取色吸管**：直接读取解码后的原始帧像素（半透明像素按直通 Alpha 反预乘），浮签跟随光标并在四边、底栏、胶片条之间自动翻转避让。
- **异步解码与预解码**：解码在工作线程完成，加载超过 120 ms 才显示流光胶囊，过期结果按序号丢弃；相邻图片提前预解码进有界 LRU（最多 5 张 / 160 MB，单图 80 MB 上限），保存、删除、重排后自动失效。
- **双图对比**：Direct2D 画布内绘制两张图——卷帘模式两图按视口中心对齐、硬裁剪出左右两半，2px 分割线配可拖圆形手柄；并排模式左右各一个 pane，共享缩放与平移。与标注 / 裁剪 / 吸管 / 幻灯片互斥，进入即自动退出其它模式。
- **原生打印**：`PrintDlgW` 取打印机 DC，按 `HORZRES × VERTRES` 可打印区域等比居中（不拉伸），透明像素印白，输出与导出相同的合成图。

### 自动更新

应用启动后会读取 `https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest.json`，发现新版本时校验 HTTPS、最低 Windows build、安装包大小与 SHA-256，并以无 UAC 静默覆盖方式完成更新；多实例更新前会探测其他窗口，有未保存修改或弹窗时中止更新。更新源可在「设置 → 高级更新源」里自定义。便携版不会运行安装包，而是打开对应版本的便携 ZIP。

## 更新日志

完整历史见 [CHANGELOG.md](CHANGELOG.md)。

### 0.3.0

- 新增原尺寸多图拼接：纵向/横向、白底/透明、上移/下移/删除、实时输出尺寸，多选/拖放/`Ctrl+V` 追加
- 动图仅取首帧并明确提示；最多 20 张，画布 12000 万像素，输出 512 MB、输入+输出工作内存 768 MB，头部尺寸探测与后台追加
- 修正 PBGRA 白底合成与无路径拼接图首次保存状态；补充半透明像素、内存预算、真实 PNG 落盘重载测试

### 0.2.2

- 渲染路径直接借用当前帧，消除每帧深拷贝 `DecodedFrame`
- 解码、预加载、缩略图、SVG 重栅格化、双图对比、文件夹扫描与更新下载统一进入有界工作池，支持过期任务淘汰与取消回调，解码异常不拖垮后台线程
- 文件夹扫描增加请求序号与目录校验；导出/编码路径增加像素与内存预算、溢出检查和长图回归验证
- 全量格式化、Clippy `-D warnings` 清零，CI、Release 与本地发布脚本统一加入 fmt/clippy 门禁

### 0.2.1

- 保存检查点、撤销/重做、另存后复制成品图修复
- 无修改保存跳过重写；多页 TIFF 强制另存，不覆盖原文件
- 更新链路强制 HTTPS，增加版本/大小/SHA-256/最低系统校验；便携版改用便携 ZIP
- 多实例覆盖更新前探测未保存窗口，移除强制关闭参数
- 版本号统一由 `Cargo.toml` 注入 UI、清单、资源与安装包；新增 CI/Release/Release Check 工作流

### 0.2.0

- 像素网格：放大到 800% 及以上自动显示 1px 像素边界细线，随底图明暗自适应（`G` / 右键 / 设置开关）
- 画布取色吸管（`K` / 右键）：7×7 像素放大镜 + 图像坐标 + `#RRGGBB` / `RGBA`，左键复制色值
- 大图异步解码与「正在解码…」流光加载胶囊（超过 120 ms 才出现，不闪小图）
- 相邻图片后台预解码（有界 LRU），`←` `→` 切图几乎秒开
- 文件夹多维排序：名称自然序 / 修改时间 / 文件大小 + 升降序，右键「排序方式」与设置面板均可切换
- `F11` 无边框全屏与 `F5` 幻灯片放映（2 / 3 / 5 秒间隔，`Space` 暂停继续，遇弹窗 / 编辑 / 对比自动暂停）
- 双图对比：`V` 卷帘对比下一张（可拖动分割线，`X` 交换 A/B）、并排模式同步缩放与平移
- `Ctrl+P` 调用 Windows 原生打印，等比居中输出当前成品
- `Esc` 分层更细：取色吸管 → 浮层 / 菜单 → 双图对比 → 幻灯片 → 全屏 → 退出当前模式
- 稳定性修复：全屏下拖拽不再拖跑窗口、幻灯片在原生对话框后不再偷偷切图、吸管与弹层互斥、不同尺寸图片卷帘对比两侧均可见、打印不再叠加硬件边距偏移、全屏控件立即隐身等

### 0.1.3

- 画布内 D2D 真毛玻璃合成，界面通透更有质感
- 系统兼容加固：Win10 亚克力回退、D3D11 WARP 软渲染兜底与设备丢失恢复、WebView2 缺失引导、ICC 色彩管理、超大图分块加载
- 新增 Ctrl+V 粘贴图片闭环，截图可直接粘贴后标注、另存
- 看图高频操作：缩略图胶片条、I 键 EXIF 浮层、Del 移入回收站、画布右键菜单
- 标注增强：序号气泡、自定义取色器、独立字号
- 导出增强：支持 WebP、JPEG 质量滑块、EXIF 保留、动图/SVG 静态化提示
- 安装向导换成浅色玻璃风格界面

## 问题反馈

欢迎在 [Issues](https://github.com/lixiaotian1998/GlassView/issues) 反馈问题或提出建议（有 [Bug 反馈模板](.github/ISSUE_TEMPLATE/bug_report.md) 与 [功能建议模板](.github/ISSUE_TEMPLATE/feature_request.md) 可参考）。如果觉得琉璃看图好用，欢迎点个 Star。

## License

[MIT](LICENSE) © 2026 lixiaotian1998
