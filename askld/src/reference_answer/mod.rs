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
//!    `or` of its selectors' own tests ([`test_of`]).  A LABEL USE IS A
//!    STATEMENT LIKE ANY OTHER (`DECISIONS.md` §4h, "A label use stands for
//!    instances; `symbol` widens it"; [`Label`]).  A label holds what its
//!    statements stood for and ended with: the instances they kept, where
//!    the thing of a kept row (point 2) is whole: a container with all its
//!    places, and, for a statement that says `symbol`, every instance of its
//!    symbol.  An unmarked use's candidates are the visible rows of those
//!    things; a use that says `symbol` stands for their symbols, and its
//!    candidates are every visible row of them.  Either way they pass the
//!    use's own tests, as a name's rows do, and from there it is a statement
//!    like any other (its braces hold of one of what it stands for, point 2;
//!    what it keeps, point 7).  A statement that names
//!    nothing leaves folded symbols out unless it says `unnest` (on a
//!    listing: unless it says `nested` or `unnest`), as `DECISIONS.md` §4b
//!    and `containment.md` §4 have it.
//! 2. **What a statement stands for** (`DECISIONS.md` §4h, law M): a
//!    statement stands for instances, or, when it says `symbol`, for
//!    symbols (a symbol is the union of its instances); its braces must hold
//!    of one of what it stands for.  So the conditions in its braces hold of
//!    one THING, and the thing of a row in statement `s`
//!    ([`Evaluation::thing_in`]) is
//!    - its symbol, when `s` says `symbol`: every visible instance of the
//!      symbol is a place of it, and each line of the braces may be met by
//!      a different one;
//!    - its symbol, when the row is a container row (instance type
//!      `Containment`, or `Sentinel`: a directory's own row, as the C
//!      indexer writes one): a container is one thing by nature, in all its
//!      rows, and `symbol` on it changes nothing ([`Inst::thing`]);
//!    - the row itself otherwise: an unmarked statement judges each
//!      instance alone, so a declaration and a definition are two things.
//! 3. **The edge between a statement and its parent** is decided by the
//!    child's relationship word (decision 26), as the parser resolved it
//!    (`Statement::edge_expr`): a disjunction of containment and a test on
//!    a reference row.  Every line starts from a parent THING (from any of
//!    its places).  A containment row reaches the HELD INSTANCE; a reference
//!    row reaches the NAMED SYMBOL, so every instance of it (a reference
//!    names no instance).  Parent row `p` and child row `c` are related when
//!    - the word admits containment and some place of `p`'s thing holds, in
//!      its depth-first interval in the same object, a visible instance of
//!      `c`'s thing (in the child's sense, point 2): `c` itself when the
//!      child stands for instances, any instance of `c`'s symbol when it
//!      says `symbol`, any place of `c`'s container; or
//!    - some reference row in the interval of a place of `p`'s thing passes
//!      the word's test and names `c`'s symbol.  A reference belongs to
//!      every declaration around it; a relation row (`declares`, `holds`)
//!      only to the one it sits directly in
//!      (`index::db_diesel::attribution`).
//!
//!    So a row matches when its thing meets every line in its statement's
//!    braces and it meets the line to its parent.  Which rows of a matching
//!    thing the statement KEEPS is point 7.
//!
//!    **Words joined with `and` / `not` are true of the PAIR**
//!    (`DECISIONS.md` "The pair test", §4j working choice 3; [`pair`]): one
//!    parent thing, over its places that start the line (point 8), and one
//!    target symbol, judged over ALL the lines between them (a place holds
//!    an instance of the symbol: `has`; a reference row from a place names
//!    it: what the row states), by the expression as written
//!    (`EdgeAst::eval`) in three values: a role no line states is unknown
//!    where some reference of the pair states no role.  A true pair shows
//!    the target's rows as a line of its positive words shows them today (a
//!    reference word every row of the symbol, `has` the held instances; `has`
//!    beside a reference word in one conjunction, the held instances, the
//!    rows both show).  An unknown pair counts by the sign law below.  Words
//!    joined with `or` are a row test and read as above; the two agree on
//!    them.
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
//! 7. **What a statement keeps** (`DECISIONS.md` §4g, 2026-12-11, restated
//!    for law M in §4h: a statement keeps the rows that witness its lines).
//!    Points 1 to 6 decide what matches; then each statement's rows are
//!    projected, once its top-level statement is evaluated
//!    ([`Evaluation::project`]).  A line NARROWS its parent when both ends
//!    are in the core or the parent is an optional statement derived
//!    through it; it narrows its child when both ends are in the core or the
//!    child is an optional statement derived from it.
//!    - A statement with a child line that narrows it keeps the rows whose
//!      OWN interval relates, by that line, to what the child ended with (a
//!      held instance of a thing the child ended with, a reference to a
//!      symbol it ended with; the union over those lines): a no-op for a
//!      row that is its own thing; of a container, or of a statement that
//!      says `symbol`, the instances that witness a line.
//!    - A statement with children and no such line keeps all its rows.
//!    - A statement without children, reached by a line that narrows it,
//!      keeps the rows whose symbol a reference the line admits, from a place
//!      of a kept parent thing, names, and the rows a place of a kept parent
//!      thing holds; reached by nothing that narrows it, all its rows.
//!      A symbol of it none of whose rows is so kept (the line
//!      held another instance of it: the statement's rows are a layer's, or
//!      named by id) keeps all its rows: the symbols it ends with are those
//!      it matched.  (An unmarked statement reached by `has` matched only
//!      held instances, so it keeps them all.)
//!
//!    Lines are still followed from things (points 3 and 6): a place of a
//!    thing that is not kept still relates its thing.
//! 8. **A line selects its parent only when what the parent stands for has
//!    a body: unmarked, the instance at the line's parent end; under
//!    `symbol`, the symbol, and a symbol has a body when one of its
//!    instances in the layers the request sees has one.  Then, under
//!    `symbol`, the lines of all its instances count** (`DECISIONS.md` §4j,
//!    "Under `symbol` the symbol is asked as a whole"; [`Way::starts_at`]).
//!    An instance has a body when the index records a content range for it,
//!    and an empty range is a body.  A line
//!    SELECTS its parent when it is the reason the parent statement's row is
//!    kept: the line of a required child (both ends in the core, points 4
//!    and 5), and the line through which an optional statement is derived
//!    from its child (point 6: both statements above the name in `{ {
//!    "kfree" } }`).  So a place without a body (a declaration, a comment, a
//!    file nothing read, an ephemeral row) of an unmarked statement starts
//!    no such line: it neither relates its thing (point 3) nor witnesses
//!    the line (point 7).  Under `symbol` every place of a symbol with a
//!    body starts it, a declaration included (a comment owns no line, so it
//!    adds none), and no place of a symbol without one: a symbol only
//!    declared everywhere is not asked, marked or not.  Untouched: a child
//!    LISTED from its parent (an
//!    optional child, point 6), and the far end of every line.  A container
//!    is asked through its rows like anything else: a place always has a
//!    body, a sentinel an empty one, a file's own row one when the file was
//!    read.
//! 9. **A statement written with `no` keeps its parent's things from which
//!    no line runs to what it ended with** (`DECISIONS.md` §4j, working
//!    choices 5 to 7).  The `no` child and its subtree are a tree of their
//!    own, resolved first and by themselves (points 1 to 8: the `no`
//!    statement starts it, the required statements inside it are reduced
//!    as usual); they start nothing for the parent.  Then the antijoin from
//!    the parent: of the parent's candidates, a row is kept when it is a
//!    place that STARTS a line selecting its parent (point 8: unmarked, an
//!    instance with a body; under `symbol`, any instance of a symbol with a
//!    body) and no place of its thing that starts one reaches, by the `no`
//!    child's relationship word, a thing or a symbol the child ended with
//!    (point 3).  A place that does not start a line is not asked, so it is
//!    not kept: an instance without a body is never kept through `no`, nor,
//!    under `symbol`, a symbol without one.  The antijoin narrows the
//!    parent's candidates before its own tree is reduced, so optional
//!    siblings are listed after it, from the survivors.
//!
//!    **UNKNOWN INSIDE `no` IS NEVER A YES** (`DECISIONS.md` §4j,
//!    2026-12-24): a parent is kept only on what is known.  What a line
//!    selecting its parent cannot ask of a row is UNKNOWN when the row's
//!    symbol has no body anywhere the request sees (no instance of it could
//!    be asked: point 8's question under `symbol`); a row without a body
//!    whose symbol has one elsewhere is simply not asked, and its symbol is
//!    judged through the instances that have one.  A statement lies under
//!    an odd or an even number of `no` (the `no` statement itself counted);
//!    an unknown row counts as PRESENT under an odd number and as absent
//!    under an even one ([`Evaluation::unknown_present`]).  So the rows of a
//!    `no` subtree are the two bounds of what its statements hold: under an
//!    odd number, the rows that possibly match; under an even number, those
//!    that surely do; each `no` tests its parent against the other bound of
//!    its child.  One law, for every line: a required child's (the
//!    reduction, point 5), a `no` child's (the antijoin) and the line a row
//!    witnesses (point 7).  `"a" { no func { "x" } }` does not keep an `a`
//!    that calls a function declared and defined nowhere, and keeps one whose
//!    callee has a prototype and a definition that does not relate to x;
//!    `"a" { no "b" { no "c" } }` does not keep an `a` whose `b` is defined
//!    nowhere.  A `no` statement without braces asks nothing of its rows,
//!    and is untouched.  What `no` tested is
//!    not drawn and adds no rows: the statements of a `no` subtree end with
//!    nothing in the answer.  Sides taken here for the choices whose
//!    notices are a later unit's (NO3), as those choices state them: a line
//!    that states no role counts under a `no` child whose word asks roles
//!    (choice 4: whether it is a call is unknown, so the parent is not
//!    kept; the same law as above, for a line rather than a row: such a
//!    line counts where its being there keeps nothing, a `no` line under
//!    an even number of `no` or a required line under an odd number, and
//!    not where it would keep the parent, [`Evaluation::line_edge`]); hidden things are left out of the `no` child's rows by its
//!    hidden set, as in every statement (decision 19, choice 6); a `no`
//!    child that names nothing leaves folded symbols out unless it says
//!    `unnest`, and one that names something is not touched by a mode
//!    (choice 11), by point 1; a container is asked through its places,
//!    which always have a body, so one that holds a file nothing read is
//!    kept when no line runs from it (choice 13).
//!
//! 10. **A set expression is the head of its statement** (`DECISIONS.md`
//!    "The set steps", 2026-12-24; [`set_steps`]).  `union`, `minus` and
//!    `intersect` work on rows and never test a parent: the expression's
//!    value is the statement's candidates `D(s)` (point 1), and the
//!    statement's other words (`where`, a relationship word, `some`, `no`,
//!    `forced`) and its braces act on it, as on any statement's.  An
//!    operand's rows are the visible rows of its source (a label use the
//!    instances its label holds; `all`, every row, which the statement's
//!    line narrows in braces to what the parent relates to, so `{ all
//!    minus #x }` lists), filtered by the tests of its own parentheses.
//!    `A union B` is the rows of either; `A minus B` the rows of A whose
//!    symbol is not among B's symbols, with `instances(B)` the rows of A
//!    that are not rows of B; `A intersect B` the rows of A and of B whose
//!    symbol is among the other's symbols, with `instances(B)` the rows in
//!    both.  A chain of one word is read left to right.  `symbol` on the
//!    statement widens the value to every visible instance of its symbols.
//!    The statement is required exactly when the expression holds a start
//!    (`minus` by its left side, `union` by every operand, `intersect` by
//!    either; `all` in braces holds none), by point 4 through
//!    `Statement::names_a_start`.
//!
//!    **The sign law** ([`set_steps::bound`]) is point 9's law of what is
//!    unknown, stated for values: count the `no` words above a value and
//!    the times it stands on the right side of `minus` (and, for a role
//!    inside a relationship expression, the `not` words above it: point 3's
//!    pair test, where `not` swaps what is sure and what is possible, and
//!    an unknown pair counts exactly where an unstated line counts, a `no`
//!    line under an even number of `no` or a required line under an odd
//!    one: [`Evaluation::line_test`]); at an even sign a
//!    value is used as true and must be a lower bound, at an odd sign its
//!    absences are used as false and it must be an upper bound.  A cut
//!    value is a lower bound: at an even sign it is used as it is (a cut
//!    left side of `minus`, an operand of `union` or `intersect`); at an odd
//!    sign (a cut right side of `minus`, a cut source under one `no`, unit
//!    NO5) absence from it is unknown, and every row whose decision rests
//!    on that absence is ASKED (unit ST2): would the value's own statement
//!    have found this row (by its symbol; under `instances( )`, the row
//!    itself)?  That is the membership test of the label as a value, its
//!    defining statement read from the rows asked about, and its answer is
//!    the uncut value's: a row it finds is in the value, a row it does not
//!    find is not (also where the statement did not ask it, or a role is
//!    unstated, as a whole label would not hold it), so under a cap a row
//!    IN HAND is removed or kept as the truth says and a row not in hand
//!    stays absent.  A row the test cannot decide within its budget, or a
//!    value with no such test (a cut layer), is undecided, not kept.  The
//!    oracle's operands are whole, so its bound is the value: whole where
//!    the engine decided every row it holds (a whole left side of `minus`
//!    with a cut right side; a cut label under `no`), within it where the
//!    engine's answer is a lower bound; the agreement test holds the engine
//!    to both.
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
//! (`Command::place`, carried in every node's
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
//! and a query the engine refuses when it parses it.  `and` / `not` on
//! relationship words are answered (point 3), also where the engine refuses
//! them when the query runs (units PA2 and TT1); `or` across a type and a
//! relationship word never reaches it.  `minus` and
//! `intersect` are answered (point 10); a set step other than `union` over a
//! layer's rows is not (the rows of one statement's layers are not told
//! apart by operand, and the engine runs one only beside other sources).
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
//! - OPEN (M1): `symbol` on a statement whose own words pick instances (a
//!   layer's rows, instances named by id) is not decided (the symbols of
//!   those instances with every visible instance of them, or those
//!   instances judged as one): such a query is not answered.

mod data;
mod pair;
mod set_steps;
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
mod body_rule;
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
mod no;
#[cfg(test)]
mod pair_cases;
#[cfg(test)]
mod set_cases;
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
    /// (`Command::place`).
    pub(crate) span: (usize, usize),
    /// Where a message about it stands (`Command::place`).
    pub(crate) place: (usize, usize),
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
/// (`Command::place`): every shard (root, layer, selection)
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
            let span = s.command().place();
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
                            let (ka, kb) = e.semi_join(
                                &reduced[&a],
                                &reduced[&b],
                                b,
                                false,
                                Way::SelectsParent,
                            );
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
                    !e.semi_join(parents, children, c, false, Way::SelectsParent)
                        .0
                        .is_empty()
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
    /// Where each branch's selector is written (its span's start): a set
    /// expression names its operands so ([`crate::verb::SetExpression`]).
    branch_at: Vec<usize>,
    labels: Vec<String>,
}

struct Evaluation<'a> {
    data: &'a FixtureData,
    statements: &'a [Rc<Statement>],
    /// Position of each statement's parent in `statements` (the engine's
    /// parent-child relation: a drawn statement has none).
    parent: Vec<Option<usize>>,
    /// Each statement's children, its `no` children left out: those are
    /// components of their own (point 9), in `negated`.
    children: Vec<Vec<usize>>,
    /// Each statement's `no` children (point 9).
    negated: Vec<Vec<usize>>,
    /// Per statement: it is a `no` child or lies in one's subtree, so
    /// nothing it finds is drawn (point 9).
    under_no: Vec<bool>,
    /// Per statement: it lies under an ODD number of `no` statements (itself
    /// included), so what its braces could not ask counts as present
    /// ([`Evaluation::unknown_present`], point 9).
    odd: Vec<bool>,
    shapes: Vec<Shape>,
    /// Per statement: it says `symbol` (`DECISIONS.md` §4h), and stands for
    /// symbols, not instances ([`Evaluation::thing_in`]).
    marked: Vec<bool>,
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
            let span = s.command().place();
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
                        s.command().name()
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

/// WHAT A LABEL HOLDS (point 1): the things its statements ended with, in
/// each statement's sense ([`Evaluation::thing_in`]).
#[derive(Debug, Default)]
struct Label {
    /// The things of the rows kept by its statements that stand for
    /// instances: a row alone, or a container ([`Inst::thing`]).
    things: HashSet<(i64, i64)>,
    /// The symbols of the rows kept by its statements that say `symbol`:
    /// every instance of them is held.
    whole: HashSet<i64>,
    /// The symbols of every row it holds: what a use that says `symbol`
    /// stands for.
    symbols: HashSet<i64>,
}

impl Label {
    /// Whether row `x` is one of what the label holds, for a use that says
    /// `symbol` (`marked`: of one of its symbols) or not (an instance it
    /// holds).
    fn holds(&self, x: &Inst, marked: bool) -> bool {
        if marked {
            self.symbols.contains(&x.symbol)
        } else {
            self.whole.contains(&x.symbol) || self.things.contains(&x.thing())
        }
    }
}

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
        let mut negated = vec![Vec::new(); statements.len()];
        for (i, p) in parent.iter().enumerate() {
            if let Some(p) = p {
                if matches!(statements[i].kind(), ChildKind::No) {
                    negated[*p].push(i);
                } else {
                    children[*p].push(i);
                }
            }
        }
        // Statements come in pre-order: a parent before its children.
        let mut under_no = vec![false; statements.len()];
        let mut odd = vec![false; statements.len()];
        for i in 0..statements.len() {
            let no = matches!(statements[i].kind(), ChildKind::No);
            under_no[i] = no || parent[i].is_some_and(|p| under_no[p]);
            odd[i] = no != parent[i].is_some_and(|p| odd[p]);
        }
        let shapes = statements
            .iter()
            .map(|s| shape(s, made.is_some()))
            .collect::<Result<Vec<_>, _>>()?;
        let layers = made.map(|m| Layers::of(statements, m)).transpose()?;
        let marked = statements.iter().map(|s| s.stands_for_symbols()).collect();
        Ok(Self {
            data,
            statements,
            parent,
            children,
            negated,
            under_no,
            odd,
            shapes,
            marked,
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
        // A label's value: what its statements ended with, once their
        // top-level statement is done.
        let mut labelled: HashMap<String, Label> = HashMap::new();

        for root in (0..n).filter(|&i| self.parent[i].is_none()) {
            let tree = self.tree(root);
            self.evaluate_tree(&tree, &mut parts, &mut rows, &labelled)?;

            for &s in &tree {
                for label in &self.shapes[s].labels {
                    let held = labelled.entry(label.clone()).or_default();
                    for &at in rows[s].as_ref().unwrap() {
                        let x = &self.data.instances[at];
                        held.symbols.insert(x.symbol);
                        if self.marked[s] {
                            held.whole.insert(x.symbol);
                        } else {
                            held.things.insert(x.thing());
                        }
                    }
                }
            }
        }

        // What `no` tested is not drawn and adds no rows (point 9).
        for s in (0..n).filter(|&s| self.under_no[s]) {
            rows[s] = Some(Rows::new());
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
                    let command = self.statements[s].command();
                    let span = command.place();
                    let place = command.place();
                    StatementAnswer {
                        span: (span.start(), span.end()),
                        place: (place.start(), place.end()),
                        text: span.as_str().to_string(),
                        part: parts[s],
                        drawn: self.statements[s].is_drawn() && !self.under_no[s],
                        instances,
                        symbols,
                    }
                })
                .collect(),
        })
    }

    /// Points 1 to 7 on one tree (`tree`, root first: a top-level
    /// statement, or a `no` child, point 9), its `no` children resolved
    /// first: each statement's kept rows go into `rows`, its part into
    /// `parts`.
    fn evaluate_tree(
        &self,
        tree: &[usize],
        parts: &mut [Part],
        rows: &mut [Option<Rows>],
        labelled: &HashMap<String, Label>,
    ) -> Result<(), NotSupported> {
        let root = tree[0];
        let tree_parts = self.parts(tree)?;
        for (&s, &part) in tree.iter().zip(&tree_parts) {
            parts[s] = part;
        }
        // Point 9: every `no` child of the tree is resolved by itself first,
        // and tests its parent's candidates.
        for &s in tree {
            for &no in &self.negated[s] {
                let subtree = self.tree(no);
                self.evaluate_tree(&subtree, parts, rows, labelled)?;
            }
        }
        let candidates: HashMap<usize, Rows> = tree
            .iter()
            .map(|&s| {
                let rows: &[Option<Rows>] = rows;
                let candidates = self.candidates(s, parts[s], labelled)?;
                Ok((s, self.antijoin(s, candidates, rows)))
            })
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
        // The root's line to a parent outside the tree (a `no` child's) is
        // no edge of its core.
        let core_edges: Vec<(usize, usize)> = core
            .iter()
            .filter(|&&c| c != root)
            .filter_map(|&c| self.parent[c].map(|p| (p, c)))
            .filter(|(p, _)| parts[*p] == Part::Required)
            .collect();
        loop {
            let mut changed = false;
            for &(p, c) in &core_edges {
                let (keep_p, keep_c) =
                    self.semi_join(&reduced[&p], &reduced[&c], c, false, Way::SelectsParent);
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
        let in_tree: HashSet<usize> = tree.iter().copied().collect();
        let mut derived_from: HashMap<usize, usize> = HashMap::new();
        let mut frontier: Vec<usize> = core;
        while let Some(done) = frontier.pop() {
            let neighbours = self.children[done]
                .iter()
                .copied()
                .chain(self.parent[done])
                .filter(|x| in_tree.contains(x))
                .filter(|&x| rows[x].is_none())
                .collect::<Vec<_>>();
            for optional in neighbours {
                let from = rows[done].as_ref().unwrap();
                let nested = self.lists_one_level(optional);
                let listed = if self.parent[optional] == Some(done) {
                    // An optional child: what the parent's rows relate to.
                    // The parent is there already: the line lists.
                    self.semi_join(
                        from,
                        &candidates[&optional],
                        optional,
                        nested,
                        Way::ListsChild,
                    )
                    .1
                } else {
                    // An optional parent: what relates to the child's rows.
                    // The line selects it.
                    self.semi_join(
                        &candidates[&optional],
                        from,
                        done,
                        nested,
                        Way::SelectsParent,
                    )
                    .0
                };
                rows[optional] = Some(listed);
                derived_from.insert(optional, done);
                frontier.push(optional);
            }
        }

        // What each statement keeps (point 7), from what it matched.
        let kept = self.project(tree, parts, rows, &derived_from);
        for (s, k) in kept {
            rows[s] = Some(k);
        }
        Ok(())
    }

    /// POINT 9, THE ANTIJOIN: of `candidates`, the rows of statement `s`
    /// that every `no` child of `s` keeps, given what each child ended with
    /// (in `rows`, resolved first).  A row is kept when it is a place that
    /// starts a line selecting its parent (point 8) and no place of its thing
    /// that starts one reaches, by the child's relationship word, a thing or
    /// a symbol the child ended with.
    fn antijoin(&self, s: usize, candidates: Rows, rows: &[Option<Rows>]) -> Rows {
        if self.negated[s].is_empty() {
            return candidates;
        }
        let data = self.data;
        let tests: Vec<(usize, LineTest, Reached)> = self.negated[s]
            .iter()
            .map(|&c| {
                let ended = rows[c].as_ref().expect("a `no` child is resolved first");
                (
                    c,
                    self.line_test(c),
                    Reached {
                        held: ended
                            .iter()
                            .map(|&at| self.thing_in(c, &data.instances[at]))
                            .collect(),
                        referred: ended.iter().map(|&at| data.instances[at].symbol).collect(),
                    },
                )
            })
            .collect();
        candidates
            .into_iter()
            .filter(|&at| {
                let row = &data.instances[at];
                if !Way::SelectsParent.starts_at(self, s, row) {
                    return self.unknown_present(s, row, Way::SelectsParent);
                }
                tests.iter().all(|(c, test, ended)| {
                    !self
                        .reached(s, row, test, *c, false, Way::SelectsParent)
                        .meets(ended)
                })
            })
            .collect()
    }

    /// The line from statement `child` to its parent, as point 9 reads it: a
    /// reference that states no role is a line whose role is unknown, so it
    /// counts where a line that is there keeps nothing of the parent (a `no`
    /// line under an even number of `no`, a required line under an odd
    /// number) and does not count where it would keep the parent: the
    /// word's test widened to such references exactly when the parent lies
    /// under an even number of `no` and the line is a `no` line, or under an
    /// odd number and it is not ([`unknown_counts`]).  Under no `no` at all
    /// the word's own test.
    fn line_edge(&self, child: usize) -> Edge {
        let edge = self.statements[child].edge_expr().row_test();
        let parent = self.parent[child].expect("a line has a parent");
        let negated = matches!(self.statements[child].kind(), ChildKind::No);
        if self.odd[parent] != negated {
            unknown_counts(edge)
        } else {
            edge
        }
    }

    /// The line from statement `child` to its parent as point 3 reads it:
    /// the row test of [`Evaluation::line_edge`], or an expression decided
    /// on the pair ([`pair`]), counting an unknown pair under the same sign
    /// as `line_edge` counts a reference that states no role.
    fn line_test(&self, child: usize) -> LineTest {
        match self.statements[child].edge_expr().pair() {
            None => LineTest::Row(self.line_edge(child)),
            Some(expr) => {
                let parent = self.parent[child].expect("a line has a parent");
                let negated = matches!(self.statements[child].kind(), ChildKind::No);
                LineTest::Pair {
                    expr: expr.clone(),
                    possible: self.odd[parent] != negated,
                }
            }
        }
    }

    /// UNKNOWN INSIDE `no` IS NEVER A YES (point 9): row `x` of statement `s`
    /// is not asked by a line followed `way` (it starts no line that selects
    /// its parent, point 8) and its symbol has no body anywhere `s` sees, so
    /// no instance of it could be asked: what it relates to is UNKNOWN, and
    /// under an odd number of `no` it counts as present.  Under an even
    /// number it counts as absent, and a row without a body whose symbol has
    /// one elsewhere is simply not asked (absent): its symbol is judged
    /// through the instances that have one.  The symbol's question is point
    /// 8's under `symbol` ([`Way::starts_at`] of a marked statement).
    fn unknown_present(&self, s: usize, x: &Inst, way: Way) -> bool {
        way == Way::SelectsParent
            && self.odd[s]
            && !self
                .data
                .instances
                .iter()
                .any(|y| y.symbol == x.symbol && y.body && self.sees(s, y.layer))
    }

    /// The statement's name in a message ([`crate::command::Command::name`]):
    /// what a note names it by.
    fn text(&self, s: usize) -> String {
        self.statements[s].command().name()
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
    /// label use admits the visible rows its label holds: its instances, or,
    /// when the use says `symbol`, every row of their symbols ([`Label`]).
    fn candidates(
        &self,
        s: usize,
        part: Part,
        labelled: &HashMap<String, Label>,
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
        let mut label_values: Vec<&Label> = Vec::new();
        for branch in &shape.branches {
            if let Branch::Label(label) = branch {
                label_values.push(labelled.get(label).ok_or_else(|| {
                    NotSupported(format!(
                        "`#{label}` is not defined by an earlier top-level statement"
                    ))
                })?);
            }
        }
        let data = self.data;
        // A set expression's result (point 10), widened by `symbol`.
        let headed: Option<HashSet<usize>> =
            match statement.command().set_expression().filter(|e| e.is_step()) {
                Some(expression) => {
                    let operands = StepOperands {
                        e: self,
                        s,
                        labelled,
                    };
                    if set_steps::compares(expression)
                        && shape.branches.iter().any(|b| matches!(b, Branch::Layer))
                    {
                        return Err(NotSupported(format!(
                            "`{}`: a set step over a layer's rows",
                            statement.command().name()
                        )));
                    }
                    let rows = set_steps::bound(expression, self.odd[s], &operands)?
                        .expect("whole operands bound every value");
                    Some(if self.marked[s] {
                        let symbols: HashSet<i64> =
                            rows.iter().map(|&r| data.instances[r].symbol).collect();
                        (0..data.instances.len())
                            .filter(|&r| {
                                let x = &data.instances[r];
                                symbols.contains(&x.symbol) && self.sees(s, x.layer)
                            })
                            .collect()
                    } else {
                        rows.into_iter().collect()
                    })
                }
                None => None,
            };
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
                if let Some(headed) = &headed {
                    return headed.contains(&at);
                }
                let mut labels = label_values.iter();
                shape.branches.iter().any(|b| match b {
                    Branch::All => true,
                    Branch::Test(t) => t.holds(data, x),
                    Branch::Label(_) => labels.next().unwrap().holds(x, self.marked[s]),
                    Branch::Layer => self
                        .layers
                        .as_ref()
                        .is_some_and(|l| l.own[s].contains(&x.layer)),
                })
            })
            .collect())
    }

    /// The rows of the source of statement `s` written at `at`, before the
    /// statement's own filters: what an operand of its set expression holds
    /// (point 10).  A label use stands for the instances its label holds,
    /// `all` for every row (in braces the statement's line narrows it to
    /// what the parent relates to).
    fn operand_rows(
        &self,
        s: usize,
        at: usize,
        labelled: &HashMap<String, Label>,
    ) -> Result<Rows, NotSupported> {
        let shape = &self.shapes[s];
        let Some(i) = shape.branch_at.iter().position(|&b| b == at) else {
            return Err(NotSupported(format!(
                "`{}`: an operand that is no selector",
                self.statements[s].command().name()
            )));
        };
        let label = match &shape.branches[i] {
            Branch::Label(label) => Some(labelled.get(label).ok_or_else(|| {
                NotSupported(format!(
                    "`#{label}` is not defined by an earlier top-level statement"
                ))
            })?),
            _ => None,
        };
        let data = self.data;
        Ok((0..data.instances.len())
            .filter(|&r| {
                let x = &data.instances[r];
                self.sees(s, x.layer)
                    && match &shape.branches[i] {
                        Branch::All => true,
                        Branch::Test(t) => t.holds(data, x),
                        Branch::Label(_) => label.is_some_and(|l| l.holds(x, false)),
                        Branch::Layer => self
                            .layers
                            .as_ref()
                            .is_some_and(|l| l.own[s].contains(&x.layer)),
                    }
            })
            .collect())
    }

    /// Whether an optional statement says `nested`: its line is then one
    /// structural level (`containment.md` §4).
    fn lists_one_level(&self, optional: usize) -> bool {
        !self.statements[optional].names_a_start()
            && self.statements[optional].traversal_mode() == TraversalMode::Nested
    }

    /// THE THING row `x` is of in statement `s` (point 2): its symbol (and 0)
    /// when `s` stands for symbols or `x` is a place of a container; the row
    /// itself otherwise ([`Inst::thing`]).
    fn thing_in(&self, s: usize, x: &Inst) -> (i64, i64) {
        if self.marked[s] {
            (x.symbol, 0)
        } else {
            x.thing()
        }
    }

    /// The rows of `parents` related to some row of `children`, and the
    /// rows of `children` related to some row of `parents`, by the edge of
    /// statement `child` (the child of the two).  A parent row is related
    /// by its thing; a child row by its symbol where a reference reaches
    /// it, by its thing where containment does (point 3).  `way`: whether
    /// the line selects the parent or lists the child (point 8).
    fn semi_join(
        &self,
        parents: &Rows,
        children: &Rows,
        child: usize,
        nested: bool,
        way: Way,
    ) -> (Rows, Rows) {
        let test = self.line_test(child);
        let data = self.data;
        let parent = self.parent[child].expect("a line has a parent");
        let mut related_of: HashMap<(i64, i64), Reached> = HashMap::new();
        let mut keep_parents = Rows::new();
        let mut keep_children = Rows::new();
        for &p in parents {
            let pi = &data.instances[p];
            if self.unknown_present(parent, pi, way) {
                keep_parents.insert(p);
            }
            let reached = related_of
                .entry(self.thing_in(parent, pi))
                .or_insert_with(|| self.reached(parent, pi, &test, child, nested, way));
            for &c in children {
                if reached.reaches(self, child, &data.instances[c]) {
                    keep_parents.insert(p);
                    keep_children.insert(c);
                }
            }
        }
        (keep_parents, keep_children)
    }

    /// What the thing of row `p` of statement `parent` reaches by the edge
    /// of statement `child`, over every place of the thing a line followed
    /// `way` starts at (point 8).
    fn reached(
        &self,
        parent: usize,
        p: &Inst,
        test: &LineTest,
        child: usize,
        nested: bool,
        way: Way,
    ) -> Reached {
        let places: Vec<&Inst> = self
            .places(parent, self.thing_in(parent, p))
            .filter(|place| way.starts_at(self, parent, place))
            .collect();
        self.places_reach(&places, &places, test, child, nested)
    }

    /// What the places `show` reach by `test` toward statement `child`: by
    /// a row test, what each reaches ([`Evaluation::place_reaches`]); by an
    /// expression on the pair, what they show of the pairs the places
    /// `decide` (every starting place of the parent thing) make true.
    fn places_reach(
        &self,
        decide: &[&Inst],
        show: &[&Inst],
        test: &LineTest,
        child: usize,
        nested: bool,
    ) -> Reached {
        match test {
            LineTest::Row(edge) => {
                let mut out = Reached::default();
                for place in show {
                    out.extend(self.place_reaches(place, edge, child, nested));
                }
                out
            }
            LineTest::Pair { expr, possible } => {
                self.pair_reached(decide, show, child, expr, *possible, nested)
            }
        }
    }

    /// Every place of `thing` in statement `s`, the rows `s` sees: the row
    /// itself, every visible place of a container, or, where `s` stands for
    /// symbols, every visible instance of the symbol.
    fn places(&self, s: usize, thing: (i64, i64)) -> impl Iterator<Item = &Inst> + '_ {
        self.data
            .instances
            .iter()
            .filter(move |x| self.thing_in(s, x) == thing && self.sees(s, x.layer))
    }

    /// What ONE place reaches by the edge of statement `child`: the things
    /// (in `child`'s sense) of the visible instances it holds, when the word
    /// admits containment, and the symbols the references the word admits
    /// name from it.
    fn place_reaches(&self, place: &Inst, edge: &Edge, child: usize, nested: bool) -> Reached {
        let data = self.data;
        let mut out = Reached::default();
        if edge.has() {
            out.held.extend(
                data.instances
                    .iter()
                    .filter(|x| self.sees(child, x.layer) && contains(place, x, nested))
                    .map(|x| self.thing_in(child, x)),
            );
        }
        if let Some(test) = edge.refs() {
            out.referred
                .extend(referenced(data, place, test, nested, |r| {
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
                        let test = self.line_test(c);
                        let ended = Reached {
                            held: matched(c)
                                .iter()
                                .map(|&at| self.thing_in(c, &data.instances[at]))
                                .collect(),
                            referred: matched(c)
                                .iter()
                                .map(|&at| data.instances[at].symbol)
                                .collect(),
                        };
                        // The line selects `s` (it narrows it): a row
                        // witnesses it only where the line starts (point 8).
                        matched(s)
                            .iter()
                            .copied()
                            .filter(|&at| {
                                let row = &data.instances[at];
                                self.unknown_present(s, row, Way::SelectsParent)
                                    || (Way::SelectsParent.starts_at(self, s, row) && {
                                        // A pair is decided over every
                                        // starting place of the row's thing.
                                        let decide: Vec<&Inst> = self
                                            .places(s, self.thing_in(s, row))
                                            .filter(|x| Way::SelectsParent.starts_at(self, s, x))
                                            .collect();
                                        self.places_reach(&decide, &[row], &test, c, nested)
                                            .meets(&ended)
                                    })
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect()
            } else if !self.children[s].is_empty() {
                matched(s).clone()
            } else if let Some(nested) = self.parent[s]
                .filter(|_| s != tree[0])
                .and_then(|p| narrows_child(p, s))
            {
                // A row kept by the line to the parent: a reference from a
                // place of a kept parent thing names its symbol, or a place
                // of a kept parent thing holds it.
                let p = self.parent[s].unwrap();
                let edge = self.statements[s].edge_expr().row_test();
                let pair = self.statements[s].edge_expr().pair().is_some();
                let things: BTreeSet<(i64, i64)> = matched(p)
                    .iter()
                    .map(|&at| self.thing_in(p, &data.instances[at]))
                    .collect();
                // Both in the core, the line selects the parent too, and
                // starts only where it may (point 8); `s` derived from `p`,
                // it lists `s` from wherever `p` is.
                let way = if core(p) && core(s) {
                    Way::SelectsParent
                } else {
                    Way::ListsChild
                };
                let places: Vec<&Inst> = things
                    .iter()
                    .flat_map(|&t| self.places(p, t))
                    .filter(|place| way.starts_at(self, p, place))
                    .collect();
                let witness: Rows = if pair {
                    // Each kept parent thing decides its own pairs.
                    let test = self.line_test(s);
                    let mut reached = Reached::default();
                    for &t in &things {
                        let own: Vec<&Inst> = places
                            .iter()
                            .copied()
                            .filter(|place| self.thing_in(p, place) == t)
                            .collect();
                        reached.extend(self.places_reach(&own, &own, &test, s, nested));
                    }
                    matched(s)
                        .iter()
                        .copied()
                        .filter(|&at| reached.reaches(self, s, &data.instances[at]))
                        .collect()
                } else {
                    let referred: HashSet<i64> = match edge.refs() {
                        Some(test) => places
                            .iter()
                            .flat_map(|place| {
                                referenced(data, place, test, nested, |r| self.sees(s, r.layer))
                            })
                            .collect(),
                        None => HashSet::new(),
                    };
                    matched(s)
                        .iter()
                        .copied()
                        .filter(|&at| {
                            let x = &data.instances[at];
                            referred.contains(&x.symbol)
                                || (edge.has()
                                    && places.iter().any(|place| contains(place, x, nested)))
                        })
                        .collect()
                };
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

/// A line's test (point 3): a row test, or an expression decided on the
/// pair ([`pair`]) with whether an unknown pair counts (its sign).
#[derive(Debug, Clone)]
enum LineTest {
    Row(Edge),
    Pair {
        expr: std::sync::Arc<index::edge::PairExpr>,
        possible: bool,
    },
}

/// WHICH WAY A LINE IS FOLLOWED (point 8): it selects its parent, or it
/// lists its child from a parent that is there already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// The line is the reason the parent statement's row is kept: the line
    /// of a required child (both ends in the core), and the line through
    /// which an optional statement is derived from its child.
    SelectsParent,
    /// The parent is there; the line finds an optional child derived from
    /// it (`"a" { }`, `"a" { func }`).
    ListsChild,
}

impl Way {
    /// A LINE SELECTS ITS PARENT ONLY WHEN WHAT THE PARENT STANDS FOR HAS A
    /// BODY (`content_range IS NOT NULL`; an empty range is a body;
    /// `DECISIONS.md` §4j): unmarked, the instance at the line's parent end;
    /// under `symbol`, the symbol, which has a body when one of its
    /// instances statement `parent` sees has one.  Whether a line followed
    /// this way may start at `place`, a place of the parent thing in
    /// statement `parent`: the instance whose extent encloses the reference
    /// row, or the holder of the held instance.  A line that lists asks
    /// nothing of it.
    fn starts_at(self, e: &Evaluation<'_>, parent: usize, place: &Inst) -> bool {
        match self {
            Way::ListsChild => true,
            Way::SelectsParent if e.marked[parent] => e
                .data
                .instances
                .iter()
                .any(|x| x.symbol == place.symbol && x.body && e.sees(parent, x.layer)),
            Way::SelectsParent => place.body,
        }
    }
}

/// A line's word widened to the references that state no role, when the
/// word asks roles ([`Evaluation::line_edge`]).  Whether such a reference
/// is a call is unknown, and a parent that has one is not kept under `no
/// calls` (`DECISIONS.md` §4j choice 4; its notice is unit NO3's).
fn unknown_counts(edge: Edge) -> Edge {
    let refs = edge.refs().map(|test| {
        if test.roles() == Roles::NONE {
            test
        } else {
            test.or(RefTest::UNSTATED)
        }
    });
    Edge::of(edge.has(), refs).expect("the line admits what it admitted")
}

/// What the places of a parent thing reach along one line (point 3): the
/// things, in the child's sense ([`Evaluation::thing_in`]), of the
/// instances they hold, and the symbols the references from them name.
#[derive(Debug, Default)]
struct Reached {
    held: HashSet<(i64, i64)>,
    referred: HashSet<i64>,
}

impl Reached {
    fn extend(&mut self, other: Reached) {
        self.held.extend(other.held);
        self.referred.extend(other.referred);
    }

    /// Whether row `c` of statement `child` is reached: a reference names
    /// its symbol, or a place holds an instance of its thing.
    fn reaches(&self, e: &Evaluation<'_>, child: usize, c: &Inst) -> bool {
        self.referred.contains(&c.symbol) || self.held.contains(&e.thing_in(child, c))
    }

    /// Whether it reaches one of what `ended` holds (a child's things and
    /// symbols).
    fn meets(&self, ended: &Reached) -> bool {
        !self.referred.is_disjoint(&ended.referred) || !self.held.is_disjoint(&ended.held)
    }
}

/// A statement's operands, as the set steps read them (point 10): whole,
/// as every value of the oracle is.
struct StepOperands<'e, 'a> {
    e: &'e Evaluation<'a>,
    s: usize,
    labelled: &'e HashMap<String, Label>,
}

impl set_steps::Operands for StepOperands<'_, '_> {
    fn leaf(&self, at: usize) -> Result<(Rows, bool), NotSupported> {
        Ok((self.e.operand_rows(self.s, at, self.labelled)?, false))
    }

    /// The oracle's values are whole: its per-row test is its value.
    fn tested(&self, at: usize) -> Option<Rows> {
        self.e.operand_rows(self.s, at, self.labelled).ok()
    }

    fn filter(
        &self,
        rows: Rows,
        filter: &[index::db_diesel::CompositeFilter],
    ) -> Result<Rows, NotSupported> {
        let tests = filter.iter().map(Test::of).collect::<Result<Vec<_>, _>>()?;
        let data = self.e.data;
        Ok(rows
            .into_iter()
            .filter(|&r| tests.iter().all(|t| t.holds(data, &data.instances[r])))
            .collect())
    }

    fn symbol(&self, row: usize) -> i64 {
        self.e.data.instances[row].symbol
    }
}

/// What a statement's words say it selects, read once.  `layered`: the
/// layers the query made are known, so a source that makes one is read from
/// them ([`Branch::Layer`]).
fn shape(statement: &Statement, layered: bool) -> Result<Shape, NotSupported> {
    let command = statement.command();
    let text = command.name();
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
    let mut branch_at = Vec::new();
    for selector in command.selectors() {
        branch_at.push(selector.span().start());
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
    // OPEN (M1): what `symbol` asks of a statement whose own words pick
    // instances (a layer's rows, instances named by id) is not decided: the
    // symbols of those instances with every visible instance of them, or
    // those instances judged as one.  Not answered until it is.
    let picks_instances = branches.iter().any(|b| match b {
        Branch::Layer => true,
        Branch::Test(t) => t.reads_instances(),
        _ => false,
    }) || filters.iter().any(Test::reads_instances);
    if statement.stands_for_symbols() && (picks_instances || command.has_layer_spec()) {
        return Err(NotSupported(format!(
            "`{text}`: `symbol` on a statement whose words pick instances"
        )));
    }
    Ok(Shape {
        filters,
        branches,
        branch_at,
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
