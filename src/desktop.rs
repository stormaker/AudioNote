mod history;

use crate::probe::{self, Control, Progress, Source, mic, tap};
use audionote::{SessionGate, export::ExportProfile};
use history::{Recording, State};
use objc2_app_kit::NSRunningApplication;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
use tao::{
    dpi::{LogicalPosition, LogicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::macos::WindowBuilderExtMacOS,
    window::{Theme, WindowBuilder},
};
use wry::{WebView, WebViewBuilder};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const HTML: &str = include_str!("../mockup/index.html");
const ICON: &str = include_str!("../mockup/AudioNote.svg");

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Request {
    Ready,
    Refresh,
    BeginWindowDrag,
    Preview {
        mac: String,
        mic: String,
    },
    GuideSeen,
    Permission {
        source: Permission,
    },
    Start {
        mac: String,
        mic: String,
        format: String,
        rate: u32,
        channels: u16,
        quality: u16,
        folder: String,
    },
    Stop,
    Reveal {
        id: String,
    },
    OpenDirectory {
        id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Permission {
    Mac,
    Mic,
}

enum DesktopEvent {
    Request(Request),
    Progress(u64, Progress),
    Finished(u64, std::result::Result<Recording, String>),
    PermissionFinished { system: bool, error: Option<String> },
    PreviewMeters(u64, f32, f32),
    PreviewFinished(u64, Option<String>),
}

struct Active {
    id: u64,
    control: Arc<Control>,
    requested_system_audio: bool,
}

struct Preview {
    id: u64,
    stop: Arc<AtomicBool>,
}

fn send(webview: &WebView, event: Value) {
    // Serialize the whole object before passing it into our fixed local document.
    let code = format!("window.audioNoteReceive && window.audioNoteReceive({event})");
    if let Err(error) = webview.evaluate_script(&code) {
        eprintln!("AudioNote UI: {error}");
    }
}

fn report_error(webview: &WebView, error: impl std::fmt::Display) {
    send(webview, json!({"type":"error","message":error.to_string()}));
}

fn report_notice(webview: &WebView, message: impl std::fmt::Display) {
    send(
        webview,
        json!({"type":"notice","message":message.to_string()}),
    );
}

fn default_home() -> PathBuf {
    PathBuf::from(objc2_foundation::NSHomeDirectory().to_string())
}

fn inventory(webview: &WebView) -> Result<()> {
    let mut macs = Vec::new();
    for item in tap::processes()? {
        if item.pid as u32 == std::process::id() {
            continue;
        }
        let name = NSRunningApplication::runningApplicationWithProcessIdentifier(item.pid)
            .and_then(|app| app.localizedName())
            .map(|name| name.to_string());
        if name.is_none() && !tap::is_playing(&item) {
            continue;
        }
        let label = name.unwrap_or_else(|| format!("音频进程 {}", item.pid));
        macs.push((format!("{}:{}", item.pid, item.object), label));
    }
    let devices = mic::devices()?;
    send(
        webview,
        json!({"type":"sources","macs":macs,"mics":devices,"micStatus":mic::permission_state()?}),
    );
    Ok(())
}

struct Selection {
    mac: Option<Option<i32>>,
    expected_app_object: Option<u32>,
    mic: Option<String>,
    label: String,
}

impl Selection {
    fn load(mac: &str, mic_id: &str) -> Result<Self> {
        let (mac, mac_label, expected_app_object) = match mac {
            "off" => (None, None, None),
            "system" => (Some(None), Some("全系统".to_owned()), None),
            key => {
                let (pid, object) = key.split_once(':').ok_or("无效的应用来源")?;
                let pid = pid.parse::<i32>()?;
                let object = object.parse::<u32>()?;
                if pid <= 0
                    || pid as u32 == std::process::id()
                    || !tap::processes()?
                        .iter()
                        .any(|entry| entry.pid == pid && entry.object == object)
                {
                    return Err("应用音频来源已变更，请重新选择".into());
                }
                let name = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                    .and_then(|app| app.localizedName())
                    .map(|name| name.to_string())
                    .unwrap_or_else(|| format!("音频进程 {pid}"));
                (Some(Some(pid)), Some(name), Some(object))
            }
        };
        let (mic, mic_label) = match mic_id {
            "off" => (None, None),
            "default" => (
                Some("default".to_owned()),
                Some("系统默认麦克风".to_owned()),
            ),
            id => {
                let (_, label) = mic::devices()?
                    .into_iter()
                    .find(|(candidate, _)| candidate == id)
                    .ok_or("麦克风已断开，请重新选择")?;
                (Some(id.to_owned()), Some(label))
            }
        };
        if mac.is_none() && mic.is_none() {
            return Err("请选择至少一个音源".into());
        }
        Ok(Self {
            mac,
            expected_app_object,
            mic,
            label: mac_label
                .into_iter()
                .chain(mic_label)
                .collect::<Vec<_>>()
                .join(" + "),
        })
    }

    fn source(&self) -> Source<'_> {
        match (self.mac, self.mic.as_deref()) {
            (Some(pid), Some(device)) => Source::Mix { pid, device },
            (Some(Some(pid)), None) => Source::App(pid),
            (Some(None), None) => Source::System,
            (None, Some(device)) => Source::Mic(device),
            (None, None) => unreachable!("validated source selection"),
        }
    }
}

fn output_folder(home: &Path, proposed: &str) -> Result<PathBuf> {
    let folder = match proposed {
        "音乐 / AudioNote" => home.join("Music").join("AudioNote"),
        "桌面" => home.join("Desktop"),
        "下载" => home.join("Downloads"),
        _ => return Err("无效的保存目录".into()),
    };
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

fn saved_history(state: &State) -> Value {
    json!({"type":"history","records":state.recordings.iter().map(|record| {
        let mut item = json!(record);
        item["missing"] = json!(!record.path.is_file());
        item
    }).collect::<Vec<_>>()})
}

fn reveal(state: &State, id: &str) -> Result<()> {
    let recording = state
        .recordings
        .iter()
        .find(|row| row.id == id)
        .ok_or("找不到这条历史记录")?;
    if !recording.path.is_absolute() || !recording.path.is_file() {
        return Err("录音文件已移动或删除".into());
    }
    let result = Command::new("/usr/bin/open")
        .arg("-R")
        .arg(&recording.path)
        .status()?;
    if !result.success() {
        return Err("Finder 无法打开录音位置".into());
    }
    Ok(())
}

fn open_saved_directory(state: &State, id: &str) -> Result<()> {
    let recording = state
        .recordings
        .first()
        .filter(|recording| recording.id == id)
        .ok_or("找不到刚保存的录音")?;
    let directory = recording
        .path
        .parent()
        .filter(|path| path.is_absolute() && path.is_dir())
        .ok_or("录音目录已移动或删除")?;
    if !Command::new("/usr/bin/open")
        .arg(directory)
        .status()?
        .success()
    {
        return Err("Finder 无法打开录音目录".into());
    }
    Ok(())
}

pub fn run() -> Result<()> {
    let event_loop = EventLoopBuilder::<DesktopEvent>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("AudioNote")
        .with_theme(Some(Theme::Dark))
        .with_background_color((26, 33, 28, 255))
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true)
        .with_traffic_light_inset(LogicalPosition::new(18.0, 28.0))
        .with_movable_by_window_background(true)
        .with_inner_size(LogicalSize::new(1050.0, 500.0))
        .with_min_inner_size(LogicalSize::new(520.0, 420.0))
        .build(&event_loop)?;
    let proxy = event_loop.create_proxy();
    let bridge = proxy.clone();
    let icon = ICON
        .bytes()
        .map(|byte| format!("%{byte:02X}"))
        .collect::<String>();
    let content = HTML
        .replace("<meta charset=\"utf-8\">",
            "<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:\">")
        .replace("\"./AudioNote.svg\"", &format!("\"data:image/svg+xml,{icon}\""));
    let webview = WebViewBuilder::new()
        .with_background_color((26, 33, 28, 255))
        .with_html(content)
        .with_initialization_script("window.audioNoteDesktop = true;")
        .with_navigation_handler(|url| url == "about:blank")
        .with_ipc_handler(move |message| {
            if message.body().len() <= 8192
                && let Ok(request) = serde_json::from_str(message.body())
            {
                let _ = bridge.send_event(DesktopEvent::Request(request));
            }
        })
        .build(&window)?;

    let home = default_home();
    let state_path = home.join("Library/Application Support/AudioNote/history.json");
    let (mut state, history_error) = match State::load(&state_path) {
        Ok(state) => (state, None),
        Err(error) => (State::default(), Some(error.to_string())),
    };
    let save_state = move |state: &State| -> Result<()> {
        if let Some(error) = &history_error {
            return Err(format!("历史索引无法读取，已保留原索引：{error}").into());
        }
        Ok(state.save(&state_path)?)
    };
    let mut counter = 0_u64;
    let mut gate = SessionGate::default();
    let mut active: Option<Active> = None;
    let mut permission_pending = false;
    let mut close_when_idle = false;
    let mut preview: Option<Preview> = None;
    let mut preview_selection: Option<(String, String)> = None;
    let mut preview_attempted = false;
    let mut deferred_request = None;
    // Carry forward the user's previous use of the system-audio source.
    if state
        .recordings
        .iter()
        .any(|item| item.sources.starts_with("全系统"))
    {
        state.system_preview_enabled = true;
    }
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let Event::UserEvent(event) = event else {
            if matches!(event, Event::WindowEvent { event: WindowEvent::CloseRequested, .. }) {
                if let Some(session) = &active {
                    close_when_idle = true;
                    session.control.stop.store(true, Ordering::Relaxed);
                    send(&webview, json!({"type":"saving"}));
                } else if let Some(current) = &preview {
                    close_when_idle = true;
                    deferred_request = None;
                    current.stop.store(true, Ordering::Relaxed);
                } else {
                    *flow = ControlFlow::Exit;
                }
            }
            return;
        };

        let event = match event {
            DesktopEvent::PreviewFinished(id, error) if preview.as_ref().is_some_and(|current| current.id == id) => {
                let was_stopped = preview.take().is_some_and(|current| current.stop.load(Ordering::Relaxed));
                if close_when_idle {
                    *flow = ControlFlow::Exit;
                    return;
                }
                if !was_stopped {
                    send(&webview, json!({"type":"previewEnded"}));
                    if let Some(error) = error {
                        report_notice(&webview, error);
                    }
                }
                if let Some(request) = deferred_request.take() {
                    DesktopEvent::Request(request)
                } else {
                    // A no-op event allows the next selected source to start below.
                    DesktopEvent::PreviewFinished(id, None)
                }
            }
            event => event,
        };

        let result = (|| -> Result<()> {
            match event {
                DesktopEvent::Request(Request::Ready) => {
                    if let Err(error) = inventory(&webview) {
                        report_notice(&webview, error);
                    }
                    send(&webview, saved_history(&state));
                    send(&webview, json!({"type":"ready","guideSeen":state.guide_seen,"systemPreviewEnabled":state.system_preview_enabled}));
                }
                DesktopEvent::Request(Request::Refresh) if active.is_none() => {
                    if let Err(error) = inventory(&webview) {
                        report_notice(&webview, error);
                    }
                    if preview.is_none() {
                        preview_attempted = false;
                    }
                }
                DesktopEvent::Request(Request::Preview { mac, mic }) => {
                    let next = (mac, mic);
                    if preview_selection.as_ref() != Some(&next) {
                        preview_selection = Some(next);
                        preview_attempted = false;
                        if let Some(current) = &preview {
                            current.stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
                DesktopEvent::PreviewMeters(id, mac, mic) if preview.as_ref().is_some_and(|current|
                    current.id == id && !current.stop.load(Ordering::Relaxed)) => {
                    send(&webview, json!({"type":"previewMeters","mac":mac,"mic":mic}));
                }
                DesktopEvent::Request(Request::BeginWindowDrag) => {
                    let _ = window.drag_window();
                }
                DesktopEvent::Request(Request::GuideSeen) => {
                    state.guide_seen = true;
                    if let Err(error) = save_state(&state) {
                        report_notice(&webview, error);
                    }
                }
                DesktopEvent::Request(Request::Reveal { id }) => {
                    if let Err(error) = reveal(&state, &id) {
                        send(&webview, saved_history(&state));
                        report_notice(&webview, error);
                    }
                }
                DesktopEvent::Request(Request::OpenDirectory { id }) => {
                    if let Err(error) = open_saved_directory(&state, &id) {
                        report_notice(&webview, error);
                    }
                }
                DesktopEvent::Request(request @ (Request::Permission { .. } | Request::Start { .. }))
                    if preview.is_some() && deferred_request.is_none() => {
                    deferred_request = Some(request);
                    preview_attempted = false;
                    if let Some(current) = &preview {
                        current.stop.store(true, Ordering::Relaxed);
                    }
                }
                DesktopEvent::Request(Request::Permission { source }) if active.is_none() && preview.is_none() && !permission_pending => {
                    permission_pending = true;
                    let proxy = proxy.clone();
                    thread::spawn(move || {
                        let system = matches!(source, Permission::Mac);
                        let result = objc2::rc::autoreleasepool(|_| {
                            if system {
                                probe::request_system_permission()
                            } else {
                                mic::authorize()
                            }
                        });
                        let _ = proxy.send_event(DesktopEvent::PermissionFinished {
                            system, error: result.err().map(|error| error.to_string()),
                        });
                    });
                }
                DesktopEvent::PermissionFinished { system, error } => {
                    permission_pending = false;
                    if system && error.is_none() {
                        state.system_preview_enabled = true;
                        if let Err(error) = save_state(&state) {
                            report_notice(&webview, error);
                        }
                    }
                    preview_attempted = false;
                    send(&webview, json!({"type":"permission","system":system,"error":error,"micStatus":mic::permission_state().unwrap_or("unknown")}));
                }
                DesktopEvent::Request(Request::Start { mac, mic, format, rate, channels, quality, folder }) if active.is_none() && preview.is_none() && !permission_pending => {
                    let selection = Selection::load(&mac, &mic)?;
                    let extension = match format.as_str() {
                        "WAV" => "wav", "M4A" => "m4a", "MP3" => "mp3", "FLAC" => "flac",
                        _ => return Err("无效的录音格式".into()),
                    };
                    let started_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
                    // Unique even if the wall clock moves backwards between sessions.
                    counter += 1;
                    let id = counter;
                    let key = format!("{started_at}-{}-{id}", std::process::id());
                    let name = format!("AudioNote-{key}.{extension}");
                    let path = output_folder(&home, &folder)?.join(&name);
                    let lossless = matches!(extension, "wav" | "flac");
                    let options = vec![
                        "--rate".to_owned(), rate.to_string(), "--channels".to_owned(), channels.to_string(),
                        (if lossless {"--bits"} else {"--kbps"}).to_owned(), quality.to_string(),
                    ];
                    ExportProfile::parse(&path, &options)?;
                    let channel_label = if channels == 1 { "单声道" } else { "立体声" };
                    let quality_unit = if lossless { "bit" } else { "kbps" };
                    let profile = format!("{format} · {} kHz · {channel_label} · {quality} {quality_unit}", f64::from(rate)/1000.0);
                    if !gate.begin(id) {
                        return Err("当前录音尚未结束".into());
                    }
                    let progress = proxy.clone();
                    let control = Arc::new(Control {
                        stop: AtomicBool::new(false),
                        update: Box::new(move |phase| { let _ = progress.send_event(DesktopEvent::Progress(id, phase)); }),
                    });
                    let requested_system_audio = selection.mac.is_some();
                    active = Some(Active { id, control: Arc::clone(&control), requested_system_audio });
                    let proxy = proxy.clone();
                    thread::spawn(move || {
                        let result = objc2::rc::autoreleasepool(|_| {
                            probe::record_continuous(selection.source(), selection.expected_app_object, &path, &options, &control)
                                .map(|duration| Recording { id: key, name, path, folder, sources: selection.label, profile, started_at, elapsed: duration as f64 / 1000.0 })
                                .map_err(|error| error.to_string())
                        });
                        let _ = proxy.send_event(DesktopEvent::Finished(id, result));
                    });
                }
                DesktopEvent::Request(Request::Stop) => {
                    if let Some(session) = &active {
                        session.control.stop.store(true, Ordering::Relaxed);
                    } else if matches!(deferred_request, Some(Request::Start { .. })) {
                        deferred_request = None;
                        send(&webview, json!({"type":"canceled"}));
                    }
                }
                DesktopEvent::Progress(id, status) if active.as_ref().is_some_and(|session| session.id == id) => {
                    match status {
                        Progress::Recording if active.as_ref().is_some_and(|session| !session.control.stop.load(Ordering::Relaxed)) =>
                            send(&webview, json!({"type":"recording"})),
                        Progress::Saving => send(&webview, json!({"type":"saving"})),
                        Progress::Meters {mac, mic} => send(&webview, json!({"type":"meters","mac":mac,"mic":mic})),
                        _ => (),
                    }
                }
                DesktopEvent::Finished(id, result) if gate.finish(id) => {
                    let completed = active.take();
                    if result.is_ok() && completed.is_some_and(|session| session.requested_system_audio) {
                        state.system_preview_enabled = true;
                        send(&webview, json!({"type":"systemMonitorEnabled"}));
                    }
                    preview_attempted = false;
                    let should_close = std::mem::take(&mut close_when_idle);
                    match result {
                        Ok(recording) => {
                            let message = json!({"type":"saved","record":recording});
                            state.recordings.insert(0, recording);
                            let warning = save_state(&state).err().map(|error| error.to_string());
                            send(&webview, saved_history(&state));
                            if let Some(warning) = warning {
                                let mut message = message;
                                message["warning"] = json!(warning);
                                send(&webview, message);
                            } else if should_close {
                                *flow = ControlFlow::Exit;
                            } else {
                                send(&webview, message);
                            }
                        }
                        Err(error) if error.starts_with("Recording was canceled") => {
                            if should_close {
                                *flow = ControlFlow::Exit;
                            } else {
                                send(&webview, json!({"type":"canceled"}));
                            }
                        }
                        Err(error) => report_error(&webview, error),
                    }
                }
                DesktopEvent::Request(Request::Start { .. }) =>
                    report_notice(&webview, "请等待当前录音或权限检查完成"),
                _ => (),
            }
            Ok(())
        })();
        if let Err(error) = result {
            report_error(&webview, error);
        }

        if *flow != ControlFlow::Exit && active.is_none() && preview.is_none() && !permission_pending && !preview_attempted
            && deferred_request.is_none() && !close_when_idle
            && let Some((mac, mic_id)) = preview_selection.as_ref()
        {
            preview_attempted = true;
            let mac = if state.system_preview_enabled { mac.as_str() } else { "off" };
            let mic_id = if mic::permission_state().is_ok_and(|state| state == "authorized") {
                mic_id.as_str()
            } else {
                "off"
            };
            if mac != "off" || mic_id != "off" {
                match Selection::load(mac, mic_id) {
                    Ok(selection) => {
                        counter += 1;
                        let id = counter;
                        let proxy = proxy.clone();
                        let stop = Arc::new(AtomicBool::new(false));
                        preview = Some(Preview { id, stop: Arc::clone(&stop) });
                        thread::spawn(move || {
                            let result = objc2::rc::autoreleasepool(|_| probe::monitor::monitor(
                                selection.source(), selection.expected_app_object, &stop, |mac, mic| {
                                    let _ = proxy.send_event(DesktopEvent::PreviewMeters(id, mac, mic));
                                },
                            ));
                            let error = result.err().map(|error| error.to_string());
                            let _ = proxy.send_event(DesktopEvent::PreviewFinished(id, error));
                        });
                    }
                    Err(error) => report_notice(&webview, error),
                }
            }
        }
    });
}
