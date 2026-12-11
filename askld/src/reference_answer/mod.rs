//! THE REFERENCE EVALUATOR (roadmap unit A2): the answer the algebra defines
//! for a query, computed in Rust, uncapped, over a fixture.  It is the
//! oracle the engine is held to (`agreement.rs`, the rule of A5): where the
//! engine's answer is whole, its rows are the oracle's; where it is cut,
//! every row it draws is one of the oracle's.
//!
//! # What it computes
//!
//! `2-algebra.md` §5: **the core is an acyclic join, and its meaning is the
//! full reduction: every row of every core statement takes part in at least
//! one full match of the core.**  Here, per top-level statement:
//!
//! 1. **Rows.**  A statement's candidate rows `D(s)` are the visible
//!    instances whose symbol passes the statement's tests: its filter
//!    conjunction (hidden set included, as the parser placed it) and the
//!    `or` of its selectors' own tests ([`test_of`]).  A label use stands for
//!    its label's SYMBOLS (`DECISIONS.md` §4g, "A"): the label's value is the
//!    set of symbols its statements ended with, and the use's candidates are
//!    the visible rows of those symbols that pass the use's own tests, as a
//!    name's are; from there it is a statement like any other (its braces
//!    hold of one thing of them, point 2; what it keeps, point 7).  A
//!    statement that names
//!    nothing leaves folded symbols out unless it says `unnest` (on a
//!    listing: unless it says `nested` or `unnest`), as `DECISIONS.md` §4b
//!    and `containment.md` §4 have it.
//! 2. **Things.**  `DECISIONS.md` §4g: the conditions in a statement's
//!    braces hold of one thing; statements connect through symbols.  The
//!    thing of a row ([`Inst::thing`]) is its symbol when the row is a
//!    container row (instance type `Containment`: one place of its
//!    container), and the row itself otherwise.  So a declaration and a
//!    definition are two things of one symbol, and a directory over two
//!    files is one thing in two places.
//! 3. **The edge between a statement and its parent** is decided by the
//!    child's relationship word (decision 26), as the parser resolved it
//!    (`Statement::edge_expr`): a disjunction of containment and a test on
//!    a reference row.  Every line pairs a parent THING with a child
//!    SYMBOL.  Parent row `p` and child row `c` are related when
//!    - the word admits containment and some place of `p`'s thing holds, in
//!      its depth-first interval in the same object, a visible instance of
//!      `c`'s symbol (any one, not only a row of the child statement), or
//!    - some reference row in the interval of a place of `p`'s thing passes
//!      the word's test and names `c`'s symbol.  A reference belongs to
//!      every declaration around it; a relation row (`declares`, `holds`)
//!      only to the one it sits directly in
//!      (`index::db_diesel::attribution`).
//!
//!    So a row matches when its thing meets every line in its statement's
//!    braces and its symbol meets the line to its parent.  Which rows of a
//!    matching thing the statement KEEPS is point 7.
//! 4. **The core** is every statement that starts (names a start, or says
//!    `some`) and every one between two that do (decision 7), restated here
//!    for a tree: a statement that starts nothing is in the core when two of
//!    the subtrees around it each hold a statement that starts.  It is not
//!    taken from `statement::core`: the oracle states the language's rule on
//!    its own, as it does every other part.
//! 5. **The reduction**: semi-joins along every edge of the core, both ways,
//!    until nothing changes.  On a tree (an acyclic join) that fixpoint is
//!    the full reduction.
//! 6. **Optional statements** are run after the core, from their neighbour's
//!    reduced rows outward (`2-algebra.md` §5, "an optional statement is an
//!    outer step run after the core"): an optional statement's rows are the
//!    candidates its neighbour's rows relate to, uncapped.
//!
//! 7. **What a statement keeps** (`DECISIONS.md` §4g, 2026-12-11: a
//!    statement keeps the rows that witness its lines).  Points 1 to 6 decide
//!    what matches; then each statement's rows are projected, once its
//!    top-level statement is evaluated ([`Evaluation::project`]).  A line
//!    NARROWS its parent when both ends are in the core or the parent is an
//!    optional statement derived through it; it narrows its child when both
//!    ends are in the core or the child is an optional statement derived
//!    from it.
//!    - A statement with a child line that narrows it keeps the rows whose
//!      OWN interval relates, by that line, to a symbol the child ended with
//!      (the union over those lines): a no-op for a row that is its own
//!      thing; of a container, the places that witness a line.
//!    - A statement with children and no such line keeps all its rows.
//!    - A statement without children, reached by a line that narrows it,
//!      keeps the rows whose symbol a reference the line admits, from a place
//!      of a kept parent thing, names, and the rows a place of a kept parent
//!      thing holds; reached by nothing that narrows it, all its rows.
//!      A symbol of it none of whose rows is so kept (the line
//!      held another instance of it: the statement's rows are a layer's, or
//!      named by id) keeps all its rows: the symbols it ends with are those
//!      it matched.
//!
//!    Lines are still followed from things (points 3 and 6): a place of a
//!    thing that is not kept still relates its thing.
//!
//! A statement written with `forced` is a component of its own, selected by
//! itself (`statement/drawn.rs`); a `quiet` statement is computed like any
//! other and marked not drawn.
//!
//! # Interface
//!
//! [`reference_answer`] takes a fixture (one of the `test_util` names) and a
//! query, and returns per statement (in the order written, `context` lines
//! left out) the rows it keeps (point 7): instance ids and their symbol ids, keyed
//! by the span the engine's answer names a statement by
//! (`Command::query_statement_span`, carried in every node's
//! `query_statements`).  Instances are what the engine's answer draws, so
//! they are what A4 compares; the symbols are there for reading.  Left out:
//! the edges the answer draws between rows, notices and warnings (A5
//! compares notices separately), and the layer activations and SQL.
//!
//! # Layers (unit L1)
//!
//! A query whose statements make layers (`search`, `loc`, a `layer { }`
//! literal) is answered by [`reference_answer_layered`], given the layers an
//! engine run made, per statement ([`MadeLayers`], read from the run's
//! `ExecutionContext` by [`made_layers`]).  The evaluator TRUSTS the
//! materialisation: which rows a layer holds, and where each sits in its
//! object's depth-first order (the populate places an ephemeral row inside
//! the innermost persistent instance around it, as a leaf), are read from
//! the layer by the evaluator's own SQL ([`FixtureData::with_layers`]).  It
//! CHECKS the reduction: what an ephemeral row relates to, and which rows of
//! each statement survive, are computed here as for any other row.
//!
//! - A statement that makes a layer has as its source's rows the rows of
//!   the layers it made; its other words filter them, as any statement's.
//! - Visibility is the engine's rule, stated in the evaluator's terms: a
//!   statement sees the persistent rows and the rows of every layer made by
//!   a statement of its own top-level statement or of an earlier one (a
//!   tree's layers are visible to the whole tree; nothing of a later tree to
//!   an earlier one).  A reference row is seen by the same rule.
//!
//! What the evaluator does not answer it says so, [`NotSupported`], rather
//! than guess: a source other than a name, a glob or a label (`search`,
//! `loc` and a layer literal are read from layers the query populates; they
//! are answered only given the layers made, [`reference_answer_layered`]),
//! `limits( … )` (a cut the engine does not flag), a label used before or
//! inside the top-level statement that defines it (the engine refuses it
//! when it runs; here it would be a cycle), a test leaf it does not know,
//! and a query the engine refuses when it parses it.  The forms the parser
//! still refuses (`and` / `not` on relationship words, `no`, set steps)
//! never reach it; nor does `or` across a type and a relationship word.
//!
//! Two statements can share the span the answer names them by (`{ { } }`,
//! braces that hold only a `context` line); a comparison by span then
//! compares the union of their rows (`agreement.rs`).
//!
//! # Where it lives
//!
//! A `#[cfg(test)]` module of `askld`: it is test support only (it needs a
//! fixture database and the test harness that starts it), it reads the
//! parsed query, which is `askld`'s, and the tests that hold the engine to
//! it are `askld` tests that call it as `crate::reference_answer`.  Nothing of it
//! is compiled into the server.
//!
//! # Readings the design text does not settle
//!
//! Each is marked `OPEN (A2)` where it is taken; the evaluator takes the
//! reading the present engine has.
//!
//! - OPEN (A2): an optional statement below an optional statement (`"a" { func
//!   { } }`) lists what the optional statement above it ended with relates to:
//!   a chain of outer steps.
//! - OPEN (A2): a `quiet` statement takes part in its own top-level
//!   statement as any other does; it only is not drawn.

mod data;
mod test_of;

#[cfg(test)]
mod a5;
#[cfg(test)]
mod a5c;
#[cfg(test)]
mod agreement;
#[cfg(test)]
mod all_cores;
#[cfg(test)]
mod corpus;
#[cfg(test)]
mod differential;
#[cfg(test)]
mod label_cores;
#[cfg(test)]
mod layer_cores;
#[cfg(test)]
mod layered;
#[cfg(test)]
mod some_leaf;
#[cfg(test)]
mod staged_cores;
#[cfg(test)]
mod tests;

use data::Ref;
pub(crate) use data::{fixture_data, FixtureData, Inst};
use test_of::Test;

use crate::hierarchy::Hierarchy;
use crate::statement::{ChildKind, Statement};
use crate::verb::OwnPredicate;
use index::db_diesel::TraversalMode;
use index::edge::{Edge, RefTest};
use index::roles::{Relation, Roles};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

/// A form the reference evaluator does not answer, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotSupported(pub(crate) String);

impl std::fmt::Display for NotSupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not supported: {}", self.0)
    }
}

/// A statement's part in the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Required, in the core: its rows are the full reduction's.
    Required,
    /// Optional, outside the core: what its neighbour's rows relate to.
    Optional,
}

/// What one statement ends with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatementAnswer {
    /// The span the engine's answer names the statement by
    /// (`Command::query_statement_span`).
    pub(crate) span: (usize, usize),
    /// Its text, for messages.
    pub(crate) text: String,
    pub(crate) part: Part,
    /// Whether what it selects is drawn (not under `quiet`).
    pub(crate) drawn: bool,
    pub(crate) instances: BTreeSet<i64>,
    pub(crate) symbols: BTreeSet<i64>,
}

/// The reference answer of a query: one entry per statement, in the order
/// written, `context` lines left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReferenceAnswer {
    pub(crate) statements: Vec<StatementAnswer>,
}

impl ReferenceAnswer {
    /// The statement whose text (trimmed) is `text`; panics when there is
    /// not exactly one.
    pub(crate) fn of(&self, text: &str) -> &StatementAnswer {
        let found: Vec<&StatementAnswer> = self
            .statements
            .iter()
            .filter(|s| s.text.trim() == text)
            .collect();
        assert_eq!(found.len(), 1, "statements written `{text}`: {self:#?}");
        found[0]
    }
}

/// The reference answer of `query` on `fixture` (a `test_util` fixture).
pub(crate) fn reference_answer(
    fixture: &str,
    query: &str,
) -> Result<ReferenceAnswer, NotSupported> {
    let data = fixture_data(fixture);
    reference_answer_on(&data, query)
}

/// The layers one engine run of a query made, per statement that makes
/// one, by the span the answer names the statement by
/// (`Command::query_statement_span`): every shard (root, layer, selection)
/// of every visible root (unit L1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MadeLayers(pub(crate) BTreeMap<(usize, usize), Vec<i64>>);

impl MadeLayers {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.values().all(|l| l.is_empty())
    }

    fn all(&self) -> Vec<i64> {
        let all: BTreeSet<i64> = self.0.values().flatten().copied().collect();
        all.into_iter().collect()
    }
}

/// The layers the execution of `root` under `ctx` made, per statement
/// (the engine records them by statement identity in phase M of each tree).
pub(crate) fn made_layers(
    root: &crate::statement::Statement,
    ctx: &crate::execution_context::ExecutionContext,
) -> MadeLayers {
    let mut made = MadeLayers::default();
    let _ = crate::scope::visit::<_, ()>(root.scope(), &mut |s| {
        if let Some(layers) = ctx
            .compiled
            .layers_made
            .get(&crate::execution_context::statement_key(&s))
        {
            let span = s.command().query_statement_span();
            made.0.insert((span.start(), span.end()), layers.clone());
        }
        Ok(true)
    });
    made
}

/// The reference answer of `query` on `fixture`, given the layers an engine
/// run of it made (unit L1): with none, [`reference_answer`] itself;
/// otherwise the fixture's rows and the rows of those layers, each statement
/// seeing the layers of its own and earlier top-level statements, a
/// statement that makes a layer taking its source's rows from its own.
pub(crate) fn reference_answer_layered(
    fixture: &str,
    query: &str,
    made: &MadeLayers,
) -> Result<ReferenceAnswer, NotSupported> {
    if made.is_empty() {
        return reference_answer(fixture, query);
    }
    let data = fixture_data(fixture)
        .with_layers(fixture, &made.all())
        .map_err(NotSupported)?;
    evaluate(&data, query, Some(made))
}

/// [`reference_answer`] on rows already loaded.
pub(crate) fn reference_answer_on(
    data: &FixtureData,
    query: &str,
) -> Result<ReferenceAnswer, NotSupported> {
    evaluate(data, query, None)
}

/// The evaluation of `query` over `data`, given the layers made when the
/// query makes any.
fn evaluate(
    data: &FixtureData,
    query: &str,
    made: Option<&MadeLayers>,
) -> Result<ReferenceAnswer, NotSupported> {
    let ast = crate::parser::parse(query)
        .map_err(|e| NotSupported(format!("the query does not parse: {e}")))?;
    let mut statements: Vec<Rc<Statement>> = Vec::new();
    let _ = crate::scope::visit::<_, ()>(ast.scope(), &mut |s| {
        statements.push(s);
        Ok(true)
    });
    if let Some(refused) = statements.iter().find_map(|s| s.refused()) {
        return Err(NotSupported(format!("the engine refuses it: {refused}")));
    }
    let statements: Vec<Rc<Statement>> = statements
        .into_iter()
        .filter(|s| !s.is_context_line())
        .collect();
    Evaluation::new(data, &statements, made)?.run()
}

/// WHETHER AN EMPTY CORE'S NOTE IS TRUE (unit A5c), for each pair of
/// neighbouring core statements written `own` (the receiver) and
/// `neighbour`: the query's core is cut at their line, and the side of each
/// is reduced by itself.  `literal`: the receiver's words match rows
/// (`D(own)`), the neighbour as the rest beyond it (away from the receiver)
/// narrows it has rows, and no row of `D(own)` relates along the line to
/// one of those (the reading `statement::compiled::emptiness_note` states).
/// `halves`: each side, reduced by itself, has rows at its end of the line,
/// and no pair across the line relates (the alternative reading: "them" is
/// the receiver's rows as its own side narrows them).  `found_nothing`: the
/// failed-`some` reading, no row of `D(own)` relates to the neighbour's
/// side and that side has rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoteTruth {
    pub(crate) literal: bool,
    pub(crate) halves: bool,
    pub(crate) found_nothing: bool,
}

/// [`NoteTruth`] of every pair of neighbouring core statements written
/// `own` and `neighbour` in `query` (several when two statements share a
/// text).  Not supported: what [`reference_answer`] does not answer, and a
/// label use.
pub(crate) fn note_truth(
    fixture: &str,
    query: &str,
    own: &str,
    neighbour: &str,
) -> Result<Vec<NoteTruth>, NotSupported> {
    let data = fixture_data(fixture);
    let ast = crate::parser::parse(query)
        .map_err(|e| NotSupported(format!("the query does not parse: {e}")))?;
    let mut statements: Vec<Rc<Statement>> = Vec::new();
    let _ = crate::scope::visit::<_, ()>(ast.scope(), &mut |s| {
        statements.push(s);
        Ok(true)
    });
    if let Some(refused) = statements.iter().find_map(|s| s.refused()) {
        return Err(NotSupported(format!("the engine refuses it: {refused}")));
    }
    let statements: Vec<Rc<Statement>> = statements
        .into_iter()
        .filter(|s| !s.is_context_line())
        .collect();
    let e = Evaluation::new(&data, &statements, None)?;
    if e.shapes
        .iter()
        .any(|s| s.branches.iter().any(|b| matches!(b, Branch::Label(_))))
    {
        return Err(NotSupported("a label use".to_string()));
    }
    let n = statements.len();
    let mut out = Vec::new();
    for root in (0..n).filter(|&i| e.parent[i].is_none()) {
        let tree = e.tree(root);
        let parts = e.parts(&tree)?;
        let part: HashMap<usize, Part> = tree.iter().copied().zip(parts).collect();
        let core: Vec<usize> = tree
            .iter()
            .copied()
            .filter(|s| part[s] == Part::Required)
            .collect();
        let candidates: HashMap<usize, Rows> = core
            .iter()
            .map(|&s| Ok((s, e.candidates(s, Part::Required, &HashMap::new())?)))
            .collect::<Result<_, NotSupported>>()?;
        let edges: Vec<(usize, usize)> = core
            .iter()
            .filter_map(|&c| e.parent[c].map(|p| (p, c)))
            .filter(|(p, _)| part.get(p) == Some(&Part::Required))
            .collect();
        for &(p, c) in &edges {
            for (s, nb) in [(p, c), (c, p)] {
                if e.text(s) != own || e.text(nb) != neighbour {
                    continue;
                }
                // Each side reduced by itself, the line between them cut.
                let side = |end: usize| -> Rows {
                    let mut reduced: HashMap<usize, Rows> =
                        core.iter().map(|&x| (x, candidates[&x].clone())).collect();
                    loop {
                        let mut changed = false;
                        for &(a, b) in edges.iter().filter(|&&edge| edge != (p, c)) {
                            let (ka, kb) = e.semi_join(&reduced[&a], &reduced[&b], b, false);
                            changed |= ka.len() != reduced[&a].len();
                            changed |= kb.len() != reduced[&b].len();
                            reduced.insert(a, ka);
                            reduced.insert(b, kb);
                        }
                        if !changed {
                            break;
                        }
                    }
                    reduced.remove(&end).unwrap_or_default()
                };
                let related = |x: &Rows, y: &Rows| -> bool {
                    // `x` the rows of `s`, `y` of `nb`.
                    let (parents, children) = if s == p { (x, y) } else { (y, x) };
                    !e.semi_join(parents, children, c, false).0.is_empty()
                };
                let own_rows = &candidates[&s];
                let near = side(nb);
                let mine = side(s);
                out.push(NoteTruth {
                    literal: !own_rows.is_empty() && !near.is_empty() && !related(own_rows, &near),
                    halves: !mine.is_empty() && !near.is_empty() && !related(&mine, &near),
                    found_nothing: !near.is_empty() && !related(own_rows, &near),
                });
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ the run

/// How a statement's candidates are found, besides its filters.
enum Branch {
    /// Every row (a statement that wrote no selector, or one whose selector
    /// adds nothing to the filters).
    All,
    Test(Test),
    Label(String),
    /// The rows of the layers the statement made (unit L1).
    Layer,
}

struct Shape {
    filters: Vec<Test>,
    branches: Vec<Branch>,
    labels: Vec<String>,
}

struct Evaluation<'a> {
    data: &'a FixtureData,
    statements: &'a [Rc<Statement>],
    /// Position of each statement's parent in `statements` (the engine's
    /// parent-child relation: a drawn statement has none).
    parent: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    shapes: Vec<Shape>,
    /// The layers the query made, when it made any (unit L1).
    layers: Option<Layers>,
}

/// The layers a query made, as each statement sees them (unit L1).
struct Layers {
    /// Every layer the query made: a row of one is ephemeral.
    made: HashSet<i64>,
    /// Per statement: the layers it made, its source's rows.
    own: Vec<HashSet<i64>>,
    /// Per statement: the layers it sees, those made by the statements of
    /// its own top-level statement and of the earlier ones.
    seen: Vec<HashSet<i64>>,
}

impl Layers {
    fn of(statements: &[Rc<Statement>], made: &MadeLayers) -> Result<Self, NotSupported> {
        let at: HashMap<*const Statement, usize> = statements
            .iter()
            .enumerate()
            .map(|(i, s)| (Rc::as_ptr(s), i))
            .collect();
        let span = |s: &Statement| {
            let span = s.command().query_statement_span();
            (span.start(), span.end())
        };
        let own: Vec<HashSet<i64>> = statements
            .iter()
            .map(|s| {
                made.0
                    .get(&span(s))
                    .map(|l| l.iter().copied().collect())
                    .unwrap_or_default()
            })
            .collect();
        for (written, layers) in &made.0 {
            let maker = statements
                .iter()
                .find(|s| span(s) == *written && s.command().has_layer_spec());
            if maker.is_none() && !layers.is_empty() {
                return Err(NotSupported(format!(
                    "layers made by a statement at {written:?} that makes none here"
                )));
            }
        }
        // The top-level statement each one is written in, by position: top-level
        // statements come in the order written, so positions order them.
        let top = statements
            .iter()
            .map(|s| {
                let mut top = s.clone();
                while let Some(p) = top.written_parent() {
                    top = p;
                }
                at.get(&Rc::as_ptr(&top)).copied().ok_or_else(|| {
                    NotSupported(format!(
                        "`{}` is written in a statement the evaluator does not see",
                        s.command().query_statement_span().as_str().trim()
                    ))
                })
            })
            .collect::<Result<Vec<usize>, _>>()?;
        let seen = (0..statements.len())
            .map(|s| {
                (0..statements.len())
                    .filter(|&t| top[t] <= top[s])
                    .flat_map(|t| own[t].iter().copied())
                    .collect()
            })
            .collect();
        Ok(Self {
            made: made.0.values().flatten().copied().collect(),
            own,
            seen,
        })
    }
}

/// A statement's rows: instance positions in `FixtureData::instances`.
type Rows = BTreeSet<usize>;

/// A label's value: symbol ids.
type Symbols = HashSet<i64>;

impl<'a> Evaluation<'a> {
    fn new(
        data: &'a FixtureData,
        statements: &'a [Rc<Statement>],
        made: Option<&MadeLayers>,
    ) -> Result<Self, NotSupported> {
        let at: HashMap<*const Statement, usize> = statements
            .iter()
            .enumerate()
            .map(|(i, s)| (Rc::as_ptr(s), i))
            .collect();
        let parent: Vec<Option<usize>> = statements
            .iter()
            .map(|s| {
                s.parent()
                    .and_then(|p| p.upgrade())
                    .and_then(|p| at.get(&Rc::as_ptr(&p)).copied())
            })
            .collect();
        let mut children = vec![Vec::new(); statements.len()];
        for (i, p) in parent.iter().enumerate() {
            if let Some(p) = p {
                children[*p].push(i);
            }
        }
        let shapes = statements
            .iter()
            .map(|s| shape(s, made.is_some()))
            .collect::<Result<Vec<_>, _>>()?;
        let layers = made.map(|m| Layers::of(statements, m)).transpose()?;
        Ok(Self {
            data,
            statements,
            parent,
            children,
            shapes,
            layers,
        })
    }

    /// Whether statement `s` sees a row of `layer`: every persistent row,
    /// and the rows of the layers its top-level statement sees (unit L1).
    fn sees(&self, s: usize, layer: i64) -> bool {
        self.layers.as_ref().map_or(true, |l| {
            !l.made.contains(&layer) || l.seen[s].contains(&layer)
        })
    }

    fn run(&self) -> Result<ReferenceAnswer, NotSupported> {
        let n = self.statements.len();
        let mut rows: Vec<Option<Rows>> = vec![None; n];
        let mut parts: Vec<Part> = vec![Part::Optional; n];
        // A label's value: the symbols its statements ended with, once their
        // top-level statement is done.
        let mut labelled: HashMap<String, Symbols> = HashMap::new();

        for root in (0..n).filter(|&i| self.parent[i].is_none()) {
            let tree = self.tree(root);
            let tree_parts = self.parts(&tree)?;
            for (&s, &part) in tree.iter().zip(&tree_parts) {
                parts[s] = part;
            }
            let candidates: HashMap<usize, Rows> = tree
                .iter()
                .map(|&s| Ok((s, self.candidates(s, parts[s], &labelled)?)))
                .collect::<Result<_, NotSupported>>()?;

            // The core: the full reduction, by semi-joins until nothing
            // changes.
            let core: Vec<usize> = tree
                .iter()
                .copied()
                .filter(|&s| parts[s] == Part::Required)
                .collect();
            if core.is_empty() {
                return Err(NotSupported(format!(
                    "`{}` starts from nothing",
                    self.text(root)
                )));
            }
            let mut reduced: HashMap<usize, Rows> =
                core.iter().map(|&s| (s, candidates[&s].clone())).collect();
            let core_edges: Vec<(usize, usize)> = core
                .iter()
                .filter_map(|&c| self.parent[c].map(|p| (p, c)))
                .filter(|(p, _)| parts[*p] == Part::Required)
                .collect();
            loop {
                let mut changed = false;
                for &(p, c) in &core_edges {
                    let (keep_p, keep_c) = self.semi_join(&reduced[&p], &reduced[&c], c, false);
                    changed |= keep_p.len() != reduced[&p].len();
                    changed |= keep_c.len() != reduced[&c].len();
                    reduced.insert(p, keep_p);
                    reduced.insert(c, keep_c);
                }
                if !changed {
                    break;
                }
            }
            for (s, r) in reduced {
                rows[s] = Some(r);
            }

            // The optional statements, from the core outward.  OPEN (A2): an
            // optional statement below an optional statement lists what the one
            // above it ended with relates to.
            let mut derived_from: HashMap<usize, usize> = HashMap::new();
            let mut frontier: Vec<usize> = core;
            while let Some(done) = frontier.pop() {
                let neighbours = self.children[done]
                    .iter()
                    .copied()
                    .chain(self.parent[done])
                    .filter(|&x| rows[x].is_none())
                    .collect::<Vec<_>>();
                for optional in neighbours {
                    let from = rows[done].as_ref().unwrap();
                    let nested = self.lists_one_level(optional);
                    let listed = if self.parent[optional] == Some(done) {
                        // An optional child: what the parent's rows relate to.
                        self.semi_join(from, &candidates[&optional], optional, nested)
                            .1
                    } else {
                        // An optional parent: what relates to the child's rows.
                        self.semi_join(&candidates[&optional], from, done, nested).0
                    };
                    rows[optional] = Some(listed);
                    derived_from.insert(optional, done);
                    frontier.push(optional);
                }
            }

            // What each statement keeps (point 7), from what it matched.
            let kept = self.project(&tree, &parts, &rows, &derived_from);
            for (s, k) in kept {
                rows[s] = Some(k);
            }

            for &s in &tree {
                for label in &self.shapes[s].labels {
                    labelled.entry(label.clone()).or_default().extend(
                        rows[s]
                            .as_ref()
                            .unwrap()
                            .iter()
                            .map(|&at| self.data.instances[at].symbol),
                    );
                }
            }
        }

        Ok(ReferenceAnswer {
            statements: (0..n)
                .map(|s| {
                    let instances: BTreeSet<i64> = rows[s]
                        .as_ref()
                        .unwrap()
                        .iter()
                        .map(|&at| self.data.instances[at].id)
                        .collect();
                    let symbols = rows[s]
                        .as_ref()
                        .unwrap()
                        .iter()
                        .map(|&at| self.data.instances[at].symbol)
                        .collect();
                    let span = self.statements[s].command().query_statement_span();
                    StatementAnswer {
                        span: (span.start(), span.end()),
                        text: span.as_str().to_string(),
                        part: parts[s],
                        drawn: self.statements[s].is_drawn(),
                        instances,
                        symbols,
                    }
                })
                .collect(),
        })
    }

    fn text(&self, s: usize) -> String {
        self.statements[s]
            .command()
            .query_statement_span()
            .as_str()
            .trim()
            .to_string()
    }

    /// The statements of the tree rooted at `root`, root first.
    fn tree(&self, root: usize) -> Vec<usize> {
        let mut out = vec![root];
        let mut at = 0;
        while at < out.len() {
            out.extend(self.children[out[at]].iter().copied());
            at += 1;
        }
        out
    }

    /// Decision 7 on a tree: a statement is in the core when it starts, or
    /// when two of the subtrees around it each hold one that starts.
    fn parts(&self, tree: &[usize]) -> Result<Vec<Part>, NotSupported> {
        let starts = |s: usize| self.statements[s].starts();
        // How many statements that start lie in the subtree under each one.
        let mut below: HashMap<usize, usize> = HashMap::new();
        for &s in tree.iter().rev() {
            let n =
                usize::from(starts(s)) + self.children[s].iter().map(|c| below[c]).sum::<usize>();
            below.insert(s, n);
        }
        let total = below[&tree[0]];
        Ok(tree
            .iter()
            .map(|&s| {
                if starts(s) {
                    return Part::Required;
                }
                let mut sides = self.children[s].iter().filter(|c| below[c] > 0).count();
                if total > below[&s] {
                    sides += 1; // the side through the parent
                }
                if sides >= 2 {
                    Part::Required
                } else {
                    Part::Optional
                }
            })
            .collect())
    }

    /// `D(s)`: the visible instances that pass the statement's tests.  A
    /// label use admits every visible row of its label's symbols.
    fn candidates(
        &self,
        s: usize,
        part: Part,
        labelled: &HashMap<String, Symbols>,
    ) -> Result<Rows, NotSupported> {
        let statement = &self.statements[s];
        let shape = &self.shapes[s];
        let leaves_folded_out = !statement.names_a_start()
            && match (part, statement.traversal_mode()) {
                (Part::Optional, TraversalMode::Unfolded) => true,
                (Part::Optional, _) => false,
                (Part::Required, TraversalMode::Unnest) => false,
                (Part::Required, _) => true,
            };
        let mut label_symbols: Vec<&Symbols> = Vec::new();
        for branch in &shape.branches {
            if let Branch::Label(label) = branch {
                label_symbols.push(labelled.get(label).ok_or_else(|| {
                    NotSupported(format!(
                        "`#{label}` is not defined by an earlier top-level statement"
                    ))
                })?);
            }
        }
        let data = self.data;
        Ok((0..data.instances.len())
            .filter(|&at| {
                let x = &data.instances[at];
                if !self.sees(s, x.layer) {
                    return false;
                }
                if leaves_folded_out && data.symbol_of(x).folded {
                    return false;
                }
                if !shape.filters.iter().all(|t| t.holds(data, x)) {
                    return false;
                }
                let mut labels = label_symbols.iter();
                shape.branches.iter().any(|b| match b {
                    Branch::All => true,
                    Branch::Test(t) => t.holds(data, x),
                    Branch::Label(_) => labels.next().unwrap().contains(&x.symbol),
                    Branch::Layer => self
                        .layers
                        .as_ref()
                        .is_some_and(|l| l.own[s].contains(&x.layer)),
                })
            })
            .collect())
    }

    /// Whether an optional statement says `nested`: its line is then one
    /// structural level (`containment.md` §4).
    fn lists_one_level(&self, optional: usize) -> bool {
        !self.statements[optional].names_a_start()
            && self.statements[optional].traversal_mode() == TraversalMode::Nested
    }

    /// The rows of `parents` related to some row of `children`, and the
    /// rows of `children` related to some row of `parents`, by the edge of
    /// statement `child` (the child of the two).  A parent row is related
    /// by its thing, a child row by its symbol.
    fn semi_join(
        &self,
        parents: &Rows,
        children: &Rows,
        child: usize,
        nested: bool,
    ) -> (Rows, Rows) {
        let edge: Edge = self.statements[child].edge_expr().row_test();
        let data = self.data;
        let mut related_of: HashMap<(i64, i64), HashSet<i64>> = HashMap::new();
        let mut keep_parents = Rows::new();
        let mut keep_children = Rows::new();
        for &p in parents {
            let pi = &data.instances[p];
            let symbols = related_of
                .entry(pi.thing())
                .or_insert_with(|| self.related_symbols(pi, &edge, child, nested));
            for &c in children {
                if symbols.contains(&data.instances[c].symbol) {
                    keep_parents.insert(p);
                    keep_children.insert(c);
                }
            }
        }
        (keep_parents, keep_children)
    }

    /// The symbols the thing of row `p` relates to by the edge of statement
    /// `child`: those some place of the thing holds a visible instance of,
    /// when the word admits containment, and those a reference the word
    /// admits names from some place of the thing.
    fn related_symbols(&self, p: &Inst, edge: &Edge, child: usize, nested: bool) -> HashSet<i64> {
        let mut out = HashSet::new();
        for place in self.places(p.thing(), child) {
            out.extend(self.place_symbols(place, edge, child, nested));
        }
        out
    }

    /// Every place of `thing` the parent of statement `child` sees.
    fn places(&self, thing: (i64, i64), child: usize) -> impl Iterator<Item = &Inst> + '_ {
        let seen_by_parent =
            move |x: &Inst| self.parent[child].map_or(true, |s| self.sees(s, x.layer));
        self.data
            .instances
            .iter()
            .filter(move |x| x.thing() == thing && seen_by_parent(x))
    }

    /// The symbols ONE place relates to by the edge of statement `child`:
    /// those it holds a visible instance of, when the word admits
    /// containment, and those a reference the word admits names from it.
    fn place_symbols(&self, place: &Inst, edge: &Edge, child: usize, nested: bool) -> HashSet<i64> {
        let data = self.data;
        let mut out = HashSet::new();
        if edge.has() {
            out.extend(
                data.instances
                    .iter()
                    .filter(|x| self.sees(child, x.layer) && contains(place, x, nested))
                    .map(|x| x.symbol),
            );
        }
        if let Some(test) = edge.refs() {
            out.extend(referenced(data, place, test, nested, |r| {
                self.sees(child, r.layer)
            }));
        }
        out
    }

    /// WHAT EACH STATEMENT OF A TREE KEEPS (point 7), from the rows it
    /// matched (`rows`, every statement of the tree evaluated): see the
    /// module doc.  `derived_from`: each optional statement, with the
    /// neighbour it was derived from.  The rows of every statement are
    /// projected from the matched rows of its neighbours, so the order does
    /// not matter.
    fn project(
        &self,
        tree: &[usize],
        parts: &[Part],
        rows: &[Option<Rows>],
        derived_from: &HashMap<usize, usize>,
    ) -> HashMap<usize, Rows> {
        let data = self.data;
        let core = |s: usize| parts[s] == Part::Required;
        // Whether the line between `p` and its child `c` narrows `p` (both
        // in the core, or `p` derived through it), and its `nested`.
        let narrows_parent = |p: usize, c: usize| -> Option<bool> {
            if core(p) && core(c) {
                Some(false)
            } else if derived_from.get(&p) == Some(&c) {
                Some(self.lists_one_level(p))
            } else {
                None
            }
        };
        // Whether it narrows the child `c` (both in the core, or `c` derived
        // from it), and its `nested`.
        let narrows_child = |p: usize, c: usize| -> Option<bool> {
            if core(p) && core(c) {
                Some(false)
            } else if derived_from.get(&c) == Some(&p) {
                Some(self.lists_one_level(c))
            } else {
                None
            }
        };
        let matched = |s: usize| rows[s].as_ref().expect("every statement of the tree");
        let mut out = HashMap::new();
        for &s in tree {
            let lines: Vec<(usize, bool)> = self.children[s]
                .iter()
                .filter_map(|&c| narrows_parent(s, c).map(|nested| (c, nested)))
                .collect();
            let kept: Rows = if !lines.is_empty() {
                // A row kept by a line: its own interval relates to a symbol
                // the child ended with.
                lines
                    .iter()
                    .flat_map(|&(c, nested)| {
                        let edge = self.statements[c].edge_expr().row_test();
                        let symbols: HashSet<i64> = matched(c)
                            .iter()
                            .map(|&at| data.instances[at].symbol)
                            .collect();
                        matched(s)
                            .iter()
                            .copied()
                            .filter(|&at| {
                                !self
                                    .place_symbols(&data.instances[at], &edge, c, nested)
                                    .is_disjoint(&symbols)
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect()
            } else if !self.children[s].is_empty() {
                matched(s).clone()
            } else if let Some(nested) = self.parent[s].and_then(|p| narrows_child(p, s)) {
                // A row kept by the line to the parent: a reference from a
                // place of a kept parent thing names its symbol, or a place
                // of a kept parent thing holds it.
                let p = self.parent[s].unwrap();
                let edge = self.statements[s].edge_expr().row_test();
                let things: BTreeSet<(i64, i64)> = matched(p)
                    .iter()
                    .map(|&at| data.instances[at].thing())
                    .collect();
                let places: Vec<&Inst> = things.iter().flat_map(|&t| self.places(t, s)).collect();
                let referred: HashSet<i64> = match edge.refs() {
                    Some(test) => places
                        .iter()
                        .flat_map(|place| {
                            referenced(data, place, test, nested, |r| self.sees(s, r.layer))
                        })
                        .collect(),
                    None => HashSet::new(),
                };
                let witness: Rows = matched(s)
                    .iter()
                    .copied()
                    .filter(|&at| {
                        let x = &data.instances[at];
                        referred.contains(&x.symbol)
                            || (edge.has() && places.iter().any(|place| contains(place, x, nested)))
                    })
                    .collect();
                // A symbol the line reached through an instance
                // that is not one of the statement's rows (a layer's rows, an
                // instance named by id) keeps all its rows, so that the
                // symbols the statement ends with stay those it matched.
                let witnessed: HashSet<i64> = witness
                    .iter()
                    .map(|&at| data.instances[at].symbol)
                    .collect();
                matched(s)
                    .iter()
                    .copied()
                    .filter(|&at| {
                        witness.contains(&at) || !witnessed.contains(&data.instances[at].symbol)
                    })
                    .collect()
            } else {
                matched(s).clone()
            };
            out.insert(s, kept);
        }
        out
    }
}

/// What a statement's words say it selects, read once.  `layered`: the
/// layers the query made are known, so a source that makes one is read from
/// them ([`Branch::Layer`]).
fn shape(statement: &Statement, layered: bool) -> Result<Shape, NotSupported> {
    let command = statement.command();
    let text = command.query_statement_span().as_str().trim().to_string();
    let limits = command.limits();
    if limits.symbols.is_some() || limits.listing.is_some() {
        return Err(NotSupported(format!(
            "`{text}`: `limits( … )` cuts what is drawn"
        )));
    }
    if command.has_layer_spec() && !layered {
        return Err(NotSupported(format!("`{text}`: a layer")));
    }
    if matches!(statement.kind(), ChildKind::Drawn(_)) && statement.parent().is_some() {
        unreachable!("a drawn statement has no parent in the engine's relation");
    }
    let filters = statement
        .predicate()
        .filter_parts()
        .iter()
        .map(Test::of)
        .collect::<Result<Vec<_>, _>>()?;
    let mut branches = Vec::new();
    for selector in command.selectors() {
        if layered && selector.has_layer_spec() {
            branches.push(Branch::Layer);
            continue;
        }
        branches.push(match selector.own_predicate() {
            OwnPredicate::Filter(Some(f)) => Branch::Test(Test::of(&f)?),
            OwnPredicate::Filter(None) => Branch::All,
            OwnPredicate::Opaque => {
                let debug = format!("{selector:?}");
                let kind = debug
                    .split([' ', '{', '('])
                    .next()
                    .unwrap_or("")
                    .to_string();
                match (kind.as_str(), selector.get_label()) {
                    ("UnitVerb", _) => Branch::All,
                    ("UserVerb", Some(label)) => Branch::Label(label),
                    _ => return Err(NotSupported(format!("`{text}`: the source {kind}"))),
                }
            }
        });
    }
    if branches.is_empty() {
        return Err(NotSupported(format!("`{text}`: no selector")));
    }
    Ok(Shape {
        filters,
        branches,
        labels: command.get_labels(),
    })
}

/// Whether `c` lies in `p`'s depth-first interval (one level below it when
/// `nested`).
fn contains(p: &Inst, c: &Inst, nested: bool) -> bool {
    p.object == c.object
        && p.enter < c.enter
        && c.enter < p.exit
        && (!nested || c.level == p.level + 1)
}

/// The symbols the reference rows that belong to `p`, are `seen` and pass
/// `test` name (only those one level below `p` when `nested`).
fn referenced(
    data: &FixtureData,
    p: &Inst,
    test: RefTest,
    nested: bool,
    seen: impl Fn(&Ref) -> bool,
) -> HashSet<i64> {
    let Some(refs) = data.refs_in_object.get(&p.object) else {
        return HashSet::new();
    };
    refs.iter()
        .filter(|r| seen(r))
        .filter(|r| p.enter < r.enter && r.enter < p.exit)
        .filter(|r| r.relation == 0 || r.level == p.level + 1)
        .filter(|r| !nested || r.level == p.level + 1)
        .filter(|r| admits(test, r.roles, r.relation))
        .map(|r| r.to_symbol)
        .collect()
}

/// Whether a reference row passes a relationship word's test: a relation
/// row when its relation is asked for; an ordinary one when every ordinary
/// reference is, or it states an asked role, or it states none and that is
/// asked.
fn admits(test: RefTest, roles: i16, relation: i16) -> bool {
    match Relation::from_stored(relation) {
        Some(relation) => test.relations().contains(relation),
        None => {
            test.any_ordinary()
                || roles & test.roles().bits() != 0
                || (test.unstated() && roles & Roles::ALL.bits() == 0)
        }
    }
}
