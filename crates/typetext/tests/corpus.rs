//! Runs the crate over luau-lsp output recorded from Scribe and Signet. `<lib>.tsv` rows are
//! `pids<TAB>expression<TAB>never form<TAB>--annotate form`, weighted by their pid count; the
//! alias files are `alias<TAB>expansion`. Run with `-- --nocapture` to see the numbers.

use std::path::PathBuf;
use std::time::Instant;

use gloss_typetext::{
    Aliases, Entry, Function, Tail, Type, merge_names, parse, resugar, signature,
};

struct Pair {
    pids: usize,
    expr: String,
    never: String,
    annotate: String,
}

/// `tests/fixtures`, or `TYPETEXT_CORPUS_DIR` when set.
fn folder() -> PathBuf {
    match std::env::var_os("TYPETEXT_CORPUS_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
    }
}

fn rows(file: &str) -> Vec<Vec<String>> {
    let path = folder().join(file);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect()
}

fn pairs(lib: &str) -> Vec<Pair> {
    rows(&format!("{lib}.tsv"))
        .into_iter()
        .map(|row| {
            let [pids, expr, never, annotate] = <[String; 4]>::try_from(row).expect("four columns");
            Pair {
                pids: pids.split(',').count(),
                expr,
                never,
                annotate,
            }
        })
        .collect()
}

/// `(expansion, name)` pairs, as `resugar` takes them.
fn aliases(file: &str) -> Vec<(String, String)> {
    rows(file)
        .into_iter()
        .map(|row| {
            let [name, expansion] = <[String; 2]>::try_from(row).expect("two columns");
            (expansion, name)
        })
        .collect()
}

const LIBS: [&str; 2] = ["signet", "scribe"];

/// `scribe-cycles.tsv` rows, with `$body` and `$where` filled in from `node`'s type.
fn cycle_texts() -> Vec<(String, String, String)> {
    let rows = rows("scribe-cycles.tsv");
    let node = rows
        .iter()
        .find(|row| row[0] == "node")
        .expect("node's row")[1]
        .clone();
    let (body, place) = node.split_at(node.find(" where ").expect("node's cycle bindings"));
    rows.into_iter()
        .map(|row| {
            let [expr, never, annotate] = <[String; 3]>::try_from(row).expect("three columns");
            let never = never.replace("$body", body).replace("$where", place);
            (expr, never, annotate)
        })
        .collect()
}

fn cycle_text<'a>(
    texts: &'a [(String, String, String)],
    expr: &str,
) -> &'a (String, String, String) {
    texts
        .iter()
        .find(|(own, ..)| own == expr)
        .unwrap_or_else(|| panic!("no {expr} in scribe-cycles.tsv"))
}

/// Display names for Scribe's accessor tree and big number type, as `(expansion, name)`.
fn display_names(texts: &[(String, String, String)]) -> Vec<(String, String)> {
    vec![
        (
            cycle_text(texts, "node").1.clone(),
            "Value<Data>".to_owned(),
        ),
        (
            cycle_text(texts, "node.Essence.Get()").1.clone(),
            "BigValue".to_owned(),
        ),
    ]
}

/// The `LoadPhase` and `LogCode` union aliases, cut out of the types that hold them.
fn more_unions() -> Vec<(String, String)> {
    let state = pairs("scribe")
        .into_iter()
        .find(|pair| pair.expr == "Data.Server.GetState")
        .expect("Data.Server.GetState");
    let Ok(Type::Function(function)) = parse(&state.never) else {
        panic!("{}", state.never)
    };
    let Some(Type::Optional(phase)) = function.returns.types.get(1) else {
        panic!("{}", state.never)
    };
    let (entry, _) = aliases("scribe-aliases.tsv")
        .into_iter()
        .find(|(_, name)| name == "LogEntry")
        .expect("LogEntry");
    let Ok(Type::Table(entries)) = parse(&entry) else {
        panic!("{entry}")
    };
    let code = entries
        .iter()
        .find_map(|entry| match entry {
            Entry::Prop { key, ty, .. } if key == "Code" => Some(ty),
            _ => None,
        })
        .expect("LogEntry.Code");
    vec![
        (phase.to_string(), "LoadPhase".to_owned()),
        (code.to_string(), "LogCode".to_owned()),
    ]
}

/// Every alias at hand for `lib`.
fn all_aliases(lib: &str) -> Vec<(String, String)> {
    let mut all = aliases(&format!("{lib}-aliases.tsv"));
    all.extend(aliases(&format!("{lib}-union-aliases.tsv")));
    if lib == "scribe" {
        all.extend(more_unions());
        all.extend(display_names(&cycle_texts()));
    }
    all
}

fn percent(part: usize, whole: usize) -> String {
    format!(
        "{part}/{whole} ({:.1}%)",
        100.0 * part as f64 / whole.max(1) as f64
    )
}

#[test]
fn both_printers_parse_and_reprint() {
    for lib in LIBS {
        let pairs = pairs(lib);
        let total: usize = pairs.iter().map(|p| p.pids).sum();
        let (mut never_ok, mut annotate_ok, mut exact, mut exact_but_empty, mut round_trips) =
            (0, 0, 0, 0, 0);
        for pair in &pairs {
            for (text, form) in [(&pair.never, "never"), (&pair.annotate, "annotate")] {
                let tree = match parse(text) {
                    Ok(tree) => tree,
                    Err(e) => panic!("{lib} {} ({form}) does not parse: {e}\n{text}", pair.expr),
                };
                if form == "never" {
                    never_ok += pair.pids;
                } else {
                    annotate_ok += pair.pids;
                }
                let printed = tree.to_string();
                let again = parse(&printed)
                    .unwrap_or_else(|e| panic!("reprint does not parse: {e}\n{printed}"));
                assert_eq!(
                    again, tree,
                    "{lib} {}: reprint parses differently\n{printed}",
                    pair.expr
                );
                round_trips += pair.pids;
                if form == "never" {
                    if printed == *text {
                        exact += pair.pids;
                    }
                    // The one deliberate difference: `{}` for Luau's `{  }`.
                    if printed == text.replace("{  }", "{}") {
                        exact_but_empty += pair.pids;
                    } else {
                        panic!(
                            "{lib} {}: reprint differs\n  text: {text}\n  print: {printed}",
                            pair.expr
                        );
                    }
                }
            }
        }
        eprintln!(
            "{lib}: parsed never {}, annotate {}; never reprinted exactly {}, exactly but for `{{  }}` {}; parse(print(t)) == t {}",
            percent(never_ok, total),
            percent(annotate_ok, total),
            percent(exact, total),
            percent(exact_but_empty, total),
            percent(round_trips, 2 * total),
        );
    }
}

/// Whether every parameter of `function` has a name, and so do the callbacks among them.
fn fully_named(function: &Function) -> bool {
    function
        .params
        .iter()
        .all(|param| param.name.is_some() && callbacks(&param.ty).into_iter().all(fully_named))
}

/// The function types a parameter's type is or may be: through `?` and unions.
fn callbacks(ty: &Type) -> Vec<&Function> {
    match ty {
        Type::Function(function) => vec![function],
        Type::Optional(inner) => callbacks(inner),
        Type::Union(members) => members.iter().flat_map(callbacks).collect(),
        _ => Vec::new(),
    }
}

/// Named parameters anywhere in the tree.
fn names(ty: &Type) -> usize {
    match ty {
        Type::Function(function) => {
            function
                .params
                .iter()
                .map(|p| usize::from(p.name.is_some()) + names(&p.ty))
                .sum::<usize>()
                + match &function.variadic {
                    Some(Tail::Variadic(ty)) => names(ty),
                    _ => 0,
                }
                + function.returns.types.iter().map(names).sum::<usize>()
        }
        Type::Name { args, .. } => args.iter().map(names).sum(),
        Type::Table(entries) => entries
            .iter()
            .map(|entry| match entry {
                Entry::Prop { ty, .. } => names(ty),
                Entry::Indexer { key, value, .. } => names(key) + names(value),
            })
            .sum(),
        Type::Union(members) | Type::Intersection(members) => members.iter().map(names).sum(),
        Type::Optional(inner) | Type::Negation(inner) | Type::Truncated(inner) => names(inner),
        Type::Cycle { body, .. } => names(body),
        _ => 0,
    }
}

#[test]
fn names_merge_by_position() {
    for lib in LIBS {
        let pairs = pairs(lib);
        let (mut functions, mut named, mut possible, mut names_out, mut names_in) = (0, 0, 0, 0, 0);
        let sugar = Aliases::new(&all_aliases(lib));
        let mut named_sugared = 0;
        for pair in &pairs {
            let sugared = merge_names(&sugar.resugar(&pair.never), &pair.annotate);
            if parse(&sugared)
                .unwrap()
                .as_function()
                .is_some_and(fully_named)
            {
                named_sugared += pair.pids;
            }
            let merged = merge_names(&pair.never, &pair.annotate);
            let merged_tree = parse(&merged).unwrap();
            let typed = parse(&pair.never).unwrap();
            let annotated = parse(&pair.annotate).unwrap();
            assert_eq!(
                strip_names(merged_tree.clone()),
                strip_names(typed.clone()),
                "{lib} {}",
                pair.expr
            );
            // An alias name in `never` hides the names `--annotate` spells out (`Net.Server`).
            let (placed, given) = (names(&merged_tree), names(&annotated));
            assert!(
                placed == given || matches!(&typed, Type::Name { .. }),
                "{lib} {}: {placed} of {given} names placed\n{merged}",
                pair.expr
            );
            names_out += placed * pair.pids;
            names_in += given * pair.pids;
            let Some(function) = merged_tree.as_function() else {
                continue;
            };
            functions += pair.pids;
            if fully_named(function) {
                named += pair.pids;
            }
            if annotated.as_function().is_some_and(fully_named) {
                possible += pair.pids;
            }
            assert!(
                fully_named(function) || !annotated.as_function().is_some_and(fully_named),
                "{lib} {}\n{merged}",
                pair.expr
            );
        }
        eprintln!(
            "{lib}: function types fully named after the merge {}; fully named in --annotate {}; names placed {names_out} of {names_in} in --annotate; fully named after re-sugaring and the merge {}",
            percent(named, functions),
            percent(possible, functions),
            percent(named_sugared, functions),
        );
    }
}

fn strip_names(mut ty: Type) -> Type {
    fn walk(ty: &mut Type) {
        match ty {
            Type::Function(function) => {
                for param in &mut function.params {
                    param.name = None;
                    walk(&mut param.ty);
                }
                if let Some(Tail::Variadic(ty)) = &mut function.variadic {
                    walk(ty);
                }
                function.returns.types.iter_mut().for_each(walk);
            }
            Type::Name { args, .. } => args.iter_mut().for_each(walk),
            Type::Table(entries) => {
                for entry in entries {
                    match entry {
                        Entry::Prop { ty, .. } => walk(ty),
                        Entry::Indexer { key, value, .. } => {
                            walk(key);
                            walk(value);
                        }
                    }
                }
            }
            Type::Union(members) | Type::Intersection(members) => members.iter_mut().for_each(walk),
            Type::Optional(inner) | Type::Negation(inner) | Type::Truncated(inner) => walk(inner),
            Type::Cycle { body, bindings } => {
                walk(body);
                bindings.iter_mut().for_each(|(_, value)| walk(value));
            }
            _ => {}
        }
    }
    walk(&mut ty);
    ty
}

/// Plain text replacement, the baseline that matching on trees must beat.
fn replace_text(ty: &str, aliases: &[(String, String)]) -> String {
    let mut ordered: Vec<&(String, String)> = aliases.iter().collect();
    ordered.sort_by_key(|(expansion, _)| std::cmp::Reverse(expansion.len()));
    let mut out = ty.to_owned();
    for (expansion, name) in ordered {
        out = out.replace(expansion.as_str(), name);
    }
    out
}

#[test]
fn aliases_resugar_on_trees() {
    for lib in LIBS {
        let pairs = pairs(lib);
        let recorded = aliases(&format!("{lib}-aliases.tsv"));
        let mut with_unions = recorded.clone();
        with_unions.extend(aliases(&format!("{lib}-union-aliases.tsv")));
        let (sugar, sugar_unions) = (Aliases::new(&recorded), Aliases::new(&with_unions));
        let sugar_all = Aliases::new(&all_aliases(lib));
        let (mut before, mut text_after, mut after, mut after_unions) = (0, 0, 0, 0);
        let mut after_all = 0;
        let (mut types, mut shortened) = (0, 0);
        for pair in &pairs {
            let weight = pair.pids;
            let sugared = sugar.resugar(&pair.never);
            parse(&sugared).unwrap_or_else(|e| panic!("{lib} {}: {e}\n{sugared}", pair.expr));
            before += pair.never.len() * weight;
            text_after += replace_text(&pair.never, &recorded).len() * weight;
            after += sugared.len() * weight;
            after_unions += sugar_unions.resugar(&pair.never).len() * weight;
            after_all += sugar_all.resugar(&pair.never).len() * weight;
            types += weight;
            if sugared.len() < pair.never.replace("{  }", "{}").len() {
                shortened += weight;
            }
        }
        eprintln!(
            "{lib}: {types} types, {shortened} shortened; chars {before} -> text replacement {text_after}, trees {after}, trees with union aliases {after_unions}, with every alias {after_all}"
        );
        assert!(after <= text_after, "{lib}: {after} > {text_after}");
        assert!(after_unions <= after);
        assert!(after_all <= after_unions);
    }
}

#[test]
fn function_types_render_as_signatures() {
    for lib in LIBS {
        for pair in pairs(lib) {
            let merged = merge_names(&pair.never, &pair.annotate);
            let name = pair.expr.rsplit('.').next().unwrap_or(&pair.expr);
            let tree = parse(&merged).unwrap();
            let sig = signature(name, &merged, false);
            assert_eq!(sig.is_some(), tree.is_function(), "{lib} {}", pair.expr);
            if let Some(sig) = sig {
                assert!(
                    sig.starts_with(&format!("{name}(")) || sig.starts_with(&format!("{name}<")),
                    "{sig}"
                );
            }
        }
    }
    let flush = merge_names(
        "(Player, { Force: boolean?, Timeout: number? }?) -> boolean",
        "(player:Player,options:{Force:boolean?,Timeout:number?}?)->(boolean)",
    );
    assert_eq!(
        signature("Server.Flush", &flush, false).as_deref(),
        Some(
            "Server.Flush(player: Player, options: { Force: boolean?, Timeout: number? }?): boolean"
        )
    );
    let fire_list = merge_names(
        "({Player}, string, boolean) -> ()",
        "(players:{Player},string,boolean)->()",
    );
    assert_eq!(
        signature("ServerFirerArgs.FireList", &fire_list, false).as_deref(),
        Some("ServerFirerArgs.FireList(players: {Player}, string, boolean)")
    );
}

#[test]
fn the_largest_types_are_fast() {
    let pairs = pairs("scribe");
    let largest = pairs.iter().max_by_key(|p| p.never.len()).unwrap();
    let aliases = all_aliases("scribe");
    let start = Instant::now();
    let tree = parse(&largest.never).unwrap();
    let parsed = start.elapsed();
    let printed = tree.to_string();
    let done = merge_names(&resugar(&largest.never, &aliases), &largest.annotate);
    let total = start.elapsed();
    eprintln!(
        "{} ({} chars, cycle bindings: {}): parse {parsed:?}; parse, print, resugar and merge {total:?}; {} -> {} chars",
        largest.expr,
        largest.never.len(),
        matches!(tree, Type::Cycle { .. }),
        printed.len(),
        done.len(),
    );
    // Generous for debug builds; the point is no blow-up.
    assert!(total.as_millis() < 2000, "{total:?}");
}

#[test]
fn cycles_match_however_they_are_cut() {
    let texts = cycle_texts();
    for (expr, never, _) in &texts {
        assert_eq!(parse(never).unwrap().to_string(), *never, "{expr} reprints");
    }
    let aliases = Aliases::new(&display_names(&texts));
    let sugared = |expr: &str| aliases.resugar(&cycle_text(&texts, expr).1);
    let merged = |expr: &str| {
        let (_, never, annotate) = cycle_text(&texts, expr);
        merge_names(&aliases.resugar(never), annotate)
    };

    assert_eq!(sugared("node"), "Value<Data>");
    assert_eq!(sugared("Data.Server.Get"), "(Player) -> Value<Data>");
    // The fixtures lack Data.Server.Get's --annotate form; only its parameter matters here.
    let get = merge_names(&sugared("Data.Server.Get"), "(player:Player)->(any)");
    assert_eq!(
        signature("Server.Get", &get, false).as_deref(),
        Some("Server.Get(player: Player): Value<Data>")
    );
    assert_eq!(
        sugared("Data.Server.WaitForData"),
        "(Player, number?) -> (Value<Data>?, (\"erasing\" | \"load-failed\" | \"migration-failed\" | \"player-left\" | \"session-ended\" | \"shutdown\" | \"still-loading\" | \"timeout\")?)"
    );

    assert_eq!(sugared("node.Essence.Get()"), "BigValue");
    let add = merged("node.Essence.Get().Add");
    assert_eq!(add, "(BigValue, number | string | BigValue) -> BigValue");
    assert_eq!(
        signature("BigValue:Add", &add, true).as_deref(),
        Some("BigValue:Add(number | string | BigValue): BigValue")
    );
    let negate = merged("node.Essence.Get().Negate");
    assert_eq!(negate, "(BigValue) -> BigValue");
    assert_eq!(
        signature("BigValue:Negate", &negate, true).as_deref(),
        Some("BigValue:Negate(): BigValue")
    );
    let set = merged("node.Essence.Set");
    assert_eq!(
        set,
        "(value: number | string | BigValue, replicate: boolean?) -> BigValue"
    );
    assert_eq!(
        signature("Value.Set", &set, false).as_deref(),
        Some("Value.Set(value: number | string | BigValue, replicate: boolean?): BigValue")
    );
    assert_eq!(sugared("node.Get"), cycle_text(&texts, "node.Get").1);

    let purchase = pairs("scribe")
        .into_iter()
        .find(|pair| pair.expr == "Data.Server.Purchase")
        .expect("Data.Server.Purchase");
    let sugared = aliases.resugar(&purchase.never);
    assert!(
        sugared.contains("read Grant: ((Value<Data>, Player) -> ())?")
            && !sugared.contains(" where "),
        "{sugared}"
    );
    eprintln!(
        "Data.Server.Purchase: {} -> {} chars",
        purchase.never.len(),
        sugared.len()
    );
}

/// Whether a union anywhere in `ty` has one of `names` as a member.
fn union_holds(ty: &Type, names: &[&str]) -> bool {
    let inside = |ty: &Type| union_holds(ty, names);
    match ty {
        Type::Union(members) => {
            members
                .iter()
                .any(|member| names.iter().any(|name| member.is_name(name)))
                || members.iter().any(inside)
        }
        Type::Name { args, .. } => args.iter().any(inside),
        Type::Table(entries) => entries.iter().any(|entry| match entry {
            Entry::Prop { ty, .. } => inside(ty),
            Entry::Indexer { key, value, .. } => inside(key) || inside(value),
        }),
        Type::Function(function) => {
            function.params.iter().any(|param| inside(&param.ty))
                || matches!(&function.variadic, Some(Tail::Variadic(ty)) if inside(ty))
                || function.returns.types.iter().any(inside)
                || matches!(&function.returns.tail, Some(Tail::Variadic(ty)) if inside(ty))
        }
        Type::Intersection(members) => members.iter().any(inside),
        Type::Optional(inner) | Type::Negation(inner) | Type::Truncated(inner) => inside(inner),
        Type::Pack(pack) => pack.types.iter().any(inside),
        Type::Cycle { body, bindings } => {
            inside(body) || bindings.iter().any(|(_, value)| inside(value))
        }
        Type::String(_) | Type::Boolean(_) | Type::Typeof(_) | Type::Placeholder(_) => false,
    }
}

#[test]
fn union_aliases_match_whole_unions() {
    let all = all_aliases("scribe");
    let aliases = Aliases::new(&all);
    let pairs = pairs("scribe");
    let merged = |expr: &str| {
        let pair = pairs
            .iter()
            .find(|pair| pair.expr == expr)
            .unwrap_or_else(|| panic!("no {expr}"));
        merge_names(&aliases.resugar(&pair.never), &pair.annotate)
    };
    assert_eq!(
        signature(
            "Client.GetServiceStatus",
            &merged("Data.Client.GetServiceStatus"),
            false
        )
        .as_deref(),
        Some("Client.GetServiceStatus(): Status")
    );
    assert_eq!(
        signature("Server.GetState", &merged("Data.Server.GetState"), false).as_deref(),
        Some("Server.GetState(player: Player): (SessionState, LoadPhase?)")
    );
    assert_eq!(merged("Scribe.OnStatusChanged"), "Signal<Status, Status>");
    // `Status` and `LeaderboardStatus` share two of their three members.
    assert_eq!(
        merged("Scribe.LeaderboardStatus"),
        "{ read Degraded: LeaderboardStatus, read Healthy: LeaderboardStatus, read Starting: LeaderboardStatus }"
    );
    let unions: Vec<&str> = all
        .iter()
        .filter(|(expansion, _)| matches!(parse(expansion), Ok(Type::Union(_))))
        .map(|(_, name)| name.as_str())
        .collect();
    assert!(unions.contains(&"LogCode") && unions.contains(&"Status"));
    for pair in &pairs {
        let sugared = parse(&aliases.resugar(&pair.never)).unwrap();
        assert!(!union_holds(&sugared, &unions), "{}: {sugared}", pair.expr);
    }
}

#[test]
fn the_resugar_pass_is_fast() {
    let mut work: Vec<(usize, String)> = Vec::new();
    for (index, lib) in LIBS.iter().enumerate() {
        for pair in pairs(lib) {
            work.extend(std::iter::repeat_n((index, pair.never), pair.pids));
        }
    }
    work.extend(cycle_texts().into_iter().map(|(_, never, _)| (1, never)));
    let alias_lists = LIBS.map(all_aliases);
    let start = Instant::now();
    let sets = alias_lists.each_ref().map(|list| Aliases::new(list));
    let setup = start.elapsed();
    let (mut before, mut after) = (0, 0);
    for (index, never) in &work {
        before += never.len();
        after += sets[*index].resugar(never).len();
    }
    let total = start.elapsed();
    eprintln!(
        "resugar pass: {} types, {before} -> {after} chars; aliases read in {setup:?}, all done in {total:?}",
        work.len()
    );
    // Generous for debug builds; the point is no blow-up.
    assert!(total.as_millis() < 3000, "{total:?}");
}
