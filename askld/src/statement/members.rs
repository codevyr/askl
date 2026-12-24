//! THE MEMBERSHIP TEST OF A LABEL AS A VALUE (unit ST2; `28-lens-d.md` §2,
//! "The fused test is the membership test of the label as a value";
//! `7-ir.md` §10, decision 10; `DECISIONS.md` "The set steps", the sign
//! law).
//!
//! A cut value is a lower bound: its rows are true, others may be missing.
//! At an odd sign (under an odd number of `no`, or right of `minus`) its
//! absences are used, and absence from a lower bound is unknown.  So the
//! rows whose decision rests on it are ASKED: would the value's own
//! statement have found this row?  That is the label's defining statement,
//! run from the rows asked about instead of from the whole index: the core
//! its statement was read in ([`super::compiled::CompiledFacts::defining`]),
//! read again from that statement ([`index::db_diesel::CoreRead::rooted_at`])
//! with its rows narrowed to those asked about (a test on the instance row,
//! in SQL), every other statement, line, budget and layer condition as it
//! was.  Its root's survivors are the rows FOUND; with no step cut, a row
//! asked about and not among them is NOT FOUND (also when the statement did
//! not ask it, or a role is unstated: a whole label would not hold it
//! either, so where a read is placed never changes an answer, §4e); with a
//! step cut, it is UNDECIDED: dropped, counted, "at least".
//!
//! The statement's SOURCE is part of the question ([`source_test`]): a
//! statement of words is its words; a label use, the rows its labels hold
//! among those asked, each cut label asked in turn (a label that uses
//! another label); a set statement, its expression decided over the rows
//! asked ([`super::set_value::decide_statement`]); a whole layer, its rows.
//! Where no such read exists (a cut layer, a statement read from a
//! neighbour as an optional one, a label beyond a `no` line, a label held
//! by an optional statement) there is no test: `None`, and the caller
//! leaves the rows undecided as before.
//!
//! The same read serves two consumers.  A set step asks it of the rows in
//! hand, by their ids, as a read of its own ([`members`], unit ST1b's
//! steps); a `no` line asks it of the rows the parent's line reaches, inside
//! the parent's read ([`graft`]: the label use is read as its label's
//! statement, `"a" { no #k }` as `"a" { no func { "kfree" } }` where `@k` is
//! `func { "kfree" }`).

use super::*;
use crate::verb::Held;
use index::db_diesel::{
    CompositeFilter, CoreMembers, CoreNode, CoreRead, LabelRowsMixin, NodePredicate, WalkBudgets,
};

/// How deep a membership test follows labels that use labels, and set
/// statements over labels: past it, no test.
const MOST_DEPTH: usize = 8;

/// A boxed read of a test: its result, or `None` where no test exists.
pub(crate) type Asked<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<Option<T>>> + 'a>>;

/// A test on the instance row: one of `ids`.
pub(crate) fn of_rows(ids: &[SymbolInstanceId]) -> CompositeFilter {
    CompositeFilter::leaf(LabelRowsMixin::new(ids, &[], &[]))
}

/// What the statement's words are, without its source: its one predicate
/// when it has no source, else its filter conjunction (a source adds its
/// own test, [`source_test`]).
fn words(statement: &Statement) -> Option<CompositeFilter> {
    let sourced = statement.command().all_verbs().any(|v| v.is_source());
    if sourced {
        Some(statement.predicate().conjunction().filter().clone())
    } else {
        statement
            .predicate()
            .one_predicate()
            .map(|p| p.filter().clone())
    }
}

/// The budgets a membership read is bounded by: those of a core's read
/// (its root is anchored by the rows asked about).
fn budgets(ctx: &ExecutionContext) -> WalkBudgets {
    WalkBudgets {
        target_walk: ctx.budgets.target_walk,
        extent_walk: ctx.budgets.extent_walk,
        root_rows: ctx.budgets.extent_walk,
    }
}

/// THE READ THAT DEFINES `provider`, from its root `node`: the core it was
/// read in, read again from it; for a statement no compiled core read (a
/// top-level statement with no line to a required child), the statement
/// alone.  Its root is `provider`, with `predicate` (its words, its source,
/// the rows asked about) and nothing given; the others as they were.
/// `None` where it has none (above).
fn defining_read(
    ctx: &ExecutionContext,
    provider: &Rc<Statement>,
    predicate: NodePredicate,
) -> Option<CoreRead> {
    let key = statement_key(provider);
    if let Some(&(at, tag)) = ctx.compiled.defining.get(&key) {
        let mut read = ctx.compiled.core_reads.get(at)?.rooted_at(tag)?;
        read.root.predicate = predicate;
        read.root.given = None;
        read.root.by_words = false;
        read.root.cut_source = false;
        read.budgets = budgets(ctx);
        return Some(read);
    }
    // Read by itself: its rows are its words' (and its source's).  A
    // statement read from a neighbour (an optional one) or under `no` is
    // not.
    if provider.written_parent().is_some()
        || provider.is_under_no()
        || provider.get_state().role == Role::Optional
    {
        return None;
    }
    Some(CoreRead {
        root: CoreNode {
            tag: 1,
            predicate,
            unfolded_only: !provider.names_a_start()
                && provider.listing_mode() != TraversalMode::Unnest,
            given: None,
            by_words: false,
            childless: true,
            by_symbol: provider.stands_for_symbols(),
            cut_source: false,
            value: false,
            beyond: Vec::new(),
        },
        budgets: budgets(ctx),
    })
}

/// THE MEMBERSHIP TEST OF `provider`'s STATEMENT over the rows `asked` (a
/// test on the instance row; the callers ask by symbol: every row of the
/// symbols in hand): the rows it would have found among them, their
/// symbols, and whether rows it did not return may still be found
/// ([`CoreMembers::cut`]).  `None`: no restricted read exists.
pub(crate) fn members<'a>(
    ctx: &'a ExecutionContext,
    cfg: &'a ControlFlowGraph,
    provider: &'a Rc<Statement>,
    asked: &'a CompositeFilter,
    depth: usize,
) -> Asked<'a, CoreMembers> {
    Box::pin(async move {
        if depth > MOST_DEPTH {
            return Ok(None);
        }
        let Some(words) = words(provider) else {
            return Ok(None);
        };
        let Some((source, source_cut)) = source_test(ctx, cfg, provider, asked, depth).await?
        else {
            return Ok(None);
        };
        let predicate = NodePredicate::and(vec![words, source, asked.clone()]);
        let Some(read) = defining_read(ctx, provider, predicate) else {
            return Ok(None);
        };
        let mut found = cfg.index.core_members(&read, &ctx.eph).await?;
        found.cut |= source_cut;
        Ok(Some(found))
    })
}

/// WHAT `statement`'s SOURCE HOLDS among the rows `asked`, as a test on the
/// instance row, and whether it is a lower bound there: its words alone
/// (none, or `all`: the empty `AND`); the rows its labels hold, each label
/// that is cut asked in turn ([`label_rows`]); a set statement's
/// expression decided over them; a whole layer's rows.  `None` where no
/// restricted read exists.
pub(crate) fn source_test<'a>(
    ctx: &'a ExecutionContext,
    cfg: &'a ControlFlowGraph,
    statement: &'a Rc<Statement>,
    asked: &'a CompositeFilter,
    depth: usize,
) -> Asked<'a, (CompositeFilter, bool)> {
    Box::pin(async move {
        if super::set_value::is_set_statement(statement) {
            return super::set_value::decide_statement(ctx, cfg, statement, asked, depth + 1).await;
        }
        let sources: Vec<_> = statement
            .command()
            .all_verbs()
            .filter(|v| v.is_source())
            .cloned()
            .collect();
        if sources.is_empty() || sources.iter().any(|v| v.name() == "all") {
            return Ok(Some((CompositeFilter::and(Vec::new()), false)));
        }
        if !sources.iter().all(|v| v.label_used().is_some()) {
            // A materialised source: its layers' rows, when its layers are
            // whole; under `union` with labels, both.
            let key = statement_key(statement);
            if ctx.compiled.layers_cut.contains(&key) {
                return Ok(None);
            }
        }
        let marked = statement.stands_for_symbols();
        let mut tests = Vec::new();
        let mut cut = false;
        for provider in super::given::providers(statement) {
            match label_rows(ctx, cfg, &provider, asked, marked, depth + 1).await? {
                Some((test, c)) => {
                    tests.push(test);
                    cut |= c;
                }
                None => return Ok(None),
            }
        }
        if sources.iter().any(|v| v.label_used().is_none()) {
            let layers = ctx
                .compiled
                .layers_made
                .get(&statement_key(statement))
                .cloned()
                .unwrap_or_default();
            if !layers.is_empty() {
                tests.push(CompositeFilter::leaf(
                    index::db_diesel::InstanceLayerMixin::new(&layers),
                ));
            }
        }
        Ok(Some((CompositeFilter::or(tests), cut)))
    })
}

/// THE ROWS LABEL `provider` HOLDS among the rows `asked`, as a use sees
/// them (`marked`: the use says `symbol`, every row of their symbols): what
/// the provider ended with when it is whole; when it is cut, that and what
/// its statement would have found among `asked` ([`members`]).  The second
/// part: a lower bound still (the test stopped at a budget).  `None`: a cut
/// label no restricted read can ask.
pub(crate) async fn label_rows(
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
    provider: &Rc<Statement>,
    asked: &CompositeFilter,
    marked: bool,
    depth: usize,
) -> anyhow::Result<Option<(CompositeFilter, bool)>> {
    let mut held = Held::default();
    if let Some(rows) = provider.get_selection(ctx) {
        held.add(provider, &rows);
    }
    if !held.cut(marked) {
        return Ok(Some((held.test(marked), false)));
    }
    let Some(found) = members(ctx, cfg, provider, asked, depth).await? else {
        return Ok(None);
    };
    let test = if marked {
        let mut symbols = held.symbols();
        symbols.extend(found.symbols.iter().copied());
        CompositeFilter::leaf(LabelRowsMixin::of_symbols(
            &index::db_diesel::canonical_ids(symbols),
        ))
    } else {
        CompositeFilter::or(vec![held.test(false), of_rows(&found.ids)])
    };
    Ok(Some((test, found.cut)))
}

/// THE LABEL USE `statement`, UNDER AN ODD NUMBER OF `no`, READ AS ITS
/// LABEL'S STATEMENT inside its parent's read (a `no` line; unit NO5 left
/// the parents it would keep undecided): the root of the read that defines
/// its one label's one statement, its rows those that pass that statement's
/// words and source and the use's own words, walked to from the parent as
/// any statement of the line is, AS A VALUE ([`CoreNode::value`]: a row
/// its statement would not have found is not in the label, whatever `no`
/// it stands under, as a whole label would not hold it).  Then the `no`
/// line asks of each row the parent's line reaches whether the label's
/// statement would have found it, in the parent's read.  A use with braces
/// of its own is not grafted (the caller's rule).
/// `None` (the use stays a cut source, its parents undecided) where the
/// label has more than one statement, is not cut in the way the use reads
/// it, stands for symbols where the use does not or the other way round,
/// or where its statement's own source is not whole: the graft reads it by
/// a predicate, so a source it would have to ask again cannot be read so.
pub(crate) fn graft(ctx: &ExecutionContext, statement: &Rc<Statement>) -> Option<CoreNode> {
    if !super::given::uses_labels_only(statement) {
        return None;
    }
    let providers = super::given::providers(statement);
    let [provider] = providers.as_slice() else {
        return None;
    };
    if provider.stands_for_symbols() != statement.stands_for_symbols() {
        return None;
    }
    let words = words(provider)?;
    let source = whole_source(ctx, provider)?;
    let mut parts = vec![words, source];
    parts.extend(statement.predicate().filter_parts().iter().cloned());
    let read = defining_read(ctx, provider, NodePredicate::and(parts))?;
    let mut root = read.root;
    root.unfolded_only |=
        !statement.names_a_start() && statement.listing_mode() != TraversalMode::Unnest;
    Some(root)
}

/// The source test of `statement` when it is known whole without a read:
/// none, `all`, whole labels, whole layers.  `None` otherwise.
fn whole_source(ctx: &ExecutionContext, statement: &Rc<Statement>) -> Option<CompositeFilter> {
    if super::set_value::is_set_statement(statement) {
        let value = ctx.compiled.set_values.get(&statement_key(statement))?;
        return (!value.cut).then(|| value.test.clone());
    }
    let sources: Vec<_> = statement
        .command()
        .all_verbs()
        .filter(|v| v.is_source())
        .cloned()
        .collect();
    if sources.is_empty() || sources.iter().any(|v| v.name() == "all") {
        return Some(CompositeFilter::and(Vec::new()));
    }
    let key = statement_key(statement);
    let marked = statement.stands_for_symbols();
    let mut tests = Vec::new();
    for provider in super::given::providers(statement) {
        let mut held = Held::default();
        if let Some(rows) = provider.get_selection(ctx) {
            held.add(&provider, &rows);
        }
        if held.cut(marked) {
            return None;
        }
        tests.push(held.test(marked));
    }
    if sources.iter().any(|v| v.label_used().is_none()) {
        if ctx.compiled.layers_cut.contains(&key) {
            return None;
        }
        let layers = ctx
            .compiled
            .layers_made
            .get(&key)
            .cloned()
            .unwrap_or_default();
        if !layers.is_empty() {
            tests.push(CompositeFilter::leaf(
                index::db_diesel::InstanceLayerMixin::new(&layers),
            ));
        }
    }
    Some(CompositeFilter::or(tests))
}
