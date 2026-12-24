use crate::cfg::ControlFlowGraph;
use crate::command::Command;
use crate::diagnostic::Diagnostic;
use crate::execution_context::ExecutionContext;
use crate::parser::{Rule, Value};
use crate::parser_context::ParserContext;
use crate::relationship::Relationship;
use crate::span::Span;
use crate::statement::{Statement, StatementPredicate};
use anyhow::Result;
use async_trait::async_trait;
use index::db_diesel::Operand;
use index::db_diesel::{
    CompositeFilter, EphContext, EphScopedFut, EphTransaction, Index, NodePredicate, RootLayer,
    RootShardRef, ScopeContext, Selection, SymbolInstanceIdMixin, TraversalMode,
};
use index::db_diesel::{FamilyDemands, ReadBound};

/// Root-shard populate callback used by [`LayerSpec`].  Called by the
/// statement-execution layer inside [`Index::with_eph_layer`] — once PER
/// VISIBLE ROOT (each root gets its own root shard holding only that
/// project's rows) and only when that root's layer is freshly inserted
/// (cache miss); on hit the
/// executor skips it.  `Fn`, not `FnOnce`: the same closure runs for every
/// root, so verbs capture their inputs in `Arc`/cheap clones and clone them
/// into each returned future (the HRTB means the future cannot borrow the
/// closure's environment).
///
/// The closure borrows mutably from the `EphTransaction` across `.await`
/// points; the boxed `Future` carries the inner borrow lifetime.
///
/// The returned `bool` is the layer's `truncated` flag: `true` means this
/// ROOT's contents were capped by a result limit (limits apply per project)
/// and the caller should surface a truncation warning.  Layers that don't
/// have a notion of truncation (e.g. `loc`, manual `layer { … }` blocks)
/// always return `false`.  The flag is persisted to `layers.truncated`
/// so cache hits propagate it without re-running the populate batch.
pub type RootShardPopulate =
    Box<dyn for<'b> Fn(&'b mut EphTransaction<'_>, &'b RootLayer) -> EphScopedFut<'b, bool>>;

/// Selection-shard populate callback used by [`LayerSpec`].  Same contract as
/// [`RootShardPopulate`], plus the identity of that root's already-committed
/// root shard so future mask/tombstone rows can reference what they mask.
/// The returned `bool` is the selection shard's own `truncated` flag; verbs
/// whose result limit fences the persistent scan return `false` here.
///
/// Mask-milestone caveat: under a multi-selector composite the executor
/// merges all parts into ONE partitioned entry per root, so every part's
/// selection-shard closure receives the COMPOSITE root shard's
/// `RootShardRef` — not the ref of the root shard the part's own verb would
/// have produced standalone.  Closures that start reading `RootShardRef` must
/// account for this.
pub type SelectionShardPopulate = Box<
    dyn for<'b> Fn(
        &'b mut EphTransaction<'_>,
        &'b RootLayer,
        RootShardRef,
    ) -> EphScopedFut<'b, bool>,
>;

/// Layer-shard populate callback for N-way content sharding.  Same contract as
/// [`SelectionShardPopulate`], plus the id of the ONE ephemeral content layer
/// `L_j` this shard covers — the executor invokes it once per visible eph
/// content layer (see [`Index::with_partitioned_layers`]) so the verb's
/// contribution `V(L_j)` caches independently on `(verb inputs, L_j)`.  A verb
/// exposes this by binding its layer-agnostic scan to `visible_layers=[L_j],
/// eph_branch=true`; `layer { … }` blocks (chain-dependent ops, not a
/// content scan) leave [`LayerSpec::layer_shard_populate`] `None`.
pub type LayerShardPopulate = Box<
    dyn for<'b> Fn(
        &'b mut EphTransaction<'_>,
        &'b RootLayer,
        i64,
        RootShardRef,
    ) -> EphScopedFut<'b, bool>,
>;

/// Layer-sharded content-scan callback passed by verbs to
/// [`LayerSpec::sharded_scan`].  The verb provides ONE layer-agnostic scan;
/// the executor invokes it per visible root (chains run in parallel) with a
/// `(visible_layers, eph_branch)` shard:
///   * the root shard `(vec![root.id], false)`, and
///   * one N-way layer shard `(vec![L_j], true)` per visible eph *content*
///     layer — so each layer's contribution `V(L_j)` caches independently on
///     `(verb inputs, L_j)` and is reused by any chain containing `L_j`.
///
/// The selection shard is a NO-OP for content scans: the layer shards already
/// cover every eph content layer, so a scanning selection shard would only
/// DOUBLE-COUNT.  It survives (empty) purely as the deterministic
/// chain-continuation marker (`tip`).  Results compose by union, valid
/// while masking-free.  Ephemeral layers hold no content today, so this is
/// byte-identical to the old 2-way path until content-in-layers lands.
///
/// Boxed AS an explicit `dyn for<'b> Fn` (like [`RootShardPopulate`]) so the HRTB
/// check is driven by the trait-object type rather than by closure inference —
/// a plain closure is not higher-ranked over the `txn`/`root` input lifetime
/// and cannot satisfy the bound.
pub type ShardedScan = Box<
    dyn for<'b> Fn(
        &'b mut EphTransaction<'_>,
        &'b RootLayer,
        Vec<i64>,
        bool,
    ) -> EphScopedFut<'b, bool>,
>;

/// Specification for an ephemeral cache entry that a [`Selector`] wants the
/// statement-execution layer to materialize before its query runs.
///
/// Every cached verb produces a root shard keyed only on its inputs and,
/// under a non-empty eph chain, a selection shard holding the eph-derived
/// delta (see [`Index::with_partitioned_layers`]).  Layer-creating selectors
/// (`search`, `loc`, `layer { … }`) implement [`Selector::layer_spec`]
/// returning `Some(LayerSpec)`.  The executor materializes the layers per
/// visible root, records them as `LayerActivation`s, folds them into its
/// tree's single `EphContext` materialisation, and then builds the `Selection`
/// from the layers' instances.  The selector itself does not own the
/// transaction, the layer ids, or any mutable interior state.
///
/// Carries no `parent_id`: chain topology is the executor's decision (it
/// reads the live eph context), which removes the parent-disagreement
/// failure mode entirely.
pub struct LayerSpec {
    /// The command's input hash H(c): keyed ONLY on verb inputs +
    /// composite-filter hash — never on the eph chain.  That independence is
    /// what lets the root shard survive any upstream ephemeral change.  (The
    /// executor additionally salts this per root — `root_shard_hash` — so each
    /// root's shard is keyed on that single root's identity, independent of
    /// co-visible projects.)
    pub input_hash: [u8; 32],
    /// Populates the root shard — the verb's scan bound to the root's own
    /// layer, unmasked (mask composition happens at read time, never here).
    /// Not a "persistent-only" contract: the verb is layer-agnostic; this shard
    /// is simply scoped to the root layer by the executor.
    pub root_shard_populate: RootShardPopulate,
    /// The eph-derived delta.  Provided unconditionally (uniform shape);
    /// the executor runs it iff an upstream chain exists.
    pub selection_shard_populate: SelectionShardPopulate,
    /// N-way content sharding: the verb's layer-shard contribution `V(L_j)`,
    /// invoked once per visible eph *content* layer.  `Some` for content
    /// scans (search, loc) that decompose as `V(⋃L)=⋃V(L)`; `None` for
    /// `layer { … }` blocks, whose selection shard is genuinely
    /// chain-dependent, not a layer-shard content scan.  Additive to the root
    /// and selection shards: today no eph layer carries content, so the
    /// executor materialises zero layer shards and production is
    /// byte-identical.  See [`Index::with_partitioned_layers`].
    pub layer_shard_populate: Option<LayerShardPopulate>,
    /// Hash fragment covering whatever the selection-shard populate reads
    /// BEYOND the chain and the root shard (folded into the selection-shard
    /// key by `index::db_diesel::selection_shard_hash`).  Empty when the delta
    /// is fully determined by (parent, root shard) — search, loc; the resolved
    /// eph-referencing ops for `layer { … }` blocks.
    pub selection_extra: Vec<u8>,
}

impl LayerSpec {
    /// A verb whose result is a content scan the executor SHARDS by layer:
    /// the root shard is the root-only shard (chain-independent); one layer
    /// shard per visible eph *content* layer (`vec![L_j]`, chain-independent
    /// key). The verb stays layer-agnostic — it provides one
    /// `scan(txn, root, visible_layers, eph_branch)`; the shard→visibility
    /// mapping lives HERE, not in the verb. The selection shard is a NO-OP:
    /// the layer shards carry every eph content layer, so a scanning selection
    /// shard would double-count; it survives empty only as the `tip`
    /// marker.  `selection_extra` is empty (a scan reads no extra key material
    /// beyond parent + root shard).
    pub fn sharded_scan(input_hash: [u8; 32], scan: ShardedScan) -> Self {
        let scan = std::sync::Arc::new(scan);
        let scan_root_shard = scan.clone();
        let scan_layer_shard = scan;
        let root_shard_populate: RootShardPopulate =
            Box::new(move |txn, root| scan_root_shard(txn, root, vec![root.id], false));
        // NO-OP selection shard (see the type-level and `sharded_scan` docs):
        // the layer shards below are the sole content holders, so scanning
        // here would double-count.  It survives empty as the chain marker.
        let selection_shard_populate: SelectionShardPopulate =
            Box::new(|_txn, _root, _root_shard_ref| Box::pin(async { Ok(false) }));
        // N-way: each layer shard scans exactly ONE eph content layer
        // `[layer_id]`.  Binding the same layer-agnostic scan to a singleton
        // visible set is what makes `V(L_j)` a stand-alone, layer-cacheable
        // unit.
        let layer_shard_populate: LayerShardPopulate =
            Box::new(move |txn, root, layer_id, _root_shard_ref| {
                scan_layer_shard(txn, root, vec![layer_id], true)
            });
        Self {
            input_hash,
            root_shard_populate,
            selection_shard_populate,
            layer_shard_populate: Some(layer_shard_populate),
            selection_extra: Vec::new(),
        }
    }
}
use index::symbols::SymbolInstanceId;
use log::debug;
use pest::error::Error;
use pest::error::ErrorVariant::CustomError;
use std::fmt::Display;
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;

mod args;
mod compound;
mod context;
mod generic;
mod hiding;
mod kind;
mod labels;
pub(crate) use labels::Held;
mod set_expression;
mod source;
pub(crate) mod words;
pub use self::set_expression::{unparenthesised, SetExpression, SetWord};
#[cfg(test)]
pub(crate) use self::words::{words, WordKind};

pub(crate) use self::args::Args;
pub(crate) use self::compound::{build_compound_filter, Place};
pub(crate) use self::generic::{
    name_filter, typed_selector_text, typed_selectors_for, word_a_bare_name_cannot_replace,
    EphemeralOps, LabelResolutions, LiteralFailed,
};
pub use self::generic::{GenericSelector, NameSelector, UnitVerb};
pub use self::hiding::Hiding;
pub use self::kind::Kind;
pub(crate) use self::kind::{never_matches, only_of_types, two_of_a_kind, WrittenTerm};
pub(crate) use self::source::{set_meets_where, where_needs_a_source, where_takes_tests};

use self::generic::{build_generic_verb, ForcedWord};
use self::labels::{LabelVerb, UserVerb};

/// Construct the verb a `Rule::verb` pair denotes, WITHOUT applying its
/// parse-context side effects (`update_context`) or adding it to the
/// command.  Shared by [`build_verb`] (which then applies both) and by
/// compound-expression atoms, where the suppression rule says only the
/// predicate contribution of a verb is read.
/// The refusal of a term in a `layer { }` block that is none of its
/// literals ([`words::not_in_a_layer`]), at the term.
fn not_in_a_layer(term: &Span) -> Error<Rule> {
    Error::new_from_span(
        CustomError {
            message: words::not_in_a_layer(&crate::diagnostic::Diagnostic::quote(term.as_str())),
        },
        term.as_pest_span(),
    )
}

pub(super) fn construct_verb(
    ctx: &Rc<ParserContext>,
    pair: pest::iterators::Pair<Rule>,
) -> Result<Arc<dyn Verb>, Error<Rule>> {
    let verb_span = Span::from_pest(pair.as_span(), ctx.source());
    debug!("Build verb {:#?}", pair);
    let verb = if let Some(verb) = pair.into_inner().next() {
        verb
    } else {
        return Err(Error::new_from_span(
            CustomError {
                message: format!("Expected a specific rule"),
            },
            verb_span.as_pest_span(),
        ));
    };

    let verb = if let Rule::generic_verb = verb.as_rule() {
        build_generic_verb(ctx.clone(), verb)?
    } else if let Rule::forced_verb = verb.as_rule() {
        if ctx.get_eph_ops().is_some() {
            return Err(not_in_a_layer(&verb_span));
        }
        ForcedWord::build(verb_span.clone(), verb).map_err(|message| {
            Error::new_from_span(CustomError { message }, verb_span.as_pest_span())
        })?
    } else if let Rule::hide_verb = verb.as_rule() {
        if ctx.get_eph_ops().is_some() {
            return Err(not_in_a_layer(&verb_span));
        }
        hiding::build_hide(ctx, verb_span.clone(), verb)?
    } else if let Rule::unhide_verb = verb.as_rule() {
        if ctx.get_eph_ops().is_some() {
            return Err(not_in_a_layer(&verb_span));
        }
        hiding::build_unhide(ctx, verb_span.clone(), verb)?
    } else if let Rule::any_kind_verb = verb.as_rule() {
        if ctx.get_eph_ops().is_some() {
            return Err(not_in_a_layer(&verb_span));
        }
        hiding::build_any_kind(verb_span.clone(), verb)?
    } else {
        if ctx.get_eph_ops().is_some() {
            return Err(not_in_a_layer(&verb_span));
        }
        match verb.as_rule() {
            Rule::label_shortcut => {
                let label_ident = verb.into_inner().next().unwrap();
                let args = Args::of(LabelVerb::NAME).with(Value::plain(label_ident.as_str()));
                LabelVerb::new(verb_span.clone(), &args)
            }
            Rule::use_shortcut => {
                let label_ident = verb.into_inner().next().unwrap();
                let args = Args::of(UserVerb::NAME).with(Value::plain(label_ident.as_str()));
                UserVerb::new(verb_span.clone(), &args)
            }
            Rule::plain_filter => {
                let value = Value::build(verb.into_inner().next().unwrap())?;
                let args = Args::of(NameSelector::NAME).with_named("name", value);
                NameSelector::new(verb_span.clone(), &args)
            }
            _ => {
                return Err(Error::new_from_span(
                    pest::error::ErrorVariant::ParsingError {
                        positives: vec![Rule::generic_verb, Rule::plain_filter],
                        negatives: vec![verb.as_rule()],
                    },
                    verb_span.as_pest_span(),
                ))
            }
        }
        .map_err(|e| {
            Error::new_from_span(
                CustomError {
                    message: format!("Failed to create filter: {}", e),
                },
                verb_span.as_pest_span(),
            )
        })?
    };

    Ok(verb)
}

/// Give a constructed verb to the statement being built: the context
/// consumes it (a relationship word, `context`, a layer) or it joins the
/// statement's command.
pub(super) fn install_verb(
    ctx: &Rc<ParserContext>,
    verb: Arc<dyn Verb>,
    verb_span: &Span,
) -> Result<(), Error<Rule>> {
    // What the context refuses is a sentence for the user: said as it is.
    let verb = ctx.consume(verb).map_err(|e| {
        Error::new_from_span(
            CustomError {
                message: e.to_string(),
            },
            verb_span.as_pest_span(),
        )
    })?;

    if let Some(verb) = verb {
        if ctx.redirects_to_block() {
            refuse_on_a_context_line(verb.as_ref(), verb_span)?;
        }
        ctx.extend_verb(verb).map_err(|message| {
            Error::new_from_span(CustomError { message }, verb_span.as_pest_span())
        })?;
    };

    Ok(())
}

/// What a statement's own words are and a `context` line cannot hold.  A
/// `context` line holds words a statement could write for itself and that
/// hold for every statement of its block; what selects, or names one
/// statement's result, has no reading there.  Each was once silently
/// swallowed (`project("p") "foo"` on such a line ran as though the name had
/// never been written).
///
/// A source (`#x`, `search(…)`, `loc(…)`, `layer { }`, `all`) and a name
/// (`"foo"`, `func("foo")`, `g"foo*"`) are what a
/// statement starts from (`DECISIONS.md` §2: "a name cannot be put in a
/// context"); a label (`@x`) names one statement's result set.  Being a
/// selector alone would refuse `unnest` and `nested`, which never originate a
/// row.
fn refuse_on_a_context_line(verb: &dyn Verb, verb_span: &Span) -> Result<(), Error<Rule>> {
    let written = verb_span.as_pest_span().as_str().trim();
    let refuse = |message: String| {
        Err(Error::new_from_span(
            CustomError { message },
            verb_span.as_pest_span(),
        ))
    };
    if verb.is_source() {
        return refuse(format!(
            "`{written}` is a source, and a source cannot be put in a context: a `context` \
             line holds words a statement could write for itself, for every statement of \
             its block.  Write the source on a statement of its own"
        ));
    }
    let names = verb.as_selector().is_some() && verb.anchor_kind().is_some();
    if names || verb.kinds().contains(&Kind::Name) {
        return refuse(format!(
            "`{written}` names a symbol, and a name cannot be put in a context: a `context` \
             line holds words a statement could write for itself, for every statement of \
             its block (a type, a project, a package, a relationship, a limit, nesting).  \
             Write the name on a statement of its own"
        ));
    }
    if verb.class() == VerbClass::Binding {
        return refuse(format!(
            "`{written}` is a label, and a `context` line is not a statement: a label \
             names one statement's result set.  Write it on the statement it names"
        ));
    }
    Ok(())
}

/// Per-command result limits set by the `limits()` verb.  Each field is
/// `None` when unset (the nearest `context` line's / the server default);
/// resolved per field with last-wins in [`crate::command::Command::limits`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Max distinct symbols (nodes) this command's selection ships.
    pub symbols: Option<usize>,
    /// Max rows in any single per-node listing (instances, out-edges,
    /// call-sites per pair).
    pub listing: Option<usize>,
}

/// Which aspect of a statement this verb contributes to.  A statement is a
/// record of aspects (see the filter-expressions design page): the predicate
/// is the only truth-valued one, relationship mode configures how a scope
/// relates to its children, bindings name and reference result sets, and env
/// verbs configure the query's execution environment.  The class is DECLARED
/// per verb and never inferred from role probing — [`crate::command::Command`]
/// partitions its verbs by it, and the boolean-operator work keys its
/// admission rules on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerbClass {
    /// Filters and anchors — the truth-valued aspect.  This includes the
    /// runtime shape of `layer { … }` (an anchor branch denoting the layer's
    /// rows; the block's ephemeral-ops machinery is parse-context state, not
    /// a command verb) and the `scope(...)` stub (a selector operationally,
    /// slated for removal with the filter-expressions work).
    Predicate,
    /// Relationship-mode modifiers: the relationship words (consumed at
    /// parse time) and the traversal markers `unnest` / `nested` (read via
    /// [`Verb::traversal_mode`]).
    Relationship,
    /// Label plumbing: `label`/`@x` define, `use`/`#x` consume.  `use` is
    /// operationally a selector (it holds execution state), which is why
    /// selector iteration spans this class too.
    Binding,
    /// Query-environment configuration: `context`, `quiet` (consumed at parse
    /// time), `limits(…)`.
    Env,
    /// The hidden set: `hide( … )`, `unhide( … )`, a bare `unhide`.  No
    /// filter and no setting of a kind: the hidden set of a statement is
    /// compiled from its terms of this class into its filter in one place
    /// ([`crate::statement::hidden::hidden_set`]).
    Hiding,
}

/// The dimension a predicate verb constrains.  A statement's own term that
/// writes a dimension REPLACES, for that statement, what a `context` line
/// holds of that dimension for its block, and a nearer `context` line's
/// term replaces a farther one's for its block; verbs that hold no dimension
/// (anchors of every kind, `search`, `loc`, layer literals, units; the
/// hiding words are no predicate verbs at all)
/// replace nothing.  A statement's
/// own terms never replace each other: one statement holds one expression of
/// each kind ([`Kind`]), and two side by side are refused.  No verb knows
/// about any other verb.
///
/// Note the deliberate split from [`Verb::suppresses_default_type_filter`]:
/// that method answers whether a verb gives its statement a type answer of
/// its own, which `search`/`loc`/`layer` answer yes to without occupying the
/// type dimension — a later type verb must not evict them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dimension {
    /// `project(...)`.
    Project,
    /// `all`.
    All,
    /// Type words (`func`, `data("x")`, `any("x")`) — one dimension.  The
    /// filters among them hold it and replace each other; a named selector
    /// writes it without holding it (see [`Verb::writes`]).
    Type,
    /// `package(...)`.
    Package,
}

/// What kind of anchor a verb contributes (see [`Verb::anchor_kind`]).
/// Anchors are the predicates selective enough *in principle* to drive
/// execution: a name pattern, a content match, a source location, or an
/// explicit layer literal.  Whether an anchored statement actually drives
/// is a cost decision made at execution time, not here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorKind {
    /// A name predicate: `"foo"`, `g"foo*"`, `func("foo")`, `any("foo")`.
    Name,
    /// A content predicate: `search(...)`.
    Content,
    /// A source location: `loc(...)`.
    Location,
    /// An explicit `layer { ... }` literal.
    LayerLiteral,
    /// The explicit `all` verb: an always-true anchor.  The user opted
    /// into a broad, budget-bounded enumeration.
    All,
}

pub trait Verb: std::fmt::Debug + Send + Sync {
    fn name(&self) -> &str;

    /// The aspect this verb contributes to.  Required — every verb declares
    /// its class explicitly; nothing derives it from which role casts
    /// succeed.
    fn class(&self) -> VerbClass;

    /// Create a new instance of this verb for derivation into child scopes.
    fn derive_new_instance(&self) -> Option<Arc<dyn Verb>> {
        None
    }

    /// The dimension this verb constrains, if it is a slot-holding predicate
    /// verb (see [`Dimension`]).  `None` = accumulate.
    fn dimension(&self) -> Option<Dimension> {
        None
    }

    /// Every dimension this verb positively constrains.  Single verbs hold
    /// at most one slot; compound expressions can mention several (each of
    /// which they evict on write, and any of which gets them evicted by a
    /// later write).
    fn dimensions(&self) -> Vec<Dimension> {
        self.dimension().into_iter().collect()
    }

    /// The dimensions this verb REPLACES: writing one evicts whoever holds
    /// it.  For a filter that is the slot it holds itself.  A branch — a
    /// named type selector, an anchored expression — holds no slot, since it
    /// selects rather than constrains, yet it still says a type, and what it
    /// says replaces a type its block holds.
    fn writes(&self) -> Vec<Dimension> {
        self.dimensions()
    }

    /// A type word: `func`, `data("x")`, `any`, or an expression built from
    /// them.
    fn is_type_word(&self) -> bool {
        false
    }

    /// The kinds of test this verb is, written on a statement
    /// ([`kind`](self::kind)): a statement holds one expression of each.
    /// Empty for what is no test of one kind: a source, a hiding, a
    /// statement word.
    fn kinds(&self) -> Vec<Kind> {
        Vec::new()
    }

    /// Whether this verb is a SOURCE (`DECISIONS.md` §1): a set fixed before
    /// any candidate is looked at -- a label use (`#x`, `use("x")`),
    /// `search(…)`, `loc(…)`, `layer { }`, `all`.  A source is followed by
    /// `where` and the tests that filter it, joins another source with
    /// `union`, and is never the operand of `and`, `or`, `not`
    /// ([`crate::verb::source`]).
    fn is_source(&self) -> bool {
        false
    }

    /// The label a label use (`#x`, `use("x")`) reads, as written; `None`
    /// for every other verb.  The plan names an operand's provider by it
    /// (`crate::plan::build`).
    fn label_used(&self) -> Option<&str> {
        None
    }

    /// What every row of this source is, whatever filters it: a match of
    /// `search(…)` and a `loc(…)` are symbols of their own, of the content
    /// type, so a filter that can never hold of that is refused with the
    /// form that finds what holds one.  `None`: rows of any kind.
    fn rows_always(&self) -> Option<CompositeFilter> {
        None
    }

    /// Whether this verb may appear as an atom inside a compound expression
    /// (`or`/`and`/`not`/parens), and if not, why.  The gate of the
    /// filter-expressions design: an atom must denote ONE concrete predicate
    /// — so verbs whose emission is not a single predicate query (`search`,
    /// `loc`, layer literals) and verbs that constrain
    /// nothing (`all`, units) stay out.  `Ok` is a structural,
    /// eph-independent guarantee that the atom compiles to `Some` filter;
    /// [`crate::verb::compound`] relies on it.
    ///
    /// The rejection text lives HERE, next to the flag that produces it,
    /// rather than in a table keyed on display names.  The default rejects
    /// with a reason derived from the verb's class.
    fn compound_admission(&self) -> Result<(), String> {
        Err(match self.class() {
            // Said of `nested` and `unnest` alone: a relationship word is an
            // atom of the other kind of expression and never asks
            // (`crate::verb::compound`), and `forced` says its own.
            VerbClass::Relationship => format!(
                "`{}` is a traversal mode and cannot appear in an \
                 expression: write it beside the expression",
                self.name()
            ),
            // A label is named as written (`@l`, `label("l")`).
            VerbClass::Binding => format!(
                "`{}` labels its statement and cannot appear in an expression: \
                 write it beside the expression",
                self.span().as_str().trim()
            ),
            VerbClass::Env => format!(
                "`{}` is a word of its statement and cannot appear in an \
                 expression: write it beside the expression",
                self.name()
            ),
            VerbClass::Predicate | VerbClass::Hiding => {
                format!("`{}` cannot appear in an expression", self.name())
            }
        })
    }

    /// How to narrow the read of a statement this term is the source of, in
    /// the words a cut notice ends with ("Narrow it with …"): by default
    /// its names, tests and hops ([`crate::diagnostic::Diagnostic::NARROW`]);
    /// a source that takes no name or test beside it says its own.
    fn narrowed_by(&self) -> &'static str {
        crate::diagnostic::Diagnostic::NARROW
    }

    /// What this verb says of its statement's hidden set, if it is a hiding
    /// word (`hide( … )`, `unhide( … )`, a bare `unhide`).
    fn hiding(&self) -> Option<Hiding> {
        None
    }

    /// What this verb asks of the edge between its statement and the
    /// statements in its braces, if it is a relationship word (`has`,
    /// `refs`, `declares`, `holds`, `calls`, `writes`, `takes`, `reads`) or
    /// an expression of them.  The other relationship-class verbs are not
    /// words of that kind: `unnest` and `nested` say how far a scope
    /// reaches.
    fn relationship(&self) -> Option<&Relationship> {
        None
    }

    fn update_context(&self, _ctx: &ParserContext) -> Result<bool> {
        Ok(false)
    }

    /// The traversal mode this verb marks, if it is one of the markers.
    /// `unnest` reaches every descendant, `nested` exactly one structural
    /// level; everything else leaves the scope at its default (unfolded).
    fn traversal_mode(&self) -> Option<TraversalMode> {
        None
    }

    fn is_unit(&self) -> bool {
        false
    }

    fn is_non_constraining_selector(&self) -> bool {
        self.is_unit()
    }

    fn span(&self) -> pest::Span<'_> {
        panic!("Verb does not have a span")
    }

    /// The bare typed name for a plain-name selector (e.g. `vfs_rea`), used to
    /// offer "did you mean?" suggestions when it matches nothing. `None` for
    /// globs and non-name verbs — suggestions don't apply there.
    fn matched_token(&self) -> Option<String> {
        None
    }

    /// This verb's selector contribution, if it has one.  A declared role,
    /// not an error path: `None` simply means "no selector aspect".  May
    /// depend on instance state (a bare type selector is filter-only).
    fn as_selector<'a>(&'a self) -> Option<&'a dyn Selector> {
        None
    }

    /// This verb's filter contribution, if it has one.
    fn as_filter<'a>(&'a self) -> Option<&'a dyn Filter> {
        None
    }

    /// This verb's label-definition contribution, if it has one.
    fn as_labeler<'a>(&'a self) -> Option<&'a dyn Labeler> {
        None
    }

    /// The result limits this verb carries, if it is a `limits()` verb.
    fn as_limits(&self) -> Option<Limits> {
        None
    }

    /// Whether this verb gives its statement a type answer of its own.  It
    /// used to decide whether the parser injected a default type filter into
    /// a statement; nothing is injected any more (no scope below another
    /// ever inherited a default, and a `context` line's type word is held for
    /// its block itself), and what still reads it is the parser test of law 3
    /// (`compound_test.rs`).
    fn suppresses_default_type_filter(&self) -> bool {
        false
    }

    /// The anchor this verb contributes, if any.  A statement carrying at
    /// least one anchored verb is *eligible to drive execution* (it denotes
    /// a set narrow enough to be worth materialising on its own); pure
    /// constraints — type predicates, `project(...)`, a `context` line — never
    /// drive and are derived from their neighbours instead.
    fn anchor_kind(&self) -> Option<AnchorKind> {
        None
    }

    /// Whether this verb constrains by NAME.  Selectors answer this through
    /// [`Verb::is_non_constraining_selector`]; the predicate exists for the
    /// verbs a selector scan cannot see — today an expression of tests
    /// (`"a" or "b"`, a `CompoundVerb`), which is a *filter* yet
    /// names a set as tightly as `"foo"` does.  It is the same condition
    /// [`Verb::anchor_kind`] reports as [`AnchorKind::Name`], which is what
    /// makes `anchored ⇒ in the core` hold by construction (see
    /// [`crate::statement::role::names_a_start`]).
    ///
    /// Type predicates are structural, not naming: bare `func` and
    /// `func or data` stay `false`, so they remain optional candidates
    /// and go on deriving their selection from their neighbours.
    fn has_name_constraint(&self) -> bool {
        false
    }
}

/// Filter trait for verbs that constrain symbol selection.
///
/// A filter contributes ONE thing: a `CompositeFilter` tree compiled into a
/// SQL WHERE clause.  It receives the request's `EphContext` so filters whose
/// SQL needs the visibility chain (today: only the direct-only mixin) can bind
/// it; impls that don't need it ignore the parameter.
///
/// There is deliberately no in-memory post-filter hook.  The trait used to
/// carry one for constraints "SQL cannot express"; nothing ever implemented
/// it, and every call site was a no-op walking the filter list.  All filtering
/// happens in SQL, and this trait's shape now says so.
pub trait Filter: std::fmt::Debug + Display + Verb {
    fn get_composite_filter(&self) -> Option<CompositeFilter> {
        None
    }
}

#[derive(Debug)]
pub struct SelectorState {
    /// Behind an `Rc` so handing the selection to a consumer is a refcount
    /// bump, not a deep copy.  A wide statement's neighbourhood families run
    /// to six figures of rows, and the final graph-assembly phase asks for
    /// the selection once per consumer while each consumer reads ONE field.
    /// Mutation goes through `Rc::make_mut`, so the sole owner (the normal
    /// case during execution) still mutates in place.
    pub selection: Option<Rc<Selection>>,
}

impl SelectorState {
    pub fn new() -> Self {
        Self { selection: None }
    }

    /// Replace this selector's selection and report whether it actually
    /// CHANGED, by node set.  Both sets are ≤ `read_cap` since M1, so the
    /// sort is cheap.
    pub fn set_selection_reporting_change(&mut self, new: Option<Selection>) -> bool {
        let key = |s: &Selection| {
            let mut v: Vec<SymbolInstanceId> = s.instance_ids().iter().collect();
            v.sort_unstable();
            v
        };
        let before = self.selection.as_deref().map(key);
        let after = new.as_ref().map(key);
        self.selection = new.map(Rc::new);
        before != after
    }
}

/// The note of a neighbour that empties a statement that matched symbols:
/// "`own` matched symbols, but none of them [also] relate to `neighbour`",
/// at `span` (the statement's selector).  `conjoined`: the neighbour is the
/// statement's child, which narrows it together with its siblings.  Said by
/// a compiled core (`statement::compiled`, unit A5b).
pub(crate) fn none_of_them_relate(
    span: Span,
    own: &Command,
    neighbour: &Command,
    conjoined: bool,
) -> Diagnostic {
    Diagnostic::note(
        span,
        format!(
            "`{}` matched symbols, but none of them {}relate to `{}`",
            own.name(),
            if conjoined { "also " } else { "" },
            neighbour.name(),
        ),
    )
}

/// The sentence a [`none_of_them_relate`] note gains when the core it is
/// said of has a match with `symbol` written on the statement `marked`
/// (unit M4; `DECISIONS.md` §4h, the owner's text of 2026-12-11): "`own`
/// matched symbols, but none of them relate to `neighbour`. Another
/// instance of the same symbol does: write `<marked> symbol`.", the
/// statement written with `symbol` ([`Command::with_symbol`]): an offer,
/// query text that runs, so the words as written and not the statement's
/// name in a message; `symbol { "x" }` for a statement that wrote none.
/// Said only after the engine has read that match (`statement::compiled`).
pub(crate) fn another_instance_does(note: &mut Diagnostic, marked: &Command) {
    note.message.push_str(&format!(
        ". Another instance of the same symbol does: write `{}`.",
        marked.with_symbol()
    ));
}

/// The note of a `some` statement that finds nothing (roadmap unit L4b): "`own`
/// found nothing that relates to `parent`, so `parent` is left out", at
/// the `some` statement.  Said by a compiled core (`statement::compiled`,
/// unit A5b).
pub(crate) fn a_failed_some(own: &Command, parent: &Command) -> Diagnostic {
    let parent = parent.name();
    Diagnostic::note(
        own.place().clone(),
        format!(
            "`{}` found nothing that relates to `{parent}`, so `{parent}` is left out",
            own.name(),
        ),
    )
}

/// The note of an optional statement that finds nothing (unit N5; the
/// owner, 2026-12-13, "generic note, everywhere"): "`own` found nothing that
/// relates to `neighbour`", at the optional statement, `neighbour` the
/// statement it was read from (its parent below it, its child above its
/// core).  The same sentence under every neighbour; a note about a complete
/// answer, the kind of the other "relates to" notes.  Said only where
/// it is true ([`crate::statement::optional`]).
pub(crate) fn found_nothing_that_relates(own: &Command, neighbour: &Command) -> Diagnostic {
    Diagnostic::note(
        own.place().clone(),
        format!(
            "`{}` found nothing that relates to `{}`",
            own.name(),
            neighbour.name(),
        ),
    )
}

pub type SelectorId = usize;

/// A selector's own predicate contribution BEYOND the command's filters —
/// the OR-branch it contributes to the statement's predicate.
pub enum OwnPredicate {
    /// Rows = command filters ∧ this predicate (`None` = no extra
    /// constraint: the selector's criteria already live in the filter
    /// conjunction, e.g. a `TypeSelector` contributing via `as_filter`).
    Filter(Option<CompositeFilter>),
    /// Not expressible as a SQL predicate (labels, units, layer reads).
    Opaque,
}

#[async_trait(?Send)]
pub trait Selector: std::fmt::Debug + Verb {
    fn id(&self) -> SelectorId {
        ptr::from_ref(self) as *const () as SelectorId
    }

    fn get_label(&self) -> Option<String> {
        None
    }

    /// This selector's own predicate beyond the command's filters.  Keep
    /// consistent with [`Selector::build_composite_filter`]: expressible
    /// selectors must derive both from the same predicate.
    fn own_predicate(&self) -> OwnPredicate {
        OwnPredicate::Opaque
    }

    /// True when this selector's emission is exactly `find_symbol(command
    /// filters ∧ own_predicate)` with no side effects.  Such selectors fold
    /// into ONE statement-level query (OR across their own predicates)
    /// instead of one round trip each.  Contract: `fusable()` implies
    /// `own_predicate()` returns [`OwnPredicate::Filter`].
    fn fusable(&self) -> bool {
        false
    }

    /// Build a composite filter representing this selector's filter criteria.
    /// Used by scope builders to construct ScopeContext for parent/children scoping.
    /// Default: `None` (no scope filter — scope is unscoped). Override in selectors
    /// that should contribute to scope narrowing.
    ///
    /// `filters` is the statement's filter terms, folded once
    /// ([`crate::statement::StatementPredicate::filter_parts`]).
    fn build_composite_filter(&self, _filters: &[CompositeFilter]) -> Option<CompositeFilter> {
        None
    }

    fn get_selection_mut<'a>(&'a self, state: &'a mut SelectorState) -> Option<&'a mut Selection> {
        state.selection.as_mut().map(Rc::make_mut)
    }

    fn get_selection<'a>(&'a self, state: &'a SelectorState) -> Option<&'a Selection> {
        state.selection.as_deref()
    }

    /// Layer-creating selectors (e.g. `layer { … }`, `loc(…)`) return
    /// `Some(LayerSpec)` describing the ephemeral layer they want materialized
    /// before this command's query runs. The statement-execution layer is
    /// responsible for creating the layer, extending `eph_ids`, and building
    /// the [`Selection`] from the layer's instances.
    ///
    /// Returning `Some(...)` implicitly marks this selector as a barrier:
    /// pending statements drain before the layer is created so the layer
    /// `parent_id` and `eph_ids` reflect prior side effects in order.
    ///
    /// **Do not call `layer_spec` from inside [`Selector::derive_from_provider`]**.
    /// That derive method runs *after* `compute_selected` has already
    /// materialised the layer for this selector; calling `layer_spec` again
    /// would either re-materialise (with a stale parent chain) or hit the
    /// cache redundantly.  If your selector implements `layer_spec`, leave
    /// the derive method at its trait default.
    ///
    /// Default: `None`.
    ///
    /// `composite_filter` is the AND-fold of every filter on the surrounding
    /// command (project, name, type, …).  Selectors whose ephemeral layer
    /// depends on the filter set (currently only `search()`) mix
    /// [`NodePredicate::hash_into`] into their cache key and apply
    /// [`NodePredicate::compose_objects`] when scoping their query.
    /// Selectors that do not need filter awareness ignore the parameter.
    async fn layer_spec(
        &self,
        _cfg: &ControlFlowGraph,
        _eph: &EphContext,
        _composite_filter: &NodePredicate,
        _resolved: &LabelResolutions,
        _parent_scope: &ScopeContext,
    ) -> Result<Option<LayerSpec>> {
        Ok(None)
    }

    /// Build the truncation warning to surface when this selector's ephemeral
    /// layer was capped by a result limit (i.e. `with_eph_layer` returned
    /// `truncated = true`).  The verb owns the wording and reconstructs the
    /// warning with its own span, so cache hits emit the same warning as the
    /// original cache-miss call.
    ///
    /// Default: `None` — selectors that have no notion of truncation never
    /// emit a warning.
    fn make_truncation_warning(&self) -> Option<Diagnostic> {
        None
    }

    /// Labels referenced by this selector's layer-creation inputs
    /// (e.g. an `ephemeral_instance(symbol="@foo", …)` inside a
    /// `layer { … }` block exposes `"foo"` here, with that literal: where a
    /// refusal of the label stands).  Used by
    /// `build_dependency_graph` to add `PreSeedLabel` edges from the
    /// labelled statement to this selector's enclosing statement so
    /// the labelled statement runs first.
    ///
    /// Only meaningful for selectors whose `layer_spec` ever returns
    /// `Some` and whose layer inputs can reference `@label`s.  Default
    /// empty.
    fn layer_label_refs(&self) -> Vec<(String, crate::span::Span)> {
        Vec::new()
    }

    /// True iff `layer_spec` ever returns `Some`. Used by the statement
    /// executor as a sync check to decide whether to drain pending futures
    /// before this command.
    fn has_layer_spec(&self) -> bool {
        false
    }

    async fn select_from_all_impl(
        &self,
        cfg: &ControlFlowGraph,
        filter: CompositeFilter,
        parent_scope: ScopeContext,
        children_scope: ScopeContext,
        demands: FamilyDemands,
        bound: ReadBound,
        eph: &EphContext,
    ) -> Result<Option<Selection>> {
        let selection = cfg
            .index
            .find_symbol(
                &NodePredicate::new(filter),
                parent_scope,
                children_scope,
                demands,
                bound,
                eph,
            )
            .await?;
        Ok(Some(selection.into_inner()))
    }

    /// The selection a statement (`user`) takes from the statement whose
    /// label it uses (`provider`), filtered by its own words; the scopes,
    /// demands and bound are those of its own read.
    async fn derive_from_provider(
        &self,
        ctx: &mut ExecutionContext,
        _index: &Index,
        provider: &Statement,
        _user: &Statement,
        _parent_scope: ScopeContext,
        _children_scope: ScopeContext,
        _demands: FamilyDemands,
        _bound: ReadBound,
    ) -> Result<Option<Selection>> {
        let provider = match provider.get_selection(&ctx) {
            Some(selection) => selection,
            None => return Ok(None),
        };
        Ok(Some((*provider).clone()))
    }
}

/// The folded symbols a default optional statement passed over; see
/// [`crate::diagnostic::Diagnostic::left_out`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// Distinct symbol names, sorted.
    pub names: Vec<String>,
    /// The read that found them was cut, so there are more.
    pub at_least: bool,
}

impl LeftOut {
    /// Name the instances a complement read returned.  A symbol with many
    /// instances is one thing left out, so this counts names, not rows.
    pub(crate) async fn named(
        index: &Index,
        found: Operand<SymbolInstanceId>,
        eph: &EphContext,
    ) -> Result<Option<LeftOut>> {
        // A cut read's rows are named as well: there are then more.
        let (instances, capped) = match &found {
            Operand::Whole(rows) => (rows.ids(), false),
            Operand::Cut(rows) => (rows.legacy_cut_ids(), true),
        };
        if instances.is_empty() {
            return Ok(None);
        }
        let filter = NodePredicate::leaf(SymbolInstanceIdMixin::new(instances));
        let names = index.symbol_names_matching(&filter, eph).await?;
        if names.is_empty() {
            return Ok(None);
        }
        Ok(Some(LeftOut {
            names,
            at_least: capped,
        }))
    }
}

pub(crate) async fn find_symbol_by_instance_id(
    index: &Index,
    predicate: &StatementPredicate,
    instances: &Vec<SymbolInstanceId>,
    parent_scope: ScopeContext,
    children_scope: ScopeContext,
    demands: FamilyDemands,
    bound: ReadBound,
    eph: &EphContext,
) -> Result<Selection> {
    find_symbol_by_instance_id_and(
        index,
        predicate,
        None,
        instances,
        parent_scope,
        children_scope,
        demands,
        bound,
        eph,
    )
    .await
}

/// [`find_symbol_by_instance_id`], the rows also passing `source`: a set
/// statement's source test (unit ST1b), which a derive renders wider.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn find_symbol_by_instance_id_and(
    index: &Index,
    predicate: &StatementPredicate,
    source: Option<&CompositeFilter>,
    instances: &Vec<SymbolInstanceId>,
    parent_scope: ScopeContext,
    children_scope: ScopeContext,
    demands: FamilyDemands,
    bound: ReadBound,
    eph: &EphContext,
) -> Result<Selection> {
    let mut parts: Vec<CompositeFilter> = predicate.filter_parts().to_vec();
    parts.extend(source.cloned());
    parts.push(CompositeFilter::leaf(SymbolInstanceIdMixin::new(instances)));
    let filter = NodePredicate::and(parts);
    // The ids are what a read kept to the read cap chose (unit U2): their
    // rows are read whole, the cut already said by that read.
    let bound = bound.by_ids(instances.len());
    Ok(index
        .find_symbol(&filter, parent_scope, children_scope, demands, bound, eph)
        .await?
        .into_inner())
}

pub trait Labeler: std::fmt::Debug {
    fn get_label(&self) -> Option<String>;
}

#[cfg(test)]
mod tests;
