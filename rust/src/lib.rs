//! Kass core: the SQLite library, the JSON API on 127.0.0.1, YouTube imports and loudness normalization.
//! The same code runs inside Kass.exe on Windows and inside the Android app (see android.rs).
pub mod api;
pub mod http;
pub mod media;
pub mod store;
pub mod worker;
#[cfg(target_os = "android")]
mod android;

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

pub const INTERNAL: &str = "Si è verificato un errore interno di Kass. Riprova.";

pub struct Config {
    pub local: PathBuf,
    pub media: PathBuf,
    pub database: PathBuf,
    pub logs: PathBuf,
    pub frontend: PathBuf,
    pub port: u16,
    pub instance_id: Option<String>,
    pub ffmpeg: String,
    pub ffprobe: String,
    /// Program and leading arguments of yt-dlp (a standalone exe on Windows, Python + zipapp on Android).
    pub ytdlp: Vec<String>,
    /// Extra environment for every child process (Android runtime libraries).
    pub env: Vec<(String, String)>,
}

impl Config {
    /// Reads `.local/cass.json` (1.1 key names), creating it on the first start.
    pub fn new(local: PathBuf, frontend: PathBuf) -> Config {
        let file = local.join("cass.json");
        let mut settings = read_settings(&file);
        let port = std::env::var("KASS_PORT").ok().and_then(|p| p.parse().ok())
            .or_else(|| settings.get("app_port").and_then(Value::as_u64).map(|p| p as u16))
            .unwrap_or(8765);
        if !file.exists() {
            settings.insert("instance_id".into(), Value::String(uuid::Uuid::new_v4().simple().to_string()));
            settings.insert("app_port".into(), Value::from(port));
            let _ = fs::create_dir_all(&local);
            let _ = fs::write(&file, serde_json::to_string_pretty(&settings).unwrap_or_default());
        }
        let text = |key: &str, default: &str| settings.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(default).to_string();
        Config {
            media: local.join("media"),
            database: local.join("kass.db"),
            logs: local.join("logs"),
            frontend,
            port,
            instance_id: settings.get("instance_id").and_then(Value::as_str).map(String::from),
            ffmpeg: text("ffmpeg_binary", "ffmpeg"),
            ffprobe: text("ffprobe_binary", "ffprobe"),
            ytdlp: vec!["yt-dlp".into()],
            env: Vec::new(),
            local,
        }
    }
}

pub fn read_settings(file: &Path) -> Map<String, Value> {
    fs::read_to_string(file).ok()
        .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub struct Playback {
    pub track_id: Option<String>,
    pub position: f64,
    pub playing: bool,
    pub volume: f64,
    pub updated: Instant,
}

pub struct App {
    pub cfg: Config,
    pub db: store::Store,
    /// Player heartbeat (every 500 ms from the UI); read by the OBS widget and Discord.
    pub playback: Mutex<Option<Playback>>,
}

static APP: OnceLock<App> = OnceLock::new();
static LOG: OnceLock<PathBuf> = OnceLock::new();

pub fn app() -> &'static App {
    APP.get().expect("Kass non è stato avviato")
}

pub fn started() -> bool {
    APP.get().is_some()
}

/// Binds the port, opens the library and starts the worker. Err carries the 1.2 exit codes: 3 = busy port, 4 = library.
pub fn start(cfg: Config) -> Result<(), (i32, String)> {
    if started() {
        return Ok(());
    }
    let _ = LOG.set(cfg.logs.join("kass.log"));
    let _ = fs::create_dir_all(&cfg.logs);
    let _ = fs::create_dir_all(&cfg.media);
    let server = tiny_http::Server::http(("127.0.0.1", cfg.port)).map_err(|e| {
        log(&format!("ERROR La porta {} è occupata da un altro programma: {e}", cfg.port));
        (3, e.to_string())
    })?;
    let db = store::Store::open(&cfg.database).map_err(|e| {
        log(&format!("ERROR Libreria non disponibile: {e}"));
        (4, e.to_string())
    })?;
    let port = cfg.port;
    let _ = APP.set(App { cfg, db, playback: Mutex::new(None) });
    worker::start();
    http::serve(server);
    log(&format!("INFO Kass pronto su http://127.0.0.1:{port}"));
    Ok(())
}

pub fn log(message: &str) {
    let Some(path) = LOG.get() else { return };
    if fs::metadata(path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {message}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

// ---------- errors ----------

/// An error the UI shows to the user: HTTP status plus an Italian message.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub detail: String,
}

pub type ApiResult<T> = Result<T, ApiError>;

pub fn err(status: u16, detail: impl Into<String>) -> ApiError {
    ApiError { status, detail: detail.into() }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        log(&format!("ERROR Database: {e}"));
        err(503, "Il database non è disponibile. Riprova tra poco.")
    }
}

impl From<io::Error> for ApiError {
    fn from(e: io::Error) -> Self {
        log(&format!("ERROR File: {e}"));
        err(500, INTERNAL)
    }
}

// ---------- small helpers ----------

pub fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()
}

pub fn uid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn truncate(value: &str, chars: usize) -> String {
    value.chars().take(chars).collect()
}

pub fn remove_file(path: &Path) {
    if let Err(e) = fs::remove_file(path) {
        if e.kind() != io::ErrorKind::NotFound {
            log(&format!("WARNING File non eliminato: {} ({e})", path.display()));
        }
    }
}

/// A child process with no console window and the configured environment.
pub fn command(program: &str) -> Command {
    let mut c = Command::new(program);
    if let Some(app) = APP.get() {
        for (k, v) in &app.cfg.env {
            c.env(k, v);
        }
    }
    c.env("PYTHONUTF8", "1").env("PYTHONIOENCODING", "utf-8").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

pub fn ytdlp() -> Command {
    let parts = &app().cfg.ytdlp;
    let mut c = command(&parts[0]);
    c.args(&parts[1..]);
    c
}

pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs to completion with a time limit; the child is killed on timeout (ErrorKind::TimedOut).
pub fn run(mut c: Command, timeout: Duration) -> io::Result<Output> {
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut out = child.stdout.take().unwrap();
    let mut errs = child.stderr.take().unwrap();
    let a = thread::spawn(move || { let mut b = Vec::new(); let _ = out.read_to_end(&mut b); b });
    let b = thread::spawn(move || { let mut b = Vec::new(); let _ = errs.read_to_end(&mut b); b });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "tempo massimo superato"));
        }
        thread::sleep(Duration::from_millis(25));
    };
    Ok(Output { status, stdout: a.join().unwrap_or_default(), stderr: b.join().unwrap_or_default() })
}
