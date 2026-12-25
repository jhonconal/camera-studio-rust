@echo off
setlocal enabledelayedexpansion
chcp 65001 >nul

for %%I in ("%~dp0..") do set "ROOT_DIR=%%~fI"

set "TARGET="
set "FFMPEG_PATH=%FFMPEG_BIN%"
set "OUT_DIR=%ROOT_DIR%\dist"
set "NO_ARCHIVE=0"

:parse_args
if "%~1"=="" goto after_args
if /I "%~1"=="--target" goto arg_target
if /I "%~1"=="--ffmpeg" goto arg_ffmpeg
if /I "%~1"=="--out-dir" goto arg_outdir
if /I "%~1"=="--no-archive" goto arg_noarchive
if /I "%~1"=="-h" goto show_help
if /I "%~1"=="--help" goto show_help
if "%~1"=="/?" goto show_help
echo 错误：未知参数: %~1 1>&2
goto show_help_err

:arg_target
if "%~2"=="" goto missing_value
set "TARGET=%~2"
shift
shift
goto parse_args

:arg_ffmpeg
if "%~2"=="" goto missing_value
set "FFMPEG_PATH=%~2"
shift
shift
goto parse_args

:arg_outdir
if "%~2"=="" goto missing_value
set "OUT_DIR=%~2"
shift
shift
goto parse_args

:arg_noarchive
set "NO_ARCHIVE=1"
shift
goto parse_args

:missing_value
echo 错误：参数 %~1 缺少取值 1>&2
exit /b 1

:show_help
echo Camera Studio 发布构建脚本 ^(Windows^)
echo.
echo 用法:
echo   scripts\build-release.bat [选项]
echo.
echo 选项:
echo   --target ^<TRIPLE^>   指定 Cargo 目标三元组 ^(例如 x86_64-pc-windows-msvc^)
echo   --ffmpeg ^<PATH^>     附带打包指定路径的 ffmpeg.exe（也可通过 FFMPEG_BIN 环境变量指定）
echo   --out-dir ^<DIR^>     指定输出目录（默认: .\dist）
echo   --no-archive        仅生成目录产物，不打包 .zip
echo   -h, --help          显示本帮助信息
exit /b 0

:show_help_err
echo 运行 scripts\build-release.bat --help 查看用法。 1>&2
exit /b 1

:after_args
rem 解析工作区版本号
set "VERSION="
set "IN_WS_PKG=0"
for /f "usebackq tokens=1,2 delims== " %%A in ("%ROOT_DIR%\Cargo.toml") do (
    set "LINE_KEY=%%A"
    if "!LINE_KEY!"=="[workspace.package]" (
        set "IN_WS_PKG=1"
    ) else (
        if "!LINE_KEY:~0,1!"=="[" set "IN_WS_PKG=0"
    )
    if "!IN_WS_PKG!"=="1" if "!LINE_KEY!"=="version" if "!VERSION!"=="" (
        set "RAW_VER=%%B"
        set "VERSION=!RAW_VER:"=!"
    )
)
if "!VERSION!"=="" set "VERSION=0.1.0"

rem 推断架构
set "ARCH=x86_64"
if defined TARGET (
    echo !TARGET! | findstr /i "aarch64 arm64" >nul && set "ARCH=aarch64"
    echo !TARGET! | findstr /i "i686" >nul && set "ARCH=x86"
) else (
    if /I "%PROCESSOR_ARCHITECTURE%"=="ARM64" set "ARCH=aarch64"
    if /I "%PROCESSOR_ARCHITECTURE%"=="x86" set "ARCH=x86"
)

if defined FFMPEG_PATH (
    if not exist "!FFMPEG_PATH!" (
        echo 错误：指定的 FFmpeg 文件不存在: !FFMPEG_PATH! 1>&2
        exit /b 1
    )
)

echo ==^> 构建 Camera Studio v!VERSION! ^(windows-!ARCH!^)
pushd "%ROOT_DIR%" || exit /b 1

if defined TARGET (
    cargo build --release -p camera-studio --target "!TARGET!"
    set "BUILD_ERR=!ERRORLEVEL!"
    set "BIN_SRC=%ROOT_DIR%\target\!TARGET!\release\camera-studio.exe"
) else (
    cargo build --release -p camera-studio
    set "BUILD_ERR=!ERRORLEVEL!"
    set "BIN_SRC=%ROOT_DIR%\target\release\camera-studio.exe"
)
popd

if not "!BUILD_ERR!"=="0" (
    echo 错误：cargo build 失败，退出码 !BUILD_ERR! 1>&2
    exit /b !BUILD_ERR!
)

if not exist "!BIN_SRC!" (
    echo 错误：未找到构建产物: !BIN_SRC! 1>&2
    exit /b 1
)

set "PKG_NAME=camera-studio-!VERSION!-windows-!ARCH!"
set "STAGE_DIR=!OUT_DIR!\!PKG_NAME!"

if exist "!STAGE_DIR!" rmdir /s /q "!STAGE_DIR!"
mkdir "!STAGE_DIR!" || exit /b 1

copy /Y "!BIN_SRC!" "!STAGE_DIR!\camera-studio.exe" >nul || exit /b 1
copy /Y "%ROOT_DIR%\LICENSE" "!STAGE_DIR!\LICENSE" >nul || exit /b 1
copy /Y "%ROOT_DIR%\README.md" "!STAGE_DIR!\README.md" >nul || exit /b 1
copy /Y "%ROOT_DIR%\docs\PLATFORM.md" "!STAGE_DIR!\PLATFORM.md" >nul || exit /b 1
copy /Y "%ROOT_DIR%\assets\fonts\OFL.txt" "!STAGE_DIR!\OFL.txt" >nul || exit /b 1
if exist "%ROOT_DIR%\assets\icons\camera-studio.ico" (
    copy /Y "%ROOT_DIR%\assets\icons\camera-studio.ico" "!STAGE_DIR!\camera-studio.ico" >nul || exit /b 1
)

if defined FFMPEG_PATH (
    copy /Y "!FFMPEG_PATH!" "!STAGE_DIR!\ffmpeg.exe" >nul || exit /b 1
    echo 提示：已随包附带 ffmpeg.exe。若构建启用了 libx264/libx265，分发时请遵守 GPL 许可义务（见 PLATFORM.md）。
)

set "ARCHIVE_PATH="
if "!NO_ARCHIVE!"=="0" (
    set "ARCHIVE_PATH=!OUT_DIR!\!PKG_NAME!.zip"
    if exist "!ARCHIVE_PATH!" del /f /q "!ARCHIVE_PATH!"
    set "PS_SRC=!STAGE_DIR:'=''!"
    set "PS_DST=!ARCHIVE_PATH:'=''!"
    powershell -NoProfile -Command "Compress-Archive -Path '!PS_SRC!' -DestinationPath '!PS_DST!' -Force"
    if errorlevel 1 (
        echo 错误：打包 zip 失败 1>&2
        exit /b 1
    )
)

echo ==^> 构建完成
echo     产物目录: !STAGE_DIR!
if defined ARCHIVE_PATH (
    if exist "!ARCHIVE_PATH!" (
        echo     压缩包:   !ARCHIVE_PATH!
        for /f "skip=1 tokens=*" %%H in ('certutil -hashfile "!ARCHIVE_PATH!" SHA256 2^>nul') do (
            if not defined HASH_PRINTED (
                echo %%H | findstr /i "CertUtil" >nul || (
                    echo     SHA256:   %%H
                    set "HASH_PRINTED=1"
                )
            )
        )
    )
)

exit /b 0
