//! The context record: what a block gives the statements written in it.
//!
//! Beside its own command, every statement holds the record of its block
//! ([`BlockContext`]): the settings in force there by kind, the hidden
//! entries, and the relationship of the block's statements to the block's
//! owner, each with the place it was written and its structural identity.
//!
//! The record is filled by today's rules and by nothing else: by the
//! clone-or-skip that decides what a statement inherits
//! ([`crate::command::Command::derive`], which hands every term it clones to
//! [`BlockContext::carry`]), and by the relationship rules of
//! [`crate::parser_context::ParserContext`].  It describes; the command is
//! still derived as it always was, and everything executed is read from the
//! command.  [`BlockContext::describes`] says whether the two agree, and
//! every statement is checked against it when it is made.
//!
//! | kind | carried today by | in force |
//! |---|---|---|
//! | a predicate kind ([`Dimension`]: type, project, package, the two name filters; `select` is one and is never carried) | `project(…)`, `package(…)` always; a type word with `inherit(type)` or on a `context` line; `filter(…, inherit=true)`; an expression whose positive atoms all carry | until a statement writes its own of the kind (a carried value is replaced by an own one of its kind, until unit L2b; a statement's own terms never replace each other) |
//! | hidden | `ignore(…)`, an expression with no kind (`not "len"`) and `hide(…)` on a `context` line, always | along the whole path, never replaced |
//! | unit | `_`, always | along the whole path |
//! | relationship | `inherit(relationship)` (the statement's own word, to every statement below it), a `context` line (to every statement in braces); a word says how its own statement is reached from its parent | until a statement writes its own |
//! | limits | `limits(…)` unless `inherit=false` | per field, the nearest |
//! | label | `@@x`, `label("x", inherit=true)` | along the whole path |
//! | nesting | nothing: `unnest` and `nested` are never carried | |

use crate::command::Command;
use crate::relationship::Relationship;
use crate::span::Span;
use crate::verb::{Dimension, Verb, VerbClass};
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
    /// unit `_`) by its name.
    pub fn of_term(term: &dyn Verb) -> Identity {
        let mut h = Sha256::new();
        if let Some(filter) = term.as_filter() {
            h.update(b"filter");
            let predicate = match filter.get_composite_filter() {
                Some(filter) => NodePredicate::new(filter),
                // A filter that constrains nothing (a bare `any`).
                None => NodePredicate::and(Vec::new()),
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
    /// The kinds it is the setting of: what it holds in the slot cascade
    /// ([`Verb::dimensions`]), so what a statement's own term of one of them
    /// replaces.  None for a hidden entry or a unit.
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
    /// Words written on the owner of the braces, or carried from above.
    Written(Setting<Relationship>),
    /// No word: the bare scope.  Its edge is every relationship inside
    /// braces, and every reference at the top level.
    Bare(Relationship),
}

/// The relationship of a block's statements to the block's owner.
#[derive(Clone, Debug)]
pub struct BlockRelationship {
    in_force: InForce,
    /// It reaches the blocks below as well, until a statement writes its
    /// own: `inherit(relationship)`, or a `context` line.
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

/// The record of one block: what every statement written in it inherits.
#[derive(Clone, Debug)]
pub struct BlockContext {
    relationship: BlockRelationship,
    /// The predicate terms carried into the block, in the order the command
    /// keeps (and conjoins) them: the settings of the predicate kinds, the
    /// hidden entries and the units.  Kept in one list because the order of
    /// the conjunction is the order of the SQL.
    predicate: Vec<CarriedTerm>,
    /// Carried labels, in order.
    labels: Vec<Setting<Arc<dyn Verb>>>,
    /// Carried limits, in order: each field is set by the last that sets it
    /// ([`Command::limits`]), so an earlier one may be in force for no field.
    limits: Vec<Setting<Arc<dyn Verb>>>,
    /// A carried traversal marker.  None today: `unnest` and `nested` are
    /// never carried.
    nesting: Option<Setting<Arc<dyn Verb>>>,
}

impl BlockContext {
    /// The record of the top level, which nothing encloses: no term, and the
    /// bare relationship of a statement that relates to nothing.
    pub fn top_level() -> Self {
        Self::new(BlockRelationship::bare(Edge::EVERY_REFERENCE, false))
    }

    /// The record of a block whose relationship is `relationship`; its terms
    /// are those the clone-or-skip hands to [`Self::carry`].
    pub(crate) fn new(relationship: BlockRelationship) -> Self {
        BlockContext {
            relationship,
            predicate: Vec::new(),
            labels: Vec::new(),
            limits: Vec::new(),
            nesting: None,
        }
    }

    /// `term` is carried into the block (it was cloned into the command of a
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

    /// The setting of `kind` in force in the block.  A kind has one: a
    /// statement holds one expression of each kind, and its own replaces
    /// what was carried of the kind.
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

    /// The hidden entries: the carried predicate terms that hold no kind and
    /// select nothing, in the order they are carried.
    pub fn hidden(&self) -> impl Iterator<Item = &Setting<Arc<dyn Verb>>> {
        self.predicate
            .iter()
            .filter(|term| term.kinds.is_empty() && !term.setting.value.is_unit())
            .map(|term| &term.setting)
    }

    /// The carried units (`_`).
    pub fn units(&self) -> impl Iterator<Item = &Setting<Arc<dyn Verb>>> {
        self.predicate
            .iter()
            .filter(|term| term.setting.value.is_unit())
            .map(|term| &term.setting)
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

        // The other aspects accumulate: what was carried stays, first.
        let nesting: Vec<_> = self.nesting.iter().cloned().collect();
        for (aspect, record, terms) in [
            ("label", &self.labels[..], command.binding_terms()),
            ("limit", &self.limits[..], command.env_terms()),
            ("nesting", &nesting[..], command.relationship_terms()),
        ] {
            let carried = terms
                .iter()
                .take_while(|term| {
                    let span = term.span();
                    let whole = command.span();
                    span.start() < whole.start() || span.end() > whole.end()
                })
                .count();
            if carried != record.len() {
                return Err(format!(
                    "the command inherited {carried} {aspect} terms and the record carries {}",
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

    /// A kind carried by every block, and replaced by a statement's own term
    /// of the kind: below that statement, the record shows the place of the
    /// term in force, the statement's own.  `outer` and `inner` are the
    /// words, and the term of the kind among them.
    fn carried_and_replaced(kind: Dimension, outer: (&str, &str), inner: (&str, &str)) {
        let carried = format!(r#"{} "x" {{ "y" {{ "z" }} }}"#, outer.0);
        for words in [r#""y""#, r#""z""#] {
            let c = context(&carried, words);
            written_at(c.setting(kind).unwrap(), &carried, outer.1, 0);
        }
        assert_eq!(replaced(&carried, r#""y""#), 0);

        let replacing = format!(r#"{} "x" {{ {} "y" {{ "z" }} }}"#, outer.0, inner.0);
        let own = format!(r#"{} "y""#, inner.0);
        // The statement that writes its own still has the carried one in
        // its record; its own term replaced it in the command.
        let y = context(&replacing, &own);
        written_at(y.setting(kind).unwrap(), &replacing, outer.1, 0);
        assert_eq!(replaced(&replacing, &own), 1);
        let z = context(&replacing, r#""z""#);
        written_at(z.setting(kind).unwrap(), &replacing, inner.1, 0);
        assert_eq!(z.settings(kind).count(), 1);
    }

    /// A term that is all of its words.
    fn term(words: &str) -> (&str, &str) {
        (words, words)
    }

    #[test]
    fn a_project_is_carried_until_a_statement_writes_its_own() {
        carried_and_replaced(
            Dimension::Project,
            term(r#"project("a")"#),
            term(r#"project("b")"#),
        );
    }

    #[test]
    fn a_package_is_carried_until_a_statement_writes_its_own() {
        carried_and_replaced(
            Dimension::Package,
            term(r#"package("fmt")"#),
            term(r#"package("os")"#),
        );
    }

    #[test]
    fn a_type_carried_by_inherit_holds_until_a_statement_writes_its_own() {
        carried_and_replaced(
            Dimension::Type,
            ("func inherit(type)", "func"),
            ("data inherit(type)", "data"),
        );
        // Without `inherit(type)` a type word is its own statement's.
        assert!(context(r#"func "x" { "y" }"#, r#""y""#)
            .setting(Dimension::Type)
            .is_none());
        // A `context` line holds for every statement.
        let q = r#"context func; "x" { "y" }"#;
        written_at(
            context(q, r#""y""#).setting(Dimension::Type).unwrap(),
            q,
            "func",
            0,
        );
    }

    #[test]
    fn a_type_filter_carried_by_inherit_true_holds_until_replaced() {
        carried_and_replaced(
            Dimension::Type,
            term(r#"filter("type", "func", inherit=true)"#),
            term(r#"filter("type", "data", inherit=true)"#),
        );
    }

    /// A name filter is a name expression, so it stands on a statement with
    /// no other name (one expression per kind); carried, it is replaced by a
    /// statement's own of its kind.
    #[test]
    fn a_name_filter_carried_by_inherit_true_holds_until_replaced() {
        for (kind, outer, inner) in [
            (
                Dimension::FilterCompoundName,
                r#"filter("compound_name", "a", inherit=true)"#,
                r#"filter("compound_name", "b", inherit=true)"#,
            ),
            (
                Dimension::FilterExactName,
                r#"filter("exact_name", "a", inherit=true)"#,
                r#"filter("exact_name", "b", inherit=true)"#,
            ),
        ] {
            let carried = format!(r#"{outer} {{ func {{ "z" }} }}"#);
            for words in ["func", r#""z""#] {
                written_at(
                    context(&carried, words).setting(kind).unwrap(),
                    &carried,
                    outer,
                    0,
                );
            }
            let replacing = format!(r#"{outer} {{ {inner} {{ "z" }} }}"#);
            let own = context(&replacing, inner);
            written_at(own.setting(kind).unwrap(), &replacing, outer, 0);
            assert_eq!(replaced(&replacing, inner), 1);
            let z = context(&replacing, r#""z""#);
            written_at(z.setting(kind).unwrap(), &replacing, inner, 0);
            assert_eq!(z.settings(kind).count(), 1);
        }
    }

    /// Two type words of one statement are two type expressions side by
    /// side, refused (one expression per kind): they are never carried
    /// together, and a kind holds one carried term.  (`func("a") func
    /// inherit(type)` used to carry both, conjoined below.)
    #[test]
    fn two_type_words_are_never_carried_together() {
        assert!(parse(r#"func("a") func inherit(type) { "y" }"#).is_err());
        let q = r#"func("a") or func inherit(type) { "y" }"#;
        let c = context(q, r#""y""#);
        let types: Vec<_> = c.settings(Dimension::Type).collect();
        assert_eq!(types.len(), 1);
        written_at(types[0], q, r#"func("a") or func"#, 0);
    }

    #[test]
    fn two_writings_of_one_term_have_one_identity() {
        let q = r#"project("a") "x" { project("a") "y" { "z" } }"#;
        let y = context(q, r#"project("a") "y""#);
        let z = context(q, r#""z""#);
        let (outer, inner) = (
            y.setting(Dimension::Project).unwrap(),
            z.setting(Dimension::Project).unwrap(),
        );
        assert_eq!(outer.identity(), inner.identity());
        assert_ne!(outer.place().start(), inner.place().start());
        let other = context(r#"project("b") "x" { "y" }"#, r#""y""#);
        assert_ne!(
            other.setting(Dimension::Project).unwrap().identity(),
            outer.identity()
        );
    }

    #[test]
    fn a_relationship_is_its_statements_own_and_carries_with_inherit() {
        // A word is its own statement's: one block.
        let q = r#""a" { has "b" { "c" } }"#;
        let b = context(q, r#""b""#);
        written_at(b.relationship().setting().unwrap(), q, "has", 0);
        assert!(!b.relationship().carries());
        let c = context(q, r#""c""#);
        assert!(matches!(c.relationship().in_force(), InForce::Bare(_)));
        assert_eq!(c.relationship().relationship().expr().row_test(), Edge::ALL);

        // `inherit(relationship)` carries it until a statement writes its own.
        let q = r#""a" { has inherit(relationship) "b" { "c" } }"#;
        for words in [r#""b""#, r#""c""#] {
            let c = context(q, words);
            written_at(c.relationship().setting().unwrap(), q, "has", 0);
            assert!(c.relationship().carries());
        }
        let q = r#""a" { has inherit(relationship) "b" { refs "c" } }"#;
        written_at(
            context(q, r#""b""#).relationship().setting().unwrap(),
            q,
            "has",
            0,
        );
        let c = context(q, r#""c""#);
        written_at(c.relationship().setting().unwrap(), q, "refs", 0);
        assert!(!c.relationship().carries());

        // The statement's relationship to its parent is read from the record.
        let s = statement(q, r#""c""#);
        assert_eq!(
            s.edge_expr().row_test(),
            Word::named("refs").unwrap().edge()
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
        // A `context` line's word carries to every statement in braces.
        let q = r#"context has; "a" { "b" { "c" } }"#;
        let c = context(q, r#""c""#);
        written_at(c.relationship().setting().unwrap(), q, "has", 0);
        assert!(c.relationship().carries());
    }

    #[test]
    fn a_limit_is_carried_and_the_nearest_sets_each_field() {
        let q = r#"limits(symbols=5) "a" { "b" { "c" } }"#;
        let c = context(q, r#""c""#);
        written_at(c.symbols_limit().unwrap(), q, "limits(symbols=5)", 0);
        assert!(c.listing_limit().is_none());

        let q = r#"limits(symbols=5, listing=9) "a" { limits(symbols=3) "b" { "c" } }"#;
        // A limit is not among a statement's own words.
        let own = r#""b""#;
        written_at(
            context(q, own).symbols_limit().unwrap(),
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

        // `inherit=false` keeps it on its statement.
        let q = r#"limits(symbols=5, inherit=false) "a" { "b" }"#;
        assert!(context(q, r#""b""#).limits().is_empty());
    }

    #[test]
    fn a_label_with_inherit_is_carried_to_every_block() {
        let q = r#""a" @@l { "b" @@m { "c" } }"#;
        let b = context(q, r#""b" @@m"#);
        assert_eq!(b.labels().len(), 1);
        written_at(&b.labels()[0], q, "@@l", 0);
        let c = context(q, r#""c""#);
        assert_eq!(c.labels().len(), 2);
        written_at(&c.labels()[0], q, "@@l", 0);
        written_at(&c.labels()[1], q, "@@m", 0);
        assert!(context(r#""a" @l { "b" }"#, r#""b""#).labels().is_empty());
    }

    #[test]
    fn an_exclusion_is_hidden_along_the_whole_path() {
        // (Written `"a" not "len" { "b" not "make" … }` before one statement
        // held one name expression: a name and an exclusion side by side are
        // two.  On statements that name nothing, each exclusion is all the
        // statement writes.)
        let q = r#""a" { not "len" { not "make" { "c" { "d" } } } }"#;
        for words in [r#""c""#, r#""d""#] {
            let c = context(q, words);
            let hidden: Vec<_> = c.hidden().collect();
            assert_eq!(hidden.len(), 2, "two exclusions reach `{words}`");
            written_at(hidden[0], q, r#"not "len""#, 0);
            written_at(hidden[1], q, r#"not "make""#, 0);
            // Hidden entries hold no kind.
            assert!(c.predicate().iter().all(|t| t.kinds().is_empty()));
        }

        let q = r#"ignore("test") "a" { "b" { "c" } }"#;
        let hidden: Vec<_> = context(q, r#""c""#).hidden().cloned().collect();
        assert_eq!(hidden.len(), 1);
        written_at(&hidden[0], q, r#"ignore("test")"#, 0);

        // From a `context` line, to every statement, before it or after it;
        // the line's own statement keeps nothing.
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

    #[test]
    fn a_unit_is_carried() {
        let q = r#"_ { "b" }"#;
        let c = context(q, r#""b""#);
        let units: Vec<_> = c.units().collect();
        assert_eq!(units.len(), 1);
        written_at(units[0], q, "_", 0);
        assert!(c.hidden().next().is_none());
        assert!(units[0].value().is_unit());
    }

    #[test]
    fn nesting_is_not_carried() {
        for marker in ["unnest", "nested"] {
            let q = format!(r#""a" {marker} {{ "b" {{ "c" }} }}"#);
            assert!(context(&q, r#""b""#).nesting().is_none());
            assert!(context(&q, r#""c""#).nesting().is_none());
        }
    }

    /// The record holds the term the command holds, not a copy of it.
    #[test]
    fn a_setting_is_the_carried_term() {
        let q = r#"project("a") "x" { "y" }"#;
        let y = statement(q, r#""y""#);
        let held: &Arc<dyn Verb> = &y.command().inherited_predicate()[0];
        let recorded = y.context().setting(Dimension::Project).unwrap().value();
        assert!(Arc::ptr_eq(held, recorded));
    }
}
