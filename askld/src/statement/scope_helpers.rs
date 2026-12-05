use crate::execution_context::{statement_key, ExecutionContext};
use crate::hierarchy::Hierarchy;
use index::db_diesel::{CompositeFilter, NodePredicate, Operand, ScopeContext, Selection};
use index::db_diesel::{FamilyDemand, FamilyDemands, TraversalMode};
use index::edge::Edge;
use index::symbols::SymbolInstanceId;

use super::{Role, Statement};

/// An **echo**: a substatement that can never originate selection data of its
/// own, only display what a neighbour already found.  Structurally that is an
/// optional unit verb (`{}`, `{{…}}`) whose whole subtree is optional
/// statements, so no descendant could have originated data either.
///
/// A bare `{}` (an optional UnitVerb) can acquire a selection in two ways:
///
/// 1. **Top-down echo** — an ancestor in the core above derived data
///    downward through optional intermediaries.  Including this in the parent
///    merge would feed the parent's own data back to it, diluting
///    constraints.
///
/// 2. **Bottom-up signal** — a descendant in the core (e.g. a NameSelector)
///    originated data that propagated upward through optional intermediaries.
///    This is real constraining data that the parent needs.
///
/// We distinguish the two structurally: if every descendant is an optional
/// statement, no node below could have originated data, so any selection is
/// necessarily a top-down echo (case 1).  If a descendant in the core exists,
/// real data could have flowed up (case 2) — not an echo.
///
/// A direct-children check (`child.children().all(optional)`) is
/// insufficient because the core is not closed downward: a statement can be an
/// optional statement while having a child in the core of its own (`func { "b"
/// }`: one name, so `func` bridges nothing).  So an optional grandchild may
/// still carry data from a great-grandchild in the core.  We therefore recurse
/// the full subtree.
///
/// Three rules turn on this one predicate and must agree: exclusion from the
/// bottom-up parent merge, whether a scope builder may defer its eager
/// neighbourhood query, and — see `stage_read` — whether a neighbour may be
/// handed budget-truncated rows.
pub(super) fn is_echo(stmt: &Statement) -> bool {
    stmt.get_state().role == Role::Optional
        && stmt.command().is_unit()
        && all_descendants_optional(stmt)
}

/// A statement that will originate selection data of its own — a non-unit
/// selector, or a subtree containing one.  The complement of [`is_echo`].
/// Both scope builders defer an eager neighbourhood query only when the other
/// side originates data (it will carry the relationship edges itself); an echo
/// needs the eager query to materialise what it shows.
pub(super) fn originates_data(stmt: &Statement) -> bool {
    !is_echo(stmt)
}

/// The second budget gate: a `Scope` on either side drops the budget.
///
/// A composition-driven scope (`A { B }`) means the statement's own
/// neighbourhood rows feed a Rust-side intersection, and truncating below
/// the resolved set would drop valid results (see
/// [`ScopeContext::is_scope`]).  `Absent`, `Deferred` and `Unscoped` are
/// display-only neighbourhoods, safe to bound.
pub(super) fn either_side_scoped(
    parent_scope: &ScopeContext,
    children_scope: &ScopeContext,
) -> bool {
    parent_scope.is_scope() || children_scope.is_scope()
}

fn all_descendants_optional(stmt: &Statement) -> bool {
    stmt.children()
        .all(|child| child.get_state().role == Role::Optional && all_descendants_optional(&child))
}

/// Whether a neighbour bound into a scope by its rows is ALL of its side.
///
/// A CUT NEIGHBOUR'S ROWS ARE PART OF ITS SIDE.  They are some of the rows
/// the neighbour means, so a family read against them is silent about the
/// rest, and the scope says so (`whole_side: false`): the family then speaks
/// for the ids bound and no further.  The ids are still bound.  This is what
/// `Statement::notify` already does on the child-to-parent edge, whose scope
/// is the participants of one notification, cut or not, with `whole_side:
/// false`.  Both scope builders ask this one question.
fn rows_are_whole_side(neighbour: &Selection) -> bool {
    !neighbour.cut()
}

/// The ids a neighbour is bound into a scope by: its rows, in their order.
/// A cut neighbour's are bound as well ([`rows_are_whole_side`] says the
/// scope then covers part of its side), which is why both scope builders
/// take them from here.
fn bound_rows(neighbour: &Selection) -> Vec<SymbolInstanceId> {
    match neighbour.instance_ids() {
        Operand::Whole(rows) => rows.into_ids(),
        Operand::Cut(rows) => rows.legacy_cut_ids().to_vec(),
    }
}

/// AN EDGE TO AN OPTIONAL STATEMENT IS READ ONCE, BY THE OPTIONAL STATEMENT
/// (unit O1c), with the switch [`ExecutionContext::compile_core`] on.
///
/// An optional statement is read last, from its neighbour's final rows
/// ([`super::optional`]), and its read holds its family toward that
/// neighbour, bound by those rows: the references and the containment
/// between the two, which is where the answer's explicit edges between them
/// come from.  So a statement next to an optional statement that is not read
/// yet does not read its own family toward it: the core does
/// not read toward its optional neighbours, and an optional statement does
/// not read toward the optional statements read after it.  What it would
/// have read is the same references and containment seen from the other
/// end, bound by a superset of the optional statement's rows (its probe) or
/// by nothing.  No one else reads it either: an optional statement never
/// narrows its neighbour, and the answer's edges come from the optional
/// statement's families and from what the index finds between the answer's
/// nodes.  So the side is `Absent`, as one with no statement on it: neither
/// its references nor its containment are read (a `Deferred` side still
/// reads its containment).
///
/// With the switch off the worklist derives every optional statement and
/// reads both ends, as before.
fn read_later(neighbour: &Statement, ctx: &ExecutionContext) -> bool {
    ctx.compile_core
        && neighbour.get_state().role == Role::Optional
        && (!neighbour.is_computed(ctx) || neighbour.get_selection(ctx).is_none())
}

/// Build scope context for the parent side of a statement's parent query.
/// If the parent already has a selection, use its instance IDs (the whole
/// side unless the parent is cut, see [`rows_are_whole_side`]).
/// If no parent exists, return `Absent`.
/// An optional parent not read yet reads the edge itself ([`read_later`]):
/// `Absent`.
/// If the parent hasn't been selected yet, fall back to mixin-based scoping.
pub(super) fn build_parent_scope(statement: &Statement, ctx: &ExecutionContext) -> ScopeContext {
    match statement.parent().and_then(|p| p.upgrade()) {
        Some(parent) if read_later(&parent, ctx) => ScopeContext::Absent,
        Some(parent) => {
            // What a compiled core kept of the parent, before it is installed
            // as the parent's selection (unit A4c; never with the switch off).
            if let Some(kept) = ctx.compiled.kept_of(statement_key(&parent)) {
                return ScopeContext::Scope {
                    ids: kept.ids.clone(),
                    filter: None,
                    whole_side: !kept.lower_bound,
                };
            }
            if parent.is_computed(ctx) {
                match parent.get_selection(ctx) {
                    Some(sel) => ScopeContext::Scope {
                        ids: bound_rows(&sel),
                        filter: None,
                        whole_side: rows_are_whole_side(&sel),
                    },
                    // None = parent has no opinion (filter-only, unit, or no selectors).
                    // Run unscoped — the parent is transparent.
                    None => ScopeContext::Unscoped,
                }
            } else {
                // Parent not yet computed but probe-resolved: its exact (or
                // composition-exact) instance set is already known — scope
                // by ids, skipping the condition the index would otherwise
                // have to materialise.
                if let Some(ids) = ctx
                    .probes
                    .resolved(crate::execution_context::statement_key(&parent))
                {
                    return ScopeContext::Scope {
                        ids: ids.ids().to_vec(),
                        filter: None,
                        whole_side: true,
                    };
                }
                // Parent not yet computed — fall back to filter-based scoping.
                //
                // ONE symmetric rule for both scope builders: materialise your
                // neighbour-facing list iff the neighbour is computed or
                // conditioned; otherwise DEFER iff your own statement is
                // conditioned (the neighbour's opposite, scoped-by-your-
                // condition query covers the edge) and the neighbour
                // originates data; if both sides are bare, this (child) side
                // materialises unscoped — someone must.
                match parent.predicate().scope_condition().cloned() {
                    Some(f) => ScopeContext::Scope {
                        ids: vec![],
                        filter: Some(f),
                        whole_side: true,
                    },
                    None => {
                        let self_conditioned = statement.predicate().scope_condition().is_some();
                        if self_conditioned && originates_data(&parent) {
                            // The parent's children-side query is scoped by
                            // THIS statement's condition and covers the edge;
                            // the evidence union accepts it from that side.
                            ScopeContext::Deferred
                        } else {
                            ScopeContext::Unscoped
                        }
                    }
                }
            }
        }
        // Root-level, or a drawn statement (`forced`), which is selected by
        // itself: there is no statement above, so nothing reads this
        // family.  `constrain_by_parent` needs a parent to constrain against
        // and `constrain_by_child` reads the CHILD's parents, not its own; the
        // display path rediscovers any edge between two answer nodes through
        // `find_edges_between`, and a drawn line is drawn at assembly, not
        // queried.  This mirrors
        // `build_children_scope`, which has always returned `Absent` when a
        // statement has no children.
        None => ScopeContext::Absent,
    }
}

/// Build scope context for the children side of a statement's children query.
/// Collects instance IDs from already-selected children + filters from unselected children.
/// If no children exist, return `Absent`.  An optional child not read yet
/// reads the edge itself ([`read_later`]) and is left out of the scope; when
/// every child is such, the side is `Absent`.
pub(super) fn build_children_scope(statement: &Statement, ctx: &ExecutionContext) -> ScopeContext {
    let mut any_read_now = false;
    let mut has_children = false;
    let mut any_transparent = false;
    let mut any_display_uncomputed = false;
    let mut any_probe_resolved = false;
    // A child that puts neither rows nor a predicate into the scope, or only
    // part of its rows (it is cut, see [`rows_are_whole_side`]): the family
    // read against the scope then says nothing about the rest.
    let mut any_left_out = false;
    let mut selected_ids: Vec<SymbolInstanceId> = Vec::new();
    let mut unselected_filters: Vec<CompositeFilter> = Vec::new();

    for child in statement.children() {
        has_children = true;
        if read_later(&child, ctx) {
            // Its own read holds the edge; the family here speaks for the
            // other children only.
            any_left_out = true;
            continue;
        }
        any_read_now = true;
        // What a compiled core kept of the child, before it is installed as
        // the child's selection (unit A4c; never with the switch off).
        if let Some(kept) = ctx.compiled.kept_of(statement_key(&child)) {
            // An empty one still forces the Scope branch, as an empty
            // probe-resolved set does: it means "this child has no row".
            any_probe_resolved = true;
            any_left_out |= kept.lower_bound;
            selected_ids.extend(kept.ids.iter().copied());
            continue;
        }
        if child.is_computed(ctx) {
            match child.get_selection(ctx) {
                Some(sel) => {
                    any_left_out |= !rows_are_whole_side(&sel);
                    selected_ids.extend(bound_rows(&sel));
                }
                None => {
                    any_transparent = true;
                    any_left_out = true;
                }
            }
        } else {
            if !originates_data(&child) {
                any_display_uncomputed = true;
            }
            // A probe-resolved child contributes its exact id set instead
            // of a condition the index would have to materialise.  An
            // EMPTY resolved set still forces the Scope branch below — it
            // means "this child matches nothing", exactly like its
            // condition resolving to an empty scope, never Unscoped.
            if let Some(ids) = ctx
                .probes
                .resolved(crate::execution_context::statement_key(&child))
            {
                any_probe_resolved = true;
                selected_ids.extend(ids.ids().iter().copied());
            } else if let Some(f) = child.predicate().scope_condition() {
                unselected_filters.push(f.filter().clone());
            } else {
                any_left_out = true;
            }
        }
    }

    if !has_children {
        return ScopeContext::Absent;
    }
    if !any_read_now {
        return ScopeContext::Absent;
    }

    let combined_filter = if unselected_filters.is_empty() {
        None
    } else {
        Some(NodePredicate::new(CompositeFilter::or(unselected_filters)))
    };

    if selected_ids.is_empty() && combined_filter.is_none() && !any_probe_resolved {
        if any_transparent || any_display_uncomputed {
            // An optional or unit child ("show my children") or a
            // computed-transparent one contributes no selection of its own —
            // the eager unscoped neighbourhood query is what materialises the
            // display edges.
            ScopeContext::Unscoped
        } else {
            // Every filter-less child (if any) is a data-originating statement
            // that will compute its own selection and relationship edges —
            // DEFER the eager neighbourhood; constraints accept either
            // side's edge evidence and the graph renders the relationship from
            // the computed side.  This is what stops a broad container
            // (`mod("x") { func { … } }`) from materialising millions of edge
            // rows it then throws away.  (No children at all was returned as
            // `Absent` above.)
            ScopeContext::Deferred
        }
    } else {
        ScopeContext::Scope {
            ids: selected_ids,
            filter: combined_filter,
            whole_side: !any_left_out,
        }
    }
}

/// Which neighbourhood families each side of `statement` can actually feed.
///
/// `constrain_by_parent`/`constrain_by_child` consult the REFS families only
/// when the relationship carries REFS, and the containment families only when
/// it carries HAS.  So `mod("x") { has func }` never reads a REFS family, and
/// fetching one is work whose every row is discarded -- 10.9 s of it for
/// `mod("amdgpu") { has func }` on the real index.
///
/// A side with no statement is left demanding everything; `ScopeContext::
/// Absent` already suppresses it, and saying so twice would only invite the
/// two rules to disagree.
///
/// Display is unaffected: an edge between two nodes that are both in the
/// answer is rediscovered by `find_edges_between` / `find_has_edges_between`,
/// which ask about the answer rather than about a neighbourhood.
pub(super) fn build_family_demands(statement: &Statement) -> FamilyDemands {
    let parent = match statement.parent().and_then(|p| p.upgrade()) {
        // `relationship_type` describes THIS statement's edge to its parent,
        // which is the same edge `constrain_by_child` uses when it reads this
        // statement's parents families from the other end.
        Some(_) => FamilyDemand::of(statement.edge_expr().row_test()),
        None => FamilyDemand::both(),
    };
    let mut children_rel: Option<Edge> = None;
    // The one mode every child lists under, if they are all echoes.  An echo
    // lists exactly what its mode admits (`derive_from_parent` reads under
    // the same filter), so the family it reads need hold nothing else.  A
    // child with a predicate of its own is found behind a fold and needs the
    // whole family as evidence; so does `unnest`, which has no filter.
    let mut listing: Option<Option<TraversalMode>> = None;
    for child in statement.children() {
        children_rel = Some(match children_rel {
            None => child.edge_expr().row_test(),
            Some(acc) => acc | child.edge_expr().row_test(),
        });
        let mode = match child.listing_mode() {
            TraversalMode::Unnest => None,
            mode if is_echo(&child) => Some(mode),
            _ => None,
        };
        listing = Some(match listing {
            None => mode,
            Some(acc) if acc == mode => acc,
            Some(_) => None,
        });
    }
    let children = match children_rel {
        Some(rel) => FamilyDemand {
            listing: listing.flatten(),
            ..FamilyDemand::of(rel)
        },
        None => FamilyDemand::both(),
    };
    FamilyDemands { parent, children }
}

#[cfg(test)]
mod tests {
    use super::{build_children_scope, build_parent_scope};
    use crate::execution_context::ExecutionContext;
    use crate::hierarchy::Hierarchy;
    use crate::statement::Statement;
    use crate::test_util::{get_shared_index, TEST_INPUT_ESCALATION};
    use index::db_diesel::ScopeContext;
    use std::rc::Rc;

    /// The statement whose text (with its block) is `text`.
    fn find(stmt: &Rc<Statement>, text: &str) -> Option<Rc<Statement>> {
        for child in stmt.children() {
            if child.command().span().as_pest_span().as_str().trim() == text {
                return Some(child);
            }
            if let Some(found) = find(&child, text) {
                return Some(found);
            }
        }
        None
    }

    /// `None` when the scope binds nothing (the neighbour's ids are not in it).
    fn whole_side(scope: &ScopeContext) -> Option<bool> {
        match scope {
            ScopeContext::Scope { whole_side, .. } => Some(*whole_side),
            _ => None,
        }
    }

    /// Runs `mod("modx") { func { <leaf> } }` at `read_cap` (0 disables it)
    /// and returns, once the query has settled: whether `func` is cut,
    /// whether the leaf is cut, `func`'s children scope (the leaf bound) and
    /// the leaf's parent scope (`func` bound).
    ///
    /// Not a `run_query*` funnel: the scopes are asked of the statement tree
    /// and the context the funnels do not hand back.
    fn settled_scopes(
        leaf: &str,
        read_cap: usize,
        compile_core: bool,
    ) -> (bool, bool, ScopeContext, ScopeContext) {
        let middle_text = format!("func {{ {leaf} }}");
        let query = format!("mod(\"modx\") {{ {middle_text} }}");
        let mut rt = tokio::runtime::Runtime::new().unwrap();
        tokio::task::LocalSet::new().block_on(&mut rt, async {
            let index = get_shared_index(TEST_INPUT_ESCALATION).await;
            let roots = index.load_root_layers().await.unwrap();
            let cfg = crate::cfg::ControlFlowGraph::from_symbols(index);
            let ast = crate::parser::parse(&query).unwrap();
            let mut ctx = ExecutionContext::new(roots);
            ctx.probe_cap = read_cap;
            ctx.eph.set_read_cap(read_cap);
            ctx.compile_core = compile_core;
            ast.execute(&mut ctx, &cfg).await.unwrap();
            let middle = find(&ast, &middle_text).expect("func");
            let leaf = find(&ast, leaf).expect("leaf");
            let cut = |s: &Rc<Statement>| s.get_selection(&ctx).expect("a selection").cut();
            (
                cut(&middle),
                cut(&leaf),
                build_children_scope(&middle, &ctx),
                build_parent_scope(&leaf, &ctx),
            )
        })
    }

    /// A CUT NEIGHBOUR'S IDS ARE BOUND AS PART OF ITS SIDE.  They are some of
    /// the rows the neighbour means, so a family read against them is silent
    /// about the rest; the scope says so (`whole_side: false`), on the parent
    /// side and on the children side alike.  A whole neighbour's ids are its
    /// side.
    ///
    /// At a cap of 3, `func` (what modx holds or refers to) and `g"in_*"` (ten
    /// functions) are both cut.  Uncapped, `func { g"lo*" }` settles whole and
    /// not empty (`in_1` calls `lock`), so both are bound by their rows.
    ///
    /// Pinned to the worklist, whose cut reads it needs (goes with the
    /// worklist, unit A7); the compiled core is checked in the next test.
    #[test]
    fn a_cut_neighbour_is_bound_as_part_of_its_side() {
        let (middle_cut, leaf_cut, children, parent) = settled_scopes(r#"g"in_*""#, 3, false);
        assert!(
            middle_cut && leaf_cut,
            "premise: both are cut at a cap of 3"
        );
        assert_eq!(whole_side(&children), Some(false), "a cut child");
        assert_eq!(whole_side(&parent), Some(false), "a cut parent");

        let (middle_cut, leaf_cut, children, parent) = settled_scopes(r#"g"lo*""#, 0, false);
        assert!(!middle_cut && !leaf_cut, "premise: nothing is cut uncapped");
        assert_eq!(whole_side(&children), Some(true), "a whole child");
        assert_eq!(whole_side(&parent), Some(true), "a whole parent");
    }

    /// The compiled core (the default since unit A6) reads the same core at
    /// a cap of 3 within its walk budget: neither statement is cut, and each
    /// is bound by what the compiled read kept, its whole side.
    #[test]
    fn a_compiled_core_binds_its_neighbours_whole_at_a_small_cap() {
        let (middle_cut, leaf_cut, children, parent) = settled_scopes(r#"g"in_*""#, 3, true);
        assert!(!middle_cut && !leaf_cut, "neither is cut");
        assert_eq!(whole_side(&children), Some(true), "a whole child");
        assert_eq!(whole_side(&parent), Some(true), "a whole parent");
    }
}
