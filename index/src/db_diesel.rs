use diesel_async::AsyncPgConnection;
use diesel_migrations::{embed_migrations, EmbeddedMigrations};

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("../migrations");

mod attribution;
mod fragments;
mod id_set;
pub(crate) mod mixins;
pub mod pair_verdict;
mod read;
mod read_limit;
pub(crate) mod reference_test;
mod references;
mod relation;
mod selection;
mod sql;
mod sql_cache;
pub mod sql_trace;
pub mod stats;
mod traversal;

pub use fragments::Bodies;
pub use id_set::{canonical_ids, is_canonical, Cut, Mode, Operand, Set, Whole};
pub use mixins::{
    CompositeFilter, CompoundNameMixin, CurrentQuery, DefaultSymbolTypeMixin, ExactNameMixin,
    FilterLeaf, Fixed, FullNameGlobMixin, GlobNameMixin, GlobPiece, InstanceLayerMixin,
    KeptSymbolsMixin, LabelRowsMixin, LeafNameMixin, NodePredicate, PackageDescendantLeaf,
    ProjectFilterMixin, SymbolInstanceIdMixin, SymbolTypeMixin, TraversalMode, INSTANCE_TYPE_BUILD,
    INSTANCE_TYPE_CONTAINMENT, INSTANCE_TYPE_DECLARATION, INSTANCE_TYPE_DEFINITION,
    INSTANCE_TYPE_DOCUMENTATION, INSTANCE_TYPE_EXPANSION, INSTANCE_TYPE_FILE, INSTANCE_TYPE_HEADER,
    INSTANCE_TYPE_SENTINEL, INSTANCE_TYPE_SOURCE, SYMBOL_TYPE_CONTENT, SYMBOL_TYPE_DATA,
    SYMBOL_TYPE_DIRECTORY, SYMBOL_TYPE_FIELD, SYMBOL_TYPE_FILE, SYMBOL_TYPE_FUNCTION,
    SYMBOL_TYPE_MACRO, SYMBOL_TYPE_MODULE, SYMBOL_TYPE_TYPE,
};
pub use read::{
    eph_pool_manager_config, layer_shard_hash, purge_eph_cache, selection_shard_hash,
    setup_pool_session, AskSide, BoundedCount, BySymbol, ChildKeeps, Comments, ContainmentEdge,
    CoreFact, CoreFacts, CoreKept, CoreLine, CoreMembers, CoreNode, CorePairs, CoreRead, CoreRows,
    CoreUndecided, CoreWalked, CountedWalk, DeriveLine, Derived, Drive, Drivers, Elsewhere,
    EphInstanceRow, EphLayerKind, EphLayerMeta, EphRefRow, EphScopedFut, EphSymbolRow,
    EphTransaction, FamilyDemand, FamilyDemands, ImplicitEdge, Index, InstanceBody, KeptSymbols,
    LayerBatch, LayerOutcome, LeafTest, MatchedInstance, MaterialisedLayer, NameSuggestionRow,
    Order, PairDrove, ProbeOutcome, ProjectStates, Related, ResolvedSourceFile, RootShardRef,
    ScopeContext, SearchMatchRow, ShardRole, SideCount, Tested, WalkBudgets, WalkedArm, Way,
    ASK_REFERENCES_PER_CAP, DEFAULT_READ_CAP, DEFAULT_SQL_CACHE_BYTES, DFS_STRIDE,
    EPH_POOL_IDLE_IN_TXN_TIMEOUT, EPH_POOL_RECYCLING_QUERY, KEPT_ROWS_PER_CAP, POOL_JIT,
    POOL_PLAN_CACHE_MODE, PROBE_ROLE_ROWS_PER_CAP,
};
pub use read_limit::{CapOutcome, OwnRows, ReadBound, ReadLimit, SymbolCap};
pub use references::{
    ContainedInstanceRow, DisplayCursor, EdgeOccurrenceRow, ReferenceCursor, SymbolInstancePageRow,
    SymbolReferenceRow, Witness,
};
pub use selection::{
    Checked, ChildReference, EphContext, FamilyRead, FamilyReads, HasChildReference, HasEphLeak,
    HasParentReference, ObjectFullDiesel, ParentReference, QueryStatementRange,
    ReferenceFullDiesel, ReferenceRead, ReferenceResult, RootLayer, Selection, SelectionNode,
    SymbolInstanceFullDiesel, Within, CANARY_LAYER_ID,
};
pub use sql_cache::{
    vec_weight, CacheKey, CacheStats, CacheWeight, ClearOnDrop, RowKey, SqlResultCache,
};
pub use stats::{
    analyze_index_schema, ensure_planner_stats, index_table_names, index_table_stats_health,
    log_report, AnalyzeReport, BootAnalyze, StatsStaleness, TableStatsHealth,
};
pub use traversal::{ChildTraversal, Traversal};

pub type Connection = AsyncPgConnection;
