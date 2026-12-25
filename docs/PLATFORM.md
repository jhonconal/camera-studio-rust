# 跨平台依赖、权限与打包说明

本文档说明 Camera Studio 在 Linux、macOS 和 Windows 上的编译/运行依赖、摄像头权限、FFmpeg 旁路分发、许可证义务与打包步骤，以及当前验证边界。

## 1. 验证边界

| 平台 | 编译与无设备测试 | 真机摄像头与 GUI 实测 |
|---|---|---|
| Linux | 本地 & CI（`ubuntu-latest`） | 已在 Arch / Omarchy（内核 7.3，FJ Camera USB UVC）验证 |
| macOS | CI（`macos-latest`） | 需在真机 macOS 上按第 3 节清单验收 |
| Windows | CI（`windows-latest`） | 需在真机 Windows 上按第 4 节清单验收 |

---

## 2. Linux

### 2.1 编译期依赖

- Rust 1.85 及以上（stable toolchain）
- `libv4l-dev` / V4L2 头文件、`pkg-config`、`clang` / `libclang-dev`（`v4l` crate 通过 `bindgen` 生成绑定）
- 图形开发库：`libxkbcommon-dev`、`libwayland-dev`、`libx11-dev`、`libgl1-mesa-dev`、`libxcb-shape0-dev`、`libxcb-xfixes0-dev`

Debian / Ubuntu 示例：

```bash
sudo apt-get install -y \
  libv4l-dev pkg-config libclang-dev clang \
  libxkbcommon-dev libwayland-dev libgl1-mesa-dev \
  libx11-dev libxcb-shape0-dev libxcb-xfixes0-dev
```

Arch / Omarchy 示例：

```bash
sudo pacman -S --needed v4l-utils pkgconf clang libxkbcommon wayland mesa libx11 libxcb ffmpeg
```

### 2.2 运行期依赖与权限

- X11 或 Wayland + OpenGL。
- `ffmpeg`（可选；缺失时预览与抓拍仍可用，录制功能禁用）。
- `xdg-open`（可选；用于点击“打开输出目录”）。
- 摄像头访问权限：确保当前用户属于 `video` 组，修改后重新登录：

  ```bash
  sudo usermod -aG video "$USER"
  ```

- UVC 设备通常会同时暴露采集节点与 metadata 节点；Camera Studio 在 Linux 下会通过 V4L2 `query_caps` 自动过滤非采集节点（仅保留 `VIDEO_CAPTURE` / `VIDEO_CAPTURE_MPLANE`），并使用独立 V4L2 控制句柄读写控制项（失败时自动回退至 nokhwa）。

### 2.3 配置与默认输出目录

- 配置文件：`${XDG_CONFIG_HOME:-~/.config}/camera-studio/settings.json`
- 默认输出目录：XDG 视频目录下的 `CameraStudio`（若系统未定义视频目录，则回退至 `${XDG_DATA_HOME:-~/.local/share}/camera-studio/recordings`）。

### 2.4 打包脚本与骨架

推荐直接使用仓库提供的构建脚本（支持 `--target`、`--ffmpeg`、`--out-dir`、`--no-archive`）：

```bash
./scripts/build-release.sh
# 或附带 FFmpeg sidecar：
./scripts/build-release.sh --ffmpeg /path/to/ffmpeg
```

手动步骤参考：

```bash
cargo build --release -p camera-studio
mkdir -p dist/camera-studio-linux-x86_64
cp target/release/camera-studio dist/camera-studio-linux-x86_64/
cp LICENSE README.md assets/fonts/OFL.txt dist/camera-studio-linux-x86_64/
# 如需随包分发 FFmpeg，请放置可执行文件到同目录（并注意 GPL/LGPL 许可要求）：
# cp /path/to/ffmpeg dist/camera-studio-linux-x86_64/ffmpeg
tar -czf dist/camera-studio-linux-x86_64.tar.gz -C dist camera-studio-linux-x86_64
```

桌面启动器与图标安装示例（发布包已附带 `camera-studio.desktop` 与 `icons/hicolor/*/apps/camera-studio.png`）：

```bash
mkdir -p ~/.local/share/applications ~/.local/share/icons/hicolor
cp -r dist/camera-studio-0.1.0-linux-x86_64/icons/hicolor/* ~/.local/share/icons/hicolor/
cp assets/camera-studio.desktop ~/.local/share/applications/camera-studio.desktop
# 若二进制未加入 PATH，请将 Exec=camera-studio 改为绝对路径
```

---

## 3. macOS

### 3.1 后端与依赖

- 采集后端：AVFoundation（通过 `nokhwa`）。
- 编译期需安装 Xcode Command Line Tools（`xcode-select --install`）。
- 配置文件：`~/Library/Application Support/camera-studio/settings.json`。
- 默认输出目录：`~/Movies/CameraStudio`。

### 3.2 摄像头权限与 Entitlements

在发布 `.app` 包时，必须在 `Info.plist` 中声明摄像头用途说明：

```xml
<key>NSCameraUsageDescription</key>
<string>Camera Studio 需要访问摄像头以提供实时预览、抓拍和视频录制。</string>
```

若启用 Hardened Runtime 或 App Sandbox，还需在 entitlements plist 中包含：

```xml
<key>com.apple.security.device.camera</key>
<true/>
```

首次打开摄像头时系统会弹出授权框；如被拒绝，提示用户在 **系统设置 → 隐私与安全性 → 摄像头** 中重新开启。

### 3.3 `.app` 组装脚本与骨架（不含签名与公证）

在 macOS 上可直接运行：

```bash
./scripts/build-release.sh
# 或附带 FFmpeg sidecar：
./scripts/build-release.sh --ffmpeg /path/to/ffmpeg
```

手动步骤参考：

```bash
cargo build --release -p camera-studio
APP="dist/Camera Studio.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/camera-studio "$APP/Contents/MacOS/camera-studio"
cp assets/icons/camera-studio.icns "$APP/Contents/Resources/camera-studio.icns"
# 可选：将 FFmpeg sidecar 放入 Contents/MacOS 或 Contents/Resources
# cp /path/to/ffmpeg "$APP/Contents/Resources/ffmpeg"
cp LICENSE README.md assets/fonts/OFL.txt "$APP/Contents/Resources/"
# 在 Info.plist 中写入 CFBundleIconFile=camera-studio.icns 后打包：
ditto -c -k --sequesterRsrc --keepParent "$APP" "dist/Camera-Studio-macOS.zip"
```

> 签名与公证（`codesign` + `notarytool`）不在 v1 自动化范围内，正式对外分发前需使用 Apple Developer 证书签名并公证。

### 3.4 macOS 真机验收清单

- [ ] 启动后正确弹出摄像头权限请求并能正常授权。
- [ ] `devices --json`、`probe --json` 列出内置与外接摄像头。
- [ ] 预览画面流畅，分辨率/帧率切换正常，控制项（如有）可写回。
- [ ] 抓拍 PNG/JPEG 与带中文水印录制 MP4 正常落盘且可由 QuickTime 播放。
- [ ] 关闭窗口时录制能够完成收尾且无 `.part` 残留。

---

## 4. Windows

### 4.1 后端与依赖

- 采集后端：Media Foundation（通过 `nokhwa`）。
- 配置文件：`%APPDATA%\camera-studio\settings.json`。
- 默认输出目录：系统“视频”目录下的 `CameraStudio`（如 `%USERPROFILE%\Videos\CameraStudio`）。
- 所有 `ffmpeg` / `explorer` 子进程均启用 `CREATE_NO_WINDOW`（`0x0800_0000`），避免控制台窗口闪现。
- 构建脚本 `crates/camera-studio/build.rs` 会在 Windows 目标编译时自动查找 `rc.exe` / `llvm-rc` / `windres`，将 `assets/icons/camera-studio.ico` 嵌入 `camera-studio.exe`；`scripts\build-release.bat` 同时附带独立的 `camera-studio.ico`。

### 4.2 摄像头权限

需在 **设置 → 隐私和安全性 → 相机** 中开启相机访问权限，并允许桌面应用访问相机。

### 4.3 打包脚本与骨架（不含代码签名）

在 Windows 上可直接运行：

```bat
scripts\build-release.bat
REM 或附带 ffmpeg.exe sidecar：
scripts\build-release.bat --ffmpeg C:\path\to\ffmpeg.exe
```

手动步骤参考：

```powershell
cargo build --release -p camera-studio
New-Item -ItemType Directory -Force dist\camera-studio-windows-x86_64 | Out-Null
Copy-Item target\release\camera-studio.exe dist\camera-studio-windows-x86_64\
Copy-Item LICENSE, README.md, assets\fonts\OFL.txt dist\camera-studio-windows-x86_64\
# 可选：将 ffmpeg.exe 放置在同目录（程序会优先加载 sidecar）
# Copy-Item C:\path\to\ffmpeg.exe dist\camera-studio-windows-x86_64\
Compress-Archive -Path dist\camera-studio-windows-x86_64\* -DestinationPath dist\camera-studio-windows-x86_64.zip -Force
```

> 正式分发建议进行 Windows 代码签名以减少 SmartScreen 拦截。

### 4.4 Windows 真机验收清单

- [ ] `camera-studio.exe` 无额外控制台窗口闪烁，启动录制与打开输出目录正常。
- [ ] 摄像头枚举、预览、格式切换正常，中文字体清晰无方块。
- [ ] 带中文水印的抓拍与 MP4/MKV 录制正常，路径含中文或空格时无异常。
- [ ] 关闭窗口时录制可正常收尾，无 `.part` 残留。

---

## 5. FFmpeg 发现顺序与许可证说明

### 5.1 FFmpeg 发现顺序

Camera Studio 启动时会按以下顺序查找 `ffmpeg`（Windows 为 `ffmpeg.exe`）：

1. 环境变量 `CAMERA_STUDIO_FFMPEG` 指定的路径。
2. 主程序所在目录的 `ffmpeg` / `ffmpeg.exe` sidecar。
3. macOS `.app` 包内的 `Contents/Resources/ffmpeg`（`Contents/MacOS/ffmpeg` 已由第 2 步覆盖）。
4. 系统 `PATH` 中的 `ffmpeg`。

探测时会运行 `ffmpeg -version` 与 `ffmpeg -hide_banner -encoders`，仅当存在 `libx264` / `libx265` 时在界面与 CLI 中开放对应编码器选项。

### 5.2 开源许可证提示

- **Camera Studio 源代码**：MIT License（见根目录 [LICENSE](../LICENSE)）。
- **内嵌中文字体（`assets/fonts/NotoSansSC-Regular.otf`）**：SIL Open Font License 1.1，随包请一并附带 [assets/fonts/OFL.txt](../assets/fonts/OFL.txt)。
- **FFmpeg（外部子进程 / sidecar）**：启用了 `libx264` 或 `libx265` 的 FFmpeg 构建通常受 **GPL** 约束。若随安装包一并分发此类 FFmpeg 二进制文件，请务必遵守相应 GPL 义务（随附许可证文本、说明修改并提供对应源代码获取方式），或改用仅含 LGPL 兼容组件的构建配置。
