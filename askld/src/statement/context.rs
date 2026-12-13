//! The context record: what a block gives the statements written in it.
//!
//! Beside its own command, every statement holds the record of its block
//! ([`BlockContext`]): the settings in force there by kind, the hidden
//! list and what is shown again, and the relationship of the block's statements to the block's
//! owner, each with the place it was written and its structural identity.
//!
//! The record is filled by the rules of carrying and by nothing else: by
//! the clone that gives a statement what holds for its block
//! ([`crate::command::Command::derive`], which hands every term it clones to
//! [`BlockContext::carry`]), and by the relationship rules of
//! [`crate::parser_context::ParserContext`].  It describes; everything
//! executed is read from the command.  [`BlockContext::describes`] says
//! whether the two agree, and every statement is checked against it when it
//! is made.
//!
//! NOTHING CARRIES BY ITSELF (`DECISIONS.md` §2): a word written on a
//! statement acts on that statement only, and what holds for a block is
//! written on a `context` line of it.  Such a line holds for every statement
//! of its block at any depth, and not for the statement that owns the
//! braces.
//!
//! | kind | held for a block by | in force |
//! |---|---|---|
//! | a predicate kind ([`Dimension`]: type, project, package) | a `context` line | until a nearer `context` line sets the kind; a statement's own term of the kind replaces it for that statement only |
//! | hidden | `hide(…)` on a `context` line | along the whole path, never replaced; hidings add up |
//! | shown again | `unhide(…)` or a bare `unhide` on a `context` line | for what is hidden farther out, along the whole path |
//! | a setting cancelled | `any(type)`, `any(project)`, `any(package)` on a `context` line | as a setting of its kind |
//! | relationship | a `context` line | until a nearer `context` line sets it; a statement's own word replaces it for that statement only |
//! | limits | `limits(…)` on a `context` line | per field, the nearest |
//! | nesting | `unnest` or `nested` on a `context` line | until a nearer `context` line sets it |
//!
//! A name, a source, a label and `not E` are never on a `context` line, so
//! never in a record.
//!
//! The hidden set a statement selects under is compiled from the record's
//! hidden list and what is shown again, with the depth of each entry, and
//! the statement's own hiding words
//! ([`crate::statement::hidden::hidden_set`]).

use crate::command::Command;
use crate::relationship::Relationship;
use crate::span::Span;
use crate::verb::{Dimension, Hiding, Verb, VerbClass};
use index::db_diesel::{NodePredicate, TraversalMode};
use index::edge::{Edge, EdgeExpr};
use sha2::{Digest, Sha256};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The structural identity of a written setting: two writings of the same
/// term have the same identity, wherever they stand.  A predicate term's is
/// the canonical hash of its predicate ([`NodePredicate::hash_into`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity([u8; 32]);

impl Identity {
    /// The identity of a term.  Every term has one, by what it is: a filter
    /// by its predicate, a limit by its numbers, a label by its name, a
    /// traversal marker by its mode, and a term that says none of those (the
    /// unit the parser gives a statement without words) by its name.
    pub fn of_term(term: &dyn Verb) -> Identity {
        let mut h = Sha256::new();
        if let Some(hiding) = term.hiding() {
            // What it hides or shows again; the depth is where it stands.
            let (word, filter) = match hiding {
                Hiding::Hide { hidden, .. } => (b"hide".as_slice(), Some(hidden)),
                Hiding::Unhide { shown, .. } => (b"unhide".as_slice(), shown),
            };
            h.update(word);
            if let Some(filter) = filter {
                NodePredicate::new(filter).hash_into(&mut h);
            }
        } else if let Some(filter) = term.as_filter() {
            h.update(b"filter");
            let predicate = match filter.get_composite_filter() {
                Some(filter) => NodePredicate::new(filter),
                // A filter that constrains nothing (a bare `any`, an
                // `any(kind)`): which kinds it holds tells them apart.
                None => {
                    for dimension in term.dimensions() {
                        format!("{dimension:?}").hash(&mut Feed(&mut h));
                    }
                    NodePredicate::and(Vec::new())
                }
            };
            predicate.hash_into(&mut h);
        } else if let Some(limits) = term.as_limits() {
            h.update(b"limits");
            for field in [limits.symbols, limits.listing] {
                field.hash(&mut Feed(&mut h));
            }
        } else if let Some(labeler) = term.as_labeler() {
            h.update(b"label");
            labeler.get_label().hash(&mut Feed(&mut h));
        } else if let Some(mode) = term.traversal_mode() {
            h.update(b"nesting");
            h.update(match mode {
                TraversalMode::Unfolded => b"unfolded".as_slice(),
                TraversalMode::Unnest => b"unnest".as_slice(),
                TraversalMode::Nested => b"nested".as_slice(),
            });
        } else {
            h.update(b"term");
            term.name().hash(&mut Feed(&mut h));
        }
        Identity(h.finalize().into())
    }

    /// The identity of a relationship: the edge expression it asks for,
    /// whichever words and in whichever order they asked for it.  It hashes
    /// as the edge it wraps (`EdgeExpr`'s `Hash`), so the identity is the
    /// one it always was.
    pub fn of_relationship(relationship: &Relationship) -> Identity {
        let mut h = Sha256::new();
        h.update(b"relationship");
        relationship.expr().hash(&mut Feed(&mut h));
        Identity(h.finalize().into())
    }
}

/// Feeds what a value hashes through [`Hash`] into a SHA-256, so values
/// that derive `Hash` and nothing else have an identity too.
struct Feed<'a>(&'a mut Sha256);

impl Hasher for Feed<'_> {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// Never read: the digest is the SHA-256 being fed.
    fn finish(&self) -> u64 {
        unreachable!("an identity is the SHA-256 digest, not a u64")
    }
}

/// One setting as it was written: its value (today's term, unchanged), the
/// place it was written (the span of the term in the query: its byte range,
/// and so the statement whose words hold it), and its structural identity.
#[derive(Clone, Debug)]
pub struct Setting<V> {
    value: V,
    place: Span,
    identity: Identity,
}

impl<V> Setting<V> {
    pub fn value(&self) -> &V {
        &self.value
    }

    pub fn place(&self) -> &Span {
        &self.place
    }

    pub fn identity(&self) -> Identity {
        self.identity
    }
}

impl Setting<Arc<dyn Verb>> {
    /// A carried term, written at its own span in `source`.
    fn term(term: &Arc<dyn Verb>, source: &Arc<String>) -> Self {
        Setting {
            place: Span::from_pest(term.span(), source.clone()),
            identity: Identity::of_term(term.as_ref()),
            value: term.clone(),
        }
    }

    /// The same term, written at the same place.
    fn is(&self, term: &Arc<dyn Verb>) -> bool {
        let span = term.span();
        self.identity == Identity::of_term(term.as_ref())
            && (self.place.start(), self.place.end()) == (span.start(), span.end())
    }
}

impl Setting<Relationship> {
    /// A relationship written by the words at `place`.
    pub fn relationship(relationship: Relationship, place: Span) -> Self {
        Setting {
            identity: Identity::of_relationship(&relationship),
            value: relationship,
            place,
        }
    }
}

/// A predicate term carried into a block, with the kinds it holds.
#[derive(Clone, Debug)]
pub struct CarriedTerm {
    setting: Setting<Arc<dyn Verb>>,
    /// The kinds it is the setting of ([`Verb::dimensions`]), so what a
    /// nearer `context` line, or a statement's own term, of one of them
    /// replaces.
    kinds: Vec<Dimension>,
}

impl CarriedTerm {
    pub fn setting(&self) -> &Setting<Arc<dyn Verb>> {
        &self.setting
    }

    pub fn kinds(&self) -> &[Dimension] {
        &self.kinds
    }

    /// A term with no kind is never replaced: it holds along the path.
    fn is_replaceable(&self) -> bool {
        !self.kinds.is_empty()
    }
}

/// The relationship in force in a block.
#[derive(Clone, Debug)]
pub enum InForce {
    /// Words written: the statement's own, or a `context` line's.
    Written(Setting<Relationship>),
    /// No word: the bare scope.  Its edge is every relationship inside
    /// braces, and every reference at the top level.
    Bare(Relationship),
}

/// The relationship of a block's statements to the block's owner.
#[derive(Clone, Debug)]
pub struct BlockRelationship {
    in_force: InForce,
    /// It holds for the blocks below as well, until a nearer `context` line
    /// sets one: it is a `context` line's.
    carries: bool,
}

impl BlockRelationship {
    pub fn written(setting: Setting<Relationship>, carries: bool) -> Self {
        BlockRelationship {
            in_force: InForce::Written(setting),
            carries,
        }
    }

    pub fn bare(edge: Edge, carries: bool) -> Self {
        BlockRelationship {
            in_force: InForce::Bare(Relationship::unwritten(EdgeExpr::row(edge))),
            carries,
        }
    }

    /// This one, carried a block further down.
    pub fn carried(&self) -> Self {
        BlockRelationship {
            in_force: self.in_force.clone(),
            carries: true,
        }
    }

    pub fn in_force(&self) -> &InForce {
        &self.in_force
    }

    /// Today's value, unchanged: the edge, and the words that asked for it.
    pub fn relationship(&self) -> &Relationship {
        match &self.in_force {
            InForce::Written(setting) => setting.value(),
            InForce::Bare(relationship) => relationship,
        }
    }

    /// Where it was written; `None` for the bare scope.
    pub fn setting(&self) -> Option<&Setting<Relationship>> {
        match &self.in_force {
            InForce::Written(setting) => Some(setting),
            InForce::Bare(_) => None,
        }
    }

    pub fn carries(&self) -> bool {
        self.carries
    }
}

/// Every kind, in the order a record is printed (`askl explain`).
pub const KINDS: [Dimension; 4] = [
    Dimension::Project,
    Dimension::Package,
    Dimension::Type,
    Dimension::All,
];

/// What of a block's record holds for one statement of it
/// ([`BlockContext::holding`]).
pub struct Holding<'a> {
    /// The settings of each kind the statement is executed under, in the
    /// order the record is printed.
    pub kinds: [(Dimension, Vec<&'a Setting<Arc<dyn Verb>>>); 4],
    /// The relationship of a `context` line, when it is the one in force.
    pub line_relationship: Option<&'a Setting<Relationship>>,
    /// The hidden list and what is shown again, outside in: all of it.
    pub hiding: &'a [Setting<Arc<dyn Verb>>],
    /// The limits that set a field of the statement's limits.
    pub limits: Vec<&'a Setting<Arc<dyn Verb>>>,
    pub labels: &'a [Setting<Arc<dyn Verb>>],
    /// The nesting of a `context` line, when it is the one in force.
    pub nesting: Option<&'a Setting<Arc<dyn Verb>>>,
}

/// The record of one block: what every statement written in it inherits.
#[derive(Clone, Debug)]
pub struct BlockContext {
    relationship: BlockRelationship,
    /// The relationship a `context` line holds for the block, with its
    /// place; kept when a statement's own word replaces it for that
    /// statement ([`Self::with_relationship`]).
    line_relationship: Option<Setting<Relationship>>,
    /// The predicate terms carried into the block, in the order the command
    /// keeps (and conjoins) them: the settings of the predicate kinds.  Kept
    /// in one list because the order of the conjunction is the order of the
    /// SQL.
    predicate: Vec<CarriedTerm>,
    /// The hiding words carried into the block, outside in: the hidden list
    /// (`hide(…)`) and what is shown again (`unhide(…)`, a bare `unhide`),
    /// each with its place and, in the word, its depth.
    hiding: Vec<Setting<Arc<dyn Verb>>>,
    /// Carried labels, in order.
    labels: Vec<Setting<Arc<dyn Verb>>>,
    /// Carried limits, in order: each field is set by the last that sets it
    /// ([`Command::limits`]), so an earlier one may be in force for no field.
    limits: Vec<Setting<Arc<dyn Verb>>>,
    /// The traversal marker a `context` line holds for the block.
    nesting: Option<Setting<Arc<dyn Verb>>>,
}

impl BlockContext {
    /// The record of the top level, which nothing encloses: no term, and the
    /// bare relationship of a statement that relates to nothing.
    pub fn top_level() -> Self {
        Self::new(BlockRelationship::bare(Edge::EVERY_REFERENCE, false))
    }

    /// The record of a block whose relationship is `relationship`; its terms
    /// are those the clone hands to [`Self::carry`].
    pub(crate) fn new(relationship: BlockRelationship) -> Self {
        let line_relationship = relationship
            .setting()
            .filter(|_| relationship.carries())
            .cloned();
        BlockContext {
            line_relationship,
            relationship,
            predicate: Vec::new(),
            hiding: Vec::new(),
            labels: Vec::new(),
            limits: Vec::new(),
            nesting: None,
        }
    }

    /// `term` holds for the block (it was cloned into the command of a
    /// statement written there), as written in `source`.  Each term goes to
    /// the entry of its aspect, which is the aspect the command keeps it in.
    pub(crate) fn carry(&mut self, term: &Arc<dyn Verb>, source: &Arc<String>) {
        let setting = Setting::term(term, source);
        match term.class() {
            VerbClass::Predicate => self.predicate.push(CarriedTerm {
                setting,
                kinds: term.dimensions(),
            }),
            VerbClass::Relationship => self.nesting = Some(setting),
            VerbClass::Binding => self.labels.push(setting),
            VerbClass::Env => self.limits.push(setting),
            VerbClass::Hiding => self.hiding.push(setting),
        }
    }

    /// The same record with no carried term: what a `context` line's own
    /// statement keeps, whose command drops what it inherited
    /// ([`crate::parser_context::ParserContext::command`]).
    pub(crate) fn without_terms(&self) -> Self {
        Self::new(self.relationship.clone())
    }

    /// The same record, reached from its parent by `relationship`: what a
    /// statement's own word makes of the record of its block.
    pub(crate) fn with_relationship(&self, relationship: BlockRelationship) -> Self {
        BlockContext {
            relationship,
            ..self.clone()
        }
    }

    pub fn relationship(&self) -> &BlockRelationship {
        &self.relationship
    }

    /// The relationship a `context` line holds for the block, if one does,
    /// whatever the statement wrote for itself.
    pub fn line_relationship(&self) -> Option<&Setting<Relationship>> {
        self.line_relationship.as_ref()
    }

    /// The setting of `kind` in force in the block.  A kind has one: the
    /// nearest `context` line's.
    pub fn setting(&self, kind: Dimension) -> Option<&Setting<Arc<dyn Verb>>> {
        self.settings(kind).next()
    }

    /// Every carried term that holds `kind`, in order.
    pub fn settings(&self, kind: Dimension) -> impl Iterator<Item = &Setting<Arc<dyn Verb>>> {
        self.predicate
            .iter()
            .filter(move |term| term.kinds.contains(&kind))
            .map(|term| &term.setting)
    }

    /// The hidden list: the `hide(…)` of the `context` lines around the
    /// block, from the outside in.
    pub fn hidden(&self) -> impl Iterator<Item = &Setting<Arc<dyn Verb>>> {
        self.hiding
            .iter()
            .filter(|setting| matches!(setting.value.hiding(), Some(Hiding::Hide { .. })))
    }

    /// What is shown again: the `unhide(…)` and bare `unhide` of the
    /// `context` lines around the block, from the outside in.
    pub fn shown_again(&self) -> impl Iterator<Item = &Setting<Arc<dyn Verb>>> {
        self.hiding
            .iter()
            .filter(|setting| matches!(setting.value.hiding(), Some(Hiding::Unhide { .. })))
    }

    /// The hidden list and what is shown again, as the lines stand from the
    /// outside in.
    pub fn hiding(&self) -> &[Setting<Arc<dyn Verb>>] {
        &self.hiding
    }

    /// Every carried predicate term, in order.
    pub fn predicate(&self) -> &[CarriedTerm] {
        &self.predicate
    }

    pub fn labels(&self) -> &[Setting<Arc<dyn Verb>>] {
        &self.labels
    }

    pub fn limits(&self) -> &[Setting<Arc<dyn Verb>>] {
        &self.limits
    }

    /// The carried limit in force for `symbols=`: the last that sets it.
    pub fn symbols_limit(&self) -> Option<&Setting<Arc<dyn Verb>>> {
        self.limits
            .iter()
            .rfind(|s| s.value.as_limits().is_some_and(|l| l.symbols.is_some()))
    }

    /// The carried limit in force for `listing=`: the last that sets it.
    pub fn listing_limit(&self) -> Option<&Setting<Arc<dyn Verb>>> {
        self.limits
            .iter()
            .rfind(|s| s.value.as_limits().is_some_and(|l| l.listing.is_some()))
    }

    pub fn nesting(&self) -> Option<&Setting<Arc<dyn Verb>>> {
        self.nesting.as_ref()
    }

    /// WHAT HOLDS FOR THE STATEMENT (unit N8): the record's settings that
    /// `command`, the command of a statement written in the block, is
    /// executed under, by what the command reads of each aspect, so that
    /// whatever the command does, this says: a setting of a kind while the
    /// command still holds it (its own term of the kind replaced it
    /// otherwise, [`Command::extend`]); the relationship of a `context` line
    /// while it is the one in force (the statement's own word replaced it
    /// otherwise); a limit while it sets a field no later term sets
    /// ([`Command::limits`]); the nesting while no later marker replaces it
    /// ([`Command::traversal_mode`]); the hidden list and what is shown
    /// again always (they add up).  In the order of the record.
    pub fn holding<'a>(&'a self, command: &'a Command) -> Holding<'a> {
        let held = |kind: Dimension| -> Vec<&'a Setting<Arc<dyn Verb>>> {
            self.settings(kind)
                .filter(|setting| command.inherited_predicate().iter().any(|t| setting.is(t)))
                .collect()
        };
        let line_relationship = self.line_relationship().filter(|line| {
            self.relationship.setting().is_some_and(|in_force| {
                in_force.identity == line.identity
                    && (in_force.place.start(), in_force.place.end())
                        == (line.place.start(), line.place.end())
            })
        });
        // The last term of the command that sets a field of a limit, for
        // each field ([`Command::limits`]).
        let last_setting = |field: fn(&crate::verb::Limits) -> bool| {
            command
                .all_verbs()
                .filter(|v| v.as_limits().is_some_and(|l| field(&l)))
                .last()
        };
        let symbols = last_setting(|l| l.symbols.is_some());
        let listing = last_setting(|l| l.listing.is_some());
        let limits = self
            .limits
            .iter()
            .filter(|setting| {
                symbols.is_some_and(|t| setting.is(t)) || listing.is_some_and(|t| setting.is(t))
            })
            .collect();
        let marker = command
            .all_verbs()
            .filter(|v| v.traversal_mode().is_some())
            .last();
        let nesting = self
            .nesting
            .as_ref()
            .filter(|setting| marker.is_some_and(|t| setting.is(t)));
        Holding {
            kinds: KINDS.map(|kind| (kind, held(kind))),
            line_relationship,
            hiding: &self.hiding,
            limits,
            labels: &self.labels,
            nesting,
        }
    }

    /// Whether this record describes what `command` inherited: every term
    /// of each aspect the command holds from the enclosing scopes is the
    /// record's, the same term at the same place, in the same order; and
    /// the only entries of the record the command no longer holds are
    /// settings of a kind, which the statement's own terms replaced.  On
    /// success, how many were replaced: none for a command that has no own
    /// term yet ([`Command::derive`]).
    pub fn describes(&self, command: &Command) -> Result<usize, String> {
        let inherited = command.inherited_predicate();
        let mut held = inherited.iter().peekable();
        let mut replaced = 0;
        for entry in &self.predicate {
            match held.peek() {
                Some(term) if entry.setting.is(term) => {
                    held.next();
                }
                _ if entry.is_replaceable() => replaced += 1,
                _ => {
                    return Err(format!(
                        "the record carries `{}` (kind-less, so never replaced), and the \
                         command does not hold it",
                        entry.setting.place.as_str()
                    ))
                }
            }
        }
        if let Some(term) = held.next() {
            return Err(format!(
                "the command inherited `{}`, which the record does not carry",
                term.span().as_str()
            ));
        }

        // The other aspects accumulate: what holds for the block stays, first.
        let nesting: Vec<_> = self.nesting.iter().cloned().collect();
        for (aspect, record, terms) in [
            ("label", &self.labels[..], command.inherited_binding_terms()),
            ("limit", &self.limits[..], command.inherited_env_terms()),
            ("hiding", &self.hiding[..], command.inherited_hiding_terms()),
            (
                "nesting",
                &nesting[..],
                command.inherited_relationship_terms(),
            ),
        ] {
            if terms.len() != record.len() {
                return Err(format!(
                    "the command inherited {} {aspect} terms and the record carries {}",
                    terms.len(),
                    record.len()
                ));
            }
            if let Some((setting, term)) = record.iter().zip(terms).find(|(s, t)| !s.is(t)) {
                return Err(format!(
                    "the record carries {aspect} `{}` where the command holds `{}`",
                    setting.place.as_str(),
                    term.span().as_str()
                ));
            }
        }
        Ok(replaced)
    }
}

#[cfg(test)]
mod tests {
    use super::{BlockContext, InForce, Setting};
    use crate::parser::parse;
    use crate::relationship::Word;
    use crate::statement::Statement;
    use crate::verb::{Dimension, Verb};
    use index::edge::Edge;
    use std::rc::Rc;
    use std::sync::Arc;

    /// The statement of `query` whose own words are `words`.
    fn statement(query: &str, words: &str) -> Rc<Statement> {
        fn find(scope_of: &Rc<Statement>, words: &str) -> Option<Rc<Statement>> {
            scope_of.scope().statements().find_map(|s| {
                if s.command().own_words().as_deref() == Some(words) {
                    Some(s)
                } else {
                    find(&s, words)
                }
            })
        }
        let root = parse(query).unwrap_or_else(|e| panic!("`{query}` parses: {e}"));
        find(&root, words).unwrap_or_else(|| panic!("`{query}` has a statement `{words}`"))
    }

    /// The setting was written at the `nth` occurrence of `text` in
    /// `query` (a term's span runs on over the blanks after it).
    fn written_at<V>(setting: &Setting<V>, query: &str, text: &str, nth: usize) {
        let start = query
            .match_indices(text)
            .nth(nth)
            .unwrap_or_else(|| panic!("`{text}` occurs in `{query}` fewer than {} times", nth + 1))
            .0;
        assert_eq!(
            (setting.place().start(), setting.place().as_str().trim_end()),
            (start, text),
            "`{text}` (occurrence {nth}) is the place of the setting"
        );
    }

    fn context(query: &str, words: &str) -> BlockContext {
        statement(query, words).context().clone()
    }

    /// The statement's own terms replaced this many settings of its record.
    fn replaced(query: &str, words: &str) -> usize {
        let s = statement(query, words);
        s.context()
            .describes(s.command())
            .expect("the record describes it")
    }

    /// A kind held for a block by its `context` line: for every statement
    /// of the braces at any depth, not for their owner; a statement's own
    /// term of the kind replaces it for that statement only; a nearer line
    /// replaces it for its block.  `outer` and `inner` are two terms of the
    /// kind.
    fn held_for_the_block(kind: Dimension, outer: &str, inner: &str) {
        let q = format!(r#""x" {{ context {outer}; "y" {{ "z" }} }}"#);
        assert!(context(&q, r#""x""#).setting(kind).is_none());
        for words in [r#""y""#, r#""z""#] {
            let c = context(&q, words);
            written_at(c.setting(kind).unwrap(), &q, outer, 0);
            assert_eq!(c.settings(kind).count(), 1);
        }
        assert_eq!(replaced(&q, r#""y""#), 0);

        // A statement's own term replaces it for that statement, and not
        // below it.
        let q = format!(r#""x" {{ context {outer}; {inner} "y" {{ "z" }} }}"#);
        let own = format!(r#"{inner} "y""#);
        written_at(context(&q, &own).setting(kind).unwrap(), &q, outer, 0);
        assert_eq!(replaced(&q, &own), 1);
        written_at(context(&q, r#""z""#).setting(kind).unwrap(), &q, outer, 0);
        assert_eq!(replaced(&q, r#""z""#), 0);

        // A nearer line replaces it for its block.
        let q = format!(r#""x" {{ context {outer}; "y" {{ context {inner}; "z" }} }}"#);
        written_at(context(&q, r#""y""#).setting(kind).unwrap(), &q, outer, 0);
        let z = context(&q, r#""z""#);
        written_at(z.setting(kind).unwrap(), &q, inner, 0);
        assert_eq!(z.settings(kind).count(), 1);

        // Nothing carries by itself: a statement's own term is its own.
        let q = format!(r#"{outer} "x" {{ "y" {{ "z" }} }}"#);
        for words in [r#""y""#, r#""z""#] {
            assert!(context(&q, words).setting(kind).is_none());
        }
    }

    #[test]
    fn a_project_holds_for_the_block_of_its_context_line() {
        held_for_the_block(Dimension::Project, r#"project("a")"#, r#"project("b")"#);
    }

    #[test]
    fn a_package_holds_for_the_block_of_its_context_line() {
        held_for_the_block(Dimension::Package, r#"package("fmt")"#, r#"package("os")"#);
    }

    #[test]
    fn a_type_holds_for_the_block_of_its_context_line() {
        held_for_the_block(Dimension::Type, "func", "data");
        // At the top level the block is the whole query.
        let q = r#"context func; "x" { "y" }"#;
        for words in [r#""x""#, r#""y""#] {
            written_at(
                context(q, words).setting(Dimension::Type).unwrap(),
                q,
                "func",
                0,
            );
        }
    }

    #[test]
    fn two_writings_of_one_term_have_one_identity() {
        let q = r#""x" { context project("a"); "y" { context project("a"); "z" } }"#;
        let y = context(q, r#""y""#);
        let z = context(q, r#""z""#);
        let (outer, inner) = (
            y.setting(Dimension::Project).unwrap(),
            z.setting(Dimension::Project).unwrap(),
        );
        assert_eq!(outer.identity(), inner.identity());
        assert_ne!(outer.place().start(), inner.place().start());
        let other = context(r#""x" { context project("b"); "y" }"#, r#""y""#);
        assert_ne!(
            other.setting(Dimension::Project).unwrap().identity(),
            outer.identity()
        );
    }

    #[test]
    fn a_relationship_is_its_statements_own_and_a_context_line_holds_it_for_a_block() {
        // A word is its own statement's: one block.
        let q = r#""a" { has "b" { "c" } }"#;
        let b = context(q, r#""b""#);
        written_at(b.relationship().setting().unwrap(), q, "has", 0);
        assert!(!b.relationship().carries());
        assert!(b.line_relationship().is_none());
        let c = context(q, r#""c""#);
        assert!(matches!(c.relationship().in_force(), InForce::Bare(_)));
        assert_eq!(c.relationship().relationship().expr().row_test(), Edge::ALL);

        // A `context` line holds it for every statement of its block.
        let q = r#""a" { context has; "b" { "c" } }"#;
        assert!(context(q, r#""a""#).relationship().setting().is_none());
        for words in [r#""b""#, r#""c""#] {
            let c = context(q, words);
            written_at(c.relationship().setting().unwrap(), q, "has", 0);
            assert!(c.relationship().carries());
            written_at(c.line_relationship().unwrap(), q, "has", 0);
        }
        // A statement's own word replaces it for that statement only.
        let q = r#""a" { context has; refs "b" { "c" } }"#;
        let b = context(q, r#""b""#);
        written_at(b.relationship().setting().unwrap(), q, "refs", 0);
        written_at(b.line_relationship().unwrap(), q, "has", 0);
        written_at(
            context(q, r#""c""#).relationship().setting().unwrap(),
            q,
            "has",
            0,
        );
        // The statement's relationship to its parent is read from the record.
        assert_eq!(
            statement(q, r#""b""#).edge_expr().row_test(),
            Word::named("refs").unwrap().edge()
        );
        assert_eq!(
            statement(q, r#""c""#).edge_expr().row_test(),
            Word::named("has").unwrap().edge()
        );
        // A nearer line replaces it for its block.
        let q = r#""a" { context has; "b" { context refs; "c" } }"#;
        written_at(
            context(q, r#""c""#).relationship().setting().unwrap(),
            q,
            "refs",
            0,
        );
    }

    #[test]
    fn the_top_level_relates_to_nothing() {
        let c = context(r#""a" { "b" }"#, r#""a""#);
        assert!(c.relationship().setting().is_none());
        assert_eq!(
            c.relationship().relationship().expr().row_test(),
            Edge::EVERY_REFERENCE
        );
        // A top-level `context` line's word holds for every statement in
        // braces.
        let q = r#"context has; "a" { "b" { "c" } }"#;
        let c = context(q, r#""c""#);
        written_at(c.relationship().setting().unwrap(), q, "has", 0);
        assert!(c.relationship().carries());
    }

    #[test]
    fn a_limit_holds_for_its_block_and_the_nearest_sets_each_field() {
        let q = r#""a" { context limits(symbols=5); "b" { "c" } }"#;
        assert!(context(q, r#""a""#).limits().is_empty());
        let c = context(q, r#""c""#);
        written_at(c.symbols_limit().unwrap(), q, "limits(symbols=5)", 0);
        assert!(c.listing_limit().is_none());

        let q = r#""a" { context limits(symbols=5, listing=9); "b" { context limits(symbols=3); "c" } }"#;
        written_at(
            context(q, r#""b""#).symbols_limit().unwrap(),
            q,
            "limits(symbols=5, listing=9)",
            0,
        );
        let c = context(q, r#""c""#);
        assert_eq!(c.limits().len(), 2);
        written_at(c.symbols_limit().unwrap(), q, "limits(symbols=3)", 0);
        written_at(
            c.listing_limit().unwrap(),
            q,
            "limits(symbols=5, listing=9)",
            0,
        );

        // A statement's own limit is its own.
        let q = r#"limits(symbols=5) "a" { "b" }"#;
        assert!(context(q, r#""b""#).limits().is_empty());
    }

    #[test]
    fn a_label_is_never_held_for_a_block() {
        assert!(context(r#""a" @l { "b" }"#, r#""b""#).labels().is_empty());
    }

    #[test]
    fn hidings_add_up_along_the_nesting() {
        let q = r#""a" { context hide("len"); "b" { context hide("make"); "c" { "d" } } }"#;
        assert!(context(q, r#""a""#).hidden().next().is_none());
        let b: Vec<_> = context(q, r#""b""#).hidden().cloned().collect();
        assert_eq!(b.len(), 1);
        written_at(&b[0], q, r#"hide("len")"#, 0);
        for words in [r#""c""#, r#""d""#] {
            let c = context(q, words);
            let hidden: Vec<_> = c.hidden().collect();
            assert_eq!(hidden.len(), 2, "two hidings reach `{words}`");
            written_at(hidden[0], q, r#"hide("len")"#, 0);
            written_at(hidden[1], q, r#"hide("make")"#, 0);
            // Hiding words are no settings of a kind: they are in the
            // hidden list, not among the predicate's terms.
            assert!(c.predicate().is_empty());
            assert_eq!(c.hiding().len(), 2);
        }

        // From a top-level `context` line, to every statement, before it or
        // after it; the line's own statement keeps nothing.
        for q in [
            r#"context hide("len"); "a" { "b" }"#,
            r#""a" { "b" }; context hide("len")"#,
        ] {
            for words in [r#""a""#, r#""b""#] {
                let c = context(q, words);
                written_at(c.hidden().next().unwrap(), q, r#"hide("len")"#, 0);
            }
        }
    }

    /// What a statement writes for itself reaches none of its braces: a
    /// `not E`, a `hide(E)`, a nesting word.
    #[test]
    fn a_statements_own_words_stay_on_it() {
        for (q, below) in [
            (r#""a" { not "len" { "c" } }"#, r#""c""#),
            (r#""a" hide("len") { "b" }"#, r#""b""#),
            (r#""a" unnest { "b" { "c" } }"#, r#""c""#),
            (r#""a" nested { "b" }"#, r#""b""#),
        ] {
            let c = context(q, below);
            assert!(c.predicate().is_empty(), "`{q}`: nothing reaches `{below}`");
            assert!(c.nesting().is_none(), "`{q}`: no nesting reaches `{below}`");
        }
    }

    #[test]
    fn nesting_holds_for_the_block_of_its_context_line() {
        for marker in ["unnest", "nested"] {
            let q = format!(r#""a" {{ context {marker}; "b" {{ "c" }} }}"#);
            assert!(context(&q, r#""a""#).nesting().is_none());
            for words in [r#""b""#, r#""c""#] {
                written_at(context(&q, words).nesting().unwrap(), &q, marker, 0);
            }
        }
    }

    /// The record holds the term the command holds, not a copy of it.
    #[test]
    fn a_setting_is_the_held_term() {
        let q = r#""x" { context project("a"); "y" }"#;
        let y = statement(q, r#""y""#);
        let held: &Arc<dyn Verb> = &y.command().inherited_predicate()[0];
        let recorded = y.context().setting(Dimension::Project).unwrap().value();
        assert!(Arc::ptr_eq(held, recorded));
    }
}
