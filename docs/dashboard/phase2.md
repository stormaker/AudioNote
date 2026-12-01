# Phase 2 Rust 架构

应用由单窗口、会话控制器、两类音频输入、音频处理线程和文件写入器组成。系统音频采用 Core Audio Process Tap，CPAL 麦克风适配器取决于实机时间戳和设备身份验证。

- [Rust 架构](../specs/architecture.md)
- [录音格式与规格](../specs/export-formats.md)
- [技术决策](../specs/tech-stack-decision.md)
- [命令与错误契约](../specs/api-behavior.md)
- [本地数据与文件模型](../specs/er-model.md)
- [界面流与状态](../specs/ux-flow.md)及[高保真原型](../specs/ui-mockup.md)
- [不变量映射与验证计划](../specs/verification-plan.md)
