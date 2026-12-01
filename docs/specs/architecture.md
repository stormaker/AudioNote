# Rust 音频架构

```mermaid
flowchart LR
  UI[AppKit 窗口] --> S[会话控制器]
  S --> T[Core Audio Process Tap]
  S --> M[CPAL 或 AUHAL 输入]
  T --> Q[各来源预分配队列]
  M --> Q
  Q --> A[时间对齐与重采样]
  A --> X[电平与混音]
  X --> W[格式适配与文件发布]
```

会话控制器串行处理命令、授权和设备事件。Core Audio 句柄由不可复制的所有权类型管理，保存线程持有写入器。实时回调只复制采样帧和记录有效采集时间戳，避免磁盘 I/O、动态分配以及等待锁。停止后等待回调退出，再排空队列。IOProc、聚合设备和 tap 按依赖逆序释放。

时间轴使用转换到主机时钟的采集时间加来源帧位置，含时间戳有效位、采样率、序号和格式信息。结合帧推进与时间戳估计初始偏移及长期速率差。后台线程做连续重采样和采样对齐。静音属于有效帧。短缺帧在确定时间位置后显式补零并计数，连续异常触发中断。双路混合时保留系统左右声道，麦克风居中并预留峰值余量。

导出层接受经过校验的 ExportProfile。WAV、AAC-LC、MP3、FLAC 编码适配器共用暂存、封装、失败回收和排他发布契约。UI 以适配器通过验证的能力显示选项。编码及恢复均在后台进行。见[录音规格](export-formats.md)。

单应用模式以逻辑应用身份解析 AudioObjectID，应用进程及已确认的辅助进程形成包含集合。找不到匹配或选中的进程集合变化时，首版提示重选或结束当前会话。全系统模式排除 AudioNote，并保留原播放。

参考：[Apple Process Tap](https://developer.apple.com/documentation/CoreAudio/capturing-system-audio-with-core-audio-taps) · [Apple AudioTimeStamp](https://developer.apple.com/documentation/CoreAudioTypes/AudioTimeStamp) · [CPAL 采集时间](https://docs.rs/cpal/latest/cpal/struct.InputStreamTimestamp.html)
