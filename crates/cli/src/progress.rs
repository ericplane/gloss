//! The progress line: a spinner on stderr with the running stage and the time so far, such as
//! `⠋ Probing types with luau-lsp… 3.2s`. It shows after [`DELAY`] in a terminal, outside CI and
//! without `-q`; `GLOSS_PROGRESS` is `auto` (the default), `always` or `never`.

use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use crate::terminal;

/// How long a command runs before the line appears.
const DELAY: Duration = Duration::from_millis(250);
/// The time between frames.
const TICK: Duration = Duration::from_millis(80);

const BRAILLE: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const ASCII: [&str; 4] = ["|", "/", "-", "\\"];

const CYAN: &str = "\x1b[36m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// Whether the line is on; checked before locking, so a run without the line never locks.
static ON: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<State> = Mutex::new(State::new());
/// Wakes the frame thread at once when [`finish`] stops it.
static WAKE: Condvar = Condvar::new();

/// `GLOSS_PROGRESS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Auto,
    Always,
    Never,
}

struct State {
    started: Option<Instant>,
    /// The running stages, innermost last.
    stages: Vec<Running>,
    next_id: u64,
    /// The columns the line takes on screen; 0 while it is not drawn.
    drawn: usize,
    /// Whether the line was ever drawn, for the closing summary.
    shown: bool,
    /// The last output on the terminal did not end its line, so a frame would overwrite it.
    mid_line: bool,
    frame: usize,
    stopped: bool,
    style: Style,
}

struct Running {
    id: u64,
    label: String,
    count: Option<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct Style {
    /// Braille frames and `…`, else `|/-\` and `...`.
    unicode: bool,
    color: bool,
    /// Whether stdout shows in the terminal too, so that writing to it clears the line.
    stdout_terminal: bool,
}

impl State {
    const fn new() -> State {
        State {
            started: None,
            stages: Vec::new(),
            next_id: 0,
            drawn: 0,
            shown: false,
            mid_line: false,
            frame: 0,
            stopped: false,
            style: Style { unicode: false, color: false, stdout_terminal: false },
        }
    }

    /// Draws the line over the one on screen, when a stage is running and [`DELAY`] has passed.
    fn draw(&mut self) {
        let (Some(started), Some(stage)) = (self.started, self.stages.last()) else { return };
        let elapsed = started.elapsed();
        if self.stopped || self.mid_line || elapsed < DELAY {
            return;
        }
        let line = Line {
            frame: self.frame,
            label: &stage.label,
            count: stage.count,
            elapsed,
            unicode: self.style.unicode,
            color: self.style.color,
        };
        let Some((mut text, columns)) = line.render(terminal::stderr_columns().saturating_sub(1)) else {
            // The window is too narrow for any frame now.
            self.erase();
            return;
        };
        // Blank what is left of a longer line, then step back to the end of this one.
        if columns < self.drawn {
            let rest = self.drawn - columns;
            text.extend(std::iter::repeat_n(' ', rest));
            text.extend(std::iter::repeat_n('\u{8}', rest));
        }
        write_stderr(&format!("\r{text}"));
        self.drawn = columns;
        self.shown = true;
    }

    /// Blanks the line and puts the cursor at its start.
    fn erase(&mut self) {
        if self.drawn > 0 {
            write_stderr(&format!("\r{}\r", " ".repeat(self.drawn)));
            self.drawn = 0;
        }
    }

    /// Notes whether `text`, just written to the terminal, left the cursor inside a line.
    fn wrote(&mut self, text: &str) {
        if let Some(last) = text.chars().last() {
            self.mid_line = last != '\n';
        }
    }
}

/// One frame of the line.
struct Line<'a> {
    frame: usize,
    label: &'a str,
    count: Option<(usize, usize)>,
    elapsed: Duration,
    unicode: bool,
    color: bool,
}

impl Line<'_> {
    /// The frame's text, `⠋ Packing src 12/113… 1.4s`, and the columns it takes, in at most
    /// `width` columns: a long label is cut. `None` when not even a short label fits.
    fn render(&self, width: usize) -> Option<(String, usize)> {
        let (frames, ellipsis): (&[&str], &str) = if self.unicode { (&BRAILLE, "…") } else { (&ASCII, "...") };
        let frame = frames[self.frame % frames.len()];
        let time = seconds(self.elapsed);
        let mut label = self.label.to_owned();
        if let Some((at, total)) = self.count {
            label.push_str(&format!(" {at}/{total}"));
        }
        // The frame, a space, the label, the ellipsis, a space and the time.
        let fixed = 2 + ellipsis.chars().count() + 1 + time.chars().count();
        let room = width.checked_sub(fixed).filter(|&room| room >= 8)?;
        let label: String = label.chars().take(room).collect();
        let label = label.trim_end();
        let columns = fixed + label.chars().count();
        let mut text = String::new();
        paint(&mut text, frame, CYAN, self.color);
        text.push(' ');
        text.push_str(label);
        text.push_str(ellipsis);
        text.push(' ');
        paint(&mut text, &time, DIM, self.color);
        Some((text, columns))
    }
}

fn paint(out: &mut String, text: &str, style: &str, color: bool) {
    if color {
        out.push_str(style);
        out.push_str(text);
        out.push_str(RESET);
    } else {
        out.push_str(text);
    }
}

/// `0.4s`, `12.3s`, `1m 05s`.
fn seconds(elapsed: Duration) -> String {
    let tenths = elapsed.as_millis() / 100;
    if tenths < 600 {
        format!("{}.{}s", tenths / 10, tenths % 10)
    } else {
        let seconds = tenths / 10;
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

fn write_stderr(text: &str) {
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(text.as_bytes());
    let _ = stderr.flush();
}

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn mode() -> Mode {
    let Some(value) = std::env::var_os("GLOSS_PROGRESS") else { return Mode::Auto };
    match value.to_string_lossy().trim().to_ascii_lowercase().as_str() {
        "" | "auto" => Mode::Auto,
        "always" => Mode::Always,
        "never" => Mode::Never,
        other => {
            std::eprintln!("warning: GLOSS_PROGRESS is \"{other}\"; it takes always, never or auto");
            Mode::Auto
        }
    }
}

/// Whether the line should show, given `GLOSS_PROGRESS`, `-q`, a terminal, `CI` and `TERM=dumb`.
fn wanted(mode: Mode, quiet: bool, terminal: bool, ci: bool, dumb: bool) -> bool {
    match mode {
        Mode::Never => false,
        Mode::Always => !quiet,
        Mode::Auto => !quiet && terminal && !ci && !dumb,
    }
}

/// Turns the line on for this run unless `quiet` (`-q`) or the environment says not to.
pub fn start(quiet: bool) {
    let terminal = std::io::stderr().is_terminal();
    let dumb = std::env::var("TERM").is_ok_and(|term| term == "dumb");
    if !wanted(mode(), quiet, terminal, set("CI"), dumb) {
        return;
    }
    {
        let mut state = lock();
        state.started = Some(Instant::now());
        state.style = Style {
            unicode: terminal::unicode(),
            color: terminal && terminal::ansi_stderr() && !dumb && !set("NO_COLOR"),
            stdout_terminal: std::io::stdout().is_terminal(),
        };
    }
    ON.store(true, Ordering::SeqCst);
    // If the thread can't start, the line just never draws.
    let _ = std::thread::Builder::new().name("gloss-progress".to_owned()).spawn(frames);
}

/// The frame thread: draws the line every [`TICK`] until [`finish`].
fn frames() {
    let mut state = lock();
    while !state.stopped {
        state = match WAKE.wait_timeout(state, TICK) {
            Ok((state, _)) => state,
            Err(poisoned) => poisoned.into_inner().0,
        };
        state.frame = state.frame.wrapping_add(1);
        state.draw();
    }
}

/// A stage of the command, shown on the line until it is dropped.
#[must_use = "the stage ends when this is dropped"]
pub struct Stage {
    /// `None` when the line is off.
    id: Option<u64>,
}

/// Shows `label`, such as `Probing types with luau-lsp`, on the line until the [`Stage`] drops.
pub fn stage(label: impl Into<String>) -> Stage {
    if !ON.load(Ordering::Relaxed) {
        return Stage { id: None };
    }
    let mut state = lock();
    state.next_id += 1;
    let id = state.next_id;
    state.stages.push(Running { id, label: label.into(), count: None });
    state.draw();
    Stage { id: Some(id) }
}

impl Stage {
    /// Moves on to the next step of the stage, named `label`, without a count.
    pub fn next(&self, label: impl Into<String>) {
        let Some(id) = self.id else { return };
        let mut state = lock();
        if let Some(running) = state.stages.iter_mut().find(|running| running.id == id) {
            running.label = label.into();
            running.count = None;
        }
        state.draw();
    }

    /// Shows which of `total` items the stage is at after its label: `Reading packages 2/5`.
    pub fn count(&self, at: usize, total: usize) {
        let Some(id) = self.id else { return };
        let mut state = lock();
        if let Some(running) = state.stages.iter_mut().find(|running| running.id == id) {
            running.count = Some((at, total));
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let Some(id) = self.id else { return };
        let mut state = lock();
        state.stages.retain(|running| running.id != id);
        if state.stages.is_empty() {
            state.erase();
        } else {
            state.draw();
        }
    }
}

/// The CLI's `print!`: writes `text` to stdout, clearing the line first if stdout is a terminal.
pub fn out(text: &str) {
    if !ON.load(Ordering::Relaxed) {
        std::print!("{text}");
        return;
    }
    let mut state = lock();
    if state.style.stdout_terminal {
        state.erase();
        std::print!("{text}");
        let _ = std::io::stdout().flush();
        state.wrote(text);
    } else {
        drop(state);
        std::print!("{text}");
    }
}

/// The CLI's `eprint!`: writes `text` to stderr, clearing the line first.
pub fn err(text: &str) {
    if !ON.load(Ordering::Relaxed) {
        std::eprint!("{text}");
        return;
    }
    let mut state = lock();
    state.erase();
    std::eprint!("{text}");
    state.wrote(text);
}

/// Clears the line for good; with `summary`, prints `finished in 4.21s` if the line was shown.
pub fn finish(summary: bool) {
    if !ON.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut state = lock();
    state.stopped = true;
    state.stages.clear();
    state.erase();
    let elapsed = state.started.filter(|_| state.shown).map(|started| started.elapsed());
    drop(state);
    WAKE.notify_all();
    if summary && let Some(elapsed) = elapsed {
        std::eprintln!("finished in {:.2}s", elapsed.as_secs_f64());
    }
}

/// Clears the line before a panic message, without waiting on a lock the panic may hold.
pub fn clear_for_panic() {
    if !ON.swap(false, Ordering::SeqCst) {
        return;
    }
    for _ in 0..20 {
        let mut state = match STATE.try_lock() {
            Ok(state) => state,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        state.stopped = true;
        state.erase();
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(label: &str, count: Option<(usize, usize)>, millis: u64, unicode: bool) -> Line<'_> {
        Line { frame: 0, label, count, elapsed: Duration::from_millis(millis), unicode, color: false }
    }

    #[test]
    fn frames_show_the_stage_and_the_time() {
        let (text, columns) = line("Probing types with luau-lsp", None, 3_250, true).render(79).unwrap();
        assert_eq!(text, "⠋ Probing types with luau-lsp… 3.2s");
        assert_eq!(columns, text.chars().count());
        let (text, _) = line("Packing src", Some((12, 113)), 1_400, false).render(79).unwrap();
        assert_eq!(text, "| Packing src 12/113... 1.4s");
    }

    #[test]
    fn frames_fit_the_window() {
        let long = "Type-checking guide examples with luau-lsp";
        let (text, columns) = line(long, None, 65_000, true).render(30).unwrap();
        assert_eq!(text, "⠋ Type-checking guide… 1m 05s");
        assert_eq!(columns, 29);
        assert!(line(long, None, 0, true).render(12).is_none(), "too narrow for any label");
    }

    #[test]
    fn colour_wraps_the_frame_and_the_time() {
        let mut colored = line("Reading packages", Some((2, 5)), 400, true);
        colored.color = true;
        let (text, columns) = colored.render(79).unwrap();
        assert_eq!(text, "\x1b[36m⠋\x1b[0m Reading packages 2/5… \x1b[2m0.4s\x1b[0m");
        assert_eq!(columns, "⠋ Reading packages 2/5… 0.4s".chars().count());
    }

    #[test]
    fn times_read_in_seconds_then_minutes() {
        assert_eq!(seconds(Duration::from_millis(0)), "0.0s");
        assert_eq!(seconds(Duration::from_millis(12_345)), "12.3s");
        assert_eq!(seconds(Duration::from_millis(59_999)), "59.9s");
        assert_eq!(seconds(Duration::from_secs(60)), "1m 00s");
        assert_eq!(seconds(Duration::from_secs(605)), "10m 05s");
    }

    #[test]
    fn the_line_shows_in_terminals_unless_told_otherwise() {
        assert!(wanted(Mode::Auto, false, true, false, false));
        assert!(!wanted(Mode::Auto, false, false, false, false), "not a terminal");
        assert!(!wanted(Mode::Auto, false, true, true, false), "CI");
        assert!(!wanted(Mode::Auto, false, true, false, true), "TERM=dumb");
        assert!(!wanted(Mode::Auto, true, true, false, false), "-q");
        assert!(wanted(Mode::Always, false, false, true, true));
        assert!(!wanted(Mode::Always, true, false, false, false), "-q wins");
        assert!(!wanted(Mode::Never, false, true, false, false));
    }
}
