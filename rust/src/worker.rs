//! Background work: YouTube imports (yt-dlp child processes) and early loudness normalization.
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::{params, params_from_iter, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::api::{batch_row, entries, job_row, Batch, Job, ACTIVE, ACTIVE_STATES};
use crate::media::{self, probe_audio_source, probe_mp3, sha256_file, youtube_cover};
use crate::{app, command, log, now, run, truncate, uid, ytdlp, ApiResult};

const IMPORT_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_BYTES: u64 = 100 * 1024 * 1024;
const MAX_PLAYLIST_TRACKS: usize = 2000;

static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
static PENDING: (Mutex<VecDeque<(PathBuf, String)>>, Condvar) = (Mutex::new(VecDeque::new()), Condvar::new());

pub fn wake() {
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    WAKE.1.notify_all();
}

/// Prepares the volume-normalized copy now, so the first play starts at once.
pub fn normalize_later(path: PathBuf, digest: String) {
    PENDING.0.lock().unwrap_or_else(|e| e.into_inner()).push_back((path, digest));
    PENDING.1.notify_one();
}

fn glob_remove(dir: &Path, suffix: &str) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().ends_with(suffix) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub fn start() {
    let media = &app().cfg.media;
    // This process alone owns the media folder: these are leftovers of a session closed mid-work.
    glob_remove(media, ".upload");
    glob_remove(&media.join("normalized-v1"), ".lock");
    glob_remove(&media.join("normalized-v1"), ".partial.mp3");
    let _ = fs::remove_dir_all(media.join("jobs"));
    let tracks = app().db.tx(|c| {
        // Imports interrupted by closing Kass resume instead of failing.
        c.execute("UPDATE import_jobs SET status = 'in_attesa', progress = 0, updated_at = ? WHERE status IN ('elaborazione', 'conversione')", [now()])?;
        c.execute("UPDATE import_batches SET status = 'in_attesa', updated_at = ? WHERE status = 'elaborazione' AND discovered = 0", [now()])?;
        let rows = c.prepare("SELECT filename, sha256 FROM tracks")?.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }).unwrap_or_default();
    for (filename, digest) in tracks {
        if !media.join("normalized-v1").join(format!("{digest}.mp3")).is_file() {
            normalize_later(media.join(filename), digest);
        }
    }
    thread::Builder::new().name("kass-imports".into()).spawn(imports_loop).unwrap();
    thread::Builder::new().name("kass-normalize".into()).spawn(normalizer_loop).unwrap();
}

fn imports_loop() {
    loop {
        *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
        let pass = catch_unwind(AssertUnwindSafe(|| -> ApiResult<bool> {
            sync_batches()?;
            let batch = claim_batch()?;
            if let Some(b) = &batch {
                discover_batch(b);
            }
            let job = claim_job()?;
            if let Some(j) = job.as_ref() {
                process_job(j);
            }
            Ok(batch.is_some() || job.is_some())
        }));
        match pass {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                // woken at once by new imports; no polling while idle
                let flag = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
                let _ = WAKE.1.wait_timeout_while(flag, Duration::from_secs(60), |woken| !*woken);
            }
            _ => {
                log("ERROR Errore del worker; nuovo tentativo tra 5 secondi");
                thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

fn normalizer_loop() {
    loop {
        let (path, digest) = {
            let mut queue = PENDING.0.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(item) = queue.pop_front() {
                    break item;
                }
                queue = PENDING.1.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        if path.is_file() {
            if let Err(e) = catch_unwind(|| media::normalized_audio(&path, &digest)).unwrap_or(Err(media::NormalizeError::Failed("panic".into()))) {
                log(&format!("WARNING Normalizzazione anticipata non riuscita: {} ({e:?})", path.display()));
            }
        }
    }
}

// ---------- single tracks ----------

fn update_job(id: &str, sets: &[(&str, Value)]) -> ApiResult<()> {
    app().db.tx(|c| {
        let mut sql = String::from("UPDATE import_jobs SET updated_at = ?");
        let mut values: Vec<rusqlite::types::Value> = vec![now().into()];
        for (key, value) in sets {
            sql += &format!(", {key} = ?");
            values.push(match value {
                Value::Null => rusqlite::types::Value::Null,
                Value::Number(n) => n.as_i64().unwrap_or(0).into(),
                Value::String(s) => s.clone().into(),
                other => other.to_string().into(),
            });
        }
        sql += " WHERE id = ?";
        values.push(id.to_string().into());
        c.execute(&sql, params_from_iter(values))?;
        Ok(())
    })?;
    sync_batches()
}

fn claim_job() -> ApiResult<Option<Job>> {
    app().db.tx(|c| {
        let job = c.query_row("SELECT * FROM import_jobs WHERE status = 'in_attesa' ORDER BY created_at LIMIT 1", [], job_row).optional()?;
        if let Some(j) = &job {
            c.execute("UPDATE import_jobs SET status = 'elaborazione', progress = 5, updated_at = ? WHERE id = ?", params![now(), j.id])?;
        }
        Ok(job)
    })
}

enum JobError {
    Message(String),
    Missing,
    Conversion,
    Other,
}

impl From<std::io::Error> for JobError {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::NotFound { JobError::Missing } else { JobError::Other }
    }
}

impl From<crate::ApiError> for JobError {
    fn from(e: crate::ApiError) -> Self {
        JobError::Message(e.detail)
    }
}

fn message(text: &str) -> JobError {
    JobError::Message(text.to_string())
}

struct Downloaded {
    path: PathBuf,
    title: String,
    artist: String,
    cover: Option<String>,
}

/// Runs yt-dlp for one video: audio-only stream, no playlist, limits on size and duration.
fn download(job: &Job, directory: &Path) -> Result<Downloaded, JobError> {
    let unavailable = "Il recupero audio non è disponibile: contenuto limitato, formato solo audio assente o accesso non consentito. Nessun video è stato scaricato. Puoi caricare un MP3 personale.";
    let mut c = ytdlp();
    c.args(["--ignore-config", "--no-playlist", "-f", "bestaudio[vcodec=none]", "--max-filesize", "100M",
        "--match-filter", "!is_live & live_status!=is_upcoming & duration & duration<=1800",
        "--socket-timeout", "20", "--retries", "2", "--fragment-retries", "2", "-N", "1", "--no-cache-dir",
        "--restrict-filenames", "--no-mtime", "--no-colors", "--encoding", "utf-8",
        "--print", "after_move:KASSJSON %()j", "--progress", "--newline",
        "--progress-template", "download:KASSP %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s",
        "-o"]).arg(directory.join("source.%(ext)s")).arg(&job.url)
        .current_dir(directory).stdout(Stdio::piped()).stderr(File::create(directory.join("download.log"))?);
    let mut child = c.spawn()?;
    let shared = Arc::new(Mutex::new((10i64, None::<String>)));
    let reader = {
        let shared = shared.clone();
        let stdout = child.stdout.take().unwrap();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut raw = Vec::new();
            while reader.read_until(b'\n', &mut raw).map(|n| n > 0).unwrap_or(false) {
                let line = String::from_utf8_lossy(&raw).trim_end().to_string();
                raw.clear();
                if let Some(rest) = line.strip_prefix("KASSP ") {
                    let numbers: Vec<f64> = rest.split(' ').map(|v| v.parse().unwrap_or(0.0)).collect();
                    let total = if numbers.get(1).copied().unwrap_or(0.0) > 0.0 { numbers[1] } else { numbers.get(2).copied().unwrap_or(0.0) };
                    if total > 0.0 {
                        shared.lock().unwrap().0 = (10.0 + numbers[0] / total * 55.0).min(65.0) as i64;
                    }
                } else if let Some(rest) = line.strip_prefix("KASSJSON ") {
                    shared.lock().unwrap().1 = Some(rest.to_string());
                }
            }
        })
    };
    let deadline = Instant::now() + IMPORT_TIMEOUT;
    let mut reported = 5;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(message("Il recupero audio ha superato il tempo massimo. Riprova o carica un MP3 personale."));
        }
        let progress = shared.lock().unwrap().0;
        if progress != reported {
            reported = progress;
            update_job(&job.id, &[("progress", json!(progress))])?;
        }
        thread::sleep(Duration::from_millis(500));
    };
    let _ = reader.join();
    let printed = shared.lock().unwrap().1.take();
    let info: Value = match (status.success(), printed.as_deref().map(serde_json::from_str::<Value>)) {
        (true, Some(Ok(info))) => info,
        (ok, parsed) => {
            let tail = fs::read_to_string(directory.join("download.log")).unwrap_or_default();
            let tail: String = tail.lines().rev().take(3).collect::<Vec<_>>().join(" | ");
            log(&format!("WARNING yt-dlp ({}, json: {}): {tail}", if ok { "ok" } else { "errore" }, parsed.map(|p| p.is_ok()).unwrap_or(false)));
            return Err(message(unavailable));
        }
    };
    if info["vcodec"] != "none" || matches!(info["acodec"].as_str(), None | Some("none")) {
        return Err(message("Nessun flusso solo audio valido disponibile."));
    }
    let file = info["filepath"].as_str().or_else(|| info["requested_downloads"][0]["filepath"].as_str()).ok_or_else(|| message(unavailable))?;
    let source = fs::canonicalize(directory.join(file)).map_err(|_| message("Nessun flusso solo audio valido disponibile."))?;
    if source.parent() != Some(fs::canonicalize(directory)?.as_path()) || !source.is_file() {
        return Err(message("Nessun flusso solo audio valido disponibile."));
    }
    if fs::metadata(&source)?.len() > MAX_BYTES {
        return Err(message("Il flusso audio supera la dimensione massima consentita."));
    }
    let text = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate(s, 200));
    Ok(Downloaded {
        path: source,
        title: text(&info["title"]).unwrap_or_else(|| "Senza titolo".into()),
        artist: text(&info["artist"]).or_else(|| text(&info["uploader"])).unwrap_or_else(|| "Artista sconosciuto".into()),
        cover: youtube_cover(info["id"].as_str(), Some(&info)),
    })
}

fn process_job(job: &Job) {
    let directory = app().cfg.media.join("jobs").join(&job.id);
    let mut final_path: Option<PathBuf> = None;
    let mut digest = String::new();
    let result = (|| -> Result<(), JobError> {
        fs::create_dir_all(&directory)?;
        let got = download(job, &directory)?;
        probe_audio_source(&got.path).map_err(JobError::Message)?;
        update_job(&job.id, &[("status", json!("conversione")), ("progress", json!(75))])?;
        let converted = directory.join("converted.mp3");
        let mut c = command(&app().cfg.ffmpeg);
        c.args(["-nostdin", "-y", "-v", "error", "-i"]).arg(&got.path)
            .args(["-map", "0:a:0", "-vn", "-codec:a", "libmp3lame", "-b:a", "192k", "-map_metadata", "-1",
                "-metadata", &format!("title={}", got.title), "-metadata", &format!("artist={}", got.artist)]).arg(&converted);
        if !run(c, Duration::from_secs(300))?.status.success() {
            return Err(JobError::Conversion);
        }
        if fs::metadata(&converted)?.len() > MAX_BYTES {
            return Err(message("Il file MP3 convertito supera la dimensione massima consentita."));
        }
        let metadata = probe_mp3(&converted)?;
        digest = sha256_file(&converted)?;
        let id = uid();
        let target = app().cfg.media.join(format!("{id}.mp3"));
        app().db.tx(|c| {
            let duplicate: Option<String> = c.query_row("SELECT id FROM tracks WHERE sha256 = ? OR youtube_id = ?", params![digest, job.youtube_id], |r| r.get(0)).optional()?;
            if duplicate.is_none() {
                fs::rename(&converted, &target)?;
                final_path = Some(target.clone());
                c.execute("INSERT INTO tracks VALUES (?, ?, ?, ?, ?, 0, 'youtube', 0, ?, ?, ?, ?)",
                    params![id, got.title, got.artist, metadata.duration, got.cover, format!("{id}.mp3"), digest, job.youtube_id, now()])?;
            }
            c.execute("UPDATE import_jobs SET status = 'completato', progress = 100, track_id = ?, error = NULL, updated_at = ? WHERE id = ?",
                params![duplicate.unwrap_or(id.clone()), now(), job.id])?;
            Ok(())
        })?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            if let Some(path) = final_path {
                normalize_later(path, digest);
            }
        }
        Err(e) => {
            if let Some(path) = &final_path {
                let _ = fs::remove_file(path);
            }
            let text = match e {
                JobError::Message(m) => m,
                JobError::Missing => "Strumento di conversione non disponibile. Contatta l’amministratore o carica un MP3 personale.".into(),
                JobError::Conversion => "La conversione in MP3 non è riuscita. Il flusso audio potrebbe non essere valido.".into(),
                JobError::Other => "L’importazione non è riuscita. Riprova o carica un MP3 personale.".into(),
            };
            log(&format!("ERROR Importazione {} non riuscita: {text}", job.id));
            let _ = update_job(&job.id, &[("status", json!("errore")), ("error", json!(text))]);
        }
    }
    let _ = fs::remove_dir_all(&directory);
    let _ = sync_batches();
}

// ---------- playlists ----------

fn claim_batch() -> ApiResult<Option<Batch>> {
    app().db.tx(|c| {
        let batch = c.query_row("SELECT * FROM import_batches WHERE status = 'in_attesa' ORDER BY created_at LIMIT 1", [], batch_row).optional()?;
        if let Some(b) = &batch {
            c.execute("UPDATE import_batches SET status = 'elaborazione', updated_at = ? WHERE id = ?", params![now(), b.id])?;
        }
        Ok(batch)
    })
}

/// Playlist metadata only (no downloads), like `yt-dlp --flat-playlist -J`.
fn discover(url: &str) -> Result<(String, Vec<Value>), String> {
    let mut c = ytdlp();
    c.args(["--ignore-config", "--flat-playlist", "-J", "--playlist-items", &format!("1:{}", MAX_PLAYLIST_TRACKS + 1),
        "--ignore-errors", "--no-cache-dir", "--socket-timeout", "20", "--retries", "2", "--encoding", "utf-8", url]);
    let out = run(c, IMPORT_TIMEOUT).map_err(|_| "Lettura della playlist non riuscita o tempo massimo superato. Riprova.".to_string())?;
    let info: Value = serde_json::from_slice(&out.stdout).map_err(|_| "Impossibile leggere la playlist. Verifica il link e la disponibilità su YouTube.".to_string())?;
    if !matches!(info["_type"].as_str(), Some("playlist" | "multi_video")) {
        return Err("Playlist non disponibile. Verifica il link e che la playlist sia accessibile.".into());
    }
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for (index, entry) in info["entries"].as_array().cloned().unwrap_or_default().iter().enumerate() {
        if index >= MAX_PLAYLIST_TRACKS {
            return Err(format!("La playlist supera il limite di {MAX_PLAYLIST_TRACKS} brani. Dividila in playlist più piccole."));
        }
        let id = entry["id"].as_str().unwrap_or("").to_string();
        if seen.contains(&id) {
            continue;
        }
        let valid = media::youtube_id(&format!("https://youtu.be/{id}")).is_ok() && id.len() == 11;
        if valid {
            seen.insert(id.clone());
        }
        let title = truncate(entry["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Brano non disponibile"), 200);
        let unavailable = !valid || matches!(entry["availability"].as_str(), Some("private" | "needs_auth" | "premium_only" | "subscriber_only"))
            || title == "[Private video]" || title == "[Deleted video]";
        result.push(json!({"video_id": if valid { Value::from(id) } else { Value::Null }, "title": title,
            "error": if unavailable { Value::from("Brano privato, rimosso o non disponibile.") } else { Value::Null }}));
    }
    if result.is_empty() {
        return Err("La playlist è vuota o i suoi brani non sono disponibili.".into());
    }
    Ok((truncate(info["title"].as_str().unwrap_or("Playlist YouTube"), 200), result))
}

fn discover_batch(batch: &Batch) {
    let outcome = discover(&batch.url).and_then(|(title, found)| expand_batch(&batch.id, &title, found));
    if let Err(text) = outcome {
        let _ = app().db.tx(|c| {
            c.execute("UPDATE import_batches SET status = 'errore', error = ?, updated_at = ? WHERE id = ?", params![text, now(), batch.id])?;
            Ok(())
        });
    }
}

/// Turns a discovered playlist into single-track jobs, reusing tracks already in the library.
fn expand_batch(id: &str, title: &str, found: Vec<Value>) -> Result<(), String> {
    let mut list: Vec<Map<String, Value>> = found.into_iter().filter_map(|v| v.as_object().cloned()).collect();
    let saved = app().db.tx(|c| {
        let batch = c.query_row("SELECT * FROM import_batches WHERE id = ?", [id], batch_row)?;
        if batch.discovered {
            return Ok(Ok(()));
        }
        let playlist_id = match &batch.playlist_id {
            Some(playlist_id) => {
                if c.query_row("SELECT 1 FROM playlists WHERE id = ?", [playlist_id], |_| Ok(())).optional()?.is_none() {
                    return Ok(Err("La playlist di destinazione è stata eliminata.".to_string()));
                }
                // Previously imported songs that the user removed must stay removed.
                let mut seen: HashSet<String> = HashSet::new();
                let mut s = c.prepare("SELECT entries_json FROM import_batches WHERE playlist_id = ? AND id != ?")?;
                for old in s.query_map(params![playlist_id, id], |r| r.get::<_, String>(0))? {
                    for e in serde_json::from_str::<Vec<Value>>(&old?).unwrap_or_default() {
                        if e.get("track_id").is_some_and(|t| !t.is_null()) {
                            if let Some(v) = e["video_id"].as_str() { seen.insert(v.to_string()); }
                        }
                    }
                }
                let mut s = c.prepare("SELECT t.youtube_id FROM tracks t JOIN playlist_tracks pt ON pt.track_id = t.id WHERE pt.playlist_id = ?")?;
                for v in s.query_map([playlist_id], |r| r.get::<_, Option<String>>(0))? {
                    if let Some(v) = v? { seen.insert(v); }
                }
                list.retain(|e| e.get("video_id").and_then(Value::as_str).is_some_and(|v| !seen.contains(v)));
                let last: Option<i64> = c.query_row("SELECT MAX(position) FROM playlist_tracks WHERE playlist_id = ?", [playlist_id], |r| r.get(0))?;
                for (index, entry) in list.iter_mut().enumerate() {
                    entry.insert("destination_position".into(), json!(last.unwrap_or(-1) + 1 + index as i64));
                }
                playlist_id.clone()
            }
            None => {
                let position: Option<i64> = c.query_row("SELECT MAX(position) FROM playlists", [], |r| r.get(0))?;
                let playlist_id = uid();
                c.execute("INSERT INTO playlists VALUES (?, ?, 'Importata da YouTube', NULL, ?, ?)",
                    params![playlist_id, truncate(title, 120), position.unwrap_or(0) + 1, now()])?;
                playlist_id
            }
        };
        for entry in list.iter_mut() {
            if entry.get("error").is_some_and(|e| !e.is_null()) {
                entry.insert("status".into(), json!("errore"));
                continue;
            }
            let video = entry["video_id"].as_str().unwrap_or("").to_string();
            if let Some(track) = c.query_row("SELECT id FROM tracks WHERE youtube_id = ?", [&video], |r| r.get::<_, String>(0)).optional()? {
                entry.insert("track_id".into(), json!(track));
                entry.insert("status".into(), json!("completato"));
                continue;
            }
            let job = c.query_row(&format!("SELECT id, status FROM import_jobs WHERE youtube_id = ? AND status IN {ACTIVE}"), [&video],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).optional()?;
            let (job_id, status) = match job {
                Some(j) => j,
                None => {
                    let (job_id, stamp) = (uid(), now());
                    c.execute("INSERT INTO import_jobs (id, url, youtube_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
                        params![job_id, format!("https://www.youtube.com/watch?v={video}"), video, stamp, stamp])?;
                    (job_id, "in_attesa".to_string())
                }
            };
            entry.insert("job_id".into(), json!(job_id));
            entry.insert("status".into(), json!(status));
        }
        c.execute("UPDATE import_batches SET title = ?, playlist_id = ?, entries_json = ?, discovered = 1, updated_at = ? WHERE id = ?",
            params![truncate(title, 200), playlist_id, serde_json::to_string(&list).unwrap(), now(), id])?;
        Ok(Ok(()))
    });
    match saved {
        Ok(Ok(())) => {
            wake();
            let _ = sync_batches();
            Ok(())
        }
        Ok(Err(text)) => Err(text),
        Err(_) => Err("Lettura della playlist non riuscita o tempo massimo superato. Riprova.".into()),
    }
}

/// Copies job results into their playlist imports and adds finished tracks to the playlist.
pub fn sync_batches() -> ApiResult<()> {
    app().db.tx(|c| {
        let batches = c.prepare(&format!("SELECT * FROM import_batches WHERE discovered = 1 AND status IN {ACTIVE}"))?
            .query_map([], batch_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        for batch in batches {
            let mut list = entries(&batch);
            let playlist_id = batch.playlist_id.clone().unwrap_or_default();
            if c.query_row("SELECT 1 FROM playlists WHERE id = ?", [&playlist_id], |_| Ok(())).optional()?.is_none() {
                c.execute("UPDATE import_batches SET status = 'errore', error = ?, updated_at = ? WHERE id = ?",
                    params!["La playlist di destinazione è stata eliminata. I brani importati restano in libreria.", now(), batch.id])?;
                continue;
            }
            let job_ids: Vec<String> = list.iter().filter_map(|e| e.get("job_id").and_then(Value::as_str).map(String::from)).collect();
            let mut jobs: HashMap<String, (String, Option<String>, Option<String>, i64)> = HashMap::new();
            for chunk in job_ids.chunks(500) {
                let sql = format!("SELECT id, status, error, track_id, progress FROM import_jobs WHERE id IN ({})", vec!["?"; chunk.len()].join(","));
                let mut s = c.prepare(&sql)?;
                for row in s.query_map(params_from_iter(chunk), |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))))? {
                    let (id, job) = row?;
                    jobs.insert(id, job);
                }
            }
            let mut included: HashSet<String> = c.prepare("SELECT track_id FROM playlist_tracks WHERE playlist_id = ?")?
                .query_map([&playlist_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            let mut progress = 0i64;
            for (index, entry) in list.iter_mut().enumerate() {
                let job = entry.get("job_id").and_then(Value::as_str).and_then(|j| jobs.get(j));
                if let Some((status, error, track_id, job_progress)) = job {
                    progress += if ACTIVE_STATES.contains(&status.as_str()) { *job_progress } else { 100 };
                    entry.insert("status".into(), json!(status));
                    entry.insert("error".into(), json!(error));
                    entry.insert("track_id".into(), json!(track_id));
                } else {
                    if entry.get("job_id").is_some_and(|j| !j.is_null()) {
                        entry.insert("status".into(), json!("errore"));
                        entry.insert("error".into(), json!("Lavorazione non più disponibile."));
                    }
                    progress += 100;
                }
                if let Some(track_id) = entry.get("track_id").and_then(Value::as_str).map(String::from) {
                    if !included.contains(&track_id) && c.query_row("SELECT 1 FROM tracks WHERE id = ?", [&track_id], |_| Ok(())).optional()?.is_some() {
                        let position = entry.get("destination_position").and_then(Value::as_i64).unwrap_or(index as i64);
                        c.execute("INSERT INTO playlist_tracks VALUES (?, ?, ?)", params![playlist_id, track_id, position])?;
                        included.insert(track_id);
                    }
                }
            }
            let done = list.iter().all(|e| matches!(e.get("status").and_then(Value::as_str), Some("completato" | "errore")));
            let mut status = batch.status.clone();
            let mut error = batch.error.clone();
            let mut value = if list.is_empty() { 100 } else { progress / list.len() as i64 };
            if done {
                let failures = list.iter().filter(|e| e.get("error").is_some_and(|v| !v.is_null() && v != "")).count();
                status = if list.is_empty() || list.iter().any(|e| e.get("track_id").is_some_and(|v| !v.is_null())) { "completato".into() } else { "errore".into() };
                value = 100;
                error = (failures > 0).then(|| format!("{failures} brani non disponibili. Consulta i dettagli."));
            }
            c.execute("UPDATE import_batches SET progress = ?, entries_json = ?, updated_at = ?, status = ?, error = ? WHERE id = ?",
                params![value, serde_json::to_string(&list).unwrap(), now(), status, error, batch.id])?;
        }
        Ok(())
    })
}
