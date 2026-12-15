//! End-to-end tests of `gloss serve` on the `basic` fixture with a guide.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const CONFIG: &str = "[docs]\nguides = \"docs/guide\"\n\n[output.site]\ndir = \"site\"\n";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// The `basic` fixture with one guide, in a fresh temporary directory.
fn project(test: &str, config: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gloss-cli-serve-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    copy_dir(&fixture("basic"), &dir);
    fs::create_dir_all(dir.join("docs/guide")).unwrap();
    fs::write(dir.join("docs/guide/intro.md"), "---\ntitle: Intro\n---\n\nFirst version.\n").unwrap();
    if let Some(config) = config {
        fs::write(dir.join("gloss.toml"), config).unwrap();
    }
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn gloss(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gloss"));
    command.current_dir(dir).env("NO_COLOR", "1").env("GLOSS_PROGRESS", "never");
    command
}

/// A running `gloss serve`, stopped when dropped.
struct Server {
    child: Child,
    lines: mpsc::Receiver<String>,
    log: Vec<String>,
    address: String,
}

impl Server {
    fn start(dir: &Path) -> Server {
        let mut child = gloss(dir)
            .args(["serve", "--port", "0"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut server = Server { child, lines, log: Vec::new(), address: String::new() };
        let line = server.wait_for(|line| line.contains(" at http://"));
        let url = line[line.find("http://").unwrap() + "http://".len()..].split_whitespace().next().unwrap();
        server.address = url.trim_end_matches('/').to_owned();
        server
    }

    /// The next line on stderr that `matches`, waiting up to 30 seconds.
    fn wait_for(&mut self, matches: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match self.lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(line) => {
                    self.log.push(line.clone());
                    if matches(&line) {
                        return line;
                    }
                }
                Err(_) => panic!("gloss serve did not print the line; it printed:\n{}", self.log.join("\n")),
            }
        }
    }

    fn connect(&self, request: &str) -> TcpStream {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(stream, "{request}\r\nHost: localhost\r\n\r\n").unwrap();
        stream
    }

    fn get(&self, path: &str) -> (u16, String) {
        let mut response = String::new();
        self.connect(&format!("GET {path} HTTP/1.1")).read_to_string(&mut response).unwrap();
        let status = response.split(' ').nth(1).and_then(|status| status.parse().ok()).unwrap_or(0);
        (status, response)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Reads `stream` until `needle` shows up.
fn read_until(stream: &mut TcpStream, seen: &mut String, needle: &str) {
    let mut buffer = [0; 4096];
    while !seen.contains(needle) {
        let count = stream.read(&mut buffer).unwrap();
        assert!(count > 0, "the stream closed; got {seen:?}");
        seen.push_str(&String::from_utf8_lossy(&buffer[..count]));
    }
}

/// The site path of the page whose HTML contains `text`.
fn page_with(site: &Path, text: &str) -> Option<String> {
    let mut stack = vec![site.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == "index.html")
                && fs::read_to_string(&path).is_ok_and(|html| html.contains(text))
            {
                let route = path.parent()?.strip_prefix(site).ok()?.to_string_lossy().replace('\\', "/");
                return Some(if route.is_empty() { "/".to_owned() } else { format!("/{route}/") });
            }
        }
    }
    None
}

#[test]
fn serves_rebuilds_and_keeps_the_last_good_site() {
    let dir = project("live", Some(CONFIG));
    let mut server = Server::start(&dir);
    let (status, home) = server.get("/");
    assert_eq!(status, 200, "{home}");
    assert!(home.contains("/__gloss/reload"), "HTML gets the reload script");
    assert!(!fs::read_to_string(dir.join("site/index.html")).unwrap().contains("/__gloss/reload"), "the files stay as written");
    let route = page_with(&dir.join("site"), "First version").expect("the guide's page");
    assert!(server.get(&route).1.contains("First version"));

    // Editing the guide rebuilds the site and tells open pages to reload.
    let mut events = server.connect("GET /__gloss/reload HTTP/1.1");
    let mut seen = String::new();
    read_until(&mut events, &mut seen, "event: hello");
    fs::write(dir.join("docs/guide/intro.md"), "---\ntitle: Intro\n---\n\nSecond version.\n").unwrap();
    let line = server.wait_for(|line| line.starts_with("rebuilt in") || line.starts_with("error"));
    assert!(line.contains("docs/guide/intro.md"), "{line}");
    read_until(&mut events, &mut seen, "event: reload");
    assert!(server.get(&route).1.contains("Second version"));

    // A broken gloss.toml keeps the last good site up.
    fs::write(dir.join("gloss.toml"), "[output.site\ndir = ").unwrap();
    server.wait_for(|line| line.contains("still serving the last good build"));
    let (status, page) = server.get(&route);
    assert_eq!(status, 200);
    assert!(page.contains("Second version"));
    fs::write(dir.join("gloss.toml"), CONFIG).unwrap();
    server.wait_for(|line| line.starts_with("rebuilt in"));
    // Windows keeps the folder while the server runs in it.
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_project_without_a_site_is_refused() {
    let dir = project("no-site", None);
    let output = gloss(&dir).args(["serve", "--port", "0"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("has no [output.site]") && stderr.contains("help: add `[output.site]`"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn busy_ports_name_the_port_option() {
    // Eleven ports in a row, from below the range the system gives to connections.
    let mut port = 29000;
    let _held = loop {
        assert!(port < 32000, "no 11 free ports in a row");
        let held: Vec<TcpListener> =
            (port..port + 11).map_while(|port| TcpListener::bind(("127.0.0.1", port)).ok()).collect();
        if held.len() == 11 {
            break held;
        }
        port += 11;
    };
    let dir = project("busy", Some(CONFIG));
    let output = gloss(&dir).args(["serve", "--port", &port.to_string()]).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains(&format!("ports {port} to {}", port + 10)) && stderr.contains("--port"), "{stderr}");
    let _ = fs::remove_dir_all(&dir);
}
