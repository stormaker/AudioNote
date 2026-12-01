# AudioNote 开发总览

| 阶段 | 当前状态 | 入口 |
|---|---|---|
| 项目启动 | 已建立文档目录和项目约定 | [项目约定](../CLAUDE.md) |
| Phase 1 功能与流程 | 规划基线已记录，文档检查通过 | [业务范围与流程](phase1.md) |
| Phase 2 Rust 架构 | 架构基线已记录，文档检查通过，采集可行性由 Sprint 01 验证 | [架构与验证](phase2.md) |
| Phase 3 迭代 | Sprint 03 已生成 0.3.0（构建 4）安装镜像，同版本应用已安装到本机 | [桌面应用进展](sprints/sprint-03.md) |

录音默认保存 WAV，支持 M4A（AAC-LC）、MP3、FLAC 及可选规格。[格式与预设](../specs/export-formats.md)

桌面窗口已接入来源选择、实时电平、权限引导、持续录音和历史记录。已在 Apple Silicon 验证暗色窗口、录音前的系统音频电平和 Finder 文件定位。USB 麦克风和 30 分钟实录仍待验证。[验证证据](../reports/test-report.md)

DMG 已验证可在开发机挂载。Developer ID 签名、公证、跨机器安装和 macOS 14.4 实机验证仍待完成。[打包与安装记录](../reports/deploy-report.md)
