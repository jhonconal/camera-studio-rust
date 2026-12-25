# Camera Studio 设计文档

| 项目 | 内容 |
|---|---|
| 产品名 | Camera Studio · 摄像头工作站 |
| 版本 | v1.0（方案已确认） |
| 日期 | 2026-12-25 |
| 技术栈 | Rust + egui/eframe + nokhwa + FFmpeg |
| 目标平台 | Windows / macOS / Linux |

> 本文档是已确认的设计基线。所有“推荐”选项均已采纳：
> 原生 egui/eframe 界面、FFmpeg 子进程录制并随包分发、内嵌中文字体、v1 包含抓拍 / Logo 图片水印 / 精简 CLI。

---

## 1. 产品定位

Camera Studio 是一款本地优先、单摄像头的桌面工作站：

- **打开即预览**：选中摄像头即可看到实时画面，不需要复杂配置。
- **能力可见可控**：格式、分辨率、帧率与驱动控制项全部来自真实能力枚举，不展示不可用的选项。
- **所见即所得**：预览、抓拍、录制共用同一条合成管线，水印在三个出口完全一致。
- **可靠落盘**：录制先写 `.part` 临时文件，正常收尾后原子重命名；异常时清理临时文件，不破坏已有文件。
- **简洁、清晰、可复用**：核心领域不依赖 GUI / 操作系统 / 编解码器；应用层可脱离界面运行，同时驱动桌面端与 CLI。

## 2. 范围

### 2.1 v1 必须交付

1. 摄像头枚举与刷新，展示名称、后端、设备 ID。
2. 能力获取：像素格式 × 分辨率 × 帧率、当前格式、驱动支持的控制项及其范围 / 选项 / 当前值。
3. 摄像头控制：亮度、对比度、饱和度、锐度、增益、伽马、曝光、对焦、白平衡等驱动实际暴露的控制；支持开关、滑杆、枚举。
4. 实时预览：保持宽高比、实际帧率、分辨率显示、丢帧统计、空态 / 加载态 / 错误态。
5. 抓拍：当前合成帧保存为 PNG 或 JPEG，原子写入。
6. 录制：MP4 / H.264 默认，支持 MKV、H.264、H.265（按 FFmpeg 实际能力提供）；质量档位；计时、大小、帧数、丢帧统计；优雅停止。
7. 水印：文本 + 动态时间 / 相机名占位符；可选 Logo 图片；九宫格锚点、边距、字号、Logo 宽度、不透明度、底板开关。
8. 文件基础能力：输出目录、文件名模板、非法字符清理、重名自动后缀、原子写入、打开输出目录。
9. 配置持久化：JSON 配置文件，损坏自动回退，未知字段兼容。
10. 精简 CLI：`devices`、`probe`、`snapshot`、`record`，与 GUI 复用同一套应用服务。
11. 跨平台工程：三平台 CI 编译与测试、平台权限 / 打包说明、FFmpeg 旁路查找。

### 2.2 v1 明确不做

- 音频录制、麦克风混音。
- 多摄像头同时预览 / 同时录制。
- 直播推流、RTMP、虚拟摄像头。
- 录像回放、媒体库、剪辑。
- 美颜 / 滤镜 / 色彩调整管线（水印除外）。
- 云台（PTZ）专用界面。
- 自动分段、定时录制。
- 带签名与公证的安装包（提供打包说明与脚本骨架，签名需发布证书）。

### 2.3 后续可扩展方向（不改变架构）

- 硬件编码（NVENC / VideoToolbox / Media Foundation）作为新的 FFmpeg 参数档。
- 带时间戳的传输格式，以支持可变帧率与音频。
- 多摄像头：每个设备一个 CaptureWorker，UI 增加会话切换。
- 多语言：文案集中管理后替换。
- 热插拔自动检测。

---

## 3. 技术选型与理由

| 关注点 | 选型 | 理由 |
|---|---|---|
| 桌面界面 | `eframe/egui 0.31`（glow / OpenGL） | 纯 Rust、单进程、三平台原生窗口；预览帧留在进程内，无 WebView 和 IPC 转发；Tauri/Electron 会引入前端技术栈和帧传输开销 |
| 采集 | `nokhwa 0.10.11`，特性 `input-native + decoding` | 统一封装 Linux V4L2、macOS AVFoundation、Windows Media Foundation；MJPEG / YUYV / NV12 / RAW 解码为 RGBA |
| Linux 补强 | `v4l 0.14` | 过滤非采集节点（metadata）；读取完整 V4L2 控制描述（菜单项、布尔、inactive 标记）；独立控制句柄读写控制值 |
| 编码录制 | 外部 `ffmpeg` 子进程，stdin 接收 RGBA 原始帧 | 编解码与封装最稳妥，无需链接原生库；可探测并使用 libx264 / libx265；缺失时禁用录制并提示 |
| 图像 | `image 0.25`（png、jpeg）、`ab_glyph 0.2` | 纯 Rust 解码、编码、字体栅格化 |
| 字体 | 内嵌 `NotoSansSC-Regular.otf`（SIL OFL 1.1） | 三平台中文字形一致；UI 与水印共用同一字体 |
| 并发 | 标准线程 + `crossbeam-channel` | 设备读取、编码写入都是阻塞操作；不使用 Tokio，避免异步运行时和染色函数 |
| 配置 | `serde` / `serde_json` + `directories` | 跨平台标准配置目录；JSON 便于排查 |
| CLI | `clap 4`（derive） | 与 GUI 同一二进制；无子命令时启动 GUI |
| 日志 | `tracing` + `tracing-subscriber` | 结构化、可按 `RUST_LOG` 调整 |
| 错误 | 库内 `thiserror`，边界 `anyhow` | 错误类型结构化，用户提示友好 |

### 3.1 FFmpeg 发现顺序

1. 环境变量 `CAMERA_STUDIO_FFMPEG` 指定的可执行文件。
2. 程序所在目录的 `ffmpeg`（Windows 为 `ffmpeg.exe`）。
3. macOS `.app` 包内 `Contents/MacOS/ffmpeg` 或 `Contents/Resources/ffmpeg`。
4. `PATH` 中的 `ffmpeg`。

启动时执行 `ffmpeg -version` 与 `ffmpeg -hide_banner -encoders`，缓存路径、版本与可用编码器（`libx264`、`libx265`）。Windows 下子进程使用 `CREATE_NO_WINDOW`。

### 3.2 字体与许可证

- 路径：`assets/fonts/NotoSansSC-Regular.otf`（Noto CJK 子集 OTF，SIL OFL 1.1）。
- 许可证：`assets/fonts/OFL.txt`。
- UI 与 `camera-media` 通过 `include_bytes!` 共用同一份字体。
- 工程代码许可证：MIT（根目录 `LICENSE`）。

---

## 4. 总体架构

### 4.1 目录结构

```text
camera-studio/
├─ Cargo.toml                  # workspace
├─ README.md                   # 使用说明
├─ LICENSE                     # MIT
├─ .gitignore
├─ assets/
│  └─ fonts/
│     ├─ NotoSansSC-Regular.otf
│     └─ OFL.txt
├─ docs/
│  ├─ DESIGN.md                # 本文档
│  └─ PLATFORM.md              # 三平台权限、依赖与打包说明
├─ .github/workflows/ci.yml    # Linux / Windows / macOS 矩阵
└─ crates/
   ├─ camera-core/             # 领域模型、端口、错误（无 OS / UI / 编解码依赖）
   ├─ camera-capture/          # NokhwaBackend + Linux V4L2 补强
   ├─ camera-media/            # 水印合成、抓拍编码、命名、FFmpeg 录制
   ├─ camera-app/              # 状态机、Worker、Command/Event、配置（无 UI）
   └─ camera-studio/           # eframe 界面 + CLI + 组装入口
```

### 4.2 依赖方向

```text
camera-studio ──▶ camera-app ──▶ camera-capture ──▶ camera-core
                              └─▶ camera-media   ──▶ camera-core
```

- 依赖只能自上而下，禁止反向依赖。
- `camera-core` 不依赖 nokhwa、egui、ffmpeg、image。
- `camera-app` 不依赖 egui；`camera-studio` 的 CLI 与 GUI 都通过 `camera-app` 工作。
- 替换采集后端或编码器只需改对应适配器 crate，不动上层。

### 4.3 核心端口

```rust
pub trait CameraBackend: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn list_devices(&self) -> Result<Vec<DeviceInfo>, CoreError>;
    fn open(
        &self,
        id: &DeviceId,
        prefer: Option<&VideoFormat>,
    ) -> Result<Box<dyn CameraSession>, CoreError>;
}

pub trait CameraSession: Send {
    fn info(&self) -> CameraInfo;
    fn format(&self) -> VideoFormat;
    fn capabilities(&self) -> &CameraCapabilities;
    fn set_format(&mut self, format: &VideoFormat) -> Result<Vec<ControlDescriptor>, CoreError>;
    fn controls(&self) -> &[ControlDescriptor];
    fn set_control(
        &mut self,
        id: &str,
        value: ControlValue,
    ) -> Result<Vec<ControlDescriptor>, CoreError>;
    fn next_frame(&mut self) -> Result<Frame, CoreError>;
}
```

### 4.4 核心数据模型（`camera-core`）

- `DeviceId(String)`、`DeviceInfo { id, name, backend, detail }`。
- `PixelFormat::{Mjpeg, Yuyv, Nv12, Gray, RawRgb, RawBgr, Unknown}`，带自动选择优先级。
- `VideoFormat { pixel_format, width, height, fps }`。
- `Frame { sequence, captured_at, width, height, pixels: Arc<[u8]> }`：RGBA8，构造时校验长度。
- `ControlDescriptor { id, label, raw_name, group, kind, inactive, read_only }`：
  - `kind`：`Toggle { value }`、`Slider { value, min, max, step, default, unit }`、`Choice { value, options, default }`。
  - `ControlValue`：`Toggle(bool)` 或 `Integer(i64)`。
  - `group`：`Exposure`（曝光与对焦）、`WhiteBalance`、`Image`、`Other`。
- `WatermarkSpec`、`OutputSpec`、`RecordingSpec`、`RecordingStats`、`RecordingSummary`。
- `CoreError::{DeviceNotFound, PermissionDenied, Busy, Unsupported, InvalidInput, Backend, Capture, Io}`；`hint()` 给出可操作建议。
- 所有跨层展示 / 持久化结构派生 `Serialize, Deserialize`（`CameraCapabilities`、`CameraInfo` 等），直接服务 CLI JSON 输出。

### 4.5 错误处理约定

- 库层只返回类型化错误，不 `unwrap` 用户数据、不做进程级退出。
- 系统错误统一映射为 `CoreError` / `MediaError` / 应用层用户提示：
  - 权限不足 → `PermissionDenied` + 平台授权提示；
  - 设备忙 → `Busy`；
  - FFmpeg 缺失 → 录制禁用 + 说明；
  - 无效水印图片 → 保持上一份有效水印并提示。
- 应用层错误以 Toast 展示；Toast 只做提示，不代替状态回滚。

---

## 5. 运行时模型

### 5.1 线程与数据流

```text
CameraSession ──frame──▶ CaptureWorker ──bounded(2)──▶ MediaWorker ──latest──▶ UI 预览
                         (独占设备会话)                │ 水印合成
                                                        ├─▶ 抓拍 PNG/JPEG（原子写入）
                                                        └─bounded(8)─▶ Recorder 写线程
                                                                          │ stdin
                                                                          ▼
                                                                       ffmpeg
                                                                          │
                                                         .part 文件 ──rename──▶ 成片
```

| 角色 | 线程 | 职责 |
|---|---|---|
| CaptureWorker | 独立线程 | 独占 `CameraSession`；处理刷新、打开、关闭、切格式、设控制；读取帧并投递 |
| MediaWorker | 独立线程 | 持有水印合成器与最新合成帧；应用水印；发布预览；处理抓拍；管理录制开始 / 停止 |
| Recorder 写线程 | 每次录制一个（MediaWorker 派生） | 向 FFmpeg stdin 写帧；统计进度；关闭 stdin、等待退出、重命名并上报结果 |
| UI 主线程 | 事件循环 | 只绘制界面、发送命令、消费事件与最新预览帧；不做设备 / 编码 I/O |

### 5.2 通道与背压

- CaptureWorker → MediaWorker：`crossbeam_channel::bounded(2)`，`try_send`。队列满则丢弃新帧并计数，**绝不阻塞控制命令与关闭操作**。CaptureWorker 在读取下一帧之前先处理完所有待处理命令，控制延迟不超过一帧。
- MediaWorker → 预览：`PreviewMailbox`（`Mutex<Option<Arc<Frame>>>` 单槽），新帧覆盖旧帧，UI 每帧取最新。
- MediaWorker → Recorder：`bounded(8)`，`try_send`。队列满则丢帧并原子计数，界面显示丢帧数；录制完成后若有丢帧，摘要给出警告。
- Worker → App：`EventBus`（发送 `AppEvent` + 可选唤醒回调）。UI 注册唤醒回调为 `ctx.request_repaint()`；CLI 不注册，仅轮询。
- 采集 / 录制统计事件至少间隔约 500 ms，避免刷屏。

### 5.3 Command / Event

- **CaptureCommand**：`RefreshDevices`、`Open { id }`、`Close`、`SetFormat { format }`、`SetControl { id, value }`、`Shutdown`。
- **MediaCommand**：`SetWatermark(WatermarkSpec)`、`StartRecording { camera_name, format, output }`、`StopRecording`、`Snapshot { camera_name, snapshot }`、`Shutdown`。
- **AppEvent** 主要类别：
  - 设备：`DevicesLoaded`、`DeviceListFailed`、`CameraOpened`、`CameraOpenFailed`、`CameraClosed`、`CameraInterrupted`；
  - 格式 / 控制：`FormatChanged`、`FormatChangeFailed`、`ControlsUpdated`、`ControlFailed`；
  - 录制：`RecordingStarted`、`RecordingStartFailed`、`RecordingProgress`、`RecordingFinished`；
  - 抓拍：`SnapshotSaved`、`SnapshotFailed`；
  - 杂项：`MediaError`。
- `AppController` 是 UI 的唯一入口：`refresh_devices`、`select_device`、`open_device`、`close_camera`、`set_format`、`set_control`、`start_recording`、`stop_recording`、`snapshot`、`update_watermark`、`update_output`、`poll`、`take_preview`、`begin_shutdown`、`shutdown_blocking`。

### 5.4 状态机

```text
摄像头：
  Closed ──Open──▶ Opening ──成功──▶ Streaming
                       │               │  ▲
                       │ 失败          │  │ FormatChanged / FormatChangeFailed(已恢复)
                       ▼               ▼  │
                     Closed          SwitchingFormat
Streaming / SwitchingFormat ──Close / 设备断开──▶ Closed

录制（仅 Streaming 时可进入）：
  Idle ──StartRecording──▶ Starting ──RecordingStarted──▶ Recording
                                                              │ StopRecording
                                                              ▼
                                                          Stopping ──RecordingFinished──▶ Idle
```

**约束规则（控制器强制执行，界面同步禁用）：**

1. 录制状态非 `Idle` 时：禁止关闭摄像头、切换设备、切换格式、修改水印、修改输出配置。控制器返回明确错误，不发送命令。
2. 录制中允许：调节摄像头控制项、抓拍。
3. 停止录制后进入 `Stopping`，等待 `RecordingFinished` 才回到 `Idle`，期间不能开始下一次录制。
4. 摄像头读取连续失败（断开）时：CaptureWorker 关闭会话并发出 `CameraInterrupted`；若正在录制，控制器发送 `StopRecording` 让已有画面正确收尾。
5. 退出：若录制非空闲，先进入 `ShuttingDown`，发送 `StopRecording`，等待 `RecordingFinished`（带超时）；期间界面显示“正在完成录制，请稍候…”；完成后再关闭 Worker 并退出。
6. 切换格式失败：适配器尝试恢复旧格式；恢复成功发 `FormatChangeFailed { restored }`，界面回到 `Streaming` 并提示；恢复失败发 `CameraInterrupted`，回到 `Closed`。

### 5.5 关闭与资源释放

- `AppController::shutdown_blocking(timeout)`：停止录制（如有）→ 发 `CaptureCommand::Shutdown` → 发 `MediaCommand::Shutdown` → `join` 两个 Worker 线程（带超时轮询）。
- Worker 线程在通道断开或收到 `Shutdown` 时退出；Recorder 线程在 stdin 关闭并等待 FFmpeg 后退出。
- 所有 FFmpeg 子进程在失败路径都 `kill` + `wait`，并删除临时 `.part` 文件。

---

## 6. 采集层设计（`camera-capture`）

### 6.1 `NokhwaBackend`

- 设备 ID 统一格式：`nokhwa:{index}`（Linux 下 `index` 即 `/dev/videoN` 的 N）。
- **Linux 枚举**：遍历 `/dev/video*`，用 `v4l::Device::with_path(...).query_caps()` 过滤，仅保留 `VIDEO_CAPTURE` 或 `VIDEO_CAPTURE_MPLANE` 节点。名称取 `caps.card`，详情写入 `caps.bus` / 路径。**不得把 metadata 节点展示给用户**。
- **非 Linux 枚举**：`nokhwa::query(ApiBackend::Auto)`，转换为 `DeviceInfo`；后端名按平台标注（AVFoundation / MediaFoundation）。
- **打开流程**：
  1. `Camera::new(CameraIndex::Index(index), RequestedFormat::with_formats(AbsoluteHighestResolution, &color_frame_formats()))`。
  2. 枚举能力：`compatible_fourcc()` → 每个格式 `compatible_list_by_resolution()`；去重、过滤 `fps == 0`，排序（格式优先级 → 分辨率从高到低 → 帧率从高到低）。失败则回退为“仅当前格式”。
  3. 选择目标格式：`prefer` 若在能力列表中则使用；否则按 `select_preferred_format` 自动选择：
     - 先选像素格式优先级最高的一类（MJPEG > YUYV > NV12 > RGB24 > BGR24 > GRAY）；
     - 在该类中选面积不超过 1920×1080 的最大分辨率；若全部超过，则选面积最小的；
     - 该分辨率下选最高帧率。
  4. 若目标格式与当前不同，调用 nokhwa `set_camera_requset(Exact(...))` 并重新 `open_stream()`；记录实际生效格式。
  5. 读取控制项（Linux 使用 V4L2 句柄，见 6.2；其他平台使用 nokhwa）。
  6. 返回 `NokhwaSession`。
- **取帧**：`camera.frame()` → `Buffer::decode_image::<RgbAFormat>()` → `Frame`；序号递增；时间戳取系统当前时间（若驱动提供可优先使用）。
- **设置格式**：调用 nokhwa 切换；成功后刷新控制项并返回；异常映射为 `CoreError`。
- **读取失败**：映射为 `CoreError::Capture`，由 CaptureWorker 统计连续失败次数后触发断开流程。

### 6.2 Linux V4L2 控制补强

nokhwa 的 V4L 后端在控制枚举上存在两个问题：遇到复合 / 位掩码控制会整体失败；菜单项名称与部分 UVC 控制（自动曝光、自动白平衡等）无法友好呈现。因此 Linux 下使用独立的 `v4l::Device` 句柄枚举与读写控制：

- 会话打开后额外打开 `/dev/videoN` 作为控制句柄（不参与取流）。若打开失败则退回 nokhwa 控制。
- 枚举 `device.query_controls()`，只展示以下类型：
  - `Boolean` → `Toggle`；
  - `Integer` / `Integer64` → `Slider`（`min/max/step/default/unit`，步长为 0 时按 1 处理）；
  - `Menu` / `IntegerMenu` → `Choice`，选项来自 `items`。
  - `Button`、`String`、`Bitmask`、复合 / 负载类型（如 `region_of_interest_rectangle`、`region_of_interest_auto_ctrls`）一律忽略。
- 读取当前值用 `device.control(id)`；读取失败（如写保护、类型不支持）的控制直接跳过。
- 控制 ID 格式 `v4l2:{id:#010x}`；每个会话保存 `id → 原始 V4L2 ID` 映射。
- 设置控制：范围 / 枚举合法性先校验；`device.set_control(Control { id, value })`；随后重新读取全部控制项，返回新的 `ControlDescriptor` 列表（自动模式切换后 `inactive` 标志随之更新）。
- 标签与分组映射（未列出的控制使用驱动名，归入 `Other`）：

| V4L2 ID | 驱动名 | 中文标签 | 分组 | 呈现 |
|---|---|---|---|---|
| 0x00980900 | brightness | 亮度 | 图像 | 滑杆 |
| 0x00980901 | contrast | 对比度 | 图像 | 滑杆 |
| 0x00980902 | saturation | 饱和度 | 图像 | 滑杆 |
| 0x00980903 | hue | 色调 | 图像 | 滑杆 |
| 0x0098090c | white_balance_automatic | 自动白平衡 | 白平衡 | 开关 |
| 0x00980910 | gamma | 伽马 | 图像 | 滑杆 |
| 0x00980913 | gain | 增益 | 图像 | 滑杆 |
| 0x00980918 | power_line_frequency | 防闪烁频率 | 图像 | 枚举（禁用 / 50 Hz / 60 Hz） |
| 0x0098091a | white_balance_temperature | 色温 | 白平衡 | 滑杆，单位 K |
| 0x0098091b | sharpness | 锐度 | 图像 | 滑杆 |
| 0x0098091c | backlight_compensation | 背光补偿 | 图像 | 0–1 时开关，否则滑杆 |
| 0x009a0901 | auto_exposure | 自动曝光 | 曝光与对焦 | 枚举（手动 / 自动） |
| 0x009a0902 | exposure_time_absolute | 曝光时间 | 曝光与对焦 | 滑杆，单位 ×100 µs |
| 0x009a0903 | exposure_dynamic_framerate | 动态帧率 | 曝光与对焦 | 开关 |
| 0x009a090a | focus_absolute | 对焦 | 曝光与对焦 | 滑杆 |
| 0x009a090c | focus_automatic_continuous | 自动对焦 | 曝光与对焦 | 开关 |

- 控制排序：分组顺序（曝光与对焦 → 白平衡 → 图像 → 其他）→ 组内固定优先级（上表顺序，未列出的按驱动 ID 升序）。
- 若 V4L2 控制句柄打开失败，回退到 nokhwa `camera_controls()`：`KnownCameraControl` 映射到中文标签与对应分组，`ControlValueDescription` 映射为 `Toggle/Slider/Choice`，`Other` 使用驱动 `name`；`active == false` 或标志含 `Disabled` → `inactive = true`；标志含 `ReadOnly` → `read_only = true`。

### 6.3 实测环境事实（Linux）

- 机器：Omarchy（Arch 系），内核 7.3，rustc 1.100，FFmpeg 9.1。
- 摄像头：`FJ Camera: FJ Camera`，USB UVC。
- `/dev/video0`（FJ Camera 采集）、`/dev/video1`（metadata）、`/dev/video2`（IR Camera 采集）、`/dev/video3`（metadata）。
- 格式：MJPEG 1920×1080@30、1280×720@30、640×480@30、640×360@30、320×180@30；YUYV 640×480@30、640×360@30、320×180@30。
- 控制：亮度、对比度、饱和度、色调、自动白平衡、伽马、增益、防闪烁频率（枚举）、色温（自动白平衡开启时为 inactive）、锐度、背光补偿、自动曝光（枚举）、曝光时间（自动曝光时为 inactive）、动态帧率；另有 ROI 复合控制（忽略）。

---

## 7. 媒体层设计（`camera-media`）

### 7.1 水印模型

```rust
pub struct WatermarkSpec {
    pub enabled: bool,              // 默认 false
    pub text: String,               // 默认 "{camera}  {datetime}"
    pub image_path: Option<PathBuf>,// 可选 Logo（PNG/JPEG）
    pub anchor: Anchor,             // 九宫格，默认 BottomRight
    pub margin_pct: f32,            // 画面宽度百分比，默认 2.0
    pub size_pct: f32,              // 字号 = 画面宽度 × size_pct%，默认 2.6
    pub image_width_pct: f32,       // Logo 宽度百分比，默认 12.0
    pub opacity: f32,               // 0.10–1.00，默认 0.85
    pub plate: bool,                // 半透明深色圆角底板，默认 true
}
```

- 占位符：`{camera}`（当前摄像头名称）、`{date}`（`YYYY-MM-DD`）、`{time}`（`HH:MM:SS`）、`{datetime}`（`YYYY-MM-DD HH:MM:SS`）；未知占位符原样保留。
- 参数校验 / 钳制：`margin_pct ∈ [0, 10]`、`size_pct ∈ [1.0, 8.0]`、`image_width_pct ∈ [3, 40]`、`opacity ∈ [0.1, 1.0]`；NaN / 无穷回退到默认值。
- 渲染：
  - 使用内嵌 Noto Sans SC 与 `ab_glyph` 将文本逐字栅格化为透明图层；支持多行（`\n`）；行高 = 字号 × 1.35；字号 = `width × size_pct%`，最小 10 px。
  - 文本层包含内边距（约字号 28%）；启用底板时绘制深色半透明圆角矩形（约 `rgba(10,12,16,0.58)`），否则仅用右下偏移阴影提升可读性；文字为白色。
  - Logo 加载后转为 RGBA，按 `width × image_width_pct%` 等比缩放；色彩与透明度保留。
  - 文本与 Logo 同时存在时组成一个整体块：Logo 在上、文本在下，间距约字号 0.35 倍；整体块按九宫格锚点 + 边距定位，保证不会互相重叠。
  - 所有图层按 `opacity` 与帧像素做整数 Alpha 混合，只混合包围矩形区域，不遍历整帧。
- 缓存：
  - 缓存键 = `(画面宽, 画面高, 规范化后的 spec, 展开后的文本, Logo 是否变化)`。
  - 仅在键变化时重建图层；静态文本不重复栅格化；含时间占位符时每秒重建一次。
  - Logo 路径或内容变化时重新加载；路径无效或解码失败返回 `MediaError::InvalidWatermark`，由控制器拒绝本次修改并保留上一份有效配置。
- 统一出口：MediaWorker 对每个原始帧：水印禁用 → 直接复用 `Arc<Frame>`；启用 → 复制像素并混合水印，生成新的 `Arc<Frame>`，再发布预览、抓拍与录制。
- `OverlayCompositor` API：`new(spec, camera_name)`、`set_spec(spec) -> Result<(), MediaError>`、`process(frame, camera_name, now) -> Result<Arc<Frame>, MediaError>`；便于独立测试。

### 7.2 命名与文件

- 文件名模板占位符：`{camera}`、`{date}`（`YYYYMMDD`）、`{time}`（`HHMMSS`）、`{datetime}`（`YYYYMMDD-HHMMSS`）；未知占位符保留并清理花括号。
- 清理规则：替换 `< > : " / \ | ? *` 与控制字符为 `_`；去除首尾空格与点；空字符串回退为 `camera`；限制为 80 个 Unicode 字符。
- 录制扩展名：MP4 → `.mp4`，MKV → `.mkv`。快照：PNG → `.png`，JPEG → `.jpg`。
- 重名处理：`{stem}.{ext}` → `{stem}_01.{ext}` → `{stem}_02.{ext}` …（最多 9999）。
- 录制临时文件：`{final_file_name}.part`（与最终文件同目录）。通过 `create_new` 预留临时文件，最终文件存在则换下一个后缀。
- 抓拍：编码到内存 → 写 `{final}.part` → 原子 `rename` 为最终文件名。
- `open_output_dir(path)`：Linux `xdg-open`，macOS `open`，Windows `explorer`；失败返回错误并由界面提示。

### 7.3 抓拍

- PNG：`DynamicImage::ImageRgba8` 编码；压缩级别默认（Fast/Adaptive 均可）。
- JPEG：丢弃 Alpha 通道转 RGB，`JpegEncoder::new_with_quality`，质量 60–100（默认 92）。
- 抓拍使用 MediaWorker 中最新合成帧；若尚无帧返回“画面尚未就绪”。
- 抓拍同步编码（约几十毫秒），不派生子线程；在录制进行时同样可用。

### 7.4 录制规格

- 容器与编码：
  - MP4 + H.264（`libx264`），默认；
  - MP4 + H.265（`libx265`，附 `-tag:v hvc1`），仅当 FFmpeg 提供时可选；
  - MKV + H.264 / H.265。
- 质量档位：

| 档位 | CRF | preset |
|---|---|---|
| 高质量 | 18 | medium |
| 标准（默认） | 21 | veryfast |
| 轻量 | 27 | veryfast |

- 输出像素格式 `yuv420p`；奇数宽高时自动加 `-vf scale=trunc(iw/2)*2:trunc(ih/2)*2` 保护编码器；MP4 加 `-movflags +faststart`。
- 无音频：`-an`。帧率取当前摄像头格式的协商帧率，原始帧尺寸取当前格式；录像期间禁止切换格式，保证尺寸 / 帧率一致。
- 参数模板（标准档、H.264、MP4）：

```text
ffmpeg -hide_banner -loglevel error -y
  -f rawvideo -pixel_format rgba -video_size {w}x{h} -framerate {fps} -i pipe:0
  -an -c:v libx264 -preset veryfast -crf 21 -pix_fmt yuv420p
  -movflags +faststart -f mp4 {temp}.part
```

- 开始录制流程（MediaWorker）：
  1. 检查 FFmpeg 路径与所选编码器是否可用；检查输出目录可创建 / 可写；构造最终与临时路径。
  2. 启动 FFmpeg（stdin 管道、stdout 丢弃、stderr 管道由独立线程读取并截断保存）。
  3. 启动 Recorder 写线程；成功后发 `RecordingStarted { path, temp_path }`；失败清理临时文件并发 `RecordingStartFailed`。
- 写线程：
  - 接收 `bounded(8)` 的 `Arc<Frame>`；`write_all(frame.pixels)`；累计帧数与字节数；约每 500 ms 发一次 `RecordingProgress`。
  - 队列满时 MediaWorker 的 `submit` 返回 false 并递增丢帧计数（原子变量，写线程读取）。
  - 收到停止信号（发送端关闭）或写错误后：关闭 stdin → `wait` → 处理退出码与 stderr → 成功则 `rename(temp, final)` 并校验文件大小 → 发送 `RecordingFinished(Ok(summary))`；失败则终止子进程、删除 `.part`、发送 `RecordingFinished(Err(message))`。
- 停止录制：MediaWorker 丢弃发送端并标记停止中；继续处理预览帧但不再提交给 Recorder；收到 `RecordingFinished` 后 `join` 写线程并清理句柄。
- 丢帧提示：`RecordingSummary.warning = Some("录制期间丢弃 N 帧，成片时长可能短于实际时长")`。
- 限制说明：CFR 管道不携带逐帧时间戳；过载丢帧只计数并警告，不静默伪装成完整时长。v2 可替换为带时间戳的传输方式。

---

## 8. 应用层设计（`camera-app`）

### 8.1 配置与目录

- 配置目录：`directories::ProjectDirs::from("", "", "camera-studio")`。
  - Linux：`~/.config/camera-studio/settings.json`
  - macOS：`~/Library/Application Support/camera-studio/settings.json`
  - Windows：`%APPDATA%\camera-studio\settings.json`
- 默认输出目录：系统“视频”目录下的 `CameraStudio`（`UserDirs::video_dir()`）；取不到时用配置目录下 `recordings`；再不行用当前目录。
- `Settings { version: 1, output: OutputSpec, watermark: WatermarkSpec }`，`#[serde(default)]` 保证字段兼容。
- 保存：先写 `settings.json.tmp` 再 `rename` 原子替换；连续修改去抖约 500 ms 保存一次，退出时强制保存。
- 加载失败：把损坏文件改名为 `settings.json.bak`，使用默认配置并生成 Toast 提示。
- 启动时输出目录不存在则创建（创建失败不影响启动，录制预检时报错）。
- 配置不保存摄像头物理控制值；只持久化界面偏好（输出、水印、上次选择设备）。

### 8.2 `AppController`

持有：`CaptureCommand` 发送端、`MediaCommand` 发送端、`AppEvent` 接收端、PreviewMailbox、后台线程 JoinHandle、`SettingsStore`、状态、Toast 列表。

状态字段：
- `devices: Vec<DeviceInfo>`、`devices_loading: bool`、`selected_device: Option<DeviceId>`；
- `camera: CameraPhase::{Closed, Opening(DeviceInfo), Streaming(CameraView), SwitchingFormat(CameraView)}`；
- `recording: RecordingPhase::{Idle, Starting, Recording { started_at: Instant, path: PathBuf, stats: RecordingStats }, Stopping { path: PathBuf, stats: RecordingStats }}`；
- `ffmpeg: Option<FfmpegInfo>`、`settings: Settings`、`shutting_down: bool`、`shutdown_ready: bool`；
- `toasts: Vec<Toast>`、`last_snapshot`、`last_recording_summary`。
- `CameraView { info: CameraInfo, format: VideoFormat, controls: Vec<ControlDescriptor> }`。

关键方法行为：
- `refresh_devices()`：发送刷新；界面显示加载状态。首次加载完成后若未选择设备，默认选中第一台。
- `select_device(id)`：仅更新选中项并保存设置；若当前为 `Streaming` 且未录制，直接调用 `open_device(id)` 实现切换。
- `open_device(id)`：录制非空闲或打开中时拒绝；设置 `Opening`，发送 `Open`。
- `close_camera()`：录制非空闲时拒绝；发送 `Close`；收到 `CameraClosed` 后回到 `Closed`。
- `set_format(format)`：仅 `Streaming` 且未录制时允许；校验格式在能力列表中；切到 `SwitchingFormat`，发 `SetFormat`。
- `set_control(id, value)`：仅 `Streaming` 且非格式切换时允许；发送 `SetControl`（不乐观更新状态，等待 `ControlsUpdated`）；若输出 event 失败会刷新控制项并弹 Toast。
- `update_watermark(spec) -> Result<(), String>`：录制中拒绝；钳制参数；校验 Logo 可加载；写入配置、发 `SetWatermark`、保存去抖。
- `update_output(output)`：录制中拒绝；校验后写入配置并保存。
- `start_recording()`：要求 `Streaming`、`recording == Idle`、FFmpeg 可用、所选编码器可用；置 `Starting` 并发送命令；`RecordingStarted` → `Recording`；`RecordingStartFailed` → `Idle` + Toast；`RecordingFinished` → `Idle` + 摘要 / 警告 / 错误 Toast。
- `snapshot()`：要求 `Streaming`、`recording != Starting` 且非格式切换（录制中允许）；发送 `Snapshot`。
- `take_preview() -> Option<Arc<Frame>>`：从 `PreviewMailbox` 取走最新合成帧。
- `poll() -> bool`：非阻塞消费全部事件、更新状态与 Toast 过期、执行去抖保存；返回是否有状态变化。
- 事件唤醒：UI 构造完成后调用 `set_waker(Box::new(move || ctx.request_repaint()))`。

### 8.3 Toast

- 类型：`Success`（绿色）、`Info`（蓝 / 中性）、`Warning`（琥珀）、`Error`（红）。
- 默认 4 秒后自动消失，错误 6 秒；最多保留 5 条；可手动关闭。
- 录制丢帧警告 Toast 持续 8 秒。

### 8.4 CLI 行为（`camera-studio` crate）

```text
camera-studio                         # 启动 GUI
camera-studio devices [--json]
camera-studio probe [--device <ID>] [--json]
camera-studio snapshot [-d <ID>] [-o <PATH>] [--format WxH[@FPS]]
                       [--watermark <TEXT>] [--anchor <位置>] [--no-plate]
camera-studio record   [-d <ID>] [-o <PATH>] --duration <SECS>
                       [--format WxH[@FPS]] [--codec h264|h265] [--container mp4|mkv]
                       [--quality high|standard|light]
                       [--watermark <TEXT>] [--anchor <位置>] [--no-plate]
```

- 未指定 `-o` 时使用配置的默认输出目录与文件名模板；指定 `-o` 时以其父目录为输出目录、文件主名为模板（扩展名决定格式）。
- 未指定 `--device` 时打开第一台设备。`--format` 在能力列表中找匹配项（只给 `WxH` 时在匹配分辨率中选择优先级最高的格式）。
- `--watermark` 未提供时禁用录制水印；提供时启用，默认右下角。`--anchor` 取值：`top-left|top-center|top-right|middle-left|center|middle-right|bottom-left|bottom-center|bottom-right`。
- CLI 通过 `AppController` 驱动，无界面、无 waker，轮询间隔 5–10 ms；失败退出码非 0 并在 stderr 输出原因。
- `probe` 输出设备信息、格式列表与控制项（JSON 或可读文本）。

---

## 9. 界面设计（`camera-studio` crate）

### 9.1 视觉语言

- 深色主题：背景 `#0F1215`、面板 `#151A1F`、卡片 `#1B2229`、描边 `#2A333D`、主文字 `#E9EEF3`、次文字 `#8E9BA8`。
- 强调色：琥珀 `#F5A524`（品牌 / 主操作 / 选中态）；录制红 `#EF4444`；成功绿 `#34D399`；警告琥珀；错误红。
- 圆角：卡片 / 按钮 8–10 px；输入框 6 px；间距 4 / 8 / 12 / 16 / 24 的倍数。
- 字号：正文 14、标题 16、区块标题 12（次级色、粗体效果通过颜色和字距实现）、预览大数字 20–28、录制计时 18 等宽风格。
- 中文字体：Noto Sans SC 作为 Proportional 首选，加入 Monospace 回退；默认拉丁字体保留英文回退。
- 所有图标可选用自绘矢量（egui Painter 画圆 / 圆角矩形 / 线条），不依赖彩色 Emoji。
- 窗口默认 1440×900，最小 1120×720；高 DPI 由 egui 自动处理。

### 9.2 布局

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ [品牌标] Camera Studio · 摄像头工作站   [设备下拉 ▾] [打开预览/关闭] [刷新]  │
│                                             ● 预览中   FFmpeg 就绪          │
├───────────────────────────────────────────────────┬────────────────────────┤
│                                                   │ [设备] [控制] [输出]   │
│                                                   │                        │
│                   预览画布                         │   右侧检查器           │
│            （保持宽高比 / 黑边填充）                 │   （可滚动）           │
│   ┌ REC 00:12 ┐               1920×1080 · 30 fps  │                        │
│                                                   │                        │
│                                                   │                        │
├───────────────────────────────────────────────────┴────────────────────────┤
│ [抓拍]  [● 开始录制 / ■ 停止录制]   计时 · 大小 · 丢帧     [打开输出目录]   │
└────────────────────────────────────────────────────────────────────────────┘
```

### 9.3 顶栏

- 品牌标（自绘 34×34 琥珀圆角方块 + 镜头图形）+ “Camera Studio” + 小字“摄像头工作站”。
- 设备下拉：显示 `名称`（不可用时显示“未发现摄像头”），宽度约 260；下拉中每项显示名称与后端标签。
  - `Closed` 时选择仅更新选中项；`Streaming` 时选择另一台设备立即切换；录制中禁用。
- 主按钮：未连接时显示“打开预览”；已连接时显示“关闭预览”；打开中 / 切格式 / 关闭中禁用并显示加载状态。
- 刷新按钮：重读设备列表；打开 / 录制期间禁用或排队。
- 状态胶囊：`未连接`（灰点）/ `正在打开…`（琥珀点）/ `预览中`（绿点）/ `录制中`（红点）/ `正在保存…`。
- FFmpeg 胶囊：就绪显示“FFmpeg 就绪”（悬停显示版本）；未找到显示“FFmpeg 未找到”（悬停说明安装 / 配置路径）。

### 9.4 预览画布

- 背景 `#090B0D`，四周 16 px 内边距，居中按源宽高比缩放（letterbox），不裁剪不拉伸。
- 新帧到达时更新纹理；尺寸变化时重建纹理 `preview`。
- 画面角标（仅界面显示，不进入成片）：
  - 左上：`预览中 · LIVE`（绿点）或 `● REC 00:12`（红底白字胶囊，录制中）；
  - 右上：`1920×1080 · 30 fps · MJPEG`；
  - 右下：`预览 29.8 fps`（按新帧到达间隔做指数平滑）。
- 空态（无设备）：居中自绘相机图标 + “未发现摄像头” + 平台授权提示；按钮“刷新设备”。
- 空态（有设备但未打开）：图标 + 设备名称 + 按钮“打开预览”。
- 打开中 / 切格式中：居中旋转加载指示 + 文案。
- 摄像头错误：图标 + 错误信息 + 提示 + “重试”按钮（重新打开当前选中设备）。

### 9.5 右侧检查器

顶部标签栏三个标签，选中项下方琥珀色指示条。

#### 标签一：设备

- 未打开摄像头：显示占位提示“打开摄像头后可查看设备信息与支持的能力”，并提供设备摘要（当前下拉选中的设备）。
- 已打开：
  - “当前摄像头”卡片：名称、后端标签、设备 ID（次要色）、详情。
  - “画面格式”：
    - 分辨率 `ComboBox`（能力列表中去重，按面积从大到小）；
    - 帧率 `ComboBox`（当前分辨率下可用的帧率从高到低）；
    - 像素格式 `ComboBox`（当前分辨率下可用格式，按优先级）；
    - 切换逻辑：
      - 改分辨率：保留当前帧率（若可用）；在可用格式中按优先级选像素格式；否则取该分辨率最高帧率 + 最优格式。
      - 改帧率：在匹配分辨率与帧率的格式中选优先级最高者；否则选最接近的可选组合（保持分辨率，选可用帧率）。
      - 改像素格式：在该格式 + 当前分辨率下优先保持帧率，否则取最高帧率。
    - 录制中 / 打开中 / 切格式中全部禁用，旁注“录制中不可切换格式”。
  - “支持的格式（N）”：列表，每行“分辨率 · 帧率”与格式徽标；当前格式高亮；限高滚动。
  - 若能力枚举失败或仅有单格式，也正常展示当前格式。
  - 下方小字显示实际生效格式，便于确认驱动是否接受请求。

#### 标签二：控制

- 未打开 / 不在 `Streaming`：占位提示。
- 已打开但无控制：“此摄像头没有可调节的控制项”。
- 按分组渲染：`曝光与对焦`、`白平衡`、`图像`、`其他`（仅显示非空分组）。
- 控件：
  - 开关：自绘 Switch（36×20，轨道 + 圆点，约 150 ms 过渡可用 `ctx.animate_bool`）。标签在左，开关在右。
  - 滑杆：第一行标签左对齐、当前值 + 单位右对齐（次要色）；第二行 `egui::Slider`，自定义轨道 / 手柄颜色；禁用时灰显。
  - 枚举：标签 + `ComboBox`。
  - `inactive`：整行禁用并降低不透明度；悬停提示“当前自动模式下不可用”；`read_only` 提示“只读”。
  - 悬停标签显示驱动原始名称（`raw_name`）供诊断。
- 交互：
  - 开关 / 枚举：变化后立即发送 `SetControl`。
  - 滑杆：拖动期间更新本地草稿，节流约 80 ms 发送一次，松手立即发送最终值；收到 `ControlsUpdated` 后以设备回读值为准同步草稿（正在拖动时保留草稿）。
  - 发送失败：Toast 提示，草稿回滚到设备当前值。
  - 切换自动模式后，返回的新控制列表中关联手动控制会变为 `inactive`，界面立即更新。

#### 标签三：输出

录制中整页禁用（顶部提示“录制中：水印与输出设置已锁定”，所有控件 `add_enabled_ui(false, ...)`）。

- **水印** 区块：
  - 开关“启用水印”。
  - “水印文字”单行输入框；下方说明“可用占位符：{camera} 摄像头名、{date} 日期、{time} 时间、{datetime} 日期时间”。
  - “位置”：3×3 九宫格按钮（自绘网格，高亮当前锚点），右侧显示当前位置名称。
  - 滑杆：
    - 字号 `size_pct` 1.0–8.0%，步进 0.1，显示 `%`；
    - 边距 `margin_pct` 0–10%，步进 0.1；
    - 不透明度 `opacity` 10–100%，步进 1；
  - 开关“半透明底板”。
  - Logo：
    - 路径输入框 + “选择图片…”按钮（内置文件选择器，支持 PNG / JPG / JPEG）+ “清除”按钮；
    - 选中后显示缩略图或加载失败提示（控制器校验失败时）；
    - 滑杆“Logo 宽度” `image_width_pct` 3–40%，步进 0.5。
  - 每次变更调用 `controller.update_watermark`；失败时 UI 保留原值并显示 Toast。预览即时更新。
- **文件与编码** 区块：
  - 输出目录：路径输入框 + “选择文件夹…”（内置目录选择器）+ “恢复默认”；
  - 文件名模板输入框 + 实时示例（成功示例如 `FJ Camera_20261225-173012.mp4`）；
  - 录制格式：MP4 / MKV；
  - 视频编码：H.264 / H.265（H.265 不可用时选项禁用并标注“当前 FFmpeg 不支持”）；
  - 质量：高质量 / 标准 / 轻量；
  - 抓拍格式：PNG / JPEG；JPEG 时显示质量滑杆 60–100。
  - 文本输入在失焦或回车时提交校验；有效则更新并保存。

### 9.6 底部操作栏

- 左：抓拍按钮（相机图标 + “抓拍”，次按钮样式）；快捷键 `P`。
- 中左：录制主按钮：
  - 空闲：“● 开始录制”（红底白字）；`Streaming` 且 FFmpeg 就绪时可用；
  - `Starting`：“正在启动…”禁用；
  - 录制中：“■ 停止录制”（深色底、红色描边或白字，悬停变亮）；快捷键 `R`；
  - `Stopping`：“正在保存…”禁用；
  - 不可用原因用悬停提示说明。
- 中：录制计时（`00:12`，等宽数字）与状态文字“录制中 · 1920×1080 · 30 fps”；录制时显示文件大小与丢帧（有丢帧时红色）。
- 右：“打开输出目录”按钮 + 上方 / 下方以次要色显示当前输出目录（超长中间省略）。
- 快捷键仅在无文本输入聚焦、无弹窗、非录制锁定冲突时触发；按下后调用与按钮相同的控制器方法。

### 9.7 内置文件选择器

不引入 rfd / GTK 依赖，自绘模态窗口：

- 标题：“选择水印图片”或“选择输出文件夹”。
- 顶部：当前路径（可编辑输入框，回车跳转）、“上一级”按钮、“主目录”快捷按钮。
- 列表：目录优先，其次图片文件（图片模式仅列 `.png/.jpg/.jpeg`，不区分大小写）；单击选中，双击进入目录（或直接选中图片）；当前选中项高亮。
- 底部：“取消”+“选择此文件夹”/“选择图片”；读取目录失败在窗口内显示错误。
- 确认后关闭窗口并调用对应控制器方法。

### 9.8 Toast 与退出遮罩

- Toast 固定显示在右下角（底栏上方 96 px 处），自下而上堆叠，宽度 320–420 px；带类型色条 / 图标与关闭按钮；出现 / 消失可用简单透明度动画。
- 窗口关闭请求：
  - 若录制空闲：正常关闭；`on_exit` 调用 `shutdown_blocking`。
  - 若录制非空闲：调用 `begin_shutdown()`，取消本次关闭（`ViewportCommand::CancelClose`），全屏半透明遮罩显示“正在完成录制，请稍候…（即将保存到 …）”；后台收尾完成后再次发送 `ViewportCommand::Close`，此时正常退出。

### 9.9 空态 / 禁用态 / 可访问性

- 所有禁用按钮通过悬停提示说明原因（录制中、FFmpeg 未找到、未连接等）。
- 错误信息使用中文，保留技术细节在次要文本 / 日志中。
- 对比度：正文与背景对比度 > 7:1，次要文字 > 4.5:1。
- 键盘可达：Tab 聚焦、Enter / Space 激活标准 egui 控件；快捷键不抢占文本输入。

---

## 10. 跨平台设计

### 10.1 Linux

- 依赖：`libv4l` / V4L2 头文件（编译期）、X11 或 Wayland + OpenGL（运行期）；`xdg-open`（可选，用于打开目录）。
- 权限：用户需属于 `video` 组（`sudo usermod -aG video $USER` 后重新登录）。
- 设备节点过滤：必须过滤 metadata 节点（见 6.3）。
- 界面环境：X11、Wayland 均支持（eframe features: `x11`, `wayland`, `glow`）。
- 自动测试 / 截图环境：Xvfb + `LIBGL_ALWAYS_SOFTWARE=1`（Mesa llvmpipe）；用 ImageMagick `import` 抓图。

### 10.2 macOS

- 权限：应用包 `Info.plist` 写入 `NSCameraUsageDescription`（例如“Camera Studio 需要访问摄像头以提供预览、抓拍和录制。”）；沙盒 / 强化运行时下需要摄像头 entitlement（`com.apple.security.device.camera`）。
- 首次调用摄像头时 macOS 弹出授权；拒绝后提示前往“系统设置 → 隐私与安全性 → 摄像头”。
- 打包：`.app/Contents/MacOS/camera-studio` + 同目录 `ffmpeg` sidecar 或 `Contents/Resources/ffmpeg`；可使用 `ditto` / 简单脚本组装。
- 本地无法运行 macOS 实测；通过 CI `macos-latest` 验证编译与无设备测试；真机运行列入验收清单。

### 10.3 Windows

- 采集：Media Foundation（nokhwa `input-msmf`）。
- 权限：系统“隐私和安全性 → 相机”中允许桌面应用访问相机。
- 子进程：FFmpeg 使用 `CREATE_NO_WINDOW`；stdout 丢弃、stderr 管道读取，避免控制台闪现。
- 路径：使用 `PathBuf` / `OsStr`，不拼接字符串路径；当前目录查找 `ffmpeg.exe`。
- 本地无法运行 Windows 实测；通过 CI `windows-latest` 验证编译与无设备测试；真机运行列入验收清单。

### 10.4 分发与 FFmpeg 许可

- 发布包随附 FFmpeg 可执行文件（各平台对应构建），放在程序同目录或 `.app/Contents/MacOS`。
- 启用 libx264 / libx265 的 FFmpeg 构建通常为 GPL；分发前需按 GPL 义务提供相应源码 / 许可文本，或改用 LGPL 兼容编码器配置。README / PLATFORM 文档中明确提示。
- 中文字体为 SIL OFL 1.1，随包附带 `OFL.txt` 即可。
- 签名 / 公证 / 安装器不在 v1 自动化范围内，文档提供步骤。

---

## 11. 测试策略与验收标准

### 11.1 单元测试

| Crate | 覆盖内容 |
|---|---|
| camera-core | 帧尺寸校验、格式标签与排序、控制值序列化、参数钳制 |
| camera-capture | 默认格式选择（`select_preferred_format`）、V4L2 ID → 标签 / 分组映射、菜单 / 布尔 / 整型到 `ControlDescriptor` 的转换（纯函数） |
| camera-media | 占位符展开（固定时间）、文件名清理、重名后缀、FFmpeg 参数生成、质量档位映射、九宫格每个锚点定位、边距 / 字号 / 不透明度钳制、中文文本非空栅格化、`opacity` 影响像素、Logo 叠加与错误路径 |
| camera-app | 配置默认值、序列化往返、损坏回退、状态机拒绝规则（不启动线程的纯规则测试可辅以集成测试） |

### 11.2 集成测试（`camera-app/tests`）

使用 `FakeBackend`（实现 `CameraBackend` / `CameraSession`），生成可辨认图案的合成帧（例如纯色或带编号色块），控制项可读写，可配置在第 N 帧后失败；无需真实摄像头。

1. **发现与打开**：刷新设备 → 打开 → 收到 `CameraOpened`，状态为 `Streaming`，能力列表与控制项与 Fake 一致。
2. **控制**：设置开关 / 滑杆 / 枚举后 Fake 内部值更新，收到刷新后的 `ControlsUpdated`；关联控制状态变化可反映。
3. **录制端到端**（本机有 FFmpeg 时执行；否则跳过并打印提示）：
   - 打开 → 开始录制 → 等待约 1.2 秒 → 停止 → 等待 `RecordingFinished(Ok)`；
   - 最终文件存在、无 `.part` 残留；
   - `ffprobe` 检查容器、编码（h264）、分辨率、像素格式 `yuv420p`、帧率 30；实际时长约等于录制时长（±0.5s）；丢帧为 0；
   - 录制状态回到 `Idle`，可以再次开始并生成第二个文件（重名自动加后缀）。
4. **录制锁定**：`Recording` 期间 `open_device`、`close_camera`、`set_format`、`update_watermark`、`update_output` 均返回错误且状态不变；`snapshot` 成功；停止并完成后上述操作恢复可用。
5. **停止中状态**：发送 `StopRecording` 后到 `RecordingFinished` 之前不能开始新录制。
6. **抓拍与水印一致性**：
   - 关闭水印抓拍一次，开启水印（右下角、纯色底板 + 文字）再抓拍一次；
   - 解码两张 PNG，后者右下角区域存在明显像素差异，未覆盖区域完全一致；
   - 中文水印（如“工作站 · 测试水印”）栅格化后差异像素数量大于阈值。
7. **格式切换失败**：Fake 会话对某格式返回错误；控制器回到 `Streaming` 且保留旧格式，并产生错误 Toast / 事件。
8. **采集中断**：Fake 在第 N 帧后返回错误；若正在录制，录制被停止并正常产出可播放文件（或明确失败并清理 `.part`），状态回到 `Closed`。
9. **优雅退出**：录制中调用 `begin_shutdown` → 文件完成并保存 → `shutdown_ready == true`。

### 11.3 真机端到端（Linux + FJ Camera）

- `camera-studio devices --json`：恰好列出 2 台采集设备（FJ Camera、FJ Camera IR Camera），不含 metadata 节点。
- `camera-studio probe --json`：格式列表与 `v4l2-ctl --list-formats-ext` 一致；控制项包含亮度、对比度、饱和度、自动白平衡、色温、自动曝光、曝光时间等；inactive 标记正确。
- 控制回读：`probe` 或录制流程中把亮度从 0 设到 10 再读回 10；把自动白平衡设为 false 后色温不再 inactive；设置自动曝光为手动后曝光时间可用。
- `camera-studio record --duration 8 -o /tmp/...mp4 --watermark "CAM-01 {datetime}" --format 1920x1080@30`：
  - 退出码 0；`ffprobe` 报告 `h264`、`1920x1080`、`yuv420p`、`30 fps`、时长约 8 秒；
  - 抽帧图片肉眼 / 像素检查右下角水印存在且中文无方块；
  - 无 `.part` 残留。
- `camera-studio snapshot -o ...png --watermark "测试水印"`：输出可读 PNG，水印已烧录。
- 真实 UI（Xvfb + 软件 OpenGL，或真实桌面）：
  - 启动后截图：空态、打开摄像头预览态、控制滚动区域、输出标签页、录制中状态、保存遮罩；
  - 确认中文字体、布局、截断、对比度正常；
  - 在真实桌面手动点击验证打开 / 切换格式 / 调控制 / 抓拍 / 录制 / 停止 / 退出收尾。

### 11.4 质量门槛

- `cargo fmt --all -- --check` 通过。
- `cargo clippy --workspace --all-targets -- -D warnings` 通过（允许有明确理由的 `allow`，但需极少且注明）。
- `cargo test --workspace` 全部通过；FFmpeg 集成测试在本机与带 FFmpeg 的 CI 上实际执行。
- 1080p30 预览无明显卡顿（UI 帧率与摄像头帧率匹配）；水印合成单帧耗时不成为瓶颈（1080p 下目标 < 5 ms，以实际测量为准）。
- 连续录制 3 次开始 / 停止，均成功产出文件，无残留临时文件、无句柄泄漏。

### 11.5 CI 矩阵

`.github/workflows/ci.yml`：

- `ubuntu-latest`：安装 libv4l-dev / pkg-config 等；`cargo fmt --check`、`cargo clippy`、`cargo test --workspace`（无真实摄像头，使用 FakeBackend；若 runner 无摄像头则真机测试不执行）。
- `windows-latest`、`macos-latest`：`cargo test --workspace`（FakeBackend + 单元测试；FFmpeg 不存在时集成测试安全跳过）。
- 缓存 Cargo 依赖；固定 toolchain stable（≥ 1.85）。

---

## 12. 实施顺序与里程碑

### M0 技术验证（先做，去风险）

- 用最小可执行验证：`v4l` 节点过滤；nokhwa 打开 FJ Camera 并枚举格式；独立 V4L2 控制句柄在 nokhwa 取流期间可读写；nokhwa 切到 1920×1080 MJPEG 并解码为 RGBA；FFmpeg 管道录制 1080p30 可播放 MP4；ab_glyph 渲染中文水印正常。
- 产出：确认 nokhwa 方案可行；如控制句柄不可用，启用 nokhwa 回退并记录限制。
- 通过标准：真机读到帧、控制可写回、录制文件可播放。

### M1 核心与适配器

- workspace 骨架、字体资源、README 初稿。
- `camera-core` 全部模型与端口 + 单元测试。
- `camera-capture`（focused：Linux 完整；非 Linux 编译路径）。
- `camera-media`（水印、命名、抓拍、FFmpeg 发现 / 参数 / Recorder）+ 单元测试。

### M2 应用层与 CLI

- `camera-app`：Worker、EventBus、PreviewMailbox、AppController、状态机、配置存储。
- 集成测试（FakeBackend）。
- `camera-studio` CLI（devices / probe / snapshot / record）。
- 真机端到端验证并修复问题。

### M3 桌面界面

- eframe 应用外壳、主题、中文字体、顶栏、预览、底栏、三个检查器标签、文件选择器、Toast、退出遮罩、快捷键。
- Xvfb 截图检查；真机录制与预览验证。

### M4 加固与交付

- 错误路径：格式切换失败恢复、设备断开、FFmpeg 失败、磁盘 / 目录不可写、损坏配置恢复。
- 文档定稿：README、docs/DESIGN.md、docs/PLATFORM.md。
- CI 工作流、.gitignore、LICENSE、字体许可。
- 最终验收：全部测试 + 真机检查 + 截图归档（docs/screenshots/）。

---

## 13. 风险与应对

| 风险 | 影响 | 应对 |
|---|---|---|
| nokhwa 三个后端能力 / 控制不一致 | 某些平台控制项少或枚举失败 | 端口隔离；M0 验证；Linux 原生 V4L2 补强；其他平台必要时只替换对应适配器 |
| Linux 控制句柄与取流句柄并存失败 | 控制不可用 | M0 验证；失败时退回 nokhwa 控制；文档说明驱动限制 |
| FFmpeg 未安装或编码器缺失 | 无法录制 | 启动探测；UI 禁用并解释；仅展示可用编码器；随包 sidecar 分发 |
| FFmpeg 许可（libx264 GPL） | 分发合规 | 文档明确提示；发布时附许可 / 源码或采用合规构建 |
| 编码过载丢帧导致时长偏短 | 成片与预期不符 | 有界队列 + 丢帧计数 + 警告；默认 veryfast；后续时间戳方案 |
| Windows / macOS 无法本机实测 | 运行时兼容未知 | CI 编译与单元测试；平台清单；后端可替换；交付时声明验证边界 |
| 中文字体缺失 / 字形不一致 | 界面或水印方块 | 内嵌 NotoSansSC；测试渲染中文水印 |
| 录制中退出导致文件损坏 | 数据丢失 | `.part` + 原子重命名；退出拦截与收尾遮罩；失败清理 |

---

## 14. 验收清单（交付时逐项确认）

- [ ] 设计文档（本文档）与 README、平台文档、许可证、字体许可均已落盘。
- [ ] workspace 所有 crate 按分层依赖，`camera-core` 无 OS / UI / 编解码依赖。
- [ ] 设备列表过滤 metadata 节点；能力列表与真机一致。
- [ ] 真机控制项可读、可写、可回读，inactive 联动正确。
- [ ] 预览可显示，中文界面无方块、无溢出遮挡（截图核查）。
- [ ] 抓拍 PNG / JPEG 正常，水印与预览一致。
- [ ] 录制 MP4 / H.264 可播放，水印已烧录，无 `.part` 残留；重名自动加后缀。
- [ ] 录制中锁定规则、停止中状态、断开收尾、退出收尾均生效。
- [ ] 配置持久化、损坏回退、输出目录创建。
- [ ] 单元测试、集成测试、真实 FFmpeg 测试全部通过；fmt / clippy 干净。
- [ ] CI 配置覆盖三平台；平台权限与打包步骤已文档化。
- [ ] CLI `devices/probe/snapshot/record` 可用，退出码正确。
