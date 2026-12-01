# AudioNote 音频采集分析与 Rust 实现方案

## 样本与证据

本地样本为 `Audio Hijack.app` 4.6.1，bundle ID 为 `com.rogueamoeba.audiohijack`。包声明最低 macOS 14.4，主程序为 x86_64 / arm64 通用 Mach-O，本次检查 arm64。主程序 SHA-256 为 `4e6c3263975c870946103393029b138214f56c50c7cacefc382f458dcb9d00a7`。采集框架 `ACP.framework/Versions/A/ACP` SHA-256 为 `b363a9e51d20c4935cb7a83bc70c91d4f253816345c39764974c3d6cb417a6a2`。

REA 解析了应用包及 ACP 的 Mach-O 装载信息和导入表。macOS 工具链补充了具体的 ARM64 调用地址和 Info.plist 内容。以下地址为该样本映像地址。分析覆盖静态代码，实际授权、进程重启、设备切换时的音频表现及混音细节仍需实机录制验证。

| 问题 | 样本证据 |
|---|---|
| 应用音频如何取得 | `ACP` 导入 `CATapDescription`。两个 `ACPCATapNode._createTaps` block 在 `0x82788` 和 `0x82818` 调用 `AudioHardwareCreateProcessTap`。该类还配置 `exclusive`、进程列表、静音策略和私有属性。 |
| PCM 从哪里进入 | `ACPAudioAggregateContext._createAggregateDevice` 在 `0x6f548` 调用 `AudioHardwareCreateAggregateDevice`。`ACPAudioIOContext.initWithDeviceID:` 在 `0x66494` 注册 IO 回调，`startWithFrameCount:sampleRate:` 在 `0x66a14` 启动设备。 |
| 如何选麦克风 | 主程序包含 `AHKAudioDeviceInputNode(GraphEditor).deviceListMenuItems`。框架内 `AHKAudioDeviceInputNode.willStart` 读取设备 ID、检查授权和采样率。设备中心注册 Core Audio 属性监听。包声明了 `NSMicrophoneUsageDescription` 和 `NSAudioCaptureUsageDescription`。 |
| 录音怎样启动和停止 | `AudioHijackKit2` 的 `AHAuverseRecorder.start/stop` 分别在 `0x15ccc` / `0x15ce0` 调用 `auverse` 的 `aurec_start/stop`。 |

REA ACP 原始证据 ID 为 `ev_c8bb9bfd95174b7f8c6ee06d37541aa4337db6bddd4cf407412c8c90f8c7ee18`。HAL 函数和 `CATapDescription` 分别见导入页 `ev_0f205481c66b12a2a24d9f9bb78048bb5868c33a8e9aac60bc520734fe15abbd` 和 `ev_1524cea4208f0da3450efc861365937b76b56e4c680f98a331acd28ca182e119`。导入枚举的覆盖范围受工具链限制。地址支持 Process Tap、聚合设备和 IO 回调都进入了实际编译出的代码。具体选项与内部运行分支的对应关系仍有待动态验证。

Apple 公开示例展示了如何通过私有聚合设备读取 Process Tap PCM，并说明了 macOS 14.2 起的支持及系统音频授权提示。Rogue Amoeba 的版本记录确认了 14.4 起使用 ARK。[Apple 的 Core Audio taps 示例](https://developer.apple.com/documentation/CoreAudio/capturing-system-audio-with-core-audio-taps) · [Audio Hijack 版本记录](https://rogueamoeba.com/support/releasenotes/?showCategory=Audio+Hijack)

## AudioNote 的 Rust 实现

建议首版目标为 macOS 14.4+，采用 Rust 核心和单窗口界面。窗口提供独立的「Mac 声音」和「麦克风」选择器，每路显示电平，底部显示录音计时和开始、停止按钮。任一路可以关闭。

| 模块 | 实现 |
|---|---|
| Mac 声音 | 使用 `objc2-core-audio` 枚举 Core Audio 进程。指定应用时将该应用及可确认归属的音频子进程映射为音频进程对象，建立包含型 tap。全系统模式使用排除型 tap，排除 AudioNote 自己。播放策略用 `CATapUnmuted`，保留用户原来的播放。通过私有聚合设备和 IOProc 取得 PCM。 |
| 麦克风 | 建议用 `cpal` 打开选中的设备，同时用 AVFoundation 查询和请求麦克风授权。列表显示默认设备和具体设备，设备选择应保存持久 ID，经重新枚举取得当前设备对象。 |
| 同步与混音 | 保留每路采样时钟和帧位置，转换到统一时间轴及 48 kHz。录音回调只提交预分配缓冲与时间戳。后台线程进行重采样、长期时钟漂移校正、电平计算和混音。对队列溢出记录丢帧并反馈给用户。 |
| 文件 | 首版写一个立体声 WAV。系统声保持左右声道，单声道麦克风居中混入并留出混音余量。双路启用但其中一路启动失败时提示具体来源，允许用户回到选择器显式关闭该路。长录音应在标准 RIFF WAV 容量上限前分段或停止保存。 |
| 会话生命周期 | 授权按当前选中的来源发起。停止时先关闭输入和回调，再销毁 IOProc、聚合设备、tap，最后排空写入队列并关闭文件。中途启动失败也释放此前建立的资源。设备断开时结束并保留当前录音，在界面上说明断开的设备。 |

公开 Rust 接口和授权参考：[objc2-core-audio](https://docs.rs/objc2-core-audio/latest/objc2_core_audio/) · [CPAL 设备与输入流](https://docs.rs/cpal/latest/cpal/traits/trait.DeviceTrait.html) · [Apple 系统音频用途说明](https://developer.apple.com/documentation/bundleresources/information-property-list/nsaudiocaptureusagedescription)

本机已用 Rust 1.94.0 和 `objc2-core-audio` 0.3.2 编译并链接最小验证程序，覆盖 `CATapDescription`、创建与销毁 Process Tap、创建聚合设备及 `AudioDeviceStart`。Mach-O 的最低系统版本为 14.4，构建 SDK 为 27.2。此验证仅覆盖编译与链接，麦克风输入、授权弹窗、PCM 回调和录音文件仍待实机验证。

## 首轮实机验收

1. 同时用两个应用播放可区分的测试音。选择单个应用录制时仅出现该应用的测试音。切换全系统模式后应录到两者，扬声器输出仍可听见。
2. 分别选内置和 USB 麦克风各录一段，关闭 Mac 声音。逐个对当前麦克风输入测试信号，确认设备映射正确。
3. 同时录应用和麦克风，用重复同步标记检查 30 分钟录音首尾的偏移。测量最大偏移、丢帧数及峰值，确认写出的 WAV 能正常回放。
4. 分别拒绝系统音频和麦克风授权，确认提示对应来源。授权后重试，并在录制时拔掉 USB 麦克风，确认已录音频可播放，且下一次会话可以正常启动。
5. 用 Safari 或 Chromium 测试音频子进程及播放中重启场景。确认应用列表记录的是用户选择的 app 身份，并验证进程对象变化后的行为。
