<p align="center">
  <img src="mockup/AudioNote.svg" width="112" alt="AudioNote 图标">
</p>

<h1 align="center">AudioNote</h1>

<p align="center">用 Rust 开发的 macOS 录音应用，可录制全系统声音、指定应用、麦克风，或将 Mac 声音与麦克风混录。</p>

<p align="center">
  <a href="https://github.com/stormaker/AudioNote/releases/latest"><strong>下载最新版</strong></a>
  · Apple Silicon · macOS 14.4 及以上
</p>

![AudioNote 录音工作台界面原型](output/playwright/AudioNote-录音工作台.png)

<p align="center"><sub>图为 HTML 界面原型，波形为示意数据，实际应用界面可能略有差异。</sub></p>

## 功能

- **选择声源**：录制全系统声音，或只录一个应用。
- **双路混录**：Mac 声音与麦克风按主机时钟对齐后混为一个文件。
- **录前预览**：授权后可在录音前查看实时峰值，预览数据只留在内存中。
- **四种格式**：WAV、FLAC、M4A（AAC-LC）、MP3，支持 44.1 / 48 kHz、单声道或立体声。
- **历史记录**：查看以往录音，并在 Finder 中定位文件。
- **本地保存**：录音写入你选择的目录，已有文件不会被覆盖。

## 安装

1. 从 [Releases](https://github.com/stormaker/AudioNote/releases/latest) 下载 `.dmg` 文件。
2. 打开 DMG，将 `AudioNote.app` 拖入 `Applications`。
3. 从「应用程序」启动 AudioNote，按提示授权系统音频或麦克风。

### 首次启动被拦截

安装包使用 ad-hoc 签名，未经 Apple 公证，macOS 通常会拦截首次启动。确认文件来自本仓库的 Releases 后：

1. 尝试打开一次 AudioNote，然后关闭提示。
2. 打开「系统设置 → 隐私与安全性」，在「安全性」部分点击「仍要打开」。

也可以[从源码构建](#从源码构建)。

## 使用

1. 在「Mac 声音」选择全系统或指定应用，在「麦克风」选择输入设备。不需要的一路可以关闭。
2. 在「保存设置」选择格式、规格和目录。默认保存到 `~/Music/AudioNote`，格式为 WAV（48 kHz、24-bit、立体声）。
3. 点击「开始录音」，结束时点击「停止并保存」。
4. 在保存结果中点击「打开目录」，或在「历史记录」中点击「打开位置」。

列表中没有目标应用时，先让它播放声音，再刷新列表。

| 格式 | 适合 | 位深或码率 |
|---|---|---|
| WAV | 后期剪辑 | 16 / 24-bit |
| FLAC | 无损归档 | 16 / 24-bit |
| M4A（AAC-LC） | 日常录音、分享 | 单声道 64 / 96 / 128 kbps，立体声 128 / 192 / 256 kbps |
| MP3 | 兼容常见播放器 | 单声道 96 / 128 / 192 kbps，立体声 128 / 192 / 320 kbps |

录音期间会持续写入临时音频，停止后再编码为成品，两者会短暂共存。48 kHz / 24-bit / 立体声 WAV 约占 1.04 GB/小时，长时间录音前请预留空间。详见[导出格式](docs/specs/export-formats.md)。

## 从源码构建

需要 Apple Silicon Mac、Rust（已用 1.94.0 验证）和 Apple 命令行工具（`xcode-select --install`）。

```bash
git clone https://github.com/stormaker/AudioNote.git
cd AudioNote
bash bundle/build-app.sh   # 生成 target/AudioNote.app
open target/AudioNote.app
bash bundle/build-dmg.sh   # 可选，生成 target/AudioNote-*.dmg
```

运行测试：

```bash
cargo test --locked
# 用 FFmpeg 和 FFprobe 独立核对全部 40 种导出规格
python3 test/verify-export.py target/AudioNote.app/Contents/MacOS/audionote
```

FFmpeg 只用于测试，应用运行时不需要。

## 命令行

应用内的可执行文件也可用于诊断和定长录音：

```bash
audionote="/Applications/AudioNote.app/Contents/MacOS/audionote"

"$audionote" list-apps      # 列出可录制的进程及 PID
"$audionote" list-mics      # 列出麦克风及设备 ID
"$audionote" mic-status     # 查看麦克风权限
"$audionote" request-mic    # 请求麦克风权限
```

将 `12345` 换成 `list-apps` 列出的 PID，`default` 可换成麦克风设备 ID：

```bash
"$audionote" record-system 3 ./system.wav
"$audionote" record-app 12345 3 ./app.mp3 --rate 44100 --channels 2 --kbps 192
"$audionote" record-mic default 3 ./mic.wav
"$audionote" record-mix system default 3 ./mix.wav
"$audionote" export-wav ./system.wav ./voice.m4a --rate 48000 --channels 1 --kbps 96
```

时长可填 1–60 秒，或填 `until-stop` 持续录音，按回车停止并保存。WAV 和 FLAC 用 `--bits` 指定位深，M4A 和 MP3 用 `--kbps` 指定码率。

## 当前限制

- 只提供 Apple Silicon 安装包，未做 Developer ID 签名和公证。
- 实机验证仅在 macOS 27.2.1 上完成，14.4 是声明的最低版本，尚未实测。
- 最长实录验证约 66 秒，30 分钟以上录音和 USB 麦克风尚未实测。重要录音前请先试录。

## 开发文档

- [开发总览](docs/dashboard/index.md)
- [架构](docs/specs/architecture.md)
- [录音与导出测试](docs/reports/test-report.md)
- [打包记录](docs/reports/deploy-report.md)

## 第三方组件

MP3 编码使用 [LAME](https://lame.sourceforge.io/)，通过 [mp3lame-encoder](https://crates.io/crates/mp3lame-encoder)（LGPL-3.0）静态链接。桌面窗口基于 [tao](https://github.com/tauri-apps/tao) 和 [wry](https://github.com/tauri-apps/wry)。完整依赖及版本见 [Cargo.lock](Cargo.lock)。

## 许可证

AudioNote 的源代码以 [MIT 许可证](LICENSE)发布。第三方组件遵循各自的许可证，全文随应用附带，位于 `AudioNote.app/Contents/Resources/` 的 `THIRD-PARTY-LICENSES.txt` 和 `RUST-LICENSES.html`。
