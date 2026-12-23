# 本地打包与交付证据

`bundle/build-app.sh` 已生成 `target/AudioNote Capture Probe.app`。包内 ARM64 Mach-O 声明最低 macOS 14.4，使用 SDK 27.2 构建。Info.plist 配置稳定 bundle ID `local.audionote.capture-probe`，包含系统音频与麦克风用途说明。

- 构建版本 0.1.0，bundle version 1
- ad-hoc 签名，`codesign --verify --strict` 已通过
- 已实录构建的可执行文件 SHA-256 为 `5295e3bb50e627c86ad218510c1ceb78b7fc4168d4593a01fd8c4032ad83ea9c`

该开发包通过包内命令运行。签名归属、系统首次权限交互和正式分发尚待验收。运行方式及样本见[项目说明](../../README.md)。

## 四格式导出构建

已重新构建并严格验证同一 ad-hoc 签名包。四格式实录验证的包内可执行文件 SHA-256 为 `27edf1c4c61a203cc7929cef1f804145fea59cb34c8c2b326b68d3d786ee3c70`。AAC 与重采样使用 macOS 自带工具，LAME 和 Rust FLAC 随探针编译。FFmpeg 与 FFprobe 用于独立验证。该产物为本地探针，正式分发验收留在后续发布阶段。

## 双路混音构建

macOS 27.2.1 上的内置麦克风和双路试验使用 ad-hoc 签名的 ARM64 包。签名严格校验通过。包内可执行文件 SHA-256 为 `5ccf59884d7e3c90102bfde03858de9689f47539da28ef0cb3debf106460fd61`。

## 桌面构建 0.3.0

`bundle/build-app.sh` 生成 [AudioNote.app](../../target/AudioNote.app)。标识为 `local.audionote.desktop`，构建号 3。ad-hoc 签名通过 `codesign --verify --strict`。可执行文件 SHA-256 为 `78475e52bc2254729c4a9b69d57791cc962e11d1fa8f773da095159fde41982a`。本地窗口和录音验证见[测试报告](test-report.md)。

## 0.3.0 构建 4 的本机安装与 DMG

- 构建 4 含新版 SVG 派生的 macOS 图标，已安装至 `/Applications/AudioNote.app`。本机已校验应用的 ad-hoc 签名、版本与图标。
- `bundle/build-dmg.sh` 生成 [AudioNote-0.3.0-4-arm64.dmg](../../target/AudioNote-0.3.0-4-arm64.dmg)。本机验证了镜像校验、只读挂载、`Applications` 快捷入口，以及挂载后应用的签名。镜像 SHA-256 为 `9d41d6f7f0a00b84f6a4c27e6c7fbdac831911d089613400cd18d2427375e8eb`。
- 可执行文件为 Apple Silicon arm64，最低系统版本声明为 macOS 14.4。Developer ID 签名、公证及另一台 Mac 的实际安装和录音仍待验证。

## 0.3.0 构建 5 的公开发布

- 修复命令行定长录音和 `export-wav` 的 MP3 编码。原实现每个编码块丢失一个样本，立体声导出因此失败。桌面版使用独立的流式导出，不受影响。已增加回归测试。
- 16 项 Rust 测试和 Clippy 通过。从只读挂载的 DMG 内运行可执行文件，40/40 组导出规格通过，应用签名校验与启动检查通过。本轮未重新进行实机录音。
- 产物为 [AudioNote-0.3.0-5-arm64.dmg](https://github.com/stormaker/AudioNote/releases/tag/v0.3.0)，SHA-256 为 `1d28c6c542768c0503ac52735a4f48739703662f1bc3626d8dc56b85f1cf1acf`。ad-hoc 签名，未公证。

## 0.3.1 构建 6：附带许可证全文

- `bundle/licenses.py` 在打包时收集 106 个链接依赖的许可证，连同 AudioNote 的 MIT 许可证和 GPL-3.0 全文写入 `THIRD-PARTY-LICENSES.txt`。21 个未附许可证文件的依赖按其声明的 MIT 选项补全。Rust 标准库声明为 `RUST-LICENSES.html`。
- 16 项 Rust 测试和 Clippy 通过。从只读挂载的 DMG 内验证 40/40 组导出规格、应用签名与启动。本轮未重新进行实机录音。
- 产物为 [AudioNote-0.3.1-6-arm64.dmg](https://github.com/stormaker/AudioNote/releases/tag/v0.3.1)，SHA-256 为 `030a0b6de4cfb35159cbe86f99a8bedaebf02b7765fe88a587a42cb795319d81`。ad-hoc 签名，未公证。
