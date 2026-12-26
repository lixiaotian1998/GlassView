# 琉璃看图 GlassView

![version](https://img.shields.io/badge/version-0.1.3-0284c7)
![platform](https://img.shields.io/badge/platform-Windows%2010%2B%20x64-0284c7)
![built with](https://img.shields.io/badge/built%20with-Rust%20%2B%20Direct2D-0284c7)

一款原生 Windows 图片查看与轻量标注工具：**Direct2D 画布 + WebView2 界面**，界面通透、打开迅速，格式覆盖广，还能顺手完成标注、裁剪、马赛克和导出。

![缩略图胶片条（浅色主题）](docs/screenshots/01-filmstrip-light.png)

## 这是什么

琉璃看图（GlassView）是一款面向 Windows 10 / 11 的本地看图工具。画布与毛玻璃效果全部由 Direct2D / D3D11 在原生层合成（不是贴图，也不是 CSS 模拟），界面交互由 WebView2 承载。它可以：

- 快速浏览文件夹里的任意图片，上下张切换、缩放、旋转、动图播放；
- 对图片做**非破坏性标注**（画笔、荧光笔、箭头、矩形、文字、马赛克、序号气泡、裁剪），满意后再保存或另存；
- 直接把剪贴板里的截图 `Ctrl+V` 粘贴进来标注、另存；
- 通过 GitHub Releases 上的 `latest.json` 静默检查并覆盖更新，无需管理员权限。

## 核心特性

### 视觉
- **画布内 D2D 真毛玻璃合成**：高斯模糊 + 噪点 + 边缘高光全部在画布内实时合成，随背景内容实时变化，深色 / 浅色两套主题。
- **液态玻璃界面**：顶栏、工具栏、浮层、右键菜单均为毛玻璃质感；窗口透明度可调。

### 看图
- **缩略图胶片条**（`T`）：底部缩略图快速切换同文件夹图片，可隐藏/自动隐藏。
- **文件信息浮层**（`I`）：展示尺寸、体积、格式、色彩空间、解码耗时，以及相机、镜头、光圈、快门、ISO、焦距、拍摄时间等 EXIF 信息（导出后仍可读回）。
- **移入回收站**（`Del`）：看图模式下把当前图片移入回收站，带确认弹窗，删空后回到欢迎页。
- **画布右键菜单**：打开、粘贴、复制图片、标注编辑、旋转、适应窗口、图片信息、缩略图胶片条、在资源管理器中显示、另存为、移入回收站。
- **动图播放**：GIF / 动态 WebP 逐帧播放，空格暂停/继续。

### 标注与编辑
- 画笔 / 荧光笔、箭头、矩形、文字（支持中文 IME 输入）、马赛克、**序号气泡**（自动递增编号）、可视化裁剪；
- **自定义取色器**（色盘 + 色相条 + Hex 输入）、**独立字号**、字号不受线宽影响；
- 撤销 / 重做（`Ctrl+Z` / `Ctrl+Y`），标注是非破坏性的，浏览时自动隐藏。

### 剪贴板与导出
- **`Ctrl+V` 粘贴图片闭环**：截图 → 粘贴 → 标注 → 另存为；`Ctrl+C` 复制成品图（保留透明通道，PNG 写入标准直通 Alpha）。
- **导出增强**：PNG、JPEG（质量滑块）、WebP；可覆盖原文件或另存；**保留 EXIF**（写回时自动把方向纠正为 1，避免二次旋转）。
- 对动图（GIF / 动态 WebP）和 SVG 另存前给出**静态化提示**，避免误把动图存成静帧。

### 系统兼容与稳定性
- **Win10 亚克力回退**：系统不支持时逐级回退到可用的半透明效果，不黑屏、不闪退。
- **D3D11 WARP 软渲染兜底**：硬件设备不可用时自动改用 WARP，并支持**设备丢失后自动重建**。
- **WebView2 缺失引导**：启动时检测 WebView2 Runtime，缺失时给出安装指引。
- **ICC 色彩管理**：WIC 解码并做 ICC 转换（广色域 Display P3 → sRGB）。
- **超大图分块**：16384 px 以上图片自动分块解码与渲染，超出单张位图上限也能打开。

## 支持格式

| 类别 | 扩展名 | 说明 |
| --- | --- | --- |
| 常见位图 | `png` `jpg` `jpeg` `jfif` `bmp` `ico` `tif` `tiff` | 内置解码（WIC） |
| 现代格式 | `gif` `webp`（含动图） | 内置解码，支持逐帧播放 |
| 矢量 | `svg` `svgz` | 纯 Rust 光栅化（resvg） |
| 设计 / 游戏素材 | `psd`（合成预览）`tga` `qoi` `ppm` `pgm` | 内置解码 |
| 系统扩展格式 | `heic` `heif` `avif` `wdp` `jxr` | 需系统安装对应 WIC 编解码器（缺失时会给出提示） |
| 相机 RAW | `dng` `cr2` `cr3` `nef` `arw` `rw2` | 需系统安装对应 RAW 编解码器 |

## 安装

### 安装版（推荐）

1. 打开 [Releases](https://github.com/lixiaotian1998/GlassView/releases/latest) 下载最新的 `GlassViewSetup-<版本>-x64.exe`；
2. 双击运行安装向导（中文界面，浅色玻璃风格）。按用户安装（`PrivilegesRequired=lowest`），**不需要管理员权限**，默认装到 `%LOCALAPPDATA%\Programs\GlassView`；
3. 向导里可选：创建桌面快捷方式、添加资源管理器右键「使用琉璃看图打开」、注册为 Windows 默认图片查看器；
4. 支持静默安装 / 覆盖升级：`GlassViewSetup-<版本>-x64.exe /VERYSILENT`。

### 便携版

下载 `GlassView-<版本>-win64-portable.zip`，解压到任意目录后直接运行 `glassview.exe` 即可（压缩包内含 `.portable` 标记文件，用于区分便携模式）。

### 系统要求

- Windows 10 1903（build 18362）及以上，或 Windows 11，x64
- WebView2 Runtime（Windows 11 自带；Windows 10 缺失时启动会给出安装引导）

### 自动更新

应用启动后会读取 `https://github.com/lixiaotian1998/GlassView/releases/latest/download/latest.json`，发现新版本时下载安装包、校验 SHA-256 与大小，并以无 UAC 静默覆盖方式完成更新；更新源可在「设置 → 高级更新源」里自定义。

## 截图

| 缩略图胶片条（浅色主题） | 文件信息 / EXIF 浮层（深色主题） |
| --- | --- |
| <img src="docs/screenshots/01-filmstrip-light.png" width="360" alt="胶片条"> | <img src="docs/screenshots/02-exif-dark.png" width="360" alt="EXIF 浮层"> |
| **标注编辑与自定义取色器** | **画布右键菜单** |
| <img src="docs/screenshots/03-annotate-light.png" width="360" alt="标注与取色器"> | <img src="docs/screenshots/04-context-menu-dark.png" width="360" alt="右键菜单"> |

## 用法

- 双击图片文件，或把图片拖进窗口，或运行 `glassview.exe <图片路径>` 直接打开；
- 欢迎页可直接点「`Ctrl+V` 粘贴图片」把剪贴板里的截图变成一张待标注的图。

### 快捷键

| 快捷键 | 作用 |
| --- | --- |
| `Ctrl+O` | 打开图片 |
| `Ctrl+V` | 粘贴剪贴板图片 |
| `Ctrl+C` | 复制成品图（保留透明通道） |
| `Ctrl+S` | 保存（覆盖原文件；剪贴板图片会转为另存为） |
| `Ctrl+Shift+S` | 另存为（PNG / JPEG / WebP） |
| `Ctrl+Z` / `Ctrl+Y` | 撤销 / 重做 |
| `Ctrl+,` | 打开设置 |
| `E` | 进入 / 退出标注编辑 |
| `T` | 显示 / 隐藏缩略图胶片条（看图模式） |
| `I` | 显示 / 隐藏文件信息（EXIF）浮层（看图模式） |
| `C` | 裁剪模式 |
| `R` | 顺时针旋转 90° |
| `←` / `→` | 上一张 / 下一张（看图模式） |
| `Space` | 播放 / 暂停动图（看图模式） |
| `+` / `-` / `0` | 放大 / 缩小 / 适应窗口（100%） |
| `Del` | 标注模式：删除选中的标注；看图模式：把当前图片移入回收站 |
| `Esc` | 逐层关闭浮层 / 菜单 / 退出当前模式 |

标注模式下的工具键：`V` 选择、`P` 画笔、`A` 箭头、`R` 矩形、`M` 马赛克、`T` 文字、`B` 序号气泡。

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
```

`build_release.ps1` 会读取 `Cargo.toml` 的版本号，在 `dist\` 下生成：

- `GlassViewSetup-<版本>-x64.exe`（Inno Setup 安装包）
- `GlassView-<版本>-win64-portable.zip`（便携版）
- `latest.json`（自动更新清单，含安装包 URL、SHA-256、大小和中文更新说明）

参数：`-ReleaseNotesZh "更新说明"` 自定义中文更新说明，`-BaseDownloadUrl <地址>` 指定更新清单里的下载前缀。

### 项目结构

```
src/
  app/        窗口、配置、文件夹导航、单实例
  decode/     PNG/JPEG/WIC/SVG/GIF/WebP/PSD/TGA/QOI/EXIF 解码与缩略图
  editor/     非破坏性标注文档模型、命中测试、撤销/重做
  io/         剪贴板读写、导出（PNG/JPEG/WebP + EXIF）、回收站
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

## 更新日志

### 0.1.3

- 画布内 D2D 真毛玻璃合成，界面通透更有质感
- 系统兼容加固：Win10 亚克力回退、D3D11 WARP 软渲染兜底与设备丢失恢复、WebView2 缺失引导、ICC 色彩管理、超大图分块加载
- 新增 Ctrl+V 粘贴图片闭环，截图可直接粘贴后标注、另存
- 看图高频操作：缩略图胶片条、I 键 EXIF 浮层、Del 移入回收站、画布右键菜单
- 标注增强：序号气泡、自定义取色器、独立字号
- 导出增强：支持 WebP、JPEG 质量滑块、EXIF 保留、动图/SVG 静态化提示
- 安装向导换成浅色玻璃风格界面

## 问题反馈

欢迎在 [Issues](https://github.com/lixiaotian1998/GlassView/issues) 反馈问题或提出建议。
