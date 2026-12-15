//! `gloss serve`: builds the `[output.site]` site, serves its folder over HTTP, rebuilds when an
//! input changes, and reloads the open pages. The server is std only: a thread per connection,
//! one response per connection, and a server-sent event stream for live reload.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use clap::Args;

use crate::Target;
use crate::project::{CONFIG_FILE, Project};

#[derive(Args)]
pub struct ServeArgs {
    #[command(flatten)]
    target: Target,
    /// The port to serve on; when it is busy, the next 10 are tried. 0 picks any free port
    #[arg(long, default_value_t = 4000, value_name = "N")]
    port: u16,
    /// The address to listen on. 0.0.0.0 serves other devices on the network too
    #[arg(long, default_value = "127.0.0.1", value_name = "ADDR")]
    host: String,
    /// Open the site in the browser
    #[arg(long)]
    open: bool,
}

/// How often the inputs are checked for changes.
const POLL: Duration = Duration::from_millis(500);
/// How long an editor gets to finish writing a changed file before the rebuild reads it.
const SETTLE: Duration = Duration::from_millis(60);
/// The live-reload endpoint.
const EVENTS: &str = "/__gloss/reload";
/// Folders never watched, wherever they are.
const UNWATCHED: &[&str] = &[".git", "node_modules", ".cache"];

/// Set by Ctrl+C.
static STOP: AtomicBool = AtomicBool::new(false);

pub fn run(args: ServeArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    let root = project.root.clone();
    let config_file = match &args.target.config {
        Some(path) => std::path::absolute(path)?,
        None => root.join(CONFIG_FILE),
    };
    if project.config.output.site.is_none() {
        bail!(
            "nothing to serve: {} has no [output.site]\n  help: add `[output.site]` with `dir = \"site\"`",
            shown(&root, &config_file)
        );
    }
    let listener = bind(&args.host, args.port)?;
    let url = url(&args.host, listener.local_addr()?.port());
    let shared = Arc::new(Shared::new());
    let started = Instant::now();
    let first = build(Ok(project), &config_file);
    // The progress line shows during the first build only: its clock counts from the start.
    crate::progress::finish(false);
    shared.apply(&first);
    let inputs = first.inputs.unwrap_or_default();
    match &first.site {
        Ok(dir) => eprintln!("built {} in {:.2}s; serving it at {url}", shown(&root, dir), started.elapsed().as_secs_f64()),
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!("the site did not build; serving the error at {url} until it does");
        }
    }
    eprintln!("watching {} for changes; press Ctrl+C to stop", inputs.describe());
    start_server(listener, shared.clone())?;
    if args.open {
        open_browser(&url);
    }
    stop_on_ctrl_c();
    let target = args.target.clone();
    let rebuild = move || build(Project::open(&target), &config_file);
    watch(&shared, inputs, rebuild, &STOP, |event| report(&root, event));
    eprintln!("stopped");
    Ok(0)
}

/// What one build gave.
#[derive(Debug, Clone)]
pub(crate) struct Build {
    /// The site folder, or why it didn't build.
    pub site: Result<PathBuf, String>,
    /// The inputs to watch from now on; `None` keeps the ones watched (the project couldn't be read).
    pub inputs: Option<Inputs>,
}

/// Opens the project, builds the site and lists what the build read.
fn build(project: anyhow::Result<Project>, config_file: &Path) -> Build {
    match project {
        Ok(project) => {
            let site = crate::emit::emit_site(&project).map_err(|error| format!("{error:#}"));
            let inputs = inputs(&project, config_file, site.as_ref().ok());
            Build { site, inputs: Some(inputs) }
        }
        Err(error) => Build { site: Err(format!("{error:#}")), inputs: None },
    }
}

/// The files and folders a build reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Inputs {
    pub files: Vec<PathBuf>,
    pub folders: Vec<PathBuf>,
    /// Folders below those that are never walked: the site.
    pub skip: Vec<PathBuf>,
}

impl Inputs {
    fn describe(&self) -> String {
        let plural = |count: usize, word: &str| format!("{count} {word}{}", if count == 1 { "" } else { "s" });
        format!("{} and {}", plural(self.folders.len(), "folder"), plural(self.files.len(), "file"))
    }
}

/// What `[output.site]` reads: the config file, manifests, README, the package sources, the docs
/// and guides folders, page sources, stylesheets, the head file, images and copied folders.
fn inputs(project: &Project, config_file: &Path, site_dir: Option<&PathBuf>) -> Inputs {
    let root = &project.root;
    let at = |path: &str| -> PathBuf {
        let path = Path::new(path);
        if path.is_absolute() { path.to_path_buf() } else { root.join(path) }
    };
    let mut inputs = Inputs::default();
    inputs.files.push(config_file.to_path_buf());
    for name in [CONFIG_FILE, "pesde.toml", "wally.toml", "default.project.json", "README.md", "Readme.md", "readme.md"] {
        inputs.files.push(root.join(name));
    }
    for package in &project.packages {
        inputs.folders.push(package.entry.parent().map_or_else(|| root.clone(), Path::to_path_buf));
        inputs.files.extend(package.sources.iter().map(|source| source.manifest.clone()));
    }
    inputs.folders.push(at(&project.config.docs.api));
    if let Some(guides) = &project.config.docs.guides {
        inputs.folders.push(at(guides));
    }
    if let Some(site) = &project.config.output.site {
        inputs.files.extend(site.pages.values().map(|page| at(page.source())));
        inputs.files.extend(site.css.iter().map(|css| at(css)));
        inputs.files.extend(site.head.iter().map(|head| at(head)));
        let images = [&site.logo, &site.favicon].into_iter().flatten();
        inputs.files.extend(images.filter(|image| !image.contains("://") && !image.starts_with("data:")).map(|image| at(image)));
        inputs.folders.extend(site.copy.values().map(|source| at(source)));
        inputs.skip.push(at(&site.dir));
        // Copies are written by the build, not read.
        inputs.skip.extend(site.copy.keys().map(|destination| at(destination)));
    }
    inputs.skip.extend(site_dir.cloned());
    for list in [&mut inputs.files, &mut inputs.folders, &mut inputs.skip] {
        list.sort_by_key(|path| key(path));
        list.dedup_by_key(|path| key(path));
    }
    // A folder inside another is walked with it, and one inside the output is not walked.
    let (folders, skip) = (inputs.folders.clone(), inputs.skip.clone());
    inputs.folders.retain(|folder| {
        !folders.iter().any(|other| other != folder && below(folder, other)) && !skip.iter().any(|skip| below(folder, skip))
    });
    // So is a file inside a watched folder, unless the walk passes it by.
    let walked = |file: &PathBuf| {
        inputs.folders.iter().any(|folder| below(file, folder))
            && !skip.iter().any(|skip| below(file, skip))
            && !file.iter().any(|part| UNWATCHED.iter().any(|name| part == *name))
    };
    inputs.files.retain(|file| !walked(file));
    inputs
}

/// A path for comparing: `/` separators, no `.` parts, and lowercase where file names ignore case.
fn key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
    let key = parts.join("/");
    if cfg!(any(windows, target_os = "macos")) { key.to_lowercase() } else { key }
}

/// Whether `path` is `folder` or inside it.
fn below(path: &Path, folder: &Path) -> bool {
    let (path, folder) = (key(path), key(folder));
    path == folder || path.strip_prefix(&folder).is_some_and(|rest| rest.starts_with('/'))
}

/// Each input file's size and modification time.
type Snapshot = BTreeMap<PathBuf, (u64, Option<SystemTime>)>;

fn snapshot(inputs: &Inputs) -> Snapshot {
    let mut out = Snapshot::new();
    for file in &inputs.files {
        if let Ok(meta) = std::fs::metadata(file)
            && meta.is_file()
        {
            out.insert(file.clone(), (meta.len(), meta.modified().ok()));
        }
    }
    let skipped: Vec<String> = inputs.skip.iter().map(|path| key(path)).collect();
    let mut stack: Vec<PathBuf> = inputs.folders.clone();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                let unwatched = entry.file_name().to_str().is_some_and(|name| UNWATCHED.contains(&name));
                if !unwatched && !skipped.contains(&key(&path)) {
                    stack.push(path);
                }
            } else if kind.is_file()
                && let Ok(meta) = entry.metadata()
            {
                out.insert(path, (meta.len(), meta.modified().ok()));
            }
        }
    }
    out
}

/// The first path that differs between two snapshots.
fn difference(old: &Snapshot, new: &Snapshot) -> Option<PathBuf> {
    let changed = new.iter().find(|(path, stamp)| old.get(*path) != Some(*stamp)).map(|(path, _)| path);
    changed.or_else(|| old.keys().find(|path| !new.contains_key(*path))).cloned()
}

/// What the watcher reports.
#[derive(Debug)]
pub(crate) enum Event<'a> {
    Rebuilt { changed: &'a Path, took: Duration },
    Failed { changed: &'a Path, error: &'a str, serving: bool },
}

/// Checks the inputs every [`POLL`] and rebuilds when they change, until `stop` is set.
pub(crate) fn watch(
    shared: &Shared,
    mut inputs: Inputs,
    mut rebuild: impl FnMut() -> Build,
    stop: &AtomicBool,
    mut report: impl FnMut(Event),
) {
    let mut seen = snapshot(&inputs);
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(POLL);
        let now = snapshot(&inputs);
        let Some(changed) = difference(&seen, &now) else { continue };
        std::thread::sleep(SETTLE);
        seen = snapshot(&inputs);
        let started = Instant::now();
        let build = {
            // Requests wait for the build rather than read half-written files.
            let _writing = shared.site.write().unwrap_or_else(PoisonError::into_inner);
            rebuild()
        };
        shared.apply(&build);
        match &build.site {
            Ok(_) => report(Event::Rebuilt { changed: &changed, took: started.elapsed() }),
            Err(error) => report(Event::Failed { changed: &changed, error, serving: shared.has_site() }),
        }
        if let Some(next) = build.inputs
            && next != inputs
        {
            inputs = next;
            seen = snapshot(&inputs);
        }
    }
}

fn report(root: &Path, event: Event) {
    match event {
        Event::Rebuilt { changed, took } => {
            eprintln!("rebuilt in {:.2}s after a change to {}", took.as_secs_f64(), shown(root, changed));
        }
        Event::Failed { changed, error, serving } => {
            eprintln!("error: {error}");
            let what = if serving { "still serving the last good build" } else { "serving the error until it builds" };
            eprintln!("the rebuild after a change to {} failed; {what}", shown(root, changed));
        }
    }
}

/// `path` relative to the project root, with `/`.
fn shown(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// What the server serves, shared by the watcher and the connections.
pub(crate) struct Shared {
    site: RwLock<Site>,
    /// Counts the builds that changed what is served; the live-reload streams wait on it.
    generation: Mutex<u64>,
    changed: Condvar,
    /// Differs between runs, so a page reloads after the server restarts.
    run: String,
}

#[derive(Default)]
struct Site {
    /// The last good build's folder.
    dir: Option<PathBuf>,
    /// While no build has worked: the last error.
    error: Option<String>,
}

impl Shared {
    pub(crate) fn new() -> Shared {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.subsec_nanos());
        Shared {
            site: RwLock::new(Site::default()),
            generation: Mutex::new(0),
            changed: Condvar::new(),
            run: format!("{:x}{nanos:x}", std::process::id()),
        }
    }

    /// Takes a build's result: a good one is served from now on; a failed one is shown only while
    /// there is no good one.
    pub(crate) fn apply(&self, build: &Build) {
        let mut site = self.site.write().unwrap_or_else(PoisonError::into_inner);
        match &build.site {
            Ok(dir) => {
                site.dir = Some(dir.clone());
                site.error = None;
            }
            Err(_) if site.dir.is_some() => return,
            Err(error) => site.error = Some(error.clone()),
        }
        drop(site);
        *self.lock_generation() += 1;
        self.changed.notify_all();
    }

    fn has_site(&self) -> bool {
        self.site.read().unwrap_or_else(PoisonError::into_inner).dir.is_some()
    }

    fn lock_generation(&self) -> MutexGuard<'_, u64> {
        self.generation.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn build_id(&self, generation: u64) -> String {
        format!("{}-{generation}", self.run)
    }
}

/// Binds `host:port`, or the first free one of the next 10 ports.
fn bind(host: &str, port: u16) -> anyhow::Result<TcpListener> {
    let last = if port == 0 { 0 } else { port.saturating_add(10) };
    let mut busy = None;
    for candidate in port..=last {
        match TcpListener::bind((host, candidate)) {
            Ok(listener) => return Ok(listener),
            // Windows reports ports it reserves as denied.
            Err(error) if matches!(error.kind(), ErrorKind::AddrInUse | ErrorKind::PermissionDenied) => busy = Some(error),
            Err(error) => return Err(error).with_context(|| format!("cannot listen on {host}:{candidate}")),
        }
    }
    let error = busy.map_or_else(String::new, |error| format!(" ({error})"));
    bail!(
        "ports {port} to {last} on {host} are in use{error}\n  help: choose another with --port, such as --port {}",
        last.saturating_add(1000).min(65000)
    )
}

fn url(host: &str, port: u16) -> String {
    let host = match host {
        "0.0.0.0" | "::" | "[::]" => "localhost",
        host => host,
    };
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{port}/")
    } else {
        format!("http://{host}:{port}/")
    }
}

fn open_browser(url: &str) {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("cmd");
        command.args(["/c", "start", "", url]);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    } else {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(_) => eprintln!("warning: could not open a browser; go to {url}"),
    }
}

/// Serves `shared` on `listener` from a background thread.
pub(crate) fn start_server(listener: TcpListener, shared: Arc<Shared>) -> anyhow::Result<()> {
    std::thread::Builder::new()
        .name("gloss-serve".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let shared = shared.clone();
                let _ = std::thread::Builder::new().name("gloss-serve-connection".to_owned()).spawn(move || connection(stream, &shared));
            }
        })
        .context("starting the server")?;
    Ok(())
}

/// Reads one request and answers it.
fn connection(stream: TcpStream, shared: &Shared) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Some((method, target)) = request(&stream) else { return };
    let mut stream = stream;
    let head_only = method == "HEAD";
    if method != "GET" && !head_only {
        let _ = write(&mut stream, &Response::text(405, "Only GET and HEAD are served.\n"), false);
        return;
    }
    if target == EVENTS || target.starts_with(&format!("{EVENTS}?")) {
        events(stream, shared, head_only);
        return;
    }
    let response = {
        let site = shared.site.read().unwrap_or_else(PoisonError::into_inner);
        respond(&site, &target)
    };
    let _ = write(&mut stream, &response, head_only);
}

/// The method and target of the request on `stream`; its headers are read and dropped.
fn request(stream: &TcpStream) -> Option<(String, String)> {
    let mut reader = BufReader::new(stream).take(64 * 1024);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?.to_owned(), parts.next()?.to_owned());
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 || header.trim().is_empty() {
            break;
        }
    }
    Some((method, target))
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    location: Option<String>,
}

impl Response {
    fn text(status: u16, body: &str) -> Response {
        Response { status, content_type: "text/plain; charset=utf-8", body: body.as_bytes().to_vec(), location: None }
    }

    fn html(status: u16, body: Vec<u8>) -> Response {
        Response { status, content_type: "text/html; charset=utf-8", body: with_reload(body), location: None }
    }
}

fn write(stream: &mut TcpStream, response: &Response, head_only: bool) -> std::io::Result<()> {
    let reason = match response.status {
        200 => "OK",
        301 => "Moved Permanently",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Service Unavailable",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        response.status,
        response.content_type,
        response.body.len()
    );
    if let Some(location) = &response.location {
        head.push_str(&format!("Location: {location}\r\n"));
    }
    if response.status == 405 {
        head.push_str("Allow: GET, HEAD\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !head_only {
        stream.write_all(&response.body)?;
    }
    stream.flush()
}

/// The response for `target` from the site as it is now.
fn respond(site: &Site, target: &str) -> Response {
    let Some(dir) = &site.dir else {
        let error = site.error.as_deref().unwrap_or("The site has not been built yet.");
        return Response::html(503, error_page(error).into_bytes());
    };
    match locate(dir, target) {
        Located::File(path) => match std::fs::read(&path) {
            Ok(body) => {
                let content_type = content_type(&path);
                if content_type.starts_with("text/html") {
                    Response::html(200, body)
                } else {
                    Response { status: 200, content_type, body, location: None }
                }
            }
            Err(_) => not_found(dir),
        },
        Located::Redirect(location) => Response { location: Some(location), ..Response::text(301, "Moved.\n") },
        Located::NotFound => not_found(dir),
        Located::Forbidden => Response::text(403, "That path leaves the site's folder.\n"),
        Located::BadRequest => Response::text(400, "That path is not a valid URL path.\n"),
    }
}

/// The site's `404.html` with status 404, or a page of our own.
fn not_found(dir: &Path) -> Response {
    let page = std::fs::read(dir.join("404.html")).unwrap_or_else(|_| {
        b"<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Not found</title></head>\
          <body><h1>Not found</h1><p>No page here. <a href=\"/\">Go to the home page</a>.</p></body></html>"
            .to_vec()
    });
    Response::html(404, page)
}

/// Where a request target leads in the site folder.
#[derive(Debug, PartialEq, Eq)]
enum Located {
    File(PathBuf),
    /// A folder asked for without its `/`: relative links on its page need it.
    Redirect(String),
    NotFound,
    Forbidden,
    BadRequest,
}

fn locate(dir: &Path, target: &str) -> Located {
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (target, None),
    };
    let path = path.split('#').next().unwrap_or(path);
    if !path.starts_with('/') {
        return Located::BadRequest;
    }
    let Some(decoded) = decode(path) else { return Located::BadRequest };
    let mut file = dir.to_path_buf();
    for part in decoded.split('/') {
        if part == ".." || part.contains(['\\', ':', '\0']) || reserved_on_windows(part) {
            return Located::Forbidden;
        }
        if !part.is_empty() && part != "." {
            file.push(part);
        }
    }
    // Links may not lead out of the folder either.
    if let (Ok(real), Ok(base)) = (file.canonicalize(), dir.canonicalize())
        && !real.starts_with(&base)
    {
        return Located::Forbidden;
    }
    if file.is_dir() {
        if !decoded.ends_with('/') {
            let query = query.map(|query| format!("?{query}")).unwrap_or_default();
            return Located::Redirect(format!("{path}/{query}"));
        }
        file.push("index.html");
    }
    if file.is_file() { Located::File(file) } else { Located::NotFound }
}

/// Windows device names, such as `CON` and `nul.txt`, which aren't files there.
fn reserved_on_windows(part: &str) -> bool {
    if !cfg!(windows) {
        return false;
    }
    let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
}

/// Percent-decodes a URL path; `None` for a bad escape or text that isn't UTF-8.
fn decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes.get(index + 1..index + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn content_type(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("xml") => "application/xml",
        Some("txt" | "md" | "luau" | "lua" | "toml") => "text/plain; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("wasm") => "application/wasm",
        Some("pdf") => "application/pdf",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

/// The live-reload script: it reloads the page after each build, and after the server restarts.
const RELOAD_SCRIPT: &str = "<script>(()=>{let run;const events=new EventSource(\"/__gloss/reload\");\
events.addEventListener(\"hello\",(event)=>{if(run&&run!==event.data)location.reload();run=event.data;});\
events.addEventListener(\"reload\",()=>location.reload());})();</script>";

/// An HTML page with the live-reload script before its `</body>`, or at its end.
fn with_reload(mut html: Vec<u8>) -> Vec<u8> {
    let at = html.windows(7).rposition(|window| window.eq_ignore_ascii_case(b"</body>")).unwrap_or(html.len());
    html.splice(at..at, RELOAD_SCRIPT.bytes());
    html
}

fn error_page(error: &str) -> String {
    let escaped = error.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>The site did not build</title>\
         <style>body{{font:16px/1.5 system-ui,sans-serif;max-width:56rem;margin:3rem auto;padding:0 1rem}}\
         pre{{white-space:pre-wrap;padding:1rem;border-radius:6px;background:#f4f4f5;color:#18181b}}\
         @media (prefers-color-scheme:dark){{body{{background:#18181b;color:#f4f4f5}}pre{{background:#27272a;color:#f4f4f5}}}}</style>\
         </head><body><h1>The site did not build</h1><p>Fix the error and this page reloads.</p><pre>{escaped}</pre></body></html>"
    )
}

/// The live-reload stream: a `hello` with the build's id, then a `reload` after each build.
fn events(mut stream: TcpStream, shared: &Shared, head_only: bool) {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\r\n";
    if head_only {
        let _ = stream.write_all(head.as_bytes());
        return;
    }
    let mut seen = *shared.lock_generation();
    let hello = format!("{head}retry: 1000\n\nevent: hello\ndata: {}\n\n", shared.build_id(seen));
    if stream.write_all(hello.as_bytes()).and_then(|()| stream.flush()).is_err() {
        return;
    }
    loop {
        let generation = {
            let guard = shared.lock_generation();
            let (guard, _) = shared
                .changed
                .wait_timeout_while(guard, Duration::from_secs(20), |generation| *generation == seen)
                .unwrap_or_else(PoisonError::into_inner);
            *guard
        };
        // A comment line keeps the stream open and finds closed tabs.
        let message = if generation == seen {
            ": ping\n\n".to_owned()
        } else {
            seen = generation;
            format!("event: reload\ndata: {}\n\n", shared.build_id(generation))
        };
        if stream.write_all(message.as_bytes()).and_then(|()| stream.flush()).is_err() {
            return;
        }
    }
}

/// Makes the first Ctrl+C set [`STOP`], so the watcher finishes its build and returns; a second
/// one exits at once.
fn stop_on_ctrl_c() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};
        unsafe extern "system" fn handler(kind: u32) -> windows_sys::core::BOOL {
            if kind != CTRL_C_EVENT && kind != CTRL_BREAK_EVENT {
                return 0;
            }
            if STOP.swap(true, Ordering::SeqCst) {
                std::process::exit(130);
            }
            1
        }
        // SAFETY: `handler` is a plain function that only touches an atomic or exits.
        unsafe {
            SetConsoleCtrlHandler(Some(handler), 1);
        }
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
            fn _exit(status: i32) -> !;
        }
        extern "C" fn handler(_: i32) {
            if STOP.swap(true, Ordering::SeqCst) {
                // SAFETY: `_exit` is async-signal-safe.
                unsafe { _exit(130) }
            }
        }
        const SIGINT: i32 = 2;
        // SAFETY: the handler only touches an atomic or calls `_exit`.
        unsafe {
            signal(SIGINT, handler);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicUsize;

    /// A fresh temporary folder, removed when dropped.
    struct Temp(PathBuf);

    impl std::ops::Deref for Temp {
        type Target = PathBuf;

        fn deref(&self) -> &PathBuf {
            &self.0
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("gloss-serve-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0, 1, 2, b'<', b'/', b'b', b'o', b'd', b'y', b'>'];

    /// A site folder, with a secret beside it, served on a free port until the folder drops.
    fn serve(name: &str, not_found_page: bool) -> (SocketAddr, Arc<Shared>, Temp) {
        let base = temp(name);
        let site = base.join("site");
        put(&site.join("index.html"), b"<!doctype html><html><body><h1>Home</h1></BODY></html>");
        put(&site.join("guide/index.html"), b"<html><body>Guide</body></html>");
        put(&site.join("a b/index.html"), b"<p>Spaced");
        put(&site.join("style.css"), b"body{}");
        put(&site.join("_gloss/app.js"), b"console.log(1)");
        put(&site.join("_gloss/search.json"), b"[]");
        put(&site.join("logo.svg"), b"<svg/>");
        put(&site.join("img.png"), PNG);
        if not_found_page {
            put(&site.join("404.html"), b"<html><body>Missing page</body></html>");
        }
        put(&base.join("secret.txt"), b"secret");
        let shared = Arc::new(Shared::new());
        shared.apply(&Build { site: Ok(site), inputs: None });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        start_server(listener, shared.clone()).unwrap();
        (address, shared, base)
    }

    struct Reply {
        status: u16,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
    }

    impl Reply {
        fn header(&self, name: &str) -> &str {
            self.headers.get(name).map_or("", String::as_str)
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }
    }

    fn fetch(address: SocketAddr, method: &str, target: &str) -> Reply {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(stream, "{method} {target} HTTP/1.1\r\nHost: localhost\r\nAccept: */*\r\n\r\n").unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        let end = bytes.windows(4).position(|window| window == b"\r\n\r\n").expect("a full head");
        let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        let headers = lines
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
            .collect();
        Reply { status, headers, body: bytes[end + 4..].to_vec() }
    }

    #[test]
    fn routes_folders_files_and_redirects() {
        let (address, _, _base) = serve("routes", true);
        let home = fetch(address, "GET", "/");
        assert_eq!(home.status, 200);
        assert!(home.text().contains("<h1>Home</h1>"));
        assert_eq!(fetch(address, "GET", "/index.html").status, 200);
        assert!(fetch(address, "GET", "/guide/").text().contains("Guide"));
        assert!(fetch(address, "GET", "/guide/?q=1#x").text().contains("Guide"));
        let redirect = fetch(address, "GET", "/guide?q=1");
        assert_eq!((redirect.status, redirect.header("location")), (301, "/guide/?q=1"));
        assert_eq!(fetch(address, "GET", "/a%20b/").text(), format!("<p>Spaced{RELOAD_SCRIPT}"));
        assert_eq!(fetch(address, "GET", "/%5fgloss/app.js").text(), "console.log(1)");
        assert_eq!(fetch(address, "GET", "/./guide/../guide/").status, 403);
    }

    #[test]
    fn files_get_their_content_types_and_no_caching() {
        let (address, _, base) = serve("types", true);
        for (target, content_type) in [
            ("/", "text/html; charset=utf-8"),
            ("/style.css", "text/css; charset=utf-8"),
            ("/_gloss/app.js", "text/javascript; charset=utf-8"),
            ("/_gloss/search.json", "application/json"),
            ("/logo.svg", "image/svg+xml"),
            ("/img.png", "image/png"),
        ] {
            let reply = fetch(address, "GET", target);
            assert_eq!(reply.status, 200, "{target}");
            assert_eq!(reply.header("content-type"), content_type, "{target}");
            assert_eq!(reply.header("cache-control"), "no-store", "{target}");
            assert_eq!(reply.header("content-length"), reply.body.len().to_string(), "{target}");
        }
        // Only HTML gets the reload script; other files are served as they are on disk.
        assert_eq!(fetch(address, "GET", "/img.png").body, PNG);
        let home = fetch(address, "GET", "/").text();
        assert!(home.ends_with(&format!("<h1>Home</h1>{RELOAD_SCRIPT}</BODY></html>")), "{home}");
        let on_disk = std::fs::read_to_string(base.join("site/index.html")).unwrap();
        assert!(!on_disk.contains("EventSource"), "the file on disk stays as written");
    }

    #[test]
    fn unknown_paths_get_the_404_page() {
        let (address, _, _base) = serve("missing", true);
        let reply = fetch(address, "GET", "/nope/deeper");
        assert_eq!(reply.status, 404);
        assert!(reply.text().contains("Missing page") && reply.text().contains(RELOAD_SCRIPT));
        assert_eq!(reply.header("content-type"), "text/html; charset=utf-8");
        let (address, _, _own) = serve("missing-own", false);
        let reply = fetch(address, "GET", "/nope");
        assert_eq!(reply.status, 404);
        assert!(reply.text().contains("Not found"));
    }

    #[test]
    fn head_sends_the_headers_alone() {
        let (address, _, _base) = serve("head", true);
        let get = fetch(address, "GET", "/");
        let head = fetch(address, "HEAD", "/");
        assert_eq!(head.status, 200);
        assert!(head.body.is_empty());
        assert_eq!(head.header("content-length"), get.body.len().to_string());
        assert_eq!(fetch(address, "HEAD", "/nope").status, 404);
        let post = fetch(address, "POST", "/");
        assert_eq!((post.status, post.header("allow")), (405, "GET, HEAD"));
    }

    #[test]
    fn paths_that_leave_the_folder_are_refused() {
        let (address, _, _base) = serve("traversal", true);
        for target in [
            "/../secret.txt",
            "/guide/../../secret.txt",
            "/%2e%2e/secret.txt",
            "/%2E%2E%2Fsecret.txt",
            "/guide/..%2f..%2fsecret.txt",
            "/..%5csecret.txt",
            "/%5c..%5csecret.txt",
            "/..\\secret.txt",
            "/C:/Windows/win.ini",
            "/c%3a/Windows/win.ini",
            "/%00",
        ] {
            let reply = fetch(address, "GET", target);
            assert_eq!(reply.status, 403, "{target}");
            assert!(!reply.text().contains("secret"), "{target}");
        }
        for target in ["/%zz", "/%2", "/%c3%28", "relative", "http://example.com/"] {
            assert_eq!(fetch(address, "GET", target).status, 400, "{target}");
        }
    }

    #[test]
    fn locate_maps_paths() {
        let base = temp("locate");
        let site = base.join("site");
        put(&site.join("index.html"), b"x");
        put(&site.join("docs/index.html"), b"x");
        put(&site.join("docs/page.html"), b"x");
        put(&site.join("empty/.keep"), b"");
        assert_eq!(locate(&site, "/"), Located::File(site.join("index.html")));
        assert_eq!(locate(&site, "/docs/"), Located::File(site.join("docs").join("index.html")));
        assert_eq!(locate(&site, "/docs//page.html"), Located::File(site.join("docs").join("page.html")));
        assert_eq!(locate(&site, "/docs"), Located::Redirect("/docs/".to_owned()));
        assert_eq!(locate(&site, "/empty/"), Located::NotFound);
        assert_eq!(locate(&site, "/nope.html"), Located::NotFound);
        assert_eq!(decode("/a%20b/%C3%A9"), Some("/a b/é".to_owned()));
        assert_eq!(decode("/%+1"), None);
    }

    #[test]
    fn the_reload_stream_says_hello_then_reloads_after_builds() {
        let (address, shared, base) = serve("events", true);
        let mut stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(stream, "GET {EVENTS} HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n").unwrap();
        let mut seen = String::new();
        let mut read_until = |stream: &mut TcpStream, needle: &str| {
            let mut buffer = [0; 1024];
            while !seen.contains(needle) {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0, "the stream closed; got {seen:?}");
                seen.push_str(&String::from_utf8_lossy(&buffer[..count]));
            }
            seen.clone()
        };
        let hello = read_until(&mut stream, "event: hello\ndata: ");
        assert!(hello.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(hello.contains("Content-Type: text/event-stream\r\n"));
        // A failed build while a good one is served changes nothing.
        shared.apply(&Build { site: Err("broken".to_owned()), inputs: None });
        shared.apply(&Build { site: Ok(base.join("site")), inputs: None });
        let all = read_until(&mut stream, "event: reload\ndata: ");
        assert_eq!(all.matches("event: reload").count(), 1);
        assert_eq!(fetch(address, "HEAD", EVENTS).header("content-type"), "text/event-stream");
    }

    #[test]
    fn a_site_that_never_built_shows_its_error() {
        let shared = Arc::new(Shared::new());
        shared.apply(&Build { site: Err("gloss.toml: <bad> key".to_owned()), inputs: None });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        start_server(listener, shared.clone()).unwrap();
        let reply = fetch(address, "GET", "/any/page/");
        assert_eq!(reply.status, 503);
        assert!(reply.text().contains("gloss.toml: &lt;bad&gt; key") && reply.text().contains(RELOAD_SCRIPT));
    }

    /// `count` ports in a row, bound, from below the range the system gives to connections.
    fn hold_ports(from: u16, count: u16) -> (u16, Vec<TcpListener>) {
        let mut first = from;
        loop {
            assert!(first < from + 3000, "no {count} free ports in a row from {from}");
            let held: Vec<TcpListener> =
                (first..first + count).map_while(|port| TcpListener::bind(("127.0.0.1", port)).ok()).collect();
            if held.len() == usize::from(count) {
                return (first, held);
            }
            first += count;
        }
    }

    #[test]
    fn busy_ports_fall_through_to_the_next() {
        let (port, _taken) = hold_ports(21000, 1);
        let next = bind("127.0.0.1", port).unwrap();
        let got = next.local_addr().unwrap().port();
        assert!(got > port && got <= port + 10, "{got} after {port}");
        assert_ne!(bind("127.0.0.1", 0).unwrap().local_addr().unwrap().port(), 0);
        assert!(bind("not a host name", 4000).is_err());
        assert_eq!(url("127.0.0.1", 4000), "http://127.0.0.1:4000/");
        assert_eq!(url("0.0.0.0", 80), "http://localhost:80/");
        assert_eq!(url("::1", 80), "http://[::1]:80/");
    }

    #[test]
    fn busy_ports_end_in_help_that_names_the_option() {
        let (port, _held) = hold_ports(25000, 11);
        let error = format!("{:#}", bind("127.0.0.1", port).unwrap_err());
        assert!(error.contains(&format!("ports {port} to {} on 127.0.0.1 are in use", port + 10)), "{error}");
        assert!(error.contains("help: choose another with --port"), "{error}");
    }

    #[test]
    fn inputs_are_what_the_site_reads() {
        let base = temp("inputs");
        put(&base.join("default.project.json"), br#"{ "name": "lib", "tree": { "$path": "src" } }"#);
        put(&base.join("src/init.luau"), b"return {}");
        let config = "[docs]\nguides = \"guides\"\n\n[output.site]\ndir = \"out/site\"\ncss = [\"theme/extra.css\"]\n\
                      logo = \"theme/logo.svg\"\nfavicon = \"https://example.org/icon.png\"\n\
                      copy = { \"guides/assets\" = \"theme/assets\", \"out/site/media\" = \"media\" }\n\
                      pages = { \"changelog.md\" = \"CHANGELOG.md\", \"start.md\" = \"guides/intro.md\" }\n";
        put(&base.join("gloss.toml"), config.as_bytes());
        let target = Target { path: Some(base.clone()), packages: Vec::new(), config: None };
        let project = Project::open(&target).unwrap();
        let inputs = inputs(&project, &base.join("gloss.toml"), None);
        let has = |list: &[PathBuf], path: &str| list.iter().any(|item| key(item) == key(&base.join(path)));
        for file in ["gloss.toml", "default.project.json", "README.md", "CHANGELOG.md", "theme/extra.css", "theme/logo.svg"] {
            assert!(has(&inputs.files, file), "{file} in {:?}", inputs.files);
        }
        assert!(!inputs.files.iter().any(|file| file.to_string_lossy().contains("example.org")));
        assert!(!has(&inputs.files, "guides/intro.md"), "the guides folder's walk covers it");
        for folder in ["src", "docs/api", "guides", "theme/assets", "media"] {
            assert!(has(&inputs.folders, folder), "{folder} in {:?}", inputs.folders);
        }
        for skipped in ["out/site", "guides/assets"] {
            assert!(has(&inputs.skip, skipped), "{skipped} in {:?}", inputs.skip);
        }
    }

    #[test]
    fn the_watcher_rebuilds_on_changes_to_inputs_only() {
        let base = temp("watch");
        let site = base.join("site");
        put(&base.join("src/init.luau"), b"return 1");
        put(&base.join("gloss.toml"), b"");
        put(&site.join("index.html"), b"<p>1");
        let inputs = Inputs {
            files: vec![base.join("gloss.toml"), base.join("missing.md")],
            folders: vec![base.clone()],
            skip: vec![site.clone()],
        };
        let shared = Shared::new();
        shared.apply(&Build { site: Ok(site.clone()), inputs: None });
        let builds = AtomicUsize::new(0);
        let fail = AtomicBool::new(false);
        let stop = AtomicBool::new(false);
        let events = Mutex::new(Vec::new());
        let wait_for = |count: usize| {
            let start = Instant::now();
            while builds.load(Ordering::SeqCst) < count && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(builds.load(Ordering::SeqCst), count);
        };
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let rebuild = || {
                    builds.fetch_add(1, Ordering::SeqCst);
                    let site = if fail.load(Ordering::SeqCst) { Err("broken".to_owned()) } else { Ok(site.clone()) };
                    Build { site, inputs: None }
                };
                watch(&shared, inputs, rebuild, &stop, |event| events.lock().unwrap().push(format!("{event:?}")));
            });
            std::thread::sleep(POLL * 2);
            // Output, `.git`, `node_modules` and `.cache` don't count.
            put(&site.join("index.html"), b"<p>2 written by the build");
            put(&base.join(".git/index"), b"x");
            put(&base.join("node_modules/x/index.js"), b"x");
            put(&base.join("src/.cache/x"), b"x");
            std::thread::sleep(POLL * 4);
            assert_eq!(builds.load(Ordering::SeqCst), 0, "{:?}", events.lock().unwrap());

            let generation = *shared.lock_generation();
            put(&base.join("src/init.luau"), b"return 2 -- changed");
            wait_for(1);
            assert_eq!(*shared.lock_generation(), generation + 1);

            fail.store(true, Ordering::SeqCst);
            put(&base.join("docs/new.md"), b"# New");
            wait_for(2);
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(*shared.lock_generation(), generation + 1, "a failed build reloads nothing");
            assert!(shared.has_site());

            fail.store(false, Ordering::SeqCst);
            put(&base.join("missing.md"), b"now here");
            wait_for(3);
            stop.store(true, Ordering::SeqCst);
        });
        let events = events.into_inner().unwrap();
        assert!(events[0].starts_with("Rebuilt") && events[0].contains("init.luau"), "{events:?}");
        assert!(events[1].starts_with("Failed") && events[1].contains("serving: true"), "{events:?}");
        assert!(events[2].starts_with("Rebuilt") && events[2].contains("missing.md"), "{events:?}");
    }
}
