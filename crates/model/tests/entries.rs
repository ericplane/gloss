//! Docs-folder entries merged into the model (`build_with_docs`): merge rules, member order,
//! groups, declared items, signature blocks, review markers, issues, and `gloss inline`'s layout.

use std::path::{Path, PathBuf};

use gloss_model::{Declared, DocForm, Issue, IssueKind, Item, Kind, PackageModel, Realm, Suggestion};
use gloss_sidecar::Layout;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
}

fn model(name: &str, with_docs: bool) -> PackageModel {
    model_without(name, with_docs, &[])
}

/// The model with the docs folder, minus the entries for `dropped`, or without docs at all.
fn model_without(name: &str, with_docs: bool, dropped: &[&str]) -> PackageModel {
    let project = gloss_resolve::load(fixture(name));
    assert_eq!(project.packages.len(), 1, "{name}: {:#?}", project.notes);
    let package = &project.packages[0];
    let surface = gloss_resolve::surface(package);
    if !with_docs {
        return gloss_model::build(&project.root, package, &surface);
    }
    let mut docs = gloss_sidecar::load_package(&project.root, &Layout::default(), package.short_name()).expect("docs");
    assert_eq!(docs.len(), 2, "{docs:#?}");
    for file in &mut docs {
        file.entries.retain(|entry| !dropped.contains(&entry.symbol.as_str()));
    }
    gloss_model::build_with_docs(&project.root, package, &surface, &docs)
}

fn entries() -> PackageModel {
    model("entries", true)
}

fn item<'a>(model: &'a PackageModel, id: &str) -> &'a Item {
    model
        .items
        .get(id)
        .unwrap_or_else(|| panic!("no item {id} in {:#?}", model.items.keys().collect::<Vec<_>>()))
}

/// The 1-based line of the first line of `<file>` (relative to the fixture) containing `needle`.
fn line_of(file: &str, needle: &str) -> u32 {
    let text = std::fs::read_to_string(fixture("entries").join(file)).expect("fixture file");
    let index = text
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} is not in entries/{file}"));
    u32::try_from(index + 1).expect("line number")
}

const SERVER: &str = "docs/api/Server.md";
const EXTRA: &str = "docs/api/Server/Extra.md";
const SOURCE: &str = "src/init.luau";

fn issues_at<'a>(model: &'a PackageModel, file: &str, line: u32) -> Vec<&'a Issue> {
    model.issues.iter().filter(|issue| issue.file == file && issue.line == line).collect()
}

fn summary(item: &Item) -> &str {
    item.summary.as_deref().unwrap_or("")
}

fn description(item: &Item) -> &str {
    item.description.as_deref().unwrap_or("")
}

#[test]
fn an_entry_alone_is_the_doc() {
    let m = entries();
    let start = item(&m, "Server.Start");
    let doc = start.doc.as_ref().expect("doc");
    assert_eq!(doc.form, DocForm::Entry);
    assert_eq!(doc.file, SERVER);
    assert_eq!(doc.line, line_of(SERVER, "### `Server.Start`"));
    assert_eq!(doc.end_line, line_of(SERVER, "@yields"));
    assert!(!doc.attached);
    assert!(start.summary_comment.is_none());

    // Every field is derived as for a comment.
    assert_eq!(summary(start), "Starts the server.");
    assert!(start.attrs.yields);
    let signature = start.signature.as_ref().expect("signature");
    assert_eq!(signature.text, "Server.Start(port: number): boolean");
    assert_eq!(signature.params[0].desc.as_deref(), Some("The port to listen on."));
    assert_eq!(signature.returns[0].desc.as_deref(), Some("Whether it started."));

    // The signature block and the review marker.
    assert_eq!(doc.signature.as_deref(), Some("function Server.Start(port: number, host: string): boolean"));
    assert_eq!(doc.review.as_deref(), Some("function Server.Start(port: number): boolean"));
    let flush = item(&m, "Server.Flush").doc.as_ref().expect("doc");
    assert_eq!(flush.signature.as_deref(), Some("function Server.Flush(): number"));
    assert_eq!(flush.review, None);

    // A plain comment above the code is still the item's note.
    let close = item(&m, "Server.Close");
    assert_eq!(close.doc.as_ref().map(|doc| doc.form), Some(DocForm::Entry));
    assert_eq!(summary(close), "Closes the server.");
    let note = close.note.as_ref().expect("note");
    assert_eq!((note.file.as_str(), note.line), (SOURCE, line_of(SOURCE, "A plain note")));

    // A container's entry gives its realm to its members.
    let server = item(&m, "Server");
    assert_eq!(server.doc.as_ref().map(|doc| doc.line), Some(1));
    assert_eq!(summary(server), "The server half of the fixture.");
    assert_eq!(server.attrs.realm, [Realm::Server]);
    assert_eq!(start.attrs.realm, [Realm::Server]);
}

#[test]
fn a_summary_line_in_source_merges_with_the_entry() {
    let m = entries();
    let flush = item(&m, "Server.Flush");
    assert_eq!(summary(flush), "Flushes the queue; see [Server.Start].");
    assert_eq!(
        description(flush),
        "Flushes the queue; see [Server.Start].\n\nEverything queued is sent, then the queue is empty."
    );
    assert_eq!(flush.doc.as_ref().map(|doc| doc.form), Some(DocForm::Entry));
    let line = flush.summary_comment.as_ref().expect("summary comment");
    assert_eq!((line.file.as_str(), line.form, line.attached), (SOURCE, DocForm::TripleDash, true));
    // The link the summary line repeats is one link, the entry's, in the entry's file.
    let links: Vec<_> = flush
        .links
        .iter()
        .map(|link| (link.text.as_str(), link.target.as_deref(), link.line, link.file.as_deref()))
        .collect();
    assert_eq!(
        links,
        [("Server.Start", Some("Server.Start"), Some(line_of(SERVER, "Flushes the queue")), Some(SERVER))]
    );

    // A summary line of placement tags only: the entry gives the summary too.
    let kick = item(&m, "Server.kick");
    assert_eq!(summary(kick), "Kicks a player.");
    assert_eq!(kick.doc.as_ref().map(|doc| doc.form), Some(DocForm::Entry));
    assert_eq!(kick.summary_comment.as_ref().map(|doc| doc.line), Some(line_of(SOURCE, "--- @within Server")));
    assert_eq!(kick.declared, Declared::Code);
    let code = kick.code.as_ref().expect("code");
    assert!(!code.public);
    assert_eq!(code.line, line_of(SOURCE, "function Data.kick"));
}

#[test]
fn a_full_comment_wins_over_an_entry() {
    let m = entries();
    // An entry with content is a conflict at the entry.
    let stop = item(&m, "Server.Stop");
    assert_eq!(stop.doc.as_ref().map(|doc| doc.form), Some(DocForm::Block));
    assert_eq!(summary(stop), "Stops the server.");
    let conflicts: Vec<_> = m.issues.iter().filter(|issue| issue.kind == IssueKind::Conflict).collect();
    assert_eq!(conflicts.len(), 1, "{conflicts:#?}");
    let conflict = conflicts[0];
    assert_eq!((conflict.file.as_str(), conflict.line), (SERVER, line_of(SERVER, "### `Server.Stop`")));
    assert_eq!(conflict.id.as_deref(), Some("Server.Stop"));
    assert_eq!(
        conflict.message,
        format!(
            "`Server.Stop` is documented in both src/init.luau:{} and docs/api/Server.md:{}",
            line_of(SOURCE, "Stops the server.") - 1,
            line_of(SERVER, "### `Server.Stop`")
        )
    );
    assert_eq!(conflict.help.as_deref(), Some("keep one; `gloss eject` or `gloss inline` moves docs between them"));

    // A stub is ignored quietly.
    let ping = item(&m, "Server.Ping");
    assert_eq!(ping.doc.as_ref().map(|doc| doc.form), Some(DocForm::Block));
    assert_eq!(summary(ping), "Checks the connection.");
    assert!(issues_at(&m, SERVER, line_of(SERVER, "### `Server.Ping`")).is_empty());
}

#[test]
fn a_second_entry_is_a_duplicate() {
    let m = entries();
    let line = line_of(EXTRA, "### `Server.Start`");
    let found = issues_at(&m, EXTRA, line);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].kind, IssueKind::Duplicate);
    assert_eq!(found[0].id.as_deref(), Some("Server.Start"));
    assert_eq!(
        found[0].message,
        format!(
            "`Server.Start` already has an entry at docs/api/Server.md:{}; this one is ignored",
            line_of(SERVER, "### `Server.Start`")
        )
    );
    // The first in file order wins.
    assert_eq!(summary(item(&m, "Server.Start")), "Starts the server.");
}

#[test]
fn an_entry_for_nothing_is_an_orphan_with_a_suggestion() {
    let m = entries();
    let found = issues_at(&m, SERVER, line_of(SERVER, "### `Server.Strat`"));
    assert_eq!(found.len(), 1, "{found:#?}");
    let orphan = found[0];
    assert_eq!(orphan.kind, IssueKind::Orphan);
    assert_eq!(orphan.id, None);
    assert_eq!(orphan.message, "`Server.Strat` names no item, so this entry documents nothing");
    assert_eq!(orphan.help.as_deref(), Some("did you mean `Server.Start`?"));
    assert_eq!(
        orphan.suggestion,
        Some(Suggestion { text: "Server.Strat".into(), replacement: "Server.Start".into() })
    );
    assert!(!m.items.contains_key("Server.Strat"));

    // A kind tag cannot declare an item in a container that does not exist.
    let found = issues_at(&m, SERVER, line_of(SERVER, "### `Nowhere.Thing`"));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].kind, IssueKind::Orphan);
    assert_eq!(found[0].message, "`Nowhere.Thing` has `@function`, but `Nowhere` names no container to declare it in");
    assert_eq!(found[0].suggestion, None);
}

#[test]
fn kind_tags_declare_items_in_docs_only() {
    let m = entries();
    let announce = item(&m, "Server.Announce");
    assert_eq!((announce.kind, announce.declared), (Kind::Function, Declared::Docs));
    assert_eq!(announce.parent.as_deref(), Some("Server"));
    assert!(announce.code.is_none());
    assert_eq!(summary(announce), "Announces a message.");
    assert_eq!(announce.signature.as_ref().map(|s| s.text.as_str()), Some("Server.Announce(message: string)"));

    let options = item(&m, "type Server.Options");
    assert_eq!((options.kind, options.declared), (Kind::Type, Declared::Docs));
    assert_eq!(summary(options), "Options for the server.");
    let fields: Vec<_> = options.fields.iter().map(|f| (f.name.as_str(), f.ty.as_deref(), f.desc.as_deref())).collect();
    assert_eq!(fields, [("port", Some("number"), Some("The port."))]);

    // Without entries, neither exists.
    let plain = model("entries", false);
    assert!(!plain.items.contains_key("Server.Announce"));
    assert!(!plain.items.contains_key("type Server.Options"));
}

#[test]
fn stubs_ignore_and_data_table_entries() {
    let m = entries();
    // A stub for an item with no comment is its doc, and documents nothing.
    let reason = item(&m, "Server.Reason");
    assert_eq!(reason.doc.as_ref().map(|doc| doc.form), Some(DocForm::Entry));
    assert!(!reason.is_documented());

    // An entry makes a data-table entry a member, as a comment would.
    let timeout = item(&m, "Server.Reason.Timeout");
    assert_eq!(summary(timeout), "The request timed out.");
    assert!(!m.items.contains_key("Server.Reason.Kicked"));

    // `@ignore` in an entry drops the item.
    assert!(!m.items.contains_key("Server.Debug"));
    assert!(model("entries", false).items.contains_key("Server.Debug"));
}

#[test]
fn an_entry_for_a_hidden_item_waits_quietly() {
    // `Server.Secret` is `@ignore`d in source: its entry is neither an orphan nor a conflict.
    let m = entries();
    assert!(!m.items.contains_key("Server.Secret"));
    assert!(!model("entries", false).items.contains_key("Server.Secret"));
    let line = line_of(EXTRA, "### `Server.Secret`");
    assert!(issues_at(&m, EXTRA, line).is_empty(), "{:#?}", issues_at(&m, EXTRA, line));
    // Nor is a hidden item suggested for an orphan.
    let orphans: Vec<_> = m.issues.iter().filter(|issue| issue.kind == IssueKind::Orphan).collect();
    assert!(orphans.iter().all(|issue| !issue.help.as_deref().unwrap_or("").contains("Secret")), "{orphans:#?}");
}

#[test]
fn an_entry_with_class_declares_a_container() {
    let m = entries();
    let value = item(&m, "Value");
    assert_eq!((value.kind, value.declared), (Kind::Class, Declared::Docs));
    assert_eq!(summary(value), "A value declared in the docs folder only.");
    assert!(m.containers.iter().any(|c| c == "Value"), "{:?}", m.containers);
    assert_eq!(value.doc.as_ref().map(|doc| (doc.form, doc.file.as_str())), Some((DocForm::Entry, EXTRA)));
    // Its members' entries find it, as they would a class a source comment declares.
    assert_eq!(value.members, ["Value:Get"]);
    let get = item(&m, "Value:Get");
    assert_eq!((get.kind, get.declared, get.parent.as_deref()), (Kind::Method, Declared::Docs, Some("Value")));
    assert_eq!(summary(get), "Reads the value.");
    for line in [line_of(EXTRA, "# `Value`"), line_of(EXTRA, "### `Value.Get`")] {
        assert!(issues_at(&m, EXTRA, line).is_empty(), "{:#?}", issues_at(&m, EXTRA, line));
    }
    assert!(!model("entries", false).items.contains_key("Value"));
}

/// An item as JSON, without the two fields that say where its docs are.
fn text_of(item: &Item) -> serde_json::Value {
    let mut item = item.clone();
    item.doc = None;
    item.summary_comment = None;
    serde_json::to_value(&item).expect("json")
}

#[test]
fn a_stub_adds_nothing_but_its_position() {
    let m = entries();
    // The same docs folder without the two stubs (the container's entry still gives realms).
    let plain = model_without("entries", true, &["Server.Count", "Server.Drain"]);

    // A summary line in source and a stub under a group: the summary line alone, no group tag.
    let count = item(&m, "Server.Count");
    assert_eq!(summary(count), "Counts the players.");
    assert_eq!(description(count), "Counts the players.");
    assert!(count.attrs.tags.is_empty(), "{:?}", count.attrs.tags);
    assert_eq!(text_of(count), text_of(item(&plain, "Server.Count")));
    // The stub is still the doc, and the summary line the summary comment.
    let doc = count.doc.as_ref().expect("doc");
    assert_eq!((doc.form, doc.file.as_str()), (DocForm::Entry, SERVER));
    assert_eq!(doc.signature.as_deref(), Some("function Server.Count(): number"));
    let line = count.summary_comment.as_ref().expect("summary comment");
    assert_eq!((line.form, line.line), (DocForm::TripleDash, line_of(SOURCE, "--- Counts the players.")));

    // A stub for an item with no comment: no text and no group.
    let drain = item(&m, "Server.Drain");
    assert_eq!(drain.doc.as_ref().map(|doc| doc.form), Some(DocForm::Entry));
    assert_eq!((drain.summary.as_deref(), drain.description.as_deref()), (None, None));
    assert!(drain.attrs.tags.is_empty(), "{:?}", drain.attrs.tags);
    assert_eq!(text_of(drain), text_of(item(&plain, "Server.Drain")));
    assert!(issues_at(&m, SERVER, line_of(SERVER, "### `Server.Drain`")).is_empty());
}

#[test]
fn members_follow_their_entries() {
    let m = entries();
    // Entry order; a member without an entry stays after the one before it in code.
    assert_eq!(
        item(&m, "Server").members,
        [
            "Server.Flush",
            "Server.Start",
            "Server.Count",
            "Server.Drain",
            "Server.Stop",
            "Server.Ping",
            "Server.Close",
            "Server.Broadcast",
            "Server.kick",
            "Server.ban",
            "Server.mute",
            "Server.Announce",
            "type Server.Options",
            "Server.Reason",
            "Server.Reason.Timeout",
            "Server.Reset",
        ]
    );
    // Groups are the first `@tag`; `Unsorted` is none.
    assert_eq!(item(&m, "Server.Flush").attrs.tags, ["Lifecycle"]);
    assert!(item(&m, "Server.Close").attrs.tags.is_empty());
}

#[test]
fn problems_of_files_and_entries_are_doc_problems() {
    let m = entries();
    let empty = issues_at(&m, SERVER, line_of(SERVER, "### ``"));
    assert_eq!(empty.len(), 1, "{empty:#?}");
    assert_eq!(empty[0].kind, IssueKind::DocProblem);
    assert!(empty[0].message.contains("code span is empty"), "{}", empty[0].message);

    let named = issues_at(&m, EXTRA, line_of(EXTRA, "@function Restart"));
    assert_eq!(named.len(), 1, "{named:#?}");
    assert_eq!(named[0].kind, IssueKind::DocProblem);
    assert_eq!(
        named[0].message,
        "the kind tag names `Restart`, but the heading names `Server.Reset`; the heading's symbol is used"
    );
    let bare = issues_at(&m, EXTRA, line_of(EXTRA, "@param"));
    assert_eq!(bare.len(), 1, "{bare:#?}");
    assert_eq!((bare[0].kind, bare[0].id.as_deref()), (IssueKind::DocProblem, Some("Server.Reset")));
    assert_eq!(summary(item(&m, "Server.Reset")), "Resets the server.");

    // Nothing else in the docs folder is reported.
    let in_docs: Vec<_> = m.issues.iter().filter(|issue| issue.file.starts_with("docs/")).collect();
    assert_eq!(in_docs.len(), 7, "{in_docs:#?}");
}

/// A package `M` from `source` (`src/init.luau`) and `docs` (`docs/api/M.md`) in a temp folder.
fn built(test: &str, source: &str, docs: &str) -> PackageModel {
    let dir = std::env::temp_dir().join(format!("gloss-model-entries-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let write = |path: &str, text: &str| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, text).expect("file");
    };
    write("default.project.json", r#"{ "name": "M", "tree": { "$path": "src" } }"#);
    write("src/init.luau", source);
    write("docs/api/M.md", docs);
    let project = gloss_resolve::load(&dir);
    let package = &project.packages[0];
    let surface = gloss_resolve::surface(package);
    let docs = gloss_sidecar::load_package(&project.root, &Layout::default(), package.short_name()).expect("docs");
    let model = gloss_model::build_with_docs(&project.root, package, &surface, &docs);
    let _ = std::fs::remove_dir_all(&dir);
    model
}

#[test]
fn a_summary_line_gives_the_type_its_doc_leaves_out() {
    let source = "\
local M = {}

--- @prop Size number
---
--- The size.
M.Size = 64

--- @prop Count number
--- The count.
M.Count = 0

--- @prop Speed number
--- The speed.
M.Speed = 16

--[=[
	@within M
	@prop Speed
	How fast it goes, in studs per second.
]=]

return M
";
    let docs = "\
# `M`

### `M.Size`

How big it is, in studs.

### `M.Count`

@prop Count number?

How many there are, once counted.
";
    let m = built("summary-type", source, docs);
    let ty = |id: &str| item(&m, id).ty.as_deref();

    // Beside an entry that names no type, the summary line's `@prop` gives it.
    let size = item(&m, "M.Size");
    assert_eq!(size.doc.as_ref().map(|doc| doc.form), Some(DocForm::Entry));
    assert_eq!((summary(size), description(size)), ("The size.", "How big it is, in studs."));
    assert_eq!(ty("M.Size"), Some("number"));
    // An entry's own type wins.
    assert_eq!(ty("M.Count"), Some("number?"));
    // So it is beside a full comment that names none.
    let speed = item(&m, "M.Speed");
    assert_eq!(speed.doc.as_ref().map(|doc| doc.form), Some(DocForm::Block));
    assert_eq!(speed.summary_comment.as_ref().map(|doc| doc.form), Some(DocForm::TripleDash));
    assert_eq!(ty("M.Speed"), Some("number"));
    assert!(m.issues.is_empty(), "{:#?}", m.issues);
}

#[test]
fn entries_build_the_same_twice() {
    let a = serde_json::to_string(&entries()).expect("json");
    let b = serde_json::to_string(&entries()).expect("json");
    assert_eq!(a, b);
}

#[test]
fn a_block_above_a_summary_line_is_one_doc() {
    for m in [model("entries", false), entries()] {
        // A short block at a public declaration.
        let broadcast = item(&m, "Server.Broadcast");
        assert_eq!(summary(broadcast), "Sends a message to everyone.");
        assert_eq!(description(broadcast), "Sends a message to every player.\n\nIt goes out in one batch.");
        let doc = broadcast.doc.as_ref().expect("doc");
        assert_eq!((doc.form, doc.attached), (DocForm::Block, true));
        assert_eq!(broadcast.summary_comment.as_ref().map(|doc| doc.form), Some(DocForm::TripleDash));

        // A `@within` block above a non-public function, with an untagged summary line between.
        let ban = item(&m, "Server.ban");
        assert_eq!(summary(ban), "Bans a player.");
        assert_eq!(description(ban), "Bans a player for good.\n\nTheir data is kept.");
        assert!(ban.attrs.yields);
        assert_eq!(ban.code.as_ref().map(|code| code.line), Some(line_of(SOURCE, "function Data.ban")));

        // The same with `@within` in the summary group too.
        let mute = item(&m, "Server.mute");
        assert_eq!(summary(mute), "Mutes a player for a while.");
        assert_eq!(description(mute), "Mutes a player.");
        assert_eq!(mute.code.as_ref().map(|code| code.line), Some(line_of(SOURCE, "function Data.mute")));

        let in_source: Vec<_> = m.issues.iter().filter(|issue| issue.file == SOURCE).collect();
        assert!(in_source.is_empty(), "{in_source:#?}");
    }
}
