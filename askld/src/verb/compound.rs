//! Boolean expressions over predicate verbs — the compound filter of the
//! filter-expressions design (docs: design/filter-expressions).
//!
//! A `compound_filter` with operators builds a [`PredicateExpr`] tree via a
//! Pratt parser (precedence `not` > `and` > `or`; parens group) and wraps it
//! in ONE [`CompoundVerb`].  Classification of what may appear inside is the
//! builder's job, not the grammar's:
//!
//! - only predicate-classed verbs are admitted; a relationship, binding, or
//!   env verb in expression position is a type error with a span;
//! - each atom must pass [`Verb::compound_admission`] — it denotes one
//!   concrete predicate, so every atom compiles to a filter and the tree
//!   never holds a verb that constrains nothing (`all`, a unit) under
//!   `Not`/`Or`, where it would be no test of a candidate at all;
//! - `or` and `and` join atoms of any kinds (name, type, project, package):
//!   an expression takes every kind its atoms are, and its statement holds
//!   no other expression of those kinds ([`super::kind`]).  An expression
//!   anchors its statement when a conjunct does, a disjunction only when
//!   every part does: `"main" or func` is a filter, not a branch;
//! - a conjunction that can never match (`"a" and "b"`, `func and data`) is
//!   refused with the `or` to write, wherever it stands in the expression.
//!
//! The suppression rule: atoms contribute ONLY their predicate.  Their
//! parse-context side effects (`update_context` — default-type propagation)
//! never run, so `file or dir { … }` leaves the scope on its default
//! relationship.  Layer blocks are the one construct whose verbs mutate
//! shared state during CONSTRUCTION rather than in `update_context`, so
//! expressions are refused inside them outright.
//!
//! # Relationship expressions
//!
//! AN EXPRESSION IS OVER PREDICATES OR OVER RELATIONSHIP WORDS, NEVER BOTH.
//! The same builder parses `calls or holds`: the relationship words (`has`,
//! `refs`, `declares`, `holds`, `calls`, `writes`, `takes`, `reads`; see
//! [`crate::relationship`]) are atoms of another dimension, the edge between
//! a statement and the statements in its braces.  Such an expression never
//! becomes a [`CompoundVerb`]: it is folded at once into the ONE
//! [`Relationship`] it asks for ([`relationship_of`]) and consumed by the
//! parser context exactly as a single word is.
//!
//! - WORDS JOINED WITH `or` MATCH A PAIR IF ANY OF ITS ROWS DOES: the fold
//!   is the union of the words' edges, one test on a reference row plus
//!   containment, as it always was.
//! - `and` AND `not` ARE TRUE OF THE PAIR (`DECISIONS.md` "The pair test"):
//!   one instance of the parent and one target symbol, over all the lines
//!   between them; `not calls` is "a line, and none of them a call".  The
//!   expression is kept in its normal form ([`Relationship::expression`]): a
//!   test of one row runs as that row test; a conjunction no pair can make
//!   true is refused with its reason; one decided on the pair is refused
//!   when the query runs until the engine reads it (units PA2, TT1).
//! - A relationship word and a predicate in one expression is a type error
//!   with the rewrite: they are written side by side (`calls or holds func or
//!   data` is two expressions, in either order: each acts on the statement
//!   it is written in, and where it stands among the terms means nothing).

use crate::parser::Rule;
use crate::parser_context::ParserContext;
use crate::relationship::{Relationship, Word};
use crate::span::Span;
use index::db_diesel::CompositeFilter;
use index::edge::{Conj, EdgeAst, EdgeAtom, EdgeNf, NeverTrue};
use pest::error::Error;
use pest::error::ErrorVariant::CustomError;
use pest::iterators::Pair;
use pest::pratt_parser::{Assoc, Op, PrattParser};
use std::fmt::Display;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use super::generic::RelationshipVerb;
use super::kind::{add_kinds, never_matches, Kind, WrittenTerm};
use super::{
    construct_verb, install_verb, AnchorKind, Dimension, Filter, OwnPredicate, Selector, Verb,
    VerbClass,
};
use async_trait::async_trait;

#[derive(Debug, Clone)]
pub(crate) enum PredicateExpr {
    Atom(Arc<dyn Verb>),
    And(Vec<PredicateExpr>),
    Or(Vec<PredicateExpr>),
    Not(Box<PredicateExpr>),
}

impl PredicateExpr {
    /// Compile onto the existing IR: operators map one-to-one onto the
    /// `CompositeFilter` constructors; an atom compiles through its filter
    /// role, or — for pure anchors like a name selector — through its own
    /// predicate.  Totality is the admission gate's guarantee
    /// ([`Verb::compound_admission`]).
    pub(super) fn compile(&self) -> CompositeFilter {
        match self {
            PredicateExpr::Atom(v) => {
                if let Some(f) = v.as_filter() {
                    f.get_composite_filter().unwrap_or_else(|| {
                        unreachable!(
                            "atom `{}` passed the concreteness gate yet compiled to no constraint",
                            v.name()
                        )
                    })
                } else if let Some(s) = v.as_selector() {
                    match s.own_predicate() {
                        OwnPredicate::Filter(Some(f)) => f,
                        _ => unreachable!(
                            "atom `{}` passed the concreteness gate yet has no own predicate",
                            v.name()
                        ),
                    }
                } else {
                    unreachable!("predicate atom `{}` has neither role", v.name())
                }
            }
            PredicateExpr::And(parts) => {
                CompositeFilter::and(parts.iter().map(|p| p.compile()).collect())
            }
            PredicateExpr::Or(parts) => {
                CompositeFilter::or(parts.iter().map(|p| p.compile()).collect())
            }
            PredicateExpr::Not(inner) => CompositeFilter::not(inner.compile()),
        }
    }

    /// The first positive anchor's kind, if any: an expression anchors a
    /// statement iff this is `Some` (a negated anchor is an exclusion,
    /// never an entry point).  A conjunction is anchored by any of its
    /// parts; a disjunction only when every part is (`"main" or func` is
    /// every function and main, which no name bounds).
    fn first_positive_anchor_kind(&self) -> Option<AnchorKind> {
        match self {
            PredicateExpr::Atom(v) => v.anchor_kind(),
            PredicateExpr::And(parts) => parts.iter().find_map(|p| p.first_positive_anchor_kind()),
            PredicateExpr::Or(parts) => parts
                .iter()
                .map(|p| p.first_positive_anchor_kind())
                .collect::<Option<Vec<_>>>()
                .and_then(|kinds| kinds.into_iter().next()),
            PredicateExpr::Not(_) => None,
        }
    }

    /// Visit every atom with its positivity (false once under any `not`).
    pub(super) fn for_each_atom<'a>(
        &'a self,
        positive: bool,
        f: &mut impl FnMut(&'a Arc<dyn Verb>, bool),
    ) {
        match self {
            PredicateExpr::Atom(v) => f(v, positive),
            PredicateExpr::And(parts) | PredicateExpr::Or(parts) => {
                for p in parts {
                    p.for_each_atom(positive, f);
                }
            }
            PredicateExpr::Not(inner) => inner.for_each_atom(false, f),
        }
    }

    /// The dimensions positively constrained — the compound's slot-eviction
    /// key.  The single source of truth: both validation and
    /// [`CompoundVerb`]'s `dimensions()` use this.
    fn positive_dimensions(&self) -> Vec<Dimension> {
        let mut dims: Vec<Dimension> = Vec::new();
        self.for_each_atom(true, &mut |v, positive| {
            if positive {
                for d in v.dimensions() {
                    if !dims.contains(&d) {
                        dims.push(d);
                    }
                }
            }
        });
        dims
    }

    /// The dimensions the positive atoms write — what the expression
    /// replaces in the statement it joins, branch or filter.
    fn positive_writes(&self) -> Vec<Dimension> {
        let mut dims: Vec<Dimension> = Vec::new();
        self.for_each_atom(true, &mut |v, positive| {
            if positive {
                for d in v.writes() {
                    if !dims.contains(&d) {
                        dims.push(d);
                    }
                }
            }
        });
        dims
    }

    /// Whether the expression constrains by name (core accounting): an atom
    /// that names, a conjunction with a part that does, a disjunction whose
    /// every part does (the same rule as anchoring).
    fn has_positive_name(&self) -> bool {
        match self {
            PredicateExpr::Atom(v) => {
                v.has_name_constraint() || v.anchor_kind() == Some(AnchorKind::Name)
            }
            PredicateExpr::And(parts) => parts.iter().any(|p| p.has_positive_name()),
            PredicateExpr::Or(parts) => parts.iter().all(|p| p.has_positive_name()),
            PredicateExpr::Not(_) => false,
        }
    }

    /// The kinds the expression's atoms are, whatever their polarity: what
    /// it takes of its statement ([`super::kind`]).
    fn kinds(&self) -> Vec<Kind> {
        let mut kinds = Vec::new();
        self.for_each_atom(true, &mut |v, _| add_kinds(&mut kinds, v.kinds()));
        kinds
    }

    /// The first conjunction of the expression that can never match, as its
    /// refusal: innermost first, so `("a" and "b") or "c"` is told about
    /// `"a" and "b"`.  Of a conjunction of several parts the message names
    /// the first two that exclude each other, and the `or` to write is of
    /// them; when no two do but all together do, it is of all of them.
    fn never_matching_conjunction(&self) -> Option<String> {
        match self {
            PredicateExpr::Atom(_) => None,
            PredicateExpr::Not(inner) => inner.never_matching_conjunction(),
            PredicateExpr::Or(parts) => parts.iter().find_map(|p| p.never_matching_conjunction()),
            PredicateExpr::And(parts) => {
                if let Some(inner) = parts.iter().find_map(|p| p.never_matching_conjunction()) {
                    return Some(inner);
                }
                let reason = never_matches(&self.compile())?;
                for (i, a) in parts.iter().enumerate() {
                    for b in &parts[i + 1..] {
                        let pair = CompositeFilter::and(vec![a.compile(), b.compile()]);
                        if let Some(reason) = never_matches(&pair) {
                            let (a, b) = (a.spelled(false), b.spelled(false));
                            return Some(format!(
                                "`{a} and {b}` can never match: {reason}. To accept either, \
                                 write `{a} or {b}`"
                            ));
                        }
                    }
                }
                let or = parts
                    .iter()
                    .map(|p| p.spelled(false))
                    .collect::<Vec<_>>()
                    .join(" or ");
                Some(format!(
                    "`{}` can never match: {reason}. To accept any, write `{or}`",
                    self.spelled(true)
                ))
            }
        }
    }

    /// True when a `not` directly wraps another `not` (either spelling:
    /// `not not x` or `not (not x)`).  The positivity classification treats
    /// everything under a `not` as negative, so double negation would be
    /// silently misclassified as an exclusion; it is rejected instead.
    fn contains_double_negation(&self) -> bool {
        match self {
            PredicateExpr::Not(inner) => {
                matches!(**inner, PredicateExpr::Not(_)) || inner.contains_double_negation()
            }
            PredicateExpr::And(parts) | PredicateExpr::Or(parts) => {
                parts.iter().any(|p| p.contains_double_negation())
            }
            PredicateExpr::Atom(_) => false,
        }
    }
}

impl PredicateExpr {
    /// Whether some atom is a relationship word: then the expression is a
    /// relationship expression, or an error.
    fn names_a_relationship(&self) -> bool {
        let mut names = false;
        self.for_each_atom(true, &mut |v, _| names |= v.relationship().is_some());
        names
    }

    /// The expression as the query wrote it, atoms in their own text:
    /// `calls and writes`, `not (calls or writes)`.  A sub-expression is
    /// parenthesised; the whole (`top`) is not.
    pub(super) fn spelled(&self, top: bool) -> String {
        let joined = |parts: &[PredicateExpr], operator: &str| {
            let inner = parts
                .iter()
                .map(|part| part.spelled(false))
                .collect::<Vec<_>>()
                .join(operator);
            if top {
                inner
            } else {
                format!("({inner})")
            }
        };
        match self {
            PredicateExpr::Atom(v) => v.span().as_str().trim().to_string(),
            PredicateExpr::And(parts) => joined(parts, " and "),
            PredicateExpr::Or(parts) => joined(parts, " or "),
            PredicateExpr::Not(inner) => format!("not {}", inner.spelled(false)),
        }
    }

    /// The relationship words of the expression, in the order written.
    fn relationship_words(&self) -> Vec<Word> {
        let mut words = Vec::new();
        self.for_each_atom(true, &mut |v, _| {
            if let Some(relationship) = v.relationship() {
                words.extend(relationship.words().iter().copied());
            }
        });
        words
    }

    /// THE RELATIONSHIP AN EXPRESSION OF RELATIONSHIP WORDS ASKS FOR.
    ///
    /// Words joined with `or` are the union of their edges, as they always
    /// were.  With `and` or `not` the expression is decided on the pair
    /// (`DECISIONS.md` "The pair test"): built through its normal form
    /// ([`Relationship::expression`]); a test of one row is that row test and
    /// runs as one (`calls and refs` is `calls`); one with a conjunction
    /// that no pair can make true is refused with the reason
    /// ([`PredicateExpr::never_true`]); `not (not calls)` by the rule in use
    /// for `not not`.  What the engine cannot run yet it refuses when the
    /// query runs (`crate::statement::not_run_yet`).
    fn joined(&self) -> Result<Relationship, String> {
        if !self.joins_with_and_or_not() {
            return self.union_of_words();
        }
        if self.contains_double_negation() {
            return Err(DOUBLE_NEGATION.to_string());
        }
        if let Some(refusal) = self.never_true_part() {
            return Err(refusal);
        }
        let ast = self.edge_ast();
        let written = self.spelled(true);
        let relationship =
            Relationship::expression(&ast, self.relationship_words(), written.clone());
        if relationship.expr().pair().is_some() {
            return Ok(relationship);
        }
        // A row test keeps the words whose rows it reads: those are what an
        // answer quotes about it (`calls and refs` asks what `calls` asks).
        let row = relationship.expr().row_test();
        let words: Vec<Word> = relationship
            .words()
            .iter()
            .copied()
            .filter(|word| (word.edge() | row) == row)
            .collect();
        Ok(Relationship::expression(&ast, words, written))
    }

    /// The refusal of the first part of the expression as written,
    /// innermost first, that no pair can make true: a conjunction (`calls
    /// and not calls`), or a negation (`not (has or refs or declares or
    /// holds)`), also as one part of a larger expression.  A conjunction the
    /// normal form makes by distributing `and` over `or` is not one written:
    /// `(calls or has) and not calls` is `has and not calls`, and runs.
    fn never_true_part(&self) -> Option<String> {
        match self {
            PredicateExpr::Atom(_) => None,
            PredicateExpr::Or(parts) => parts.iter().find_map(|p| p.never_true_part()),
            PredicateExpr::And(parts) => parts
                .iter()
                .find_map(|p| p.never_true_part())
                .or_else(|| self.never_true_whole()),
            PredicateExpr::Not(inner) => {
                inner.never_true_part().or_else(|| self.never_true_whole())
            }
        }
    }

    /// The refusal of this part when every conjunction of its normal form
    /// is never true: no pair can make it true.
    fn never_true_whole(&self) -> Option<String> {
        let nf = EdgeNf::of(&self.edge_ast());
        let never = nf.never_true();
        (never.len() == nf.conjunctions().len()).then(|| self.never_true(never[0]))
    }

    /// Whether `and` or `not` stands anywhere in the expression.
    fn joins_with_and_or_not(&self) -> bool {
        match self {
            PredicateExpr::Atom(_) => false,
            PredicateExpr::Or(parts) => parts.iter().any(|p| p.joins_with_and_or_not()),
            PredicateExpr::And(_) | PredicateExpr::Not(_) => true,
        }
    }

    /// The union of words joined with `or`.
    fn union_of_words(&self) -> Result<Relationship, String> {
        match self {
            PredicateExpr::Atom(v) => Ok(v
                .relationship()
                .expect("only relationship words reach the fold: `relationship_of`")
                .clone()),
            PredicateExpr::Or(parts) => {
                let mut parts = parts.iter();
                let first = parts
                    .next()
                    .expect("an `or` has operands: the Pratt parser")
                    .union_of_words()?;
                parts.try_fold(first, |so_far, part| Ok(so_far.or(part.union_of_words()?)))
            }
            PredicateExpr::And(_) | PredicateExpr::Not(_) => {
                unreachable!("an expression with `and` or `not` is built by `joined`")
            }
        }
    }

    /// The expression of relationship words as an edge expression.
    fn edge_ast(&self) -> EdgeAst {
        match self {
            PredicateExpr::Atom(v) => v
                .relationship()
                .expect("only relationship words reach the fold: `relationship_of`")
                .ast(),
            PredicateExpr::Not(inner) => EdgeAst::not(inner.edge_ast()),
            PredicateExpr::And(parts) => parts
                .iter()
                .map(|p| p.edge_ast())
                .reduce(EdgeAst::and)
                .expect("an `and` has operands"),
            PredicateExpr::Or(parts) => parts
                .iter()
                .map(|p| p.edge_ast())
                .reduce(EdgeAst::or)
                .expect("an `or` has operands"),
        }
    }

    /// THE REFUSAL OF A CONJUNCTION NO PAIR CAN MAKE TRUE, in the owner's
    /// texts (`DECISIONS.md` "The pair test", 2026-12-24), its reason found
    /// by the classifier ([`Conj::never_true_because`]), not by the text:
    /// a word required and excluded, a role beside `not refs`, every
    /// relationship excluded.  The fourth way, every role excluded where
    /// only a reference can relate the two, has no text of the owner's: it
    /// takes the shape of the third, with a reason that is true of it.
    fn never_true(&self, conj: Conj) -> String {
        let words = self.relationship_words();
        // The word as written for an atom (`reads` for the take bit).
        let written = |atom: EdgeAtom| -> &'static str {
            words
                .iter()
                .find(|w| w.atom() == atom)
                .map_or(atom.word(), |w| w.text())
        };
        let noun = |text: &str| match text {
            "calls" => "a call".to_string(),
            "writes" => "a write".to_string(),
            "takes" => "a take".to_string(),
            "reads" => "a read".to_string(),
            "refs" => "a reference".to_string(),
            other => format!("a `{other}` line"),
        };
        match conj.never_true_because() {
            Some(NeverTrue::Both(atom)) => {
                let word = written(atom);
                format!(
                    "`{word} and not {word}` can never match: no pair has {} between its two \
                     and none. Keep one of them",
                    noun(word)
                )
            }
            Some(NeverTrue::RoleIsAReference(role)) => {
                let word = written(role);
                format!(
                    "`{word} and not refs` can never match: {} is a reference. Keep one of them",
                    noun(word)
                )
            }
            Some(NeverTrue::NoRelationship) => format!(
                "`{}` can never match: these are all the ways two symbols relate. Remove one \
                 of them",
                self.spelled(true)
            ),
            Some(NeverTrue::EveryRoleExcluded) | None => format!(
                "`{}` can never match: a reference states `calls`, `writes` or `takes`, or \
                 states none and leaves each of them unknown. Remove one of them",
                self.spelled(true)
            ),
        }
    }
}

/// `func or calls`: a test and a relationship word joined by `or`, which IS A
/// TEST ON THE ROW, "keep a child that is a function or that is reached by a
/// call" (`DECISIONS.md` §4b, decided by the user on 2026-12-02).  It stays
/// refused until the executor units can test the line and the symbol in one
/// read, and the refusal offers both spellings as query text that runs
/// spliced into the query in place of the statement: the two side by side
/// for a child that is both (`calls func`), and two sibling statements for
/// either (`func; calls`).  `None` for an expression that is not an `or` of
/// tests and words alone (`and`, `not`, a group that mixes them): those keep
/// the refusal of [`relationship_of`].
///
/// OPEN (L4b): on a `context` line only the side-by-side form is offered
/// (two `context` lines are two settings for every statement, not
/// "either"); at the top level nothing is offered, since a relationship word
/// there has no parent to be reached from; a statement whose text is longer
/// than one short line is described, not quoted.
fn a_test_or_a_word(
    ctx: &ParserContext,
    expr: &PredicateExpr,
    term: pest::Span<'_>,
) -> Option<String> {
    fn flat<'e>(expr: &'e PredicateExpr, out: &mut Vec<&'e Arc<dyn Verb>>) -> bool {
        match expr {
            PredicateExpr::Atom(verb) => {
                out.push(verb);
                true
            }
            PredicateExpr::Or(parts) => parts.iter().all(|part| flat(part, out)),
            PredicateExpr::And(_) | PredicateExpr::Not(_) => false,
        }
    }
    if !matches!(expr, PredicateExpr::Or(_)) {
        return None;
    }
    let mut atoms = Vec::new();
    if !flat(expr, &mut atoms) {
        return None;
    }
    let text = |v: &Arc<dyn Verb>| v.span().as_str().trim().to_string();
    let (words, tests): (Vec<_>, Vec<_>) = atoms
        .into_iter()
        .partition(|verb| verb.relationship().is_some());
    if words.is_empty() || tests.is_empty() {
        return None;
    }
    let side = |verbs: &[&Arc<dyn Verb>]| {
        verbs
            .iter()
            .map(|v| text(v))
            .collect::<Vec<_>>()
            .join(" or ")
    };
    let (word_side, test_side) = (side(&words), side(&tests));
    let written = term.as_str().trim();
    let head = format!(
        "`{written}` joins a test and a relationship word with `or`, which is not supported \
         yet: it would keep a child that `{test_side}` selects or that is reached by \
         `{word_side}`"
    );
    if ctx.statement_is_top_level() && !ctx.is_context_line() {
        return Some(format!(
            "{head}, and a top-level statement is reached from nothing"
        ));
    }
    let both = format!("{word_side} {test_side}");
    if ctx.is_context_line() {
        return Some(format!(
            "{head}. For every statement of the block to be both, write `{both}`"
        ));
    }
    // The statement, as written, with `with` in place of the expression.
    let statement = ctx.statement_span();
    let whole = statement.as_str();
    // The expression without the blanks around it.
    let raw = term.as_str();
    let lead = raw.len() - raw.trim_start().len();
    let (from, to) = (
        (term.start() + lead).saturating_sub(statement.start()),
        (term.start() + lead + written.len()).saturating_sub(statement.start()),
    );
    let short = !whole.contains('\n') && whole.trim().chars().count() <= 80;
    if !short || to > whole.len() || from > to {
        return Some(format!(
            "{head}. For a child that is both, write `{both}` in its place; for either, write \
             the statement twice, once with `{test_side}` and once with `{word_side}`, as two \
             statements of the braces"
        ));
    }
    let with = |part: &str| {
        format!("{}{}{}", &whole[..from], part, &whole[to..])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    Some(format!(
        "{head}. For a child that is both, write `{}`; for either, write two statements: `{}; {}`",
        with(&both),
        with(&test_side),
        with(&word_side),
    ))
}

/// The relationship an expression that names a relationship word asks for.
///
/// Refused, with what to write instead: a predicate in the same expression
/// (they are written side by side), a conjunction that can never be true,
/// `not (not …)` ([`PredicateExpr::joined`]).
fn relationship_of(expr: &PredicateExpr) -> Result<Relationship, String> {
    let (mut words, mut others): (Vec<&Arc<dyn Verb>>, Vec<&Arc<dyn Verb>>) = (vec![], vec![]);
    expr.for_each_atom(true, &mut |v, _| {
        if v.relationship().is_some() {
            words.push(v);
        } else {
            others.push(v);
        }
    });
    if let (Some(other), Some(word)) = (others.first(), words.first()) {
        let text = |v: &Arc<dyn Verb>| v.span().as_str().trim().to_string();
        let what = if other.is_type_word() {
            "a type"
        } else if other.as_selector().is_some() {
            "a name"
        } else {
            "a test"
        };
        let side = |verbs: &[&Arc<dyn Verb>]| {
            verbs
                .iter()
                .map(|v| text(v))
                .collect::<Vec<_>>()
                .join(" or ")
        };
        // A test and a word joined by `and` are the two side by side; one
        // joined by `or` is refused first, offering both readings
        // (`a_test_or_a_word`).  Reached here: `and`, and the `or` forms that
        // refusal cannot spell out (a part under `not`, a group mixing both).
        // Where `and` joins parts each of one kind, each side is offered as
        // written, `not` kept (`func and not calls` is `not calls func`).
        let (word_side, test_side) = match expr {
            PredicateExpr::And(parts) => {
                let (relationship, test): (Vec<&PredicateExpr>, Vec<&PredicateExpr>) =
                    parts.iter().partition(|p| p.names_a_relationship());
                let pure = test.iter().all(|p| !p.names_a_relationship())
                    && relationship.iter().all(|p| {
                        let mut tests = false;
                        p.for_each_atom(true, &mut |v, _| tests |= v.relationship().is_none());
                        !tests
                    });
                let joined = |parts: &[&PredicateExpr]| {
                    parts
                        .iter()
                        .map(|p| p.spelled(parts.len() == 1))
                        .collect::<Vec<_>>()
                        .join(" and ")
                };
                if pure {
                    (joined(&relationship), joined(&test))
                } else {
                    (side(&words), side(&others))
                }
            }
            _ => (side(&words), side(&others)),
        };
        return Err(format!(
            "`{}` is {what}, `{}` a relationship: write them side by side: `{word_side} \
             {test_side}`",
            text(other),
            text(word),
        ));
    }
    expr.joined()
}

impl Display for PredicateExpr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PredicateExpr::Atom(v) => write!(f, "{}", v.name()),
            PredicateExpr::And(parts) => {
                write!(f, "(")?;
                for (i, p) in parts.iter().enumerate() {
                    if i > 0 {
                        write!(f, " and ")?;
                    }
                    write!(f, "{}", p)?;
                }
                write!(f, ")")
            }
            PredicateExpr::Or(parts) => {
                write!(f, "(")?;
                for (i, p) in parts.iter().enumerate() {
                    if i > 0 {
                        write!(f, " or ")?;
                    }
                    write!(f, "{}", p)?;
                }
                write!(f, ")")
            }
            PredicateExpr::Not(inner) => write!(f, "not {}", inner),
        }
    }
}

/// One boolean expression over predicate verbs, acting as a single verb in
/// the command: a pure-filter compound holds its dimension's slot (or
/// accumulates as an exclusion when it has no positive atom); an
/// anchor-capable compound is ONE branch — one fused emission, one no-match
/// probe for the whole disjunction.  All properties are computed from the
/// immutable expression on demand — parse-time trees are tiny.
#[derive(Debug)]
pub(crate) struct CompoundVerb {
    span: Span,
    expr: PredicateExpr,
}

impl CompoundVerb {
    fn new(span: Span, expr: PredicateExpr) -> Self {
        Self { span, expr }
    }
}

impl Verb for CompoundVerb {
    fn name(&self) -> &str {
        "compound"
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    fn class(&self) -> VerbClass {
        VerbClass::Predicate
    }

    /// Slots are held by CONSTRAINTS.  An anchor-capable compound is a
    /// branch — it produces rows rather than narrowing them — so it occupies
    /// no dimension and nothing written after it can evict it.  (What it
    /// replaces is a separate question: see `writes`.)
    fn dimensions(&self) -> Vec<Dimension> {
        if self.anchor_kind().is_some() {
            Vec::new()
        } else {
            self.expr.positive_dimensions()
        }
    }

    /// A branch holds no slot, and still replaces the type that holds for
    /// its block: `"p" { context func; data("a") or data("b") }` finds the
    /// two as data, exactly as `{ data("a") }` alone does.
    fn writes(&self) -> Vec<Dimension> {
        self.expr.positive_writes()
    }

    fn is_type_word(&self) -> bool {
        let mut any = false;
        self.expr.for_each_atom(true, &mut |v, positive| {
            any |= positive && v.is_type_word();
        });
        any
    }

    fn kinds(&self) -> Vec<Kind> {
        self.expr.kinds()
    }

    fn compound_admission(&self) -> Result<(), String> {
        Err("an expression cannot appear inside another as an atom".to_string())
    }

    fn anchor_kind(&self) -> Option<AnchorKind> {
        self.expr.first_positive_anchor_kind()
    }

    fn has_name_constraint(&self) -> bool {
        self.expr.has_positive_name()
    }

    /// Forward the first positive atom's token so an all-anchor `or`-group
    /// keeps the "did you mean?" suggestions that the equivalent
    /// juxtaposition gets — the group's single no-match diagnostic would
    /// otherwise be strictly worse than the spelling it replaces.
    fn matched_token(&self) -> Option<String> {
        let mut token = None;
        self.expr.for_each_atom(true, &mut |v, positive| {
            if positive && token.is_none() {
                token = v.matched_token();
            }
        });
        token
    }

    /// A compound occupying the type dimension provides the statement's type
    /// answer, so the parse-time default type filter must not be injected on
    /// top of it.
    /// Independent of `dimensions()`: this answers the parse-time
    /// default-injection question, which a branch mentioning the type
    /// dimension must answer just as a filter does.
    fn suppresses_default_type_filter(&self) -> bool {
        self.expr.positive_writes().contains(&Dimension::Type)
    }

    fn as_filter<'a>(&'a self) -> Option<&'a dyn Filter> {
        if self.anchor_kind().is_none() {
            Some(self)
        } else {
            None
        }
    }

    fn as_selector<'a>(&'a self) -> Option<&'a dyn Selector> {
        if self.anchor_kind().is_some() {
            Some(self)
        } else {
            None
        }
    }
}

impl Filter for CompoundVerb {
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        Some(self.expr.compile())
    }
}

#[async_trait(?Send)]
impl Selector for CompoundVerb {
    fn build_composite_filter(&self, filters: &[CompositeFilter]) -> Option<CompositeFilter> {
        let mut parts: Vec<CompositeFilter> = filters.to_vec();
        parts.push(self.expr.compile());
        Some(CompositeFilter::and(parts))
    }

    fn own_predicate(&self) -> OwnPredicate {
        OwnPredicate::Filter(Some(self.expr.compile()))
    }

    /// Guaranteed by construction: every anchor atom admitted into a
    /// compound is fusable, so the branch's whole emission is one
    /// `find_symbol` over the fused predicate.
    fn fusable(&self) -> bool {
        true
    }

    // No `select_from_all_impl`: `fusable()` is unconditionally true and
    // there is no layer spec, so `compute_selection` always routes this
    // verb through the fused statement query.  The trait default would be
    // unreachable duplication of that path.
}

impl Display for CompoundVerb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Compound({})", self.expr)
    }
}

fn pratt() -> &'static PrattParser<Rule> {
    static PRATT: OnceLock<PrattParser<Rule>> = OnceLock::new();
    // Later `.op` calls bind tighter: or < and < not.
    PRATT.get_or_init(|| {
        PrattParser::new()
            .op(Op::infix(Rule::or_kw, Assoc::Left))
            .op(Op::infix(Rule::and_kw, Assoc::Left))
            .op(Op::prefix(Rule::not_kw))
    })
}

pub(super) fn span_err(message: String, span: pest::Span<'_>) -> Error<Rule> {
    Error::new_from_span(CustomError { message }, span)
}

fn construct_atom(ctx: &Rc<ParserContext>, pair: Pair<Rule>) -> Result<PredicateExpr, Error<Rule>> {
    let pest_span = crate::span::written(pair.as_span());
    let verb = construct_verb(ctx, pair)?;
    // A relationship word is an atom of the other kind of expression: what
    // it may stand beside is decided over the whole tree (`relationship_of`).
    if verb.relationship().is_some() {
        return Ok(PredicateExpr::Atom(verb));
    }
    // One gate, one source of truth: the verb itself says whether it may be
    // an atom and, if not, why (see [`Verb::compound_admission`]).  The
    // refusal stands at the word.
    verb.compound_admission()
        .map_err(|reason| span_err(reason, pest_span))?;
    Ok(PredicateExpr::Atom(verb))
}

pub(super) fn build_expr<'i>(
    ctx: &Rc<ParserContext>,
    pairs: impl Iterator<Item = Pair<'i, Rule>>,
) -> Result<PredicateExpr, Error<Rule>> {
    pratt()
        .map_primary(|primary| match primary.as_rule() {
            Rule::verb => construct_atom(ctx, primary),
            Rule::group => {
                let inside: Vec<Pair<Rule>> = primary.clone().into_inner().collect();
                if inside.iter().any(|p| p.as_rule() == Rule::scope) {
                    return Err(span_err(
                        super::source::statement_in_parentheses(&super::source::text_of(&inside)),
                        crate::span::written(primary.as_span()),
                    ));
                }
                build_expr(ctx, inside.into_iter())
            }
            rule => Err(span_err(
                format!("unexpected rule {:?} in an expression", rule),
                crate::span::written(primary.as_span()),
            )),
        })
        .map_prefix(|op, rhs| match op.as_rule() {
            Rule::not_kw => Ok(PredicateExpr::Not(Box::new(rhs?))),
            rule => Err(span_err(
                format!("unexpected prefix {:?}", rule),
                crate::span::written(op.as_span()),
            )),
        })
        .map_infix(|lhs, op, rhs| {
            let (lhs, rhs) = (lhs?, rhs?);
            match op.as_rule() {
                Rule::or_kw => Ok(match lhs {
                    PredicateExpr::Or(mut parts) => {
                        parts.push(rhs);
                        PredicateExpr::Or(parts)
                    }
                    other => PredicateExpr::Or(vec![other, rhs]),
                }),
                Rule::and_kw => Ok(match lhs {
                    PredicateExpr::And(mut parts) => {
                        parts.push(rhs);
                        PredicateExpr::And(parts)
                    }
                    other => PredicateExpr::And(vec![other, rhs]),
                }),
                rule => Err(span_err(
                    format!("unexpected operator {:?}", rule),
                    crate::span::written(op.as_span()),
                )),
            }
        })
        .parse(pairs)
}

/// `not not x`, the two written side by side, refused before the expression
/// is built.  `validate` refuses every double negation, but only once there
/// is a tree, and building one descends a level per `not` (pest's Pratt
/// parser calls itself for each prefix operator): a long enough run of them
/// overflowed the stack, which aborts the process.  A run of `not` is a
/// repetition in the grammar and no nesting, so `MAX_NESTING_DEPTH` does not
/// bound it; this does.  `not (not x)` is left to `validate`: it nests
/// through a group, and no deeper than groups may.
fn refuse_repeated_not(filter: &Pair<Rule>) -> Result<(), Error<Rule>> {
    let mut after_not = false;
    // `flatten` walks pest's token queue front to back, without recursion;
    // two `not` in a row there are two `not` in a row in the text.
    for pair in filter.clone().into_inner().flatten() {
        let is_not = pair.as_rule() == Rule::not_kw;
        if is_not && after_not {
            return Err(span_err(
                DOUBLE_NEGATION.to_string(),
                crate::span::written(filter.as_span()),
            ));
        }
        after_not = is_not;
    }
    Ok(())
}

pub(super) const DOUBLE_NEGATION: &str = "double negation: `not not` cancels itself — remove both";

/// The design's structural checks, applied once over the built tree.  All
/// classification lives on [`PredicateExpr`]; this attaches the expression's
/// span to whichever rule failed.
pub(super) fn validate(expr: &PredicateExpr, span: pest::Span<'_>) -> Result<(), Error<Rule>> {
    if expr.contains_double_negation() {
        return Err(span_err(DOUBLE_NEGATION.to_string(), span));
    }

    // A conjunction that can never match, also as one disjunct of a larger
    // expression.  (`or` and `and` across kinds, and between a name and a
    // type word, are accepted: a disjunction anchors only when every part
    // does, `PredicateExpr::first_positive_anchor_kind`.)
    if let Some(message) = expr.never_matching_conjunction() {
        return Err(span_err(message, span));
    }
    Ok(())
}

/// What a single verb, written as a term, asks of a symbol: its filter, or
/// its own predicate as a branch.  Read only of a test of some kind
/// ([`Verb::kinds`]), which always has one.
fn predicate_of(verb: &dyn Verb) -> Option<CompositeFilter> {
    if verb.kinds().is_empty() {
        return None;
    }
    if let Some(filter) = verb.as_filter() {
        return filter.get_composite_filter();
    }
    match verb.as_selector()?.own_predicate() {
        OwnPredicate::Filter(predicate) => predicate,
        OwnPredicate::Opaque => None,
    }
}

/// Build one `compound_filter` pair into the current command.  A single
/// bare verb (no operators) is constructed and installed as it is —
/// context side effects included; an expression of relationship words is
/// folded into one [`RelationshipVerb`]; anything else with operators builds
/// a [`CompoundVerb`].
///
/// What the term is, the statement builder is told ([`WrittenTerm`]): one
/// statement holds one expression of each kind (`statement/parse.rs`).
/// Where a term stands in its statement: before `where` (or with none), or
/// in the filter after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Head,
    /// After `where`: a test here filters the statement's source, so one
    /// that would select (a name, `func("x")`, an expression they anchor)
    /// is installed as the filter it says ([`super::source::WhereTest`]).
    Filter,
}

pub(crate) fn build_compound_filter(
    ctx: Rc<ParserContext>,
    pair: Pair<Rule>,
    place: Place,
) -> Result<WrittenTerm, Error<Rule>> {
    if super::source::involves_sources(&pair) {
        return super::source::build_source_term(ctx, pair, place);
    }
    let pest_span = crate::span::written(pair.as_span());
    let span = Span::from_pest(pest_span, ctx.source());
    let text = pest_span.as_str().trim().to_string();
    // A group is one atom, so an `or` among the term's own pairs is its top
    // level.
    let top_or = pair
        .clone()
        .into_inner()
        .any(|inner| inner.as_rule() == Rule::or_kw);

    // Degenerate case: exactly one bare verb.
    {
        let mut probe = pair.clone().into_inner();
        let first = probe.next();
        if let (Some(first), None) = (first, probe.next()) {
            if first.as_rule() == Rule::verb {
                let verb_span = Span::from_pest(first.as_span(), ctx.source());
                let verb = construct_verb(&ctx, first)?;
                let source = verb
                    .is_source()
                    .then(|| super::source::SourceTerm::of_verb(verb.as_ref(), text.clone()));
                if source.is_some() && place == Place::Filter {
                    return Err(span_err(
                        format!("`{text}` is a source, and `where` takes tests"),
                        pest_span,
                    ));
                }
                let term = WrittenTerm {
                    kinds: verb.kinds(),
                    text,
                    top_or,
                    predicate: predicate_of(verb.as_ref()),
                    source,
                };
                let verb = match place {
                    Place::Filter if term.is_test() => super::source::WhereTest::of(verb),
                    _ => verb,
                };
                install_verb(&ctx, verb, &verb_span)?;
                return Ok(term);
            }
        }
    }

    // Ephemeral verbs push their op into the block's shared ops vec while
    // being CONSTRUCTED, so an expression inside a layer block would leave
    // ops behind even though its atoms are then rejected.  Refuse before
    // constructing anything, which also keeps the module's suppression rule
    // ("atoms contribute only their predicate") literally true.
    if ctx.get_eph_ops().is_some() {
        // A `layer { }` block holds only its literals: an expression is a
        // term of it like any other.
        return Err(span_err(
            super::words::not_in_a_layer(&crate::diagnostic::Diagnostic::quote(pest_span.as_str())),
            pest_span,
        ));
    }

    refuse_repeated_not(&pair)?;
    let expr = build_expr(&ctx, pair.into_inner())?;
    if ctx.is_context_line() && !expr.names_a_relationship() {
        refuse_not_on_a_context_line(&expr, pest_span)?;
    }
    if expr.names_a_relationship() {
        if let Some(reason) = a_test_or_a_word(&ctx, &expr, pest_span) {
            return Err(span_err(reason, pest_span));
        }
        let relationship = relationship_of(&expr).map_err(|reason| span_err(reason, pest_span))?;
        install_verb(
            &ctx,
            RelationshipVerb::joined(span.clone(), relationship),
            &span,
        )?;
        return Ok(WrittenTerm {
            kinds: vec![Kind::Relationship],
            text,
            top_or,
            predicate: None,
            source: None,
        });
    }
    validate(&expr, pest_span)?;

    let term = WrittenTerm {
        kinds: expr.kinds(),
        text,
        top_or,
        predicate: Some(expr.compile()),
        source: None,
    };
    let verb: Arc<dyn Verb> = Arc::new(CompoundVerb::new(span, expr));
    let verb = match place {
        Place::Filter => super::source::WhereTest::of(verb),
        Place::Head => verb,
    };

    // The same rule `install_verb` applies: a `context` line holds for every
    // statement of its block and cannot select, so an anchor-capable
    // expression is refused there.
    if ctx.redirects_to_block()
        && (verb.anchor_kind().is_some() || term.kinds.contains(&Kind::Name))
    {
        return Err(span_err(
            format!(
                "`{}` names a symbol, and a name cannot be put in a context: a \
                 `context` line holds words a statement could write for itself, for \
                 every statement of its block (a type, a project, a package, a \
                 relationship, a limit, nesting).  Write the name on a statement of its \
                 own",
                pest_span.as_str().trim()
            ),
            pest_span,
        ));
    }

    ctx.extend_verb(verb)
        .map_err(|message| span_err(message, pest_span))?;
    Ok(term)
}

/// A `NOT E` ON A `CONTEXT` LINE IS REFUSED, OFFERING `hide(E)` (`DECISIONS.md`
/// §4).  `not E` is a test of the one statement it is written on, and a
/// `context` line is no statement; what is left out of every statement is
/// `hide(E)`, which adds up with the other hidings.  A `not` anywhere in the
/// expression is refused, the first one met, for the `E` under it.
/// OPEN (L2a): the decisions refuse "a `not E`"; a `not` inside a setting
/// (`func and not "len"`) is refused too, as the conservative reading.
fn refuse_not_on_a_context_line(
    expr: &PredicateExpr,
    span: pest::Span<'_>,
) -> Result<(), Error<Rule>> {
    fn first_not(expr: &PredicateExpr) -> Option<&PredicateExpr> {
        match expr {
            PredicateExpr::Atom(_) => None,
            PredicateExpr::Not(inner) => Some(inner),
            PredicateExpr::And(parts) | PredicateExpr::Or(parts) => {
                parts.iter().find_map(first_not)
            }
        }
    }
    let Some(hidden) = first_not(expr) else {
        return Ok(());
    };
    let hidden = hidden.spelled(true);
    Err(span_err(
        format!(
            "`not` on a `context` line: to leave out what `{hidden}` selects in every \
             statement, write `hide({hidden})`"
        ),
        span,
    ))
}
