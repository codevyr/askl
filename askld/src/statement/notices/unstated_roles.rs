//! Notice 3: what a role word could not decide, per project the edge touched.

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use index::db_diesel::{
    AskSide, BySymbol, CompositeFilter, DefaultSymbolTypeMixin, Drivers, NodePredicate, Operand,
    ProjectStates, Set, Whole, SYMBOL_TYPE_DATA, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_FUNCTION,
};
use index::edge::{Edge, RefTest};
use index::symbols::SymbolInstanceId;

use super::{
    bound, ids_leaf, predicate, related, related_within, role_words, rows_not_read_through, way_to,
    Asked, RoleWords,
};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::{counted, Diagnostic};
use crate::execution_context::{statement_key, ExecutionContext};
use crate::hierarchy::Hierarchy;
use crate::relationship::Relationship;
use crate::statement::{Role, Statement};

/// The rows of a neighbour that a candidate can be tested against: what is
/// known of it not read through the edge to the statement asked about
/// (`rows_not_read_through`), or what it ended as when that is all of what
/// it means.
pub(super) fn settled_rows(
    statement: &Rc<Statement>,
    asked_statement: &Rc<Statement>,
    ctx: &ExecutionContext,
) -> Option<Set<SymbolInstanceId, Whole>> {
    rows_not_read_through(statement, asked_statement, ctx).or_else(|| {
        statement
            .get_selection(ctx)
            .filter(|selection| !selection.is_empty())
            .and_then(|selection| selection.instance_ids().into_whole())
    })
}

/// A reference to one of these can state a role.  A reference to a type or
/// to a macro cannot: nothing is omitted when it states none.
const CAN_STATE_A_ROLE: [i32; 3] = [SYMBOL_TYPE_FUNCTION, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_DATA];

/// Notice 3: what a role word could not decide, per project the edge touched.
pub(super) async fn unstated_roles(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    // Read from an end whose rows do not depend on the word, and ask about
    // the other: what the parent's rows name (the targets passed over), or
    // what names the child's rows (the sources).  One sentence per edge.
    // An end that wrote no words of its own is the one the word fills in, so
    // it is asked about first (`{ calls "hook" }` lists callers); between two
    // that wrote some, the targets first.  The other end is asked about only
    // when nothing was passed over at the first (`func { calls "hook" }`:
    // `hook` was found, and a function that only names it was not).
    let targets = (parent, child, Asked::Child);
    let sources = (child, parent, Asked::Parent);
    let directions = if parent.command().own_words().is_none() {
        [sources, targets]
    } else {
        [targets, sources]
    };
    for (end, across, asked) in directions {
        let Some(from) = rows_to_read_from(end, across, ctx, cfg).await? else {
            continue;
        };
        let said = undecided_from(child, parent, asked_for, from, asked, ctx, cfg).await?;
        if !said.is_empty() {
            return Ok(said);
        }
    }
    Ok(vec![])
}

/// The rows of `statement` to read from when asking about its neighbour
/// `across`: what [`rows_not_read_through`] knows of it, whole.
///
/// A required statement without own words has no wave-0 probe, and a core's
/// read gives it only rows chosen through every line of its core.  Without a
/// fact it is read here by itself from its first neighbour that has one (its
/// parent, then its children in order): the rows its words admit among what
/// that neighbour's rows relate to, one read under the read cap, cut if it
/// stops there.  As for an optional statement's read, those rows are bound
/// by that neighbour alone: a fact across every other edge, and none across
/// the edge to it.  Which neighbour does not depend on `across`.
async fn rows_to_read_from(
    statement: &Rc<Statement>,
    across: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<Operand<SymbolInstanceId>>> {
    if let Some(ids) = rows_not_read_through(statement, across, ctx) {
        return Ok(Some(Operand::Whole(ids)));
    }
    if statement.get_state().role == Role::Optional || statement.command().own_words().is_some() {
        return Ok(None);
    }
    let across = statement_key(across);
    // (the neighbour, the end the statement is on, the line between them)
    let mut neighbours: Vec<(Rc<Statement>, Asked, Edge)> = Vec::new();
    if let Some(above) = statement.parent().and_then(|p| p.upgrade()) {
        neighbours.push((above, Asked::Child, statement.edge_expr().row_test()));
    }
    for below in statement.children() {
        let edge = below.edge_expr().row_test();
        neighbours.push((below, Asked::Parent, edge));
    }
    for (neighbour, asked, edge) in neighbours {
        let Some(theirs) = rows_not_read_through(&neighbour, statement, ctx) else {
            continue;
        };
        if statement_key(&neighbour) == across {
            return Ok(None);
        }
        let parts = predicate(statement)
            .map(|own| vec![own.filter().clone()])
            .unwrap_or_default();
        let rows = related(
            asked,
            statement,
            &Operand::Whole(theirs),
            edge,
            parts,
            Drivers::Given {
                by_symbol: neighbour.stands_for_symbols(),
            },
            &ctx.eph,
            cfg,
        )
        .await?;
        return Ok((!rows.is_empty()).then_some(rows));
    }
    Ok(None)
}

/// [`unstated_roles`] read from one end: `from` are that end's rows, `asked`
/// the other end.
async fn undecided_from(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    from: Operand<SymbolInstanceId>,
    asked: Asked,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    let asked_statement = match asked {
        Asked::Child => child,
        Asked::Parent => parent,
    };
    // `from` are the other end's rows (unit M2: a marked end's rows stand
    // for every instance of their symbols).
    let from_by_symbol = match asked {
        Asked::Child => parent,
        Asked::Parent => child,
    }
    .stands_for_symbols();
    let Some(own) = predicate(asked_statement) else {
        return Ok(vec![]);
    };
    // See `passed_over_relations`: a statement whose own words match nothing
    // anywhere would not have answered under any word.
    if !cfg.index.has_symbol_matching(&own, &ctx.eph).await? {
        return Ok(vec![]);
    }

    // The rows to read from, by project: what an index states is a fact
    // about one upload.
    let states = cfg.index.what_projects_state().await?;
    let mut by_project: BTreeMap<String, (ProjectStates, Vec<(SymbolInstanceId, i32)>)> =
        BTreeMap::new();
    for row in cfg
        .index
        .instances_matching(&NodePredicate::new(ids_leaf(bound(&from))), &ctx.eph)
        .await?
    {
        let Some(state) = states.iter().find(|s| s.project == row.project) else {
            continue;
        };
        by_project
            .entry(state.name.clone())
            .or_insert_with(|| (state.clone(), Vec::new()))
            .1
            .push((row.instance_id(), row.symbol_type));
    }

    let from_cut = from.is_cut();
    let words = role_words(asked_for);
    let unstated = Edge::references(RefTest::UNSTATED);
    let mut said = Vec::new();
    for (project, (state, rows)) in by_project {
        if !state.states_roles {
            // Nothing in this index states a role, so the word cannot match
            // there whatever the code does.  One row is enough to know the
            // word ran into it.
            // This project's rows of `from`, in its mode.
            let from = Operand::as_given(
                rows.iter().map(|(instance, _)| *instance).collect(),
                from_cut,
            );
            let mut one = ctx.eph.clone();
            one.set_read_cap(1);
            let instances = related(
                asked,
                asked_statement,
                &from,
                unstated,
                vec![own.filter().clone()],
                Drivers::Given {
                    by_symbol: from_by_symbol,
                },
                &one,
                cfg,
            )
            .await?;
            // A read that ran past its budget of references returns none of
            // them and says so: there were more than enough.
            if !instances.is_empty() || instances.is_cut() {
                // A fact about the index, said once for every statement
                // that runs into it: what is offered is the word, `refs` in
                // place of the role word, which runs wherever that stands.
                said.push(format!(
                    "the `{project}` index states no roles; `{}` cannot match there. \
                     `refs` in place of `{}` lists its references",
                    words.roles, words.roles,
                ));
            }
            continue;
        }

        // The target of a reference is the child's row: only a target that
        // can be called, written or taken is counted.
        let mut parts = vec![own.filter().clone()];
        let from: Vec<SymbolInstanceId> = match asked {
            Asked::Child => {
                parts.push(CompositeFilter::leaf(DefaultSymbolTypeMixin::new(
                    CAN_STATE_A_ROLE.to_vec(),
                )));
                rows.iter().map(|(instance, _)| *instance).collect()
            }
            Asked::Parent => rows
                .iter()
                .filter(|(_, symbol_type)| CAN_STATE_A_ROLE.contains(symbol_type))
                .map(|(instance, _)| *instance)
                .collect(),
        };
        if from.is_empty() {
            continue;
        }
        // As above: this project's rows of `from`, in its mode.
        let from = Operand::as_given(from, from_cut);
        let instances = related(
            asked,
            asked_statement,
            &from,
            unstated,
            parts.clone(),
            Drivers::Given {
                by_symbol: from_by_symbol,
            },
            &ctx.eph,
            cfg,
        )
        .await?;
        // Rows read from a cut `from` are true, and some may be missing.
        let cut = instances.is_cut() || from_cut;
        if instances.is_empty() {
            if cut {
                // More unstated references than the read's budget: none came
                // back, so there is nothing to count or to name -- and
                // saying nothing would pass them over in silence.
                said.push(uncounted(
                    &words,
                    asked,
                    parent.command().own_words().as_deref(),
                    child.command().own_words().as_deref(),
                    &refs_in_its_place(&words, child),
                ));
            }
            continue;
        }
        // Less the rows the scope's own edge finds from the same end: a
        // symbol that another reference states the role to (or that the
        // edge reaches some other way it asks for) was found, not passed
        // over.  (Not "less what the answer shows": a statement somebody
        // named shows its rows whether or not the word found them.)
        let found = related(
            asked,
            asked_statement,
            &from,
            child.edge_expr().row_test(),
            parts.clone(),
            Drivers::Things {
                by_symbol: from_by_symbol,
            },
            &ctx.eph,
            cfg,
        )
        .await?;
        if found.is_cut() {
            // Which rows the word found is not all known, so which it passed
            // over is not either: no count would be true.  (The statement
            // asked about is then cut as well, and says it is incomplete.)
            continue;
        }
        let found: HashSet<i64> = cfg
            .index
            .instances_matching(&NodePredicate::new(ids_leaf(bound(&found))), &ctx.eph)
            .await?
            .into_iter()
            .map(|row| row.symbol)
            .collect();
        // The read applies what of the predicate its channel carries; the
        // rows are those the whole predicate matches.
        let matching = NodePredicate::and(vec![own.filter().clone(), ids_leaf(bound(&instances))]);
        let candidates: Vec<_> = cfg
            .index
            .instances_matching(&matching, &ctx.eph)
            .await?
            .into_iter()
            .filter(|row| !found.contains(&row.symbol))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        // "Passed over" means `refs` in this one place would have listed
        // them: the statement's other edges must keep them too.
        // Of the rows the unstated read found, in its mode.
        let candidate_rows = Operand::as_given(
            candidates.iter().map(|row| row.instance_id()).collect(),
            instances.is_cut(),
        );
        let Some(kept) = kept_by_other_edges(
            asked_statement,
            child,
            asked,
            OPTIONAL_NARROWS,
            candidate_rows,
            ctx,
            cfg,
        )
        .await?
        else {
            continue;
        };
        let kept: HashSet<SymbolInstanceId> = kept.iter().collect();
        let names: std::collections::BTreeSet<String> = candidates
            .into_iter()
            .filter(|row| kept.contains(&row.instance_id()))
            .map(|row| row.name)
            .collect();
        if names.is_empty() {
            continue;
        }
        said.push(undecided(
            &words,
            asked,
            &names.into_iter().collect::<Vec<_>>(),
            cut,
            parent.command().own_words().as_deref(),
            child.command().own_words().as_deref(),
            &refs_in_its_place(&words, child),
        ));
    }
    Ok(said)
}

/// Notice 3 tests a candidate against every statement below the asked one,
/// an optional one too (as it always did).
const OPTIONAL_NARROWS: bool = true;

/// Which of `candidates` -- rows the asked statement would gain with `refs`
/// on the edge to `child` -- its OTHER edges would keep.  `None` when a
/// neighbour has no settled rows to test against, or the test could not be
/// read to its end: then nothing can be said.
async fn kept_by_other_edges(
    asked_statement: &Rc<Statement>,
    child: &Rc<Statement>,
    asked: Asked,
    optional_narrow: bool,
    mut candidates: Operand<SymbolInstanceId>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<Operand<SymbolInstanceId>>> {
    // (neighbour, the edge between them, the side the CANDIDATES are on)
    let mut others: Vec<(Rc<Statement>, Edge, AskSide)> = Vec::new();
    if asked == Asked::Parent {
        if let Some(above) = asked_statement.parent().and_then(|p| p.upgrade()) {
            others.push((
                above,
                asked_statement.edge_expr().row_test(),
                AskSide::Children,
            ));
        }
    }
    for below in asked_statement.children() {
        if asked == Asked::Parent && statement_key(&below) == statement_key(child) {
            continue; // the edge being asked about
        }
        // An optional statement below lists from the rows and keeps every
        // one of them (unit PA2 reads it so; notice 3 as it always did).
        if !optional_narrow && below.get_state().role == Role::Optional {
            continue;
        }
        let edge = below.edge_expr().row_test();
        others.push((below, edge, AskSide::Parents));
    }
    for (neighbour, edge, side) in others {
        if candidates.is_empty() {
            break;
        }
        let Some(theirs) = settled_rows(&neighbour, asked_statement, ctx) else {
            return Ok(None);
        };
        let theirs = Operand::Whole(theirs);
        let related = match side {
            AskSide::Parents => {
                cfg.index
                    .which_relate(
                        &candidates,
                        &theirs,
                        AskSide::Parents,
                        BySymbol {
                            parents: asked_statement.stands_for_symbols(),
                            children: neighbour.stands_for_symbols(),
                        },
                        edge,
                        way_to(&neighbour),
                        &ctx.eph,
                    )
                    .await?
            }
            AskSide::Children => {
                cfg.index
                    .which_relate(
                        &theirs,
                        &candidates,
                        AskSide::Children,
                        BySymbol {
                            parents: neighbour.stands_for_symbols(),
                            children: asked_statement.stands_for_symbols(),
                        },
                        edge,
                        way_to(asked_statement),
                        &ctx.eph,
                    )
                    .await?
            }
        };
        if !related.whole {
            return Ok(None);
        }
        // Those of the candidates that relate, in the candidates' mode.
        candidates = Operand::as_given(related.ids, candidates.is_cut());
    }
    Ok(Some(candidates))
}

/// The same, when the references were too many to read: "`calls` passed over
/// more references than could be read here, which `mod("x")` makes without
/// stating a role …".
fn uncounted(
    words: &RoleWords,
    asked: Asked,
    parent: Option<&str>,
    child: Option<&str>,
    offer: &str,
) -> String {
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let (expression, roles) = (&words.expression, &words.roles);
    let why = "without stating a role";
    let whose = match asked {
        Asked::Child => format!(
            "which {} makes",
            parent.map(quoted).unwrap_or_else(|| "it".to_string())
        ),
        Asked::Parent => format!(
            "made to {}",
            child.map(quoted).unwrap_or_else(|| "it".to_string())
        ),
    };
    format!(
        "`{expression}` passed over more references than could be read here, {whose} {why}. \
         Whether they are what `{roles}` asks for is not known; {offer} lists them"
    )
}

/// What lists the references a role word could not decide: the statement
/// the word is on, with `refs` in its place (`refs "hook"` for
/// `calls "hook"`), as query text that runs where it stands.
fn refs_in_its_place(words: &RoleWords, child: &Statement) -> String {
    match super::respelled(Some("refs"), &super::beside_the_word(child)) {
        Some(text) => format!("`{text}` in its place"),
        None => format!("`refs` in place of `{}`", words.expression),
    }
}

/// "`calls` passed over 2 symbols that `"caller"` names without stating a
/// role: `maybe`, `plain`. Whether it calls
/// them is not known; `refs` in its place lists them".
fn undecided(
    words: &RoleWords,
    asked: Asked,
    names: &[String],
    at_least: bool,
    parent: Option<&str>,
    child: Option<&str>,
    offer: &str,
) -> String {
    const SHOWN: usize = 3;
    let count = names.len();
    let one = count == 1 && !at_least;
    let mut listed = names
        .iter()
        .take(SHOWN)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if count > SHOWN {
        if at_least {
            listed.push_str(" and more");
        } else {
            listed.push_str(&format!(" and {} more", count - SHOWN));
        }
    }
    let how_many = counted(count, at_least, "symbol", "symbols");
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let matching = |text: Option<&str>| match text {
        Some(text) => format!(" matching {}", quoted(text)),
        None => String::new(),
    };
    let why = "without stating a role";
    let (expression, roles, they) = (&words.expression, &words.roles, &words.they);
    let (them, lists) = if one {
        ("it", "lists it")
    } else {
        ("them", "lists them")
    };
    match asked {
        Asked::Child => {
            let source = parent.map(quoted).unwrap_or_else(|| "it".to_string());
            format!(
                "`{expression}` passed over {how_many}{} that {source} names {why}: {listed}. \
                 Whether it {roles} {them} is not known; {offer} {lists}",
                matching(child),
            )
        }
        Asked::Parent => {
            let target = child.map(quoted).unwrap_or_else(|| "it".to_string());
            format!(
                "`{expression}` passed over {how_many}{} that {} {target} {why}: {listed}. \
                 Whether {} {target} is not known; {offer} {lists}",
                matching(parent),
                if one { "names" } else { "name" },
                if one {
                    format!("it {roles}")
                } else {
                    format!("they {they}")
                },
            )
        }
    }
}

/// WHAT A LINE DECIDED ON THE PAIR LEFT UNDECIDED (unit PA2; `DECISIONS.md`
/// "The pair test", the undecided sentence): the pairs a reference that
/// states no role leaves unknown, which the answer neither keeps nor shows
/// (a pair is kept only on what is known).  Read as notice 3 reads what a
/// role word passed over ([`unstated_roles`]), from the end that does not
/// depend on the line, and with the line itself: the asked end's rows whose
/// pair is UNKNOWN (`PairKeep::Unknown`, the grouped read of the derive),
/// less the symbols a pair known true reaches, less what the statement's
/// other lines would not keep.  Every kind of target is counted (the
/// owner's choice of 12-24: "counting every target kind").  Both reads take
/// the rows as things (`Drivers::Things`): a pair is judged over every
/// place of its parent thing, never over some of them.
///
/// Per project, as notice 3: an index that states no roles makes a positive
/// expression unknown on every pair, and says so once with decision 9's
/// sentence, the expression in place of the word; an expression with `not`
/// is not folded there (the chair's reading, point 4) and gets the
/// undecided sentence.
pub(super) async fn pair_undecided(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    nf: &index::edge::EdgeNf,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    // Only a role a line does not state leaves a pair unknown: an
    // expression without a role word (`has and not refs`) leaves none, and
    // a cut read of it says "at least" by the existing sentences.
    if !nf.asks_a_role() {
        return Ok(Vec::new());
    }
    let targets = (parent, child, Asked::Child);
    let sources = (child, parent, Asked::Parent);
    let directions = if parent.command().own_words().is_none() {
        [sources, targets]
    } else {
        [targets, sources]
    };
    for (end, across, asked) in directions {
        let Some(from) = rows_to_read_from(end, across, ctx, cfg).await? else {
            continue;
        };
        let said = pair_undecided_from(child, parent, asked_for, nf, from, asked, ctx, cfg).await?;
        if !said.is_empty() {
            return Ok(said);
        }
    }
    Ok(vec![])
}

/// [`pair_undecided`] read from one end: `from` are that end's rows, `asked`
/// the other end.
#[allow(clippy::too_many_arguments)]
async fn pair_undecided_from(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    nf: &index::edge::EdgeNf,
    from: Operand<SymbolInstanceId>,
    asked: Asked,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Vec<String>> {
    use index::db_diesel::pair_verdict::{PairKeep, PairTest};
    use index::db_diesel::DeriveLine;
    let asked_statement = match asked {
        Asked::Child => child,
        Asked::Parent => parent,
    };
    let from_by_symbol = match asked {
        Asked::Child => parent,
        Asked::Parent => child,
    }
    .stands_for_symbols();
    let Some(own) = predicate(asked_statement) else {
        return Ok(vec![]);
    };
    if !cfg.index.has_symbol_matching(&own, &ctx.eph).await? {
        return Ok(vec![]);
    }
    // The asked statement's rows where its probe read them whole: the pairs
    // are then read between the two sets, by the child's symbols (the
    // placement law).
    let whole_child = ctx.probes.resolved(statement_key(asked_statement));
    let line = |keep: PairKeep| DeriveLine {
        edge: child.edge_expr().row_test(),
        pair: Some(PairTest::new(nf.clone(), keep)),
    };
    let expression = asked_for.written().unwrap_or_default();
    let folded = nf.negates_nothing() && nf.needs_a_stated_role();

    let states = cfg.index.what_projects_state().await?;
    let mut by_project: BTreeMap<String, (ProjectStates, Vec<SymbolInstanceId>)> = BTreeMap::new();
    for row in cfg
        .index
        .instances_matching(&NodePredicate::new(ids_leaf(bound(&from))), &ctx.eph)
        .await?
    {
        let Some(state) = states.iter().find(|s| s.project == row.project) else {
            continue;
        };
        by_project
            .entry(state.name.clone())
            .or_insert_with(|| (state.clone(), Vec::new()))
            .1
            .push(row.instance_id());
    }
    let from_cut = from.is_cut();
    let drivers = Drivers::Things {
        by_symbol: from_by_symbol,
    };
    let mut said = Vec::new();
    for (project, (state, rows)) in by_project {
        let from = Operand::as_given(rows, from_cut);
        if !state.states_roles && folded {
            // Decision 9: nothing in this index states a role, so the
            // expression cannot be true there.  Said when it ran into a
            // reference there (one row is enough to know).
            let mut one = ctx.eph.clone();
            one.set_read_cap(1);
            let met = related(
                asked,
                asked_statement,
                &from,
                line(PairKeep::Unknown),
                vec![own.filter().clone()],
                drivers,
                &one,
                cfg,
            )
            .await?;
            if !met.is_empty() || met.is_cut() {
                said.push(format!(
                    "the `{project}` index states no roles; `{expression}` cannot match there. \
                     `refs` in place of `{expression}` lists its references",
                ));
            }
            continue;
        }
        let instances = related_within(
            asked,
            asked_statement,
            &from,
            line(PairKeep::Unknown),
            vec![own.filter().clone()],
            drivers,
            whole_child,
            &ctx.eph,
            cfg,
        )
        .await?;
        let cut = instances.is_cut() || from_cut;
        if instances.is_empty() {
            if cut {
                said.push(pair_uncounted(&expression, asked, parent, child));
            }
            continue;
        }
        // Less the symbols a pair known true reaches from the same end:
        // shown, not passed over.
        let found = related_within(
            asked,
            asked_statement,
            &from,
            line(PairKeep::Sure),
            vec![own.filter().clone()],
            drivers,
            whole_child,
            &ctx.eph,
            cfg,
        )
        .await?;
        if found.is_cut() {
            continue;
        }
        let found: HashSet<i64> = cfg
            .index
            .instances_matching(&NodePredicate::new(ids_leaf(bound(&found))), &ctx.eph)
            .await?
            .into_iter()
            .map(|row| row.symbol)
            .collect();
        let matching = NodePredicate::and(vec![own.filter().clone(), ids_leaf(bound(&instances))]);
        let candidates: Vec<_> = cfg
            .index
            .instances_matching(&matching, &ctx.eph)
            .await?
            .into_iter()
            .filter(|row| !found.contains(&row.symbol))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let candidate_rows = Operand::as_given(
            candidates.iter().map(|row| row.instance_id()).collect(),
            instances.is_cut(),
        );
        let Some(kept) = kept_by_other_edges(
            asked_statement,
            child,
            asked,
            false,
            candidate_rows,
            ctx,
            cfg,
        )
        .await?
        else {
            continue;
        };
        let kept: HashSet<SymbolInstanceId> = kept.iter().collect();
        let mut names: BTreeMap<String, i32> = BTreeMap::new();
        for row in candidates
            .into_iter()
            .filter(|row| kept.contains(&row.instance_id()))
        {
            names.entry(row.name).or_insert(row.symbol_type);
        }
        if names.is_empty() {
            continue;
        }
        said.push(match asked {
            Asked::Child => pair_passed_over(&expression, &names, cut, parent, child),
            Asked::Parent => pair_left_out(&expression, names.len(), cut, parent, child),
        });
    }
    Ok(said)
}

/// The undecided sentence of a listing (the owner's text of 12-24): today's
/// sentence with the expression in place of the word, "`refs and not calls`
/// passed over 15 symbols that `"vfs_read"` names without stating a role:
/// `size_t`, `EBADF`, `loff_t` and 12 more. Whether they are what `refs and
/// not calls` asks for is not known; `refs` in its place lists them, and a
/// type word (`refs and not calls func`) asks only what states a role."
///
/// THE WAY OUT, WHEN A TYPE WORD WOULD HELP: only when the statement wrote
/// nothing beside its relationship words (it names no type), and some
/// symbol passed over is of a kind whose references state no role on any
/// index (a type, a macro: not a function, a field or data,
/// [`CAN_STATE_A_ROLE`]), so that a type word leaves fewer undecided.  Known
/// from the rows read, with no read of its own.  The word offered is the
/// kind of most of those passed over that can state a role (`func` when
/// none can).
fn pair_passed_over(
    expression: &str,
    names: &BTreeMap<String, i32>,
    at_least: bool,
    parent: &Rc<Statement>,
    child: &Rc<Statement>,
) -> String {
    const SHOWN: usize = 3;
    let count = names.len();
    let one = count == 1 && !at_least;
    let mut listed = names
        .keys()
        .take(SHOWN)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if count > SHOWN {
        if at_least {
            listed.push_str(" and more");
        } else {
            listed.push_str(&format!(" and {} more", count - SHOWN));
        }
    }
    let how_many = counted(count, at_least, "symbol", "symbols");
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let source = parent
        .command()
        .own_words()
        .as_deref()
        .map(quoted)
        .unwrap_or_else(|| "it".to_string());
    let matching = child
        .command()
        .own_words()
        .as_deref()
        .map(|text| format!(" matching {}", quoted(text)))
        .unwrap_or_default();
    let offer = match super::respelled(Some("refs"), &super::beside_the_word(child)) {
        Some(text) => format!("`{text}` in its place"),
        None => format!("`refs` in place of `{expression}`"),
    };
    let (what, lists) = if one {
        ("it is", "lists it")
    } else {
        ("they are", "lists them")
    };
    let mut sentence = format!(
        "`{expression}` passed over {how_many}{matching} that {source} names without stating \
         a role: {listed}. Whether {what} what `{expression}` asks for is not known; {offer} \
         {lists}"
    );
    let bare = matches!(super::beside_the_word(child), Some(None));
    let narrows = names.values().any(|kind| !CAN_STATE_A_ROLE.contains(kind));
    if bare && narrows {
        let mut kinds: BTreeMap<i32, usize> = BTreeMap::new();
        for kind in names.values().filter(|k| CAN_STATE_A_ROLE.contains(k)) {
            *kinds.entry(*kind).or_default() += 1;
        }
        // The most of them; a function on a tie.
        let most = kinds.values().copied().max().unwrap_or(0);
        let word = if kinds.get(&SYMBOL_TYPE_FUNCTION).copied().unwrap_or(0) == most {
            "func"
        } else if kinds.get(&SYMBOL_TYPE_FIELD).copied().unwrap_or(0) == most {
            "field"
        } else {
            "data"
        };
        sentence.push_str(&format!(
            ", and a type word (`{expression} {word}`) asks only what states a role"
        ));
    }
    sentence
}

/// The undecided sentence of a required line (parents left out): unit
/// NO3's form for an unstated role, the expression in place of `no calls`:
/// "2 symbols in `func` are left out: each refers to `"kfree"` without
/// stating a role, so `refs and not calls` could not be decided for it.
/// `refs "kfree"` in its place lists them."
fn pair_left_out(
    expression: &str,
    count: usize,
    at_least: bool,
    parent: &Rc<Statement>,
    child: &Rc<Statement>,
) -> String {
    let one = count == 1 && !at_least;
    let how_many = counted(count, at_least, "symbol", "symbols");
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let target = child
        .command()
        .own_words()
        .as_deref()
        .map(quoted)
        .unwrap_or_else(|| "what it relates to".to_string());
    let mut sentence = format!(
        "{how_many} in `{}` {} left out: {} refers to {target} without stating a role, so \
         `{expression}` could not be decided for it.",
        Diagnostic::quote(&parent.command().name()),
        if one { "is" } else { "are" },
        if one { "it" } else { "each" },
    );
    if let Some(text) = super::respelled(Some("refs"), &super::beside_the_word(child)) {
        sentence.push_str(&format!(
            " `{text}` in its place lists {}.",
            if one { "it" } else { "them" }
        ));
    }
    sentence
}

/// The undecided sentence when the references were too many to read.
fn pair_uncounted(
    expression: &str,
    asked: Asked,
    parent: &Rc<Statement>,
    child: &Rc<Statement>,
) -> String {
    let quoted = |text: &str| format!("`{}`", Diagnostic::quote(text));
    let whose = match asked {
        Asked::Child => format!(
            "which {} makes",
            parent
                .command()
                .own_words()
                .as_deref()
                .map(quoted)
                .unwrap_or_else(|| "it".to_string())
        ),
        Asked::Parent => format!(
            "made to {}",
            child
                .command()
                .own_words()
                .as_deref()
                .map(quoted)
                .unwrap_or_else(|| "it".to_string())
        ),
    };
    format!(
        "`{expression}` passed over more references than could be read here, {whose} without \
         stating a role. Whether they are what `{expression}` asks for is not known"
    )
}

/// AN EMPTY `and` (unit PA2; `DECISIONS.md` "The pair test", the owner's
/// text of 12-24): "nothing `"vfs_read"` relates to is both `calls` and
/// `has`, so `calls and has` keeps none: `calls or has` lists either".  Said
/// only of a line whose expression is positive words joined by `and`, only
/// on an empty answer, and only when the `or` of the same words was checked
/// to find a row: one read from the parent's rows, bounded at one row.
pub(super) async fn empty_and(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    let Some(pair) = child.edge_expr().pair() else {
        return Ok(None);
    };
    let Some(atoms) = words_joined_by_and(pair.ast()) else {
        return Ok(None);
    };
    let words: Vec<&str> = asked_for.words().iter().map(|word| word.text()).collect();
    if words.len() != atoms.len() || words.len() < 2 {
        return Ok(None);
    }
    let Some(from) = rows_to_read_from(parent, child, ctx, cfg).await? else {
        return Ok(None);
    };
    let either = atoms
        .iter()
        .map(|atom| atom.edge())
        .reduce(|a, b| a | b)
        .expect("two words at least");
    // Offered only where the `or` form was found to list something: a read
    // that stopped at its limit before finding a row has found nothing.
    if !finds_a_row(parent, child, &from, either, ctx, cfg).await? {
        return Ok(None);
    }
    let quoted: Vec<String> = words.iter().map(|w| format!("`{w}`")).collect();
    let both = match quoted.as_slice() {
        [a, b] => format!("both {a} and {b}"),
        [rest @ .., last] => format!("all of {} and {last}", rest.join(", ")),
        [] => unreachable!("two words at least"),
    };
    let expression = asked_for.written().unwrap_or_default();
    let or_words = words.join(" or ");
    let or_form = super::respelled(Some(&or_words), &super::beside_the_word(child))
        .unwrap_or_else(|| or_words.clone());
    Ok(Some(format!(
        "nothing `{}` relates to is {both}, so `{expression}` keeps none: `{or_form}` lists {}",
        Diagnostic::quote(&parent.command().name()),
        if words.len() == 2 { "either" } else { "any" },
    )))
}

/// A PAIR EXPRESSION DECIDED FALSE (unit TT1), in the family of the empty
/// `and`: "nothing `mod("amdgpu")` relates to is `has and not refs`, so `has
/// and not refs` keeps none: `"amdgpu_device_init"` alone lists what it
/// relates to".  Said of a line decided on the pair whose expression is not
/// positive words joined by `and` (that is [`empty_and`]'s), only on an
/// empty answer whose pairs were all decided (no undecided pair was said),
/// and only when the child with no word was checked to find a row: one read
/// from the parent's rows, bounded at one row, over every relationship.
pub(super) async fn decided_false(
    child: &Rc<Statement>,
    parent: &Rc<Statement>,
    asked_for: &Relationship,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    let Some(pair) = child.edge_expr().pair() else {
        return Ok(None);
    };
    if words_joined_by_and(pair.ast()).is_some() {
        return Ok(None);
    }
    let Some(alone) = super::respelled(None, &super::beside_the_word(child)) else {
        return Ok(None);
    };
    let Some(from) = rows_to_read_from(parent, child, ctx, cfg).await? else {
        return Ok(None);
    };
    if !finds_a_row(parent, child, &from, Edge::ALL, ctx, cfg).await? {
        return Ok(None);
    }
    let expression = asked_for.written().unwrap_or_default();
    Ok(Some(format!(
        "nothing `{}` relates to is `{expression}`, so `{expression}` keeps none: `{alone}` \
         alone lists what it relates to",
        Diagnostic::quote(&parent.command().name()),
    )))
}

/// WHETHER THE PARENT'S ROWS `from` RELATE TO THE CHILD BY `edge` AT ALL,
/// by one row found (a read cut before it found one has found nothing).
/// Read from the narrow side (the placement law): where the child's probe
/// read it whole, from the child's rows to their parents among `from`;
/// otherwise from `from` to the child's words.
async fn finds_a_row(
    parent: &Rc<Statement>,
    child: &Rc<Statement>,
    from: &Operand<SymbolInstanceId>,
    edge: Edge,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<bool> {
    let mut one = ctx.eph.clone();
    one.set_read_cap(1);
    let found = match (ctx.probes.resolved(statement_key(child)), from.whole()) {
        (Some(children), Some(parents)) => {
            related_within(
                Asked::Parent,
                parent,
                &Operand::Whole(children.clone()),
                edge,
                vec![],
                Drivers::Things {
                    by_symbol: child.stands_for_symbols(),
                },
                Some(parents),
                &one,
                cfg,
            )
            .await?
        }
        _ => {
            let Some(own) = predicate(child) else {
                return Ok(false);
            };
            related(
                Asked::Child,
                child,
                from,
                edge,
                vec![own.filter().clone()],
                Drivers::Things {
                    by_symbol: parent.stands_for_symbols(),
                },
                &one,
                cfg,
            )
            .await?
        }
    };
    Ok(!found.is_empty())
}

/// The words of an expression that is positive words joined by `and`
/// (`calls and writes`), in the order written; `None` for any other.
fn words_joined_by_and(ast: &index::edge::EdgeAst) -> Option<Vec<index::edge::EdgeAtom>> {
    use index::edge::EdgeAst;
    match ast {
        EdgeAst::Atom(atom) => Some(vec![*atom]),
        EdgeAst::And(a, b) => {
            let mut words = words_joined_by_and(a)?;
            words.extend(words_joined_by_and(b)?);
            Some(words)
        }
        _ => None,
    }
}
