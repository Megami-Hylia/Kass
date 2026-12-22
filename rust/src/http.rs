//! HTTP on 127.0.0.1: the built UI, the JSON API, ranged audio and streamed multipart uploads.
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::net::IpAddr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::UNIX_EPOCH;

use regex::Regex;
use serde_json::{json, Map, Value};
use tiny_http::{Header, Request, Response, Server, StatusCode};

use crate::{api, app, err, log, ApiResult, INTERNAL};

const LOCAL_ONLY: &str = "Kass è un’app locale: questa richiesta non proviene da una finestra autorizzata sul tuo PC.";
const NO_ACCOUNTS: &str = "Kass sul tuo PC non usa account, password o sessioni. La libreria viene salvata direttamente in locale.";
const ACCOUNT_PATHS: [&str; 3] = ["/api/auth/register", "/api/auth/login", "/api/auth/logout"];
pub const MAX_UPLOAD_MB: usize = 100;

pub enum Reply {
    Json(u16, Value),
    File { path: PathBuf, content_type: &'static str, cache: &'static str, etag: Option<String> },
    Redirect(String),
    NotModified(String),
}

pub fn ok(value: Value) -> ApiResult<Reply> {
    Ok(Reply::Json(200, value))
}

pub struct Upload {
    pub filename: String,
    pub path: PathBuf,
}

pub struct Req<'a> {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: &'a mut dyn Read,
    unread: usize,
    pub created: Vec<PathBuf>,
}

impl Req<'_> {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn json(&mut self) -> ApiResult<Option<Value>> {
        if self.unread > 1 << 20 {
            return Err(err(413, "Richiesta troppo grande."));
        }
        let mut raw = vec![0; self.unread];
        self.body.read_exact(&mut raw).map_err(|_| err(400, "Richiesta non valida."))?;
        self.unread = 0;
        if raw.is_empty() {
            return Ok(None);
        }
        serde_json::from_slice(&raw).map(Some).map_err(|_| err(422, api::CHECK_FIELDS))
    }

    pub fn body(&mut self) -> ApiResult<Map<String, Value>> {
        match self.json()? {
            Some(Value::Object(map)) => Ok(map),
            _ => Err(err(422, api::CHECK_FIELDS)),
        }
    }

    pub fn form(&mut self, max_file: usize, too_big: &str) -> ApiResult<(HashMap<String, String>, HashMap<String, Upload>)> {
        static BOUNDARY: OnceLock<Regex> = OnceLock::new();
        let re = BOUNDARY.get_or_init(|| Regex::new(r#"(?is)^multipart/form-data;.*?boundary="?([^";]+)"?"#).unwrap());
        let content_type = self.header("content-type").unwrap_or("").to_string();
        let boundary = match re.captures(&content_type) {
            Some(c) if self.unread > 0 => c[1].as_bytes().to_vec(),
            _ => return Err(err(422, "Seleziona un file da caricare.")),
        };
        let length = std::mem::take(&mut self.unread);
        let media = app().cfg.media.clone();
        parse_multipart(&mut *self.body, length, &boundary, &media, max_file, too_big, &mut self.created)
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(haystack, needle)
}

/// Streams a multipart/form-data body: text fields stay in memory, files are written to `directory`.
pub fn parse_multipart(
    body: &mut dyn Read, length: usize, boundary: &[u8], directory: &Path, max_file: usize, too_big: &str, created: &mut Vec<PathBuf>,
) -> ApiResult<(HashMap<String, String>, HashMap<String, Upload>)> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    static FILENAME: OnceLock<Regex> = OnceLock::new();
    let name_re = NAME.get_or_init(|| Regex::new(r#";\s*name="([^"]*)""#).unwrap());
    let file_re = FILENAME.get_or_init(|| Regex::new(r#";\s*filename="([^"]*)""#).unwrap());
    let delimiter = [b"\r\n--".as_slice(), boundary].concat();
    let mut fields = HashMap::new();
    let mut files = HashMap::new();
    let mut buffer = b"\r\n".to_vec(); // the leading CRLF makes the first boundary look like the others
    let mut remaining = length;
    let mut chunk = vec![0u8; 1 << 16];
    let mut more = |buffer: &mut Vec<u8>, remaining: &mut usize| -> ApiResult<()> {
        if *remaining == 0 {
            return Err(err(400, "Caricamento incompleto. Riprova."));
        }
        let want = chunk.len().min(*remaining);
        let n = body.read(&mut chunk[..want]).map_err(|_| err(400, "Caricamento interrotto."))?;
        if n == 0 {
            return Err(err(400, "Caricamento interrotto."));
        }
        *remaining -= n;
        buffer.extend_from_slice(&chunk[..n]);
        Ok(())
    };
    loop {
        if let Some(i) = find(&buffer, &delimiter) {
            buffer.drain(..i + delimiter.len());
            break;
        }
        let keep = buffer.len().saturating_sub(delimiter.len());
        buffer.drain(..keep);
        more(&mut buffer, &mut remaining)?;
    }
    loop {
        while buffer.len() < 2 {
            more(&mut buffer, &mut remaining)?;
        }
        if buffer.starts_with(b"--") {
            break;
        }
        let end = loop {
            if let Some(end) = find(&buffer, b"\r\n\r\n") {
                break end;
            }
            if buffer.len() > 16384 {
                return Err(err(400, "Richiesta non valida."));
            }
            more(&mut buffer, &mut remaining)?;
        };
        let headers = String::from_utf8_lossy(&buffer[..end]).into_owned();
        buffer.drain(..end + 4);
        let name = name_re.captures(&headers).map(|c| c[1].to_string());
        let filename = file_re.captures(&headers).map(|c| c[1].to_string());
        let (mut sink, limit, message): (Box<dyn io::Write>, usize, &str) = if filename.is_some() {
            let path = directory.join(format!("{}.upload", crate::uid()));
            created.push(path.clone());
            (Box::new(io::BufWriter::new(File::create(&path)?)), max_file, too_big)
        } else {
            (Box::new(Vec::new()), 65536, "Richiesta non valida.")
        };
        let mut text = Vec::new();
        let mut size = 0;
        loop {
            let index = find(&buffer, &delimiter);
            let cut = index.unwrap_or_else(|| (buffer.len() + 1).saturating_sub(delimiter.len()));
            size += cut;
            if size > limit {
                return Err(err(413, message));
            }
            if filename.is_some() {
                sink.write_all(&buffer[..cut])?;
            } else {
                text.extend_from_slice(&buffer[..cut]);
            }
            buffer.drain(..cut);
            if index.is_some() {
                buffer.drain(..delimiter.len());
                break;
            }
            more(&mut buffer, &mut remaining)?;
        }
        sink.flush()?;
        drop(sink);
        match (name, filename) {
            (Some(name), Some(filename)) => {
                files.insert(name, Upload { filename, path: created.last().unwrap().clone() });
            }
            (Some(name), None) => {
                fields.insert(name, String::from_utf8_lossy(&text).into_owned());
            }
            _ => {}
        }
    }
    while remaining > 0 {
        // epilogue: consume it so the next keep-alive request starts cleanly
        let want = chunk_len(remaining);
        let mut sink = vec![0u8; want];
        match body.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(n) => remaining -= n,
        }
    }
    Ok((fields, files))
}

fn chunk_len(remaining: usize) -> usize {
    remaining.min(1 << 16)
}

// ---------- server ----------

pub fn serve(server: Server) {
    let server = Arc::new(server);
    for i in 0..16 {
        let server = server.clone();
        thread::Builder::new().name(format!("kass-http-{i}")).spawn(move || {
            while let Ok(request) = server.recv() {
                handle(request);
            }
        }).expect("thread HTTP");
    }
}

pub fn percent_decode(value: &str, plus: bool) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(a), Some(b)) => { out.push(a * 16 + b); i += 3; continue; }
                    _ => out.push(b'%'),
                }
            }
            b'+' if plus => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn handle(mut request: Request) {
    let method = request.method().as_str().to_ascii_uppercase();
    let url = request.url().to_string();
    let headers: HashMap<String, String> = request.headers().iter()
        .map(|h| (h.field.as_str().as_str().to_ascii_lowercase(), h.value.as_str().to_string()))
        .collect();
    let local = matches!(request.remote_addr().map(|a| a.ip()), Some(IpAddr::V4(ip)) if ip.is_loopback());
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let query: HashMap<String, String> = query.split('&').filter(|p| !p.is_empty())
        .map(|p| { let (k, v) = p.split_once('=').unwrap_or((p, "")); (percent_decode(k, true), percent_decode(v, true)) })
        .collect();
    let unread = request.body_length().unwrap_or(0);
    let path = path.to_string();
    let (reply, created) = {
        let mut req = Req { method: method.clone(), path: path.clone(), query, headers, body: request.as_reader(), unread, created: Vec::new() };
        let result = catch_unwind(AssertUnwindSafe(|| respond(&mut req, local))).unwrap_or_else(|_| {
            log(&format!("ERROR Richiesta non riuscita: {method} {path}"));
            Err(err(500, INTERNAL))
        });
        (result, std::mem::take(&mut req.created))
    };
    let reply = reply.unwrap_or_else(|e| Reply::Json(e.status, json!({"detail": e.detail})));
    let range = request.headers().iter().find(|h| h.field.equiv("Range")).map(|h| h.value.as_str().to_string());
    send(request, reply, range.as_deref());
    for leftover in created {
        let _ = fs::remove_file(leftover);
    }
}

fn respond(req: &mut Req, local: bool) -> ApiResult<Reply> {
    if let Some((status, detail)) = refusal(req, local) {
        return Err(err(status, detail));
    }
    let path = req.path.clone();
    if path == "/api" || path.starts_with("/api/") {
        dispatch(req, &path)
    } else if req.method == "GET" || req.method == "HEAD" {
        send_static(req, &path)
    } else {
        Err(err(405, "Metodo non consentito."))
    }
}

fn allowed_hosts() -> [String; 2] {
    let port = app().cfg.port;
    [format!("127.0.0.1:{port}"), format!("localhost:{port}")]
}

fn refusal(req: &Req, local: bool) -> Option<(u16, &'static str)> {
    let hosts = allowed_hosts();
    let origin = req.header("origin");
    let cross_site = req.header("sec-fetch-site").map(|s| s.eq_ignore_ascii_case("cross-site")).unwrap_or(false);
    let foreign = origin.map(|o| !hosts.iter().any(|h| o.trim_end_matches('/') == format!("http://{h}"))).unwrap_or(false);
    if !local {
        return Some((403, LOCAL_ONLY));
    }
    let path = req.path.as_str();
    if path == "/api" || path.starts_with("/api/") {
        // The Host check stops DNS rebinding: only the app window and the OBS widget reach the API.
        let host = req.header("host").unwrap_or("").to_ascii_lowercase();
        if !hosts.contains(&host) || foreign || cross_site {
            return Some((403, LOCAL_ONLY));
        }
        if ACCOUNT_PATHS.contains(&path) || (path == "/api/auth/me" && req.method != "GET" && req.method != "HEAD") {
            return Some((403, NO_ACCOUNTS));
        }
    }
    if matches!(req.method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE") {
        if foreign || cross_site {
            return Some((403, "Richiesta da un’origine non autorizzata."));
        }
        if req.unread > (MAX_UPLOAD_MB + 1) * 1024 * 1024 {
            return Some((413, "Il file supera il limite di 100 MB."));
        }
    }
    None
}

fn dispatch(req: &mut Req, path: &str) -> ApiResult<Reply> {
    let method = if req.method == "HEAD" { "GET".to_string() } else { req.method.clone() };
    let mut other_method = false;
    for (route_method, pattern, handler) in api::routes() {
        let Some(captures) = pattern.captures(path) else { continue };
        if *route_method != method {
            other_method = true;
            continue;
        }
        let groups: Vec<String> = captures.iter().skip(1).map(|g| percent_decode(g.map(|m| m.as_str()).unwrap_or(""), false)).collect();
        return handler(req, &groups);
    }
    Err(if other_method { err(405, "Metodo non consentito.") } else { err(404, "Endpoint API non trovato.") })
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("json") => "application/json",
        Some("webp") => "image/webp",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        Some("mp3") => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

fn send_static(req: &Req, path: &str) -> ApiResult<Reply> {
    let relative = PathBuf::from(percent_decode(path, false).trim_start_matches('/'));
    if relative.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(err(404, "Pagina non trovata."));
    }
    let mut target = app().cfg.frontend.join(&relative);
    if target.is_dir() {
        if !path.ends_with('/') {
            return Ok(Reply::Redirect(format!("{path}/")));
        }
        target = target.join("index.html");
    }
    let meta = fs::metadata(&target).ok().filter(|m| m.is_file()).ok_or_else(|| err(404, "Pagina non trovata."))?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let etag = format!("\"{mtime:x}-{:x}\"", meta.len());
    if req.header("if-none-match") == Some(etag.as_str()) {
        return Ok(Reply::NotModified(etag));
    }
    // no-cache = revalidate with the ETag: the WebView reuses its cache and compiled scripts.
    Ok(Reply::File { content_type: content_type(&target), path: target, cache: "no-cache", etag: Some(etag) })
}

/// FILE_SHARE_DELETE on Windows: a track can be deleted while the player is still streaming it.
pub fn open_shared(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(7);
    }
    options.open(path)
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("header")
}

fn send(request: Request, reply: Reply, range: Option<&str>) {
    let mut headers = vec![header("X-Content-Type-Options", "nosniff"), header("Referrer-Policy", "strict-origin-when-cross-origin")];
    let result = match reply {
        Reply::Json(status, value) => {
            let data = serde_json::to_vec(&value).unwrap_or_default();
            headers.push(header("Content-Type", "application/json"));
            headers.push(header("Cache-Control", "no-store"));
            let len = data.len();
            request.respond(Response::new(StatusCode(status), headers, Cursor::new(data), Some(len), None))
        }
        Reply::Redirect(location) => {
            headers.push(header("Location", &location));
            request.respond(Response::new(StatusCode(307), headers, io::empty(), Some(0), None))
        }
        Reply::NotModified(etag) => {
            headers.push(header("ETag", &etag));
            headers.push(header("Cache-Control", "no-cache"));
            request.respond(Response::new(StatusCode(304), headers, io::empty(), None, None))
        }
        Reply::File { path, content_type, cache, etag } => {
            let Ok(mut file) = open_shared(&path) else {
                let data = serde_json::to_vec(&json!({"detail": "File non disponibile."})).unwrap_or_default();
                let len = data.len();
                headers.push(header("Content-Type", "application/json"));
                let _ = request.respond(Response::new(StatusCode(404), headers, Cursor::new(data), Some(len), None));
                return;
            };
            let size = file.metadata().map(|m| m.len() as i64).unwrap_or(0);
            let (mut start, mut end, mut status) = (0i64, size - 1, 200);
            static RANGE: OnceLock<Regex> = OnceLock::new();
            let re = RANGE.get_or_init(|| Regex::new(r"^bytes=(\d*)-(\d*)$").unwrap());
            if let Some(c) = range.and_then(|r| re.captures(r.trim())) {
                let (a, b) = (&c[1], &c[2]);
                if !(a.is_empty() && b.is_empty()) {
                    if !a.is_empty() {
                        start = a.parse().unwrap_or(i64::MAX);
                        end = if b.is_empty() { size - 1 } else { b.parse().unwrap_or(i64::MAX) }.min(size - 1);
                    } else {
                        start = (size - b.parse::<i64>().unwrap_or(0)).max(0);
                    }
                    if start > end {
                        headers.push(header("Content-Range", &format!("bytes */{size}")));
                        let _ = request.respond(Response::new(StatusCode(416), headers, io::empty(), Some(0), None));
                        return;
                    }
                    status = 206;
                }
            }
            headers.push(header("Content-Type", content_type));
            headers.push(header("Cache-Control", cache));
            headers.push(header("Accept-Ranges", "bytes"));
            if let Some(etag) = etag {
                headers.push(header("ETag", &etag));
            }
            if status == 206 {
                headers.push(header("Content-Range", &format!("bytes {start}-{end}/{size}")));
            }
            let len = (end - start + 1).max(0) as u64;
            if file.seek(SeekFrom::Start(start.max(0) as u64)).is_err() {
                return;
            }
            request.respond(Response::new(StatusCode(status), headers, file.take(len), Some(len as usize), None))
        }
    };
    if let Err(e) = result {
        if !matches!(e.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted) {
            log(&format!("WARNING Risposta non inviata: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_streams_files_and_fields() {
        let dir = std::env::temp_dir().join(format!("kass-test-{}", crate::uid()));
        fs::create_dir_all(&dir).unwrap();
        let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut body = Vec::new();
        body.extend_from_slice(b"--XyZ\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nCiao \xc3\xa8\r\n");
        body.extend_from_slice(b"--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.mp3\"\r\nContent-Type: audio/mpeg\r\n\r\n");
        body.extend_from_slice(&payload);
        body.extend_from_slice(b"\r\n--XyZ--\r\n");
        let mut created = Vec::new();
        let len = body.len();
        let (fields, files) = parse_multipart(&mut Cursor::new(body), len, b"XyZ", &dir, 1 << 20, "big", &mut created).unwrap();
        assert_eq!(fields["title"], "Ciao è");
        assert_eq!(files["file"].filename, "a.mp3");
        assert_eq!(fs::read(&files["file"].path).unwrap(), payload);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decodes_percent_and_plus() {
        assert_eq!(percent_decode("a%20b+c%C3%A8", true), "a b cè");
        assert_eq!(percent_decode("a+b%2", false), "a+b%2");
    }
}
