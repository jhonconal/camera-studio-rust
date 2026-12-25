#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

TARGET=""
FFMPEG_PATH="${FFMPEG_BIN:-}"
OUT_DIR="$ROOT_DIR/dist"
NO_ARCHIVE=0

usage() {
  cat <<'EOF'
Camera Studio 发布构建脚本 (Linux / macOS)

用法:
  ./scripts/build-release.sh [选项]

选项:
  --target <TRIPLE>   指定 Cargo 目标三元组 (例如 x86_64-unknown-linux-gnu)
  --ffmpeg <PATH>     附带打包指定路径的 ffmpeg 可执行文件（也可通过 FFMPEG_BIN 环境变量指定）
  --out-dir <DIR>     指定输出目录（默认: ./dist）
  --no-archive        仅生成目录产物，不打包 .tar.gz / .zip
  -h, --help          显示本帮助信息
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      [[ $# -ge 2 ]] || { echo "错误：--target 需要提供参数" >&2; exit 1; }
      TARGET="$2"
      shift 2
      ;;
    --ffmpeg)
      [[ $# -ge 2 ]] || { echo "错误：--ffmpeg 需要提供路径参数" >&2; exit 1; }
      FFMPEG_PATH="$2"
      shift 2
      ;;
    --out-dir)
      [[ $# -ge 2 ]] || { echo "错误：--out-dir 需要提供目录参数" >&2; exit 1; }
      OUT_DIR="$2"
      shift 2
      ;;
    --no-archive)
      NO_ARCHIVE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "错误：未知参数: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

# 解析工作区版本号
VERSION="$(awk '
  /^\[workspace\.package\]/ { in_pkg = 1; next }
  /^\[/ { in_pkg = 0 }
  in_pkg && $1 == "version" {
    gsub(/"/, "", $3)
    print $3
    exit
  }
' "$ROOT_DIR/Cargo.toml")"
VERSION="${VERSION:-0.1.0}"

# 推断目标 OS 与架构
detect_os_arch() {
  if [[ -n "$TARGET" ]]; then
    case "$TARGET" in
      *apple-darwin*) OS="macos" ;;
      *linux*)        OS="linux" ;;
      *windows*)      OS="windows" ;;
      *)              OS="unix" ;;
    esac
    case "$TARGET" in
      aarch64-*|arm64-*) ARCH="aarch64" ;;
      x86_64-*)          ARCH="x86_64" ;;
      i686-*)            ARCH="x86" ;;
      *)                 ARCH="${TARGET%%-*}" ;;
    esac
  else
    case "$(uname -s)" in
      Darwin) OS="macos" ;;
      Linux)  OS="linux" ;;
      *)      OS="$(uname -s | tr '[:upper:]' '[:lower:]')" ;;
    esac
    case "$(uname -m)" in
      arm64|aarch64) ARCH="aarch64" ;;
      x86_64|amd64)  ARCH="x86_64" ;;
      *)             ARCH="$(uname -m)" ;;
    esac
  fi
}

detect_os_arch

# 如果指定了 FFmpeg，先校验文件存在
if [[ -n "$FFMPEG_PATH" && ! -f "$FFMPEG_PATH" ]]; then
  echo "错误：指定的 FFmpeg 文件不存在: $FFMPEG_PATH" >&2
  exit 1
fi

echo "==> 构建 Camera Studio v${VERSION} (${OS}-${ARCH})"
cd "$ROOT_DIR"

BUILD_ARGS=(build --release -p camera-studio)
if [[ -n "$TARGET" ]]; then
  BUILD_ARGS+=(--target "$TARGET")
  BIN_SRC="$ROOT_DIR/target/$TARGET/release/camera-studio"
else
  BIN_SRC="$ROOT_DIR/target/release/camera-studio"
fi

if [[ "$OS" == "windows" ]]; then
  BIN_SRC="${BIN_SRC}.exe"
fi

cargo "${BUILD_ARGS[@]}"

if [[ ! -f "$BIN_SRC" ]]; then
  echo "错误：未找到构建产物: $BIN_SRC" >&2
  exit 1
fi

PKG_NAME="camera-studio-${VERSION}-${OS}-${ARCH}"
STAGE_DIR="$OUT_DIR/$PKG_NAME"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

copy_common_docs() {
  local dest="$1"
  cp "$ROOT_DIR/LICENSE" "$dest/"
  cp "$ROOT_DIR/README.md" "$dest/"
  cp "$ROOT_DIR/docs/PLATFORM.md" "$dest/"
  cp "$ROOT_DIR/assets/fonts/OFL.txt" "$dest/"
}

ARCHIVE_PATH=""

if [[ "$OS" == "macos" ]]; then
  APP_DIR="$STAGE_DIR/Camera Studio.app"
  mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
  cp "$BIN_SRC" "$APP_DIR/Contents/MacOS/camera-studio"
  chmod +x "$APP_DIR/Contents/MacOS/camera-studio"
  copy_common_docs "$APP_DIR/Contents/Resources"

  if [[ -f "$ROOT_DIR/assets/icons/camera-studio.icns" ]]; then
    cp "$ROOT_DIR/assets/icons/camera-studio.icns" "$APP_DIR/Contents/Resources/camera-studio.icns"
  fi

  if [[ -n "$FFMPEG_PATH" ]]; then
    cp "$FFMPEG_PATH" "$APP_DIR/Contents/Resources/ffmpeg"
    chmod +x "$APP_DIR/Contents/Resources/ffmpeg"
    echo "提示：已随包附带 FFmpeg。若构建启用了 libx264/libx265，分发时请遵守 GPL 许可义务（见 PLATFORM.md）。"
  fi

  cat >"$APP_DIR/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Camera Studio</string>
  <key>CFBundleDisplayName</key>
  <string>Camera Studio</string>
  <key>CFBundleIdentifier</key>
  <string>io.github.camera-studio</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleExecutable</key>
  <string>camera-studio</string>
  <key>CFBundleIconFile</key>
  <string>camera-studio.icns</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSCameraUsageDescription</key>
  <string>Camera Studio 需要访问摄像头以提供实时预览、抓拍和视频录制。</string>
</dict>
</plist>
PLIST

  if [[ "$NO_ARCHIVE" -eq 0 ]]; then
    if command -v ditto >/dev/null 2>&1; then
      ARCHIVE_PATH="$OUT_DIR/${PKG_NAME}.zip"
      rm -f "$ARCHIVE_PATH"
      ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ARCHIVE_PATH"
    else
      ARCHIVE_PATH="$OUT_DIR/${PKG_NAME}.tar.gz"
      rm -f "$ARCHIVE_PATH"
      tar -czf "$ARCHIVE_PATH" -C "$OUT_DIR" "$PKG_NAME"
    fi
  fi
else
  BIN_NAME="camera-studio"
  if [[ "$OS" == "windows" ]]; then
    BIN_NAME="camera-studio.exe"
  fi
  cp "$BIN_SRC" "$STAGE_DIR/$BIN_NAME"
  if [[ "$OS" != "windows" ]]; then
    chmod +x "$STAGE_DIR/$BIN_NAME"
  fi
  copy_common_docs "$STAGE_DIR"

  if [[ "$OS" == "linux" ]]; then
    if [[ -f "$ROOT_DIR/assets/camera-studio.desktop" ]]; then
      cp "$ROOT_DIR/assets/camera-studio.desktop" "$STAGE_DIR/camera-studio.desktop"
    fi
    if [[ -f "$ROOT_DIR/assets/icons/camera-studio.png" ]]; then
      cp "$ROOT_DIR/assets/icons/camera-studio.png" "$STAGE_DIR/camera-studio.png"
    fi
    for sz in 16 32 48 64 128 256 512; do
      icon_src="$ROOT_DIR/assets/icons/icon-${sz}.png"
      if [[ -f "$icon_src" ]]; then
        icon_dest="$STAGE_DIR/icons/hicolor/${sz}x${sz}/apps"
        mkdir -p "$icon_dest"
        cp "$icon_src" "$icon_dest/camera-studio.png"
      fi
    done
  elif [[ "$OS" == "windows" ]]; then
    if [[ -f "$ROOT_DIR/assets/icons/camera-studio.ico" ]]; then
      cp "$ROOT_DIR/assets/icons/camera-studio.ico" "$STAGE_DIR/camera-studio.ico"
    fi
  fi

  if [[ -n "$FFMPEG_PATH" ]]; then
    FFMPEG_NAME="ffmpeg"
    if [[ "$OS" == "windows" ]]; then
      FFMPEG_NAME="ffmpeg.exe"
    fi
    cp "$FFMPEG_PATH" "$STAGE_DIR/$FFMPEG_NAME"
    if [[ "$OS" != "windows" ]]; then
      chmod +x "$STAGE_DIR/$FFMPEG_NAME"
    fi
    echo "提示：已随包附带 FFmpeg。若构建启用了 libx264/libx265，分发时请遵守 GPL 许可义务（见 PLATFORM.md）。"
  fi

  if [[ "$NO_ARCHIVE" -eq 0 ]]; then
    ARCHIVE_PATH="$OUT_DIR/${PKG_NAME}.tar.gz"
    rm -f "$ARCHIVE_PATH"
    tar -czf "$ARCHIVE_PATH" -C "$OUT_DIR" "$PKG_NAME"
  fi
fi

echo "==> 构建完成"
echo "    产物目录: $STAGE_DIR"

if [[ -n "$ARCHIVE_PATH" && -f "$ARCHIVE_PATH" ]]; then
  SIZE="$(du -h "$ARCHIVE_PATH" | awk '{print $1}')"
  echo "    压缩包:   $ARCHIVE_PATH ($SIZE)"
  if command -v sha256sum >/dev/null 2>&1; then
    HASH="$(sha256sum "$ARCHIVE_PATH" | awk '{print $1}')"
    echo "    SHA256:   $HASH"
  elif command -v shasum >/dev/null 2>&1; then
    HASH="$(shasum -a 256 "$ARCHIVE_PATH" | awk '{print $1}')"
    echo "    SHA256:   $HASH"
  fi
fi
