//! Optional Discord IPC Rich Presence (.local/discord.json), without account tokens or credentials.
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::IpAddr;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Pipes::PeekNamedPipe;

fn settings(local: &Path) -> Option<(String, String)> {
    let v = kass::read_settings(&local.join("discord.json"));
    let id = match v.get("application_id")? {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let asset = v.get("image_key").and_then(Value::as_str).unwrap_or("kass_logo").to_string();
    let enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let id_ok = (17..=22).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
    let asset_ok = (1..=64).contains(&asset.len()) && asset.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    (enabled && id_ok && asset_ok).then_some((id, asset))
}

fn public_cover(url: Option<&str>) -> Option<String> {
    let url = url?;
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let host = authority.split(':').next()?.to_ascii_lowercase();
    if host.is_empty() || host == "localhost" || host == "localhost.localdomain" || host.ends_with(".local") || host.ends_with(".localhost") {
        return None;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        let private = match ip {
            IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified(),
            IpAddr::V6(v) => v.is_loopback() || v.is_unspecified(),
        };
        if private {
            return None;
        }
    }
    Some(url.to_string())
}

fn activity(asset: &str) -> Option<Value> {
    let recent = kass::app().playback.lock().ok()?.as_ref().is_some_and(|s| s.updated.elapsed() < Duration::from_secs(8));
    if !recent {
        return None;
    }
    let Ok(Some((track, position, playing, _))) = kass::api::current() else {
        return Some(json!({"details": "La tua musica, a modo tuo.", "assets": {"large_image": asset, "large_text": "Kass · La tua musica"}}));
    };
    let duration = track.duration.max(0.0);
    let position = position.clamp(0.0, duration);
    let image = public_cover(track.cover_url.as_deref())
        .or_else(|| public_cover(kass::media::youtube_cover(track.youtube_id.as_deref(), None).as_deref()))
        .unwrap_or_else(|| asset.to_string());
    let artist = kass::truncate(if track.artist.is_empty() { "Artista sconosciuto" } else { &track.artist }, 100);
    let title = kass::truncate(if track.title.is_empty() { "Brano senza titolo" } else { &track.title }, 128);
    let mut value = json!({
        "type": 2, "details": title,
        "state": if playing { artist.clone() } else { kass::truncate(&format!("{artist} · In pausa"), 128) },
        "assets": {"large_image": image, "large_text": kass::truncate(&track.title, 128), "small_image": asset, "small_text": "Kass"},
    });
    if playing && duration > 0.0 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let start = (now - position).round() as i64;
        value["timestamps"] = json!({"start": start, "end": start + duration.round() as i64});
    }
    Some(value)
}

fn changed(previous: &Option<Value>, value: &Option<Value>) -> bool {
    let (Some(a), Some(b)) = (previous, value) else { return previous.is_some() != value.is_some() };
    let strip = |v: &Value| { let mut v = v.clone(); v.as_object_mut().map(|o| o.remove("timestamps")); v };
    if strip(a) != strip(b) {
        return true;
    }
    match (a.get("timestamps"), b.get("timestamps")) {
        (Some(x), Some(y)) => (x["start"].as_i64().unwrap_or(0) - y["start"].as_i64().unwrap_or(0)).abs() > 2,
        (x, y) => x.is_some() != y.is_some(),
    }
}

struct Pipe {
    file: File,
}

type Fail = Box<dyn std::error::Error>;

impl Pipe {
    fn open() -> Result<Pipe, Fail> {
        for n in 0..10 {
            if let Ok(file) = OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")) {
                return Ok(Pipe { file });
            }
        }
        Err("Discord non disponibile".into())
    }

    fn read(&mut self, n: usize) -> Result<Vec<u8>, Fail> {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let mut available = 0u32;
            unsafe { PeekNamedPipe(HANDLE(self.file.as_raw_handle()), None, 0, None, Some(&mut available), None)? };
            if available as usize >= n {
                let mut data = vec![0; n];
                self.file.read_exact(&mut data)?;
                return Ok(data);
            }
            if Instant::now() > deadline {
                return Err("Discord non risponde".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn send(&mut self, opcode: u32, payload: &Value) -> Result<(), Fail> {
        let raw = serde_json::to_vec(payload)?;
        let mut frame = opcode.to_le_bytes().to_vec();
        frame.extend((raw.len() as u32).to_le_bytes());
        frame.extend(raw);
        self.file.write_all(&frame)?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Value, Fail> {
        loop {
            let head = self.read(8)?;
            let opcode = u32::from_le_bytes(head[..4].try_into()?);
            let size = u32::from_le_bytes(head[4..].try_into()?) as usize;
            if size > 65536 {
                return Err("Risposta Discord troppo grande".into());
            }
            let payload: Value = serde_json::from_slice(&self.read(size)?)?;
            match opcode {
                3 => { self.send(4, &payload)?; continue; }
                2 => return Err("Discord ha chiuso la connessione".into()),
                _ if payload["evt"] == "ERROR" => return Err("Discord ha rifiutato la presenza".into()),
                _ => return Ok(payload),
            }
        }
    }
}

pub fn start(local: PathBuf) {
    let _ = thread::Builder::new().name("kass-discord".into()).spawn(move || {
        let mut pipe: Option<Pipe> = None;
        let mut connected: Option<(String, String)> = None;
        let mut last: Option<Value> = None;
        let mut last_sent: Option<Instant> = None;
        loop {
            let Some(cfg) = settings(&local) else {
                pipe = None;
                connected = None;
                last = None;
                thread::sleep(Duration::from_secs(3));
                continue;
            };
            let step = (|| -> Result<(), Fail> {
                if connected.as_ref() != Some(&cfg) || pipe.is_none() {
                    let mut p = Pipe::open()?;
                    p.send(0, &json!({"v": 1, "client_id": cfg.0}))?;
                    p.receive()?;
                    pipe = Some(p);
                    connected = Some(cfg.clone());
                    last = None;
                    last_sent = None;
                    kass::log("INFO Kass Discord: collegamento IPC accettato.");
                }
                let value = activity(&cfg.1);
                let due = last_sent.is_none_or(|t| t.elapsed() >= Duration::from_secs(15));
                if (last_sent.is_none() || changed(&last, &value)) && due {
                    let nonce = kass::uid();
                    let p = pipe.as_mut().unwrap();
                    p.send(1, &json!({"cmd": "SET_ACTIVITY", "args": {"pid": std::process::id(), "activity": value}, "nonce": nonce}))?;
                    if p.receive()?["nonce"] != nonce.as_str() {
                        return Err("Risposta Discord inattesa".into());
                    }
                    kass::log(if value.is_some() { "INFO Kass Discord: presenza musicale accettata." } else { "INFO Kass Discord: presenza rimossa." });
                    last = value;
                    last_sent = Some(Instant::now());
                }
                Ok(())
            })();
            match step {
                Ok(()) => thread::sleep(Duration::from_secs(3)),
                Err(e) => {
                    kass::log(&format!("WARNING Kass Discord: collegamento non disponibile ({e})."));
                    pipe = None;
                    connected = None;
                    last = None;
                    thread::sleep(Duration::from_secs(15));
                }
            }
        }
    });
}
