//! WHAT THE ANSWER SHOWS: the one decision of which symbols an answer shows,
//! made once, in the engine, after the statements and before the reads that
//! draw the answer's edges (unit UE1).
//!
//! The answer of the statements holds every symbol some drawn statement
//! kept.  The answer shows at most `cap` of them per statement (the
//! per-statement symbol cap: [`crate::execution_context::ExecutionContext::
//! symbol_cap`], or the statement's own `limits(symbols=…)`), the first by
//! `(path, offset, symbol id)`; a symbol shown by any of its statements is
//! shown.  `cap == 0` shows everything.
//!
//! The edge reads (`find_edges_between`, `find_has_edges_between`) are given
//! the instances of the shown symbols only, and the response assembly (the
//! binary's `assemble`, which the json, skeleton, markdown and MCP answers all
//! go through) ships the shown symbols: both read the one [`Shown`] the engine
//! puts on its result.  This is assembly, not discovery: it never narrows
//! what a statement selects, and hitting the cap is an invitation to page
//! (`?limit=`, `limits(symbols=…)`), never a cut read: each cut statement is
//! said by the budget's note at its words ([`crate::diagnostic::Diagnostic::
//! budget`]), which leaves the answer complete.

use std::collections::{HashMap, HashSet};

use index::db_diesel::SelectionNode;

use crate::offset_range::range_bounds_to_offsets;

/// The symbols an answer shows, and whether a statement had more than its
/// cap.  Made only by [`Shown::of`] (or [`Shown::all`]).
#[derive(Debug, Clone, Default)]
pub struct Shown {
    symbols: HashSet<i64>,
    cuts: Vec<StatementCut>,
}

/// A statement that had more symbols than its cap: where it is (its span as
/// the answer's nodes name it, `query_statements`), how many symbols it has,
/// and how many of them the answer shows (its first `cap`, and any of its
/// symbols another statement shows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementCut {
    pub start: usize,
    pub end: usize,
    pub shown: usize,
    pub total: usize,
}

impl Shown {
    /// What the answer `nodes` shows under the per-statement cap `default`
    /// (a statement's own `limits(symbols=…)` overrides it; `0` shows
    /// everything).  Each node carries the statements that selected it
    /// (`query_statements`, keyed by their span); a symbol's sort key is its
    /// least `(path, start offset)` over the nodes of its instances.
    pub fn of<'a>(nodes: impl IntoIterator<Item = &'a SelectionNode>, default: usize) -> Shown {
        let mut sym_key: HashMap<i64, (String, i32)> = HashMap::new();
        let mut stmt_symbols: HashMap<(usize, usize), HashSet<i64>> = HashMap::new();
        let mut stmt_limit: HashMap<(usize, usize), Option<usize>> = HashMap::new();
        for node in nodes {
            for stmt in &node.query_statements {
                let span = (stmt.start, stmt.end);
                stmt_symbols.entry(span).or_default().insert(node.symbol.id);
                stmt_limit.entry(span).or_insert(stmt.symbols_limit);
            }
            let start = range_bounds_to_offsets(&node.symbol_instance.offset_range)
                .map(|(s, _)| s)
                .unwrap_or(0);
            let key = (node.object.filesystem_path.clone(), start);
            sym_key
                .entry(node.symbol.id)
                .and_modify(|k| {
                    if key < *k {
                        *k = key.clone();
                    }
                })
                .or_insert(key);
        }
        let (symbols, cuts) =
            select_kept_per_command(&sym_key, &stmt_symbols, &stmt_limit, default);
        Shown { symbols, cuts }
    }

    /// Every symbol of `symbols` shown, nothing truncated.
    pub fn all(symbols: impl IntoIterator<Item = i64>) -> Shown {
        Shown {
            symbols: symbols.into_iter().collect(),
            cuts: Vec::new(),
        }
    }

    /// Whether the answer shows `symbol`.
    pub fn contains(&self, symbol: i64) -> bool {
        self.symbols.contains(&symbol)
    }

    /// The shown symbols.
    pub fn symbols(&self) -> &HashSet<i64> {
        &self.symbols
    }

    /// Whether any statement had more symbols than its cap.
    pub fn truncated(&self) -> bool {
        !self.cuts.is_empty()
    }

    /// The statements that had more symbols than their cap, in the order
    /// they are written.
    pub fn cuts(&self) -> &[StatementCut] {
        &self.cuts
    }
}

/// Choose which symbols survive the result cap.  The cap applies PER
/// COMMAND — each selector is its own request with its own budget, so a
/// command's nodes never compete with another command's (a dedicated anchor
/// cannot be evicted by a neighbour's fan-out; the failure mode is
/// unrepresentable rather than merely deprioritised).  Each command's cap is
/// its `limits(symbols=)` value (from `stmt_limit`) or `default` when unset.
/// Within a command, the first `cap` symbols by `(path, offset, symbol id)`
/// are kept; a symbol kept by ANY command survives.  `cap == 0` = unlimited.
/// Returns the kept id set and the commands that were truncated, each with
/// its own counts, in the order they are written.
fn select_kept_per_command(
    sym_key: &HashMap<i64, (String, i32)>,
    stmt_symbols: &HashMap<(usize, usize), HashSet<i64>>,
    stmt_limit: &HashMap<(usize, usize), Option<usize>>,
    default: usize,
) -> (HashSet<i64>, Vec<StatementCut>) {
    let mut kept: HashSet<i64> = HashSet::new();
    let mut cut: Vec<(usize, usize)> = Vec::new();
    for (span, symbols) in stmt_symbols.iter() {
        let cap = stmt_limit.get(span).copied().flatten().unwrap_or(default);
        if cap == 0 || symbols.len() <= cap {
            kept.extend(symbols.iter().copied());
            continue;
        }
        cut.push(*span);
        let mut ids: Vec<i64> = symbols.iter().copied().collect();
        ids.sort_by(|a, b| {
            let ka = &sym_key[a];
            let kb = &sym_key[b];
            (ka.0.as_str(), ka.1, *a).cmp(&(kb.0.as_str(), kb.1, *b))
        });
        ids.truncate(cap);
        kept.extend(ids);
    }
    // Counted once every statement has kept its own: a symbol of a cut
    // statement that another statement shows is shown.
    cut.sort_unstable();
    let cuts = cut
        .into_iter()
        .map(|span| {
            let symbols = &stmt_symbols[&span];
            StatementCut {
                start: span.0,
                end: span.1,
                shown: symbols.iter().filter(|s| kept.contains(s)).count(),
                total: symbols.len(),
            }
        })
        .collect();
    (kept, cuts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(path: &str, off: i32) -> (String, i32) {
        (path.to_string(), off)
    }

    fn stmts(groups: &[(usize, &[i64])]) -> HashMap<(usize, usize), HashSet<i64>> {
        groups
            .iter()
            .map(|(i, ids)| ((*i, *i + 1), ids.iter().copied().collect()))
            .collect()
    }

    /// No per-command `limits()` overrides — every group uses the default.
    fn no_limits() -> HashMap<(usize, usize), Option<usize>> {
        HashMap::new()
    }

    #[test]
    fn select_kept_unlimited_and_under_cap() {
        let mut m = HashMap::new();
        m.insert(1i64, key("/a", 0));
        m.insert(2, key("/b", 0));
        let st = stmts(&[(0, &[1, 2])]);

        let (kept, cuts) = select_kept_per_command(&m, &st, &no_limits(), 0); // 0 = unlimited
        assert!(cuts.is_empty());
        assert_eq!(kept.len(), 2);

        let (kept, cuts) = select_kept_per_command(&m, &st, &no_limits(), 5); // total <= cap
        assert!(cuts.is_empty());
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn the_cap_is_per_command_so_a_dedicated_selector_always_shows() {
        // The live scenario: statement 0 fans out over symbols whose paths
        // sort FIRST and overflow the cap; statement 1 anchors one symbol
        // whose path sorts LAST.  Under a global cap the anchor loses the
        // lottery; per statement, it cannot even compete.
        let mut m = HashMap::new();
        m.insert(1i64, key("/drivers/a", 0));
        m.insert(2, key("/drivers/b", 0));
        m.insert(3, key("/drivers/c", 0));
        m.insert(4, key("/fs/sysfs", 0));
        let st = stmts(&[(0, &[1, 2, 3]), (10, &[4])]);

        let (kept, cuts) = select_kept_per_command(&m, &st, &no_limits(), 2);
        assert!(!cuts.is_empty(), "statement 0 overflowed its budget");
        assert!(kept.contains(&4), "the dedicated selector keeps its node");
        assert!(
            kept.contains(&1) && kept.contains(&2) && !kept.contains(&3),
            "statement 0 keeps its own first `cap` by (path, offset, id)"
        );
    }

    #[test]
    fn a_shared_symbol_survives_if_any_statement_keeps_it() {
        // Symbol 3 sorts past statement 0's budget but is also statement 1's
        // only node — kept.
        let mut m = HashMap::new();
        m.insert(1i64, key("/a", 0));
        m.insert(2, key("/b", 0));
        m.insert(3, key("/c", 0));
        let st = stmts(&[(0, &[1, 2, 3]), (10, &[3])]);

        let (kept, cuts) = select_kept_per_command(&m, &st, &no_limits(), 2);
        assert!(!cuts.is_empty());
        assert!(
            kept.contains(&3),
            "statement 1 keeps what statement 0 dropped"
        );
        assert_eq!(kept.len(), 3);
    }

    #[test]
    fn a_per_command_limits_verb_raises_that_commands_budget() {
        // Command at span (0,1) has 4 symbols; its `limits(symbols=3)` lets 3
        // through while command (10,11) uses the (smaller) default of 1.
        let mut m = HashMap::new();
        m.insert(1i64, key("/a", 0));
        m.insert(2, key("/b", 0));
        m.insert(3, key("/c", 0));
        m.insert(4, key("/d", 0));
        m.insert(5, key("/e", 0));
        let st = stmts(&[(0, &[1, 2, 3, 4]), (10, &[5])]);
        let mut limits = HashMap::new();
        limits.insert((0usize, 1usize), Some(3usize));

        let (kept, cuts) = select_kept_per_command(&m, &st, &limits, 1);
        assert!(!cuts.is_empty());
        assert!(
            kept.contains(&1) && kept.contains(&2) && kept.contains(&3) && !kept.contains(&4),
            "the verb command keeps its own first 3"
        );
        assert!(
            kept.contains(&5),
            "the other command keeps its 1 (the default)"
        );
    }

    /// A CUT STATEMENT IS NAMED WITH ITS OWN COUNTS: how many of its symbols
    /// it has, and how many of them the answer shows (its first `cap`, and
    /// any another statement shows).  A statement within its cap is not
    /// named.
    #[test]
    fn each_cut_statement_is_named_with_its_own_counts() {
        let mut m = HashMap::new();
        m.insert(1i64, key("/a", 0));
        m.insert(2, key("/b", 0));
        m.insert(3, key("/c", 0));
        m.insert(4, key("/d", 0));
        m.insert(5, key("/e", 0));
        let st = stmts(&[(0, &[1, 2, 3, 4]), (10, &[3, 5])]);

        let (kept, cuts) = select_kept_per_command(&m, &st, &no_limits(), 2);
        // Statement 0 keeps 1 and 2 by its cap; statement 10 keeps 3 and 5,
        // and 3 is one of statement 0's symbols too: three of its four are
        // shown.
        assert_eq!(kept.len(), 4);
        assert_eq!(
            cuts,
            vec![StatementCut {
                start: 0,
                end: 1,
                shown: 3,
                total: 4,
            }]
        );

        let (_, cuts) = select_kept_per_command(&m, &st, &no_limits(), 0);
        assert!(cuts.is_empty(), "nothing is cut under no cap");
    }

    #[test]
    fn select_kept_caps_by_path_offset_id() {
        // A single statement behaves exactly as the old global cap did.
        let mut m = HashMap::new();
        m.insert(10i64, key("/b", 0)); // 3rd by (path, offset)
        m.insert(11, key("/a", 50)); // 2nd
        m.insert(12, key("/a", 10)); // 1st
        let st = stmts(&[(0, &[10, 11, 12])]);

        let (kept, cuts) = select_kept_per_command(&m, &st, &no_limits(), 2);
        assert!(!cuts.is_empty());
        assert_eq!(kept.len(), 2);
        assert!(kept.contains(&12) && kept.contains(&11));
        assert!(!kept.contains(&10));
    }
}
