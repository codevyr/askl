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
//!   concrete predicate, so the compiled tree never meets the IR's "no
//!   constraint" case under `Not`/`Or` (the IR has no `false`);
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
//! - RELATIONSHIP WORDS JOIN WITH `or`, AND A PAIR MATCHES IF ANY OF ITS
//!   ROWS DOES: the fold is the union of the words' edges, so every sentence
//!   stays one test on a reference row plus containment.
//! - `and` and `not` are refused, as not supported YET.  They are not
//!   meaningless: read on the pair as a whole ("it both calls and writes
//!   it") they have a meaning, and one row filter cannot decide it.
//! - A relationship word and a predicate in one expression is a type error
//!   with the rewrite: they are written side by side (`calls or holds func or
//!   data` is two expressions, in either order: each acts on the statement
//!   it is written in, and where it stands among the terms means nothing).

use crate::parser::Rule;
use crate::parser_context::ParserContext;
use crate::relationship::{self, Relationship, Word};
use crate::span::Span;
use index::db_diesel::CompositeFilter;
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
    construct_verb, install_verb, AnchorKind, DeriveMethod, Dimension, Filter, OwnPredicate,
    Selector, Verb, VerbClass,
};
use async_trait::async_trait;

#[derive(Debug)]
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
    fn compile(&self) -> CompositeFilter {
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

    /// The expression with every positive atom that says a type carried
    /// below ([`Verb::carried_below`]): `func or method inherit(type)`
    /// carries `func` and carries `method`.  A negated atom is an exclusion,
    /// which is carried whatever it is.
    fn carried_below(&self, positive: bool) -> PredicateExpr {
        let each = |parts: &[PredicateExpr]| {
            parts
                .iter()
                .map(|part| part.carried_below(positive))
                .collect()
        };
        match self {
            PredicateExpr::Atom(verb) => PredicateExpr::Atom(
                Some(verb)
                    .filter(|verb| positive && verb.writes().contains(&Dimension::Type))
                    .and_then(|verb| verb.carried_below())
                    .unwrap_or_else(|| verb.clone()),
            ),
            PredicateExpr::And(parts) => PredicateExpr::And(each(parts)),
            PredicateExpr::Or(parts) => PredicateExpr::Or(each(parts)),
            PredicateExpr::Not(inner) => PredicateExpr::Not(Box::new(inner.carried_below(false))),
        }
    }

    /// Visit every atom with its positivity (false once under any `not`).
    fn for_each_atom<'a>(&'a self, positive: bool, f: &mut impl FnMut(&'a Arc<dyn Verb>, bool)) {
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

    /// Whether the compound, used as a filter, inherits into child scopes.
    /// A pure exclusion (no positive atom) accumulates AND inherits
    /// unconditionally, like `ignore`; a slot-holding compound inherits iff
    /// all its atoms would.
    fn inherits_as_filter(&self) -> bool {
        let mut any_positive = false;
        let mut all_clone = true;
        self.for_each_atom(true, &mut |v, positive| {
            // Only POSITIVE atoms gate inheritance.  A negated atom is an
            // exclusion, and exclusions inherit unconditionally (like
            // `ignore`) regardless of what the atom would do on its own —
            // a name selector's own `Skip` says "anchors don't inherit",
            // which has nothing to say about excluding that name.
            if positive {
                any_positive = true;
                if !matches!(v.derive_method(), DeriveMethod::Clone) {
                    all_clone = false;
                }
            }
        });
        !any_positive || all_clone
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
    fn spelled(&self, top: bool) -> String {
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

    /// The union of an expression of relationship words; `and` and `not`
    /// are met in the order they were written and refused.
    fn joined(&self) -> Result<Relationship, String> {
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
                    .joined()?;
                parts.try_fold(first, |so_far, part| Ok(so_far.or(part.joined()?)))
            }
            PredicateExpr::And(_) => Err(format!(
                "`and` between relationships is not supported yet: `{}` would have to be \
                 decided for the pair as a whole. Ask each in its own query.",
                self.spelled(true)
            )),
            PredicateExpr::Not(inner) => Err(format!(
                "`{}` is not supported yet: name what you want: {}.",
                self.spelled(true),
                instead_of(&inner.relationship_words())
            )),
        }
    }
}

/// What to write in place of a negated relationship: the words the negation
/// leaves, each of which is a positive question.
///
/// Of a role, the other roles (or any reference at all, or what no token
/// spells); of a relationship, the other relationships.
fn instead_of(negated: &[Word]) -> String {
    let quoted = |text: String| format!("`{text}`");
    let mut items: Vec<String> = Vec::new();
    if negated.iter().all(|word| word.role().is_some()) {
        let mut others: Vec<&str> = Vec::new();
        for word in Word::ALL {
            let Some(role) = word.role() else { continue };
            let taken = negated.iter().any(|n| n.role() == Some(role));
            // One role, one suggestion: the first spelling in the table.
            let said = Word::ALL
                .iter()
                .any(|w| w.role() == Some(role) && others.contains(&w.text()));
            if !taken && !said {
                others.push(word.text());
            }
        }
        if !others.is_empty() {
            items.push(quoted(relationship::join(others.into_iter())));
        }
        items.push(quoted("refs".to_string()));
        items.push(quoted("declares".to_string()));
    } else {
        items.extend(
            Word::ALL
                .into_iter()
                .filter(|word| word.is_relationship() && !negated.contains(word))
                .map(|word| quoted(word.text().to_string())),
        );
    }
    items.join(", ")
}

/// The relationship an expression that names a relationship word asks for.
///
/// Refused, with what to write instead: a predicate in the same expression
/// (they are written side by side), `and`, `not`.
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
            "a selector"
        } else {
            "a filter"
        };
        let side = |verbs: &[&Arc<dyn Verb>]| {
            verbs
                .iter()
                .map(|v| text(v))
                .collect::<Vec<_>>()
                .join(" or ")
        };
        // OPEN (L1c): an `or` of a test and a relationship word (`func or
        // calls`: a function, or anything reached by a call) asks of the
        // node and of the line at once; the decisions do not say what it
        // means now that the word is the statement's own line, so it stays
        // refused, offering the two side by side (`and`).
        return Err(format!(
            "`{}` is {what}, `{}` a relationship: write them side by side: `{} {}`",
            text(other),
            text(word),
            side(&words),
            side(&others),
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
    /// Written as `hide(E)` on a `context` line: the expression is `not E`,
    /// and it holds no kind, so that hidings add up ([`build_hide`]).
    hiding: bool,
}

impl CompoundVerb {
    fn new(span: Span, expr: PredicateExpr) -> Self {
        Self {
            span,
            expr,
            hiding: false,
        }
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

    /// A branch holds no slot, and still replaces the type it inherited:
    /// `func inherit(type) { data("a") or data("b") }` finds the two as
    /// data, exactly as `{ data("a") }` alone does.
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

    /// A hiding has no kind: hidings add up, and a second `hide` is no
    /// second expression of a kind.
    fn kinds(&self) -> Vec<Kind> {
        if self.hiding {
            return Vec::new();
        }
        self.expr.kinds()
    }

    fn compound_admission(&self) -> Result<(), String> {
        Err(if self.hiding {
            "`hide( … )` is no part of an expression: write it beside the other words of \
             its `context` line, and what it hides inside it (`hide(package(\"a\") or \
             package(\"b\"))`)"
                .to_string()
        } else {
            "an expression cannot appear inside another as an atom".to_string()
        })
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

    fn carried_below(&self) -> Option<Arc<dyn Verb>> {
        Some(Arc::new(CompoundVerb {
            span: self.span.clone(),
            expr: self.expr.carried_below(true),
            hiding: self.hiding,
        }))
    }

    /// A branch never inherits; a filter compound follows
    /// [`PredicateExpr::inherits_as_filter`].
    fn derive_method(&self) -> DeriveMethod {
        if self.anchor_kind().is_none() && self.expr.inherits_as_filter() {
            DeriveMethod::Clone
        } else {
            DeriveMethod::Skip
        }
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

fn span_err(message: String, span: pest::Span<'_>) -> Error<Rule> {
    Error::new_from_span(CustomError { message }, span)
}

fn construct_atom(ctx: &Rc<ParserContext>, pair: Pair<Rule>) -> Result<PredicateExpr, Error<Rule>> {
    let pest_span = pair.as_span();
    let verb = construct_verb(ctx, pair)?;
    // A relationship word is an atom of the other kind of expression: what
    // it may stand beside is decided over the whole tree (`relationship_of`).
    if verb.relationship().is_some() {
        return Ok(PredicateExpr::Atom(verb));
    }
    // One gate, one source of truth: the verb itself says whether it may be
    // an atom and, if not, why (see [`Verb::compound_admission`]).
    verb.compound_admission()
        .map_err(|reason| span_err(reason, pest_span))?;
    Ok(PredicateExpr::Atom(verb))
}

fn build_expr<'i>(
    ctx: &Rc<ParserContext>,
    pairs: impl Iterator<Item = Pair<'i, Rule>>,
) -> Result<PredicateExpr, Error<Rule>> {
    pratt()
        .map_primary(|primary| match primary.as_rule() {
            Rule::verb => construct_atom(ctx, primary),
            Rule::group => build_expr(ctx, primary.into_inner()),
            rule => Err(span_err(
                format!("unexpected rule {:?} in filter expression", rule),
                primary.as_span(),
            )),
        })
        .map_prefix(|op, rhs| match op.as_rule() {
            Rule::not_kw => Ok(PredicateExpr::Not(Box::new(rhs?))),
            rule => Err(span_err(
                format!("unexpected prefix {:?}", rule),
                op.as_span(),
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
                    op.as_span(),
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
            return Err(span_err(DOUBLE_NEGATION.to_string(), filter.as_span()));
        }
        after_not = is_not;
    }
    Ok(())
}

const DOUBLE_NEGATION: &str = "double negation: `not not` cancels itself — remove both";

/// The design's structural checks, applied once over the built tree.  All
/// classification lives on [`PredicateExpr`]; this attaches the expression's
/// span to whichever rule failed.
fn validate(expr: &PredicateExpr, span: pest::Span<'_>) -> Result<(), Error<Rule>> {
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
    let pest_span = pair.as_span();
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
        return Err(span_err(
            "boolean expressions are not allowed inside layer blocks".to_string(),
            pest_span,
        ));
    }

    refuse_repeated_not(&pair)?;
    let expr = build_expr(&ctx, pair.into_inner())?;
    if ctx.is_context_line() && !expr.names_a_relationship() {
        refuse_not_on_a_context_line(&expr, pest_span)?;
    }
    if expr.names_a_relationship() {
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
    // statement and cannot select, so an anchor-capable expression is
    // refused there.
    if ctx.redirects_to_global()
        && (verb.anchor_kind().is_some() || term.kinds.contains(&Kind::Name))
    {
        return Err(span_err(
            format!(
                "`{}` names a symbol, and a name cannot be put in a context: a \
                 `context` line holds words a statement could write for itself, for \
                 every statement of the query (a type, a project, a package, a \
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

/// `hide(E)`, a word of a `context` line: what `E` selects is left out of
/// every statement of the query (`DECISIONS.md` §2 "Hiding").  It is built
/// as `not E` with no kind, so it reaches every statement exactly as an
/// exclusion on a `context` line does, and hidings add up: a second `hide`
/// never replaces the first.  `E` is an expression of tests, as a statement
/// writes them (a name, a glob, a type word, `project(…)`, `package(…)`); a
/// source, a relationship and a statement word are refused.  On a statement
/// `hide` is refused, offering the `context` line: OPEN (L2a), `hide` on a
/// statement has its own meaning from L2b on (that statement only), and
/// nothing gives it one before.
///
/// What a name in `E` hides is what the name selects (`DECISIONS.md` §2:
/// "hides what E selects"), the leaf name for a plain `"x"`; `ignore("x")`
/// matched the label `x` anywhere in a dotted name.
pub(super) fn build_hide(
    ctx: &Rc<ParserContext>,
    span: Span,
    pair: Pair<Rule>,
) -> Result<Arc<dyn Verb>, Error<Rule>> {
    let pest_span = pair.as_span();
    let written = pest_span.as_str().trim().to_string();
    let mut inner = pair.into_inner();
    let _keyword = inner.next();
    let parts: Vec<Pair<Rule>> = inner.collect();
    if parts.is_empty() {
        return Err(span_err(
            "`hide` takes what it hides: `context hide(package(\"fmt\"))`".to_string(),
            pest_span,
        ));
    }
    if !ctx.is_context_line() {
        return Err(span_err(
            format!("`hide( … )` stands on a `context` line: write `context {written}`"),
            pest_span,
        ));
    }
    let takes_tests = |what: &str| {
        span_err(
            format!(
                "`{what}` is not hidden: `hide( … )` takes tests (a name, a glob, a type \
                 word, `project(…)`, `package(…)`)"
            ),
            pest_span,
        )
    };
    for part in parts
        .iter()
        .flat_map(|part| std::iter::once(part.clone()).chain(part.clone().into_inner().flatten()))
    {
        if part.as_rule() == Rule::union_kw || part.as_rule() == Rule::where_kw {
            return Err(takes_tests(part.as_str()));
        }
    }
    // `not not x`, refused before the expression is built, as
    // `refuse_repeated_not` does for a statement's terms.
    let mut after_not = false;
    for part in parts
        .iter()
        .flat_map(|part| std::iter::once(part.clone()).chain(part.clone().into_inner().flatten()))
    {
        let is_not = part.as_rule() == Rule::not_kw;
        if is_not && after_not {
            return Err(span_err(DOUBLE_NEGATION.to_string(), pest_span));
        }
        after_not = is_not;
    }
    let mut sources = Vec::new();
    let expr = build_expr(ctx, parts.into_iter())?;
    expr.for_each_atom(true, &mut |verb, _| {
        if verb.is_source() || verb.relationship().is_some() || verb.kinds().is_empty() {
            sources.push(verb.span().as_str().trim().to_string());
        }
    });
    if let Some(what) = sources.first() {
        return Err(takes_tests(what));
    }
    let hidden = PredicateExpr::Not(Box::new(expr));
    validate(&hidden, pest_span)?;
    Ok(Arc::new(CompoundVerb {
        span,
        expr: hidden,
        hiding: true,
    }))
}
