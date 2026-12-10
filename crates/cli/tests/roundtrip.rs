//! Round-trip tests of `slim`, `fix`, `sync`, `eject` and `inline` on seeded projects from
//! `roundtrip/generate.rs`: dry runs write nothing; writes are idempotent, change only comments,
//! keep the model, line endings and BOM, and never trip the safety net; eject/inline round-trip.
//!
//! `GLOSS_ROUNDTRIP_CASES` (default [`DEFAULT_CASES`]) and `GLOSS_ROUNDTRIP_SEED` (default 1)
//! pick the seeds: `GLOSS_ROUNDTRIP_SEED=<seed> GLOSS_ROUNDTRIP_CASES=1` reruns one failure.
//! `GLOSS_ROUNDTRIP_THREADS` sets the threads (default: one per core), and
//! `GLOSS_ROUNDTRIP_DUMP=<dir>` writes each project to `<dir>/seed-<seed>`.

#[path = "roundtrip/generate.rs"]
mod generate;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use gloss_syntax::full_moon::LuaVersion;
use gloss_syntax::full_moon::tokenizer::{Lexer, LexerResult, Symbol, TokenType};
use serde_json::Value;

/// Cases per run by default: about 20 seconds in a debug build on 16 cores.
const DEFAULT_CASES: u64 = 64;

/// Files by path relative to the project root, with `/` separators.
type Tree = BTreeMap<String, Vec<u8>>;

/// Per step, how many cases ran it and changed files: printed so passing means something.
static COVERAGE: Mutex<BTreeMap<String, (u64, u64)>> = Mutex::new(BTreeMap::new());

fn count(step: &str, changed: bool) {
    let mut coverage = COVERAGE.lock().unwrap();
    let entry = coverage.entry(step.to_owned()).or_default();
    entry.0 += 1;
    entry.1 += u64::from(changed);
}

#[test]
fn generated_projects_keep_the_promises_of_the_commands_that_edit_files() {
    let cases = env_number("GLOSS_ROUNDTRIP_CASES").unwrap_or(DEFAULT_CASES);
    let first = env_number("GLOSS_ROUNDTRIP_SEED").unwrap_or(1);
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get() as u64);
    let threads = env_number("GLOSS_ROUNDTRIP_THREADS").unwrap_or(cores).clamp(1, cases.max(1));
    let next = AtomicU64::new(0);
    let failures: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= cases {
                        break;
                    }
                    let seed = first + index;
                    if let Err(report) = run_case(seed) {
                        failures.lock().unwrap().push((seed, report));
                    }
                }
            });
        }
    });
    eprintln!("cases {first}..{}: steps run, and how many changed files:", first + cases);
    for (step, (runs, changed)) in COVERAGE.lock().unwrap().iter() {
        eprintln!("  {step}: {runs} runs, {changed} changed files");
    }
    let mut failures = failures.into_inner().unwrap();
    if failures.is_empty() {
        return;
    }
    failures.sort();
    let seeds: Vec<String> = failures.iter().map(|(seed, report)| format!("{seed} ({})", first_line(report))).collect();
    let mut message = format!("{} of {cases} cases failed: {}\n\n", failures.len(), seeds.join(", "));
    for (_, report) in failures.iter().take(3) {
        message.push_str(report);
        message.push('\n');
    }
    panic!("{message}");
}

fn env_number(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|value| value.trim().parse().ok())
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

/// Runs every check on the project of `seed`. `Err` is the failure report.
fn run_case(seed: u64) -> Result<(), String> {
    let project = generate::project(seed);
    if let Ok(dump) = std::env::var("GLOSS_ROUNDTRIP_DUMP") {
        write_tree(&Path::new(&dump).join(format!("seed-{seed}")), &project.files);
    }
    let base = std::env::temp_dir().join(format!("gloss-roundtrip-{}-{seed}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let mut case = Case { project: &project, base: base.clone(), copies: 0 };
    let result = check_case(&mut case);
    let _ = fs::remove_dir_all(&base);
    result.map_err(|failure| failure.report(&project))
}

/// One failed property.
struct Failure {
    property: &'static str,
    detail: String,
}

impl Failure {
    fn report(&self, project: &generate::Project) -> String {
        let mut out = format!(
            "seed {}: {}: {}\n(canonical: {}, split: {}, docs folder: {})\nthe project:\n",
            project.seed, self.property, self.detail, project.canonical, project.split, project.docs_folder
        );
        out.push_str(&show_tree(&project.files));
        out
    }
}

fn fail<T>(property: &'static str, detail: impl Into<String>) -> Result<T, Failure> {
    Err(Failure { property, detail: detail.into() })
}

/// The files of a tree under headers, with `\r`, the BOM and a missing final newline shown.
fn show_tree(tree: &Tree) -> String {
    let mut out = String::new();
    for (path, bytes) in tree {
        out.push_str(&format!("==== {path} ====\n{}\n", show(bytes)));
    }
    out
}

fn show(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.replace('\u{feff}', "<BOM>").replace('\r', "<CR>");
    if text.ends_with('\n') { text } else { format!("{text}<no final newline>\n") }
}

/// The first line where two texts differ, with a little context.
fn first_difference(before: &[u8], after: &[u8]) -> String {
    let (a, b) = (show(before), show(after));
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let at = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    let from = at.saturating_sub(2);
    let mut out = format!("first difference at line {}:\n", at + 1);
    for line in a.iter().skip(from).take(6) {
        out.push_str(&format!("  - {line}\n"));
    }
    for line in b.iter().skip(from).take(6) {
        out.push_str(&format!("  + {line}\n"));
    }
    out
}

/// A tree difference, named by file.
fn tree_difference(before: &Tree, after: &Tree) -> String {
    let mut out = String::new();
    for path in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        match (before.get(path), after.get(path)) {
            (Some(_), None) => out.push_str(&format!("{path}: removed\n")),
            (None, Some(bytes)) => out.push_str(&format!("{path}: added\n{}", show(bytes))),
            (Some(a), Some(b)) if a != b => out.push_str(&format!("{path}: {}", first_difference(a, b))),
            _ => {}
        }
    }
    out
}

/// The fresh copies a case works on.
struct Case<'p> {
    project: &'p generate::Project,
    base: PathBuf,
    copies: usize,
}

impl Case<'_> {
    /// A new directory holding the project as generated.
    fn fresh(&mut self, label: &str) -> PathBuf {
        self.copies += 1;
        let dir = self.base.join(format!("{}-{label}", self.copies));
        write_tree(&dir, &self.project.files);
        dir
    }
}

fn write_tree(dir: &Path, tree: &Tree) {
    for (path, bytes) in tree {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

fn read_tree(dir: &Path) -> Tree {
    fn walk(root: &Path, dir: &Path, out: &mut Tree) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(relative, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = Tree::new();
    walk(dir, dir, &mut out);
    out
}

/// What one run of the binary did.
struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    command: String,
}

fn gloss(dir: &Path, args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_gloss"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .output()
        .expect("the gloss binary runs");
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        stderr: String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"),
        command: format!("gloss {}", args.join(" ")),
    }
}

impl Run {
    /// Fails unless the exit code is in `codes`; 2 is the safety net (or an error), 101 a crash.
    fn expect(&self, codes: &[i32]) -> Result<&Run, Failure> {
        match self.code {
            Some(code) if codes.contains(&code) => Ok(self),
            Some(2) => fail("the safety net fired", format!("`{}` exited with 2:\n{}", self.command, self.stderr)),
            code => fail(
                "unexpected exit code",
                format!("`{}` exited with {code:?}, expected one of {codes:?}:\n{}{}", self.command, self.stdout, self.stderr),
            ),
        }
    }
}

/// `args` with more arguments after them.
fn with(args: &[&str], more: &[&'static str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).chain(more.iter().map(|arg| (*arg).to_owned())).collect()
}

fn gloss_with(dir: &Path, args: &[&str], more: &[&'static str]) -> Run {
    let all = with(args, more);
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    gloss(dir, &all)
}

fn check_case(case: &mut Case) -> Result<(), Failure> {
    let t0 = case.project.files.clone();
    let dir = case.fresh("model");
    let model0 = build(&dir)?;
    // A generated project must be valid, or the properties prove little.
    for package in model0["packages"].as_array().into_iter().flatten() {
        if package["parse_errors"].as_array().is_some_and(|errors| !errors.is_empty()) {
            return fail("the generator wrote code that does not parse", package["parse_errors"].to_string());
        }
    }
    let twice: Vec<String> = findings(&model0).into_iter().filter(|finding| finding.starts_with("\"conflict\"")).collect();
    if !twice.is_empty() {
        return fail("the generator documented an item twice", twice.join("\n"));
    }

    // No chain below dry-runs `inline` on a project with nothing to inline.
    if !case.project.docs_folder {
        let run = gloss(&dir, &["inline", "--all"]);
        run.expect(&[0])?;
        same_tree(&t0, &read_tree(&dir), "`gloss inline --all` without --write")?;
    }

    // slim, with and without hover lines: the model and the code stay.
    for args in [&["slim"][..], &["slim", "--hover-lines"][..]] {
        let dir = case.fresh("slim");
        let step = step(&dir, &t0, args, &model0)?;
        same_model(&model0, &build(&dir)?, &format!("`gloss {}`", args.join(" ")))?;
        same_code(&t0, &step.after, args[0])?;
    }

    // fix, safe and suggested: only comments change.
    for args in [&["fix"][..], &["fix", "--suggested"][..]] {
        let dir = case.fresh("fix");
        let step = step(&dir, &t0, args, &model0)?;
        same_code(&t0, &step.after, "fix")?;
    }

    // sync: never touches source files.
    {
        let dir = case.fresh("sync");
        let step = step(&dir, &t0, &["sync"], &model0)?;
        for (path, bytes) in &t0 {
            if path.ends_with(".luau") && step.after.get(path) != Some(bytes) {
                return fail("sync changed a source file", path.clone());
            }
        }
    }

    // eject, inline, eject.
    let dir = case.fresh("eject");
    let e1 = step(&dir, &t0, &["eject", "--all"], &model0)?;
    for (heading, what) in [
        ("used the hover line under the doc comment as the summary of", "eject: promoted a hover line"),
        ("used the first sentence as the summary of", "eject: cut a summary"),
        ("wrote the members of", "eject: wrote members group by group"),
    ] {
        count(what, e1.run.stderr.contains(heading));
    }
    if case.project.canonical && !case.project.docs_folder {
        count("eject on a canonical project", e1.after != t0);
    }
    let model_e1 = build(&dir)?;
    same_code(&t0, &e1.after, "eject")?;
    eject_kept_the_model(&model0, &model_e1, &e1.run.stderr, &t0)?;

    let i1 = step(&dir, &e1.after, &["inline", "--all"], &model_e1)?;
    let model_i1 = build(&dir)?;
    same_code(&e1.after, &i1.after, "inline")?;
    inline_kept_the_model(&model_e1, &model_i1, &model0, !case.project.docs_folder)?;

    if !case.project.docs_folder {
        // The docs folder is gone again, folders included.
        let docs: Vec<&String> = i1.after.keys().filter(|path| path.starts_with("docs/")).collect();
        if !docs.is_empty() || dir.join("docs").exists() {
            return fail("eject then inline left a docs folder", format!("{docs:?}"));
        }
        if case.project.canonical {
            same_tree(&t0, &i1.after, "eject then inline, on a canonical project")?;
        }
    }

    let e2 = step(&dir, &i1.after, &["eject", "--all"], &model_i1)?;
    if !case.project.docs_folder {
        same_tree(&e1.after, &e2.after, "eject, inline, eject: the second eject against the first")?;
    } else {
        // Hand-written entries come back in `eject`'s form, so compare one cycle later.
        let model_e2 = build(&dir)?;
        let i2 = step(&dir, &e2.after, &["inline", "--all"], &model_e2)?;
        let model_i2 = build(&dir)?;
        let e3 = step(&dir, &i2.after, &["eject", "--all"], &model_i2)?;
        same_tree(&e2.after, &e3.after, "eject, inline, eject, inline, eject: the third eject against the second")?;
    }
    Ok(())
}

/// What a `--write` step left.
struct Step {
    after: Tree,
    /// The `--write` run.
    run: Run,
}

/// Runs `args` on `dir`, whose files are `before`: dry, `--check`, `--write`, then `--check`
/// and `--write` again, checking dry runs, idempotence, exit codes and line endings.
fn step(dir: &Path, before: &Tree, args: &[&str], model: &Value) -> Result<Step, Failure> {
    let name = format!("`gloss {}`", args.join(" "));

    // Dry runs.
    let dry = gloss(dir, args);
    dry.expect(&[0])?;
    same_tree(before, &read_tree(dir), &format!("{name} without --write"))?;
    let check = gloss_with(dir, args, &["--check"]);
    check.expect(&[0, 1])?;
    same_tree(before, &read_tree(dir), &format!("{name} --check"))?;
    let named = diff_files(&dry.stdout);

    // The write.
    let run = gloss_with(dir, args, &["--write"]);
    run.expect(&[0])?;
    let after = read_tree(dir);
    let changed: BTreeSet<String> = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .cloned()
        .collect();
    if changed != named {
        return fail(
            "--write changed other files than the dry run showed",
            format!("{name}: the diff names {named:?}, --write changed {changed:?}\n{}", tree_difference(before, &after)),
        );
    }
    if (check.code == Some(1)) != !changed.is_empty() {
        return fail(
            "--check disagrees with --write",
            format!("{name} --check exited {:?}, and --write changed {changed:?}", check.code),
        );
    }
    line_endings_kept(before, &after, &changed, model, &name)?;
    count(&name, !changed.is_empty());

    // Idempotent.
    let again = gloss_with(dir, args, &["--check"]);
    if again.code != Some(0) {
        again.expect(&[0, 1])?;
        let rerun = gloss_with(dir, args, &[]);
        return fail(
            "not idempotent",
            format!("{name} --check exits {:?} right after --write:\n{}{}", again.code, rerun.stdout, rerun.stderr),
        );
    }
    gloss_with(dir, args, &["--write"]).expect(&[0])?;
    same_tree(&after, &read_tree(dir), &format!("a second {name} --write"))?;
    Ok(Step { after, run })
}

/// The files a dry run's diff names (`--- a/path`, `+++ b/path`).
fn diff_files(stdout: &str) -> BTreeSet<String> {
    stdout
        .lines()
        .filter_map(|line| line.strip_prefix("--- a/").or_else(|| line.strip_prefix("+++ b/")))
        .map(str::to_owned)
        .collect()
}

fn same_tree(before: &Tree, after: &Tree, what: &str) -> Result<(), Failure> {
    if before == after {
        return Ok(());
    }
    let property = if what.contains("without --write") || what.ends_with("--check") {
        "a dry run wrote files"
    } else if what.contains("second") && what.contains("--write") {
        "not idempotent"
    } else {
        "the round trip changed files"
    };
    fail(property, format!("{what}:\n{}", tree_difference(before, after)))
}

fn build(dir: &Path) -> Result<Value, Failure> {
    let run = gloss(dir, &["build"]);
    run.expect(&[0])?;
    serde_json::from_str(&run.stdout).or_else(|error| fail("gloss build gave no JSON", error.to_string()))
}

/// The packages of a `gloss build` model without line numbers or doc provenance, which moves by
/// design. Findings go too, as in `verify::content`: [`no_new_findings`] checks them instead.
fn content(model: &Value) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for key in ["line", "end_line", "signature_line", "review_line", "note"] {
                    map.remove(key);
                }
                map.values_mut().for_each(strip);
            }
            Value::Array(values) => values.iter_mut().for_each(strip),
            _ => {}
        }
    }
    fn unfile(value: &mut Value) {
        if let Value::Array(values) = value {
            for value in values {
                if let Value::Object(map) = value {
                    map.remove("file");
                }
            }
        }
    }
    let mut packages = model["packages"].clone();
    for package in packages.as_array_mut().into_iter().flatten() {
        if let Some(map) = package.as_object_mut() {
            map.remove("issues");
        }
        for key in ["unresolved", "parse_errors"] {
            unfile(&mut package[key]);
        }
        if let Some(items) = package["items"].as_object_mut() {
            for item in items.values_mut() {
                if let Value::Object(map) = item {
                    for key in ["doc", "summary_comment", "note"] {
                        map.remove(key);
                    }
                    if let Some(links) = map.get_mut("links") {
                        unfile(links);
                    }
                }
            }
        }
        strip(package);
    }
    packages
}

/// Checks that the model is unchanged and has no new findings.
fn same_model(before: &Value, after: &Value, what: &str) -> Result<(), Failure> {
    no_new_findings(before, after, what)?;
    let (a, b) = (content(before), content(after));
    if a == b {
        return Ok(());
    }
    fail("the model changed", format!("{what}:\n{}", json_difference(&a, &b, "")))
}

/// A raw model's findings as `kind id: message`, without line numbers, which edits move.
fn findings(model: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for package in model["packages"].as_array().into_iter().flatten() {
        for issue in package["issues"].as_array().into_iter().flatten() {
            let message = without_line_numbers(issue["message"].as_str().unwrap_or_default());
            out.insert(format!("{} {}: {message}", issue["kind"], issue["id"]));
        }
    }
    out
}

/// `src/init.luau:14` becomes `src/init.luau:N`.
fn without_line_numbers(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut chars = message.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == ':' && (out.ends_with(".luau:") || out.ends_with(".md:")) && chars.peek().is_some_and(char::is_ascii_digit) {
            while chars.next_if(char::is_ascii_digit).is_some() {}
            out.push('N');
        }
    }
    out
}

/// A command that keeps the docs may drop a finding with a tag it deletes, but never adds one.
fn no_new_findings(before: &Value, after: &Value, what: &str) -> Result<(), Failure> {
    let old = findings(before);
    let new: Vec<String> = findings(after).difference(&old).cloned().collect();
    if new.is_empty() {
        return Ok(());
    }
    fail("a command added findings", format!("{what}:\n  {}", new.join("\n  ")))
}

/// Where two JSON values differ, one line per difference.
fn json_difference(a: &Value, b: &Value, at: &str) -> String {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            let mut out = String::new();
            for key in keys {
                let (p, q) = (x.get(key).unwrap_or(&Value::Null), y.get(key).unwrap_or(&Value::Null));
                if p != q {
                    out.push_str(&json_difference(p, q, &format!("{at}/{key}")));
                }
            }
            out
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            let mut out = String::new();
            for (index, (p, q)) in x.iter().zip(y).enumerate() {
                if p != q {
                    out.push_str(&json_difference(p, q, &format!("{at}/{index}")));
                }
            }
            out
        }
        _ => format!("  {at}: {a} -> {b}\n"),
    }
}

/// The items of each package of a content value, by package name.
fn items(content: &Value) -> BTreeMap<String, serde_json::Map<String, Value>> {
    let mut out = BTreeMap::new();
    for package in content.as_array().into_iter().flatten() {
        let name = package["name"].as_str().unwrap_or_default().to_owned();
        out.insert(name, package["items"].as_object().cloned().unwrap_or_default());
    }
    out
}

/// The package fields of a content value but its items.
fn package_fields(content: &Value) -> Vec<Value> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .map(|package| {
            let mut package = package.clone();
            if let Some(map) = package.as_object_mut() {
                map.remove("items");
            }
            package
        })
        .collect()
}

/// Whether two member orders make the same page, which groups members by their first `@tag`.
fn same_groups(items: &serde_json::Map<String, Value>, a: &Value, b: &Value) -> bool {
    let groups = |order: &Value| {
        let mut out: Vec<(Option<String>, Vec<String>)> = Vec::new();
        for id in order.as_array().into_iter().flatten().filter_map(Value::as_str) {
            let group = items.get(id).and_then(|item| item["attrs"]["tags"][0].as_str()).map(str::to_owned);
            match out.iter_mut().find(|(name, _)| *name == group) {
                Some((_, list)) => list.push(id.to_owned()),
                None => out.push((group, vec![id.to_owned()])),
            }
        }
        out
    };
    let len = |order: &Value| order.as_array().map_or(0, Vec::len);
    len(a) == len(b) && groups(a) == groups(b)
}

/// The `  id: text` lines under the stderr line that starts with `heading`.
fn listed(stderr: &str, heading: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut lines = stderr.lines().skip_while(|line| !line.starts_with(heading));
    if lines.next().is_none() {
        return out;
    }
    for line in lines.take_while(|line| line.starts_with("  ")) {
        if let Some((id, text)) = line.trim_start().split_once(": ") {
            out.insert(id.to_owned(), text.to_owned());
        }
    }
    out
}

/// Checks that `eject` changed the model only in the ways it lists and documents.
fn eject_kept_the_model(before: &Value, after: &Value, stderr: &str, files: &Tree) -> Result<(), Failure> {
    no_new_findings(before, after, "`gloss eject --all`")?;
    let promoted = listed(stderr, "used the hover line under the doc comment as the summary of");
    let shortened = listed(stderr, "used the first sentence as the summary of");
    let (a, b) = (content(before), content(after));
    if package_fields(&a) != package_fields(&b) {
        return fail("eject changed the model", json_difference(&a, &b, ""));
    }
    let (old_items, new_items) = (items(&a), items(&b));
    for (package, old) in &old_items {
        let new = new_items.get(package).cloned().unwrap_or_default();
        if old.keys().collect::<Vec<_>>() != new.keys().collect::<Vec<_>>() {
            return fail("eject changed the model", format!("items added or removed:\n{}", json_difference(&a, &b, "")));
        }
        // Summaries that change: those `eject` lists, and the class types that follow them.
        let changed: Vec<&String> = old.keys().filter(|id| old[*id]["summary"] != new[*id]["summary"]).collect();
        let led: Vec<(&Value, &Value)> = changed
            .iter()
            .filter(|id| promoted.contains_key(**id) || shortened.contains_key(**id))
            .map(|id| (&old[*id]["summary"], &new[*id]["summary"]))
            .collect();
        for id in &changed {
            let (was, now) = (&old[*id]["summary"], &new[*id]["summary"]);
            if let Some(text) = promoted.get(*id) {
                // The summary is now the hover line, as written in the source.
                let hover = hover_line(before, package, id, files);
                if now.as_str() != Some(text.as_str()) || hover.as_deref() != Some(text.as_str()) {
                    return fail(
                        "eject changed a summary in a way it does not document",
                        format!("{id}: promoted to {now}, listed as {text:?}, hover line {hover:?}"),
                    );
                }
            } else if let Some(text) = shortened.get(*id) {
                let words = |value: &Value| value.as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
                if now.as_str() != Some(text.as_str()) || !words(was).starts_with(&words(now)) {
                    return fail(
                        "eject changed a summary in a way it does not document",
                        format!("{id}: cut from {was} to {now}, listed as {text:?}"),
                    );
                }
            } else if !(id.starts_with("type ") && led.contains(&(was, now))) {
                return fail(
                    "eject changed the model",
                    format!("{id}: summary {was} -> {now}, which eject did not list\n{stderr}"),
                );
            }
        }
        for (id, item) in old {
            let other = &new[id];
            let mut x = item.clone();
            let mut y = other.clone();
            let summary_changed = x["summary"] != y["summary"];
            for key in ["summary", "members"] {
                x.as_object_mut().unwrap().remove(key);
                y.as_object_mut().unwrap().remove(key);
            }
            if summary_changed {
                // The links of the summary go with it.
                x.as_object_mut().unwrap().remove("links");
                y.as_object_mut().unwrap().remove("links");
            }
            if x != y {
                return fail("eject changed the model", format!("{id}:\n{}", json_difference(&x, &y, "")));
            }
            if item["members"] != other["members"] && !same_groups(&new, &item["members"], &other["members"]) {
                return fail(
                    "eject reordered members on the page",
                    format!("{id}: {} -> {}", item["members"], other["members"]),
                );
            }
        }
    }
    Ok(())
}

/// The text of the `--` hover line the raw model of `before` records under `id`'s doc comment.
fn hover_line(before: &Value, package: &str, id: &str, files: &Tree) -> Option<String> {
    let package = before["packages"].as_array()?.iter().find(|p| p["name"] == package)?;
    let note = &package["items"][id]["note"];
    let (file, line) = (note["file"].as_str()?, note["line"].as_u64()?);
    let text = String::from_utf8_lossy(files.get(file)?).replace('\u{feff}', "");
    let line = text.lines().nth(usize::try_from(line).ok()? - 1)?;
    Some(line.trim().trim_start_matches("--").trim().to_owned())
}

/// Checks that `inline` changed only member order, to the same groups, and back to the code
/// order of `original` (before `eject`) when `code_order`. `original`'s findings may come back.
fn inline_kept_the_model(before: &Value, after: &Value, original: &Value, code_order: bool) -> Result<(), Failure> {
    let mut known = findings(original);
    known.extend(findings(before));
    let new: Vec<String> = findings(after).difference(&known).cloned().collect();
    if !new.is_empty() {
        return fail("a command added findings", format!("`gloss inline --all`:\n  {}", new.join("\n  ")));
    }
    let original = code_order.then_some(original);
    let (a, b) = (content(before), content(after));
    if package_fields(&a) != package_fields(&b) {
        return fail("inline changed the model", json_difference(&a, &b, ""));
    }
    let (old_items, new_items) = (items(&a), items(&b));
    let first = original.map(|model| items(&content(model)));
    for (package, old) in &old_items {
        let new = new_items.get(package).cloned().unwrap_or_default();
        if old.keys().collect::<Vec<_>>() != new.keys().collect::<Vec<_>>() {
            return fail("inline changed the model", format!("items added or removed:\n{}", json_difference(&a, &b, "")));
        }
        for (id, item) in old {
            let mut x = item.clone();
            let mut y = new[id].clone();
            x.as_object_mut().unwrap().remove("members");
            y.as_object_mut().unwrap().remove("members");
            if x != y {
                return fail("inline changed the model", format!("{id}:\n{}", json_difference(&x, &y, "")));
            }
            let members = &new[id]["members"];
            if item["members"] != *members && !same_groups(&new, &item["members"], members) {
                return fail("inline reordered members on the page", format!("{id}: {} -> {members}", item["members"]));
            }
            let code_order = first.as_ref().and_then(|first| first.get(package)).map(|first| &first[id]["members"]);
            if let Some(code_order) = code_order
                && code_order != members
            {
                return fail("inline did not put members back in code order", format!("{id}: {code_order} -> {members}"));
            }
        }
    }
    Ok(())
}

/// Checks that every `.luau` file keeps its tokens, comments and whitespace aside; for `fix`,
/// a separator before a `}` may differ, as `field-line` splits one-line types.
fn same_code(before: &Tree, after: &Tree, command: &str) -> Result<(), Failure> {
    for path in before.keys().chain(after.keys()).filter(|path| path.ends_with(".luau")).collect::<BTreeSet<_>>() {
        let (Some(a), Some(b)) = (before.get(path), after.get(path)) else {
            return fail("a command added or removed a source file", format!("{command}: {path}"));
        };
        if a == b {
            continue;
        }
        let (mut x, mut y) = (tokens(a), tokens(b));
        if command == "fix" {
            x = without_trailing_separators(x);
            y = without_trailing_separators(y);
        }
        if x != y {
            let at = x.iter().zip(&y).position(|(p, q)| p != q).unwrap_or(x.len().min(y.len()));
            return fail(
                "a command changed code",
                format!(
                    "{command} changed the tokens of {path} at token {at}: {:?} -> {:?}\n{}",
                    x.get(at),
                    y.get(at),
                    first_difference(a, b)
                ),
            );
        }
    }
    Ok(())
}

/// `tokens` without a `,` or `;` right before a `}`.
fn without_trailing_separators(tokens: Vec<TokenType>) -> Vec<TokenType> {
    let closes = |token: &TokenType| matches!(token, TokenType::Symbol { symbol: Symbol::RightBrace });
    let separates =
        |token: &TokenType| matches!(token, TokenType::Symbol { symbol: Symbol::Comma | Symbol::Semicolon });
    let mut out: Vec<TokenType> = Vec::with_capacity(tokens.len());
    for token in tokens {
        if closes(&token) && out.last().is_some_and(separates) {
            out.pop();
        }
        out.push(token);
    }
    out
}

/// The tokens of Luau source that are not comments or whitespace.
fn tokens(bytes: &[u8]) -> Vec<TokenType> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let tokens = match Lexer::new(text, LuaVersion::luau()).collect() {
        LexerResult::Ok(tokens) | LexerResult::Recovered(tokens, _) => tokens,
        LexerResult::Fatal(_) => return Vec::new(),
    };
    tokens.into_iter().map(|token| token.token_type().clone()).filter(|token| !token.is_trivia()).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endings {
    /// No line break at all.
    None,
    Lf,
    Crlf,
    Mixed,
}

fn endings(bytes: &[u8]) -> Endings {
    let breaks = bytes.iter().filter(|&&b| b == b'\n').count();
    let crlf = bytes.windows(2).filter(|w| w == b"\r\n").count();
    match (breaks, crlf) {
        (0, _) => Endings::None,
        (n, 0) if n > 0 => Endings::Lf,
        (n, m) if n == m => Endings::Crlf,
        _ => Endings::Mixed,
    }
}

fn has_bom(bytes: &[u8]) -> bool {
    bytes.starts_with("\u{feff}".as_bytes())
}

/// Checks the BOM and line endings of the files `changed` from `before` to `after`.
fn line_endings_kept(before: &Tree, after: &Tree, changed: &BTreeSet<String>, model: &Value, name: &str) -> Result<(), Failure> {
    for path in changed {
        let Some(new) = after.get(path) else { continue };
        match before.get(path) {
            Some(old) => {
                if has_bom(old) != has_bom(new) {
                    return fail("the byte-order mark changed", format!("{name}: {path}"));
                }
                let (was, now) = (endings(old), endings(new));
                if was != Endings::None && now != Endings::None && was != now {
                    return fail("line endings changed", format!("{name}: {path} was {was:?}, is {now:?}\n{}", show(new)));
                }
            }
            None => {
                if has_bom(new) {
                    return fail("a new file has a byte-order mark", format!("{name}: {path}"));
                }
                let now = endings(new);
                if now == Endings::Mixed {
                    return fail("a new file mixes line endings", format!("{name}: {path}\n{}", show(new)));
                }
                // A new docs file takes the line endings of its container's source file.
                let container = path.rsplit('/').next().and_then(|file| file.strip_suffix(".md"));
                let source = container.and_then(|id| container_file(model, id));
                if let Some(source) = source.and_then(|file| before.get(&file)) {
                    let want = endings(source);
                    if want != Endings::None && want != Endings::Mixed && now != want {
                        return fail(
                            "a new docs file has other line endings than its container's source file",
                            format!("{name}: {path} is {now:?}, its source is {want:?}"),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

/// The source file of container `id` in a raw model: its code's, else its doc comment's.
fn container_file(model: &Value, id: &str) -> Option<String> {
    for package in model["packages"].as_array()? {
        let item = &package["items"][id];
        if let Some(file) = item["code"]["file"].as_str() {
            return Some(file.to_owned());
        }
        if item["doc"]["form"] != "entry"
            && let Some(file) = item["doc"]["file"].as_str()
        {
            return Some(file.to_owned());
        }
    }
    None
}
