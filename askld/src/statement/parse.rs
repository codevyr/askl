use crate::command::LabeledStatements;
use crate::execution_state::{
    DependencyKind, DependencyRole, StatementDependency, StatementDependent,
};
use crate::hierarchy::Hierarchy;
use crate::parser::Rule;
use crate::parser_context::ParserContext;
use crate::scope::{build_scope, EmptyScope, Scope};
use crate::span::Span;
use crate::verb::{build_compound_filter, Term};
use pest::error::Error;
use std::collections::HashMap;
use std::rc::Rc;

use super::{ChildKind, Statement};

pub fn build_statement<'a>(
    ctx: Rc<ParserContext>,
    pair: pest::iterators::Pair<Rule>,
) -> Result<Rc<Statement>, Error<Rule>> {
    crate::parser::refuse_too_many_terms(&pair)?;
    let statement_span = Span::from_pest(pair.as_span(), ctx.source());
    let mut iter = pair.into_inner();
    let top_level = ctx.is_top_level_block();
    let sub_ctx = ParserContext::derive(ctx, statement_span.clone());
    let mut scope: Rc<dyn Scope> = Rc::new(EmptyScope::new());

    let mut last_verb_end: Option<usize> = None;
    let mut scope_has_real_children = false;
    // Where this statement wrote its relationship, if it has.
    let mut relationship: Option<pest::Span> = None;
    let text = |span: &pest::Span| span.as_str().trim().to_string();

    for pair in iter.by_ref() {
        match pair.as_rule() {
            Rule::compound_filter => {
                last_verb_end = Some(pair.as_span().end());
                let term_span = pair.as_span();
                let term = build_compound_filter(sub_ctx.clone(), pair)?;
                // A STATEMENT SAYS ITS RELATIONSHIP ONCE, WHEREVER IT SAYS
                // IT.  Like every other term, a relationship word acts on
                // the statement it is written in, so its place among the
                // terms means nothing: `calls func { … }` is `func calls
                // { … }`.  Two of them used to run as the second alone;
                // what the two mean together is either, and that is spelled
                // `or` (as two type words are: `macro or func`).
                if term == Term::Relationship {
                    if let Some(first) = &relationship {
                        return Err(Error::new_from_span(
                            pest::error::ErrorVariant::CustomError {
                                message: format!(
                                    "join relationship words with `or`: `{} or {}`",
                                    text(first),
                                    text(&term_span)
                                ),
                            },
                            term_span,
                        ));
                    }
                    relationship = Some(term_span);
                }
            }
            Rule::scope => {
                scope_has_real_children = pair.clone().into_inner().next().is_some();
                // The statements of the braces relate to this one as this
                // statement says, or as was carried to it
                // (`ParserContext::braces_relationship`).
                scope = build_scope(sub_ctx.clone(), pair)?;
                // Discard ghost children from layer scope — ops already collected
                if sub_ctx.get_eph_ops().is_some() {
                    scope = Rc::new(EmptyScope::new());
                }
                break;
            }
            _ => Err(Error::new_from_span(
                pest::error::ErrorVariant::ParsingError {
                    positives: vec![Rule::compound_filter, Rule::scope],
                    negatives: vec![pair.as_rule()],
                },
                pair.as_span(),
            ))?,
        }
    }

    if let Some(pair) = iter.next() {
        return Err(Error::new_from_span(
            pest::error::ErrorVariant::CustomError {
                message: format!("Unexpected token after scope: {}", pair),
            },
            pair.as_span(),
        ));
    }

    // One statement says its type once.  An inherited type is replaced
    // silently -- that is the cascade -- but a type word replacing another
    // type word of the same statement used to drop the earlier one without a
    // word: `macro func` ran as `func`.  (A preamble's verbs live on the global
    // context, where a later directive replacing an earlier one is the
    // design; this command is not theirs.)
    if !sub_ctx.redirects_to_global() {
        if let Some((replaced, replacing)) = sub_ctx.said_twice() {
            let source = sub_ctx.source();
            let text = |r: (usize, usize)| source[r.0..r.1].trim().to_string();
            let (old, new) = (text(replaced), text(replacing));
            let span = pest::Span::new(source.as_str(), replacing.0, replacing.1)
                .expect("a verb's span lies inside the query");
            return Err(Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: format!(
                        "`{new}` replaces `{old}`, written before it in the same statement. \
                         Keep one of them, or join them with `or` to accept either: \
                         `{old} or {new}`."
                    ),
                },
                span,
            ));
        }
    }

    // `forced` makes the statement a drawn child: the line from its parent
    // is the query's.  A top-level statement has no parent to draw from.
    let kind = match sub_ctx.forced() {
        None => ChildKind::Plain,
        Some((_, place)) if top_level => {
            return Err(Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: "`forced` draws a line from its parent, and a top-level \
                              statement has none: write it inside the braces of the \
                              statement to draw from (`\"p\" { forced \"x\" }`)"
                        .to_string(),
                },
                place.as_pest_span(),
            ));
        }
        Some((line, _)) => ChildKind::Drawn(line),
    };

    // The statement's relationship to its parent is its block's, in the
    // record beside the command.
    let (mut command, context) = sub_ctx.command(statement_span.clone());
    if scope_has_real_children {
        if let Some(end) = last_verb_end {
            command.set_verb_span(statement_span.sub_span(statement_span.start(), end));
        }
    }
    let mode = command.traversal_mode();
    let statement = Statement::new_full(command, context, scope.clone(), mode, kind);
    scope.set_parent(Rc::downgrade(&statement));

    Ok(statement)
}

pub fn build_empty_statement(ctx: Rc<ParserContext>, span: Span) -> Rc<Statement> {
    let scope: Rc<dyn Scope> = Rc::new(EmptyScope::new());
    let sub_ctx = ParserContext::derive(ctx.clone(), span.clone());
    // The empty braces' one statement relates to their owner as the owner
    // said (`has { }` is containment), in the record of its block.
    let (command, context) = sub_ctx.command(span);
    let statement = Statement::new(command, context, scope.clone());
    scope.set_parent(Rc::downgrade(&statement));
    return statement;
}

pub fn build_dependency_graph(
    statement: Rc<Statement>,
    labeled_statements_map: &LabeledStatements,
    tree_of: &HashMap<*const Statement, usize>,
) -> Result<(), pest::error::Error<Rule>> {
    let mut state = statement.get_state_mut();
    if let Some(parent) = statement.parent().and_then(|p| p.upgrade()) {
        // Add a parent as a dependent
        state.dependents.push(StatementDependent::new(
            parent.clone(),
            DependencyRole::Parent,
        ));
    }

    for child in statement.children() {
        state.dependents.push(StatementDependent::new(
            child.clone(),
            DependencyRole::Child,
        ));

        // Add ourself as a dependency to the child
        let child_dep_kind = if child
            .command()
            .selectors()
            .any(|s| s.dependency_kind(DependencyRole::Child) == DependencyKind::Necessary)
        {
            DependencyKind::Necessary
        } else {
            DependencyKind::Sufficient
        };

        child
            .get_state_mut()
            .dependencies
            .push(StatementDependency::new_with_kind(
                statement.clone(),
                DependencyRole::Child,
                child_dep_kind,
            ));
    }

    // For every user verb, add current statement as dependent to the labeled statements
    for user in statement.command().selectors() {
        let Some(label) = user.get_label() else {
            continue;
        };
        let labeled_statements =
            if let Some(labeled_statements) = labeled_statements_map.get_statements(&label) {
                labeled_statements
            } else {
                return Err(Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!("Label '{}' not found for user selector", label),
                    },
                    user.span(),
                ));
            };

        for labeled_statement in labeled_statements {
            labeled_statement
                .get_state_mut()
                .dependents
                .push(StatementDependent::new_user(
                    statement.clone(),
                    label.as_str(),
                ));

            // Add ourself as a dependency to the labeled statement
            state.dependencies.push(StatementDependency::new_with_kind(
                labeled_statement.clone(),
                DependencyRole::User,
                user.dependency_kind(DependencyRole::User),
            ));
        }
    }

    // Labels referenced from inside layer-creating verbs
    // (e.g. `ephemeral_instance(symbol="@foo", …)` inside `layer { … }`).
    // The verb itself isn't a user-selector — its label reference is
    // buried inside its arguments — so it doesn't get picked up by the
    // selector iteration above.  Surface them as `PreSeedLabel` edges
    // so (a) the label name travels with the edge and `compute_roots`
    // can resolve it from the dependency's completed selection without
    // needing the `labeled_statements` map at execution time, and
    // (b) the budget gate in `stage_read` sees that the labelled
    // statement's selection is consumed.
    //
    // We use `PreSeedLabel`, not `User`, because the notification path
    // (`run_worklist` → `derive_from_provider`) is a no-op for
    // layer-using statements (their selection is already determined by
    // `compute_selected` once the layer materialises).  `User` would
    // fire pointless notifications.  `PreSeedLabel` is the right
    // semantic name for "bring this label's IDs from an earlier tree."
    for label in statement.command().layer_label_refs() {
        let labeled_statements =
            if let Some(labeled_statements) = labeled_statements_map.get_statements(&label) {
                labeled_statements
            } else {
                return Err(Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!(
                            "Label '{}' not found for layer-creating verb argument",
                            label
                        ),
                    },
                    statement.command().span().as_pest_span(),
                ));
            };

        // Parse-time ordering rule: a layer's `@label` may only reference
        // a label defined by an EARLIER top-level statement.  Trees run
        // sequentially (M, P, R per tree), so an earlier tree's selection
        // is always complete when this tree materialises.  A same-tree or
        // forward reference would need a mid-phase read and is rejected
        // here instead — groundwork for per-statement materialisations.
        let ref_tree = tree_of.get(&Rc::as_ptr(&statement)).copied();
        for labeled_statement in labeled_statements {
            let def_tree = tree_of.get(&Rc::as_ptr(labeled_statement)).copied();
            let (Some(ref_tree), Some(def_tree)) = (ref_tree, def_tree) else {
                continue;
            };
            if def_tree == ref_tree {
                return Err(Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!(
                            "label '@{}' is defined in the same statement; a label may \
                             only reference an earlier statement — split with `;`",
                            label
                        ),
                    },
                    statement.command().span().as_pest_span(),
                ));
            }
            if def_tree > ref_tree {
                return Err(Error::new_from_span(
                    pest::error::ErrorVariant::CustomError {
                        message: format!(
                            "label '@{}' is defined in a later statement; a label may \
                             only reference an earlier statement",
                            label
                        ),
                    },
                    statement.command().span().as_pest_span(),
                ));
            }
        }

        let label_rc: Rc<str> = Rc::from(label.as_str());
        for labeled_statement in labeled_statements {
            // Dedupe: same (statement, label) pair shouldn't get
            // duplicate PreSeedLabel edges if two ephemeral verbs in
            // the same statement reference the same `@label`.
            let already_dep = state.dependencies.iter().any(|d| {
                matches!(
                    &d.dependency_role,
                    DependencyRole::PreSeedLabel(l) if l.as_ref() == label.as_str()
                ) && Rc::ptr_eq(&d.dependency, labeled_statement)
            });
            if already_dep {
                continue;
            }
            let role = DependencyRole::PreSeedLabel(label_rc.clone());
            labeled_statement
                .get_state_mut()
                .dependents
                .push(StatementDependent::new(statement.clone(), role.clone()));
            state.dependencies.push(StatementDependency::new_with_kind(
                labeled_statement.clone(),
                role,
                DependencyKind::Necessary,
            ));
        }
    }

    Ok(())
}
