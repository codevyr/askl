//! The core of a statement, and its required and optional statements.
//!
//! Law 8, as decision 7 states it ([`super::role`]): **a statement is
//! required when it names a start -- a name, a glob, a source -- is written
//! with `some`, or lies between two that do; the required statements of a
//! top-level statement are its core; every other statement is optional.**
//! Every line inside the core narrows both of its ends.  An optional
//! statement shows what its neighbour relates to and never removes it.
//! Each statement therefore has one [`Role`]: [`Role::Required`] or
//! [`Role::Optional`].  This module says what "between" means; whether a
//! statement starts is [`super::role::starts`].
//!
//! The query graph of one top-level statement has a vertex per substatement
//! and an undirected edge per scope nesting and per label use inside that
//! statement.  A statement that starts (a *terminal*) is in the core.  The
//! rule for the rest:
//!
//! > A vertex that starts nothing is in the core iff it reaches two
//! > different terminals along two routes that share no vertex except
//! > itself.
//!
//! Joined at the vertex, two such routes are a simple path between two
//! terminals through it, so the core is exactly the union of all simple
//! terminal-to-terminal paths: the core of a statement is one connected
//! component.  On a tree (a statement without label uses) there is one
//! simple path between two vertices, so the rule says what law 8 says: a
//! statement is in the core iff it lies on the path between two that start,
//! and the union of those paths is the smallest subtree holding every
//! one of them.  The routes are what keep the rule well defined once a label use
//! closes a cycle.  (A *minimum* Steiner tree would be NP-hard and not
//! unique; this union is unique and order-independent.)
//!
//! Plain reachability is not enough: in `"a" { func ; "b" }` both routes from
//! `func` leave through `"a"`, so `func` bridges nothing and is optional.
//!
//! Per candidate the check is a vertex-capacitated max-flow from the
//! candidate to the terminal set, stopped at 2.  Adding a vertex to the core
//! never changes another vertex's answer — such a vertex already lies on a
//! path between two terminals, so a route ending at it extends to one of
//! them — so one pass over the candidates decides all of them.

use std::collections::VecDeque;

/// A statement's part in its component (law 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// In the core, matched together with every name: it narrows both ends
    /// of each of its lines.
    Required,
    /// Read around the core: it shows what its neighbour relates to and
    /// never removes it.
    Optional,
}

/// What law 8 reads of one statement: whether it starts something, and its
/// lines to the other statements of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CoreRecord {
    /// The statement starts something ([`super::role::starts`]): it
    /// names a start, or it is written with `some`.
    pub(crate) starts: bool,
    /// The position of its parent in the list, when the parent is one of the
    /// query's statements (the query's own root wraps every top-level
    /// statement and is not).
    pub(crate) parent: Option<usize>,
    /// The positions of the statements whose labels it uses.
    pub(crate) uses: Vec<usize>,
}

/// Each statement's role, in the order of `records`.
///
/// The graph is the scope nesting plus the label uses whose provider is in
/// the same top-level statement; a provider in an earlier statement is an
/// evaluated input, not a neighbour.
pub(crate) fn core_roles(records: &[CoreRecord]) -> Vec<Role> {
    // The top-level statement each statement belongs to: the last parent
    // that is in the list.
    let root_of = |mut i: usize| {
        while let Some(p) = records[i].parent {
            i = p;
        }
        i
    };
    let roots: Vec<usize> = (0..records.len()).map(root_of).collect();

    let terminal: Vec<bool> = records.iter().map(|r| r.starts).collect();
    let mut edges = Vec::new();
    for (i, record) in records.iter().enumerate() {
        if let Some(j) = record.parent {
            edges.push((i, j));
        }
        for &j in &record.uses {
            if roots[i] == roots[j] {
                edges.push((i, j));
            }
        }
    }

    in_core(&terminal, &edges)
        .into_iter()
        .map(|in_the_core| match in_the_core {
            true => Role::Required,
            false => Role::Optional,
        })
        .collect()
}

/// For each vertex, whether it is in the core.  `terminal[v]` marks the
/// vertices that start (always in the core); `edges` are undirected.
fn in_core(terminal: &[bool], edges: &[(usize, usize)]) -> Vec<bool> {
    let n = terminal.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(a, b) in edges {
        if a != b {
            adj[a].push(b);
            adj[b].push(a);
        }
    }
    (0..n)
        .map(|v| terminal[v] || has_two_disjoint_routes(v, terminal, &adj))
        .collect()
}

/// Residual graph for a small max-flow.
struct Flow {
    to: Vec<usize>,
    cap: Vec<i32>,
    head: Vec<Vec<usize>>,
}

impl Flow {
    fn new(nodes: usize) -> Self {
        Flow {
            to: Vec::new(),
            cap: Vec::new(),
            head: vec![Vec::new(); nodes],
        }
    }

    fn add(&mut self, a: usize, b: usize, c: i32) {
        self.head[a].push(self.to.len());
        self.to.push(b);
        self.cap.push(c);
        self.head[b].push(self.to.len());
        self.to.push(a);
        self.cap.push(0);
    }

    /// One BFS augmentation of one unit; false when no path is left.
    fn augment(&mut self, s: usize, t: usize) -> bool {
        let mut via: Vec<Option<usize>> = vec![None; self.head.len()];
        let mut seen = vec![false; self.head.len()];
        seen[s] = true;
        let mut queue = VecDeque::from([s]);
        while let Some(x) = queue.pop_front() {
            if x == t {
                break;
            }
            for &e in &self.head[x] {
                let y = self.to[e];
                if self.cap[e] > 0 && !seen[y] {
                    seen[y] = true;
                    via[y] = Some(e);
                    queue.push_back(y);
                }
            }
        }
        if !seen[t] {
            return false;
        }
        let mut y = t;
        while let Some(e) = via[y] {
            self.cap[e] -= 1;
            self.cap[e ^ 1] += 1;
            y = self.to[e ^ 1];
        }
        true
    }
}

/// Two routes from `v` to two different terminals, sharing only `v`.
///
/// Vertex x is split into `in(x) = 2x` and `out(x) = 2x + 1`.  A
/// non-terminal x other than `v` passes one unit (`in → out`, capacity 1);
/// a terminal ends a route (`in → sink`, capacity 1) and passes nothing, so
/// two routes can neither share an intermediate vertex nor end at the same
/// terminal.  Routes that would run through a terminal to a farther one
/// are covered by stopping at the first.
fn has_two_disjoint_routes(v: usize, terminal: &[bool], adj: &[Vec<usize>]) -> bool {
    let n = terminal.len();
    let sink = 2 * n;
    let mut flow = Flow::new(2 * n + 1);
    for x in 0..n {
        if x == v {
            continue;
        }
        if terminal[x] {
            flow.add(2 * x, sink, 1);
        } else {
            flow.add(2 * x, 2 * x + 1, 1);
        }
    }
    for x in 0..n {
        if terminal[x] && x != v {
            continue; // a route never leaves a terminal
        }
        for &y in &adj[x] {
            if y != v {
                flow.add(2 * x + 1, 2 * y, 1);
            }
        }
    }
    let source = 2 * v + 1;
    flow.augment(source, sink) && flow.augment(source, sink)
}

#[cfg(test)]
mod tests {
    use super::{core_roles, in_core, CoreRecord, Role};

    /// `t` lists the terminals; the result lists the NON-terminals in the
    /// core.
    fn core(n: usize, t: &[usize], edges: &[(usize, usize)]) -> Vec<usize> {
        let mut terminal = vec![false; n];
        for &x in t {
            terminal[x] = true;
        }
        let s = in_core(&terminal, edges);
        (0..n).filter(|&v| s[v] && !terminal[v]).collect()
    }

    #[test]
    fn terminals_are_always_in_the_core_and_nothing_else_without_a_pair() {
        assert!(in_core(&[true], &[]) == vec![true]);
        assert_eq!(core(3, &[], &[(0, 1), (1, 2)]), Vec::<usize>::new());
        assert_eq!(core(3, &[0], &[(0, 1), (1, 2)]), Vec::<usize>::new());
        let s = in_core(&[false, true, false], &[(0, 1), (1, 2)]);
        assert_eq!(s, vec![false, true, false]);
    }

    #[test]
    fn a_path_between_two_terminals_is_in_the_core() {
        // s - v - t
        assert_eq!(core(3, &[0, 2], &[(0, 1), (1, 2)]), vec![1]);
        // s - v - w - t
        assert_eq!(core(4, &[0, 3], &[(0, 1), (1, 2), (2, 3)]), vec![1, 2]);
    }

    #[test]
    fn a_star_bridges_only_two_terminal_leaves() {
        // centre 0; leaves 1..=3
        let star = [(0, 1), (0, 2), (0, 3)];
        assert_eq!(core(4, &[1, 2], &star), vec![0]);
        assert_eq!(core(4, &[1], &star), Vec::<usize>::new());
    }

    #[test]
    fn a_pendant_off_a_terminal_cut_vertex_is_optional() {
        // `"a" { func ; "b" }`: a=0, func=1, b=2
        assert_eq!(core(3, &[0, 2], &[(0, 1), (0, 2)]), Vec::<usize>::new());
    }

    #[test]
    fn a_pendant_chain_off_a_core_bridge_is_optional() {
        // s - v - t, with v - w - x hanging off v
        let edges = [(0, 1), (1, 2), (1, 3), (3, 4)];
        assert_eq!(core(5, &[0, 2], &edges), vec![1]);
    }

    #[test]
    fn a_cycle_through_two_terminals_is_in_the_core_but_its_pendant_is_not() {
        // cycle 0-1-2-3-0, terminals 0 and 2, pendant 4 off 1
        let edges = [(0, 1), (1, 2), (2, 3), (3, 0), (1, 4)];
        assert_eq!(core(5, &[0, 2], &edges), vec![1, 3]);
    }

    #[test]
    fn a_cycle_with_one_terminal_bridged_through_a_cut_vertex() {
        // cycle 0-1-2-0 holds terminal 0; vertex 2 leads on to terminal 4
        // via 3.  Every cycle vertex is on some simple 0..4 path: 0-2-3-4
        // and 0-1-2-3-4.
        let edges = [(0, 1), (1, 2), (2, 0), (2, 3), (3, 4)];
        assert_eq!(core(5, &[0, 4], &edges), vec![1, 2, 3]);
    }

    #[test]
    fn a_second_cycle_without_terminals_is_optional() {
        // cycles 0-1-2-0 and 2-3-4-2 share cut vertex 2; terminals 0, 1
        let edges = [(0, 1), (1, 2), (2, 0), (2, 3), (3, 4), (4, 2)];
        assert_eq!(core(5, &[0, 1], &edges), vec![2]);
    }

    #[test]
    fn a_terminal_cut_vertex_does_not_bridge_for_others() {
        // s - v - t - w - u, terminals s, t, u: v and w each bridge a pair
        let edges = [(0, 1), (1, 2), (2, 3), (3, 4)];
        assert_eq!(core(5, &[0, 2, 4], &edges), vec![1, 3]);
        // v hanging off terminal t between two other terminals is optional
        let edges = [(0, 2), (2, 4), (2, 1)];
        assert_eq!(core(5, &[0, 2, 4], &edges), Vec::<usize>::new());
    }

    #[test]
    fn the_label_cycle_of_two_branches_sharing_a_callee() {
        // `func { "a" { @c } ; "b" { #c } }`
        // func=0, "a"=1, @c=2, "b"=3, #c=4; label edge @c - #c.
        let edges = [(0, 1), (1, 2), (0, 3), (3, 4), (4, 2)];
        assert_eq!(core(5, &[1, 3, 4], &edges), vec![0, 2]);
    }

    fn record(starts: bool, parent: Option<usize>, uses: &[usize]) -> CoreRecord {
        CoreRecord {
            starts,
            parent,
            uses: uses.to_vec(),
        }
    }

    #[test]
    fn core_roles_reads_the_nesting_of_the_records() {
        // `"a" { func ; "b" }`: func hangs off "a", one route, optional.
        let records = [
            record(true, None, &[]),
            record(false, Some(0), &[]),
            record(true, Some(0), &[]),
        ];
        assert_eq!(
            core_roles(&records),
            vec![Role::Required, Role::Optional, Role::Required]
        );
        // `func { "a" ; "b" }`: func bridges the two names.
        let records = [
            record(false, None, &[]),
            record(true, Some(0), &[]),
            record(true, Some(0), &[]),
        ];
        assert_eq!(core_roles(&records), vec![Role::Required; 3]);
    }

    #[test]
    fn core_roles_draws_a_label_use_only_inside_one_top_level_statement() {
        // 0: `@c "x"`; 1: `func { 2: <uses #c> ; 3: "b" }`.  The use of a
        // label from an earlier statement is an input, not a line: 2 hangs
        // off func, one route, optional.
        let records = [
            record(true, None, &[]),
            record(false, None, &[]),
            record(false, Some(1), &[0]),
            record(true, Some(1), &[]),
        ];
        assert_eq!(
            core_roles(&records),
            vec![
                Role::Required,
                Role::Optional,
                Role::Optional,
                Role::Required
            ]
        );
        // The same use inside one statement closes a cycle through the
        // names: `func { "a" { @c } ; "b" { 4: <uses @c> } }`.
        let records = [
            record(false, None, &[]),
            record(true, Some(0), &[]),
            record(false, Some(1), &[]),
            record(true, Some(0), &[]),
            record(false, Some(3), &[2]),
        ];
        assert_eq!(core_roles(&records), vec![Role::Required; 5]);
    }

    // ---- oracle -----------------------------------------------------------

    /// Brute force: v is in the core iff some simple path between two
    /// different terminals passes through v.
    fn oracle(terminal: &[bool], edges: &[(usize, usize)]) -> Vec<bool> {
        let n = terminal.len();
        let mut adj = vec![Vec::new(); n];
        for &(a, b) in edges {
            if a != b {
                adj[a].push(b);
                adj[b].push(a);
            }
        }
        let mut on_path = terminal.to_vec();
        fn walk(
            x: usize,
            start: usize,
            adj: &[Vec<usize>],
            terminal: &[bool],
            path: &mut Vec<usize>,
            seen: &mut [bool],
            on_path: &mut [bool],
        ) {
            if x != start && terminal[x] {
                for &p in path.iter() {
                    on_path[p] = true;
                }
                return; // a longer path through a terminal is two shorter ones
            }
            for &y in &adj[x] {
                if !seen[y] {
                    seen[y] = true;
                    path.push(y);
                    walk(y, start, adj, terminal, path, seen, on_path);
                    path.pop();
                    seen[y] = false;
                }
            }
        }
        for s in 0..n {
            if !terminal[s] {
                continue;
            }
            let mut seen = vec![false; n];
            seen[s] = true;
            let mut path = vec![s];
            walk(s, s, &adj, terminal, &mut path, &mut seen, &mut on_path);
        }
        on_path
    }

    fn all_pairs(n: usize) -> Vec<(usize, usize)> {
        let mut pairs = Vec::new();
        for a in 0..n {
            for b in a + 1..n {
                pairs.push((a, b));
            }
        }
        pairs
    }

    #[test]
    fn matches_the_brute_force_oracle_on_every_small_graph() {
        for n in 1..=5 {
            let pairs = all_pairs(n);
            for edge_mask in 0u32..(1 << pairs.len()) {
                let edges: Vec<_> = pairs
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| edge_mask & (1 << i) != 0)
                    .map(|(_, &e)| e)
                    .collect();
                for term_mask in 0u32..(1 << n) {
                    let terminal: Vec<bool> = (0..n).map(|v| term_mask & (1 << v) != 0).collect();
                    assert_eq!(
                        in_core(&terminal, &edges),
                        oracle(&terminal, &edges),
                        "n={n} edges={edges:?} terminals={terminal:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn matches_the_oracle_on_random_graphs_and_under_relabelling() {
        // Deterministic LCG: no dev-dependency, same graphs every run.
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = |m: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % m
        };
        for _ in 0..400 {
            let n = 6 + next(3) as usize; // 6..=8
            let pairs = all_pairs(n);
            let edges: Vec<_> = pairs.into_iter().filter(|_| next(100) < 35).collect();
            let terminal: Vec<bool> = (0..n).map(|_| next(100) < 35).collect();
            let got = in_core(&terminal, &edges);
            assert_eq!(
                got,
                oracle(&terminal, &edges),
                "edges={edges:?} t={terminal:?}"
            );

            // Relabel by a rotation and check the answer moves with it.
            let k = 1 + next(n as u64 - 1) as usize;
            let rel = |x: usize| (x + k) % n;
            let edges2: Vec<_> = edges.iter().map(|&(a, b)| (rel(a), rel(b))).collect();
            let mut terminal2 = vec![false; n];
            for v in 0..n {
                terminal2[rel(v)] = terminal[v];
            }
            let got2 = in_core(&terminal2, &edges2);
            for v in 0..n {
                assert_eq!(got[v], got2[rel(v)]);
            }
        }
    }
}
