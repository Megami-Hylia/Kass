//! The Kass window: one WebView2 on the local server, dark title bar, a quarter of Full HD, one instance per folder.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::{IconExtWindows, WindowExtWindows};
use tao::window::{Icon, Theme, WindowBuilder};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, MessageBoxW, SetForegroundWindow, ShowWindow, MB_ICONINFORMATION, MB_OK, SW_RESTORE};
use wry::{NewWindowResponse, PageLoadEvent, WebContext, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

const TITLE: &str = "Kass · La tua musica";
const BACKGROUND: (u8, u8, u8) = (16, 12, 23); // the interface's theme colour
const SAVE_SCRIPT: &str = "document.querySelectorAll('audio').forEach(function(a){a.pause();});window.dispatchEvent(new Event('pagehide'));";
// The UI posts objects ({action:"openDataFolder"}); wry's IPC only takes strings.
const POST_STRINGS: &str = "(function(){var w=window.chrome&&window.chrome.webview;if(!w||w.__kass)return;var p=w.postMessage.bind(w);w.postMessage=function(m){p(typeof m==='string'?m:JSON.stringify(m))};w.__kass=1})();";
const PROBE: &str = "(()=>{const h=document.querySelector('h1');return h&&!document.querySelector('.loading-page')?h.innerText:''})()";

enum UserEvent {
    Ready(Result<(), (i32, String)>),
    Message(String),
    Loaded(String),
    Probe,
    Heading(String),
    Exit,
}

pub fn run() -> i32 {
    let started = Instant::now();
    let exe = std::env::current_exe().expect("percorso di Kass.exe");
    let root = exe.parent().expect("cartella di Kass").to_path_buf();
    let local = root.join(".local");
    let logs = local.join("logs");
    let smoke = std::env::args().any(|a| a == "--smoke-test");

    // One Kass per folder; a second start brings the open window to the front.
    let name = format!("{}\\", root.display()).to_lowercase();
    let hash: String = Sha256::digest(name.as_bytes()).iter().map(|b| format!("{b:02X}")).collect();
    let _mutex = unsafe { CreateMutexW(None, true, &HSTRING::from(format!("Local\\Kass-{}", &hash[..16]))) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            match FindWindowW(PCWSTR::null(), &HSTRING::from(TITLE)) {
                Ok(window) if !window.is_invalid() => {
                    if IsIconic(window).as_bool() {
                        let _ = ShowWindow(window, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(window);
                }
                _ => {
                    MessageBoxW(None, &HSTRING::from("Kass si sta già avviando. Attendi qualche istante."), &HSTRING::from("Kass"), MB_OK | MB_ICONINFORMATION);
                }
            }
        }
        return 0;
    }
    kill_children_on_exit();
    extend_path(&local, &root);

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let config = move || {
        let mut cfg = kass::Config::new(local.clone(), root.join("frontend").join("dist"));
        // .local\tools (user-updated) wins over the tools\ bundled in the release zip.
        let (tools, bundled) = (local.join("tools"), root.join("tools"));
        let ytdlp = [tools.join("yt-dlp.exe"), bundled.join("yt-dlp.exe"), local.join("venv").join("Scripts").join("yt-dlp.exe")].into_iter()
            .find(|p| p.is_file()).map(|p| p.display().to_string()).unwrap_or_else(|| "yt-dlp".into());
        let runtime = [tools.join("node").join("node.exe"), bundled.join("node.exe")].into_iter()
            .find(|p| p.is_file()).map(|p| format!("node:{}", p.display())).unwrap_or_else(|| "node".into());
        cfg.ytdlp = vec![ytdlp, "--js-runtimes".into(), runtime];
        cfg
    };
    let start_core = {
        let proxy = proxy.clone();
        let config = config.clone();
        move || {
            let proxy = proxy.clone();
            let config = config.clone();
            thread::spawn(move || {
                let _ = proxy.send_event(UserEvent::Ready(kass::start(config())));
            });
        }
    };
    if std::env::args().any(|a| a == "--headless") {
        // Library and API only, no window (tests, OBS widget on a PC without the UI open).
        return match kass::start(config()) {
            Ok(()) => loop { thread::park() },
            Err((code, _)) => code,
        };
    }
    start_core();
    let port = config().port;
    let url = format!("http://127.0.0.1:{port}/");
    let local = config().local;

    let window = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(960.0, 540.0)) // a quarter of Full HD (1920x1080)
        .with_min_inner_size(LogicalSize::new(960.0, 540.0))
        .with_theme(Some(Theme::Dark))
        .with_background_color((BACKGROUND.0, BACKGROUND.1, BACKGROUND.2, 255))
        .with_window_icon(Icon::from_path(local.parent().unwrap().join("Kass.ico"), None).ok())
        .with_visible(false)
        .build(&event_loop)
        .expect("finestra di Kass");
    color_title_bar(window.hwnd());
    if let Some(monitor) = window.current_monitor().or_else(|| window.primary_monitor()) {
        let (area, size) = (monitor.size(), window.outer_size());
        let origin = monitor.position();
        window.set_outer_position(PhysicalPosition::new(
            origin.x + (area.width as i32 - size.width as i32) / 2,
            origin.y + (area.height as i32 - size.height as i32) / 2,
        ));
    }

    let mut context = WebContext::new(Some(local.join("webview")));
    let gpu = !kass::read_settings(&local.join("cass.json")).get("disable_gpu").and_then(|v| v.as_bool()).unwrap_or(false);
    let args = format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-background-timer-throttling --disable-renderer-backgrounding{}",
        if gpu { "" } else { " --disable-gpu" }
    );
    let origin = url.clone();
    let webview = {
        let ipc = proxy.clone();
        let loads = proxy.clone();
        let ipc_origin = origin.clone();
        let nav_origin = origin.clone();
        WebViewBuilder::new_with_web_context(&mut context)
            .with_background_color((BACKGROUND.0, BACKGROUND.1, BACKGROUND.2, 255))
            .with_additional_browser_args(args)
            .with_initialization_script(POST_STRINGS)
            .with_html(page("Preparo la tua musica", "Avvio la libreria locale e il motore audio", false))
            .with_focused(true)
            .with_ipc_handler(move |request| {
                let from = request.uri().to_string();
                if from.starts_with(&ipc_origin) || !from.starts_with("http") {
                    let _ = ipc.send_event(UserEvent::Message(request.body().clone()));
                }
            })
            .with_navigation_handler(move |target| {
                if target.starts_with(&nav_origin) || !(target.starts_with("http://") || target.starts_with("https://")) {
                    return true;
                }
                open_external(&target);
                false
            })
            .with_new_window_req_handler(|target, _| {
                open_external(&target);
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |event, target| {
                if matches!(event, PageLoadEvent::Finished) {
                    let _ = loads.send_event(UserEvent::Loaded(target));
                }
            })
            .build(&window)
            .expect("WebView2 non disponibile")
    };
    unsafe {
        if let Ok(settings) = webview.webview().Settings() {
            let _ = settings.SetIsStatusBarEnabled(false);
        }
    }
    let view_ready_ms = started.elapsed().as_millis();
    window.set_visible(true);

    let mut server_ready_ms = 0;
    let mut loaded = false;
    let mut closing = false;
    let mut exit_code = 0;
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _keep = &context;
        match event {
            Event::UserEvent(UserEvent::Ready(Ok(()))) => {
                server_ready_ms = started.elapsed().as_millis();
                let _ = webview.load_url(&url);
                crate::discord::start(local.clone());
                crate::branding::start(local.parent().unwrap().join("Kass.ico"));
            }
            Event::UserEvent(UserEvent::Ready(Err((code, _)))) => {
                let text = match code {
                    3 => format!("La porta {port} è già usata da un altro programma. Chiudilo e premi Riprova, oppure, a Kass chiuso, cambia app_port in .local\\cass.json."),
                    4 => "La libreria di Kass non si apre. Dettagli in .local\\logs\\kass.log".into(),
                    _ => format!("Il motore di Kass non è partito (codice {code}). Dettagli in .local\\logs\\kass.log"),
                };
                let _ = webview.load_html(&page("Kass non può aprirsi", &text, true));
                if smoke {
                    let _ = std::fs::create_dir_all(&logs);
                    let _ = std::fs::write(logs.join("desktop-smoke.json"), serde_json::json!({"error": text}).to_string());
                    exit_code = 2;
                    *flow = ControlFlow::ExitWithCode(2);
                }
            }
            Event::UserEvent(UserEvent::Message(text)) => {
                if text.contains("\"openDataFolder\"") {
                    open_folder(&local);
                } else if text == "kass:logs" {
                    open_folder(&logs);
                } else if text == "kass:retry" {
                    let _ = webview.load_html(&page("Preparo la tua musica", "Avvio la libreria locale e il motore audio", false));
                    start_core();
                }
            }
            Event::UserEvent(UserEvent::Loaded(target)) => {
                if target.starts_with(&origin) {
                    loaded = true;
                    if smoke {
                        let _ = proxy.send_event(UserEvent::Probe);
                    }
                }
            }
            Event::UserEvent(UserEvent::Probe) => {
                let reply = proxy.clone();
                let _ = webview.evaluate_script_with_callback(PROBE, move |value| {
                    let _ = reply.send_event(UserEvent::Heading(value));
                });
            }
            Event::UserEvent(UserEvent::Heading(value)) => {
                let waited = started.elapsed() > Duration::from_secs(40);
                if value != "\"\"" || waited {
                    let heading: serde_json::Value = serde_json::from_str(&value).unwrap_or_default();
                    let _ = std::fs::create_dir_all(&logs);
                    let _ = std::fs::write(logs.join("desktop-smoke.json"), serde_json::json!({
                        "heading": heading, "server_ready_ms": server_ready_ms, "view_ready_ms": view_ready_ms,
                        "ui_ready_ms": started.elapsed().as_millis(), "gpu": gpu, "engine": "rust",
                    }).to_string());
                    exit_code = if value == "\"\"" { 1 } else { 0 };
                    let _ = proxy.send_event(UserEvent::Exit);
                } else {
                    let later = proxy.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(100));
                        let _ = later.send_event(UserEvent::Probe);
                    });
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                if closing || !loaded {
                    *flow = ControlFlow::ExitWithCode(exit_code);
                    return;
                }
                // Let the page pause the audio and save its session (track, position, queue) first.
                closing = true;
                window.set_visible(false);
                let done = proxy.clone();
                let _ = webview.evaluate_script_with_callback(SAVE_SCRIPT, move |_| {
                    let _ = done.send_event(UserEvent::Exit);
                });
                let late = proxy.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(1500));
                    let _ = late.send_event(UserEvent::Exit);
                });
            }
            Event::UserEvent(UserEvent::Exit) => *flow = ControlFlow::ExitWithCode(exit_code),
            _ => {}
        }
    })
}

/// Loading and error screen in the interface's colours, shown until the library answers.
fn page(title: &str, text: &str, failed: bool) -> String {
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let buttons = if failed {
        r#"<div><button onclick="window.ipc.postMessage('kass:retry')">Riprova</button><button onclick="window.ipc.postMessage('kass:logs')">Apri cartella dei log</button></div>"#
    } else {
        ""
    };
    format!(
        r#"<!doctype html><html lang="it"><meta charset="utf-8"><style>html,body{{margin:0;height:100%;background:#100c17;color:#f3eef8;font:16px "Segoe UI",sans-serif}}main{{height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center;padding:0 40px}}h1{{font-size:20px;font-weight:600;margin:0 0 12px}}p{{margin:0 0 20px;max-width:760px;opacity:.85}}button{{margin:8px;padding:8px 18px;background:#261e32;color:#fff;border:1px solid #5c4a70;font:inherit;cursor:pointer}}</style><main><h1>{}</h1><p>{}</p>{buttons}</main></html>"#,
        escape(title), escape(text)
    )
}

fn open_external(target: &str) {
    if target.starts_with("https://") || target.starts_with("http://") {
        let _ = Command::new("explorer.exe").arg(target).spawn();
    }
}

fn open_folder(folder: &Path) {
    let _ = std::fs::create_dir_all(folder);
    let _ = Command::new("explorer.exe").arg(folder).spawn();
}

/// Dark mode gives a black bar with light buttons (Windows 10 20H1+); Windows 11 also takes the exact colours.
fn color_title_bar(hwnd: isize) {
    let window = HWND(hwnd as *mut _);
    let (r, g, b) = BACKGROUND;
    let caption: u32 = r as u32 | (g as u32) << 8 | (b as u32) << 16;
    let text: u32 = 243 | 238 << 8 | 248 << 16;
    for (attribute, value) in [(20, 1u32), (35, caption), (36, text)] {
        unsafe {
            let _ = DwmSetWindowAttribute(window, DWMWINDOWATTRIBUTE(attribute), &value as *const u32 as *const _, 4);
        }
    }
}

/// FFmpeg, yt-dlp and Node end with Kass: this process joins a kill-on-close job that its children inherit.
fn kill_children_on_exit() {
    unsafe {
        let Ok(job) = CreateJobObjectW(None, PCWSTR::null()) else { return };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        if SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits as *const _ as *const _, size).is_ok() {
            let _ = AssignProcessToJobObject(job, GetCurrentProcess());
        }
        // The handle stays open: Windows closes it when Kass exits, ending every process in the job.
    }
}

fn registry_path(root: HKEY, key: &str) -> Option<String> {
    let (key, value) = (HSTRING::from(key), HSTRING::from("Path"));
    let mut size = 0u32;
    unsafe {
        RegGetValueW(root, &key, &value, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, None, None, Some(&mut size)).ok().ok()?;
        let mut buffer = vec![0u16; size as usize / 2 + 1];
        RegGetValueW(root, &key, &value, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, None, Some(buffer.as_mut_ptr() as *mut _), Some(&mut size)).ok().ok()?;
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }
}

/// Explorer may still carry the PATH from before Node.js or FFmpeg were installed.
fn extend_path(local: &Path, root: &Path) {
    let mut parts: Vec<String> = vec![local.join("tools").join("node").display().to_string(), root.join("tools").display().to_string()];
    parts.extend(std::env::var("PATH").ok());
    parts.extend(registry_path(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"));
    parts.extend(registry_path(HKEY_CURRENT_USER, "Environment"));
    if let Ok(data) = std::env::var("LOCALAPPDATA") {
        parts.push(PathBuf::from(data).join("Microsoft").join("WinGet").join("Links").display().to_string());
    }
    // Safe: still single-threaded, before the core and the window start.
    unsafe { std::env::set_var("PATH", parts.join(";")) };
}
