//! Saying why: the notices about hiding (roadmap unit L2e, `DECISIONS.md`
//! §2 "Carrying").  NOTICES, NEVER REFUSALS: each says something true of the
//! query it ran, at most once per statement (or, for an `unhide`, once per
//! word), and none is said when it would be false.
//!
//!  7. A statement that came out empty because of hiding names the hiding
//!     that hid what it would find, and offers `unhide` on the statement
//!     (`"Sprintf" unhide`), and, where it reaches, the `context` form for
//!     its block ([`emptied_by_hiding`]).  Read only when the answer is empty
//!     and a hiding is in force.
//!  8. An `unhide` that reaches nothing: no `hide` comes before it in the
//!     order hiding words apply, or a bare `unhide` before it already shows
//!     everything, or what it selects is never what the hidings before it
//!     hide, as far as the words say ([`unhides_that_reach_nothing`]).
//!     Nothing is read.  Said at the top level too (roadmap unit L4b).
//!  9. A `hide` on a statement that cannot matter there, where the user
//!     plainly meant the braces: it hides nothing the statement would find
//!     ([`hide_that_cannot_matter`]).  One existence read, `LIMIT 1`.
//! 10. A general child lists a symbol that a named sibling hides differently
//!     below ([`listed_by_a_general_sibling`]).  Nothing is read: one
//!     intersection of answers in hand, as `8-siblings.md` §3b has it.

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use index::db_diesel::{CompositeFilter, Drivers, NodePredicate, ReadLimit};
use index::symbols::SymbolInstanceId;

use super::{answered_nothing, bound, ids_leaf, names_nothing, related, rows, Asked};
use crate::cfg::ControlFlowGraph;
use crate::diagnostic::Diagnostic;
use crate::execution_context::ExecutionContext;
use crate::hierarchy::Hierarchy;
use crate::span::Span;
use crate::statement::hidden::compile;
use crate::statement::{Role, Statement, StatementPredicate};
use crate::verb::{never_matches, Hiding, VerbClass};

/// Where a hiding word stands, seen from the statement it acts on.  The
/// words apply farther out first, then as written (`crate::statement::
/// hidden`): an `unhide` on the statement comes after everything its block
/// and the blocks farther out hide; a `context unhide` added to its block
/// comes after what is hidden farther out than the block, wherever it is
/// written among the lines of the block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Depth {
    /// The statement's own word.
    Own,
    /// A `context` line of the block the statement is written in.
    Block,
    /// A `context` line of a block farther out.
    Farther,
}

/// One hiding word in force for a statement, as written.
#[derive(Clone, Debug)]
pub(super) struct Written {
    pub(super) hiding: Hiding,
    place: Span,
    pub(super) depth: Depth,
}

impl Written {
    pub(super) fn is_hide(&self) -> bool {
        matches!(self.hiding, Hiding::Hide { .. })
    }

    /// The word as written: `hide(package("fmt"))`.
    fn text(&self) -> &str {
        self.place.as_str().trim()
    }

    /// What is in its parentheses, `package("fmt")`; `None` for a bare
    /// `unhide`.
    fn expression(&self) -> Option<&str> {
        let text = self.text();
        let open = text.find('(')?;
        let close = text.rfind(')')?;
        (open < close).then(|| text[open + 1..close].trim())
    }

    /// "`hide(package("fmt"))` (line 1)".
    pub(super) fn cited(&self) -> String {
        format!("`{}` (line {})", self.text(), self.place.line())
    }
}

/// The hiding words in force for `statement`, in the order they apply.
pub(super) fn written(statement: &Statement) -> Vec<Written> {
    let mut words = written_as_held(statement);
    words.sort_by_key(|w| (w.hiding.level(), w.hiding.at()));
    words
}

/// The hiding words in force for `statement`, as its command holds them.
fn written_as_held(statement: &Statement) -> Vec<Written> {
    let command = statement.command();
    let source = command.span().input();
    let inherited = command.inherited_hiding_terms().len();
    let braces = statement
        .written_parent()
        .map(|parent| parent.command().span().clone());
    command
        .hiding_terms()
        .iter()
        .enumerate()
        .filter_map(|(at, term)| {
            let hiding = term.hiding()?;
            let place = Span::from_pest(term.span(), source.clone());
            let depth = if at >= inherited {
                Depth::Own
            } else {
                match &braces {
                    Some(b) if place.start() < b.start() || place.end() > b.end() => Depth::Farther,
                    _ => Depth::Block,
                }
            };
            Some(Written {
                hiding,
                place,
                depth,
            })
        })
        .collect()
}

/// "a", "a and b", "a, b and c".
pub(super) fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// Names as the other notices name symbols: three, then "and N more", or
/// "and more" where the read that found them was cut.
fn named(names: &[String], at_least: bool) -> String {
    const SHOWN: usize = 3;
    let mut text = names
        .iter()
        .take(SHOWN)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > SHOWN || (at_least && !names.is_empty()) {
        if at_least {
            text.push_str(" and more");
        } else {
            text.push_str(&format!(" and {} more", names.len() - SHOWN));
        }
    }
    text
}

/// The words a statement wrote to say what it selects, without its hiding
/// words: `"main"` of `"main" hide(package("fmt")) { }`.  `None` for a
/// statement that wrote none.
fn selecting_words(statement: &Statement) -> Option<String> {
    let command = statement.command();
    let whole = command.span();
    let (mut start, mut end) = (usize::MAX, 0usize);
    for term in command.own_terms() {
        if term.is_unit() || term.class() == VerbClass::Hiding {
            continue;
        }
        let span = term.span();
        start = start.min(span.start());
        end = end.max(span.end());
    }
    (start < end).then(|| {
        whole
            .sub_span(start, end)
            .as_str()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    })
}

/// How a hiding notice quotes a statement: the words it selects with,
/// without its hiding words (`"main"` of `"main" hide(package("fmt"))`: the
/// notice says what a `hide` on it does, and names the `hide` beside it).
/// For this notice hiding words select nothing, so a statement that selects
/// with no word is a statement without words, and is named as
/// [`crate::command::Command::name`] names one: by its text as written, on
/// one line (`{ { } }`, and `hide("b") { }` -- never `hide("b")`, which is
/// what the notice names as the hide).
fn quoted_statement(statement: &Statement) -> String {
    selecting_words(statement)
        .unwrap_or_else(|| Diagnostic::quote(statement.command().span().as_str()))
}

/// Notice 7: the statement's answer is empty, and the hiding is why.
///
/// IT IS TRUE OR IT IS NOT SAID.  The statement is run again without its
/// hidden set, by the derive's own read from the rows its parent has (or,
/// at the top level, from a child in the core, or by itself), and it is said
/// only when that finds rows, and none of them is visible under the hidden
/// set: then the hiding left out every row the statement would otherwise
/// have had there.  OPEN (L2e): as for the other empty-answer notices, a
/// statement in braces is asked from its parent alone; a child of its own in
/// the core that has no rows at all keeps the notice from being said.
///
/// Which of several hidings hid them is told by one existence read per
/// hiding in force (`LIMIT 1`), each with the `unhide`s, compiled by the one
/// rule of the hidden set; a hiding none of them shows is not named.
///
/// Reads, all only when the answer is empty and a `hide` is in force: one
/// derive read (bounded as the derive is), one existence read, the names
/// (bounded), and one existence read per hiding when there are several.
pub(super) async fn emptied_by_hiding(
    statement: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    if !answered_nothing(statement, ctx) {
        return Ok(None);
    }
    let words = written(statement);
    let hides: Vec<&Written> = words.iter().filter(|w| w.is_hide()).collect();
    if hides.is_empty() {
        return Ok(None);
    }
    // What it asks for without its hidden set, and with it.
    let unhidden = StatementPredicate::of(statement.command(), Vec::new());
    let (Some(own), Some(with_hidden)) = (
        unhidden.for_notice().cloned(),
        statement.predicate().for_notice().cloned(),
    ) else {
        return Ok(None);
    };
    // A child in the core with no rows at all empties the statement whatever
    // is hidden.
    let core: Vec<Rc<Statement>> = statement
        .children()
        .filter(|child| child.get_state().role == Role::Required)
        .collect();
    if core.iter().any(|child| rows(child, ctx).is_none()) {
        return Ok(None);
    }
    let parent = statement.parent().and_then(|p| p.upgrade());
    // The rows it would have without its hidden set, from where its
    // neighbour's rows are.  The derive applies what of the predicate its
    // channel carries (types, exact names); the rows are those the whole
    // predicate matches, as the other notices take them.
    let derived = match (&parent, core.first()) {
        (Some(parent), _) => {
            let Some(from) = rows(parent, ctx) else {
                return Ok(None);
            };
            Some(
                related(
                    Asked::Child,
                    statement,
                    &from,
                    statement.edge_expr().row_test(),
                    vec![own.filter().clone()],
                    Drivers::Given {
                        by_symbol: parent.stands_for_symbols(),
                    },
                    &ctx.eph,
                    cfg,
                )
                .await?,
            )
        }
        (None, Some(child)) => {
            let from = rows(child, ctx).expect("checked above");
            Some(
                related(
                    Asked::Parent,
                    statement,
                    &from,
                    child.edge_expr().row_test(),
                    vec![own.filter().clone()],
                    Drivers::Given {
                        by_symbol: child.stands_for_symbols(),
                    },
                    &ctx.eph,
                    cfg,
                )
                .await?,
            )
        }
        (None, None) => None,
    };
    let (matched, at_least) = match derived {
        Some(derived) => {
            if derived.is_empty() {
                return Ok(None);
            }
            let matching =
                NodePredicate::and(vec![own.filter().clone(), ids_leaf(bound(&derived))]);
            (
                cfg.index.instances_matching(&matching, &ctx.eph).await?,
                derived.is_cut(),
            )
        }
        None => {
            let matched = cfg.index.instances_matching(&own, &ctx.eph).await?;
            let cut = ReadLimit::of(&ctx.eph).is_cut(matched.len());
            (matched, cut)
        }
    };
    let found: Vec<SymbolInstanceId> = matched.iter().map(|row| row.instance_id()).collect();
    if found.is_empty() {
        return Ok(None);
    }
    // Every row found is hidden, or the hiding is not why it is empty.
    let visible = NodePredicate::and(vec![with_hidden.filter().clone(), ids_leaf(&found)]);
    if cfg.index.has_symbol_matching(&visible, &ctx.eph).await? {
        return Ok(None);
    }

    // Which hidings hid them.
    let unhides: Vec<Hiding> = words
        .iter()
        .filter(|w| !w.is_hide())
        .map(|w| w.hiding.clone())
        .collect();
    let mut hid: Vec<&Written> = Vec::new();
    if hides.len() == 1 {
        hid.push(hides[0]);
    } else {
        for hide in &hides {
            let mut alone = vec![hide.hiding.clone()];
            alone.extend(unhides.iter().cloned());
            let visible = compile(alone);
            // Shown again by a bare `unhide` after it: it hides nothing.
            // (An empty conjunction is TRUE, and its `not` composes to no
            // test at all, which would call the hiding guilty.)
            if visible.is_empty() {
                continue;
            }
            let shown = CompositeFilter::and(visible);
            let hidden_by_it =
                NodePredicate::and(vec![ids_leaf(&found), CompositeFilter::not(shown)]);
            if cfg
                .index
                .has_symbol_matching(&hidden_by_it, &ctx.eph)
                .await?
            {
                hid.push(hide);
            }
        }
        if hid.is_empty() {
            hid = hides.clone();
        }
    }
    let names: Vec<String> = matched
        .into_iter()
        .map(|row| row.name)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let one = names.len() == 1 && !at_least;

    let who = listed(&hid.iter().map(|w| w.cited()).collect::<Vec<_>>());
    let them = if one { "it" } else { "them" };
    // A pair of braces that holds no statement (`"b" { }`, or braces with
    // only `context` lines) lists through a statement that wrote nothing:
    // it is named by the braces it stands in, and `unhide` is written there
    // as a statement (`"b" { unhide }`).
    let implied =
        selecting_words(statement).is_none() && statement.written_children().next().is_none();
    let parent = statement.written_parent();
    // Such braces are named as braces: they show nothing, and `unhide` is
    // written in them.
    let (subject, it) = match (&parent, implied) {
        (Some(parent), true) => (
            format!("the braces of `{}` show nothing", parent.command().name()),
            "they",
        ),
        _ => (format!("`{}` is empty", quoted_statement(statement)), "it"),
    };
    let mut message = format!(
        "{subject} because {who} {} what {it} would find: {}",
        if hid.len() == 1 { "hides" } else { "hide" },
        named(&names, at_least),
    );
    // `unhide` on the statement meets what its block and the blocks farther
    // out hide; a `context unhide` in its block, only what is hidden farther
    // out than the block.
    if hid.iter().all(|w| w.depth != Depth::Own) {
        if implied && parent.is_some() {
            message.push_str(&format!(
                ". Write `unhide` in them, as a statement, to find {them} here"
            ));
        } else {
            // The statement with `unhide`, as query text that runs in its
            // place -- never a shortened quote of it (roadmap unit L3): a
            // statement with braces is offered whole only when it is short
            // and on one line.
            let offer = match selecting_words(statement) {
                Some(words) => Some(format!("{words} unhide")),
                None => {
                    let text = statement.command().span().as_str().trim();
                    (!text.contains('\n') && text.chars().count() <= 48)
                        .then(|| format!("unhide {text}"))
                }
            };
            match offer {
                Some(offer) => message.push_str(&format!(
                    ". Write `unhide` on it (`{offer}`) to find {them} here"
                )),
                None => message.push_str(&format!(
                    ". Write `unhide` on it, in front of its braces, to find {them} here"
                )),
            }
            if let Some(parent) = &parent {
                if hid.iter().all(|w| w.depth == Depth::Farther) {
                    let what = match (hid.as_slice(), hid.first().and_then(|w| w.expression())) {
                        ([_], Some(e)) => format!("({e})"),
                        _ => String::new(),
                    };
                    message.push_str(&format!(
                        ", or `context unhide{what}` in the braces of `{}` for every \
                         statement there",
                        quoted_statement(parent)
                    ));
                }
            }
        }
    }
    Ok(Some(message))
}

/// Notice 8: every `unhide` of the query that shows nothing again, as far
/// as can be told without a read, as (where, what).  Once per word.
///
/// The words apply in order (`crate::statement::hidden`): an `unhide` can
/// show only what the `hide`s before it hide, from the last bare `unhide`
/// before it on (a bare `unhide` shows everything again).  When there is no
/// `hide` before it, it shows nothing: said as "no `hide` comes before it",
/// or, where a bare `unhide` stands between, as "`unhide` (line N) before it
/// already shows everything".  When there are some and the `unhide` names
/// what it shows, it reaches nothing when what it selects is never what any
/// of them hides: the engine's own static test of two predicates
/// ([`never_matches`]), which tells apart names, types, projects and
/// packages; anything it cannot decide is taken to meet.  The words before a
/// `context` word are the same for every statement of its block (farther-out
/// words and the earlier words of the block; a statement's own words come
/// after), so the first statement that sees a word decides for all.
pub(super) fn unhides_that_reach_nothing(statements: &[Rc<Statement>]) -> Vec<(Span, String)> {
    let mut said: Vec<(Span, String)> = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    for statement in statements {
        let words = written(statement);
        for (at, word) in words.iter().enumerate() {
            let Hiding::Unhide { shown, .. } = &word.hiding else {
                continue;
            };
            if !seen.insert(word.place.start()) {
                continue;
            }
            let before = &words[..at];
            let last_bare = before
                .iter()
                .rposition(|w| matches!(w.hiding, Hiding::Unhide { shown: None, .. }));
            let from = last_bare.map_or(0, |bare| bare + 1);
            let hides: Vec<&Written> = before[from..].iter().filter(|w| w.is_hide()).collect();
            let message = if hides.is_empty() {
                match last_bare.map(|bare| &before[bare]) {
                    Some(bare) => format!(
                        "{} shows nothing again: {} before it already shows everything",
                        word.cited(),
                        bare.cited()
                    ),
                    None => format!(
                        "{} shows nothing again: no `hide` comes before it",
                        word.cited()
                    ),
                }
            } else {
                let Some(shown) = shown else {
                    continue;
                };
                let meets = hides.iter().any(|hide| match hide.hiding.hides() {
                    Some(hidden) => {
                        never_matches(&CompositeFilter::and(vec![hidden.clone(), shown.clone()]))
                            .is_none()
                    }
                    None => true,
                });
                if meets {
                    continue;
                }
                format!(
                    "{} shows nothing again: what it selects is never what {} {}",
                    word.cited(),
                    listed(&hides.iter().map(|w| w.cited()).collect::<Vec<_>>()),
                    if hides.len() == 1 { "hides" } else { "hide" },
                )
            };
            said.push((word.place.clone(), message));
        }
    }
    said
}

/// Notice 9: a `hide` written on a statement with braces hides nothing the
/// statement would find, so it cannot matter there: a word on a statement
/// covers that statement alone, and what the user wrote it for is below.
///
/// OPEN (L2e): "cannot matter" is read as "hides nothing the statement's
/// own predicate, without its hidden set, matches anywhere": decided by the
/// engine's static test of the two predicates where it can tell, else by
/// one existence read (`LIMIT 1`, the class of the per-branch no-match
/// probe).  Asked only of a statement that writes its own `hide` AND has
/// braces, which is the shape of the mistake; a `hide` that removes rows
/// elsewhere but none the statement's neighbours would have reached is not
/// told (it could have mattered there).
pub(super) async fn hide_that_cannot_matter(
    statement: &Rc<Statement>,
    ctx: &ExecutionContext,
    cfg: &ControlFlowGraph,
) -> anyhow::Result<Option<String>> {
    if statement.written_children().next().is_none() {
        return Ok(None);
    }
    let words = written(statement);
    let own: Vec<&Written> = words
        .iter()
        .filter(|w| w.is_hide() && w.depth == Depth::Own)
        .collect();
    if own.is_empty() {
        return Ok(None);
    }
    let unhidden = StatementPredicate::of(statement.command(), Vec::new());
    let Some(asks) = unhidden.for_notice() else {
        return Ok(None);
    };
    for hide in own {
        let Some(hidden) = hide.hiding.hides() else {
            continue;
        };
        let both = CompositeFilter::and(vec![asks.filter().clone(), hidden.clone()]);
        let cannot = never_matches(&both).is_some()
            || !cfg
                .index
                .has_symbol_matching(&NodePredicate::new(both), &ctx.eph)
                .await?;
        if cannot {
            let who = quoted_statement(statement);
            // What is offered is the line itself, which runs where it is
            // put: in the braces, beside what they hold (roadmap unit L3).
            return Ok(Some(format!(
                "`{}` on `{who}` hides nothing `{who}` would find: a word on a statement \
                 covers that statement alone. To hide it in its braces, take it off `{who}` \
                 and write `context {}` on a line of them",
                hide.text(),
                hide.text(),
            )));
        }
    }
    Ok(None)
}

/// The `hide`s written on the `context` lines of `statement`'s braces, as
/// (identity, word): read from the record of a statement in them.
fn hidden_in_braces(statement: &Statement) -> Vec<(crate::statement::context::Identity, String)> {
    let span = statement.command().span();
    let Some(inside) = statement.written_children().next() else {
        return Vec::new();
    };
    inside
        .context()
        .hidden()
        .filter(|setting| {
            setting.place().start() >= span.start() && setting.place().end() <= span.end()
        })
        .map(|setting| {
            let text = setting.place().as_str().trim();
            let expression = match (text.find('('), text.rfind(')')) {
                (Some(open), Some(close)) if open < close => text[open + 1..close].trim(),
                _ => text,
            };
            (setting.identity(), expression.to_string())
        })
        .collect()
}

/// Notice 10: a general child (an optional statement with braces) lists a
/// symbol that a named sibling also selects, and the named sibling's braces
/// hide what the general child's do not.  Siblings are independent
/// (`DECISIONS.md` §2): the general child lists below that symbol what the
/// named one hid, and the answer draws it.  Said at the general child, once,
/// with the first named sibling it shares a symbol with.
///
/// OPEN (L2e): said only when the NAMED sibling hides more (what it hides is
/// then shown by the general one); a general child that hides more than its
/// named sibling defeats nothing.  Hidings are compared by what they are
/// (their identity), not by where they are written; `unhide`s are not
/// compared.  Top-level statements are not compared (siblings in braces
/// only).
///
/// OPEN (L4): "general" is a child whose words name nothing
/// ([`crate::statement::Statement::names_a_start`]), so a `some { … }` child
/// is one too: `some` makes it required, and it still lists what the
/// named sibling hid.
pub(super) fn listed_by_a_general_sibling(
    general: &Rc<Statement>,
    ctx: &ExecutionContext,
) -> Option<String> {
    if !names_nothing(general) || general.written_children().next().is_none() {
        return None;
    }
    let parent = general.parent()?.upgrade()?;
    let lists = general.get_selection(ctx)?;
    if lists.is_empty() {
        return None;
    }
    let listed_ids: HashSet<SymbolInstanceId> =
        bound(&lists.instance_ids()).iter().copied().collect();
    let generals: Vec<_> = hidden_in_braces(general)
        .into_iter()
        .map(|(identity, _)| identity)
        .collect();
    for named in parent.children() {
        if Rc::ptr_eq(&named, general) || names_nothing(&named) {
            continue;
        }
        let differs: Vec<String> = hidden_in_braces(&named)
            .into_iter()
            .filter(|(identity, _)| !generals.contains(identity))
            .map(|(_, expression)| format!("`{expression}`"))
            .collect();
        if differs.is_empty() {
            continue;
        }
        let Some(selects) = named.get_selection(ctx) else {
            continue;
        };
        let shared: HashSet<SymbolInstanceId> = bound(&selects.instance_ids())
            .iter()
            .copied()
            .filter(|id| listed_ids.contains(id))
            .collect();
        if shared.is_empty() {
            continue;
        }
        let names: BTreeSet<String> = lists
            .nodes
            .iter()
            .filter(|node| shared.contains(&SymbolInstanceId::new(node.symbol_instance.id)))
            .map(|node| node.symbol.name.clone())
            .collect();
        let names: Vec<String> = names.into_iter().collect();
        let words = quoted_statement(&named);
        let offer = not_of(&named)
            .map(|not| format!(": write `{not}` there"))
            .unwrap_or_default();
        return Some(format!(
            "{} {} also listed by `{}` (line {}), which does not hide {} as `{words}` does \
             in its braces{offer}",
            named_list(&names),
            if names.len() == 1 { "is" } else { "are" },
            general.command().name(),
            general.command().span().line(),
            differs.join(" or "),
        ));
    }
    None
}

/// What a sibling writes to leave out what `statement` selects: `not T` of
/// the one test it wrote, `not (T1 and T2)` of several.  WHAT A NOTICE OFFERS
/// IS A QUERY THAT RUNS: words side by side are a statement and no
/// expression, so they are joined with `and`, and a term that is itself an
/// expression (`func or data`) keeps parentheses of its own.  `None` when
/// the statement says what it selects with a word that is no test (a source,
/// a label use): then nothing is offered.
fn not_of(statement: &Statement) -> Option<String> {
    let mut tests = Vec::new();
    for term in statement.command().own_terms() {
        if term.is_unit() {
            continue;
        }
        match term.class() {
            VerbClass::Predicate if !term.is_source() => {
                let text = term.span().as_str().trim().to_string();
                tests.push(text);
            }
            VerbClass::Predicate => return None,
            VerbClass::Binding if term.as_selector().is_some() => return None,
            _ => {}
        }
    }
    match tests.as_slice() {
        [] => None,
        [one] if !one.contains(char::is_whitespace) => Some(format!("not {one}")),
        [one] => Some(format!("not ({one})")),
        several => {
            let joined: Vec<String> = several
                .iter()
                .map(|test| {
                    if test.contains(char::is_whitespace) {
                        format!("({test})")
                    } else {
                        test.clone()
                    }
                })
                .collect();
            Some(format!("not ({})", joined.join(" and ")))
        }
    }
}

/// "`a`", "`a` and `b`", "`a`, `b`, `c` and 2 more".
fn named_list(names: &[String]) -> String {
    const SHOWN: usize = 3;
    let quoted: Vec<String> = names
        .iter()
        .take(SHOWN)
        .map(|name| format!("`{name}`"))
        .collect();
    if names.len() > SHOWN {
        format!("{} and {} more", quoted.join(", "), names.len() - SHOWN)
    } else {
        listed(&quoted)
    }
}
