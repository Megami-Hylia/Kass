//! Kass JSON API: the routes and payloads of the 1.1/1.2 interface.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::{json, Map, Value};

use crate::http::{ok, Reply, Req, MAX_UPLOAD_MB};
use crate::media::{self, probe_mp3, sha256_file, youtube_cover};
use crate::{app, command, err, now, remove_file, run, truncate, uid, worker, ApiResult, Playback};

pub const CHECK_FIELDS: &str = "Controlla i campi indicati e riprova.";
const COVER_MESSAGE: &str = "La copertina deve avere un indirizzo HTTPS valido.";
pub const ACTIVE: &str = "('in_attesa', 'elaborazione', 'conversione')";
pub const ACTIVE_STATES: [&str; 3] = ["in_attesa", "elaborazione", "conversione"];

type Handler = fn(&mut Req, &[String]) -> ApiResult<Reply>;

pub fn routes() -> &'static [(&'static str, Regex, Handler)] {
    static ROUTES: OnceLock<Vec<(&'static str, Regex, Handler)>> = OnceLock::new();
    ROUTES.get_or_init(|| {
        let table: Vec<(&'static str, &str, Handler)> = vec![
            ("GET", r"/api/health", health),
            ("GET", r"/api/config", public_config),
            ("GET", r"/api/auth/me", me),
            ("GET", r"/api/tracks", tracks),
            ("POST", r"/api/tracks/upload", upload),
            ("PATCH", r"/api/tracks/([^/]+)", edit_track),
            ("DELETE", r"/api/tracks/([^/]+)", remove_track),
            ("PUT", r"/api/tracks/([^/]+)/favorite", favorite),
            ("GET", r"/api/tracks/([^/]+)/audio", audio),
            ("POST", r"/api/tracks/([^/]+)/listen", listen),
            ("GET", r"/api/history", history),
            ("GET", r"/api/playlists", playlists),
            ("POST", r"/api/playlists", create_playlist),
            ("PUT", r"/api/playlists/order", reorder_playlists),
            ("PATCH", r"/api/playlists/([^/]+)", edit_playlist),
            ("DELETE", r"/api/playlists/([^/]+)", delete_playlist),
            ("PUT", r"/api/playlists/([^/]+)/tracks", playlist_tracks),
            ("POST", r"/api/playlists/([^/]+)/cover", upload_cover),
            ("GET", r"/api/playlist-covers/([^/]+)", cover_file),
            ("GET", r"/api/queue", get_queue),
            ("PUT", r"/api/queue", set_queue),
            ("GET", r"/api/imports", imports),
            ("POST", r"/api/imports", create_import),
            ("POST", r"/api/playlists/([^/]+)/check-youtube", check_youtube_playlist),
            ("POST", r"/api/demo", seed_demo),
            ("POST", r"/api/now-playing", publish),
            ("GET", r"/api/now-playing", now_playing),
        ];
        table.into_iter().map(|(m, p, h)| (m, Regex::new(&format!("^(?:{p})$")).unwrap(), h)).collect()
    })
}

// ---------- rows ----------

pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration: f64,
    pub cover_url: Option<String>,
    pub favorite: bool,
    pub source: String,
    pub is_demo: bool,
    pub filename: String,
    pub sha256: String,
    pub youtube_id: Option<String>,
    pub created_at: String,
}

impl Track {
    pub fn from_row(r: &Row) -> rusqlite::Result<Track> {
        Ok(Track {
            id: r.get(0)?, title: r.get(1)?, artist: r.get(2)?, duration: r.get(3)?, cover_url: r.get(4)?,
            favorite: r.get::<_, i64>(5)? != 0, source: r.get(6)?, is_demo: r.get::<_, i64>(7)? != 0,
            filename: r.get(8)?, sha256: r.get(9)?, youtube_id: r.get(10)?, created_at: r.get(11)?,
        })
    }

    pub fn out(&self) -> Value {
        let yt = self.youtube_id.as_deref();
        let mut url = self.cover_url.clone();
        if let Some(y) = yt {
            if url.is_none() || url.as_deref() == Some(&format!("https://i.ytimg.com/vi/{y}/hqdefault.jpg")) {
                url = youtube_cover(Some(y), None);
            }
        }
        json!({
            "id": self.id, "title": self.title, "artist": self.artist, "duration": self.duration,
            "cover_url": url.or_else(|| youtube_cover(yt, None)), "favorite": self.favorite, "source": self.source,
            "is_demo": self.is_demo, "created_at": self.created_at,
        })
    }

    fn insert(&self, c: &Connection) -> rusqlite::Result<usize> {
        c.execute("INSERT INTO tracks VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", params![
            self.id, self.title, self.artist, self.duration, self.cover_url, self.favorite as i64, self.source,
            self.is_demo as i64, self.filename, self.sha256, self.youtube_id, self.created_at])
    }
}

pub fn query_tracks(c: &Connection, sql: &str, p: impl rusqlite::Params) -> rusqlite::Result<Vec<Track>> {
    c.prepare_cached(sql)?.query_map(p, Track::from_row)?.collect()
}

pub fn find_track(c: &Connection, id: &str) -> rusqlite::Result<Option<Track>> {
    c.query_row("SELECT * FROM tracks WHERE id = ?", [id], Track::from_row).optional()
}

fn own_track(c: &Connection, id: &str) -> ApiResult<Track> {
    find_track(c, id)?.ok_or_else(|| err(404, "Brano non trovato nella tua libreria."))
}

struct Playlist {
    id: String,
    name: String,
    description: String,
    cover_url: Option<String>,
    created_at: String,
}

fn playlist_row(r: &Row) -> rusqlite::Result<Playlist> {
    Ok(Playlist { id: r.get("id")?, name: r.get("name")?, description: r.get("description")?, cover_url: r.get("cover_url")?, created_at: r.get("created_at")? })
}

fn own_playlist(c: &Connection, id: &str) -> ApiResult<Playlist> {
    c.query_row("SELECT * FROM playlists WHERE id = ?", [id], playlist_row).optional()?.ok_or_else(|| err(404, "Playlist non trovata."))
}

fn playlists_out(c: &Connection, rows: Vec<Playlist>) -> ApiResult<Vec<Value>> {
    let mut members: HashMap<String, Vec<String>> = HashMap::new();
    let mut s = c.prepare_cached("SELECT playlist_id, track_id FROM playlist_tracks ORDER BY position")?;
    for row in s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (p, t) = row?;
        members.entry(p).or_default().push(t);
    }
    let mut sources: HashMap<String, (String, String)> = HashMap::new();
    let mut s = c.prepare_cached("SELECT playlist_id, url, status FROM import_batches WHERE playlist_id IS NOT NULL ORDER BY created_at")?;
    for row in s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
        let (p, u, st) = row?;
        sources.insert(p, (u, st));
    }
    Ok(rows.into_iter().map(|p| {
        let source = sources.get(&p.id);
        json!({
            "id": p.id, "name": p.name, "description": p.description, "cover_url": p.cover_url, "created_at": p.created_at,
            "track_ids": members.get(&p.id).cloned().unwrap_or_default(),
            "youtube_url": source.map(|s| s.0.clone()), "youtube_check_status": source.map(|s| s.1.clone()),
        })
    }).collect())
}

fn playlist_out(c: &Connection, id: &str) -> ApiResult<Value> {
    let p = own_playlist(c, id)?;
    Ok(playlists_out(c, vec![p])?.remove(0))
}

pub struct Job {
    pub id: String,
    pub url: String,
    pub youtube_id: String,
    pub status: String,
    pub progress: i64,
    pub error: Option<String>,
    pub track_id: Option<String>,
    pub created_at: String,
}

pub fn job_row(r: &Row) -> rusqlite::Result<Job> {
    Ok(Job {
        id: r.get("id")?, url: r.get("url")?, youtube_id: r.get("youtube_id")?, status: r.get("status")?, progress: r.get("progress")?,
        error: r.get("error")?, track_id: r.get("track_id")?, created_at: r.get("created_at")?,
    })
}

fn job_out(j: &Job) -> Value {
    json!({"id": j.id, "url": j.url, "status": j.status, "progress": j.progress, "error": j.error, "track_id": j.track_id, "created_at": j.created_at})
}

pub struct Batch {
    pub id: String,
    pub url: String,
    pub youtube_playlist_id: String,
    pub title: String,
    pub status: String,
    pub progress: i64,
    pub error: Option<String>,
    pub playlist_id: Option<String>,
    pub discovered: bool,
    pub entries_json: String,
    pub created_at: String,
}

pub fn batch_row(r: &Row) -> rusqlite::Result<Batch> {
    Ok(Batch {
        id: r.get("id")?, url: r.get("url")?, youtube_playlist_id: r.get("youtube_playlist_id")?, title: r.get("title")?,
        status: r.get("status")?, progress: r.get("progress")?, error: r.get("error")?, playlist_id: r.get("playlist_id")?,
        discovered: r.get::<_, i64>("discovered")? != 0, entries_json: r.get("entries_json")?, created_at: r.get("created_at")?,
    })
}

pub fn entries(b: &Batch) -> Vec<Map<String, Value>> {
    serde_json::from_str::<Vec<Value>>(&b.entries_json).unwrap_or_default().into_iter().filter_map(|v| v.as_object().cloned()).collect()
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(_) => true,
    }
}

fn batch_out(b: &Batch) -> Value {
    let items = entries(b);
    json!({
        "id": b.id, "url": b.url, "title": b.title, "status": b.status, "progress": b.progress, "error": b.error,
        "playlist_id": b.playlist_id, "created_at": b.created_at,
        "kind": "playlist", "track_id": null, "total": items.len(),
        "completed": items.iter().filter(|e| truthy(e.get("track_id"))).count(),
        "failed": items.iter().filter(|e| truthy(e.get("error"))).count(),
        "items": items.iter().map(|e| json!({
            "title": e.get("title").cloned().unwrap_or(Value::Null), "status": e.get("status").cloned().unwrap_or(Value::Null),
            "error": e.get("error").cloned().unwrap_or(Value::Null), "track_id": e.get("track_id").cloned().unwrap_or(Value::Null),
        })).collect::<Vec<_>>(),
    })
}

// ---------- validation ----------

fn local_cover(value: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^/api/playlist-covers/[a-f0-9-]{73}\.png$").unwrap()).is_match(value)
}

fn cover(value: Option<&Value>) -> ApiResult<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) if s.chars().count() <= 2048 => {
            if local_cover(s) {
                return Ok(Some(s.clone()));
            }
            let host = s.strip_prefix("https://").map(|r| r.split(['/', '?', '#']).next().unwrap_or("")).map(|a| a.rsplit('@').next().unwrap_or(""))
                .map(|h| h.split(':').next().unwrap_or("")).unwrap_or("");
            if host.is_empty() { Err(err(422, COVER_MESSAGE)) } else { Ok(Some(s.clone())) }
        }
        _ => Err(err(422, COVER_MESSAGE)),
    }
}

fn ids(data: &Map<String, Value>, key: &str, limit: usize) -> ApiResult<Vec<String>> {
    match data.get(key) {
        Some(Value::Array(items)) if items.len() <= limit && items.iter().all(Value::is_string) => {
            Ok(items.iter().map(|v| v.as_str().unwrap().to_string()).collect())
        }
        _ => Err(err(422, CHECK_FIELDS)),
    }
}

fn playlist_name(value: Option<&Value>) -> ApiResult<String> {
    match value {
        Some(Value::String(s)) if s.chars().count() <= 120 => {
            if s.trim().is_empty() { Err(err(422, "Inserisci un nome per la playlist.")) } else { Ok(s.trim().to_string()) }
        }
        None | Some(Value::Null) => Err(err(422, "Inserisci un nome per la playlist.")),
        _ => Err(err(422, "Inserisci un nome valido.")),
    }
}

fn description(value: Option<&Value>) -> ApiResult<String> {
    match value {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) if s.chars().count() <= 1000 => Ok(s.clone()),
        _ => Err(err(422, CHECK_FIELDS)),
    }
}

fn validate_track_ids(c: &Connection, values: &[String]) -> ApiResult<()> {
    if values.iter().collect::<HashSet<_>>().len() != values.len() {
        return Err(err(400, "La lista contiene brani duplicati."));
    }
    let mut found = 0;
    for chunk in values.chunks(500) {
        let sql = format!("SELECT COUNT(*) FROM tracks WHERE id IN ({})", vec!["?"; chunk.len()].join(","));
        found += c.query_row(&sql, params_from_iter(chunk), |r| r.get::<_, i64>(0))? as usize;
    }
    if found != values.len() {
        return Err(err(400, "Uno o più brani non appartengono alla tua libreria."));
    }
    Ok(())
}

fn remove_local_cover(url: Option<&str>) {
    if let Some(url) = url.filter(|u| local_cover(u)) {
        remove_file(&app().cfg.media.join("covers").join(url.rsplit('/').next().unwrap()));
    }
}

// ---------- app ----------

fn health(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    ok(json!({"status": "ok", "database": "sqlite", "instance_id": app().cfg.instance_id, "local_desktop": true, "launch": null, "engine": "rust"}))
}

fn public_config(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let cfg = &app().cfg;
    ok(json!({
        "youtube_import_enabled": true, "max_upload_mb": MAX_UPLOAD_MB, "personal_mode": true,
        "local_desktop": true, "registration_open": false,
        "storage_path": cfg.local.display().to_string(), "media_path": cfg.media.display().to_string(),
    }))
}

fn me(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let stored: Option<String> = app().db.read(|c| Ok(c.query_row("SELECT value FROM settings WHERE key = 'profile'", [], |r| r.get(0)).optional()?))?;
    let mut profile = json!({"id": "00000000-0000-4000-8000-000000000001", "name": "La mia libreria", "email": "local-library@cass.invalid"});
    if let Some(Value::Object(extra)) = stored.and_then(|s| serde_json::from_str(&s).ok()) {
        for (k, v) in extra {
            profile[k] = v;
        }
    }
    ok(profile)
}

// ---------- tracks ----------

fn tracks(req: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let query = truncate(req.query.get("q").map(String::as_str).unwrap_or(""), 200).trim().to_lowercase();
    let rows = app().db.read(|c| Ok(query_tracks(c, "SELECT * FROM tracks ORDER BY created_at DESC", [])?))?;
    ok(Value::Array(rows.iter()
        .filter(|t| query.is_empty() || t.title.to_lowercase().contains(&query) || t.artist.to_lowercase().contains(&query))
        .map(Track::out).collect()))
}

fn upload(req: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let too_big = format!("Il file supera il limite di {MAX_UPLOAD_MB} MB.");
    let (fields, files) = req.form(MAX_UPLOAD_MB * 1024 * 1024, &too_big)?;
    let upload = files.get("file").ok_or_else(|| err(422, "Seleziona un file MP3."))?;
    if !upload.filename.to_lowercase().ends_with(".mp3") {
        return Err(err(400, "Scegli un file con estensione .mp3."));
    }
    let field = |k: &str| fields.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let (title, artist) = (field("title"), field("artist"));
    if [&title, &artist].iter().any(|v| v.as_ref().is_some_and(|v| v.chars().count() > 200)) {
        return Err(err(422, "Titolo e artista devono contenere da 1 a 200 caratteri."));
    }
    let metadata = probe_mp3(&upload.path)?;
    let digest = sha256_file(&upload.path)?;
    let tag = |k: &str| metadata.tags.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
    let stem = std::path::Path::new(&upload.filename).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let id = uid();
    let final_path = app().cfg.media.join(format!("{id}.mp3"));
    let title = truncate(&title.or_else(|| tag("title")).unwrap_or(stem), 200).trim().to_string();
    let track = Track {
        id: id.clone(),
        title: if title.is_empty() { "Senza titolo".into() } else { title },
        artist: truncate(&artist.or_else(|| tag("artist")).unwrap_or_else(|| "Artista sconosciuto".into()), 200),
        duration: metadata.duration, cover_url: None, favorite: false, source: "upload".into(), is_demo: false,
        filename: format!("{id}.mp3"), sha256: digest.clone(), youtube_id: None, created_at: now(),
    };
    let source = upload.path.clone();
    let saved = app().db.tx(|c| {
        if c.query_row("SELECT 1 FROM tracks WHERE sha256 = ?", [&digest], |_| Ok(())).optional()?.is_some() {
            return Err(err(409, "Questo MP3 è già presente nella tua libreria."));
        }
        fs::rename(&source, &final_path)?;
        track.insert(c)?;
        Ok(())
    });
    if let Err(e) = saved {
        if !source.exists() {
            remove_file(&final_path);
        }
        return Err(e);
    }
    worker::normalize_later(final_path, digest);
    Ok(Reply::Json(201, track.out()))
}

fn edit_track(req: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let data = req.body()?;
    let mut changes: Vec<(&str, Option<String>)> = Vec::new();
    for (key, label) in [("title", "un titolo"), ("artist", "un artista")] {
        if let Some(value) = data.get(key) {
            match value {
                Value::String(s) if s.chars().count() <= 200 => {
                    if s.trim().is_empty() {
                        return Err(err(422, "Titolo e artista non possono essere vuoti."));
                    }
                    changes.push((key, Some(s.trim().to_string())));
                }
                Value::Null => return Err(err(422, "Titolo e artista non possono essere vuoti.")),
                _ => return Err(err(422, format!("Inserisci {label} da 1 a 200 caratteri."))),
            }
        }
    }
    if data.contains_key("cover_url") {
        changes.push(("cover_url", cover(data.get("cover_url"))?));
    }
    let id = &g[0];
    let track = app().db.tx(|c| {
        own_track(c, id)?;
        for (key, value) in &changes {
            c.execute(&format!("UPDATE tracks SET {key} = ? WHERE id = ?"), params![value, id])?;
        }
        own_track(c, id)
    })?;
    ok(track.out())
}

fn remove_track(_: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let id = &g[0];
    let track = app().db.tx(|c| {
        let track = own_track(c, id)?;
        c.execute("DELETE FROM tracks WHERE id = ?", [id])?; // cascades to playlists and history
        let queue: Option<(String, Option<String>)> = c.query_row("SELECT track_ids_json, current_track_id FROM queue WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        if let Some((items, current)) = queue {
            let remaining: Vec<String> = serde_json::from_str::<Vec<String>>(&items).unwrap_or_default().into_iter().filter(|i| i != id).collect();
            let current = current.filter(|c| c != id);
            c.execute("UPDATE queue SET track_ids_json = ?, current_track_id = ? WHERE id = 1", params![serde_json::to_string(&remaining).unwrap(), current])?;
        }
        Ok(track)
    })?;
    remove_file(&app().cfg.media.join(&track.filename));
    remove_file(&app().cfg.media.join("normalized-v1").join(format!("{}.mp3", track.sha256)));
    ok(json!({"ok": true}))
}

fn favorite(req: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let value = req.body()?.get("favorite").and_then(Value::as_bool).ok_or_else(|| err(422, CHECK_FIELDS))?;
    let id = &g[0];
    let track = app().db.tx(|c| {
        own_track(c, id)?;
        c.execute("UPDATE tracks SET favorite = ? WHERE id = ?", params![value as i64, id])?;
        own_track(c, id)
    })?;
    ok(track.out())
}

fn audio(req: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let track = app().db.read(|c| own_track(c, &g[0]))?;
    let mut path = app().cfg.media.join(&track.filename);
    if !path.is_file() {
        return Err(err(404, "Il file audio non è disponibile. Ricarica il tuo MP3."));
    }
    if matches!(req.query.get("normalize").map(|v| v.to_lowercase()).as_deref(), Some("1" | "true" | "yes" | "on")) {
        path = media::normalized_audio(&path, &track.sha256).map_err(|e| {
            crate::log(&format!("ERROR Normalizzazione non riuscita per il brano {}: {e:?}", track.id));
            media::normalize_error(e)
        })?;
    }
    Ok(Reply::File { path, content_type: "audio/mpeg", cache: "private, no-store", etag: None })
}

fn listen(_: &mut Req, g: &[String]) -> ApiResult<Reply> {
    app().db.tx(|c| {
        own_track(c, &g[0])?;
        c.execute("INSERT INTO listens (track_id, listened_at) VALUES (?, ?)", params![g[0], now()])?;
        Ok(())
    })?;
    ok(json!({"ok": true}))
}

fn history(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let rows = app().db.read(|c| Ok(query_tracks(c,
        "SELECT t.* FROM tracks t JOIN (SELECT track_id, MAX(listened_at) AS last FROM listens GROUP BY track_id) l ON l.track_id = t.id ORDER BY l.last DESC LIMIT 100", [])?))?;
    ok(Value::Array(rows.iter().map(Track::out).collect()))
}

// ---------- playlists ----------

fn playlists(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let out = app().db.read(|c| {
        let rows = c.prepare_cached("SELECT * FROM playlists ORDER BY position, created_at")?.query_map([], playlist_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        playlists_out(c, rows)
    })?;
    ok(Value::Array(out))
}

fn create_playlist(req: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let data = req.body()?;
    let (name, text, cover) = (playlist_name(data.get("name"))?, description(data.get("description"))?, cover(data.get("cover_url"))?);
    let id = uid();
    let out = app().db.tx(|c| {
        let count: i64 = c.query_row("SELECT COUNT(*) FROM playlists", [], |r| r.get(0))?;
        if count >= 1000 {
            return Err(err(400, "Hai raggiunto il limite di 1000 playlist."));
        }
        c.execute("INSERT INTO playlists VALUES (?, ?, ?, ?, ?, ?)", params![id, name, text, cover, count, now()])?;
        playlist_out(c, &id)
    })?;
    Ok(Reply::Json(201, out))
}

fn reorder_playlists(req: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let order = ids(&req.body()?, "playlist_ids", 1000)?;
    app().db.tx(|c| {
        let existing: HashSet<String> = c.prepare("SELECT id FROM playlists")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let given: HashSet<String> = order.iter().cloned().collect();
        if given.len() != order.len() || given != existing {
            return Err(err(400, "L’ordine deve includere tutte le tue playlist una sola volta."));
        }
        for (position, id) in order.iter().enumerate() {
            c.execute("UPDATE playlists SET position = ? WHERE id = ?", params![position as i64, id])?;
        }
        Ok(())
    })?;
    ok(json!({"ok": true}))
}

fn edit_playlist(req: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let data = req.body()?;
    let mut changes: Vec<(&str, Option<String>)> = Vec::new();
    if data.contains_key("name") {
        changes.push(("name", Some(playlist_name(data.get("name"))?)));
    }
    if data.contains_key("description") {
        changes.push(("description", Some(description(data.get("description"))?)));
    }
    if data.contains_key("cover_url") {
        changes.push(("cover_url", cover(data.get("cover_url"))?));
    }
    let id = &g[0];
    let (old, out) = app().db.tx(|c| {
        let old = own_playlist(c, id)?.cover_url;
        for (key, value) in &changes {
            c.execute(&format!("UPDATE playlists SET {key} = ? WHERE id = ?"), params![value, id])?;
        }
        Ok((old, playlist_out(c, id)?))
    })?;
    if let Some((_, new)) = changes.iter().find(|(k, _)| *k == "cover_url") {
        if *new != old {
            remove_local_cover(old.as_deref());
        }
    }
    ok(out)
}

fn delete_playlist(_: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let playlist = app().db.tx(|c| {
        let p = own_playlist(c, &g[0])?;
        c.execute("DELETE FROM playlists WHERE id = ?", [&g[0]])?;
        Ok(p)
    })?;
    remove_local_cover(playlist.cover_url.as_deref());
    ok(json!({"ok": true}))
}

fn playlist_tracks(req: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let track_ids = ids(&req.body()?, "track_ids", 2000)?;
    let id = &g[0];
    let out = app().db.tx(|c| {
        own_playlist(c, id)?;
        validate_track_ids(c, &track_ids)?;
        c.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?", [id])?;
        let mut insert = c.prepare_cached("INSERT INTO playlist_tracks VALUES (?, ?, ?)")?;
        for (position, track) in track_ids.iter().enumerate() {
            insert.execute(params![id, track, position as i64])?;
        }
        playlist_out(c, id)
    })?;
    ok(out)
}

fn upload_cover(req: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let id = g[0].clone();
    app().db.read(|c| own_playlist(c, &id).map(|_| ()))?;
    let (_, files) = req.form(10 * 1024 * 1024, "La copertina deve essere inferiore a 10 MB.")?;
    let invalid = || err(400, "Scegli un’immagine JPG, PNG o WebP valida.");
    let upload = files.get("file").ok_or_else(|| err(422, "Scegli un’immagine JPG, PNG o WebP valida."))?;
    let head: Vec<u8> = fs::read(&upload.path)?.into_iter().take(12).collect();
    if !(head.starts_with(b"\x89PNG\r\n\x1a\n") || head.starts_with(b"\xff\xd8\xff") || (head.len() == 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP")) {
        return Err(invalid());
    }
    let folder = app().cfg.media.join("covers");
    fs::create_dir_all(&folder)?;
    let output = folder.join(format!("{id}-{}.png", uid()));
    let unreadable = || err(400, "Immagine non leggibile. Prova un altro file JPG, PNG o WebP.");
    let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let mut probe = command(&app().cfg.ffprobe);
    probe.args(["-v", "error", "-show_streams", "-of", "json"]).arg(&upload.path);
    let probed = match run(probe, Duration::from_secs(15)) {
        Err(e) if missing(&e) => return Err(err(503, "FFmpeg non disponibile per preparare la copertina.")),
        Err(_) => return Err(unreadable()),
        Ok(o) if !o.status.success() => return Err(unreadable()),
        Ok(o) => serde_json::from_slice::<Value>(&o.stdout).map_err(|_| unreadable())?,
    };
    let streams = probed["streams"].as_array().cloned().unwrap_or_default();
    let area = |s: &Value| s["width"].as_u64().unwrap_or(0) * s["height"].as_u64().unwrap_or(0);
    if streams.len() != 1 || !["png", "mjpeg", "webp"].contains(&streams[0]["codec_name"].as_str().unwrap_or("")) || !(1..=40_000_000).contains(&area(&streams[0])) {
        return Err(unreadable());
    }
    let mut convert = command(&app().cfg.ffmpeg);
    convert.args(["-nostdin", "-v", "error", "-y", "-i"]).arg(&upload.path)
        .args(["-frames:v", "1", "-vf", "scale=512:512:force_original_aspect_ratio=increase,crop=512:512", "-threads", "1"]).arg(&output);
    match run(convert, Duration::from_secs(30)) {
        Err(e) if missing(&e) => return Err(err(503, "FFmpeg non disponibile per preparare la copertina.")),
        Ok(o) if o.status.success() => {}
        _ => { remove_file(&output); return Err(unreadable()); }
    }
    let url = format!("/api/playlist-covers/{}", output.file_name().unwrap().to_string_lossy());
    let saved = app().db.tx(|c| {
        let old = own_playlist(c, &id)?.cover_url;
        c.execute("UPDATE playlists SET cover_url = ? WHERE id = ?", params![url, id])?;
        Ok((old, playlist_out(c, &id)?))
    });
    match saved {
        Ok((old, out)) => { remove_local_cover(old.as_deref()); ok(out) }
        Err(e) => { remove_file(&output); Err(e) }
    }
}

fn cover_file(_: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let name = &g[0];
    static R: OnceLock<Regex> = OnceLock::new();
    if !R.get_or_init(|| Regex::new(r"^[a-f0-9-]{73}\.png$").unwrap()).is_match(name) {
        return Err(err(404, "Copertina non trovata."));
    }
    app().db.read(|c| own_playlist(c, &name[..36]).map(|_| ()))?;
    let path = app().cfg.media.join("covers").join(name);
    if !path.is_file() {
        return Err(err(404, "Copertina non trovata."));
    }
    Ok(Reply::File { path, content_type: "image/png", cache: "private, max-age=86400", etag: None })
}

// ---------- queue ----------

fn get_queue(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let row: Option<(String, Option<String>)> = app().db.read(|c| Ok(c.query_row("SELECT track_ids_json, current_track_id FROM queue WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?))?;
    let (items, current) = row.map(|(i, c)| (serde_json::from_str::<Value>(&i).unwrap_or(json!([])), c)).unwrap_or((json!([]), None));
    ok(json!({"track_ids": items, "current_track_id": current}))
}

fn set_queue(req: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let data = req.body()?;
    let track_ids = ids(&data, "track_ids", 2000)?;
    let current = match data.get("current_track_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => return Err(err(422, CHECK_FIELDS)),
    };
    app().db.tx(|c| {
        validate_track_ids(c, &track_ids)?;
        if let Some(cur) = current.as_ref().filter(|c| !c.is_empty()) {
            if !track_ids.contains(cur) {
                return Err(err(400, "Il brano corrente deve appartenere alla coda."));
            }
        }
        c.execute("INSERT OR REPLACE INTO queue (id, track_ids_json, current_track_id) VALUES (1, ?, ?)", params![serde_json::to_string(&track_ids).unwrap(), current])?;
        Ok(())
    })?;
    ok(json!({"track_ids": track_ids, "current_track_id": current}))
}

// ---------- imports ----------

fn imports(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let mut items = app().db.read(|c| {
        let batches = c.prepare_cached("SELECT * FROM import_batches ORDER BY created_at DESC")?.query_map([], batch_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        let children: HashSet<String> = batches.iter().flat_map(entries).filter_map(|e| e.get("job_id").and_then(Value::as_str).map(String::from)).collect();
        let jobs = c.prepare_cached("SELECT * FROM import_jobs ORDER BY created_at DESC")?.query_map([], job_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut items: Vec<Value> = batches.iter().take(100).map(batch_out).collect();
        items.extend(jobs.iter().filter(|j| !children.contains(&j.id)).take(100).map(job_out));
        Ok(items)
    })?;
    items.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));
    items.truncate(100);
    ok(Value::Array(items))
}

fn new_batch(c: &Connection, url: &str, source: &str, title: &str, playlist_id: Option<&str>) -> ApiResult<Value> {
    let active: i64 = c.query_row(&format!("SELECT COUNT(*) FROM import_batches WHERE status IN {ACTIVE}"), [], |r| r.get(0))?;
    if active >= 5 {
        return Err(err(429, "Hai già 5 playlist in importazione. Attendi il completamento."));
    }
    let (id, stamp) = (uid(), now());
    c.execute("INSERT INTO import_batches (id, url, youtube_playlist_id, title, playlist_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![id, url, source, title, playlist_id, stamp, stamp])?;
    Ok(batch_out(&c.query_row("SELECT * FROM import_batches WHERE id = ?", [&id], batch_row)?))
}

fn create_import(req: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let url = match req.body()?.get("url") {
        Some(Value::String(s)) if (1..=2000).contains(&s.chars().count()) => s.clone(),
        _ => return Err(err(422, CHECK_FIELDS)),
    };
    let playlist_source = media::youtube_playlist_id(&url)?;
    let video = if playlist_source.is_some() { None } else { Some(media::youtube_id(&url)?) };
    let (status, result) = app().db.tx(|c| {
        if let Some(source) = &playlist_source {
            let existing = c.query_row(&format!("SELECT * FROM import_batches WHERE youtube_playlist_id = ? AND status IN {ACTIVE}"), [source], batch_row).optional()?;
            return Ok((202, match existing {
                Some(b) => batch_out(&b),
                None => new_batch(c, &format!("https://www.youtube.com/playlist?list={source}"), source, "Playlist YouTube", None)?,
            }));
        }
        let video = video.as_deref().unwrap();
        if c.query_row("SELECT 1 FROM tracks WHERE youtube_id = ?", [video], |_| Ok(())).optional()?.is_some() {
            return Err(err(409, "Questo contenuto è già nella tua libreria."));
        }
        if let Some(active) = c.query_row(&format!("SELECT * FROM import_jobs WHERE youtube_id = ? AND status IN {ACTIVE}"), [video], job_row).optional()? {
            return Ok((0, job_out(&active)));
        }
        let running: i64 = c.query_row(&format!("SELECT COUNT(*) FROM import_jobs WHERE status IN {ACTIVE}"), [], |r| r.get(0))?;
        if running >= 5 {
            return Err(err(429, "Hai già 5 importazioni in corso. Attendi il completamento."));
        }
        let (id, stamp) = (uid(), now());
        c.execute("INSERT INTO import_jobs (id, url, youtube_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
            params![id, format!("https://www.youtube.com/watch?v={video}"), video, stamp, stamp])?;
        Ok((202, job_out(&c.query_row("SELECT * FROM import_jobs WHERE id = ?", [&id], job_row)?)))
    })?;
    if status == 0 {
        return Ok(Reply::Json(202, result)); // already running: no wake needed
    }
    worker::wake();
    Ok(Reply::Json(status, result))
}

fn check_youtube_playlist(_: &mut Req, g: &[String]) -> ApiResult<Reply> {
    let id = &g[0];
    let out = app().db.tx(|c| {
        own_playlist(c, id)?;
        let source = c.query_row("SELECT * FROM import_batches WHERE playlist_id = ? ORDER BY created_at DESC LIMIT 1", [id], batch_row).optional()?
            .ok_or_else(|| err(400, "Questa playlist non è stata importata da YouTube."))?;
        match c.query_row(&format!("SELECT * FROM import_batches WHERE playlist_id = ? AND status IN {ACTIVE}"), [id], batch_row).optional()? {
            Some(active) => Ok(batch_out(&active)),
            None => new_batch(c, &source.url, &source.youtube_playlist_id, &source.title, Some(id)),
        }
    })?;
    worker::wake();
    Ok(Reply::Json(202, out))
}

// ---------- demo ----------

fn seed_demo(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    // Explicit opt-in only. These are original generated sounds, never commercial music.
    let existing = app().db.read(|c| Ok(query_tracks(c, "SELECT * FROM tracks WHERE is_demo = 1 ORDER BY created_at", [])?))?;
    if !existing.is_empty() {
        return ok(json!({"tracks": existing.iter().map(Track::out).collect::<Vec<_>>(), "message": "Gli audio dimostrativi sono già presenti."}));
    }
    let sounds = [("Dopo mezzanotte", 174.0, 261.0), ("Orbita lenta", 196.0, 294.0), ("Luce morbida", 220.0, 330.0),
        ("Notti di vetro", 146.83, 220.0), ("Marea", 130.81, 196.0), ("Frequenze gentili", 164.81, 247.0)];
    let mut created: Vec<Track> = Vec::new();
    let failed = || err(503, "Non è stato possibile creare gli audio demo: verifica FFmpeg sul server.");
    let result = (|| -> ApiResult<()> {
        for (index, (title, low, high)) in sounds.iter().enumerate() {
            let id = uid();
            let path = app().cfg.media.join(format!("{id}.mp3"));
            created.push(Track {
                id: id.clone(), title: title.to_string(), artist: "Kass Studio · audio demo".into(), duration: 0.0, cover_url: None,
                favorite: index == 0 || index == 2, source: "demo".into(), is_demo: true, filename: format!("{id}.mp3"),
                sha256: String::new(), youtube_id: None, created_at: now(),
            });
            // Slow beating pads: no sample recordings, copyrighted compositions or downloads.
            let expression = format!("0.16*sin(2*PI*{low}*t)*(0.7+0.3*sin(2*PI*0.15*t))+0.07*sin(2*PI*{high}*t)+0.03*sin(2*PI*{}*t)", low * 2.0);
            let mut c = command(&app().cfg.ffmpeg);
            c.args(["-nostdin", "-y", "-v", "error", "-f", "lavfi", "-i", &format!("aevalsrc={expression}:s=44100:d=24"),
                "-af", "afade=t=in:d=2,afade=t=out:st=21:d=3", "-ac", "2", "-codec:a", "libmp3lame", "-b:a", "128k",
                "-metadata", &format!("title={title}"), "-metadata", "artist=Kass Studio · audio demo"]).arg(&path);
            if !run(c, Duration::from_secs(30)).map(|o| o.status.success()).unwrap_or(false) {
                return Err(failed());
            }
            let last = created.last_mut().unwrap();
            last.duration = probe_mp3(&path).map_err(|_| failed())?.duration;
            last.sha256 = sha256_file(&path)?;
        }
        app().db.tx(|c| {
            for t in &created {
                t.insert(c).map_err(|_| failed())?;
            }
            for (name, text, indices) in [("Di notte", "Paesaggi sonori originali · raccolta dimostrativa", [0, 3, 1]),
                ("Concentrazione", "Frequenze lente per il tuo spazio · raccolta dimostrativa", [2, 5, 4]),
                ("Fuori dal tempo", "Una piccola pausa · raccolta dimostrativa", [4, 1, 2])] {
                let playlist = uid();
                c.execute("INSERT INTO playlists VALUES (?, ?, ?, NULL, ?, ?)", params![playlist, name, text, created.len() as i64, now()])?;
                for (position, i) in indices.iter().enumerate() {
                    c.execute("INSERT INTO playlist_tracks VALUES (?, ?, ?)", params![playlist, created[*i].id, position as i64])?;
                }
            }
            Ok(())
        })
    })();
    if result.is_err() {
        for t in &created {
            remove_file(&app().cfg.media.join(&t.filename));
        }
        return Err(failed());
    }
    ok(json!({"tracks": created.iter().map(Track::out).collect::<Vec<_>>(), "message": "Aggiunti 6 audio originali dimostrativi di 24 secondi, generati con sintesi sonora."}))
}

// ---------- now playing (OBS widget, Discord) ----------

fn number(value: Option<&Value>, default: f64, low: f64, high: f64) -> Option<f64> {
    match value {
        None => Some(default),
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite() && (low..=high).contains(v)),
        _ => None,
    }
}

fn publish(req: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let data = req.body()?;
    let track_id = match data.get("track_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.chars().count() <= 36 => Some(s.clone()),
        _ => return Err(err(422, CHECK_FIELDS)),
    };
    let playing = match data.get("playing") { None => false, Some(Value::Bool(b)) => *b, _ => return Err(err(422, CHECK_FIELDS)) };
    let (Some(position), Some(volume)) = (number(data.get("position"), 0.0, 0.0, 86400.0), number(data.get("volume"), 1.0, 0.0, 1.0)) else {
        return Err(err(422, CHECK_FIELDS));
    };
    if let Some(id) = track_id.as_deref().filter(|i| !i.is_empty()) {
        if app().db.read(|c| Ok(find_track(c, id)?))?.is_none() {
            return Err(err(404, "Brano non trovato."));
        }
    }
    *app().playback.lock().unwrap_or_else(|e| e.into_inner()) = Some(Playback { track_id, position, playing, volume, updated: Instant::now() });
    ok(json!({"ok": true}))
}

/// The track playing now, if the UI reported it in the last 8 seconds: (track, position in seconds, playing, volume).
pub fn current() -> ApiResult<Option<(Track, f64, bool, f64)>> {
    let state = app().playback.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|s| s.updated.elapsed() <= Duration::from_secs(8))
        .and_then(|s| s.track_id.clone().filter(|t| !t.is_empty()).map(|t| (t, s.position, s.playing, s.volume, s.updated)));
    let Some((id, position, playing, volume, updated)) = state else { return Ok(None) };
    let Some(track) = app().db.read(|c| Ok(find_track(c, &id)?))? else { return Ok(None) };
    let position = position + if playing { updated.elapsed().as_secs_f64() } else { 0.0 };
    Ok(Some((track, position, playing, volume)))
}

fn now_playing(_: &mut Req, _: &[String]) -> ApiResult<Reply> {
    let Some((track, position, playing, volume)) = current()? else {
        return ok(json!({"track_id": null, "playing": false, "volume": 0, "title": "Kass", "artist": "Nessun brano in riproduzione", "image": "/kass.svg", "progress_ms": 0, "duration_ms": 0}));
    };
    ok(json!({
        "track_id": track.id, "playing": playing, "volume": volume, "title": track.title, "artist": track.artist,
        "image": track.cover_url.clone().or_else(|| youtube_cover(track.youtube_id.as_deref(), None)).unwrap_or_else(|| "/kass.svg".into()),
        "progress_ms": (position.min(track.duration) * 1000.0).round() as i64, "duration_ms": (track.duration * 1000.0).round() as i64,
    }))
}

