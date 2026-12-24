use crate::cfg::ControlFlowGraph;
use crate::diagnostic::Diagnostic;
use crate::execution_context::ExecutionContext;
use crate::parser::Rule;
use crate::span::Span;
use crate::statement::context::BlockContext;
use crate::statement::predicate::StatementPredicate;
use crate::statement::Statement;
use crate::verb::{
    Filter, LabelResolutions, Labeler, LayerShardPopulate, LayerSpec, LiteralFailed,
    RootShardPopulate, SelectionShardPopulate, Selector, SelectorId, Verb, VerbClass,
};
use anyhow::Result;
use core::fmt::Debug;
use index::db_diesel::{
    CompositeFilter, EphContext, NodePredicate, ScopeContext, Selection, SymbolInstanceIdMixin,
    TraversalMode,
};
use index::db_diesel::{FamilyDemands, ReadBound, Set, Whole};
use index::symbols::SymbolInstanceId;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// Which shard of a root's cache entry a [`LayerActivation`] refers to —
/// re-exported from the index crate, which produces the layers in this
/// exact role order.
pub use index::db_diesel::ShardRole;

/// One ephemeral-layer touch by a statement: either the layer was freshly
/// created and populated in this call (`created = true`), or the statement
/// hit an existing cache row (`created = false`).  `truncated` mirrors the
/// persistent `layers.truncated` flag as observed by this call.
///
/// Recorded on [`ExecutionContext::layer_activations`] so tests can assert
/// cache behaviour (populate vs reuse) directly instead of inferring it
/// from eph instance IDs.  A layer-creating statement records activations
/// per visible root, roots ascending; within a root, the root shard first,
/// then the selection shard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerActivation {
    /// The root whose chain this layer joined.
    pub root_id: i64,
    pub layer_id: i64,
    pub created: bool,
    pub truncated: bool,
    pub role: ShardRole,
}

/// Result of computing initial selections for a statement's selectors.
/// Phase R is read-only: chain growth and activation recording happen in
/// Phase M (`materialise_layers` → the executor's per-tree materialisation).
pub struct ComputeResult {
    pub selections: Vec<(SelectorId, Option<Selection>)>,
    pub warnings: Vec<Diagnostic>,
}

impl ComputeResult {
    pub fn apply(self, ctx: &mut ExecutionContext, statement: &Statement) {
        for (id, selection) in self.selections {
            ctx.registry.add_by_id(id, selection);
        }
        statement.get_state_mut().warnings.extend(self.warnings);
    }
}

/// Phase-M output of one statement: the layers it materialised (already
/// created in the DB, NOT yet pushed onto the executor's chains — the
/// executor folds `layers` into its tree's SINGLE materialisation, so the
/// whole tree's layers enter visibility together), plus the Phase-M warnings
/// (layer truncation) to be carried into the statement's Phase R.
pub struct MaterialiseOutcome {
    /// All materialised layer ids (root, layer, and selection shards, every
    /// root) — Phase R's layer-union read enumerates rows from exactly these.
    pub layer_ids: Vec<i64>,
    /// `(root_id, layer_id)` pairs for `EphContext::push_materialisation`.
    pub layers: Vec<(i64, i64)>,
    /// Per-shard cache activations, in recording order.
    pub activations: Vec<LayerActivation>,
    /// Phase-M warnings (verb-limit truncation), surfaced via Phase R's
    /// `ComputeResult`.
    pub warnings: Vec<Diagnostic>,
}

impl MaterialiseOutcome {
    fn empty() -> Self {
        Self {
            layer_ids: Vec::new(),
            layers: Vec::new(),
            activations: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// A statement's command, stored as a record of aspects: every verb is
/// routed by its declared [`VerbClass`] into the matching field.  The merge
/// fold (per-tag override, type replacement) is a predicate-aspect law and
/// runs only there; the other aspects accumulate.  Iteration order within
/// each aspect is source order.
#[derive(Debug, Default)]
pub struct Command {
    /// Filters and anchors — the truth-valued aspect.
    predicate: Vec<Arc<dyn Verb>>,
    /// `unnest` / `nested` markers (`has`/`refs`/`derive` are consumed at
    /// parse time).
    relationship: Vec<Arc<dyn Verb>>,
    /// Label plumbing: `label`/`@x` definitions, `use`/`#x` references.
    bindings: Vec<Arc<dyn Verb>>,
    /// Environment configuration: `limits(…)`.  `context` and `quiet` are
    /// Env words too, ALWAYS consumed at parse time, so they never reach it.
    env: Vec<Arc<dyn Verb>>,
    /// The hidden set's terms: `hide( … )`, `unhide( … )`, a bare `unhide`,
    /// each with its depth.  No filter: the statement compiles them into its
    /// filter ([`crate::statement::hidden::hidden_set`]).
    hiding: Vec<Arc<dyn Verb>>,
    span: Option<Span>,
    /// The statement's words: its text up to its braces (`None` for a
    /// statement that wrote none).  Set by the parser.
    words: Option<Span>,
    /// Whether the statement's braces hold statements (`context` lines are
    /// no statements).  Set by the parser.
    holds_statements: bool,
    /// How many leading `predicate` verbs hold for the block the statement
    /// is written in (set by `context` lines).  A statement's own term of a
    /// kind replaces those of the kind, for this statement only; so does a
    /// nearer `context` line, for its block.  A statement's own terms never
    /// replace each other: two of one kind side by side are refused when the
    /// statement is built (`crate::verb::kind`).
    inherited: usize,
    /// How many leading `relationship`, `bindings` and `env` verbs hold for
    /// the block the statement is written in.  Those aspects accumulate, so
    /// they stay first.
    inherited_relationship: usize,
    inherited_bindings: usize,
    inherited_env: usize,
    inherited_hiding: usize,
    /// The set expression the statement's head is, when it wrote sources
    /// (`crate::verb::SetExpression`), and the text it is written in, its
    /// parentheses and `where` included.  Never carried: a statement's own.
    set_expression: Option<(crate::verb::SetExpression, Span)>,
}

/// What a statement of a block starts from of `verbs`, the terms that hold
/// for the block: each is cloned, and handed to `context`, the record of the
/// block, so the record holds exactly what holds there.  Only `context`
/// lines put terms where this reads them
/// ([`crate::parser_context::ParserContext::derive`]).
fn derive_aspect(
    verbs: &[Arc<dyn Verb>],
    source: &Arc<String>,
    context: &mut BlockContext,
) -> Vec<Arc<dyn Verb>> {
    let mut derived = vec![];
    for verb in verbs.iter() {
        // An independent copy where the verb makes one, so that parent and
        // child share no registry state.
        let carried = verb.derive_new_instance().unwrap_or_else(|| verb.clone());
        context.carry(&carried, source);
        derived.push(carried);
    }
    derived
}

impl Command {
    pub fn new(span: Span) -> Command {
        Self {
            span: Some(span),
            ..Default::default()
        }
    }

    /// The command a statement of a block starts from, when this command
    /// holds what holds for the block: every term, cloned.  `context` is the
    /// record of that block, and receives every term.
    pub fn derive(&self, span: Span, context: &mut BlockContext) -> Self {
        let source = span.input();
        let predicate = derive_aspect(&self.predicate, &source, context);
        let relationship = derive_aspect(&self.relationship, &source, context);
        let bindings = derive_aspect(&self.bindings, &source, context);
        let env = derive_aspect(&self.env, &source, context);
        let hiding = derive_aspect(&self.hiding, &source, context);
        Self {
            inherited: predicate.len(),
            inherited_relationship: relationship.len(),
            inherited_bindings: bindings.len(),
            inherited_env: env.len(),
            inherited_hiding: hiding.len(),
            predicate,
            relationship,
            bindings,
            env,
            hiding,
            span: Some(span),
            words: None,
            holds_statements: false,
            set_expression: None,
        }
    }

    /// All verbs across every aspect, predicate first.  For aspect-agnostic
    /// set-properties (anchoring, tags); relative order across aspects is
    /// not source order and nothing may depend on it.
    pub(crate) fn all_verbs<'a>(&'a self) -> impl Iterator<Item = &'a Arc<dyn Verb>> + 'a {
        self.predicate
            .iter()
            .chain(self.relationship.iter())
            .chain(self.bindings.iter())
            .chain(self.env.iter())
            .chain(self.hiding.iter())
    }

    pub fn span(&self) -> &Span {
        self.span.as_ref().unwrap()
    }

    /// The predicate terms this command still holds from the enclosing
    /// scopes: those the cascade did not replace, first, in order.
    pub(crate) fn inherited_predicate(&self) -> &[Arc<dyn Verb>] {
        &self.predicate[..self.inherited]
    }

    /// Every predicate term that holds for the statement: those of its
    /// block's `context` lines its own did not replace, then its own.
    pub(crate) fn predicate_terms(&self) -> &[Arc<dyn Verb>] {
        &self.predicate
    }

    /// The terms this statement wrote itself, aspect by aspect (predicate,
    /// traversal markers, labels, limits), each in source order: every term
    /// that does not hold for its block, and not the unit the parser gives a
    /// statement that wrote no selector (it spans the statement).
    pub(crate) fn own_terms(&self) -> impl Iterator<Item = &Arc<dyn Verb>> + '_ {
        let whole = self.span();
        let written_here = move |term: &&Arc<dyn Verb>| {
            let span = term.span();
            !(term.is_unit() && (span.start(), span.end()) == (whole.start(), whole.end()))
        };
        self.predicate[self.inherited..]
            .iter()
            .chain(self.relationship[self.inherited_relationship..].iter())
            .chain(self.bindings[self.inherited_bindings..].iter())
            .chain(self.env[self.inherited_env..].iter())
            .chain(self.hiding[self.inherited_hiding..].iter())
            .filter(written_here)
    }

    /// The traversal markers that hold for the block the statement is
    /// written in.
    pub(crate) fn inherited_relationship_terms(&self) -> &[Arc<dyn Verb>] {
        &self.relationship[..self.inherited_relationship]
    }

    /// The label terms that hold for the block the statement is written in.
    pub(crate) fn inherited_binding_terms(&self) -> &[Arc<dyn Verb>] {
        &self.bindings[..self.inherited_bindings]
    }

    /// The environment terms (limits) that hold for the block the statement
    /// is written in.
    pub(crate) fn inherited_env_terms(&self) -> &[Arc<dyn Verb>] {
        &self.env[..self.inherited_env]
    }

    /// The hiding words that hold for the block the statement is written
    /// in, outside in.
    pub(crate) fn inherited_hiding_terms(&self) -> &[Arc<dyn Verb>] {
        &self.hiding[..self.inherited_hiding]
    }

    /// Every hiding word of the statement: those that hold for its block,
    /// outside in, then its own, as written.
    pub(crate) fn hiding_terms(&self) -> &[Arc<dyn Verb>] {
        &self.hiding
    }

    /// How many of the filter terms ([`Self::filters`]) hold for the block
    /// the statement is written in: they come first.
    pub(crate) fn inherited_filter_count(&self) -> usize {
        self.predicate[..self.inherited]
            .iter()
            .filter_map(|verb| verb.as_filter())
            .filter(|filter| filter.get_composite_filter().is_some())
            .count()
    }

    /// The words this statement wrote to say WHAT it selects, as query text:
    /// its own names, type words and filters, without the relationship words
    /// after them and without what it inherited.  `None` for a statement that
    /// wrote none (a bare `{ }`).  For naming a statement in a message about
    /// its relationship to another.
    pub fn own_words(&self) -> Option<String> {
        let whole = self.span();
        let (mut start, mut end) = (usize::MAX, 0usize);
        // A set expression is its whole text: its sources and tests are
        // verbs, but the parentheses around them (`(all minus #w) where
        // func`, `#a minus instances(#b)`) belong to none of them.
        if let Some((_, written)) = &self.set_expression {
            start = written.start();
            end = written.end();
        }
        for verb in self.predicate[self.inherited..]
            .iter()
            .chain(self.bindings[self.inherited_bindings..].iter())
            .chain(self.hiding[self.inherited_hiding..].iter())
        {
            if verb.is_unit() {
                continue;
            }
            let span = verb.span();
            start = start.min(span.start());
            end = end.max(span.end());
        }
        (start < end).then(|| whole.input()[start..end].trim().to_string())
    }

    /// What the parser read of the statement's shape: its words (`None`
    /// when it wrote none) and whether its braces hold statements.
    pub fn set_shape(&mut self, words: Option<Span>, holds_statements: bool) {
        self.words = words;
        self.holds_statements = holds_statements;
    }

    /// The set expression this statement's head is, as the parser checked
    /// it (`crate::verb::SetExpression`): `None` for a statement that wrote
    /// no source.
    pub fn set_expression(&self) -> Option<&crate::verb::SetExpression> {
        self.set_expression
            .as_ref()
            .map(|(expression, _)| expression)
    }

    pub(crate) fn set_set_expression(
        &mut self,
        expression: Option<(crate::verb::SetExpression, Span)>,
    ) {
        self.set_expression = expression;
    }

    /// The statement's words: its text up to its braces.  `None` for a
    /// statement that wrote none (`{ }`, `{ { } }`).
    pub fn words(&self) -> Option<&Span> {
        self.words.as_ref()
    }

    /// Whether the statement's braces hold statements (`context` lines are
    /// none).
    pub fn holds_statements(&self) -> bool {
        self.holds_statements
    }

    /// THE RANGE OF A STATEMENT: its words, first character to last, never
    /// its braces; for a statement that wrote none, its whole text.  Where a
    /// message about the statement stands, and what a node of the answer
    /// names the statement by (its `query_statements`, on the wire), so the
    /// two agree.
    pub fn place(&self) -> &Span {
        self.words.as_ref().unwrap_or_else(|| self.span())
    }

    /// THE STATEMENT WRITTEN WITH `symbol` (`DECISIONS.md` §4h), as an offer
    /// writes it: query text that runs where the statement stands.  Its
    /// words and `symbol` after them (`has func symbol`); a statement that
    /// wrote none, `symbol` before its whole text (`symbol { "x" }`: after
    /// its braces the parser refuses it, "`symbol` starts from nothing
    /// definite").  Every message that offers the mark calls this.
    pub fn with_symbol(&self) -> String {
        match self.words() {
            Some(words) => format!("{} symbol", words.as_str().trim()),
            None => format!("symbol {}", self.span().as_str().trim()),
        }
    }

    /// THE ERROR OF THE STATEMENT'S OWN WORK (unit N10): its read, its
    /// materialisation, its probe failed with `message`.  It stands where
    /// every message about the statement stands ([`Self::place`]), not at
    /// its whole text with its braces and the statements in them.
    pub fn failed(&self, message: impl Into<String>) -> pest::error::Error<Rule> {
        pest::error::Error::new_from_span(
            pest::error::ErrorVariant::CustomError {
                message: message.into(),
            },
            self.place().as_pest_span(),
        )
    }

    /// THE NAME OF A STATEMENT IN A MESSAGE (unit N6), the one function every
    /// message that names a statement calls: its words; a statement that
    /// wrote none is named by its text as written (`{ }`, `{ "lock" }`,
    /// `{ { } }`: the owner, 2026-12-13, so that such statements are told
    /// apart in the text itself).  Either way on one line and cut to a
    /// length a message can quote ([`Diagnostic::quote`]).
    pub fn name(&self) -> String {
        Diagnostic::quote(self.place().as_str())
    }

    /// The effective result limits for this command: per-field last-wins
    /// over all verbs (the inherited clone is pushed before the child's own
    /// `limits()`), so `limits(symbols=5) { limits(listing=9) }` yields
    /// `symbols=5, listing=9` on the child.
    pub fn limits(&self) -> crate::verb::Limits {
        let mut result = crate::verb::Limits::default();
        for verb in self.all_verbs() {
            if let Some(l) = verb.as_limits() {
                if l.symbols.is_some() {
                    result.symbols = l.symbols;
                }
                if l.listing.is_some() {
                    result.listing = l.listing;
                }
            }
        }
        result
    }

    /// Add a term this statement wrote, or, to what holds for a block, a
    /// term of one of its `context` lines.  A term of a kind replaces what
    /// holds here of that kind from farther out ([`Verb::writes`]): the
    /// nearer setting replaces the farther.  It replaces no term written
    /// beside it: one statement or line holds one expression of each kind,
    /// and two side by side are refused before they get here.
    pub fn extend(&mut self, other: Arc<dyn Verb>) {
        // A verb's declared class must agree with the roles it exposes:
        // predicate verbs filter or select; bindings label or select (`use`
        // holds selector state); relationship/env verbs never filter.
        debug_assert!(
            match other.class() {
                VerbClass::Predicate =>
                    other.as_filter().is_some() || other.as_selector().is_some(),
                VerbClass::Binding => other.as_labeler().is_some() || other.as_selector().is_some(),
                VerbClass::Relationship | VerbClass::Env => other.as_filter().is_none(),
                VerbClass::Hiding => other.as_filter().is_none() && other.hiding().is_some(),
            },
            "verb `{}` declares class {:?} inconsistent with its roles",
            other.name(),
            other.class(),
        );
        match other.class() {
            // Predicate verbs that hold no dimension (anchors, exclusions,
            // layer-backed selectors) replace nothing.  Verbs never inspect
            // each other: what a term replaces is decided by the dimensions
            // alone.
            VerbClass::Predicate => {
                let dims = other.writes();
                if !dims.is_empty() {
                    let holds = |v: &Arc<dyn Verb>| v.dimensions().iter().any(|d| dims.contains(d));
                    let carried = self.inherited;
                    self.inherited -= self.predicate[..carried]
                        .iter()
                        .filter(|v| holds(v))
                        .count();
                    let mut at = 0;
                    self.predicate.retain(|v| {
                        let replaceable = at < carried;
                        at += 1;
                        !(replaceable && holds(v))
                    });
                }
                self.predicate.push(other);
            }
            VerbClass::Relationship => self.relationship.push(other),
            VerbClass::Binding => self.bindings.push(other),
            VerbClass::Env => self.env.push(other),
            VerbClass::Hiding => self.hiding.push(other),
        }
    }

    /// Add a term of a `context` line to what holds for its block: as
    /// [`Self::extend`], and a traversal marker replaces the one that holds
    /// from farther out, so that one is in force for the block.
    pub fn hold(&mut self, other: Arc<dyn Verb>) {
        if other.traversal_mode().is_some() {
            let carried = self.inherited_relationship;
            let mut at = 0;
            let mut removed = 0;
            self.relationship.retain(|v| {
                let replaced = at < carried && v.traversal_mode().is_some();
                at += 1;
                removed += replaced as usize;
                !replaced
            });
            self.inherited_relationship -= removed;
        }
        self.extend(other);
    }

    pub(crate) fn filters<'a>(&'a self) -> Box<dyn Iterator<Item = &'a dyn Filter> + 'a> {
        Box::new(self.predicate.iter().filter_map(|verb| verb.as_filter()))
    }

    /// Selectors span two aspects: the predicate's anchors/branches and the
    /// binding aspect's `use` verbs, which hold execution state like any
    /// selector.  Relative order across the two aspects carries no meaning.
    pub fn selectors<'a>(&'a self) -> Box<dyn Iterator<Item = &'a dyn Selector> + 'a> {
        Box::new(
            self.predicate
                .iter()
                .chain(self.bindings.iter())
                .filter_map(|verb| verb.as_selector()),
        )
    }

    /// True when any verb contributes an anchor (see [`Verb::anchor_kind`]):
    /// the statement denotes a set narrow enough in principle to drive
    /// execution on its own.  Non-anchored statements only ever derive from
    /// their neighbours.  Every anchored statement names a start, so it is in
    /// its component's core ([`crate::statement::role`]).
    pub fn is_anchored(&self) -> bool {
        self.all_verbs().any(|v| v.anchor_kind().is_some())
    }

    /// Whether any verb gives this statement a type answer of its own
    /// ([`Verb::suppresses_default_type_filter`]).
    pub fn has_suppress_default_type_filter(&self) -> bool {
        self.all_verbs().any(|v| v.suppresses_default_type_filter())
    }

    pub fn has_selectors(&self) -> bool {
        self.selectors().next().is_some()
    }

    /// Whether any selector in this command materializes an ephemeral layer.
    /// Layer-creating commands are implicit barriers: the statement executor
    /// drains pending statements before this one so the layer's `parent_id`
    /// and the visible `eph_ids` reflect prior side effects in order.
    pub fn has_layer_spec(&self) -> bool {
        self.selectors().any(|s| s.has_layer_spec())
    }

    /// How far this command's scope reaches into the containment tree.
    ///
    /// The default (unfolded symbols, any depth) unless a traversal marker
    /// says otherwise.  Markers do not
    /// combine: the last one written wins, which is what makes
    /// `unnest nested` a typo rather than a puzzle.
    pub fn traversal_mode(&self) -> TraversalMode {
        self.relationship
            .iter()
            .filter_map(|v| v.traversal_mode())
            .next_back()
            .unwrap_or(TraversalMode::Unfolded)
    }

    pub fn is_unit(&self) -> bool {
        self.selectors().all(|verb| verb.is_unit())
    }

    fn labels<'a>(&'a self) -> Box<dyn Iterator<Item = &'a dyn Labeler> + 'a> {
        Box::new(self.bindings.iter().filter_map(|verb| verb.as_labeler()))
    }

    pub fn get_labels(&self) -> Vec<String> {
        self.labels().flat_map(|m| m.get_label()).collect()
    }

    /// Aggregate every layer-creating selector's `LayerSpec` into a single
    /// per-statement `LayerSpec`.  Returns:
    /// - `None` when no selector contributes a layer (statement inherits
    ///   the prior `eph` chain unchanged).
    /// - `Some(spec)` returned as-is when exactly one selector contributes
    ///   (single-verb statements keep their original hash + kind so the
    ///   cache stays warm across the refactor).
    /// - `Some(composite)` for multi-verb statements: hash chains the
    ///   per-verb hashes in source order, populate runs each verb's
    ///   contribution in turn, `kind = Composite`, `parent_id` taken from
    ///   the first spec (all specs were built from the same `eph`
    ///   snapshot, so they agree).
    /// Labels referenced by any layer-creating selector in this
    /// command.  Used by `build_dependency_graph` to add
    /// `PreSeedLabel` edges so the labelled statements run before
    /// this command's layer materialises.
    ///
    /// Iterates selectors only — `layer_label_refs` lives on the
    /// `Selector` trait next to `layer_spec`, so non-selector verbs
    /// (filters, markers, labelers) don't carry the API.  The default
    /// `Selector::layer_label_refs()` returns an empty `Vec`, so the
    /// iteration cost is negligible for the common no-label case.
    pub fn layer_label_refs(&self) -> Vec<(String, Span)> {
        self.selectors()
            .flat_map(|s| s.layer_label_refs())
            .collect()
    }

    pub async fn aggregate_layer_spec(
        &self,
        cfg: &ControlFlowGraph,
        eph: &EphContext,
        composite_filter: &NodePredicate,
        resolved: &LabelResolutions,
        parent_scope: &ScopeContext,
    ) -> Result<Option<LayerSpec>> {
        let mut specs: Vec<LayerSpec> = Vec::new();
        for selector in self.selectors() {
            if let Some(spec) = selector
                .layer_spec(cfg, eph, composite_filter, resolved, parent_scope)
                .await?
            {
                specs.push(spec);
            }
        }
        match specs.len() {
            0 => Ok(None),
            1 => Ok(Some(specs.into_iter().next().unwrap())),
            _ => Ok(Some(Self::partitioned_composite(specs))),
        }
    }

    /// Merge ≥2 specs into one composite: the root-shard halves combine into
    /// one composite root shard (keyed on the part input hashes in source
    /// order — still eph-independent), the selection-shard halves into one
    /// composite selection shard.  Truncation ORs across parts per half.
    fn partitioned_composite(parts: Vec<LayerSpec>) -> LayerSpec {
        let mut h = Sha256::new();
        h.update(b"composite-input-v1");
        for p in &parts {
            h.update(p.input_hash);
        }
        let input_hash: [u8; 32] = h.finalize().into();

        tracing::debug!(
            composite_input_hash = ?&input_hash[..8],
            parts = ?parts
                .iter()
                .map(|p| &p.input_hash[..8])
                .collect::<Vec<_>>(),
            "partitioned composite layer spec synthesised",
        );

        // Composite selection-shard key: fold every part's extra
        // (length-prefixed, source order) so parts that differ only in their
        // selection-shard inputs produce distinct composite selection shards.
        // `selection_extra` is the extra cache-key material a part's
        // chain-dependent delta reads beyond (parent, root shard); a part whose
        // delta is fully determined by (parent, root shard) — search, loc today
        // — contributes nothing to key on.  When *every* part is empty the
        // composite has no extra either, but `finalize()` is unconditionally 32
        // bytes, so hashing here would fabricate a key the guard in
        // `compute_selected` then rejects on an empty chain ("selection-shard
        // inputs but no ephemeral context").  Stay empty so the parts just
        // union.
        let selection_extra: Vec<u8> = if parts.iter().all(|p| p.selection_extra.is_empty()) {
            Vec::new()
        } else {
            let mut he = Sha256::new();
            he.update(b"composite-extra-v1");
            for p in &parts {
                he.update((p.selection_extra.len() as u64).to_le_bytes());
                he.update(&p.selection_extra);
            }
            he.finalize().to_vec()
        };

        let mut root_shard_populates = Vec::with_capacity(parts.len());
        let mut selection_shard_populates = Vec::with_capacity(parts.len());
        // Only content-scan parts (search, loc) expose a layer-shard populate;
        // a `layer { … }` part contributes none.  Collect just the present
        // ones so the composite layer shard is the union of the content scans.
        let mut layer_shard_populates = Vec::with_capacity(parts.len());
        for p in parts {
            root_shard_populates.push(p.root_shard_populate);
            selection_shard_populates.push(p.selection_shard_populate);
            if let Some(pl) = p.layer_shard_populate {
                layer_shard_populates.push(pl);
            }
        }

        // `Fn` closures run once per root; the parts are shared across those
        // runs via `Arc` (the returned future cannot borrow the closure's
        // environment under the HRTB, so each call clones the handle in).
        let root_shard_populates = std::sync::Arc::new(root_shard_populates);
        let selection_shard_populates = std::sync::Arc::new(selection_shard_populates);

        let root_shard_populate: RootShardPopulate = Box::new(move |txn, root| {
            let populates = std::sync::Arc::clone(&root_shard_populates);
            Box::pin(async move {
                let mut truncated = false;
                for populate in populates.iter() {
                    truncated |= populate(&mut *txn, root).await?;
                }
                Ok(truncated)
            })
        });
        let selection_shard_populate: SelectionShardPopulate =
            Box::new(move |txn, root, root_shard_ref| {
                let populates = std::sync::Arc::clone(&selection_shard_populates);
                Box::pin(async move {
                    let mut truncated = false;
                    for populate in populates.iter() {
                        truncated |= populate(&mut *txn, root, root_shard_ref).await?;
                    }
                    Ok(truncated)
                })
            });

        // Composite layer-shard scan: union every content-scan part at each
        // shard layer `L_j`.  `None` iff no part is a content scan (e.g. a
        // lone `layer { … }` block), so the executor materialises no layer
        // shards.
        let layer_shard_populate: Option<LayerShardPopulate> = if layer_shard_populates.is_empty() {
            None
        } else {
            let layer_shard_populates = std::sync::Arc::new(layer_shard_populates);
            let closure: LayerShardPopulate =
                Box::new(move |txn, root, layer_id, root_shard_ref| {
                    let populates = std::sync::Arc::clone(&layer_shard_populates);
                    Box::pin(async move {
                        let mut truncated = false;
                        for populate in populates.iter() {
                            truncated |=
                                populate(&mut *txn, root, layer_id, root_shard_ref).await?;
                        }
                        Ok(truncated)
                    })
                });
            Some(closure)
        };

        LayerSpec {
            input_hash,
            root_shard_populate,
            selection_shard_populate,
            layer_shard_populate,
            selection_extra,
        }
    }

    /// Phase M: materialise this statement's ephemeral layers (if any of its
    /// verbs contribute one).  Multi-verb statements get a `Composite` layer
    /// that combines every verb's contribution; the aggregation is in
    /// `Command::aggregate_layer_spec`.
    ///
    /// Runs against the PRE-TREE visibility snapshot (the executor takes it
    /// once per top-level statement tree): no command sees a tree-mate's
    /// layers at materialise time, so selection shards parent on the previous
    /// tree's tip and `has_chain` guards evaluate pre-tree.  The returned
    /// `layers` is NOT pushed here — the executor folds it into the tree's
    /// single materialisation, after which every statement's Phase R sees the
    /// whole tree's layers.  `parent_scope` carries the enclosing
    /// container's CONDITION for scope-fusion (nothing is computed yet in
    /// Phase M, so it is condition-based by construction).
    pub async fn materialise_layers(
        &self,
        predicate: &StatementPredicate,
        cfg: &ControlFlowGraph,
        eph: &EphContext,
        resolved: &LabelResolutions,
        parent_scope: &ScopeContext,
    ) -> Result<MaterialiseOutcome, pest::error::Error<Rule>> {
        if self.selectors().next().is_none() {
            return Ok(MaterialiseOutcome::empty());
        }

        // A failure of one literal of a `layer { }` block stands at that
        // literal; any other, at the statement's words.
        let to_pest = |e: anyhow::Error| match e.downcast_ref::<LiteralFailed>() {
            Some(failed) => pest::error::Error::new_from_span(
                pest::error::ErrorVariant::CustomError {
                    message: failed.message.clone(),
                },
                failed.at.as_pest_span(),
            ),
            None => self.failed(e.to_string()),
        };

        // The statement's filter conjunction, so layer-aware selectors can
        // mix it into their cache key and apply its `compose_objects` to
        // scope their populate queries.
        let layer_composite_filter = predicate.conjunction();

        let spec = match self
            .aggregate_layer_spec(cfg, eph, layer_composite_filter, resolved, parent_scope)
            .await
            .map_err(to_pest)?
        {
            None => return Ok(MaterialiseOutcome::empty()),
            Some(spec) => spec,
        };

        // Defense in depth, uniform across verbs: non-empty
        // selection-shard inputs under an empty chain means the verb
        // computed eph-derived content that no selection shard will ever
        // materialize — those rows would be silently dropped.  The
        // check runs against the pre-tree snapshot, which is correct
        // by construction: labels may only reference earlier trees,
        // so no eph input can originate from a tree-mate.  The
        // verb-side guards (with better spans) should have caught
        // this; reaching here is an internal invariant violation.
        if !eph.has_chain() && !spec.selection_extra.is_empty() {
            return Err(to_pest(anyhow::anyhow!(
                "internal error: layer spec carries selection-shard inputs \
                 but no ephemeral context exists before this statement"
            )));
        }

        // Chain topology is decided here, not by the verb: per
        // visible root, the root shard parents on the root and the
        // selection shard (created iff that root's pre-tree chain is
        // non-empty) chains on the root's `tip` — the previous
        // TREE's tip, since `eph` is the pre-tree snapshot.  The input
        // hash is salted per root (`root_shard_hash`), so each root's
        // cache entry is independent of co-visible projects.
        let results = cfg
            .index
            .with_partitioned_layers(
                eph,
                &spec.input_hash,
                &spec.selection_extra,
                spec.root_shard_populate,
                spec.selection_shard_populate,
                spec.layer_shard_populate,
            )
            .await
            .map_err(to_pest)?;

        let mut outcome = MaterialiseOutcome::empty();
        let mut hit_ids = Vec::with_capacity(results.len());
        let mut truncated_any = false;
        // Results arrive in recording order (roots ascending; within a
        // root: root shard → layer shards → selection shard), so this
        // command's final layer per root is its selection shard — and when
        // this command is the tree's last layer-bearing substatement, that
        // selection shard is the tree's new tip.
        for layer in results {
            if !layer.outcome.created {
                hit_ids.push(layer.outcome.layer_id);
            }
            outcome.activations.push(LayerActivation {
                root_id: layer.root_id,
                layer_id: layer.outcome.layer_id,
                created: layer.outcome.created,
                truncated: layer.outcome.truncated,
                role: layer.role,
            });
            truncated_any |= layer.outcome.truncated;
            outcome.layers.push((layer.root_id, layer.outcome.layer_id));
            outcome.layer_ids.push(layer.outcome.layer_id);
        }
        // One LRU touch round trip for all roots' hits.
        let _ = cfg.index.touch_eph_layers(&hit_ids).await;

        // Surface truncation as a single warning per statement.  All
        // layer-creating selectors in a statement are aggregated into ONE
        // merged layer (`aggregate_layer_spec`) with ONE `truncated` flag, so
        // truncation can't be attributed to a specific selector — emitting one
        // warning per layer-spec selector would over-report a single event.
        // Use the first layer-spec selector's warning (its span/wording); cache
        // hits and misses both surface it since the persistent
        // `layers.truncated` flag is read on both paths.
        if truncated_any {
            if let Some(w) = self
                .selectors()
                .filter(|s| s.has_layer_spec())
                .find_map(|s| s.make_truncation_warning())
            {
                outcome.warnings.push(w);
            }
        }
        Ok(outcome)
    }

    /// Phase R: build each selector's selection — pure reads.  The layers in
    /// `layer_ids` were materialised by this statement's Phase M, and `eph`
    /// already contains the tree's single materialisation (tree-complete
    /// visibility),
    /// so neighbourhood queries see sibling/child layers symmetrically.
    /// `phase1_warnings` carries Phase M's truncation notices into this
    /// statement's `ComputeResult`.  Since ScopeContext contains non-clonable
    /// Box<dyn>, the caller builds the scopes and hands them in.
    pub async fn compute_selection(
        &self,
        predicate: &StatementPredicate,
        cfg: &ControlFlowGraph,
        parent_scope: ScopeContext,
        children_scope: ScopeContext,
        demands: FamilyDemands,
        bound: ReadBound,
        eph: &EphContext,
        layer_ids: &[i64],
        phase1_warnings: Vec<Diagnostic>,
        probe_ids: Option<Set<SymbolInstanceId, Whole>>,
        probe_kept: Option<index::db_diesel::KeptSymbols>,
    ) -> Result<ComputeResult, pest::error::Error<Rule>> {
        let selectors: Vec<&dyn Selector> = self.selectors().collect();

        // Nothing to do
        if selectors.is_empty() {
            return Ok(ComputeResult {
                selections: Vec::new(),
                warnings: Vec::new(),
            });
        }

        let mut warnings = phase1_warnings;
        let mut selections = vec![];

        let to_pest = |e: anyhow::Error| self.failed(e.to_string());

        // Layer-aware selectors (those whose `has_layer_spec()` was true)
        // read from the Phase-M-materialised layer's contents; all other
        // selectors go through `select_from_all_impl`.  Both paths apply
        // the command's composite filter — a statement's filters constrain
        // its layer reads exactly like its persistent reads.
        let filter_parts = predicate.filter_parts();

        // `capped` means a read hit the read cap (P1), so this part of the
        // graph is a lower bound; one warning per statement, never quoting a
        // total (a total needs the whole result set, the expense avoided).
        let mut capped_warned = false;
        // Plain predicate-only selectors fold into ONE statement query (the
        // fused block below); layer-backed and side-effectful selectors keep
        // their own paths.
        let mut fused: Vec<&dyn Selector> = Vec::new();
        for selector in selectors.into_iter() {
            if !selector.has_layer_spec() && selector.fusable() {
                fused.push(selector);
                continue;
            }
            let mut current_selection = if selector.has_layer_spec() {
                // Layer-aware selector: return the union of all rows in this
                // statement's materialised layer.  For single-verb statements
                // this is exactly the selector's own contribution (today's
                // behaviour).  For multi-verb statements every layer-aware
                // selector returns the same combined view — the command-level
                // OR across selectors dedupes the union into one selection.
                // Union read across the statement's materialised layers
                // (all roots' root shards ∪ layer shards ∪ selection shards)
                // — the composition point
                // where future mask rows will subtract.  Empty only under a
                // zero-root context (no project exists for ephemeral rows
                // to attach to): nothing was materialised, so the selector
                // contributes nothing.
                if layer_ids.is_empty() {
                    // Zero-root context: the per-root loop ran no populate,
                    // so the verb's own user-facing errors (loc's "no file
                    // matching", …) never had a chance to fire.  Surface an
                    // explicit warning instead of an empty result that is
                    // indistinguishable from a successful non-match.
                    warnings.push(Diagnostic::note(
                        Span::from_pest(selector.span(), self.span().input()),
                        format!(
                            "'{}' produced no layers: no projects are visible \
                             (is the index empty?)",
                            selector.name()
                        ),
                    ));
                    selections.push((selector.id(), None));
                    continue;
                }
                let instance_ids = cfg
                    .index
                    .get_eph_instance_ids_for_layers(layer_ids)
                    .await
                    .map_err(to_pest)?;
                if instance_ids.is_empty() {
                    // RESOLVED TO NOTHING, which is not the same as having no
                    // opinion.  `None` means transparent -- "derive me from a
                    // neighbour, I have nothing to say" -- and a search that ran
                    // and matched nothing has plenty to say: its parent cannot
                    // contain a match either, so the parent must empty too.
                    //
                    // Every other selector already draws this distinction: a
                    // name selector's `select_from_all_impl` returns
                    // `Some(selection)` unconditionally.
                    // This branch was the only one collapsing the two, which is
                    // why `macro(X) { search("nosuchtext") }` still returned X.
                    Some(Selection::new())
                } else {
                    let ids: Vec<_> = instance_ids
                        .into_iter()
                        .map(SymbolInstanceId::new)
                        .collect();
                    let mut parts = filter_parts.to_vec();
                    parts.push(CompositeFilter::leaf(SymbolInstanceIdMixin::new(&ids)));
                    let filter = NodePredicate::and(parts);
                    Some(
                        cfg.index
                            .find_symbol(
                                &filter,
                                parent_scope.clone(),
                                children_scope.clone(),
                                demands,
                                bound,
                                eph,
                            )
                            .await
                            .map_err(to_pest)?
                            .into_inner(),
                    )
                }
            } else {
                // Normal selector: query via select_from_all_impl with the
                // command's composite filter.
                let filter = predicate.conjunction().filter().clone();
                let select_from_all_name = format!("{:?}", selector);
                let _select_from_all =
                    tracing::debug_span!("select_from_all", name = %select_from_all_name).entered();
                selector
                    .select_from_all_impl(
                        cfg,
                        filter,
                        parent_scope.clone(),
                        children_scope.clone(),
                        demands,
                        bound,
                        eph,
                    )
                    .await
                    .map_err(to_pest)?
            };

            if let Some(selection) = &mut current_selection {
                // A cut read must SURFACE, saying what is missing (unit
                // U2b): every symbol but not every instance of them; or
                // symbols.
                if selection.cut() && !capped_warned {
                    capped_warned = true;
                    warnings.push(Diagnostic::cut_read(
                        self.place().clone(),
                        &self.name(),
                        &selection,
                        selector.narrowed_by(),
                    ));
                }
                if selection.is_empty() {
                    warnings.push(Diagnostic::no_match(
                        Span::from_pest(selector.span(), self.span().input()),
                        selector.matched_token(),
                    ));
                }
            }
            selections.push((selector.id(), current_selection));
        }

        // Fused emission: one find_symbol over filters ∧ OR(own predicates);
        // the shared selection is stored under every participating selector
        // (`Selection::extend` is idempotent, so the statement-level OR fold
        // dedups the shared rows).
        //
        // A wave-0 probe that RESOLVED this statement already holds its
        // exact current-instance set — the id leaf is ANDed in, driving the
        // current family through the pkey.  The predicate stays, so the read
        // is the unprobed emission's with the id leaf conjoined.
        if !fused.is_empty() {
            let mut filter = predicate
                .fused()
                .expect("a statement with emitting selectors has a fused predicate")
                .clone();
            // Its rows are then read by those ids (unit U2b: the probe kept
            // them to the probe cap, in symbols, and found them whole), so
            // the read is bounded by them and cut by nothing.
            let mut bound = bound;
            if let Some(ids) = &probe_ids {
                filter = NodePredicate::and(vec![
                    filter.filter().clone(),
                    CompositeFilter::leaf(SymbolInstanceIdMixin::new(ids.ids())),
                ]);
                bound = bound.by_ids(ids.len());
            } else if let Some(kept) = &probe_kept {
                // A capped probe at the read cap kept its symbols (unit
                // U2b): the read is the rows step of those symbols.
                let mut parts = vec![
                    filter.filter().clone(),
                    CompositeFilter::leaf(index::db_diesel::KeptSymbolsMixin::new(&kept.ids)),
                ];
                // Not every instance read (unit D2): the rows its symbols were counted
                // over, a row of each, are the rows the statement keeps.
                if let Some(rows) = &kept.rows {
                    parts.push(CompositeFilter::leaf(SymbolInstanceIdMixin::new(
                        rows.ids(),
                    )));
                }
                filter = NodePredicate::and(parts);
                bound = bound.by_kept(kept.cut);
            }
            let _fused_span = tracing::debug_span!("select_fused", n = fused.len()).entered();
            let selection = cfg
                .index
                .find_symbol(
                    &filter,
                    parent_scope.clone(),
                    children_scope.clone(),
                    demands,
                    bound,
                    eph,
                )
                .await
                .map_err(to_pest)?
                .into_inner();

            if selection.cut() && !capped_warned {
                // Of the statement, at its words: what the read kept matches
                // one of the terms it fused, not the first alone.
                warnings.push(Diagnostic::cut_read(
                    self.place().clone(),
                    &self.name(),
                    &selection,
                    Diagnostic::NARROW,
                ));
            }

            if selection.is_empty() {
                for sel in &fused {
                    warnings.push(Diagnostic::no_match(
                        Span::from_pest(sel.span(), self.span().input()),
                        sel.matched_token(),
                    ));
                }
            } else if fused.len() > 1 {
                // Per-selector no-match attribution: the shared result cannot
                // say which OR branch matched nothing, but a LIMIT-1
                // existence check per constrained branch can (cached,
                // current-only — the same emptiness the branch's own query
                // would have reported).  Unconstrained branches match
                // whenever the statement result is non-empty.
                debug_assert_eq!(
                    predicate.no_match_probes().len(),
                    fused.len(),
                    "statement record disagrees on the emitting selectors"
                );
                for (sel, probe) in fused.iter().zip(predicate.no_match_probes()) {
                    if let Some(probe) = probe {
                        if !cfg
                            .index
                            .has_symbol_matching(probe, eph)
                            .await
                            .map_err(to_pest)?
                        {
                            warnings.push(Diagnostic::no_match(
                                Span::from_pest(sel.span(), self.span().input()),
                                sel.matched_token(),
                            ));
                        }
                    }
                }
            }

            for sel in &fused {
                selections.push((sel.id(), Some(selection.clone())));
            }
        }
        Ok(ComputeResult {
            selections,
            warnings,
        })
    }

    /// What [`Self::compute_selection`] says of a statement whose rows a
    /// compiled core gives (unit A4c), without its read: no selection, and
    /// the warnings its fused read would have raised that do not depend on
    /// the rows it read.  `matched` is whether the statement's own words
    /// match anything, from its wave-0 probe
    /// (`statement::compiled::own_words_matched`).
    ///
    /// - Nothing matched: each emitting selector "matched no symbols", as the
    ///   empty fused read says it.
    /// - Something matched and there are several emitting selectors: the
    ///   same per-branch existence checks the fused read makes (a LIMIT 1
    ///   read per constrained branch), since the shared result cannot say
    ///   which branch matched nothing.
    /// - The cut and budget warnings of the fused read are not said: they
    ///   spoke of rows that no longer decide the answer, and the compiled read
    ///   says its own ("at least N").
    ///
    /// For a statement whose selectors are all fusable and none layer-backed
    /// (it had a wave-0 probe), or all layer-backed (a materialised source,
    /// unit C3: `matched` is whether its layers hold a row that passes its
    /// words, and each layer-backed selector "matched no symbols" when none
    /// does, as its layer read says it); `phase1_warnings` (a layer's own
    /// notice) are carried as `compute_selection` carries them.
    pub async fn own_read_notices(
        &self,
        predicate: &StatementPredicate,
        cfg: &ControlFlowGraph,
        eph: &EphContext,
        matched: bool,
        phase1_warnings: Vec<Diagnostic>,
    ) -> Result<ComputeResult, pest::error::Error<Rule>> {
        let fused: Vec<&dyn Selector> = self
            .selectors()
            .filter(|s| !s.has_layer_spec() && s.fusable())
            .collect();
        let layered: Vec<&dyn Selector> = self.selectors().filter(|s| s.has_layer_spec()).collect();
        // A union of label uses and materialised sources (unit X2) is given
        // its labels' rows: a label use says no notice of its own read.
        debug_assert!(
            fused.len() == self.selectors().count()
                || self
                    .selectors()
                    .all(|s| s.has_layer_spec() || s.get_label().is_some()),
            "a statement with a wave-0 probe emits through its fused read alone, \
             and a materialised source through its layers (and its labels) alone"
        );
        let mut warnings = phase1_warnings;
        if !matched {
            for sel in &layered {
                warnings.push(Diagnostic::no_match(
                    Span::from_pest(sel.span(), self.span().input()),
                    sel.matched_token(),
                ));
            }
        }
        if fused.is_empty() {
            return Ok(ComputeResult {
                selections: Vec::new(),
                warnings,
            });
        }
        if !matched {
            for sel in &fused {
                warnings.push(Diagnostic::no_match(
                    Span::from_pest(sel.span(), self.span().input()),
                    sel.matched_token(),
                ));
            }
        } else if fused.len() > 1 {
            debug_assert_eq!(
                predicate.no_match_probes().len(),
                fused.len(),
                "statement record disagrees on the emitting selectors"
            );
            for (sel, probe) in fused.iter().zip(predicate.no_match_probes()) {
                if let Some(probe) = probe {
                    let found = cfg
                        .index
                        .has_symbol_matching(probe, eph)
                        .await
                        .map_err(|e| self.failed(e.to_string()))?;
                    if !found {
                        warnings.push(Diagnostic::no_match(
                            Span::from_pest(sel.span(), self.span().input()),
                            sel.matched_token(),
                        ));
                    }
                }
            }
        }
        Ok(ComputeResult {
            selections: Vec::new(),
            warnings,
        })
    }
}

pub struct LabeledStatements(HashMap<String, Vec<Rc<Statement>>>);

impl LabeledStatements {
    pub fn new() -> Self {
        Self(HashMap::new())
    }

    pub fn remember(&mut self, statement: Rc<Statement>) -> usize {
        let marks = statement.command().get_labels();
        let marks_len = marks.len();
        for mark in marks {
            self.0
                .entry(mark)
                .or_insert_with(Vec::new)
                .push(statement.clone());
        }

        marks_len
    }

    pub fn get_statements(&self, label: &str) -> Option<&Vec<Rc<Statement>>> {
        self.0.get(label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noop_root_shard() -> RootShardPopulate {
        Box::new(|_txn, _root| Box::pin(async { Ok(false) }))
    }

    fn noop_selection_shard() -> SelectionShardPopulate {
        Box::new(|_txn, _root, _root_shard_ref| Box::pin(async { Ok(false) }))
    }

    /// A content-scan-less part with an empty `selection_extra` and no
    /// layer-shard populate (`None`) — the shape a lone `layer { … }` with only
    /// root-shard ops produces. (A real `search()` differs: it sets
    /// `layer_shard_populate: Some(..)` via `LayerSpec::sharded_scan`.)
    fn empty_part() -> LayerSpec {
        LayerSpec {
            input_hash: [0u8; 32],
            root_shard_populate: noop_root_shard(),
            selection_shard_populate: noop_selection_shard(),
            layer_shard_populate: None,
            selection_extra: Vec::new(),
        }
    }

    /// A part carrying real selection-shard inputs, like a `layer { … }` that
    /// references ephemeral ids.
    fn part_with_selection_extra(extra: Vec<u8>) -> LayerSpec {
        LayerSpec {
            input_hash: [0u8; 32],
            root_shard_populate: noop_root_shard(),
            selection_shard_populate: noop_selection_shard(),
            layer_shard_populate: None,
            selection_extra: extra,
        }
    }

    #[test]
    fn composite_of_empty_selection_extras_stays_empty() {
        // `search("A") search("B")`: both parts are persistent-only, so the
        // composite must carry NO selection-shard key — otherwise the
        // empty-chain guard in `compute_selected` rejects it as
        // "selection-shard inputs but no ephemeral context". Regression test
        // for that internal error.
        let composite = Command::partitioned_composite(vec![empty_part(), empty_part()]);
        assert!(
            composite.selection_extra.is_empty(),
            "two persistent-only parts must not fabricate a selection-shard key"
        );
    }

    #[test]
    fn composite_with_a_real_selection_extra_is_nonempty_and_order_distinct() {
        // If any part has selection-shard inputs, the composite keeps a
        // (32-byte) selection-shard key that still distinguishes source order.
        let a = Command::partitioned_composite(vec![
            empty_part(),
            part_with_selection_extra(vec![1, 2, 3]),
        ]);
        assert!(!a.selection_extra.is_empty());
        let b = Command::partitioned_composite(vec![
            part_with_selection_extra(vec![1, 2, 3]),
            empty_part(),
        ]);
        assert!(!b.selection_extra.is_empty());
        assert_ne!(
            a.selection_extra, b.selection_extra,
            "selection-shard key must fold parts in source order"
        );
    }
}
