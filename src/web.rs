//! A small local web page for the live player: play/stop, a section
//! timeline with a playhead, the current source with an Apply button, and
//! any errors. Dependency free: a minimal HTTP/1.1 server on 127.0.0.1.

use crate::live::LivePlayer;
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 7878;

/// Connections served at once; more are turned away with 503 until one closes.
const MAX_CONNECTIONS: usize = 16;
/// How long a client has to send its whole request (headers and body), however it trickles in.
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
/// Request line and headers together.
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// A request body: a song's source. A recorded take may be larger.
const MAX_BODY_BYTES: usize = 1 << 20;
const MAX_TAKE_BYTES: usize = 32 << 20;

/// A melody recorded on the page: mono audio, and where the song was when it started.
#[derive(Clone)]
pub struct Take {
    pub id: u64,
    pub samples: Vec<f32>,
    pub rate: u32,
    /// Seconds into the song when the recording started, when the song played along.
    pub song_position: Option<f64>,
}

/// A take asked for from chat: the page shows `prompt` until the person records.
#[derive(Clone)]
struct Request {
    id: u64,
    prompt: String,
    play_along: bool,
}

struct Takes {
    request: Option<Request>,
    latest: Option<Take>,
    /// The latest take answered a request that nobody has collected yet (the wait for it
    /// ran out before the person recorded).
    unclaimed: bool,
    /// The prompt of the last request.
    asked_for: Option<String>,
    next_id: u64,
    /// When the page last asked for the player's state (it does five times a second).
    page_seen: Option<Instant>,
}

/// Takes recorded on the page, handed to whoever asked for them (the MCP server's
/// record_melody).
pub struct Recorder {
    takes: Mutex<Takes>,
    arrived: Condvar,
}

pub static RECORDER: Recorder = Recorder {
    takes: Mutex::new(Takes { request: None, latest: None, unclaimed: false, asked_for: None, next_id: 1, page_seen: None }),
    arrived: Condvar::new(),
};

impl Recorder {
    fn lock(&self) -> std::sync::MutexGuard<'_, Takes> {
        self.takes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the page for a take: it shows `prompt` and, with `play_along`, plays the song
    /// while recording. Returns the take's id, for [`Recorder::wait`].
    /// Asking again with the same prompt keeps waiting for the same take, so a take recorded
    /// after an earlier wait ran out is not lost.
    pub fn ask(&self, prompt: &str, play_along: bool) -> u64 {
        let mut t = self.lock();
        if let Some(r) = t.request.as_mut().filter(|r| r.prompt == prompt) {
            r.play_along = play_along;
            return r.id;
        }
        if t.unclaimed && t.asked_for.as_deref() == Some(prompt) {
            if let Some(take) = &t.latest {
                return take.id;
            }
        }
        let id = t.next_id;
        t.next_id += 1;
        t.request = Some(Request { id, prompt: prompt.to_string(), play_along });
        t.asked_for = Some(prompt.to_string());
        id
    }

    /// Wait up to `timeout` for take `id`.
    pub fn wait(&self, id: u64, timeout: Duration) -> Option<Take> {
        let guard = self.lock();
        let (guard, _) = self
            .arrived
            .wait_timeout_while(guard, timeout, |t| t.latest.as_ref().is_none_or(|take| take.id != id))
            .unwrap_or_else(PoisonError::into_inner);
        let mut guard = guard;
        let take = guard.latest.clone().filter(|take| take.id == id);
        if take.is_some() {
            guard.unclaimed = false;
        }
        take
    }

    /// The last take recorded, asked for or not.
    pub fn latest(&self) -> Option<Take> {
        self.lock().latest.clone()
    }

    /// Whether the page is open in a browser (it asked for the state in the last few seconds).
    pub fn page_open(&self) -> bool {
        self.lock().page_seen.is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }

    fn seen(&self) {
        self.lock().page_seen = Some(Instant::now());
    }

    fn deliver(&self, samples: Vec<f32>, rate: u32, song_position: Option<f64>) -> u64 {
        let mut t = self.lock();
        let asked = t.request.take();
        t.unclaimed = asked.is_some();
        let id = match asked {
            Some(r) => r.id,
            None => {
                t.next_id += 1;
                t.next_id - 1
            }
        };
        t.latest = Some(Take { id, samples, rate, song_position });
        self.arrived.notify_all();
        id
    }

    fn state(&self) -> serde_json::Value {
        let t = self.lock();
        match &t.request {
            Some(r) => json!({"armed": true, "id": r.id, "prompt": r.prompt, "play_along": r.play_along}),
            None => json!({"armed": false, "last": t.latest.as_ref().map(|k| k.id)}),
        }
    }
}

/// Where takes are kept when nobody chose a file: a folder this process made for itself
/// (only its owner can open it), so another user of the machine cannot plant or read one.
pub fn takes_folder() -> Result<std::path::PathBuf, String> {
    static FOLDER: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    if let Some(dir) = FOLDER.get() {
        return Ok(dir.clone());
    }
    let base = std::env::temp_dir();
    for n in 0..100 {
        let dir = base.join(format!("salt-takes-{}-{}", std::process::id(), n));
        // Only unix sets the mode (Windows folders in the user's temp are private already).
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(FOLDER.get_or_init(|| dir).clone()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create {}: {}", dir.display(), e)),
        }
    }
    Err(format!("cannot make a folder for takes in {}", base.display()))
}

/// Write a take as a 16-bit mono WAV. An existing file is replaced only with `overwrite`.
pub fn write_take(take: &Take, path: &std::path::Path, overwrite: bool) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
    }
    let data = take.samples.len() * 2;
    let mut bytes = Vec::with_capacity(44 + data);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&take.rate.to_le_bytes());
    bytes.extend_from_slice(&(take.rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(data as u32).to_le_bytes());
    for v in &take.samples {
        bytes.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    write_file(path, &bytes, overwrite)
}

/// Refuses a path whose last part is a symbolic link: a link named like a song file can point
/// at any file, and writing through it would replace (or create) that file instead.
pub fn not_a_link(path: &std::path::Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(format!("{} is a symbolic link; salt writes only to plain files", path.display())),
        _ => Ok(()),
    }
}

/// Writes a file salt was asked to write, never through a symbolic link. Without `overwrite`
/// only a new file is made: nothing that is there (a dangling link included) is replaced.
pub fn write_file(path: &std::path::Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
    crate::music::save_file(path, overwrite, |file| file.write_all(bytes))
}

/// Reads a request until one deadline for all of it, not a timeout for each read: a client
/// that sends a byte every few seconds cannot hold a connection (and its thread) for long.
pub struct Deadline {
    stream: TcpStream,
    until: Instant,
}

impl Deadline {
    pub fn new(stream: TcpStream, within: Duration) -> Deadline {
        Deadline { stream, until: Instant::now() + within }
    }
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the request took too long"));
        }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buf)
    }
}

/// Counts the connections being served, so a server turns away more than it can hold.
pub struct Connections {
    open: Arc<AtomicUsize>,
    most: usize,
}

/// One connection being served; dropping it (the request done, or its thread never started)
/// frees the place.
pub struct Slot(Arc<AtomicUsize>);

impl Connections {
    pub fn new(most: usize) -> Connections {
        Connections { open: Arc::new(AtomicUsize::new(0)), most }
    }

    /// A place for one more connection, or None when the server is full. Called from the one
    /// thread that accepts connections, so the count cannot change between the check and the add.
    pub fn take(&self) -> Option<Slot> {
        if self.open.load(Ordering::SeqCst) >= self.most {
            return None;
        }
        self.open.fetch_add(1, Ordering::SeqCst);
        Some(Slot(self.open.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Start the web page in a background thread; returns its URL.
pub fn serve(player: Arc<LivePlayer>, port: Option<u16>) -> Result<String, String> {
    let first = port.or_else(|| std::env::var("SALT_PORT").ok().and_then(|p| p.parse().ok())).unwrap_or(DEFAULT_PORT);
    let mut last_error = String::new();
    for candidate in first..first.saturating_add(20) {
        match TcpListener::bind(("127.0.0.1", candidate)) {
            Ok(listener) => {
                std::thread::Builder::new()
                    .name("salt-web".into())
                    .spawn(move || {
                        let connections = Connections::new(MAX_CONNECTIONS);
                        for mut stream in listener.incoming().flatten() {
                            let Some(slot) = connections.take() else {
                                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                                let _ = respond(&mut stream, "503 Service Unavailable", "text/plain", "busy");
                                continue;
                            };
                            let player = player.clone();
                            // A thread that cannot start drops the connection and its slot.
                            let _ = std::thread::Builder::new().name("salt-web-request".into()).spawn(move || {
                                let _slot = slot;
                                let _ = handle(stream, &player, candidate);
                            });
                        }
                    })
                    .map_err(|e| e.to_string())?;
                return Ok(format!("http://127.0.0.1:{}/", candidate));
            }
            Err(e) => last_error = e.to_string(),
        }
    }
    Err(format!("no free port from {}: {}", first, last_error))
}

/// Whether a request may be served. Only the page itself may use the player: the Host must be
/// exactly this server (a page on another name that resolves here, DNS rebinding, is refused),
/// and a POST must carry `X-Salt: 1`, a header another site's page cannot send without a CORS
/// preflight this server never answers, and no foreign `Origin`. A GET of `/api/` must not come
/// from another site either (an `<img>` there could otherwise tell the server the page is open).
fn allowed(method: &str, path: &str, host: Option<&str>, origin: Option<&str>, site: Option<&str>, x_salt: bool, port: u16) -> bool {
    let ours = |h: &str| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}");
    let host_ok = host.is_some_and(ours);
    let origin_ok = origin.is_none_or(|o| o.strip_prefix("http://").is_some_and(ours));
    let site_ok = site.is_none_or(|s| s != "cross-site" && s != "same-site");
    host_ok
        && match method {
            "GET" => !path.starts_with("/api/") || (origin_ok && site_ok),
            _ => x_salt && origin_ok && site_ok,
        }
}

fn handle(stream: TcpStream, player: &LivePlayer, port: u16) -> std::io::Result<()> {
    stream.set_write_timeout(Some(REQUEST_DEADLINE))?;
    let mut reader = BufReader::new(Deadline::new(stream.try_clone()?, REQUEST_DEADLINE)).take(MAX_HEADER_BYTES as u64);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    let (mut host, mut origin, mut site, mut x_salt) = (None, None, None, false);
    let mut complete = false;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            break;
        }
        if header == "\r\n" || header == "\n" {
            complete = true;
            break;
        }
        let lower = header.to_ascii_lowercase();
        let (name, value) = lower.split_once(':').map(|(n, v)| (n.trim(), v.trim())).unwrap_or(("", ""));
        match name {
            "content-length" => content_length = value.parse().unwrap_or(0),
            "host" => host = Some(value.to_string()),
            "origin" => origin = Some(value.to_string()),
            "sec-fetch-site" => site = Some(value.to_string()),
            "x-salt" => x_salt = value == "1",
            _ => {}
        }
    }
    let mut out = stream;
    if !complete {
        return respond(&mut out, "431 Request Header Fields Too Large", "text/plain", "headers too large");
    }
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    if !allowed(&method, path, host.as_deref(), origin.as_deref(), site.as_deref(), x_salt, port) {
        return respond(&mut out, "403 Forbidden", "text/plain", "forbidden");
    }
    let limit = if path == "/api/take" { MAX_TAKE_BYTES } else { MAX_BODY_BYTES };
    if content_length > limit {
        return respond(&mut out, "413 Payload Too Large", "text/plain", "too large");
    }
    let mut reader = reader.into_inner();
    let mut raw = vec![0u8; content_length];
    reader.read_exact(&mut raw)?;
    let body = if path == "/api/take" { String::new() } else { String::from_utf8_lossy(&raw).to_string() };
    let param = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| percent_decode(v));

    match (method.as_str(), path) {
        ("GET", "/") => respond(&mut out, "200 OK", "text/html; charset=utf-8", PAGE),
        ("GET", "/api/state") => {
            // Only the page's own polls (with X-Salt, which another site's page cannot send)
            // say the page is open, so record_melody knows someone can press record.
            if x_salt {
                RECORDER.seen();
            }
            respond(&mut out, "200 OK", "application/json", &state_json(player))
        }
        ("POST", "/api/record/start") => {
            // The page is about to record: with play=1 the song starts where it stands.
            if param("play").as_deref() == Some("1") {
                player.play();
            }
            let s = player.status();
            respond(&mut out, "200 OK", "application/json", &json!({"position": s.position, "playing": s.playing}).to_string())
        }
        ("POST", "/api/take") => {
            // 16-bit little-endian mono samples at `rate`.
            let Some(rate) = param("rate").and_then(|r| r.parse::<u32>().ok()).filter(|r| (8_000..=192_000).contains(r)) else {
                return respond(&mut out, "400 Bad Request", "text/plain", "rate missing");
            };
            let samples: Vec<f32> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
            if samples.len() < rate as usize / 2 {
                return respond(&mut out, "400 Bad Request", "text/plain", "That take is under half a second: record a little longer.");
            }
            // Where the song was: a time in it, so a day at most.
            let position = param("position").and_then(|p| p.parse::<f64>().ok()).filter(|p| (0.0..=86_400.0).contains(p));
            let id = RECORDER.deliver(samples, rate, position);
            respond(&mut out, "200 OK", "application/json", &json!({"id": id}).to_string())
        }
        ("POST", "/api/play") => {
            player.play();
            respond(&mut out, "200 OK", "application/json", &state_json(player))
        }
        ("POST", "/api/stop") => {
            player.stop();
            respond(&mut out, "200 OK", "application/json", &state_json(player))
        }
        ("POST", "/api/restart") => {
            player.restart();
            player.play();
            respond(&mut out, "200 OK", "application/json", &state_json(player))
        }
        ("POST", "/api/seek") => {
            for pair in query.split('&') {
                match pair.split_once('=') {
                    Some(("section", name)) => {
                        player.seek_section(&percent_decode(name));
                    }
                    Some(("t", t)) => player.seek(t.parse().unwrap_or(0.0)),
                    _ => {}
                }
            }
            respond(&mut out, "200 OK", "application/json", &state_json(player))
        }
        ("POST", "/api/source") => {
            let path = player.info().path;
            let compiled = player.load(&body, path.as_deref(), false);
            if compiled.ok() {
                if let Some(p) = &path {
                    // Keep the file the song came from in sync with the page.
                    let _ = write_file(p, body.as_bytes(), true);
                    player.load(&body, Some(p), false);
                }
            }
            respond(&mut out, "200 OK", "application/json", &state_json(player))
        }
        ("POST", "/api/realtime") => {
            player.set_realtime(query.contains("on=1"));
            respond(&mut out, "200 OK", "application/json", &state_json(player))
        }
        ("POST", "/api/control") => match control(player, query) {
            Ok(()) => respond(&mut out, "200 OK", "application/json", &state_json(player)),
            Err(e) => respond(&mut out, "400 Bad Request", "text/plain", &e),
        },
        _ => respond(&mut out, "404 Not Found", "text/plain", "not found"),
    }
}

/// A live control (real-time mode): `speed=1.1`, `transpose=3`, `volume=0.8`, or for a
/// track `track=bass&gain=0.5`, `&mute=1`, `&solo=1`, `&instrument=vibes_` (`own` for its own).
fn control(player: &LivePlayer, query: &str) -> Result<(), String> {
    let rt = player.realtime().ok_or("Real-time mode is off")?;
    let pairs: Vec<(String, String)> =
        query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), percent_decode(v))).collect();
    let get = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let number = |v: String| v.parse::<f64>().map_err(|_| format!("'{}' is not a number", v));
    if let Some(v) = get("speed") {
        rt.set_speed(number(v)?);
    }
    if let Some(v) = get("transpose") {
        rt.set_transpose(number(v)?.round() as i32);
    }
    if let Some(track) = get("track") {
        if let Some(v) = get("gain") {
            rt.set_gain(&track, number(v)? as f32, 0.05)?;
        }
        if let Some(v) = get("mute") {
            rt.mute(&track, v == "1")?;
        }
        if let Some(v) = get("solo") {
            rt.solo(&track, v == "1")?;
        }
        if let Some(v) = get("instrument") {
            rt.set_instrument(&track, (v != "own").then_some(v.as_str()))?;
        }
    }
    Ok(())
}

/// Headers on every answer: no other site may show the page in a frame (and trick clicks on it).
pub const FRAME_HEADERS: &str = "X-Frame-Options: DENY\r\nContent-Security-Policy: frame-ancestors 'none'\r\n";

fn respond(out: &mut TcpStream, status: &str, content_type: &str, body: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}Connection: close\r\n\r\n{}",
        status,
        content_type,
        body.len(),
        FRAME_HEADERS,
        body
    )?;
    out.flush()
}

pub fn state_json(player: &LivePlayer) -> String {
    let s = player.status();
    json!({
        "playing": s.playing,
        "position": s.position,
        "duration": s.duration,
        "section": s.section,
        "sections": s.sections.iter().map(|(n, a, b)| json!({"name": n, "start": a, "end": b})).collect::<Vec<_>>(),
        "version": s.info.version,
        "path": s.info.path.as_ref().map(|p| p.display().to_string()),
        "source": s.info.source,
        "summary": s.info.summary,
        "errors": s.info.errors,
        "warnings": s.info.warnings,
        "realtime": realtime_json(player),
        "record": RECORDER.state(),
    })
    .to_string()
}

fn realtime_json(player: &LivePlayer) -> serde_json::Value {
    let Some(rt) = player.realtime() else {
        return json!({ "on": player.realtime_on(), "ready": false });
    };
    let (speed, transpose) = rt.speed_and_transpose();
    let status = rt.status();
    json!({
        "on": true,
        "ready": true,
        "speed": speed,
        "transpose": transpose,
        "underruns": status.underruns,
        "instruments": rt.instruments(),
        "tracks": rt.track_settings().into_iter().map(|(name, t)| json!({
            "name": name,
            "drum": rt.is_drum(&name),
            "gain": t.gain,
            "muted": t.muted,
            "soloed": t.soloed,
            "instrument": t.instrument,
        })).collect::<Vec<_>>(),
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

const PAGE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>salt live player</title>
<style>
  :root { --bg:#15131d; --panel:#1f1c2b; --line:#34304a; --text:#e9e6f5; --dim:#9b96b5; --accent:#c9a54a; --err:#ff7a7a; --warn:#f0c674; }
  * { box-sizing: border-box; }
  body { margin:0; font:14px/1.45 system-ui, -apple-system, Segoe UI, sans-serif; background:var(--bg); color:var(--text); }
  header { display:flex; align-items:center; gap:14px; padding:14px 18px; border-bottom:1px solid var(--line); }
  h1 { font-size:15px; margin:0; font-weight:600; letter-spacing:.02em; }
  #file { color:var(--dim); font-size:13px; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  main { padding:16px 18px; display:grid; gap:14px; }
  .controls { display:flex; align-items:center; gap:10px; flex-wrap:wrap; }
  button { font:inherit; color:var(--text); background:var(--panel); border:1px solid var(--line); border-radius:8px; padding:7px 14px; cursor:pointer; }
  button:hover { border-color:var(--accent); }
  #toggle { min-width:96px; font-weight:600; background:var(--accent); color:#1a1608; border-color:var(--accent); }
  #status { color:var(--dim); font-variant-numeric: tabular-nums; }
  #timeline { position:relative; height:46px; background:var(--panel); border:1px solid var(--line); border-radius:8px; overflow:hidden; }
  .seg { position:absolute; top:0; bottom:0; border-right:1px solid var(--line); padding:5px 7px; font-size:12px; color:var(--dim); cursor:pointer; overflow:hidden; white-space:nowrap; }
  .seg.active { background:rgba(201,165,74,.16); color:var(--text); }
  .seg:hover { background:rgba(255,255,255,.05); }
  #head { position:absolute; top:0; bottom:0; width:2px; background:var(--accent); pointer-events:none; }
  .box { background:var(--panel); border:1px solid var(--line); border-radius:8px; padding:10px 12px; white-space:pre-wrap; font:12.5px/1.45 ui-monospace, SFMono-Regular, Menlo, monospace; }
  #errors { border-color:var(--err); color:var(--err); }
  #warnings { border-color:var(--warn); color:var(--warn); }
  textarea { width:100%; min-height:360px; resize:vertical; background:var(--panel); color:var(--text); border:1px solid var(--line); border-radius:8px; padding:10px 12px; font:13px/1.5 ui-monospace, SFMono-Regular, Menlo, monospace; tab-size:2; }
  .row { display:flex; gap:10px; align-items:center; }
  .hint { color:var(--dim); font-size:12px; }
  [hidden] { display:none !important; }
  #live { background:var(--panel); border:1px solid var(--line); border-radius:8px; padding:10px 12px; display:grid; gap:10px; }
  #live label { display:flex; gap:7px; align-items:center; cursor:pointer; font-weight:600; }
  #tracks { display:grid; grid-template-columns: minmax(90px,max-content) max-content max-content minmax(140px,240px) max-content; justify-content:start; gap:6px 10px; align-items:center; }
  #tracks button { padding:3px 9px; font-size:12px; }
  #tracks button.on { background:var(--accent); color:#1a1608; border-color:var(--accent); }
  #tracks select, #live select { font:inherit; font-size:12px; background:var(--bg); color:var(--text); border:1px solid var(--line); border-radius:6px; padding:3px 6px; }
  input[type=range] { accent-color: var(--accent); }
  .num { font-variant-numeric: tabular-nums; min-width:3.2em; display:inline-block; text-align:right; }
  #rec { background:var(--panel); border:1px solid var(--line); border-radius:8px; padding:10px 12px; display:grid; gap:8px; }
  #rec.armed { border-color:var(--accent); box-shadow:0 0 0 1px var(--accent); }
  #rec strong { font-weight:600; }
  #recbtn { min-width:110px; font-weight:600; }
  #recbtn.on { background:var(--err); color:#1a0808; border-color:var(--err); }
  #recprompt.ask { color:var(--accent); font-size:13px; }
  #meter { width:140px; height:8px; background:var(--bg); border:1px solid var(--line); border-radius:4px; overflow:hidden; }
  #meterbar { height:100%; width:0; background:var(--accent); transition:width .05s; }
</style>
</head>
<body>
<header><h1>salt live</h1><span id="file"></span></header>
<main>
  <div class="controls">
    <button id="toggle">Play</button>
    <button id="restart">Restart</button>
    <span id="status">loading…</span>
  </div>
  <div id="timeline"><div id="head"></div></div>
  <div id="rec">
    <div class="row"><strong>Record a melody</strong><span class="hint" id="recprompt">Hum or sing a line and salt writes it down as notes for Claude.</span></div>
    <div class="row" style="flex-wrap:wrap">
      <button id="recbtn">● Record</button>
      <span class="num" id="rectime"></span>
      <div id="meter" title="Microphone level"><div id="meterbar"></div></div>
      <label class="hint"><input type="checkbox" id="along"> Play the song while I record (wear headphones, so the mic hears only you)</label>
    </div>
    <div class="hint" id="recstatus">Hum on "da" or "doo": each note's start is what salt listens for.</div>
  </div>
  <div id="live">
    <div class="row"><label><input type="checkbox" id="rt"> Live controls</label><span class="hint" id="rthint">Plays the song note by note so you can change it while it plays. Takes as long as a render to prepare.</span></div>
    <div id="rtcontrols" hidden>
      <div class="row" style="flex-wrap:wrap; gap:16px">
        <span>Speed <input type="range" id="speed" min="0.5" max="1.5" step="0.01" value="1"> <span class="num" id="speedv">1.00×</span> <button id="speed1">1×</button></span>
        <span>Transpose <button id="tdown">−</button> <span class="num" id="tv">0</span> <button id="tup">+</button> <span class="hint">semitones</span></span>
        <span class="hint" id="underruns"></span>
      </div>
      <div id="tracks"></div>
    </div>
  </div>
  <div id="errors" class="box" hidden></div>
  <div id="warnings" class="box" hidden></div>
  <textarea id="source" spellcheck="false"></textarea>
  <div class="row"><button id="apply">Apply</button><span class="hint">Ctrl/⌘+Enter applies. Changes swap in at the next bar.</span></div>
  <div id="summary" class="box"></div>
</main>
<script>
const $ = id => document.getElementById(id);
let state = null, shownVersion = -1, dirty = false, segKey = "";
const fmt = t => { const m = Math.floor(t / 60), s = t - m * 60; return m + ":" + s.toFixed(1).padStart(4, "0"); };

async function call(path, body) {
  const get = body === undefined && path === "/api/state";
  const r = await fetch(path, get ? { headers: { "X-Salt": "1" } } : { method: "POST", body, headers: { "X-Salt": "1" } });
  render(await r.json());
}

function render(s) {
  state = s;
  $("file").textContent = s.path || "(song sent from chat)";
  $("toggle").textContent = s.playing ? "Stop" : "Play";
  $("status").textContent = (s.section ? s.section + " · " : "") + fmt(s.position) + " / " + fmt(s.duration) + " · v" + s.version;
  $("errors").hidden = !s.errors.length;
  $("errors").textContent = s.errors.length ? "Not applied, the previous version keeps playing:\n\n" + s.errors.join("\n\n") : "";
  $("warnings").hidden = !s.warnings.length;
  $("warnings").textContent = s.warnings.join("\n");
  $("summary").textContent = s.summary;
  if (s.version !== shownVersion && !dirty) { $("source").value = s.source; shownVersion = s.version; }

  const key = JSON.stringify(s.sections) + s.duration;
  const tl = $("timeline");
  if (key !== segKey) {
    segKey = key;
    tl.querySelectorAll(".seg").forEach(e => e.remove());
    s.sections.forEach(sec => {
      const d = document.createElement("div");
      d.className = "seg";
      d.style.left = (sec.start / s.duration * 100) + "%";
      d.style.width = ((sec.end - sec.start) / s.duration * 100) + "%";
      d.textContent = sec.name;
      d.title = "Jump to " + sec.name;
      d.onclick = () => call("/api/seek?section=" + encodeURIComponent(sec.name));
      tl.insertBefore(d, $("head"));
    });
  }
  tl.querySelectorAll(".seg").forEach(e => e.classList.toggle("active", e.textContent === s.section));
  $("head").style.left = (s.duration ? s.position / s.duration * 100 : 0) + "%";
  if (s.realtime) renderLive(s.realtime);
  renderRecord(s.record);
}

// ---- recording ----
let rec = null, askedId = null;
function renderRecord(r) {
  if (!r) return;
  $("rec").classList.toggle("armed", r.armed);
  $("recprompt").classList.toggle("ask", r.armed);
  $("recprompt").textContent = r.armed ? "Claude asks: " + (r.prompt || "hum a melody") : "Hum or sing a line and salt writes it down as notes for Claude.";
  if (r.armed && askedId !== r.id) { askedId = r.id; $("along").checked = !!r.play_along; if (!rec) $("recstatus").textContent = "Press Record when you are ready, and Stop when you are done."; }
}
async function startRecording() {
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false } });
  } catch (e) { $("recstatus").textContent = "No microphone: " + e.message + " (allow the microphone for this page and try again)"; return; }
  const ctx = new AudioContext();
  const source = ctx.createMediaStreamSource(stream);
  const node = ctx.createScriptProcessor(4096, 1, 1);
  const r = { ctx, stream, node, chunks: [], rate: ctx.sampleRate, position: null, started: false, t0: 0 };
  node.onaudioprocess = e => {
    const d = e.inputBuffer.getChannelData(0);
    if (r.started) r.chunks.push(new Float32Array(d));
    let peak = 0; for (let i = 0; i < d.length; i++) peak = Math.max(peak, Math.abs(d[i]));
    $("meterbar").style.width = Math.min(100, peak * 140) + "%";
  };
  source.connect(node); node.connect(ctx.destination);
  const along = $("along").checked;
  // Keep the audio from the moment the song is asked to start, not from the answer.
  r.started = true; r.t0 = performance.now();
  rec = r;
  const started = await fetch("/api/record/start" + (along ? "?play=1" : ""), { method: "POST", headers: { "X-Salt": "1" } }).then(x => x.json());
  r.position = along ? started.position : null;
  $("recbtn").textContent = "■ Stop"; $("recbtn").classList.add("on");
  $("recstatus").textContent = along ? "Recording, with the song from " + fmt(started.position) + "…" : "Recording…";
}
async function stopRecording() {
  const r = rec; rec = null;
  $("recbtn").textContent = "● Record"; $("recbtn").classList.remove("on"); $("rectime").textContent = ""; $("meterbar").style.width = "0";
  r.node.disconnect(); r.stream.getTracks().forEach(t => t.stop()); await r.ctx.close();
  if (r.position !== null && state && state.playing) call("/api/stop");
  // Mono, about 22 kHz, 16-bit: plenty for a voice.
  const factor = Math.max(1, Math.round(r.rate / 22050));
  const total = r.chunks.reduce((n, c) => n + c.length, 0);
  const out = new Int16Array(Math.floor(total / factor));
  let acc = 0, k = 0, o = 0;
  for (const c of r.chunks) for (let i = 0; i < c.length; i++) {
    acc += c[i];
    if (++k === factor) { out[o++] = Math.max(-1, Math.min(1, acc / factor)) * 32767; acc = 0; k = 0; }
  }
  const rate = Math.round(r.rate / factor), secs = (o / rate).toFixed(1);
  $("recstatus").textContent = "Sending " + secs + " s…";
  const q = "rate=" + rate + (r.position !== null ? "&position=" + r.position : "");
  const res = await fetch("/api/take?" + q, { method: "POST", headers: { "X-Salt": "1", "Content-Type": "application/octet-stream" }, body: out.slice(0, o).buffer });
  $("recstatus").textContent = res.ok ? "Sent " + secs + " s to salt: Claude has it now. Record again to replace it." : "Not sent: " + await res.text();
}
$("recbtn").onclick = () => rec ? stopRecording() : startRecording();
setInterval(() => {
  if (!rec) return;
  const t = (performance.now() - rec.t0) / 1000;
  $("rectime").textContent = fmt(t);
  if (t > 180) stopRecording();
}, 100);

let trackKey = "", preparing = false, dragging = null;
const control = q => fetch("/api/control?" + q, { method: "POST", headers: { "X-Salt": "1" } }).then(r => r.ok ? r.json().then(render) : r.text().then(t => { $("rthint").textContent = t; }));
function renderLive(rt) {
  $("rt").checked = rt.on;
  $("rtcontrols").hidden = !rt.ready;
  if (preparing) $("rthint").textContent = rt.on ? "Preparing (rendering once to measure levels)…" : "Switching back…";
  else if (rt.ready) $("rthint").textContent = "Changes are heard within about 0.2 s. Edits swap in at the next bar.";
  else $("rthint").textContent = "Plays the song note by note so you can change it while it plays. Takes as long as a render to prepare.";
  if (!rt.ready) { trackKey = ""; return; }
  if (dragging !== "speed") { $("speed").value = rt.speed; }
  $("speedv").textContent = rt.speed.toFixed(2) + "×";
  $("tv").textContent = (rt.transpose > 0 ? "+" : "") + rt.transpose;
  $("underruns").textContent = rt.underruns ? rt.underruns + " dropouts" : "";
  const key = JSON.stringify([rt.tracks.map(t => t.name + t.drum), rt.instruments]);
  const box = $("tracks");
  if (key !== trackKey) {
    trackKey = key;
    box.innerHTML = "";
    rt.tracks.forEach(t => {
      const name = document.createElement("span"); name.textContent = t.name;
      const mute = document.createElement("button"); mute.textContent = "M"; mute.title = "Mute"; mute.dataset.track = t.name; mute.dataset.kind = "mute";
      const solo = document.createElement("button"); solo.textContent = "S"; solo.title = "Solo"; solo.dataset.track = t.name; solo.dataset.kind = "solo";
      const gain = document.createElement("input"); gain.type = "range"; gain.min = 0; gain.max = 1.5; gain.step = 0.01; gain.dataset.track = t.name; gain.dataset.kind = "gain";
      gain.oninput = () => { dragging = t.name; control("track=" + encodeURIComponent(t.name) + "&gain=" + gain.value); };
      gain.onchange = () => { dragging = null; };
      mute.onclick = () => control("track=" + encodeURIComponent(t.name) + "&mute=" + (mute.classList.contains("on") ? 0 : 1));
      solo.onclick = () => control("track=" + encodeURIComponent(t.name) + "&solo=" + (solo.classList.contains("on") ? 0 : 1));
      let inst;
      if (t.drum || !rt.instruments.length) { inst = document.createElement("span"); inst.className = "hint"; inst.textContent = t.drum ? "drum" : ""; }
      else {
        inst = document.createElement("select"); inst.dataset.track = t.name; inst.dataset.kind = "instrument";
        [["own", "its own sound"]].concat(rt.instruments.map(i => [i, i])).forEach(([v, label]) => { const o = document.createElement("option"); o.value = v; o.textContent = label; inst.appendChild(o); });
        inst.onchange = () => control("track=" + encodeURIComponent(t.name) + "&instrument=" + encodeURIComponent(inst.value));
      }
      [name, mute, solo, gain, inst].forEach(e => box.appendChild(e));
    });
  }
  rt.tracks.forEach(t => {
    box.querySelectorAll("[data-track]").forEach(e => {
      if (e.dataset.track !== t.name) return;
      if (e.dataset.kind === "mute") e.classList.toggle("on", t.muted);
      if (e.dataset.kind === "solo") e.classList.toggle("on", t.soloed);
      if (e.dataset.kind === "gain" && dragging !== t.name) e.value = t.gain;
      if (e.dataset.kind === "instrument" && document.activeElement !== e) e.value = t.instrument || "own";
    });
  });
}
$("rt").onchange = async () => { preparing = true; renderLive({ on: $("rt").checked, ready: false }); await call("/api/realtime?on=" + ($("rt").checked ? 1 : 0)); preparing = false; };
$("speed").oninput = () => { dragging = "speed"; control("speed=" + $("speed").value); };
$("speed").onchange = () => { dragging = null; };
$("speed1").onclick = () => control("speed=1");
$("tdown").onclick = () => control("transpose=" + ((state.realtime.transpose || 0) - 1));
$("tup").onclick = () => control("transpose=" + ((state.realtime.transpose || 0) + 1));
$("toggle").onclick = () => call(state && state.playing ? "/api/stop" : "/api/play");
$("restart").onclick = () => call("/api/restart");
$("source").oninput = () => { dirty = true; };
const apply = async () => { const text = $("source").value; dirty = false; await call("/api/source", text); if (!state.errors.length) shownVersion = state.version; };
$("apply").onclick = apply;
$("source").onkeydown = e => { if ((e.ctrlKey || e.metaKey) && e.key === "Enter") { e.preventDefault(); apply(); } };
setInterval(() => call("/api/state").catch(() => { $("status").textContent = "player not running"; }), 200);
call("/api/state");
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_only_the_page_itself_may_use_the_player() {
        let host = Some("127.0.0.1:7878");
        assert!(allowed("GET", "/", host, None, None, false, 7878));
        assert!(allowed("GET", "/", Some("localhost:7878"), None, None, false, 7878));
        assert!(allowed("POST", "/", host, Some("http://127.0.0.1:7878"), None, true, 7878));
        assert!(allowed("POST", "/", host, None, None, true, 7878));
        // DNS rebinding: another name, or a name that only starts like ours.
        assert!(!allowed("GET", "/", Some("localhost.attacker.example:7878"), None, None, false, 7878));
        assert!(!allowed("GET", "/", Some("127.0.0.1.nip.io:7878"), None, None, false, 7878));
        assert!(!allowed("GET", "/", Some("127.0.0.1:9999"), None, None, false, 7878));
        assert!(!allowed("GET", "/", None, None, None, false, 7878));
        // Another site's page posting blind: no X-Salt header, or a foreign Origin.
        assert!(!allowed("POST", "/", host, Some("https://evil.example"), None, false, 7878));
        assert!(!allowed("POST", "/", host, Some("https://evil.example"), None, true, 7878));
        assert!(!allowed("POST", "/", host, None, None, false, 7878));
        // Another site's page may load the page, but not touch /api/ even with a GET.
        assert!(allowed("GET", "/api/state", host, None, Some("same-origin"), false, 7878));
        assert!(allowed("GET", "/api/state", host, None, None, false, 7878));
        assert!(!allowed("GET", "/api/state", host, None, Some("cross-site"), false, 7878));
        assert!(!allowed("GET", "/api/state", host, Some("https://evil.example"), None, false, 7878));
        assert!(allowed("GET", "/", host, None, Some("cross-site"), false, 7878));
        assert!(!allowed("POST", "/api/play", host, None, Some("cross-site"), true, 7878));
        // The page polls with X-Salt: only those polls count as the page being open.
        assert!(PAGE.contains(r#"get ? { headers: { "X-Salt": "1" } }"#));
    }

    #[test]
    fn a_take_reaches_whoever_asked_for_it() {
        let recorder = Recorder {
            takes: Mutex::new(Takes { request: None, latest: None, unclaimed: false, asked_for: None, next_id: 1, page_seen: None }),
            arrived: Condvar::new(),
        };
        let recorder = Arc::new(recorder);
        let id = recorder.ask("Hum the hook", true);
        assert_eq!(recorder.state()["prompt"], "Hum the hook");
        let page = recorder.clone();
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            page.deliver(vec![0.0; 22_050], 22_050, Some(4.5))
        });
        let take = recorder.wait(id, Duration::from_secs(5)).expect("the take arrives");
        assert_eq!(sender.join().unwrap(), id);
        assert_eq!((take.id, take.rate, take.song_position), (id, 22_050, Some(4.5)));
        assert_eq!(recorder.state()["armed"], false, "answered requests leave the page");
        // Nobody asked: the take is still kept, as the latest.
        let other = recorder.deliver(vec![0.0; 22_050], 22_050, None);
        assert!(other > id);
        assert_eq!(recorder.latest().unwrap().id, other);
        assert!(recorder.wait(other + 1, Duration::from_millis(20)).is_none());
    }

    #[test]
    fn a_take_is_written_as_a_wav_salt_reads_back() {
        let dir = std::env::temp_dir().join(format!("salt-take-test-{}", std::process::id()));
        let path = dir.join("take.wav");
        let samples: Vec<f32> = (0..2205).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        write_take(&Take { id: 1, samples: samples.clone(), rate: 22_050, song_position: None }, &path, false).unwrap();
        let (back, rate) = crate::sampler::read_audio(&path, 0, None).unwrap();
        assert_eq!((rate, back.len()), (22_050, samples.len()));
        assert!(back.iter().zip(&samples).all(|(a, b)| (a - b).abs() < 1e-3));
        // Never over an existing file unless asked.
        let take = Take { id: 2, samples: vec![0.0; 10], rate: 22_050, song_position: None };
        assert!(write_take(&take, &path, false).is_err());
        write_take(&take, &path, true).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        let folder = takes_folder().unwrap();
        assert_eq!(folder, takes_folder().unwrap(), "one folder per process");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o077, 0, "only its owner can open it");
        }
        let _ = std::fs::remove_dir(folder);
    }

    #[cfg(unix)]
    #[test]
    fn a_take_is_never_written_through_a_symbolic_link() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("salt-take-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, "keep me").unwrap();
        let take = Take { id: 1, samples: vec![0.0; 10], rate: 22_050, song_position: None };
        // Over a link, even with overwrite: refused, and the file it points at is untouched.
        let linked = dir.join("take.wav");
        symlink(&victim, &linked).unwrap();
        let error = write_take(&take, &linked, true).unwrap_err();
        assert!(error.contains("symbolic link"), "{}", error);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        // A dangling link does not create its target.
        let missing = dir.join("planted.wav");
        let dangling = dir.join("new.wav");
        symlink(&missing, &dangling).unwrap();
        assert!(write_take(&take, &dangling, false).is_err());
        assert!(write_take(&take, &dangling, true).is_err());
        assert!(!missing.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_take_recorded_after_the_wait_ran_out_is_not_lost() {
        let recorder = Recorder {
            takes: Mutex::new(Takes { request: None, latest: None, unclaimed: false, asked_for: None, next_id: 1, page_seen: None }),
            arrived: Condvar::new(),
        };
        let id = recorder.ask("Hum the hook", false);
        assert!(recorder.wait(id, Duration::from_millis(10)).is_none());
        // Asked again while still waiting: the same request.
        assert_eq!(recorder.ask("Hum the hook", false), id);
        assert!(recorder.wait(id, Duration::from_millis(10)).is_none());
        // The person records between the two calls.
        assert_eq!(recorder.deliver(vec![0.0; 22_050], 22_050, None), id);
        let again = recorder.ask("Hum the hook", false);
        assert_eq!(again, id, "the waiting take answers the same prompt");
        assert!(recorder.wait(again, Duration::from_millis(10)).is_some());
        // Collected: the next ask is a new take.
        assert_ne!(recorder.ask("Hum the hook", false), id);
        // A different prompt never gets an old take.
        let other = Recorder {
            takes: Mutex::new(Takes { request: None, latest: None, unclaimed: false, asked_for: None, next_id: 1, page_seen: None }),
            arrived: Condvar::new(),
        };
        let first = other.ask("Hum the hook", false);
        other.deliver(vec![0.0; 22_050], 22_050, None);
        assert_ne!(other.ask("Sing the bass", false), first);
    }
}
