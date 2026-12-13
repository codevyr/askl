//! Full-text content search verb.
//!
//! `search("query"[, case=..., whole_word=..., limit=N])` materialises one
//! ephemeral layer per visible project, whose instances point at every
//! byte-range occurrence of `query` inside that project's indexed source
//! content, up to `limit` matches PER PROJECT.  The per-project cap is
//! deliberate (not just cosmetic): each project's layer is cached
//! independently of co-visible projects, so its contents cannot depend on
//! how many matches other projects have.  The union across projects is
//! therefore bounded by `limit × visible projects`, not `limit`.
//!
//! **NO REGEX.** The query is matched as a literal string by all four
//! variants (substring / whole-word × case-sensitive / -insensitive).
//! Patterns that look regex-ish (e.g. `foo.*bar`, `[a-z]+`) are searched
//! verbatim.  Document prominently in user-facing docs.
//!
//! Defaults when an argument is omitted:
//!   * `case="smart"` — all-lowercase queries match case-insensitively
//!   * `whole_word=false` — substring
//!   * `limit=500` per project, with a truncation warning above it
//!
//! `case` is a string because it is tri-state; `whole_word` is a boolean and
//! `limit` an integer, so `whole_word="true"` and `limit="500"` are type
//! errors that name the typed spelling.

use crate::cfg::ControlFlowGraph;
use crate::span::Span;
use crate::verb::Args;
use crate::verb::LayerSpec;
use anyhow::{bail, Result};
use async_trait::async_trait;
use index::db_diesel::{
    CompositeFilter, EphContext, EphInstanceRow, EphSymbolRow, Index, LayerBatch, NodePredicate,
    SymbolTypeMixin, INSTANCE_TYPE_DEFINITION, SYMBOL_TYPE_CONTENT,
};
use index::symbols::{smart_case_sensitive, symbol_path_and_leaf};
use sha2::{Digest, Sha256};
use std::fmt::Display;
use std::sync::Arc;

use super::super::{AnchorKind, Selector, Verb, VerbClass};

/// Default per-project cap when the caller omits `limit=`.  Predictable
/// cost; explicit `limit=N` overrides it.  Aligns with how interactive
/// code-search tools (GitHub, Sourcegraph) pace result sets.
const DEFAULT_LIMIT: usize = 500;

/// Largest cap the SQL `LIMIT` bind can express (a 32-bit Integer).  A bigger
/// `limit=` is clamped to it rather than rejected: past this many matches per
/// project the cap has stopped meaning anything, and clamping HERE — before
/// the value reaches the layer key — keeps every "effectively unlimited"
/// spelling on one cache entry instead of one per number written.
const MAX_LIMIT: usize = i32::MAX as usize;

/// `search(query, ...)` selector — produces one ephemeral content-anchored
/// symbol per matching project, with N instances per symbol where each
/// instance is one byte-range match.  Implemented entirely in SQL via
/// [`Index::search_content_matches`].
#[derive(Debug)]
pub(in crate::verb) struct SearchSelector {
    span: Span,
    query: String,
    case_sensitive: bool,
    whole_word: bool,
    limit: usize,
}

impl SearchSelector {
    pub(in crate::verb) const NAME: &'static str = "search";
    /// How to narrow a search, by its own words: a name or a test beside it
    /// is refused (it takes `where`), and its matches are never of a type.
    const NARROW: &'static str =
        "more specific text, `whole_word=true`, or `where project(\"name\")`";

    pub fn new(span: Span, args: &Args) -> Result<Arc<dyn Verb>> {
        // Reject unknown named args so typos surface at parse time rather
        // than silently being ignored.
        args.accepts(1, &["case", "whole_word", "limit"])?;

        if args.count() != 1 {
            bail!("search requires exactly one positional argument: query");
        }
        let query = args.str_at(0, "query")?.to_string();
        if query.trim().is_empty() {
            bail!("search: query must be non-empty");
        }
        if query.chars().count() < 3 {
            bail!("search: query must be at least 3 characters (pg_trgm needs one full trigram for the GIN index)");
        }

        // Smart-case is resolved at parse time so the hash and the SQL
        // variant choice see a concrete bool — different `case=` values
        // that resolve to the same bool share the cache.
        let case_sensitive = match args.named_str("case")? {
            None | Some("smart") => smart_case_sensitive(&query),
            Some("sensitive") => true,
            Some("insensitive") => false,
            Some(other) => bail!(
                "search: case must be \"smart\", \"sensitive\", or \"insensitive\", got: {:?}",
                other,
            ),
        };

        let whole_word = args.named_bool("whole_word")?.unwrap_or(false);

        let limit = match args.named_usize("limit")? {
            None => DEFAULT_LIMIT,
            Some(0) => bail!("search: limit must be >= 1"),
            Some(n) => n.min(MAX_LIMIT),
        };

        Ok(Arc::new(Self {
            span,
            query,
            case_sensitive,
            whole_word,
            limit,
        }))
    }

    /// Sanitise a query for use inside the symbol name.  Replace `:` and
    /// any non-printable / control characters with `?` so the resulting
    /// `search:<query>` name renders cleanly in the UI.  No DB impact —
    /// symbol names are plain text — purely cosmetic.
    fn sanitise_for_symbol_name(q: &str) -> String {
        q.chars()
            .map(|c| if c == ':' || c.is_control() { '?' } else { c })
            .collect()
    }
}

impl Verb for SearchSelector {
    fn name(&self) -> &str {
        SearchSelector::NAME
    }

    fn narrowed_by(&self) -> &'static str {
        Self::NARROW
    }

    fn span(&self) -> pest::Span<'_> {
        self.span.as_pest_span()
    }

    /// Search rows are always content-typed; a scope's inherited default
    /// type filter (e.g. `func { search("x") }`) must not be injected into
    /// this command — it would exclude every match on the layer-read path.
    /// Explicit type filters written in the statement still apply.
    fn suppresses_default_type_filter(&self) -> bool {
        true
    }

    fn anchor_kind(&self) -> Option<AnchorKind> {
        Some(AnchorKind::Content)
    }

    fn class(&self) -> VerbClass {
        VerbClass::Predicate
    }

    /// Layer-materialising: the emission is a layer read, not a single
    /// predicate query, so it cannot be an expression atom.
    fn compound_admission(&self) -> Result<(), String> {
        Err(
            "`search` materialises a layer; its emission is not a single \
             predicate query, so it cannot appear in a filter expression \
             (write it beside the expression instead)"
                .to_string(),
        )
    }

    fn as_selector<'a>(&'a self) -> Option<&'a dyn Selector> {
        Some(self)
    }
    fn is_source(&self) -> bool {
        true
    }

    /// A match is a symbol of its own, of the content type.
    fn rows_always(&self) -> Option<CompositeFilter> {
        Some(CompositeFilter::leaf(SymbolTypeMixin::new(
            SYMBOL_TYPE_CONTENT,
        )))
    }
}

#[async_trait(?Send)]
impl Selector for SearchSelector {
    fn has_layer_spec(&self) -> bool {
        true
    }

    /// The input hash mixes the user-visible inputs (query, case,
    /// whole_word, limit) with the canonical hash of the surrounding
    /// command's filters via [`NodePredicate::hash_into`].  Different
    /// filter compositions therefore produce different cache entries; the
    /// same query under the same filter set hits the cache — under ANY
    /// upstream ephemeral context, since the input hash deliberately does
    /// not fold the eph chain.  Any eph-content dependence lives in the
    /// layer shards the executor creates alongside the root shard (each keyed
    /// on its own layer, not the chain).  Stale entries are wiped by
    /// `purge_eph_cache` on each `finalize_project`.
    async fn layer_spec(
        &self,
        cfg: &ControlFlowGraph,
        eph: &EphContext,
        composite_filter: &NodePredicate,
        _resolved: &crate::verb::LabelResolutions,
        parent_scope: &index::db_diesel::ScopeContext,
    ) -> Result<Option<LayerSpec>> {
        use index::db_diesel::ScopeContext;
        // Container scope-fusion: the scope's CONDITION (or the computed
        // parent's instance ids) keys the cache — "cache inputs, not
        // outputs" — while the byte-range resolve is deferred into the
        // populate closure, so cache hits never pay it.  Resolution runs
        // against a ROOTS-ONLY visibility so the root shard stays
        // chain-independent.
        let _ = cfg; // index handle not needed at spec time anymore
        let fusion_scope = match parent_scope {
            ScopeContext::Scope { .. } => Some(parent_scope.clone()),
            ScopeContext::Absent | ScopeContext::Deferred | ScopeContext::Unscoped => None,
        };
        let rooted_eph = EphContext::rooted(eph.roots().to_vec());

        // 1. Input hash over inputs + filter set — never the eph chain.
        let mut hasher = Sha256::new();
        // Explicit per-verb domain tag (kept byte-identical to the former
        // `EphLayerKind::Search.as_str()`) so hashes stay disjoint from other
        // verbs even though the layer kind is now the coarse `Ephemeral`.
        hasher.update(b"search");
        hasher.update((self.query.len() as u64).to_le_bytes());
        hasher.update(self.query.as_bytes());
        hasher.update([self.case_sensitive as u8]);
        hasher.update([self.whole_word as u8]);
        hasher.update((self.limit as u64).to_le_bytes());
        composite_filter.hash_into(&mut hasher);
        // Fold the container scope's CONDITION into the input hash so scoped
        // searches cache per-scope (chain-independent: conditions are pure
        // "ifs"; the ids arm covers an already-computed parent).
        match parent_scope {
            ScopeContext::Absent | ScopeContext::Deferred | ScopeContext::Unscoped => {
                hasher.update(b"scope:none")
            }
            ScopeContext::Scope { ids, filter, .. } => {
                hasher.update(b"scope-cond:");
                match filter {
                    Some(f) => {
                        hasher.update(b"f");
                        f.hash_into(&mut hasher);
                    }
                    None => hasher.update(b"-"),
                }
                let sorted = index::db_diesel::canonical_ids(ids.iter().copied());
                hasher.update((sorted.len() as u64).to_le_bytes());
                for id in &sorted {
                    hasher.update(id.get().to_le_bytes());
                }
            }
        }
        let hash: [u8; 32] = hasher.finalize().into();

        // 2. Everything expensive is deferred into the populate closure so
        //    it runs only on a cache miss; on a hit the layer's previously
        //    materialised rows are served without touching content_store.
        //    The closure runs once PER ROOT (`Fn`), so it shares its inputs
        //    via `Arc` and clones the handle into each returned future; the
        //    SQL runs on the layer transaction's own connection — no second
        //    pool checkout while the row lock is held.
        struct SearchInputs {
            query: String,
            case_sensitive: bool,
            whole_word: bool,
            limit: usize,
            filter: NodePredicate,
            sym_name: String,
            sym_path: String,
            sym_leaf: String,
            /// Container scope to fuse (None = unscoped search); resolved to
            /// byte-range triples inside the populate closure — miss path only.
            fusion_scope: Option<index::db_diesel::ScopeContext>,
            /// Roots-only visibility for the scope resolve (chain-independent).
            rooted_eph: EphContext,
        }
        let sym_name = format!("search:{}", Self::sanitise_for_symbol_name(&self.query));
        let (sym_path, sym_leaf) = symbol_path_and_leaf(&sym_name, SYMBOL_TYPE_CONTENT);
        let inputs = std::sync::Arc::new(SearchInputs {
            query: self.query.clone(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            limit: self.limit,
            filter: composite_filter.clone(),
            sym_name,
            sym_path,
            sym_leaf,
            fusion_scope,
            rooted_eph,
        });

        let scan: crate::verb::ShardedScan =
            Box::new(move |txn, root, visible_layers, eph_branch| {
                let inputs = std::sync::Arc::clone(&inputs);
                Box::pin(async move {
                    // 2a. Run the SQL for THIS root's project.  All filtering,
                    //     matching, and byte-range extraction happens inside one
                    //     of four straight-line SQL variants picked from
                    //     (whole_word, case_sensitive); the project scope is an
                    //     always-present bind, and the limit caps matches PER
                    //     PROJECT — required for cache correctness (this root's
                    //     root-shard content must not depend on co-visible
                    //     projects).
                    //     `visible_layers`/`eph_branch` select the shard: the root
                    //     shard scans persistent content (`[root.id]`, false), a
                    //     layer shard scans eph-layer content (`[L_j]`, true) —
                    //     the executor picks which via
                    //     `LayerSpec::sharded_scan`.
                    //     Scope-fusion resolve runs HERE (miss path only, on
                    //     the layer transaction's own connection): the
                    //     container condition → (object, [lo,hi)) triples, or
                    //     None when fusion degrades to the unscoped scan.
                    let scope_ranges = match &inputs.fusion_scope {
                        None => None,
                        Some(scope) => {
                            Index::resolve_scope_object_ranges(
                                txn.connection(),
                                scope,
                                &inputs.rooted_eph,
                            )
                            .await?
                        }
                    };
                    let (matches, truncated) = Index::search_content_matches_on(
                        txn.connection(),
                        &inputs.query,
                        inputs.case_sensitive,
                        inputs.whole_word,
                        &inputs.filter,
                        inputs.limit,
                        root.project_id,
                        &visible_layers,
                        eph_branch,
                        scope_ranges.as_deref(),
                    )
                    .await?;

                    if matches.is_empty() {
                        // Uniform empty shard: no matches in this project (or the
                        // filter excludes it) — the layer row itself is still
                        // materialised by the executor.
                        return Ok(truncated);
                    }

                    // 2b. One ephemeral symbol for this root's project, then one
                    //     ephemeral instance per byte-range match.  The scan
                    //     has NO ORDER BY (its LIMIT short-circuits the GIN
                    //     recheck), so under truncation WHICH matches land in
                    //     the layer is plan-dependent — an accepted trade-off:
                    //     the same hash can map to a different truncated
                    //     subset across independent materialisations, and the
                    //     truncation warning always surfaces.  Untruncated
                    //     layers hold the full match set either way.
                    let mut sym_batch = LayerBatch::new();
                    sym_batch.symbols.push(EphSymbolRow {
                        name: inputs.sym_name.clone(),
                        path: inputs.sym_path.clone(),
                        project_id: root.project_id,
                        symbol_type: SYMBOL_TYPE_CONTENT,
                        scope: None,
                        leaf_name: inputs.sym_leaf.clone(),
                    });
                    let symbol_ids = txn.insert_batch(&sym_batch, root.project_id).await?;
                    let symbol_id = symbol_ids[0];

                    let mut inst_batch = LayerBatch::new();
                    for m in &matches {
                        inst_batch.instances.push(EphInstanceRow {
                            symbol_id,
                            object_id: m.object_id,
                            start: m.start_byte as i64,
                            end: m.end_byte as i64,
                            instance_type: INSTANCE_TYPE_DEFINITION,
                        });
                    }
                    txn.insert_batch(&inst_batch, root.project_id).await?;

                    Ok(truncated)
                })
            });

        // The executor SHARDS this scan by layer: the root shard
        // (`vec![root.id]`, `eph_branch=false`) over persistent content, and
        // one layer shard (`vec![L_j]`, `eph_branch=true`) per visible eph
        // content layer.  The selection shard is a no-op (the layer shards hold
        // the content).  The verb stays layer-agnostic — one `scan`, no shard
        // knowledge — and `sharded_scan` owns the visibility mapping.
        Ok(Some(LayerSpec::sharded_scan(hash, scan)))
    }

    /// Reconstruct the truncation warning every time the layer reports
    /// truncated=true.  Cache hits and misses both reach here because
    /// `layers.truncated` is read on both paths.  The verb owns the
    /// wording and uses its own span, so the warning UX is identical
    /// across calls.  The words are the one text for a lower bound
    /// ([`crate::diagnostic::Diagnostic::lower_bound`], unit K2): the read
    /// of a project that stopped at its limit kept `limit` matches.
    fn make_truncation_warning(&self) -> Option<crate::diagnostic::Diagnostic> {
        let text = crate::diagnostic::Diagnostic::quote(self.span.as_str());
        Some(crate::diagnostic::Diagnostic::lower_bound(
            self.span.clone(),
            &text,
            self.limit,
            ("match", "matches"),
            Self::NARROW,
        ))
    }
}

impl Display for SearchSelector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SearchSelector(query={:?}, case_sensitive={}, whole_word={}, limit={})",
            self.query, self.case_sensitive, self.whole_word, self.limit,
        )
    }
}
