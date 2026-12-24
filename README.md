# SnapGrid

纯 Rust 跨平台截图、矢量标注与结构化 OCR（表格 / 公式）工作区。

> **架构与许可证原则**
> - **100% Pure Rust GUI**：基于 `egui` / `eframe`（`egui-wgpu` + `winit`），严禁引入 Tauri、WebView、Electron 或 GTK/WebKit 绑定。
> - **进程内解耦并发**：UI 主线程与后台抓屏 / OCR / 导出工作线程通过 `crossbeam-channel` 通信，零 IPC 开销、不阻塞渲染循环。
> - **严格许可证门禁**：所有直接依赖均遵循 `MIT` / `Apache-2.0` / `BSD-3-Clause`，并通过 `deny.toml`（`cargo-deny`）拒绝任何 GPL / AGPL / LGPL 传染性依赖及 WebView 技术栈。

---

## 技术栈总览

| 维度 | 核心 Crate | 许可证 |
| --- | --- | --- |
| UI 与多视口 | `eframe`、`egui`、`egui-wgpu`（`wgpu` + `winit`） | MIT / Apache-2.0 |
| 跨平台抓屏与图像 | `xcap`、`image`、`tiny-skia` | Apache-2.0 / MIT / BSD-3-Clause |
| 文档与公式导出 | `rust_xlsxwriter`、`latex2mathml`、`mitex` | MIT / Apache-2.0 |
| 线程并发通信 | `crossbeam-channel` | MIT / Apache-2.0 |
| 许可证与依赖门禁 | `cargo-deny`（`deny.toml`） | MIT / Apache-2.0 |

---

## Workspace 目录与模块职责

```text
snap-grid/
├── Cargo.toml                  # Workspace 根配置与统一依赖版本管理
├── deny.toml                   # cargo-deny 许可证与黑名单门禁（拒绝 GPL/AGPL/LGPL 与 Tauri/WebView）
├── README.md                   # 架构说明、模块职责与迭代 TODO
└── crates/
    ├── app-desktop/            # 桌面应用入口（binary: snap-grid）
    ├── core-models/            # 跨模块共享的核心中间表示（IR）
    ├── core-capture/           # xcap 跨平台屏幕与区域捕获封装
    ├── core-annotate/          # 非破坏性矢量标注命令栈、撤销/重做与 tiny-skia 光栅化
    ├── core-ocr/               # 统一文本 / 表格 / 公式 OCR Trait 接口与占位实现
    └── core-export/            # HTML / Markdown / .xlsx / LaTeX / MathML / Typst 导出
```

### 各 Crate 职责详解

1. **`crates/app-desktop`**（桌面宿主与交互壳层）
   - 基于 `eframe::Renderer::Wgpu` 启动主窗口，维护纯 Rust 多视口生命周期，Release 模式下自动启用 `windows_subsystem = "windows"` 隐藏控制台黑框。
   - `worker.rs`：通过 `crossbeam-channel` 将全屏冻结抓屏、剪贴板读写、PNG 保存、OCR、导出任务派发到独立后台线程，完成后通过 `egui::Context::request_repaint()` 唤醒 UI。
   - `overlay.rs`：全屏冻结多显示器透明无边框选区视口，支持鼠标框选、8 方向手柄微调、拖拽移动、方向键逐像素微调、11×11 实时像素放大镜、RGB/Hex 与物理尺寸 HUD，以及**实时矢量标注编辑**（矩形 / 椭圆 / 箭头 / 手绘 / 马赛克 / 文本、选中拖拽、色板与线宽切换、`Ctrl+Z` / `Ctrl+Shift+Z` 撤销重做，并在复制/贴图/保存/OCR 时自动光栅化合成）。
   - `pin.rs`：多窗口置顶无边框贴图管理器（`PinManager`），支持左键拖拽移动、滚轮缩放（25%–400%）、`Ctrl+滚轮` 或滑块调节透明度（20%–100%）以及悬停快捷操作条。
   - `clipboard.rs`：基于 `arboard`（MIT / Apache-2.0）实现跨平台剪贴板写入（RGBA 图像、纯文本/Markdown/LaTeX、HTML + 纯文本回退）。
   - `tray.rs`：零 LGPL 原生系统托盘——Windows 接入 Win32 `Shell_NotifyIconW`（内置 16×16 内存图标、左键截图、右键原生菜单），Linux 接入纯 Rust D-Bus `org.kde.StatusNotifierItem`（`zbus`，MIT，零 GTK）。
   - `hotkey.rs`：零 LGPL 原生全局热键——Windows 接入 Win32 `RegisterHotKey` / `WM_HOTKEY` 独立消息线程，Linux 接入纯 Rust X11 `XGrabKey`（`x11rb`，MIT/Apache-2.0，兼容 NumLock/CapsLock 掩码），无桌面会话时自动平滑降级。

2. **`crates/core-models`**（核心 IR 模型）
   - 几何与屏幕元数据：`Point2D`、`RectI32`（支持多屏负坐标）、`RectU32`、`ColorRgba`、`MonitorDescriptor`（含 HiDPI 逻辑/物理坐标换算与虚拟桌面联合包围盒 `virtual_desktop_bounds`）。
   - 图像 IR：`ImageRegion`（RGBA8 像素缓冲、虚拟桌面坐标、DPI 缩放比、安全裁剪、像素采样 `sample_rgba`、PNG 编码/保存与 `image::RgbaImage` 互转）。
   - 结构化文档 IR：`TableDocument` / `TableCell`（支持合并单元格 `row_span` / `col_span`、对齐、表头标记）、`FormulaDocument`（LaTeX / MathML / Typst 与行内/块级模式）、`RecognizedDocument`。

3. **`crates/core-capture`**（跨平台抓屏封装）
   - 定义 `ScreenCapturer` Trait，并提供基于 `xcap` 的 `XcapCapturer` 默认实现。
   - 支持枚举多显示器元数据、主屏捕获、单屏/区域捕获，以及多显示器混合 DPI 同步快照 `capture_all_monitors()`（返回 `DesktopSnapshot`）。

4. **`crates/core-annotate`**（矢量标注引擎）
   - `shape.rs`：定义矩形、椭圆、箭头、手绘路径、马赛克、文本等非破坏性矢量图元（`AnnotationKind`），提供命中检测（`hit_test`）、包围盒计算与裁剪坐标映射（`transform_to_crop`）。
   - `command.rs`：基于命令模式的 `AnnotationCommand` 与 `AnnotationStack`，提供确定性的执行、撤销（`undo`）与重做（`redo`）。
   - `raster.rs`：基于 `tiny-skia`（BSD-3-Clause）+ 像素块均值化马赛克滤波 + `ab_glyph`（Apache-2.0）纯 Rust OpenType 抗锯齿字体渲染，将所有矢量标注合成为 RGBA8 像素输出。

5. **`crates/core-ocr`**（统一 OCR 接口）
   - 定义线程安全的 `OcrEngine` Trait（`id` / `display_name` / `capabilities` / `recognize` / `recognize_table` / `recognize_formula`），支持文本、表格与公式识别模式。
   - 提供零外部依赖的 `StubOcrEngine` 占位实现，用于离线验证抓屏 → OCR → 导出全链路。

6. **`crates/core-export`**（多格式导出）
   - `table.rs`：将 `TableDocument` 导出为 GFM Markdown 表格、支持 `rowspan`/`colspan` 的语义化 HTML `<table>`，以及通过 `rust_xlsxwriter` 生成支持合并单元格与表头加粗的 `.xlsx` 文件/字节流。
   - `formula.rs`：将 `FormulaDocument` 导出为 LaTeX、通过 `latex2mathml` 转换为 MathML，以及通过 `mitex` 转换为 Typst 数学语法。

---

## 本地构建与打包

### 系统依赖（Linux）

`xcap`（X11 / PipeWire）与 `wgpu`（EGL / Wayland）在 Ubuntu / Debian 上需要以下开发包：

```bash
sudo apt-get install -y \
  pkg-config libclang-dev \
  libegl-dev libgbm-dev libpipewire-0.3-dev libdbus-1-dev \
  libxcb-randr0-dev libxcb-shm0-dev libxcb-xfixes0-dev libxkbcommon-dev
```

### 编译、测试与许可证检查

```bash
# 全工作区类型检查
cargo check --workspace --all-targets

# 运行单元测试
cargo test --workspace

# 运行许可证与依赖门禁（需安装 cargo-deny: cargo install --locked cargo-deny）
cargo deny check
```

### 打包 Windows 版本（x86_64）

在 Windows 原生环境：
```powershell
cargo build --release -p app-desktop
# 输出位于 target\release\snap-grid.exe
```

在 Linux 交叉编译打包 Windows 便携版（`x86_64-pc-windows-gnu`）：
```bash
rustup target add x86_64-pc-windows-gnu
sudo apt-get install -y mingw-w64 zip
./scripts/package-windows.sh
```

---

## 迭代进度与下一步 TODO

### P0 — 截图核心闭环（已完成）
- [x] **全屏冻结与选区交互（`app-desktop::overlay`）**：在透明无边框多视口中渲染 `xcap` 捕获的高分屏底图纹理，实现鼠标拖拽框选、8 方向手柄微调、方向键逐像素微调、11×11 像素放大镜与坐标/RGB/尺寸 HUD、浮动操作栏。
- [x] **多显示器与 HiDPI 适配（`core-models` + `core-capture` + `app-desktop`）**：新增 `DesktopSnapshot` 与 `capture_all_monitors()`，按每屏原生 DPI 独立映射逻辑/物理坐标，兼容混合 DPI 与负坐标多屏布局。
- [x] **剪贴板集成与多窗口贴图（`app-desktop::clipboard` + `app-desktop::pin`）**：接入 `arboard`（MIT/Apache-2.0）支持 RGBA 图像、纯文本、Markdown 与 HTML 剪贴板写入；实现多窗口置顶无边框贴图（滚轮缩放、`Ctrl+滚轮` 透明度调节、拖拽移动与一键复制/保存）。

### P1 — 矢量标注完善（已完成）
- [x] **实时矢量编辑（`core-annotate` + `app-desktop::overlay`）**：在冻结选区覆盖层与 `AnnotationStack` 之间建立双向交互（矩形/椭圆/箭头/手绘/马赛克/文本、选中拖拽与删除、色板与线宽切换、快捷键 `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y`，并在复制/贴图/保存/OCR 前通过 `rasterize_annotations` 合成）。
- [x] **完善 `tiny-skia` 光栅化（`core-annotate::raster`）**：补齐马赛克区域像素块均值化滤波，并接入 `ab_glyph`（Apache-2.0）纯 Rust OpenType 抗锯齿文字光栅化（支持自动发现系统字体与无字体环境纯 Rust 位图回退）。

### P2 — 系统级桌面能力（零 LGPL，Windows & Linux 已完成）
- [x] **原生系统托盘（`app-desktop::tray`）**：Windows 接入 Win32 `Shell_NotifyIconW`（内存生成 16×16 图标与原生右键菜单），Linux 接入纯 Rust D-Bus `org.kde.StatusNotifierItem`（`zbus`，零 GTK/LGPL）；macOS 保留 `NSStatusBar` 扩展位。
- [x] **原生全局热键（`app-desktop::hotkey`）**：Windows 接入 Win32 `RegisterHotKey` / `WM_HOTKEY` 后台线程，Linux 接入纯 Rust X11 `XGrabKey`（`x11rb`）；macOS / Wayland Portal 保留扩展位。

### P3 — OCR 引擎、中文化与结构化导出增强
- [x] **全中文 UI 与系统 CJK 字体自适应（`app-desktop::fonts` + `core-annotate`）**：启动时自动加载微软雅黑 / 思源黑体 / 苹方等系统 CJK 字体，修复中文与符号乱码；统一深色高对比度工具栏样式，避免浅色系统下工具栏文字不可见；预上传冻结底图纹理并使用不透明无边框全屏视口消除 Windows 截屏闪烁。
- [x] **Windows 原生增强离线 OCR + 双语融合 + 可选视觉大模型 OCR（`core-ocr`）**：
  - 本地增强预处理（`preprocess.rs`）：Rec.709 灰度去 ClearType 彩边、深色背景自动反转、对比度拉伸、2×/3× 高分放大、3×3 锐化与 32px 白边静区。
  - 中英双语空间融合（`merge_bilingual_words`）：并行运行 `zh-Hans` 与 `en-US` 并按框重合度择优融合，修复编号与字母被误识别为中文/符号的问题（如 `SOM×佣0938` → `SOMX000938`、`*` → `X`），并采用 X 区间投影支持左/中/右对齐表格列聚类。
  - 可选高精度视觉模型 OCR（`vision_http.rs`）：Windows 端通过原生 `winhttp.dll`（零 OpenSSL/C 依赖）直接对接本地 Ollama（如 `qwen2.5vl`）或兼容 OpenAI 协议的视觉大模型 API。
- [x] **表格/公式二次校对 UI 与 Word MathML / `.xlsx` 导出（`app-desktop` + `core-export`）**：主窗口支持可编辑表格网格（逐格修改、加行/加列、一键保存 `.xlsx`）、LaTeX 公式实时编辑与 Word 兼容 MathML（含 `xmlns` 命名空间）转换。
- [x] **手动打包流水线（`.github/workflows/ci.yml`）**：改为 GitHub Actions 手动触发（`workflow_dispatch`），默认构建 Windows x86_64 便携包并上传可下载产物（Artifact），按需可选 Linux / macOS / 全平台以及打包前检查（`cargo check` / `test` / `clippy` / `cargo-deny`）。
- [ ] **跨平台本地深度学习 OCR（ONNX / Candle）与 macOS 原生能力**：后续可扩展本地公式/表格深度学习模型（如 PaddleOCR / Pix2Text）以及 macOS `NSStatusBar` / `CGEventTap` / Vision OCR 与 Wayland GlobalShortcuts Portal。
