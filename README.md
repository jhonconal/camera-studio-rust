# Camera Studio · 摄像头工作站

本地优先、单摄像头的跨平台桌面工作站：打开即预览、能力可见可控、所见即所得水印合成、可靠 `.part` 原子落盘录制，并内置与界面复用同一套应用层的精简 CLI。

## 核心特性

- **实时预览**：保持宽高比缩放（letterbox），实时显示 `LIVE` / `REC` 角标、分辨率、帧率、像素格式与实测预览帧率；提供空态、加载态、错误态与重试按钮。
- **真实能力枚举与控制**：自动过滤 Linux V4L2 metadata 节点，完整读取格式与控制项（曝光、对焦、白平衡、亮度、对比度、饱和度、色调、伽马、增益、防闪烁频率、锐度、背光补偿等）；自动模式下关联控制项自动置灰不可用。
- **所见即所得水印**：预览、抓拍、录制共用同一条合成管线；支持文本占位符（`{camera}`、`{date}`、`{time}`、`{datetime}`）、可选 PNG/JPEG Logo、九宫格锚点、字号、边距、不透明度与半透明圆角底板；内嵌 Noto Sans SC 中文字体。
- **可靠抓拍与录制**：
  - 抓拍：PNG（无损）或 JPEG（质量 60–100），原子写入。
  - 录制：默认 MP4 / H.264，按 FFmpeg 能力可选 MKV、H.265 及三档质量（高质量 / 标准 / 轻量）；先写 `.part` 临时文件，正常收尾后原子重命名；异常或中断时自动清理或安全收尾。
  - 录制锁定：录制期间自动锁定设备切换、格式切换、水印与输出设置，仍允许实时调节摄像头控制项与抓拍；退出窗口时拦截关闭并等待录制收尾。
- **精简 CLI**：与 GUI 同一二进制、同一 `AppController`，支持 `devices`、`probe`、`snapshot`、`record`，适合自动化脚本与无界面环境。
- **配置持久化**：跨平台标准 JSON 配置目录，未知字段兼容、损坏自动备份 `.bak` 并回退默认值。

## 界面预览

| 空态 / 设备就绪 | 实时预览与设备格式 |
|---|---|
| ![空态](docs/screenshots/01-idle.png) | ![预览与设备](docs/screenshots/02-preview-device.png) |

| 摄像头控制 | 水印与输出设置 |
|---|---|
| ![控制](docs/screenshots/03-controls.png) | ![输出](docs/screenshots/04-output.png) |

| 录制中（输出设置锁定 + Toast） |
|---|
| ![录制中](docs/screenshots/05-recording.png) |

## 环境要求与快速开始

### 前置依赖

- Rust **1.85+**（stable toolchain）
- **FFmpeg**（用于视频录制；缺失时预览与抓拍仍可正常使用）
- Linux 编译期开发包：`libv4l-dev`、`pkg-config`、`clang`、`libclang-dev`、`libxkbcommon-dev`、`libwayland-dev`、`libgl1-mesa-dev`、`libx11-dev`、`libxcb-shape0-dev`、`libxcb-xfixes0-dev`（三平台详细说明见 [docs/PLATFORM.md](docs/PLATFORM.md)）

### 运行桌面界面

```bash
cargo run --release
```

### 常用快捷键（桌面端）

| 快捷键 | 功能 |
|---|---|
| `P` | 抓拍当前画面 |
| `R` | 开始 / 停止录制 |

（聚焦文本输入框、打开弹窗或退出收尾时自动禁用快捷键。）

### 构建发布产物

仓库提供跨平台发布构建脚本，默认将可执行文件、许可证与说明文档打包到 `dist/`（支持 `--target`、`--ffmpeg` / `FFMPEG_BIN`、`--out-dir`、`--no-archive`）：

```bash
# Linux / macOS
./scripts/build-release.sh
# 附带 FFmpeg sidecar 打包示例
./scripts/build-release.sh --ffmpeg /path/to/ffmpeg
```

```bat
REM Windows
scripts\build-release.bat
REM 附带 ffmpeg.exe sidecar 打包示例
scripts\build-release.bat --ffmpeg C:\path\to\ffmpeg.exe
```

## CLI 使用说明

不带子命令时启动图形界面；带子命令时以命令行模式运行，且不会修改已保存的界面设置。

```bash
# 列出采集设备（自动过滤 Linux metadata 节点）
camera-studio devices [--json]

# 探测设备能力（格式列表与控制项）
camera-studio probe [--device <ID或名称>] [--format WxH[@FPS]] [--json]

# 抓拍当前画面（PNG / JPEG）
camera-studio snapshot [-d <ID>] [-o <PATH>] [--format WxH[@FPS]] \
  [--watermark <TEXT>] [--anchor <位置>] [--no-plate] [--json]

# 录制视频（MP4 / MKV，H.264 / H.265）
camera-studio record [-d <ID>] [-o <PATH>] --duration <SECS> \
  [--format WxH[@FPS]] [--codec h264|h265] [--container mp4|mkv] \
  [--quality high|standard|light] \
  [--watermark <TEXT>] [--anchor <位置>] [--no-plate] [--json]
```

常用示例：

```bash
# 查看可用摄像头
camera-studio devices --json

# 抓拍一张带中文水印的 PNG
camera-studio snapshot -o /tmp/shot.png --watermark "工作站 · 测试水印"

# 以 1080p30 录制 8 秒 H.264 MP4，右下角烧录相机名与时间戳
camera-studio record --duration 8 -o /tmp/clip.mp4 \
  --format 1920x1080@30 --watermark "CAM-01 {datetime}"
```

`--anchor` 可选值：`top-left`、`top-center`、`top-right`、`middle-left`、`center`、`middle-right`、`bottom-left`、`bottom-center`、`bottom-right`。

## FFmpeg 发现顺序

启动时按以下顺序探测 `ffmpeg`（Windows 为 `ffmpeg.exe`）：

1. 环境变量 `CAMERA_STUDIO_FFMPEG` 指定的可执行文件路径；
2. 主程序所在目录的 `ffmpeg` / `ffmpeg.exe` sidecar；
3. macOS `.app` 包内的 `Contents/Resources/ffmpeg`；
4. 系统 `PATH` 中的 `ffmpeg`。

> 许可提示：启用了 `libx264` / `libx265` 的 FFmpeg 构建通常受 GPL 约束；如需随包分发 FFmpeg，请参阅 [docs/PLATFORM.md](docs/PLATFORM.md#52-开源许可证提示)。

## 工程结构

```text
camera-studio/
├─ assets/
│  ├─ logo.png             # 原始软件 Logo
│  ├─ icons/               # 多平台图标（PNG 16–512、logo-mark、Windows .ico、macOS .icns）
│  ├─ camera-studio.desktop# Linux 桌面启动器条目
│  └─ fonts/               # 内嵌 NotoSansSC-Regular.otf 与 SIL OFL 1.1 许可
├─ docs/
│  ├─ DESIGN.md            # 设计基线文档
│  ├─ PLATFORM.md          # 三平台依赖、权限、打包与验收清单
│  └─ screenshots/         # Xvfb 实测界面截图
├─ .github/workflows/      # Linux / Windows / macOS CI 工作流
└─ crates/
   ├─ camera-core/         # 领域模型、端口定义、错误类型（无 OS/UI/编解码依赖）
   ├─ camera-capture/      # nokhwa 适配器 + Linux V4L2 节点过滤与控制补强
   ├─ camera-media/        # 水印合成、命名、原子抓拍、FFmpeg 探测与录制
   ├─ camera-app/          # 状态机、Capture/Media Worker、配置持久化（无 UI）
   └─ camera-studio/       # eframe/egui 桌面界面与 clap CLI 入口
```

依赖严格自上而下：`camera-studio -> camera-app -> (camera-capture, camera-media) -> camera-core`。

## 开发与质量检查

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
```

## 文档与许可证

- 设计文档：[docs/DESIGN.md](docs/DESIGN.md)
- 跨平台与打包说明：[docs/PLATFORM.md](docs/PLATFORM.md)
- 代码许可证：[MIT License](LICENSE)
- 内嵌字体许可证：[SIL Open Font License 1.1](assets/fonts/OFL.txt)
