//! A FRAGMENT IS SPELLED OUT ONCE.
//!
//! The three fragments the reads share are each rendered by one helper
//! (`fragments.rs`, and `attribution.rs` for the attribution rule that the
//! declaration a reference sits in is read by).  This test reads every
//! source file of `index/src` and `askld/src` and fails if one of them is
//! written out anywhere else, except the places listed in [`ALLOWED`], each
//! with the item it is in, how many times, and why it cannot call the helper.
//! An allowed place that no longer spells the fragment fails the test too, so
//! the list stays what is true.
//!
//! What is matched, on the source with string continuations joined and runs
//! of whitespace made one space (full-line `//` comments are not read):
//!
//! - CONTAINMENT by the numbering: `A.dfs_enter < B.dfs_enter AND
//!   B.dfs_enter < A.dfs_exit`;
//! - THE DECLARATION A REFERENCE SITS IN: the key `X.object_id =
//!   R.from_object` or `R.from_object = X.object_id`, and the attribution
//!   rule `R.relation = 0 OR R.nesting_level`;
//! - TARGETS THE SYMBOLS OF S: `R.to_symbol IN (SELECT`, `R.to_symbol + 0 IN
//!   (SELECT`, the symbols bound as values `R.to_symbol = ANY(`,
//!   `R.to_symbol + 0 = ANY(`, and the join form `JOIN
//!   index.symbol_instances A ON A.symbol = R.to_symbol`;
//! - AN INSTANCE HAS A BODY (unit BE): `A.content_range IS NOT NULL`.
//!
//! Explicit string predicates, no regex.  A spelling these predicates do not
//! know (a Diesel DSL chain, the comparison written the other way round) is
//! not caught: the test stops the spellings the code has had, not every one
//! it could have.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fragment {
    Containment,
    SitsIn,
    TargetsSymbols,
    HasBody,
}

/// Where a fragment's helper is: spelling it there is the point.
const HOMES: &[(Fragment, &str)] = &[
    (Fragment::Containment, "index/src/db_diesel/fragments.rs"),
    (Fragment::SitsIn, "index/src/db_diesel/fragments.rs"),
    (Fragment::SitsIn, "index/src/db_diesel/attribution.rs"),
    (Fragment::TargetsSymbols, "index/src/db_diesel/fragments.rs"),
    (Fragment::HasBody, "index/src/db_diesel/fragments.rs"),
];

/// A place that spells a fragment out and may: the file, the item (`fn` or
/// `const`) it is in, how many times, and why.
struct Allowed {
    fragment: Fragment,
    file: &'static str,
    item: &'static str,
    count: usize,
    why: &'static str,
}

const ALLOWED: &[Allowed] = &[
    Allowed {
        fragment: Fragment::Containment,
        file: "index/src/db_diesel/read/populate.rs",
        item: "PLACED_IN_LATERAL",
        count: 1,
        why: "a `const`: its text is folded into every layer cache key (`layers.rs`), \
              so it cannot be rendered by a function",
    },
    Allowed {
        fragment: Fragment::Containment,
        file: "askld/src/eph_placement_test.rs",
        item: "SWEEP",
        count: 1,
        why: "a test witness: the placement rule written out independently, to check \
              `PLACED_IN_LATERAL` against",
    },
    Allowed {
        fragment: Fragment::Containment,
        file: "index/src/db_diesel/attribution.rs",
        item: "a_relation_row_is_one_level_below_its_owner",
        count: 1,
        why: "a test witness: the text `belongs_to` renders, containment included",
    },
    Allowed {
        fragment: Fragment::SitsIn,
        file: "index/src/db_diesel/read/connect.rs",
        item: "REFS_SQL",
        count: 1,
        why: "the fixtures' numbering of their references, by range: it derives \
              `dfs_enter` and so cannot read it",
    },
    Allowed {
        fragment: Fragment::SitsIn,
        file: "index/src/db_diesel/sql/references_in.rs",
        item: "edges_relations",
        count: 1,
        why: "the edge read's heavy probe, one per (symbol, object): its key is the \
              object alone, as the index `symbol_refs_layer_uq (to_symbol, \
              from_object, …)` is; which candidate the reference sits in is tested \
              after, by `sits_in`, in the symbols arm",
    },
    Allowed {
        fragment: Fragment::TargetsSymbols,
        file: "index/src/db_diesel/sql/references_to.rs",
        item: "refs_parents_of_expr",
        count: 1,
        why: "a named variant of the relation: the target as a join of its instances",
    },
    Allowed {
        fragment: Fragment::TargetsSymbols,
        file: "index/src/db_diesel/sql/references_in.rs",
        item: "refs_children_of_expr",
        count: 1,
        why: "a named variant of the relation: the target as a join of its instances",
    },
    Allowed {
        fragment: Fragment::TargetsSymbols,
        file: "index/src/db_diesel/sql/references_to.rs",
        item: "held_symbols_are_bound_by_the_layer_of_their_instance",
        count: 1,
        why: "a test witness: the text the fragment renders for held symbols",
    },
    Allowed {
        fragment: Fragment::TargetsSymbols,
        file: "index/src/db_diesel/sql/references_to.rs",
        item: "ask_points",
        count: 1,
        why: "a named variant of the relation: the symbols are a relation of the \
              statement already, so no instance table is read",
    },
    Allowed {
        fragment: Fragment::HasBody,
        file: "askld/src/reference_answer/data.rs",
        item: "with_layers",
        count: 1,
        why: "the reference evaluator reads the rows of the layers a run made by \
              itself, so that it states the rule independently of the engine it is \
              held against",
    },
    Allowed {
        fragment: Fragment::HasBody,
        file: "index/src/db_diesel/read/fixtures_state_bodies_test.rs",
        item: "wrong_instances",
        count: 1,
        why: "a test witness: the fixtures' table of bodies, written out to check the \
              fixtures against, not a read of the engine",
    },
];

/// This file names the spellings it looks for.
const SELF: &str = "index/src/db_diesel/sql/spelled_once.rs";

/// `A.content_range IS NOT NULL`.
fn has_body(text: &[char]) -> Vec<usize> {
    find_all(text, ".content_range IS NOT NULL")
}

/// The source with string continuations joined, whitespace runs made one
/// space and full-line comments dropped; and for each character of it, the
/// line it came from.
fn normalise(source: &str) -> (Vec<char>, Vec<usize>) {
    let mut text = Vec::new();
    let mut line_of = Vec::new();
    let mut continued = false;
    for (n, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        // A `\` at the end of a line inside a string: the next line goes on
        // where this one stopped, its leading whitespace dropped.
        let (body, continues) = match line.strip_suffix('\\') {
            Some(body) => (body, true),
            None => (line, false),
        };
        let body = if continued { body.trim_start() } else { body };
        if !continued && !text.is_empty() {
            text.push(' ');
            line_of.push(n + 1);
        }
        for c in body.chars() {
            let c = if c.is_whitespace() { ' ' } else { c };
            if c == ' ' && text.last() == Some(&' ') {
                continue;
            }
            text.push(c);
            line_of.push(n + 1);
        }
        continued = continues;
    }
    (text, line_of)
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '{' | '}' | '$')
}

/// The token starting at `at`, and where it ends.
fn token(text: &[char], at: usize) -> (String, usize) {
    let mut end = at;
    while end < text.len() && is_token_char(text[end]) {
        end += 1;
    }
    (text[at..end].iter().collect(), end)
}

/// The token ending just before `at`.
fn token_before(text: &[char], at: usize) -> String {
    let mut start = at;
    while start > 0 && is_token_char(text[start - 1]) {
        start -= 1;
    }
    text[start..at].iter().collect()
}

fn starts_with(text: &[char], at: usize, s: &str) -> bool {
    let s: Vec<char> = s.chars().collect();
    at + s.len() <= text.len() && text[at..at + s.len()] == s[..]
}

fn find_all(text: &[char], s: &str) -> Vec<usize> {
    (0..text.len())
        .filter(|&i| starts_with(text, i, s))
        .collect()
}

/// `A.dfs_enter < B.dfs_enter AND B.dfs_enter < A.dfs_exit`.
fn containment(text: &[char]) -> Vec<usize> {
    let mut found = Vec::new();
    for at in find_all(text, ".dfs_enter < ") {
        let outer = token_before(text, at);
        let (inner, end) = token(text, at + ".dfs_enter < ".len());
        let Some(inner) = inner.strip_suffix(".dfs_enter") else {
            continue;
        };
        if !starts_with(text, end, " AND ") {
            continue;
        }
        let (again, end) = token(text, end + " AND ".len());
        if again != format!("{inner}.dfs_enter") || !starts_with(text, end, " < ") {
            continue;
        }
        let (exit, _) = token(text, end + " < ".len());
        if exit == format!("{outer}.dfs_exit") {
            found.push(at);
        }
    }
    found
}

/// The key `X.object_id = R.from_object` (either way round), and the rule
/// `R.relation = 0 OR R.nesting_level`.
fn sits_in(text: &[char]) -> Vec<usize> {
    let mut found = Vec::new();
    for (needle, other) in [
        (".object_id = ", ".from_object"),
        (".from_object = ", ".object_id"),
        (".relation = 0 OR ", ".nesting_level"),
    ] {
        for at in find_all(text, needle) {
            let (next, _) = token(text, at + needle.len());
            if next.ends_with(other) {
                found.push(at);
            }
        }
    }
    found
}

/// `R.to_symbol IN (SELECT`, `R.to_symbol + 0 IN (SELECT`, `R.to_symbol =
/// ANY(`, `R.to_symbol + 0 = ANY(`, and `JOIN index.symbol_instances A ON
/// A.symbol = R.to_symbol`.
fn targets_symbols(text: &[char]) -> Vec<usize> {
    let mut found = find_all(text, ".to_symbol IN (SELECT ");
    found.extend(find_all(text, ".to_symbol + 0 IN (SELECT "));
    found.extend(find_all(text, ".to_symbol = ANY("));
    found.extend(find_all(text, ".to_symbol + 0 = ANY("));
    for at in find_all(text, "JOIN index.symbol_instances ") {
        let (alias, end) = token(text, at + "JOIN index.symbol_instances ".len());
        if !starts_with(text, end, " ON ") {
            continue;
        }
        let (column, end) = token(text, end + " ON ".len());
        if column != format!("{alias}.symbol") || !starts_with(text, end, " = ") {
            continue;
        }
        let (target, _) = token(text, end + " = ".len());
        if target.ends_with(".to_symbol") {
            found.push(at);
        }
    }
    found.sort_unstable();
    found
}

/// The `fn` or `const` the line `line` (1-based) is in: the nearest one
/// declared at or above it.
fn item_of(source: &str, line: usize) -> String {
    let lines: Vec<&str> = source.lines().collect();
    for l in lines[..line].iter().rev() {
        let mut s = l.trim_start();
        if let Some(rest) = s.strip_prefix("pub(") {
            match rest.find(')') {
                Some(close) => s = rest[close + 1..].trim_start(),
                None => continue,
            }
        }
        if let Some(rest) = s.strip_prefix("pub ") {
            s = rest;
        }
        if let Some(rest) = s.strip_prefix("async ") {
            s = rest;
        }
        for keyword in ["fn ", "const ", "static "] {
            if let Some(rest) = s.strip_prefix(keyword) {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    return name;
                }
            }
        }
    }
    String::new()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// Every spelling of every fragment outside its home, as `(fragment, file,
/// item) -> lines`, files relative to the workspace.
fn spellings(workspace: &Path) -> BTreeMap<(Fragment, String, String), Vec<usize>> {
    let mut files = Vec::new();
    for root in ["index/src", "askld/src"] {
        rust_files(&workspace.join(root), &mut files);
    }
    assert!(files.len() > 50, "the sources were not found: {files:?}");
    let mut found: BTreeMap<(Fragment, String, String), Vec<usize>> = BTreeMap::new();
    for path in files {
        let file = path
            .strip_prefix(workspace)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if file == SELF {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let (text, line_of) = normalise(&source);
        for (fragment, at) in containment(&text)
            .into_iter()
            .map(|at| (Fragment::Containment, at))
            .chain(sits_in(&text).into_iter().map(|at| (Fragment::SitsIn, at)))
            .chain(
                targets_symbols(&text)
                    .into_iter()
                    .map(|at| (Fragment::TargetsSymbols, at)),
            )
            .chain(
                has_body(&text)
                    .into_iter()
                    .map(|at| (Fragment::HasBody, at)),
            )
        {
            if HOMES.contains(&(fragment, file.as_str())) {
                continue;
            }
            let line = line_of[at];
            found
                .entry((fragment, file.clone(), item_of(&source, line)))
                .or_default()
                .push(line);
        }
    }
    found
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the index crate is in the workspace")
        .to_path_buf()
}

#[test]
fn no_fragment_is_spelled_out_again() {
    let found = spellings(&workspace());
    let mut problems = Vec::new();
    for ((fragment, file, item), lines) in &found {
        match ALLOWED
            .iter()
            .find(|a| a.fragment == *fragment && a.file == file && a.item == item)
        {
            Some(allowed) if allowed.count == lines.len() => {}
            Some(allowed) => problems.push(format!(
                "{file}:{lines:?} ({item}): {fragment:?} spelled {} times, {} allowed ({})",
                lines.len(),
                allowed.count,
                allowed.why
            )),
            None => problems.push(format!(
                "{file}:{lines:?} ({item}): {fragment:?} is spelled out; render it from \
                 its helper in `fragments.rs`, or say in ALLOWED why it cannot"
            )),
        }
    }
    for allowed in ALLOWED {
        let key = (
            allowed.fragment,
            allowed.file.to_string(),
            allowed.item.to_string(),
        );
        if !found.contains_key(&key) {
            problems.push(format!(
                "{} ({}): allowed to spell {:?}, and no longer does; take it off ALLOWED",
                allowed.file, allowed.item, allowed.fragment
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The predicates see the spellings the code has had, and not their near
/// misses.  No files.
#[test]
fn the_predicates_match_the_fragments_and_nothing_near_them() {
    let at = |f: fn(&[char]) -> Vec<usize>, s: &str| f(&normalise(s).0).len();
    assert_eq!(
        at(
            containment,
            "\"x.dfs_enter < y.dfs_enter \\\n     AND y.dfs_enter < x.dfs_exit\""
        ),
        1
    );
    assert_eq!(
        at(
            containment,
            "o.dfs_enter < i.dfs_enter AND i.dfs_enter <= o.dfs_exit"
        ),
        0
    );
    assert_eq!(
        at(
            containment,
            "o.dfs_enter < i.dfs_enter AND i.dfs_enter < z.dfs_exit"
        ),
        0
    );
    assert_eq!(at(sits_in, "ON pd.object_id = sr.from_object AND"), 1);
    assert_eq!(at(sits_in, "WHERE sr.from_object = c.object_id"), 1);
    assert_eq!(at(sits_in, "(sr.relation = 0 OR sr.nesting_level = 1)"), 1);
    assert_eq!(at(sits_in, "o.id = sr.from_object"), 0);
    assert_eq!(at(targets_symbols, "sr.to_symbol IN (SELECT si.symbol"), 1);
    assert_eq!(
        at(targets_symbols, "sr.to_symbol + 0 IN (SELECT si.symbol"),
        1
    );
    assert_eq!(
        at(
            targets_symbols,
            "JOIN index.symbol_instances si ON si.symbol = sr.to_symbol"
        ),
        1
    );
    assert_eq!(
        at(targets_symbols, "JOIN targets t ON t.symbol = sr.to_symbol"),
        0
    );
    assert_eq!(at(targets_symbols, "sr.to_symbol = d.symbol"), 0);
    assert_eq!(at(targets_symbols, "sr.to_symbol + 0 = ANY($1)"), 1);
    assert_eq!(at(targets_symbols, "sr.to_symbol = ANY(n.symbols)"), 1);
    assert_eq!(at(targets_symbols, "sr.from_object = ANY($1)"), 0);
    assert_eq!(at(has_body, "WHERE pd.content_range IS NOT NULL AND"), 1);
    assert_eq!(at(has_body, "pd.content_range IS NULL"), 0);
    assert_eq!(item_of("const A: &str = \"\n  x\n\";\n", 2), "A");
    assert_eq!(item_of("pub(crate) async fn f() {\n  x\n}\n", 2), "f");
}
