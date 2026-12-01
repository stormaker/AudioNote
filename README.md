# AudioNote

AudioNote 是用 Rust 开发的 macOS 录音应用，可录制全系统、指定应用、麦克风，也可将 Mac 声音与麦克风混录。

## 安装

当前版本为 **0.3.0（构建 4）**。[安装镜像](target/AudioNote-0.3.0-4-arm64.dmg)适用于 Apple Silicon Mac，声明最低系统版本为 macOS 14.4。本机验证环境为 macOS 27.2.1。

1. 双击 DMG，将 `AudioNote.app` 拖入窗口中的 `Applications`。
2. 从 Finder 的「应用程序」启动 AudioNote，按引导授权系统音频或麦克风。

镜像内的应用使用 ad-hoc 签名。经下载或传输后，Gatekeeper 可能拦截首次启动。Developer ID 签名、公证和跨机器安装验证仍待完成。

## 开始录音

1. 在「Mac 声音」选择全系统或指定应用，在「麦克风」选择输入设备。按需关闭其中一路。已授权的声源在录音前即可预览实时峰值，预览数据留在内存中。
2. 在「保存设置」选择 WAV、M4A（AAC-LC）、MP3 或 FLAC，并设置规格和目录。默认保存到 `~/Music/AudioNote`，格式为 WAV（48 kHz、24-bit、立体声）。支持 44.1 / 48 kHz、单声道或立体声，具体规格见[导出格式](docs/specs/export-formats.md)。
3. 点击「开始录音」，结束后点击「停止并保存」。录制持续到手动停止或遇到采集、存储故障。停止后封装成品，临时音频与成品会短暂共存。
4. 在保存结果点击「打开目录」。也可在「历史记录」找到录音，点击「打开位置」在 Finder 定位文件。

界面可通过 [HTML 原型](mockup/index.html)预览，品牌图标源文件为 [AudioNote.svg](mockup/AudioNote.svg)。

## 从源码构建

编译需要 Rust 和 Apple 命令行工具。

```bash
bash bundle/build-app.sh
open target/AudioNote.app
bash bundle/build-dmg.sh
```

应用包和安装镜像均输出到 `target/`。应用构建脚本会从 SVG 源文件生成 macOS 图标。

正式分发时，使用 Developer ID Application 证书启用 Hardened Runtime 并签名应用，生成并签名 DMG，再用 `xcrun notarytool` 提交公证、用 `xcrun stapler` 附上公证票据。[Apple 的 Mac 软件打包说明](https://developer.apple.com/documentation/xcode/packaging-mac-software-for-distribution)

## 命令行诊断

```bash
probe="$PWD/target/AudioNote.app/Contents/MacOS/audionote"
"$probe" list-apps
"$probe" list-mics
"$probe" mic-status
```

`list-apps` 列出已连接 Core Audio 的进程 PID。目标应用未出现时，先让它播放音频，再刷新列表。当前探针使用准确的单个 PID 选取音源。根据意图选择下面一条录制命令。

```bash
app_pid=12345
mic_id='从 list-mics 复制设备 ID'
"$probe" record-app "$app_pid" 3 "$PWD/selected-app.wav"
"$probe" record-system 3 "$PWD/system.wav"
"$probe" record-mic default 3 "$PWD/microphone.wav"
"$probe" record-mic "$mic_id" 3 "$PWD/selected-mic.wav"
"$probe" record-mix system default 3 "$PWD/system-and-mic.wav"
"$probe" record-mix "$app_pid" default 3 "$PWD/application-and-mic.m4a"
```

将 `app_pid` 和 `mic_id` 替换为枚举结果。数字时长参数支持 1–60 秒的定长诊断。用 `until-stop` 替代秒数可测试桌面版使用的持续录音链路，按回车停止并保存。省略选项并保存为 WAV 时，位深默认 24-bit。已有文件受到覆盖保护。双路按主机时钟对齐。可运行 `"$probe" request-mic` 单独请求麦克风权限。

### 导出参数

按扩展名选择 WAV、M4A（AAC-LC）、MP3 或 FLAC。显式规格支持 44.1 / 48 kHz、单声道或立体声。WAV 和 FLAC 用 `--bits`，M4A 和 MP3 用 `--kbps`。

```bash
"$probe" export-wav ./selected-app.wav ./voice.m4a --rate 48000 --channels 1 --kbps 96
"$probe" export-wav ./selected-app.wav ./archive.flac --rate 48000 --channels 2 --bits 24
"$probe" record-app "$app_pid" 3 ./share.mp3 --rate 44100 --channels 2 --kbps 192
```

需要复验格式矩阵时，以 FFmpeg 和 FFprobe 作为独立工具运行以下命令。探针运行本身使用 macOS 自带音频组件和包内静态链接的编码库。

```bash
python3 test/verify-export.py "$probe"
```

## 开发状态

本机已安装构建 4，并验证 DMG 可挂载、应用签名和图标完整。持续录音链路的实录验证达到 66.016 秒，四种格式均已通过本机导出验证。跨机器安装、最低系统版本、USB 麦克风和 30 分钟实录仍待验证。

- [开发总览](docs/dashboard/index.md)
- [录音与导出测试](docs/reports/test-report.md)
- [本地安装与打包记录](docs/reports/deploy-report.md)
