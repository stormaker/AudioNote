# Audio Hijack 4.6.1 界面逆向初查

样本是项目目录内的 Audio Hijack 4.6.1，检查 ARM64 主程序。REA 解码了本地包内可识别的 Interface Builder 归档，证据 ID 为 `ev_1a2e5001d8b9c70a3a5066332b3c6220dfec4eeafb39f26906288f416b230d65`。结合主程序符号、ARM64 反汇编、会话模板和用户提供的截图，得到以下线索。

| dio-hijack-ui-analysis区域 | 静态证据                                                                                                                                                           | 结论与边界                                                        |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| 会话窗口                     | 归档包括 `AH4Preferences.nib` 和 `MainMenu.nib`。主程序 `AH4SessionWindowController.setupNewWindow` 在 `0x10000d55c` 调用 `initWithGraph:graphView:`，窗口控制器另有 `libraryView` | 会话工作区至少有通过代码组装的图编辑部分。归档仅覆盖可识别的资源，布局约束、像素和运行态可见性仍需观察          |
| 节点与连线                    | `template_sessions/Podcast [Remote].plist` 存放 `geBlocks`。块含类型、网格坐标和节点 UUID，通过 `geBlockOutputUUIDs` 表示下游节点                                                      | 图是数据结构。实例包含应用输入、设备输入、电平、录音器和输出设备。此模板是包内的远程播客样本，与截图中的具体会话各自独立 |
| 节点设置                     | 模板应用输入、设备输入和录音器带 `geUIState.popoverState`。主程序 `GEGraphController` 有 `reopenPopovers:` 和 `destroyPopoversForBlockViews:`                                        | 节点设置有独立弹出面板及对应状态，仍需实机确认触发方式、焦点和锁定行为                          |
| 录音格式                     | `H4RecorderBlockFace` 有格式、采样率、位深、码率模式、声道、目录绑定。 `GEAudioRecorderNode` 有 `formatTypeMenuItems` 和 `formatOptionsExpanded`                                         | 显示和编辑能力归属录音器节点，可进一步核实何时显示高级项                                 |
| 会话侧栏和运行状态                | `AH4SessionFaceModel` 有 `showSidebarTab:`、`showRecordingsTab:`、`showScheduleTab:` 和 `toggleRunning:`                                                           | 侧栏切换和运行控制属于会话层，具体录制中行为尚未实测                                   |

AudioNote 现有原型已经把录音工作区与格式配置分开。后续可评估增加明确的汇流节点，并让该节点与右上角入口打开同一「保存设置」。这样可借鉴 Audio Hijack 的节点配置方式，同时保留 AudioNote 已确定的单窗口操作流程。
