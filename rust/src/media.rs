//! FFmpeg probes, SHA-256, YouTube links and persistent two-pass EBU R128 playback copies.
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::{app, command, err, run, ApiError, ApiResult};

pub const MAX_IMPORT_SECONDS: f64 = 1800.0;
const TARGET_I: i32 = -16;
const TARGET_TP: f64 = -1.5;
const TIMEOUT: Duration = Duration::from_secs(300);

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

fn video_id_ok(id: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"^[A-Za-z0-9_-]{11}$").is_match(id)
}

pub fn youtube_cover(identifier: Option<&str>, metadata: Option<&Value>) -> Option<String> {
    let id = identifier.filter(|i| video_id_ok(i))?;
    let thumbs = metadata.and_then(|m| m.get("thumbnails")).and_then(Value::as_array);
    let best = thumbs.into_iter().flatten()
        .filter(|t| t.get("url").and_then(Value::as_str).is_some_and(|u| u.starts_with("https://")))
        .filter_map(|t| {
            let w = t.get("width").and_then(Value::as_u64).unwrap_or(0);
            let h = t.get("height").and_then(Value::as_u64).unwrap_or(0);
            (w > 0 && w == h).then(|| (w * h, t["url"].as_str().unwrap().to_string()))
        })
        .max_by_key(|(area, _)| *area);
    Some(best.map(|(_, u)| u).unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")))
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut block)?;
        if n == 0 {
            break;
        }
        hasher.update(&block[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn ffprobe_json(path: &Path) -> io::Result<Option<Value>> {
    let mut c = command(&app().cfg.ffprobe);
    c.args(["-v", "error", "-show_format", "-show_streams", "-of", "json"]).arg(path);
    let out = run(c, Duration::from_secs(30))?;
    Ok(if out.status.success() { serde_json::from_slice(&out.stdout).ok() } else { None })
}

fn duration_of(data: &Value) -> f64 {
    match &data["format"]["duration"] {
        Value::String(s) => s.parse().unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

pub struct Mp3 {
    pub duration: f64,
    pub tags: Map<String, Value>,
}

pub fn probe_mp3(path: &Path) -> ApiResult<Mp3> {
    let invalid = || err(400, "Il file non è un MP3 audio valido. Sono ammessi soltanto MP3 senza video.");
    let data = match ffprobe_json(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(err(503, "FFmpeg/FFprobe non è disponibile sul server. Contatta l’amministratore.")),
        Err(_) | Ok(None) => return Err(invalid()),
        Ok(Some(d)) => d,
    };
    let streams = data["streams"].as_array().cloned().unwrap_or_default();
    let audio: Vec<&Value> = streams.iter().filter(|s| s["codec_type"] == "audio").collect();
    // ID3 cover art is allowed; actual video streams are not.
    let video = streams.iter().any(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0);
    let duration = duration_of(&data);
    if audio.len() != 1 || audio[0]["codec_name"] != "mp3" || video || data["format"]["format_name"] != "mp3" || !(duration > 0.0 && duration < 86400.0) {
        return Err(invalid());
    }
    Ok(Mp3 { duration, tags: data["format"]["tags"].as_object().cloned().unwrap_or_default() })
}

/// Checks the retrieved stream itself before converting an audio-only selection.
pub fn probe_audio_source(path: &Path) -> Result<(), String> {
    let data = match ffprobe_json(path) {
        Ok(Some(d)) => d,
        _ => return Err("La conversione in MP3 non è riuscita. Il flusso audio potrebbe non essere valido.".into()),
    };
    let streams = data["streams"].as_array().cloned().unwrap_or_default();
    if streams.is_empty() || streams.iter().any(|s| s["codec_type"] != "audio") {
        return Err("Il flusso recuperato non contiene esclusivamente audio. Importazione annullata.".into());
    }
    let duration = duration_of(&data);
    if !(duration > 0.0 && duration <= MAX_IMPORT_SECONDS + 1.0) {
        return Err("La durata dell’audio recuperato non è supportata.".into());
    }
    Ok(())
}

// ---------- YouTube links ----------

struct Url {
    host: String,
    path: String,
    query: HashMap<String, String>,
}

/// https only, no credentials, default port: the checks of the 1.2 server.
fn parse_https(url: &str) -> Option<Url> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || p.is_empty() => (h, Some(p)),
        _ => (authority, None),
    };
    if let Some(p) = port.filter(|p| !p.is_empty()) {
        if p.parse::<u16>().ok()? != 443 {
            return None;
        }
    }
    let tail = tail.split('#').next().unwrap_or("");
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    let mut params = HashMap::new();
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if !v.is_empty() {
            params.entry(crate::http::percent_decode(k, true)).or_insert_with(|| crate::http::percent_decode(v, true));
        }
    }
    Some(Url { host: host.to_ascii_lowercase(), path: path.to_string(), query: params })
}

pub fn youtube_id(url: &str) -> ApiResult<String> {
    let u = parse_https(url).ok_or_else(|| err(400, "Inserisci un link HTTPS di YouTube valido."))?;
    let id = if ["youtube.com", "www.youtube.com", "m.youtube.com"].contains(&u.host.as_str()) && u.path == "/watch" {
        u.query.get("v").cloned().unwrap_or_default()
    } else if u.host == "youtu.be" {
        u.path.trim_matches('/').to_string()
    } else {
        return Err(err(400, "Usa un link youtube.com/watch oppure youtu.be a un singolo contenuto."));
    };
    if !video_id_ok(&id) {
        return Err(err(400, "Il link non contiene un identificativo YouTube valido."));
    }
    Ok(id)
}

pub fn youtube_playlist_id(url: &str) -> ApiResult<Option<String>> {
    let Some(u) = parse_https(url) else { return Ok(None) };
    let youtube = ["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com"].contains(&u.host.as_str());
    if !((youtube && (u.path == "/playlist" || u.path == "/watch")) || u.host == "youtu.be") {
        return Ok(None);
    }
    let Some(id) = u.query.get("list") else { return Ok(None) };
    static R: OnceLock<Regex> = OnceLock::new();
    if !re(&R, r"^[A-Za-z0-9_-]{2,200}$").is_match(id) {
        return Err(err(400, "Il link della playlist YouTube non è valido."));
    }
    if id.starts_with("RD") {
        return Err(err(400, "I Mix automatici non sono playlist fisse. Condividi il link di una playlist salvata."));
    }
    Ok(Some(id.clone()))
}

// ---------- loudness normalization ----------

static SLOTS: (Mutex<u32>, Condvar) = (Mutex::new(2), Condvar::new());

struct Slot;
impl Slot {
    fn take() -> Slot {
        let mut free = SLOTS.0.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = SLOTS.1.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Slot
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        *SLOTS.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        SLOTS.1.notify_one();
    }
}

#[derive(Debug)]
pub enum NormalizeError {
    Io(io::Error),
    Failed(String),
}

impl From<io::Error> for NormalizeError {
    fn from(e: io::Error) -> Self {
        NormalizeError::Io(e)
    }
}

fn measure(path: &Path) -> Result<Map<String, Value>, NormalizeError> {
    let mut c = command(&app().cfg.ffmpeg);
    c.args(["-nostdin", "-hide_banner", "-i"]).arg(path)
        .args(["-map", "0:a:0", "-vn", "-af", &format!("loudnorm=I={TARGET_I}:TP={TARGET_TP}:LRA=11:print_format=json"), "-f", "null", "-"]);
    let out = run(c, TIMEOUT)?;
    if !out.status.success() {
        return Err(NormalizeError::Failed("ffmpeg loudnorm".into()));
    }
    static R: OnceLock<Regex> = OnceLock::new();
    let text = String::from_utf8_lossy(&out.stderr);
    let last = re(&R, r#"(?s)\{\s*"input_i".*?\}"#).find_iter(&text).last().ok_or_else(|| NormalizeError::Failed("Misurazione del volume non disponibile.".into()))?;
    serde_json::from_str::<Value>(last.as_str()).ok().and_then(|v| v.as_object().cloned())
        .ok_or_else(|| NormalizeError::Failed("Misurazione del volume non disponibile.".into()))
}

fn number(stats: &Map<String, Value>, key: &str) -> Result<f64, NormalizeError> {
    match stats.get(key) {
        Some(Value::String(s)) => s.trim().parse().map_err(|_| NormalizeError::Failed(key.into())),
        Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(f64::NAN)),
        _ => Err(NormalizeError::Failed(key.into())),
    }
}

/// The volume-normalized copy of `source`, made once and kept in media/normalized-v1.
pub fn normalized_audio(source: &Path, digest: &str) -> Result<PathBuf, NormalizeError> {
    static R: OnceLock<Regex> = OnceLock::new();
    if !re(&R, r"^[a-fA-F0-9]{64}$").is_match(digest) {
        return Err(NormalizeError::Failed("Identificativo audio non valido.".into()));
    }
    let folder = app().cfg.media.join("normalized-v1");
    fs::create_dir_all(&folder)?;
    let target = folder.join(format!("{digest}.mp3"));
    if target.is_file() {
        return Ok(target);
    }
    let lock = folder.join(format!("{digest}.lock"));
    // The lock file also coordinates API threads with the background normalizer.
    let deadline = Instant::now() + TIMEOUT * 3;
    loop {
        if target.is_file() {
            return Ok(target);
        }
        match OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let age = fs::metadata(&lock).and_then(|m| m.modified()).ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok());
                match age {
                    None => continue,
                    Some(a) if a > TIMEOUT * 3 => { let _ = fs::remove_file(&lock); continue; }
                    _ => {}
                }
                if Instant::now() > deadline {
                    return Err(NormalizeError::Failed("La normalizzazione sta impiegando troppo tempo. Riprova.".into()));
                }
                thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e.into()),
        }
    }
    let temporary = folder.join(format!("{digest}.partial.mp3"));
    let result = (|| {
        let _slot = Slot::take();
        let stats = measure(source)?;
        let mut values = Vec::new();
        for key in ["input_i", "input_tp", "input_lra", "input_thresh", "target_offset"] {
            values.push(number(&stats, key)?);
        }
        // Silence has no finite loudness: keep it silent, never amplify noise.
        if !values.iter().all(|v| v.is_finite()) {
            fs::copy(source, &temporary)?;
        } else {
            let filter = format!(
                "loudnorm=I={TARGET_I}:TP={TARGET_TP}:LRA=11:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true",
                values[0], values[1], values[2], values[3], values[4]
            );
            let mut c = command(&app().cfg.ffmpeg);
            c.args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"]).arg(source)
                .args(["-map", "0:a:0", "-vn", "-af", &filter, "-ar", "44100", "-c:a", "libmp3lame", "-b:a", "192k"]).arg(&temporary);
            if !run(c, TIMEOUT)?.status.success() {
                return Err(NormalizeError::Failed("ffmpeg".into()));
            }
        }
        fs::rename(&temporary, &target)?;
        Ok(target.clone())
    })();
    let _ = fs::remove_file(&temporary);
    let _ = fs::remove_file(&lock);
    result
}

pub fn normalize_error(_: NormalizeError) -> ApiError {
    err(503, "Non è stato possibile uniformare il volume del brano. Verifica FFmpeg e riprova.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_links() {
        assert!(parse_https("http://youtube.com/watch?v=dQw4w9WgXcQ").is_none());
        assert!(parse_https("https://a@youtube.com/watch").is_none());
        assert!(parse_https("https://youtube.com:8443/watch").is_none());
        let u = parse_https("https://www.YouTube.com:443/watch?v=dQw4w9WgXcQ&list=PL1#t").unwrap();
        assert_eq!((u.host.as_str(), u.path.as_str(), u.query["v"].as_str()), ("www.youtube.com", "/watch", "dQw4w9WgXcQ"));
        assert_eq!(youtube_id("https://youtu.be/dQw4w9WgXcQ").unwrap(), "dQw4w9WgXcQ");
        assert_eq!(youtube_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ").unwrap_err().status, 400);
        assert_eq!(youtube_playlist_id("https://www.youtube.com/playlist?list=PLabc").unwrap().as_deref(), Some("PLabc"));
        assert_eq!(youtube_playlist_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDxyz").unwrap_err().status, 400);
        assert_eq!(youtube_playlist_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap(), None);
    }

    #[test]
    fn covers() {
        let meta = serde_json::json!({"thumbnails": [
            {"url": "https://a/1.jpg", "width": 100, "height": 100},
            {"url": "https://a/2.jpg", "width": 400, "height": 400},
            {"url": "https://a/3.jpg", "width": 1280, "height": 720}]});
        assert_eq!(youtube_cover(Some("dQw4w9WgXcQ"), Some(&meta)).unwrap(), "https://a/2.jpg");
        assert_eq!(youtube_cover(Some("dQw4w9WgXcQ"), None).unwrap(), "https://i.ytimg.com/vi/dQw4w9WgXcQ/mqdefault.jpg");
        assert_eq!(youtube_cover(Some("bad"), None), None);
    }
}
