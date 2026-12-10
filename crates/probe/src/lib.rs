//! Type probes: the types luau-lsp gives API members that gloss's syntax model cannot type,
//! read from one `luau-lsp analyze --annotate` run over a generated module in the example
//! place, and checks of the types the docs show against them.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

mod config;
mod documented;
mod module;
mod parse;
mod targets;

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gloss_example::{ExampleConfig, ExampleError, ProbeModule};
use gloss_model::{Computed, ComputedVariant, Declared, DocCheck, Kind, PackageModel, Verdict};
use gloss_typetext::{Aliases, Type};
use serde::{Serialize, Serializer};

pub use config::{DEFAULT_FIXTURE_PATH, ProbeConfig};
pub use targets::Reason;

use documented::{CheckErrors, Prepared, Shown};
use module::{CheckBlock, Line};
use targets::{Slot, Target};

/// Alias expansions this short are not used for re-sugaring, which would rename unrelated types.
const MIN_EXPANSION: usize = 20;

/// Whether an alias's expansion is used for re-sugaring: a long table or union, not a function.
fn usable_expansion(text: &str) -> bool {
    if text.len() <= MIN_EXPANSION {
        return false;
    }
    let Ok(ty) = gloss_typetext::parse(text) else {
        return false;
    };
    let (body, bindings) = match &ty {
        Type::Cycle { body, bindings } => (body.as_ref(), bindings.as_slice()),
        other => (other, &[][..]),
    };
    // `t1 where t1 = { ... }`: the alias is what its cycle name stands for.
    let body = match body {
        Type::Name { name, args } if args.is_empty() => bindings
            .iter()
            .find(|(bound, _)| bound == name)
            .map_or(body, |(_, value)| value),
        _ => body,
    };
    match body {
        Type::Table(_) | Type::Union(_) => true,
        Type::Name { name, args } => name == "setmetatable" && args.len() == 2,
        _ => false,
    }
}

/// Why the probes could not run. Problems with single members are in the report.
#[derive(Debug)]
#[non_exhaustive]
pub enum ProbeError {
    /// A `[probe]` setting cannot be used.
    Config {
        /// What is wrong.
        message: String,
        /// What to do about it.
        help: Option<String>,
    },
    /// The example place could not be built, or luau-lsp could not run.
    Example(ExampleError),
    /// luau-lsp printed nothing gloss could read as a probe result.
    NoResults {
        /// What was seen.
        message: String,
    },
    /// The type checker stopped before finishing the probe module, so its types may be wrong.
    Incomplete {
        /// Its message, with the line.
        message: String,
    },
}

impl ProbeError {
    fn config(message: impl Into<String>, help: Option<String>) -> ProbeError {
        ProbeError::Config {
            message: message.into(),
            help,
        }
    }
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProbeError::Config { message, help } => {
                write!(f, "[probe]: {message}")?;
                if let Some(help) = help {
                    write!(f, "\n  help: {help}")?;
                }
                Ok(())
            }
            ProbeError::Example(error) => write!(f, "{error}"),
            ProbeError::NoResults { message } => write!(
                f,
                "luau-lsp printed no probe results: {message}\n  help: probes need luau-lsp 1.70 or \
                 later, whose new solver words the error as \"Expected this to be unreachable\""
            ),
            ProbeError::Incomplete { message } => write!(
                f,
                "luau-lsp stopped before it finished the probe module, so its types are not \
                 usable: {message}\n  help: fewer [probe.roots] expressions make the module smaller"
            ),
        }
    }
}

impl std::error::Error for ProbeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            // Transparent: Display already prints the example error, so skip to its source.
            ProbeError::Example(error) => std::error::Error::source(error),
            _ => None,
        }
    }
}

impl From<ExampleError> for ProbeError {
    fn from(error: ExampleError) -> Self {
        ProbeError::Example(error)
    }
}

/// What one probe run found, for every package.
#[derive(Debug, Clone, Default, Serialize)]
#[non_exhaustive]
pub struct ProbeReport {
    /// One entry per package, in the order given.
    pub packages: Vec<PackageReport>,
    /// Distinct expressions in the probe module.
    pub expressions: usize,
    /// Exported non-generic aliases probed for re-sugaring.
    pub aliases: AliasCounts,
    /// The `[probe.display]` names that were found, with their expansion's length.
    pub displays: Vec<DisplayReport>,
    /// Problems with the setup, such as unused config keys or errors in the fixture.
    pub warnings: Vec<String>,
    /// Whether luau-lsp ran (it does not when nothing has an expression).
    pub ran: bool,
    /// The luau-lsp binary used.
    pub luau_lsp: Option<PathBuf>,
    /// Wall time of `luau-lsp analyze`.
    #[serde(serialize_with = "seconds")]
    pub analyze_elapsed: Duration,
    /// Wall time of the whole run.
    #[serde(serialize_with = "seconds")]
    pub elapsed: Duration,
    /// The generated workspace with the probe module, when `[example] keep = true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_dir: Option<PathBuf>,
}

/// Alias expansions for re-sugaring.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct AliasCounts {
    /// Aliases probed.
    pub probed: usize,
    /// Aliases whose expansion is used for re-sugaring.
    pub used: usize,
    /// Aliases luau-lsp could not expand (`Id<>` does not take every type).
    pub failed: usize,
}

/// One `[probe.display]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DisplayReport {
    /// The display name.
    pub name: String,
    /// The expression whose type it names.
    pub expr: String,
    /// The length of that type, when luau-lsp printed it.
    pub length: Option<usize>,
    /// Why it could not be read.
    pub problem: Option<String>,
}

/// The probes of one package.
#[derive(Debug, Clone, Serialize)]
pub struct PackageReport {
    /// The package name (`ericplane/scribe`).
    pub name: String,
    /// The root name its public paths start with (`Scribe`).
    pub root: String,
    /// Why the package was not probed.
    pub skipped: Option<String>,
    /// Every target, sorted by ID.
    pub targets: Vec<TargetReport>,
    /// The totals.
    pub counts: Counts,
}

/// One probed member.
#[derive(Debug, Clone, Serialize)]
pub struct TargetReport {
    /// The item ID, or `Type.field` for a field of a type in `[probe.roots]`.
    pub id: String,
    /// Why it was probed.
    pub reasons: Vec<Reason>,
    /// What the probes found, summed up.
    pub status: Status,
    /// The expressions probed.
    pub exprs: Vec<String>,
    /// The result, also stored in the model. `None` when no expression reaches the member.
    pub computed: Option<Computed>,
    /// For a member typed `any`, the more precise type or signature its docs show.
    pub docs: Option<String>,
    /// In `[probe] summaries`: its shown type and parameter names are not checked.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub summary: bool,
}

/// What a member's probes found, summed up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// At least one probe gave a type that is not `any`.
    Typed,
    /// The probes that found it say `any`.
    Any,
    /// Every probe says the member is not on the real type.
    Missing,
    /// No probe found it, and some failed for another reason.
    Problem,
    /// No expression reaches it.
    NoExpression,
}

/// A package's totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Members probed (or meant to be).
    pub members: usize,
    /// Expressions probed, summed over the members.
    pub probes: usize,
    /// Members with [`Status::Typed`].
    pub typed: usize,
    /// Members with [`Status::Any`].
    pub any: usize,
    /// Members with [`Status::Any`] whose docs give more than `any`.
    pub any_documented: usize,
    /// Members with [`Status::Missing`].
    pub missing: usize,
    /// Members with [`Status::Problem`].
    pub problems: usize,
    /// Members with [`Status::NoExpression`].
    pub no_expression: usize,
    /// Members whose shown type matches the computed one ([`Verdict::Equivalent`]).
    pub equivalent: usize,
    /// Members whose shown type is looser than the computed one ([`Verdict::Imprecise`]).
    pub imprecise: usize,
    /// Members whose shown type promises more than the computed one ([`Verdict::DocsWrong`]).
    pub docs_wrong: usize,
    /// Members whose shown and computed types do not fit either way ([`Verdict::Unrelated`]).
    pub unrelated: usize,
    /// Members whose shown type could not be checked ([`Verdict::Unchecked`]).
    pub unchecked: usize,
    /// Members with shown parameter names that differ from the computed type's.
    pub names: usize,
    /// Members in `[probe] summaries`, not checked.
    pub summaries: usize,
}

fn seconds<S: Serializer>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64((duration.as_secs_f64() * 1000.0).round() / 1000.0)
}

/// What luau-lsp said about one distinct expression.
#[derive(Debug, Clone, Default)]
struct Raw {
    /// From the `never` error.
    never: Option<String>,
    /// From the `--annotate` reprint.
    named: Option<String>,
    /// Errors on either line, without duplicates.
    errors: Vec<String>,
    /// Why the expression was left out of the module.
    unparsable: Option<String>,
}

/// What is checked of one target's shown type.
#[derive(Debug, Default)]
struct Plan {
    /// In `[probe] summaries`: nothing is.
    summary: bool,
    /// The shown type; `None` when nothing shows one.
    shown: Option<Result<Shown, String>>,
    /// Per expression: the index of its check block, or why it cannot be checked.
    checks: HashMap<String, Result<usize, String>>,
}

/// Probes the members of `packages` and stores the results in their `computed` fields.
/// Failed probes are in the report; an error means the probes could not run at all.
pub fn run(
    project_root: &Path,
    example: &ExampleConfig,
    config: &ProbeConfig,
    packages: &mut [PackageModel],
) -> Result<ProbeReport, ProbeError> {
    let started = Instant::now();
    config
        .validate()
        .map_err(|message| ProbeError::config(message, None))?;
    let mut report = ProbeReport::default();
    let bound = module::bound_names(&config.prelude);

    let mut selected: Vec<Option<Vec<Target>>> = Vec::new();
    let mut used_roots = BTreeSet::new();
    let mut used_exprs = BTreeSet::new();
    for package in packages.iter() {
        if !bound.contains(&package.root) {
            selected.push(None);
            continue;
        }
        let selection = targets::select(package, config);
        used_roots.extend(selection.used_roots);
        used_exprs.extend(selection.used_exprs);
        let mut targets = selection.targets;
        targets.sort_by(|a, b| a.id.cmp(&b.id));
        selected.push(Some(targets));
    }
    if selected.iter().any(Option::is_some) {
        for key in config.roots.keys().filter(|key| !used_roots.contains(*key)) {
            report.warnings.push(format!(
                "[probe.roots] \"{key}\" names no container, table type or public-path prefix of a probed package"
            ));
        }
        for key in config.expr.keys().filter(|key| !used_exprs.contains(*key)) {
            report
                .warnings
                .push(format!("[probe.expr] \"{key}\" names no probed member"));
        }
    }

    // Distinct expressions; the ones that do not parse stay out of the module.
    let mut exprs: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut unparsable: HashMap<String, String> = HashMap::new();
    for target in selected.iter_mut().flatten().flatten() {
        for expr in &mut target.exprs {
            *expr = module::one_line(expr);
            if index.contains_key(expr.as_str()) || unparsable.contains_key(expr.as_str()) {
                continue;
            }
            match module::check_expression(expr) {
                Ok(()) => {
                    index.insert(expr.clone(), exprs.len());
                    exprs.push(expr.clone());
                }
                Err(error) => {
                    unparsable.insert(expr.clone(), error);
                }
            }
        }
    }

    // Checks of shown types: one block per target and expression in the module.
    let summaries: BTreeSet<&str> = config.summaries.iter().map(String::as_str).collect();
    let mut prepared: Vec<Prepared> = Vec::new();
    let mut plans: Vec<Vec<Plan>> = Vec::new();
    let mut scopes: BTreeSet<&str> = BTreeSet::new();
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    for (package, targets) in packages.iter().zip(&selected) {
        let Some(targets) = targets else {
            plans.push(Vec::new());
            continue;
        };
        let names = documented::Names::new(package, config);
        let mut package_plans = Vec::new();
        for target in targets {
            let container = container_of(package, target);
            ids.insert(&target.id);
            scopes.insert(&target.id);
            scopes.extend(container);
            scopes.extend(target.exprs.iter().map(String::as_str));
            scopes.extend(target.exprs.iter().map(|expr| documented::root_of(expr)));
            let summary = summaries.contains(target.id.as_str());
            let mut plan = Plan {
                summary,
                shown: if summary { None } else { documented::shown(package, target) },
                checks: HashMap::new(),
            };
            if let Some(Ok(shown)) = &plan.shown {
                for expr in target.exprs.iter().filter(|expr| index.contains_key(expr.as_str())) {
                    let check = documented::prepare(&names, target, container, shown, expr).map(|ready| {
                        prepared.push(ready);
                        prepared.len() - 1
                    });
                    plan.checks.insert(expr.clone(), check);
                }
            }
            package_plans.push(plan);
        }
        plans.push(package_plans);
    }
    if selected.iter().any(Option::is_some) {
        for key in config.placeholders.keys().filter(|key| !scopes.contains(key.as_str())) {
            report.warnings.push(format!(
                "[probe.placeholders] \"{key}\" names no probe expression, probed member, root expression or container"
            ));
        }
        for id in config.summaries.iter().filter(|id| !ids.contains(id.as_str())) {
            report
                .warnings
                .push(format!("[probe] summaries: \"{id}\" names no probed member"));
        }
    }

    let mut displays: Vec<(String, String)> = Vec::new();
    for (name, expr) in &config.display {
        let expr = module::one_line(expr);
        match module::check_expression(&expr) {
            Ok(()) => displays.push((name.clone(), expr)),
            Err(error) => report.displays.push(DisplayReport {
                name: name.clone(),
                expr,
                length: None,
                problem: Some(format!("the expression does not parse: {error}")),
            }),
        }
    }
    // Exported non-generic aliases, as `Root.Name`.
    let mut aliases: Vec<(String, String)> = Vec::new();
    let mut seen_aliases = BTreeSet::new();
    for (package, targets) in packages.iter().zip(&selected) {
        if targets.is_none() {
            continue;
        }
        for item in package.items.values() {
            let Some(path) = item.public_path.as_deref() else {
                continue;
            };
            let exported = item.kind == Kind::Type
                && item.declared == Declared::Code
                && path.matches('.').count() == 1
                && item
                    .code
                    .as_ref()
                    .is_some_and(|code| code.generics.is_empty());
            if exported && seen_aliases.insert(path.to_owned()) {
                aliases.push((item.name.clone(), path.to_owned()));
            }
        }
    }
    report.expressions = exprs.len();
    report.aliases.probed = aliases.len();

    let mut raws: Vec<Raw> = vec![Raw::default(); exprs.len()];
    let mut check_errors: Vec<CheckErrors> = vec![CheckErrors::default(); prepared.len()];
    let mut expansions: Vec<(String, String)> = Vec::new();
    if !exprs.is_empty() {
        let alias_refs: Vec<String> = aliases.iter().map(|(_, path)| path.clone()).collect();
        let display_exprs: Vec<String> = displays.iter().map(|(_, expr)| expr.clone()).collect();
        let blocks: Vec<CheckBlock> = prepared.iter().map(|check| check.block.clone()).collect();
        let source = module::build(&config.prelude, &exprs, &alias_refs, &display_exprs, &blocks);
        let output = gloss_example::probe(
            project_root,
            example,
            &ProbeModule {
                fixture: config.fixture.clone(),
                fixture_path: config.fixture_path.clone(),
                source: source.text.clone(),
            },
        )?;
        report.ran = true;
        report.luau_lsp = Some(output.luau_lsp.clone());
        report.analyze_elapsed = output.elapsed;
        report.work_dir = output.work_dir.clone();
        for error in &output.tool_errors {
            report.warnings.push(format!("luau-lsp: {error}"));
        }
        let fixture_errors: Vec<_> = output
            .fixture_diagnostics
            .iter()
            .filter(|d| d.is_error())
            .collect();
        if let Some(first) = fixture_errors.first() {
            report.warnings.push(format!(
                "the fixture has {} type error(s), which can make probes wrong; the first, at line {}: {}",
                fixture_errors.len(),
                first.start_line,
                first.message
            ));
        }

        // A solver that gave up leaves every type blocked, so every member would look missing.
        if let Some(stopped) = output
            .diagnostics
            .iter()
            .find(|d| d.message.starts_with("Type inference failed to complete"))
        {
            return Err(ProbeError::Incomplete {
                message: format!("line {}: {}", stopped.start_line, stopped.message),
            });
        }
        let mut alias_types: Vec<Option<String>> = vec![None; aliases.len()];
        let mut display_types: Vec<Result<String, String>> =
            vec![Err("luau-lsp reported no type".to_owned()); displays.len()];
        for diagnostic in output.diagnostics.iter().filter(|d| d.is_error()) {
            let never = parse::never_type(&diagnostic.message).map(str::to_owned);
            match source.lines.get(&diagnostic.start_line) {
                Some(Line::Never(i)) => match never {
                    Some(ty) if raws[*i].never.is_none() => raws[*i].never = Some(ty),
                    _ => push_unique(&mut raws[*i].errors, &diagnostic.message),
                },
                Some(Line::Named(i)) => push_unique(&mut raws[*i].errors, &diagnostic.message),
                Some(Line::Alias(i)) => alias_types[*i] = never,
                Some(Line::Display(i)) => {
                    display_types[*i] = never.ok_or_else(|| diagnostic.message.clone());
                }
                Some(Line::Placeholder(i)) => {
                    push_unique(&mut check_errors[*i].placeholders, &diagnostic.message);
                }
                Some(Line::Fits(i)) => push_unique(&mut check_errors[*i].fits, &diagnostic.message),
                Some(Line::FitsBack(i)) => push_unique(&mut check_errors[*i].back, &diagnostic.message),
                None if diagnostic.start_line <= source.header => report.warnings.push(format!(
                    "prelude, line {} of the probe module: {}",
                    diagnostic.start_line, diagnostic.message
                )),
                None => report.warnings.push(format!(
                    "probe module line {}: {}",
                    diagnostic.start_line, diagnostic.message
                )),
            }
        }
        let named = parse::annotated_types(&output.annotated);
        for (i, raw) in raws.iter_mut().enumerate() {
            raw.named = named.get(&(i + 1)).cloned();
        }
        if raws
            .iter()
            .all(|raw| raw.never.is_none() && raw.named.is_none())
        {
            return Err(ProbeError::NoResults {
                message: format!(
                    "{} probes, no `never` type errors and no annotated `_q` lines ({} diagnostics in the probe module)",
                    exprs.len(),
                    output.diagnostics.len()
                ),
            });
        }

        // Re-sugaring: display names first, then aliases.
        for ((name, expr), found) in displays.iter().zip(display_types) {
            let (length, problem) = match found {
                Ok(ty) => {
                    let length = ty.len();
                    if !expansions.iter().any(|(e, _)| *e == ty) {
                        expansions.push((ty, name.clone()));
                    }
                    (Some(length), None)
                }
                Err(message) => (None, Some(message)),
            };
            if let Some(problem) = &problem {
                report.warnings.push(format!(
                    "[probe.display] \"{name}\" = \"{expr}\": {problem}"
                ));
            }
            report.displays.push(DisplayReport {
                name: name.clone(),
                expr: expr.clone(),
                length,
                problem,
            });
        }
        for ((name, _), found) in aliases.iter().zip(alias_types) {
            let Some(ty) = found else {
                report.aliases.failed += 1;
                continue;
            };
            if usable_expansion(&ty) && !expansions.iter().any(|(e, _)| *e == ty) {
                expansions.push((ty, name.clone()));
                report.aliases.used += 1;
            }
        }
    }
    for (expr, error) in &unparsable {
        let raw = Raw {
            unparsable: Some(error.clone()),
            ..Raw::default()
        };
        index.insert(expr.clone(), raws.len());
        raws.push(raw);
    }
    let sugar = Aliases::new(&expansions);

    for ((package, targets), plans) in packages.iter_mut().zip(selected).zip(plans) {
        let Some(targets) = targets else {
            report.packages.push(PackageReport {
                name: package.name.clone(),
                root: package.root.clone(),
                skipped: Some(format!(
                    "the [probe] prelude does not bind `{0}`; add a line such as `local {0} = require(...)` to probe it",
                    package.root
                )),
                targets: Vec::new(),
                counts: Counts::default(),
            });
            continue;
        };
        let mut counts = Counts::default();
        let mut reports = Vec::new();
        for (target, plan) in targets.into_iter().zip(plans) {
            let computed = (!target.exprs.is_empty()).then(|| {
                let variants: Vec<ComputedVariant> = target
                    .exprs
                    .iter()
                    .map(|expr| {
                        let mut found = variant(&target, expr, &raws[index[expr]], &sugar);
                        found.check = judged(&target, &plan, &found, &prepared, &check_errors);
                        found
                    })
                    .collect();
                combine(variants)
            });
            let status = status(computed.as_ref());
            let docs = if status == Status::Any { documented(package, &target.slot) } else { None };
            counts.members += 1;
            counts.probes += target.exprs.len();
            match status {
                Status::Typed => counts.typed += 1,
                Status::Any => counts.any += 1,
                Status::Missing => counts.missing += 1,
                Status::Problem => counts.problems += 1,
                Status::NoExpression => counts.no_expression += 1,
            }
            counts.any_documented += usize::from(docs.is_some());
            if let Some(check) = computed.as_ref().and_then(|computed| computed.check.as_ref()) {
                match check.verdict {
                    Verdict::Equivalent => counts.equivalent += 1,
                    Verdict::Imprecise => counts.imprecise += 1,
                    Verdict::DocsWrong => counts.docs_wrong += 1,
                    Verdict::Unrelated => counts.unrelated += 1,
                    Verdict::Unchecked => counts.unchecked += 1,
                }
                counts.names += usize::from(!check.names.is_empty());
            }
            counts.summaries += usize::from(plan.summary);
            if let Some(computed) = &computed {
                attach(package, &target.slot, computed.clone());
            }
            reports.push(TargetReport {
                id: target.id,
                reasons: target.reasons,
                status,
                exprs: target.exprs,
                computed,
                docs,
                summary: plan.summary,
            });
        }
        report.packages.push(PackageReport {
            name: package.name.clone(),
            root: package.root.clone(),
            skipped: None,
            targets: reports,
            counts,
        });
    }
    report.elapsed = started.elapsed();
    Ok(report)
}

fn push_unique(errors: &mut Vec<String>, message: &str) {
    if !errors.iter().any(|e| e == message) {
        errors.push(message.to_owned());
    }
}

/// What one expression says about `target`.
fn variant(target: &Target, expr: &str, raw: &Raw, aliases: &Aliases) -> ComputedVariant {
    let mut out = ComputedVariant {
        expr: expr.to_owned(),
        ..ComputedVariant::default()
    };
    if let Some(error) = &raw.unparsable {
        out.problem = Some(format!("the expression does not parse: {error}"));
        return out;
    }
    if let Some(never) = &raw.never {
        if target.function && !parse::is_function_type(never) {
            // A dictionary's indexer answers every key: this found an element, not the method.
            out.missing = true;
            return out;
        }
        // Re-sugar before merging names, since the nameless expansions would no longer match.
        let sugared = aliases.resugar(never);
        let ty = gloss_typetext::merge_names(&sugared, raw.named.as_deref().unwrap_or(""));
        out.signature = gloss_typetext::signature(&target.display, &ty, target.drop_self);
        out.ty = Some(ty);
        out.problem = if never.contains("*error-type*") {
            Some("the type has parts the checker could not resolve (*error-type*)".to_owned())
        } else if never.contains("*TRUNCATED*") {
            Some("luau-lsp truncated the type".to_owned())
        } else {
            raw.errors.first().map(|error| describe(error))
        };
        return out;
    }
    if !raw.errors.is_empty() {
        if raw.errors.iter().any(|error| parse::is_missing(error)) {
            out.missing = true;
        } else {
            out.problem = Some(describe(&raw.errors[0]));
        }
        return out;
    }
    match raw.named.as_deref() {
        Some("any") => {
            out.any = true;
            out.ty = Some("any".to_owned());
        }
        Some("never") => out.ty = Some("never".to_owned()),
        Some(other) => {
            out.problem = Some(format!(
                "luau-lsp reported no type error, and --annotate says `{other}`"
            ))
        }
        None => out.problem = Some("luau-lsp reported nothing for this probe".to_owned()),
    }
    out
}

/// How `target`'s shown type compares with what `found` gave; `None` unless it found a type.
fn judged(
    target: &Target,
    plan: &Plan,
    found: &ComputedVariant,
    prepared: &[Prepared],
    errors: &[CheckErrors],
) -> Option<DocCheck> {
    let shown = plan.shown.as_ref()?;
    let ty = found
        .ty
        .as_deref()
        .filter(|_| !found.any && !found.missing && found.problem.is_none())?;
    let unchecked = |note: &str| DocCheck {
        verdict: Verdict::Unchecked,
        note: Some(note.to_owned()),
        ..DocCheck::default()
    };
    let shown = match shown {
        Ok(shown) => shown,
        Err(error) => return Some(unchecked(error)),
    };
    let mut check = match plan.checks.get(&found.expr)? {
        Ok(at) => documented::judge(&prepared[*at], &errors[*at], ty),
        Err(note) => unchecked(note),
    };
    check.names = documented::name_diffs(&shown.params, ty, target.drop_self);
    Some(check)
}

/// The container a target's placeholders may be scoped to: its parent or its field's type.
fn container_of<'a>(package: &'a PackageModel, target: &'a Target) -> Option<&'a str> {
    match &target.slot {
        Slot::Item(id) => package.items.get(id)?.parent.as_deref(),
        Slot::Field { ty, .. } => Some(ty),
    }
}

/// An error message, with help when it is the config's fault.
fn describe(error: &str) -> String {
    match parse::setup_hint(error) {
        Some(hint) => format!("{error} ({hint})"),
        None => error.to_owned(),
    }
}

/// One member's variants as its [`Computed`] type.
fn combine(mut variants: Vec<ComputedVariant>) -> Computed {
    if variants.len() == 1 {
        let only = variants.remove(0);
        return Computed {
            ty: only.ty,
            signature: only.signature,
            any: only.any,
            missing: only.missing,
            problem: only.problem,
            expr: Some(only.expr),
            variants: Vec::new(),
            check: only.check,
        };
    }
    let checks: Vec<(&str, &DocCheck)> = variants
        .iter()
        .filter_map(|v| Some((v.expr.as_str(), v.check.as_ref()?)))
        .collect();
    let check = documented::combine(&checks);
    let found: Vec<&ComputedVariant> = variants.iter().filter(|v| v.ty.is_some()).collect();
    let agree = found
        .first()
        .filter(|first| found.iter().all(|v| v.ty == first.ty))
        .copied();
    let missing = variants.iter().all(|v| v.missing);
    let problem = if found.is_empty() && !missing {
        variants.iter().find_map(|v| v.problem.clone())
    } else {
        None
    };
    Computed {
        ty: agree.and_then(|v| v.ty.clone()),
        signature: agree.and_then(|v| v.signature.clone()),
        any: agree.is_some_and(|v| v.any),
        missing,
        problem,
        expr: None,
        variants,
        check,
    }
}

fn status(computed: Option<&Computed>) -> Status {
    let Some(computed) = computed else {
        return Status::NoExpression;
    };
    let probes: Vec<(bool, bool, bool)> = if computed.variants.is_empty() {
        vec![(computed.ty.is_some(), computed.any, computed.missing)]
    } else {
        computed
            .variants
            .iter()
            .map(|v| (v.ty.is_some(), v.any, v.missing))
            .collect()
    };
    if probes.iter().any(|&(typed, any, _)| typed && !any) {
        Status::Typed
    } else if probes.iter().any(|&(_, any, _)| any) {
        Status::Any
    } else if probes.iter().all(|&(_, _, missing)| missing) {
        Status::Missing
    } else {
        Status::Problem
    }
}

/// The signature or type the docs show for a member, unless that is `any` too.
fn documented(package: &PackageModel, slot: &Slot) -> Option<String> {
    let shown = match slot {
        Slot::Item(id) => {
            let item = package.items.get(id)?;
            match &item.signature {
                Some(signature) if item.kind.is_callable() => signature.text.clone(),
                _ => item.ty.clone()?,
            }
        }
        Slot::Field { ty, name } => package.items.get(ty)?.fields.iter().find(|f| &f.name == name)?.ty.clone()?,
    };
    (!matches!(shown.trim(), "any" | "any?")).then_some(shown)
}

fn attach(package: &mut PackageModel, slot: &Slot, computed: Computed) {
    match slot {
        Slot::Item(id) => {
            if let Some(item) = package.items.get_mut(id) {
                item.computed = Some(computed);
            }
        }
        Slot::Field { ty, name } => {
            if let Some(field) = package
                .items
                .get_mut(ty)
                .and_then(|item| item.fields.iter_mut().find(|f| &f.name == name))
            {
                field.computed = Some(computed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(function: bool) -> Target {
        Target {
            slot: Slot::Item("Value.Toggle".into()),
            id: "Value.Toggle".into(),
            display: "Value.Toggle".into(),
            drop_self: false,
            function,
            reasons: vec![Reason::HandDeclared],
            exprs: Vec::new(),
        }
    }

    fn raw(never: Option<&str>, named: Option<&str>, errors: &[&str]) -> Raw {
        Raw {
            never: never.map(Into::into),
            named: named.map(Into::into),
            errors: errors.iter().map(|e| (*e).to_owned()).collect(),
            unparsable: None,
        }
    }

    #[test]
    fn one_probe_each_way() {
        let t = target(true);
        let none = Aliases::default();
        let typed = variant(
            &t,
            "node.Music.Toggle",
            &raw(
                Some("(boolean?) -> boolean"),
                Some("(replicate:boolean?)->(boolean)"),
                &[],
            ),
            &none,
        );
        let expected =
            gloss_typetext::merge_names("(boolean?) -> boolean", "(replicate:boolean?)->(boolean)");
        assert_eq!(typed.ty.as_deref(), Some(expected.as_str()));
        assert_eq!(
            typed.signature,
            gloss_typetext::signature("Value.Toggle", &expected, false)
        );
        assert!(!typed.any && !typed.missing && typed.problem.is_none());

        // A dictionary's indexer: a table where a method was asked for.
        let false_hit = variant(
            &t,
            "node.Inventory.Toggle",
            &raw(
                Some("{ read Changed: (() -> ()) -> () -> () }"),
                Some("{Changed:()}"),
                &[],
            ),
            &none,
        );
        assert!(false_hit.missing && false_hit.ty.is_none());

        let any = variant(
            &t,
            "Data.Server.OnSave",
            &raw(None, Some("any"), &[]),
            &none,
        );
        assert!(any.any && any.ty.as_deref() == Some("any"));

        let missing = variant(
            &t,
            "node.Coins.Toggle",
            &raw(
                None,
                Some("any"),
                &["Key 'Toggle' not found in table '{ read Get: () -> number }'"],
            ),
            &none,
        );
        assert!(missing.missing && missing.ty.is_none() && missing.problem.is_none());

        let unknown = variant(
            &target(false),
            "Nope.X",
            &raw(
                None,
                Some("Unifiable<Error>"),
                &["Unknown global 'Nope'; consider assigning to it first"],
            ),
            &none,
        );
        assert!(unknown.problem.unwrap().contains("does not define `Nope`"));

        let silent = variant(&t, "x", &raw(None, None, &[]), &none);
        assert!(silent.problem.is_some());
    }

    #[test]
    fn aliases_go_back_before_the_names() {
        // Real luau-lsp 1.70.1 output for Signet's `Bundle.Client.Chat.On`.
        let connection = "{ read Connected: boolean, Destroy: ({ read Connected: boolean }) -> (), \
                          Disconnect: ({ read Connected: boolean }) -> () }";
        let aliases = Aliases::new(&[(connection.to_owned(), "Connection".to_owned())]);
        let never = format!("((string) -> ()) -> {connection}");
        let named = "(callback:(data:string)->())->({Connected:boolean,Destroy:(self:{Connected:boolean})->(),\
                     Disconnect:(self:{Connected:boolean})->()})";
        let t = Target {
            display: "ClientDuplex.On".into(),
            ..target(true)
        };
        let on = variant(
            &t,
            "Bundle.Client.Chat.On",
            &raw(Some(&never), Some(named), &[]),
            &aliases,
        );
        assert_eq!(
            on.ty.as_deref(),
            Some("(callback: (data: string) -> ()) -> Connection")
        );
        assert_eq!(
            on.signature.as_deref(),
            Some("ClientDuplex.On(callback: (data: string) -> ()): Connection")
        );
    }

    #[test]
    fn which_alias_expansions_are_used() {
        // Real expansions from Scribe's and Signet's `Id<>` probes.
        for used in [
            "{ read Connected: boolean, Destroy: ({ read Connected: boolean }) -> () }",
            "\"Degraded\" | \"Healthy\" | \"Outage\"",
            "setmetatable<{ M: number, E: number }, { __scribeBig: true }>",
            "t1 where t1 = setmetatable<{ Add: (t1, number) -> t1 }, { __unm: (t1) -> t1 }>",
            "t1 where t1 = { Next: t1?, Value: number }",
        ] {
            assert!(usable_expansion(used), "{used}");
        }
        for unused in [
            "() -> ()",
            "{ EndsAt: number? }",
            "number | string",
            "(Player, Enum.AnalyticsEconomyFlowType, string, number, number, string, string?, { [string]: any }?) -> ()",
            "Type functions do not currently support types of the form",
        ] {
            assert!(!usable_expansion(unused), "{unused}");
        }
    }

    #[test]
    fn variants_agree_or_not() {
        let v = |expr: &str, ty: Option<&str>, missing: bool| ComputedVariant {
            expr: expr.into(),
            ty: ty.map(Into::into),
            missing,
            ..ComputedVariant::default()
        };
        let agree = combine(vec![
            v(
                "node.Settings.Clear",
                Some("(replicate: boolean?) -> ()"),
                false,
            ),
            v("node.Coins.Clear", None, true),
            v(
                "node.Unlocked.Clear",
                Some("(replicate: boolean?) -> ()"),
                false,
            ),
        ]);
        assert_eq!(agree.ty.as_deref(), Some("(replicate: boolean?) -> ()"));
        assert!(!agree.missing && agree.expr.is_none() && agree.variants.len() == 3);
        assert_eq!(status(Some(&agree)), Status::Typed);

        let differ = combine(vec![
            v(
                "node.Music.Toggle",
                Some("(replicate: boolean?) -> boolean"),
                false,
            ),
            v(
                "node.Settings.Toggle",
                Some("(name: string, replicate: boolean?) -> boolean"),
                false,
            ),
        ]);
        assert!(differ.ty.is_none() && differ.signature.is_none());
        assert_eq!(status(Some(&differ)), Status::Typed);

        let nowhere = combine(vec![v("a.X", None, true), v("b.X", None, true)]);
        assert!(nowhere.missing && nowhere.problem.is_none());
        assert_eq!(status(Some(&nowhere)), Status::Missing);

        let single = combine(vec![v(
            "Data.Server.Flush",
            Some("(Player) -> boolean"),
            false,
        )]);
        assert_eq!(single.expr.as_deref(), Some("Data.Server.Flush"));
        assert!(single.variants.is_empty());
        assert_eq!(status(None), Status::NoExpression);
    }

    #[test]
    fn what_the_docs_show_for_a_member_typed_any() {
        let item = |id: &str, kind: &str, ty: Option<&str>, signature: Option<&str>| -> (String, gloss_model::Item) {
            let item = serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "kind": kind, "parent": null, "declared": "code",
                "public_path": null, "summary": null, "description": null, "ty": ty,
                "signature": signature.map(|text| serde_json::json!({ "text": text, "params": [], "returns": [] })),
                "code": null, "doc": null, "summary_comment": null,
                "fields": [{ "name": "store", "ty": "Store" }, { "name": "extra", "ty": "any" }],
            }))
            .unwrap();
            (id.to_owned(), item)
        };
        let package = PackageModel {
            items: [
                item("Server.OnSave", "property", Some("Signal"), None),
                item("Server.Raw", "property", Some("any"), None),
                item("Server.Flush", "function", None, Some("Server.Flush(player: Player): boolean")),
                item("type Config", "type", None, None),
            ]
            .into_iter()
            .collect(),
            ..PackageModel::default()
        };
        let docs = |slot: Slot| documented(&package, &slot);
        let field = |name: &str| Slot::Field { ty: "type Config".into(), name: name.into() };
        assert_eq!(docs(Slot::Item("Server.OnSave".into())).as_deref(), Some("Signal"));
        assert_eq!(docs(Slot::Item("Server.Flush".into())).as_deref(), Some("Server.Flush(player: Player): boolean"));
        assert_eq!(docs(field("store")).as_deref(), Some("Store"));
        // `any` in the docs too, or nothing.
        assert_eq!(docs(Slot::Item("Server.Raw".into())), None);
        assert_eq!(docs(field("extra")), None);
        assert_eq!(docs(Slot::Item("Server.Gone".into())), None);
    }
}
