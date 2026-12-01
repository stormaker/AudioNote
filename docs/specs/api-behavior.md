# Rust 本地接口行为

| 命令 | 守卫和结果 |
|---|---|
| list_sources | 返回可解析的逻辑应用和拥有输入通道的设备。区分不可用和安静 |
| start(selection, folder, export_profile) | 校验空选择、路径、编码器能力、规格和忙状态，分配唯一 SessionId，异步进入 Preparing |
| cancel_or_stop(session_id) | Preparing 时取消，Recording 时发起一次最终保存，旧 ID 和重复请求不产生额外副作用 |
| snapshot / subscribe | 暴露 SessionId、状态、实际来源、时长、电平、掉帧与最终结果 |
| reveal_file(artifact) | 成功或有效中断文件可在 Finder 显示。只对本会话正式产物开放 |

错误携带会话 ID、阶段、来源、稳定错误码和恢复动作。区分 PermissionDenied、SourceUnavailable、Busy、UnsupportedFormat、EncoderUnavailable、EncodingFailed、BufferOverrun、DiskFull 和 FinalizeFailed。授权拒绝仅在系统结果可识别时使用该码，音量为零仍属于正常采集。
