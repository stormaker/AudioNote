# AudioNote 测试证据

## Sprint 01 本机验证

环境为 Apple Silicon，macOS 27.2.1（26B131），Rust 1.94.0，构建 SDK 27.2。为测试生成 503 Hz 和 1301 Hz 两种正弦音，用独立 `afplay` 进程同时播放。探针从 ad-hoc 签名包内启动，分别以准确 PID 录制三秒。

| 文件 | 格式与帧数 | 目标频率 | 另一测试频率相对目标 |
|---|---|---|---|
| [selected-503.wav](../../output/verification/selected-503.wav) | 48 kHz / 24-bit / 立体声，144,000 帧 | 503 Hz | 低 99.0 dB |
| [selected-1301.wav](../../output/verification/selected-1301.wav) | 48 kHz / 24-bit / 立体声，144,000 帧 | 1301 Hz | 低 97.4 dB |

频率振幅从各录音中间一秒的左声道计算。两个样本均取得有效的 host time 记录。CLI 拒绝不存在的 PID 和麦克风 ID，未生成目标文件。对既有 WAV 重复录入被拒绝，原文件校验值保持一致。设备列表在实机可查询。

- `cargo test --locked` 两项通过。L3 会话模型检查 4,096 条六步序列，有错误目标回退、错误停止的反例。会话模型当前尚未接入原生界面与跨进程调度。
- `cargo clippy --locked --all-targets -- -D warnings` 通过。L0 校验来源和格式路径，CLI 对台架采集失败有超时。L1 数据库及 L4 求解器在本轮没有适用项。
- [格式工具链矩阵](../../output/verification/format-matrix.csv) 40 组通过。包含 WAV 8、FLAC 8、AAC-LC/M4A 12、MP3 12。在本机用 PCM 夹具、Apple afconvert 和本机 FFmpeg 编码，独立检查编解码器、采样率、声道、适用的位深及码率并完整回读。AAC 表中码率是简单正弦样本的实际码率，规格列是编码目标。该矩阵来自编码器接入前的工具链试验。
- 全系统声音输入、内置与 USB 麦克风实录、全新权限状态首次弹窗、应用辅助进程归属、双路同步及最低目标 macOS 14.4 的实机覆盖尚待验证。本轮真实音频仅来自选中的合成信号进程。

## Rust 导出与实录验证

- [Rust 格式矩阵](../../output/verification/native-format-matrix.csv) 40/40 组通过。输入是 48 kHz 立体声合成 PCM。验证了 44.1 / 48 kHz、单声道等权降混、各格式可解码、位深、AAC-LC、MP3 目标固定码率。8 个 FLAC 输出的解码 PCM 与同规格 WAV 逐字节一致。AAC 记录的是目标码率，实际码率随输入及编码策略浮动。
- 实际选取一个播放 717 Hz 合成音的进程，分别录两秒并导出 [WAV](../../output/verification/native-capture.wav)、[M4A](../../output/verification/native-capture.m4a)、[MP3](../../output/verification/native-capture.mp3)、[FLAC](../../output/verification/native-capture.flac)。独立解码确认了目标频率和各规格的采样率。样本的 AAC 解码时长为 2.004 秒，其余为 2.000 秒。[实录数据](../../output/verification/native-capture-export.csv)
- `cargo test --locked` 最新五项测试通过，覆盖参数拒绝、降混量化、同名保护、奇数采样帧 WAV 填充和截断源文件。格式检查和 Clippy 已通过。
- 录音启动后在目标位置创建同名文件，分别触发 WAV 和 M4A 保存冲突。两次均保留原有目标内容，并返回可解码的 2 秒 24-bit PCM 恢复路径。
- 此轮验证覆盖本机包内探针。原生界面接入、双路混音、长录音流式编码和最低目标 macOS 仍需验证。

## 全系统、麦克风及双路验证

Apple Silicon / macOS 27.2.1。全系统独立试验从无活动 Core Audio 输出开始，以两个 afplay 进程播放 503 Hz 与 1301 Hz，在录制期间检查其他输出进程。保存的 [全系统合成测试 WAV](../../output/verification/system-two-tones.wav) 为 48 kHz / 24-bit / 立体声，两频率振幅分别为 0.027444、0.027436。

麦克风权限查询从尚未决定进入已授权，使用 AVFoundation 独立请求。请求命令不打开输入流。后续在包内探针选择内置麦克风的准确设备 ID，做三种 2 秒采集，记录在[双路硬件验证数据](../../output/verification/dual-hardware.csv)。

| 采集 | 实际成品 | 503 Hz 振幅 | 1301 Hz 振幅 |
|---|---|---:|---:|
| 内置麦克风 | 48 kHz 单声道 PCM WAV | 0.002121 | 0.002296 |
| 指定进程 + 内置麦克风 | 48 kHz 立体声 PCM WAV | 0.017165 | 0.001339 |
| 全系统 + 内置麦克风 | 48 kHz 单声道 AAC-LC / M4A（混音导出） | 0.017105 | 0.031622 |

指定进程只播放 503 Hz，1301 Hz 由另一个播放器输出且在该试验经内置麦克风进入混音。双路开始时两输入首帧时间戳相差 20.501 ms（指定进程）和 19.380 ms（全系统）。这些数值为对齐前的起点差。麦克风拟合速率为约 48000.696 Hz，Mac 声音拟合速率约 48000.000 Hz。含麦克风的文件仅保存在自动清理的临时目录。

`cargo test --locked` 最新九项通过。四项混音测试覆盖合成数据上的 30 分钟时钟拟合、不同采样率的同一标记对齐、时间跳变或覆盖不足拒绝、抗混叠。30 分钟是合成时钟验证，实机完成 2 秒录音验证。原生首次权限界面、USB 麦克风、长时间流式录音和 30 分钟实机端到端验收尚待执行。

## 桌面版 0.3.0

- macOS 27.2.1 Apple Silicon 上确认原生窗口控件融入深色标题区，录音页不再显示大标题。录音计时为 00:00:00 时，Mac 声音预览实测峰值为 −34.8 dBFS。历史记录的「打开位置」已实际在 Finder 中选中录音文件。新增的保存结果「打开目录」已接入 Finder，尚未在此次 GUI 会话中逐次复点验证。
- 使用与桌面版相同的持续采集链路，以命令行按回车手动停止。单独采集播放 773 Hz 合成音的进程，63 秒时仍在运行，导出 WAV 实测 66.016 秒，48 kHz / 24-bit / 立体声。独立解码确认第 1 秒和第 64 秒均含目标信号。
- 15 项 Rust 测试通过，覆盖 CAF 持续写入、滚动混音、四格式导出与历史记录。另用合成 CAF 验证了超过 4 GiB 时导出 RF64，产生 4,294,971,580 字节的 WAV。实际采集 30 分钟、USB 麦克风及最低 macOS 版本仍待验证。
