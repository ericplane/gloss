//! `gloss probe`: the types the Luau type checker gives API members, and `build --probe`.

use std::fmt::Write as _;

use anyhow::bail;
use clap::Args;
use gloss_model::{Computed, ComputedVariant, DocCheck, PackageModel, Verdict};
use gloss_probe::{Counts, ProbeReport, TargetReport};

use crate::Target;
use crate::project::Project;

/// Types longer than this many characters are cut in the listing; `--json` has them all.
const CUT: usize = 200;

#[derive(Args)]
pub struct ProbeArgs {
    #[command(flatten)]
    target: Target,
    /// Print the report as JSON, with every type in full
    #[arg(long)]
    json: bool,
}

pub fn run(args: ProbeArgs) -> anyhow::Result<u8> {
    let project = Project::open(&args.target)?;
    let mut packages: Vec<PackageModel> = project.build_models().into_iter().map(|b| b.model).collect();
    let report = run_probes(&project, &mut packages)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(0);
    }
    eprint!("{}", warnings(&report));
    print!("{}", listing(&report));
    print!("{}", summary_lines(&report));
    Ok(0)
}

/// Runs the project's `[probe]` table, storing each probed member's computed type in `packages`.
pub fn run_probes(project: &Project, packages: &mut [PackageModel]) -> anyhow::Result<ProbeReport> {
    let Some(probe) = &project.config.probe else {
        bail!(
            "the config has no [probe] table, so there is nothing to probe\n  help: type probes need a typed \
             fixture module that builds the API with concrete types, and the [example] place to run in:\n\n\
             [probe]\n\
             fixture = \"docs/probe.luau\"   # requires the package and returns an instance of its API\n\
             prelude = ['local ReplicatedStorage = game:GetService(\"ReplicatedStorage\")',\n           \
             \"local MyLib = require(ReplicatedStorage.Packages.MyLib)\",\n           \
             \"local Fixture = require(ReplicatedStorage.Shared.ProbeFixture)\"]\n\
             [probe.roots]\n\
             MyClass = \"Fixture.thing\"      # each member of the container MyClass is probed as Fixture.thing.<member>\n\n  \
             [example.mount] must put the package in the place; see the README"
        );
    };
    let Some(example) = project.config.example.as_ref().filter(|e| !e.mount.is_empty()) else {
        bail!(
            "[probe] runs in the example place, and [example.mount] mounts nothing\n  help: add \
             [example.mount] with the package, for example\n\n\
             [example.mount]\n\
             \"ReplicatedStorage/Packages/MyLib\" = \"default.project.json\""
        );
    };
    let _stage = crate::progress::stage("Probing types with luau-lsp");
    Ok(gloss_probe::run(&project.root, example, probe, packages)?)
}

/// `warning:` lines for the setup problems the run found, and where a kept workspace is.
pub fn warnings(report: &ProbeReport) -> String {
    let mut out = String::new();
    for warning in &report.warnings {
        let _ = writeln!(out, "warning: {warning}");
    }
    if let Some(dir) = &report.work_dir {
        let _ = writeln!(out, "note: kept the probe workspace at {}", dir.display());
    }
    out
}

/// The warnings and the summary lines, for `build --probe`.
pub fn summary(report: &ProbeReport) -> String {
    warnings(report) + &summary_lines(report)
}

/// One line per package, and one about re-sugaring.
fn summary_lines(report: &ProbeReport) -> String {
    let mut out = String::new();
    let run = if report.ran {
        format!("one luau-lsp run in {:.1} s", report.analyze_elapsed.as_secs_f64())
    } else {
        "no luau-lsp run".to_owned()
    };
    for package in report.packages.iter().filter(|p| p.skipped.is_none()) {
        let c = package.counts;
        let any = if c.any > 0 {
            format!("{} typed `any` ({} with a type in the docs)", c.any, c.any_documented)
        } else {
            "0 typed `any`".to_owned()
        };
        let mut parts =
            vec![format!("{} with a type", c.typed), any, format!("{} not on the real type", c.missing)];
        if c.problems > 0 {
            parts.push(format!("{} with a problem", c.problems));
        }
        if c.no_expression > 0 {
            parts.push(format!("{} without an expression", c.no_expression));
        }
        let _ = writeln!(
            out,
            "{}: {}, {}, {run}: {}",
            package.name,
            plural(c.members, "member"),
            plural(c.probes, "probe"),
            parts.join(", ")
        );
        if let Some(docs) = docs_counts(&c) {
            let _ = writeln!(out, "  docs against the computed types: {docs}");
        }
    }
    // Packages are skipped for one reason: the prelude does not bind their root name.
    let skipped: Vec<String> = report
        .packages
        .iter()
        .filter(|p| p.skipped.is_some())
        .map(|p| format!("{} ({})", p.name, p.root))
        .collect();
    if !skipped.is_empty() {
        let _ = writeln!(
            out,
            "not probed: {}\n  help: a package is probed when the [probe] prelude binds its root name, \
             as in `local Name = require(...)`",
            skipped.join(", ")
        );
    }
    if report.ran {
        let displays: Vec<&str> = report
            .displays
            .iter()
            .filter(|d| d.length.is_some())
            .map(|d| d.name.as_str())
            .collect();
        let _ = write!(
            out,
            "re-sugaring: {} of {} exported aliases",
            report.aliases.used, report.aliases.probed
        );
        if !displays.is_empty() {
            let _ = write!(out, ", display names {}", displays.join(", "));
        }
        out.push('\n');
    }
    out
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 { format!("1 {noun}") } else { format!("{count} {noun}s") }
}

/// The verdicts of the shown-type checks, by the probe rules' names: `120 equivalent, 3
/// imprecise, ...`. `None` when nothing was checked.
fn docs_counts(c: &Counts) -> Option<String> {
    let checked = c.equivalent + c.imprecise + c.docs_wrong + c.unrelated + c.unchecked;
    if checked == 0 && c.summaries == 0 {
        return None;
    }
    let mut parts = vec![
        format!("{} equivalent", c.equivalent),
        format!("{} imprecise", c.imprecise),
        format!("{} docs-wrong", c.docs_wrong),
        format!("{} unrelated", c.unrelated),
        format!("{} not checked", c.unchecked),
    ];
    if c.summaries > 0 {
        parts.push(format!("{} summed up (not checked)", c.summaries));
    }
    let mut line = parts.join(", ");
    if c.names > 0 {
        let _ = write!(line, "; {} with other parameter names", plural(c.names, "member"));
    }
    Some(line)
}

/// One line for `gloss check`: what the probes found, over every probed package.
pub fn check_line(report: &ProbeReport) -> String {
    let mut c = Counts::default();
    for package in report.packages.iter().filter(|p| p.skipped.is_none()) {
        let p = package.counts;
        c.members += p.members;
        c.missing += p.missing;
        c.equivalent += p.equivalent;
        c.imprecise += p.imprecise;
        c.docs_wrong += p.docs_wrong;
        c.unrelated += p.unrelated;
        c.unchecked += p.unchecked;
        c.names += p.names;
        c.summaries += p.summaries;
    }
    let docs = docs_counts(&c).unwrap_or_else(|| "nothing checked".to_owned());
    format!(
        "probes: {}, {} not on the real type; docs: {docs} ({:.1}s)",
        plural(c.members, "member"),
        c.missing,
        report.elapsed.as_secs_f64()
    )
}

/// One line per member, variants indented below.
fn listing(report: &ProbeReport) -> String {
    let mut out = String::new();
    for package in report.packages.iter().filter(|p| p.skipped.is_none()) {
        let _ = writeln!(out, "{}", package.name);
        for target in &package.targets {
            list_target(&mut out, target);
        }
        out.push('\n');
    }
    out
}

fn list_target(out: &mut String, target: &TargetReport) {
    list_types(out, target);
    if target.summary {
        let _ = writeln!(out, "      docs: summed up in one entry; not checked");
    } else if let Some(check) = target.computed.as_ref().and_then(|c| c.check.as_ref()) {
        list_check(out, check);
    }
}

/// Lists a verdict other than equivalent, and the parameter names that differ.
fn list_check(out: &mut String, check: &DocCheck) {
    let on = |exprs: &[String]| match exprs {
        [] => String::new(),
        exprs => format!(" on {}", cut(&exprs.join(", "))),
    };
    let verdict = match check.verdict {
        Verdict::Equivalent => None,
        Verdict::Imprecise => Some(format!("imprecise{}", on(&check.exprs))),
        Verdict::DocsWrong => Some(format!("docs-wrong{}", on(&check.exprs))),
        Verdict::Unrelated => Some(format!("unrelated{}", on(&check.exprs))),
        Verdict::Unchecked => Some("not checked".to_owned()),
    };
    if let Some(verdict) = verdict {
        let note = check.note.as_deref().map(|note| format!(": {}", cut(note))).unwrap_or_default();
        let _ = writeln!(out, "      docs: {verdict}{note}");
    }
    for diff in &check.names {
        let _ = writeln!(
            out,
            "      docs: documents `{}`; the real type calls it `{}`{}",
            diff.documented,
            diff.real,
            on(&diff.exprs)
        );
    }
}

/// The member's computed types: one line, or one per variant.
fn list_types(out: &mut String, target: &TargetReport) {
    let id = target.id.as_str();
    let Some(computed) = &target.computed else {
        let _ = writeln!(
            out,
            "  {id}  [no expression: give its container a [probe.roots] entry, or it a [probe.expr] entry]"
        );
        return;
    };
    let docs = target.docs.as_deref();
    let shown = |ty: Option<&str>, signature: Option<&str>, any: bool| shown(id, ty, signature, any, docs);
    if computed.variants.is_empty() {
        let _ = writeln!(out, "  {}", single(id, computed, docs));
        return;
    }
    let total = computed.variants.len();
    let found: Vec<&ComputedVariant> = computed.variants.iter().filter(|v| v.ty.is_some()).collect();
    let failed: Vec<&ComputedVariant> =
        computed.variants.iter().filter(|v| v.ty.is_none() && !v.missing).collect();
    let missing: Vec<&str> =
        computed.variants.iter().filter(|v| v.missing).map(|v| v.expr.as_str()).collect();
    let width = found.iter().chain(&failed).map(|v| v.expr.chars().count()).max().unwrap_or(0).min(40);
    if found.is_empty() {
        let _ = writeln!(out, "  {}", single(id, computed, docs));
    } else if computed.ty.is_some() {
        let roots = match found.as_slice() {
            [only] => format!("only on {}", only.expr),
            _ => format!("the same on {} of {total} roots", found.len()),
        };
        let _ = writeln!(
            out,
            "  {}  [{roots}]",
            shown(computed.ty.as_deref(), computed.signature.as_deref(), computed.any)
        );
    } else {
        let _ = writeln!(out, "  {id}  [{} of {total} roots; they differ]", found.len());
        for v in &found {
            let _ = writeln!(out, "      {:width$}  {}", v.expr, shown(v.ty.as_deref(), v.signature.as_deref(), v.any));
        }
    }
    if !found.is_empty() {
        for v in &failed {
            let problem = v.problem.as_deref().unwrap_or("no type");
            let _ = writeln!(out, "      {:width$}  [problem: {}]", v.expr, cut(problem));
        }
        // "only on X" already says the rest do not have it.
        if !missing.is_empty() && !(found.len() == 1 && computed.ty.is_some()) {
            let _ = writeln!(out, "      not on: {}", cut(&missing.join(", ")));
        }
    }
}

/// A member with one probe, or one whose probes all failed.
fn single(id: &str, computed: &Computed, docs: Option<&str>) -> String {
    if computed.ty.is_some() {
        let mut line = shown(id, computed.ty.as_deref(), computed.signature.as_deref(), computed.any, docs);
        if let Some(problem) = &computed.problem {
            let _ = write!(line, "  [problem: {}]", cut(problem));
        }
        return line;
    }
    if computed.missing {
        return match &computed.expr {
            Some(expr) => format!("{id}  [not on the real type: {expr}]"),
            None => format!("{id}  [not on the real type]"),
        };
    }
    let problem = computed
        .problem
        .clone()
        .or_else(|| computed.variants.iter().find_map(|v| v.problem.clone()))
        .unwrap_or_else(|| "no type".to_owned());
    format!("{id}  [problem: {}]", cut(&problem))
}

/// The signature, else `id: type`; `any` is flagged, with what the docs show instead.
fn shown(id: &str, ty: Option<&str>, signature: Option<&str>, any: bool, docs: Option<&str>) -> String {
    if any {
        return match docs {
            Some(docs) => format!("{id}: any  [typed `any`; the docs show `{}`]", cut(docs)),
            None => format!("{id}: any  [typed `any`; the docs give no type]"),
        };
    }
    match (signature, ty) {
        (Some(signature), _) => cut(signature),
        (None, Some(ty)) => cut(&format!("{id}: {ty}")),
        (None, None) => id.to_owned(),
    }
}

/// `text`, cut after [`CUT`] characters with a note.
fn cut(text: &str) -> String {
    let count = text.chars().count();
    if count <= CUT {
        return text.to_owned();
    }
    let head: String = text.chars().take(CUT).collect();
    format!("{head}… [cut: {count} characters; --json has it all]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gloss_probe::{Reason, Status};

    fn target(id: &str, computed: Option<Computed>) -> TargetReport {
        TargetReport {
            id: id.into(),
            reasons: vec![Reason::HandDeclared],
            status: Status::Typed,
            exprs: Vec::new(),
            computed,
            docs: None,
            summary: false,
        }
    }

    fn variant(expr: &str, signature: Option<&str>, missing: bool) -> ComputedVariant {
        ComputedVariant {
            expr: expr.into(),
            ty: signature.map(|_| "(boolean?) -> boolean".to_owned()),
            signature: signature.map(Into::into),
            missing,
            ..ComputedVariant::default()
        }
    }

    #[test]
    fn listing_lines() {
        let mut out = String::new();
        list_target(
            &mut out,
            &target(
                "Server.Flush",
                Some(Computed {
                    ty: Some("(player: Player) -> boolean".into()),
                    signature: Some("Server.Flush(player: Player): boolean".into()),
                    expr: Some("Data.Server.Flush".into()),
                    ..Computed::default()
                }),
            ),
        );
        let any = || Some(Computed { ty: Some("any".into()), any: true, ..Computed::default() });
        list_target(&mut out, &TargetReport { docs: Some("Signal".into()), ..target("Server.OnSave", any()) });
        list_target(&mut out, &target("Server.ProfileStore", any()));
        list_target(
            &mut out,
            &target(
                "Signal:HasListeners",
                Some(Computed {
                    missing: true,
                    expr: Some("Scribe.OnIssue.HasListeners".into()),
                    ..Computed::default()
                }),
            ),
        );
        list_target(
            &mut out,
            &target(
                "Value.Toggle",
                Some(Computed {
                    variants: vec![
                        variant("node.Coins.Toggle", None, true),
                        variant("node.Music.Toggle", Some("Value.Toggle(replicate: boolean?): boolean"), false),
                        variant("node.Settings.Toggle", Some("Value.Toggle(name: string, replicate: boolean?): boolean"), false),
                    ],
                    ..Computed::default()
                }),
            ),
        );
        list_target(
            &mut out,
            &target(
                "Value.Enable",
                Some(Computed {
                    ty: Some("(name: string) -> ()".into()),
                    signature: Some("Value.Enable(name: string)".into()),
                    variants: vec![
                        variant("node.Coins.Enable", None, true),
                        variant("node.Settings.Enable", Some("Value.Enable(name: string)"), false),
                    ],
                    ..Computed::default()
                }),
            ),
        );
        list_target(&mut out, &target("Net._Hidden", None));
        assert_eq!(
            out,
            "  Server.Flush(player: Player): boolean\n\
             \x20 Server.OnSave: any  [typed `any`; the docs show `Signal`]\n\
             \x20 Server.ProfileStore: any  [typed `any`; the docs give no type]\n\
             \x20 Signal:HasListeners  [not on the real type: Scribe.OnIssue.HasListeners]\n\
             \x20 Value.Toggle  [2 of 3 roots; they differ]\n\
             \x20     node.Music.Toggle     Value.Toggle(replicate: boolean?): boolean\n\
             \x20     node.Settings.Toggle  Value.Toggle(name: string, replicate: boolean?): boolean\n\
             \x20     not on: node.Coins.Toggle\n\
             \x20 Value.Enable(name: string)  [only on node.Settings.Enable]\n\
             \x20 Net._Hidden  [no expression: give its container a [probe.roots] entry, or it a [probe.expr] entry]\n"
        );
    }

    #[test]
    fn summary_puts_skipped_packages_on_one_line() {
        let package = |name: &str, root: &str, skipped: bool| gloss_probe::PackageReport {
            name: name.into(),
            root: root.into(),
            skipped: skipped.then(|| "the [probe] prelude does not bind it".to_owned()),
            targets: Vec::new(),
            counts: gloss_probe::Counts { members: 2, probes: 3, typed: 1, missing: 1, ..Default::default() },
        };
        let mut report = ProbeReport::default();
        let mut scribe = package("ericplane/scribe", "Scribe", false);
        scribe.counts = gloss_probe::Counts { members: 3, probes: 3, typed: 1, any: 2, any_documented: 1, ..Default::default() };
        report.packages = vec![
            package("ericplane/signet-codecs", "SignetCodecs", true),
            package("ericplane/signet", "Net", false),
            package("ericplane/signet-guards", "Guards", true),
            scribe,
        ];
        assert_eq!(
            summary_lines(&report),
            "ericplane/signet: 2 members, 3 probes, no luau-lsp run: 1 with a type, 0 typed `any`, 1 not on the real type\n\
             ericplane/scribe: 3 members, 3 probes, no luau-lsp run: 1 with a type, 2 typed `any` (1 with a type in the docs), 0 not on the real type\n\
             not probed: ericplane/signet-codecs (SignetCodecs), ericplane/signet-guards (Guards)\n\
             \x20 help: a package is probed when the [probe] prelude binds its root name, as in `local Name = require(...)`\n"
        );
    }

    #[test]
    fn verdicts_in_the_listing() {
        use gloss_model::NameDiff;
        let checked = |check: DocCheck| {
            Some(Computed {
                ty: Some("() -> number".into()),
                signature: Some("Value.Max(): number".into()),
                expr: Some("node.Coins.Max".into()),
                check: Some(check),
                ..Computed::default()
            })
        };
        let mut out = String::new();
        list_target(&mut out, &target("Value.Max", checked(DocCheck::default())));
        list_target(
            &mut out,
            &target(
                "Value.Min",
                checked(DocCheck {
                    verdict: Verdict::DocsWrong,
                    note: Some("the real type does not fit the shown one: Expected the return type to be `number?`, but got `string`".into()),
                    exprs: vec!["node.Essence.Min".into()],
                    names: vec![NameDiff {
                        documented: "opts".into(),
                        real: "options".into(),
                        exprs: Vec::new(),
                    }],
                    ..DocCheck::default()
                }),
            ),
        );
        list_target(
            &mut out,
            &target(
                "Value.Get",
                checked(DocCheck {
                    verdict: Verdict::Unchecked,
                    note: Some("Unknown type 'Scribe.Signal'".into()),
                    exprs: vec!["node.Coins.Get".into(), "node.Music.Get".into()],
                    ..DocCheck::default()
                }),
            ),
        );
        list_target(&mut out, &TargetReport { summary: true, ..target("Value.Toggle", checked(DocCheck::default())) });
        assert_eq!(
            out,
            "  Value.Max(): number\n\
             \x20 Value.Max(): number\n\
             \x20     docs: docs-wrong on node.Essence.Min: the real type does not fit the shown one: Expected the return type to be `number?`, but got `string`\n\
             \x20     docs: documents `opts`; the real type calls it `options`\n\
             \x20 Value.Max(): number\n\
             \x20     docs: not checked: Unknown type 'Scribe.Signal'\n\
             \x20 Value.Max(): number\n\
             \x20     docs: summed up in one entry; not checked\n"
        );

        let counts = Counts { members: 4, equivalent: 2, docs_wrong: 1, unchecked: 1, names: 1, summaries: 1, ..Counts::default() };
        assert_eq!(
            docs_counts(&counts).unwrap(),
            "2 equivalent, 0 imprecise, 1 docs-wrong, 0 unrelated, 1 not checked, 1 summed up (not checked); \
             1 member with other parameter names"
        );
        assert_eq!(docs_counts(&Counts::default()), None);
    }

    #[test]
    fn long_types_are_cut() {
        let long = "x".repeat(250);
        let shown = cut(&long);
        assert!(shown.starts_with(&"x".repeat(200)));
        assert!(shown.ends_with("… [cut: 250 characters; --json has it all]"));
        assert_eq!(cut("short"), "short");
    }
}
