//! The words of `askl explain`: every token the explanation prints, one
//! enum per family, each token with its word and its meaning.
//!
//! THE LAW: **every token is one lowercase word that names one thing; a
//! token is spelled like a word of the query language only when it stands
//! for that word.**  The printer ([`super`]) writes a token only through
//! [`word`](Op::word) of one of these enums; [`meaning`](Op::meaning) is the
//! sentence the token stands for (what the explanation printed before it
//! was written in tokens), for a legend to print.  The same word in two
//! families means the same thing (`own` is always "its own words", `nostart`
//! always "nothing names where to start").
//!
//! The trace words of a SQL statement (its path, cache branch and cache
//! outcome) are the trace log's and `perf/`'s too; [`Path`] keeps their
//! spelling, `cached_read` with its underscore.
//!
//! Not tokens: the query's own words (in backticks), the row types
//! (`Instance`, `Reference`: type names, capitalised), numbers, value names
//! (`%n`, `Rk`), shapes (`#…`), and the prose sections (`query:`,
//! `warnings:`, `error:`).

use index::db_diesel::sql_trace::{CacheBranch, CacheOutcome, Cut, SqlPath};

/// One family of tokens: an enum whose every value has a word and a
/// meaning.
macro_rules! tokens {
    (
        $(#[$doc:meta])*
        $name:ident {
            $( $(#[$vdoc:meta])* $variant:ident => $word:literal, $meaning:literal; )*
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $( $(#[$vdoc])* $variant, )*
        }

        impl $name {
            /// Every token of the family, in the order declared.
            pub const ALL: &'static [$name] = &[$($name::$variant),*];

            /// The token as the explanation prints it.
            pub fn word(self) -> &'static str {
                match self {
                    $($name::$variant => $word,)*
                }
            }

            /// The sentence the token stands for.
            pub fn meaning(self) -> &'static str {
                match self {
                    $($name::$variant => $meaning,)*
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.word())
            }
        }
    };
}

tokens! {
    /// The operation a line starts with: what the line is.
    Op {
        Statement => "statement", "a statement of the query, numbered in pre-order: its own words, the line they start on, its row type";
        Context => "context", "a `context` line: numbered among the statements, no instruction of the IR; what it holds shows in the records of the statements it holds for";
        Condition => "condition", "the line by which a statement is reached from its parent, both of a core, as a read of its own";
        Operand => "operand", "a source of a statement: a label's value, a materialised layer, or every row";
        Core => "core", "the required statements of one top-level statement joined by their conditions";
        Read => "read", "a read: Rk, a read the placement made; %n, one SQL statement the engine issued";
        Populate => "populate", "one SQL statement of a layer's populate transaction";
        Probe => "probe", "a cardinality probe of a statement";
        Compiled => "compiled", "the compiled read of a core from its root: walked outward keeping pairs, survivors kept inward, each statement read back out from what its neighbour kept";
        Kept => "kept", "what the compiled read kept of a statement, and how the statement was read";
        Emptied => "emptied", "the line an empty core's facts name";
        Arm => "arm", "one arm of a walk: the relation it walks, its kind, its budget in the rows it visits";
        Test => "test", "an instruction fused into the read above, as a test, its depth levels down";
        Ids => "ids", "a whole value bound into the read above by its ids, which does not drive it";
        Unplaced => "unplaced", "the instructions a core that stopped left unplaced";
        Stop => "stop", "a statement the placement cannot read";
        Value => "value", "a statement's value: the instances it selected in the end";
        Totals => "totals", "the answer's size, before the request's symbol cap and listing cap";
        Edgecapped => "edgecapped", "the symbols with more out-edges than the edge cap";
        Request => "request", "the request's wall time, and what its statements took summed (they may overlap)";
        Slow => "slow", "one of the statements that took longest";
    }
}

tokens! {
    /// A field of a statement's record.
    Field {
        In => "in", "the statement whose braces hold it";
        Quiet => "quiet", "written with quiet: computed, not drawn, its braces neither";
        Drawn => "drawn", "a line from its parent, drawn by forced, that requires nothing";
        Some => "some", "written with some: required, whatever it names";
        Role => "role", "required or optional, and for a required one which part of the rule made it so";
        Own => "own", "the terms it wrote itself";
        Relates => "relates", "its relationship to the statement it is in";
        Context => "context", "the record of its block: what the context lines of the blocks around it hold for it";
    }
}

tokens! {
    /// A statement's role.
    Role {
        Required => "required", "it must have rows for its parent to keep a row: it names a start, is written with some, or lies between two that do";
        Optional => "optional", "listed with what its parent kept; it removes nothing";
    }
}

tokens! {
    /// Which part of the rule made a statement required (`why=`).
    RoleWhy {
        Start => "start", "it names where to start: a name, a glob, or a source that is not all";
        Some => "some", "written with some: a condition on its parent, whatever it names";
        Between => "between", "it lies between two statements that start";
    }
}

tokens! {
    /// The kind of an entry of a statement's context record.
    Entry {
        Project => "project", "the project setting in force";
        Package => "package", "the package setting in force";
        Type => "type", "the type setting in force";
        All => "all", "the all setting in force";
        Relationship => "relationship", "the relationship a context line holds for the block";
        Hidden => "hidden", "a term of the hidden list";
        Shown => "shown", "what is shown again (unhide)";
        Limits => "limits", "the limits in force";
        Label => "label", "a label in force";
        Nesting => "nesting", "the nesting marker in force";
    }
}

tokens! {
    /// Where an operand's rows come from (`source=`).
    Source {
        Label => "label", "the value of the statement that defines the label";
        Undefined => "undefined", "a label not defined";
        Materialised => "materialised", "materialised into a layer";
        All => "all", "every row";
    }
}

tokens! {
    /// Why a core's root is the statement it is (`why=` on a placed core).
    RootWhy {
        Smallest => "smallest", "the smallest statement read whole";
        Fits => "fits", "the smallest whole statement whose walks fit their budgets";
        Unfit => "unfit", "the smallest whole statement; no candidate's walks fit their budgets";
        Smaller => "smaller", "its walks fit their budgets and its largest takes less than a quarter of the share of its budget that the one over= takes";
        Nowhole => "nowhole", "none was read whole: the smallest that names a start";
        First => "first", "none was read whole or counted: the first that names a start";
        Nostart => "nostart", "nothing names where to start: a name, a glob, or a source that is not all";
    }
}

tokens! {
    /// When a placed read runs, beside its statement (`stage=`); absent for
    /// a read of the core.
    Stage {
        Before => "before", "read before its statement: an operand";
        After => "after", "read after the core: an optional statement";
    }
}

tokens! {
    /// What drives a placed read (`driver=`).
    Driver {
        Own => "own", "its own words";
        Value => "value", "the value of a label's statement, read whole";
        Materialised => "materialised", "its layer";
        Ids => "ids", "the ids of its operands, joined when more than one";
        Walk => "walk", "a walk from a statement read whole, one arm per relation";
        Kept => "kept", "what was kept of the statement it is in";
    }
}

tokens! {
    /// The kind of a walk (`kind=` on an arm).
    WalkKind {
        Target => "target", "a walk from a target: its budget is in references";
        Extent => "extent", "a walk of an extent: its budget is in the rows it visits";
    }
}

tokens! {
    /// What a read returns (the type after ` : `).
    Mode {
        Whole => "whole", "every row it asks for";
        Cut => "cut", "a limit cut something out of it: a lower bound";
        Runtime => "runtime", "decided when read: not counted to its budget";
    }
}

tokens! {
    /// Why the placement cannot read a statement (`why=` on a stop).
    StopWhy {
        Nostart => "nostart", "nothing names where to start: a name, a glob, or a source that is not all";
        Tests => "tests", "one of its reads would hold more tests than the budget a read may hold";
        Depth => "depth", "one of its reads would nest its tests deeper than the budget a read may nest";
    }
}

tokens! {
    /// How a compiled read read a statement (`how=` on a kept line).
    KeptHow {
        Own => "own", "its own rows";
        Ids => "ids", "its ids read whole; with along=, tested along that line both ways and read back out against what was kept of from=";
        Walk => "walk", "walked along a line, read back out from what was kept of from=";
        Perrow => "perrow", "tested per row of from= along a line, not walked: at most per= rows per row and arm, then, for the rows left undecided, what the decided rows did not read of total= per arm; read out from what was kept of from= to the read cap";
    }
}

tokens! {
    /// Why the compiled core left a core to the worklist (`why=` on a core
    /// line with `worklist`).
    FallbackWhy {
        Nostart => "nostart", "nothing names where to start: a name, a glob, or a source that is not all";
        Stop => "stop", "the placement stops at the statement at=";
        Source => "source", "the statement at= reads a source";
        Materialised => "materialised", "the statement at= materialises a layer";
        Predicate => "predicate", "the words of the statement at= are not one predicate the compiler can read";
    }
}

tokens! {
    /// How a probe was asked (`asked=`).
    Asked {
        Own => "own", "its own words, bound by no neighbour";
        Bound => "bound", "one resolved neighbour by= bound in, one probe per relation through=";
        Walk => "walk", "one neighbour walked=, the others tested= per row";
    }
}

tokens! {
    /// The step a SQL statement was issued in (`step=`).
    Step {
        Materialise => "materialise", "making the statement's ephemeral layers";
        Probe => "probe", "the probe named";
        Own => "own", "the statement's own read";
        Count => "count", "a count of a walk, made to choose a compiled core's root";
        Compiled => "compiled", "the compiled read named, issued for its root";
        Rows => "rows", "what the compiled read named kept of the statement, read back with its families";
        Notify => "notify", "a notification from the statement named, which changed its selection";
        Notices => "notices", "the warnings and notices said once every statement ran";
        Answer => "answer", "the edges and the containment drawn between the answer's rows";
    }
}

tokens! {
    /// A bare word that is a flag or a value of its own.
    Flag {
        Top => "top", "at the top level: in no statement's braces";
        None => "none", "nothing here";
        Bare => "bare", "no relationship word was written: the edge read is the bare one";
        Carried => "carried", "the words reach the braces below too";
        Fenced => "fenced", "fenced";
        Worklist => "worklist", "answered by the worklist";
        Nolimit => "nolimit", "no limit: it returns what it asks for";
        Ordered => "ordered", "it returned as many rows as its limit, in order";
        Unordered => "unordered", "it returned as many rows as its limit, in no order";
    }
}

tokens! {
    /// The path a SQL statement took (the trace log's word).
    Path {
        CachedRead => "cached_read", "a read through the result cache";
        DirectLoad => "direct_load", "a read that bypasses the result cache";
        LayerPopulate => "layer_populate", "a statement of a layer's populate transaction";
        FetchMore => "fetch_more", "a page fetched after the first";
    }
}

tokens! {
    /// The result cache's branch a cached read took (the trace log's word).
    Branch {
        Plain => "plain", "the plain branch: no layer";
        Persistent => "persistent", "the persistent half of a layered read";
        Ephemeral => "ephemeral", "the ephemeral half of a layered read";
    }
}

tokens! {
    /// Whether the result cache answered a read (live only).
    Cache {
        Hit => "hit", "the result cache answered it";
        Miss => "miss", "the database answered it";
    }
}

tokens! {
    /// The key of an attribute, `key=value`.
    Key {
        Line => "line", "the line of the query it is written on";
        In => "in", "the statement it is reached from";
        Edge => "edge", "the relationship words its test admits";
        Visits => "visits", "the row types its read visits";
        Source => "source", "where its rows come from";
        Text => "text", "the source as written";
        From => "from", "the value it is read from";
        Lines => "lines", "the conditions of the core";
        Root => "root", "the statement the core is read from";
        Why => "why", "why";
        Rows => "rows", "how many rows";
        Largest => "largest", "its counted walk that takes the largest share of its budget: count/budget";
        Over => "over", "the statement written before it that it was chosen over";
        Overlargest => "overlargest", "the largest walk of the statement over=: count/budget";
        Stage => "stage", "when it runs beside its statement";
        Driver => "driver", "what drives the read";
        Kind => "kind", "the kind of the walk";
        Budget => "budget", "the budget it is held to";
        Count => "count", "what a count read counted";
        Depth => "depth", "how many levels down";
        Tests => "tests", "how many tests";
        How => "how", "how it was read";
        Along => "along", "the line it was read along";
        Per => "per", "the rows a row may read per arm";
        Total => "total", "the rows all rows may read per arm";
        Receiver => "receiver", "the statement the fact is said on";
        Neighbour => "neighbour", "the statement the fact names";
        At => "at", "the statement it is about";
        Read => "read", "the read cap: a read cut at it is cut";
        Probe => "probe", "the probe cap: a probe resolves at most this many instances";
        Target => "target", "the budget of a walk from a target, in references";
        Extent => "extent", "the budget of an extent walk, in rows";
        Attempt => "attempt", "the attempt's number among the statement's attempts";
        Round => "round", "the probe round: 0 is wave 0";
        Asked => "asked", "how the probe was asked";
        By => "by", "the neighbour bound in, with its instances";
        Through => "through", "the relations probed through";
        Walked => "walked", "the neighbour walked, with its instances";
        Tested => "tested", "the neighbours tested per row, with their instances";
        Step => "step", "the step it was issued in";
        Limit => "limit", "the limit its rows are compared with";
        Took => "took", "how long it took";
        Instances => "instances", "how many instances";
        Symbols => "symbols", "how many symbols";
        References => "references", "how many references";
        Edges => "edges", "how many edges the references are drawn as";
        Containment => "containment", "how many containment edges";
        Statements => "statements", "how many SQL statements";
        Summed => "summed", "what they took summed";
        Unfinished => "unfinished", "how many never finished";
        For => "for", "the statement it was issued for";
    }
}

impl Path {
    pub fn of(path: SqlPath) -> Path {
        match path {
            SqlPath::CachedRead => Path::CachedRead,
            SqlPath::DirectLoad => Path::DirectLoad,
            SqlPath::LayerPopulate => Path::LayerPopulate,
            SqlPath::FetchMore => Path::FetchMore,
        }
    }
}

impl Branch {
    pub fn of(branch: CacheBranch) -> Branch {
        match branch {
            CacheBranch::Plain => Branch::Plain,
            CacheBranch::Persistent => Branch::Persistent,
            CacheBranch::Ephemeral => Branch::Ephemeral,
        }
    }
}

impl Cache {
    pub fn of(outcome: CacheOutcome) -> Cache {
        match outcome {
            CacheOutcome::Hit => Cache::Hit,
            CacheOutcome::Miss => Cache::Miss,
        }
    }
}

impl Flag {
    /// The flag of a cut read's order.
    pub fn of_cut(cut: Cut) -> Flag {
        match cut {
            Cut::Ordered => Flag::Ordered,
            Cut::Unordered => Flag::Unordered,
        }
    }
}

/// Every family, by name: each token's word and meaning, in the order
/// declared.
pub fn families() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    fn of<T: Copy>(
        all: &[T],
        word: fn(T) -> &'static str,
        meaning: fn(T) -> &'static str,
    ) -> Vec<(&'static str, &'static str)> {
        all.iter().map(|t| (word(*t), meaning(*t))).collect()
    }
    vec![
        ("op", of(Op::ALL, Op::word, Op::meaning)),
        ("field", of(Field::ALL, Field::word, Field::meaning)),
        ("role", of(Role::ALL, Role::word, Role::meaning)),
        (
            "role why",
            of(RoleWhy::ALL, RoleWhy::word, RoleWhy::meaning),
        ),
        ("entry", of(Entry::ALL, Entry::word, Entry::meaning)),
        ("source", of(Source::ALL, Source::word, Source::meaning)),
        (
            "root why",
            of(RootWhy::ALL, RootWhy::word, RootWhy::meaning),
        ),
        ("stage", of(Stage::ALL, Stage::word, Stage::meaning)),
        ("driver", of(Driver::ALL, Driver::word, Driver::meaning)),
        (
            "walk kind",
            of(WalkKind::ALL, WalkKind::word, WalkKind::meaning),
        ),
        ("mode", of(Mode::ALL, Mode::word, Mode::meaning)),
        (
            "stop why",
            of(StopWhy::ALL, StopWhy::word, StopWhy::meaning),
        ),
        (
            "kept how",
            of(KeptHow::ALL, KeptHow::word, KeptHow::meaning),
        ),
        (
            "fallback why",
            of(FallbackWhy::ALL, FallbackWhy::word, FallbackWhy::meaning),
        ),
        ("asked", of(Asked::ALL, Asked::word, Asked::meaning)),
        ("step", of(Step::ALL, Step::word, Step::meaning)),
        ("flag", of(Flag::ALL, Flag::word, Flag::meaning)),
        ("path", of(Path::ALL, Path::word, Path::meaning)),
        ("branch", of(Branch::ALL, Branch::word, Branch::meaning)),
        ("cache", of(Cache::ALL, Cache::word, Cache::meaning)),
        ("key", of(Key::ALL, Key::word, Key::meaning)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// A strict single lowercase word: letters and digits, starting with a
    /// letter; no hyphen, no space.  The trace's path words keep their
    /// underscore (the trace log and `perf/` name them so).
    #[test]
    fn every_token_is_one_lowercase_word() {
        for (family, tokens) in families() {
            for (word, meaning) in tokens {
                let underscore = family == "path";
                let mut chars = word.chars();
                assert!(
                    chars.next().is_some_and(|c| c.is_ascii_lowercase())
                        && chars.all(|c| c.is_ascii_lowercase()
                            || c.is_ascii_digit()
                            || (underscore && c == '_')),
                    "{family}: `{word}` is not one lowercase word"
                );
                assert!(!meaning.is_empty(), "{family}: `{word}` means nothing");
            }
        }
    }

    #[test]
    fn no_two_tokens_of_one_family_are_spelled_alike() {
        for (family, tokens) in families() {
            let mut seen = BTreeSet::new();
            for (word, _) in tokens {
                assert!(seen.insert(word), "{family}: `{word}` twice");
            }
        }
    }

    /// The families printed after one key (`why=`) share a word only when it
    /// means the same thing.
    #[test]
    fn a_word_after_one_key_means_one_thing() {
        let why: Vec<(&str, &str)> = [
            RoleWhy::ALL
                .iter()
                .map(|t| (t.word(), t.meaning()))
                .collect::<Vec<_>>(),
            RootWhy::ALL
                .iter()
                .map(|t| (t.word(), t.meaning()))
                .collect(),
            StopWhy::ALL
                .iter()
                .map(|t| (t.word(), t.meaning()))
                .collect(),
            FallbackWhy::ALL
                .iter()
                .map(|t| (t.word(), t.meaning()))
                .collect(),
        ]
        .concat();
        let mut meanings: BTreeMap<&str, &str> = BTreeMap::new();
        for (word, meaning) in why {
            let first = *meanings.entry(word).or_insert(meaning);
            assert_eq!(first, meaning, "why={word} means two things");
        }
    }

    /// A reason is not a role's or a record's word.
    #[test]
    fn no_reason_is_a_role_word() {
        for why in RoleWhy::ALL
            .iter()
            .map(|t| t.word())
            .chain(RootWhy::ALL.iter().map(|t| t.word()))
            .chain(StopWhy::ALL.iter().map(|t| t.word()))
            .chain(FallbackWhy::ALL.iter().map(|t| t.word()))
        {
            for word in ["core", "condition", "listing", "required", "optional"] {
                assert_ne!(why, word);
            }
        }
    }

    /// The words of the query language: the keywords of `askl.pest`, the
    /// verb names and the relationship words.
    fn query_words() -> BTreeSet<String> {
        let grammar = include_str!("../askl.pest");
        let mut words: BTreeSet<String> = grammar
            .split('"')
            // Every text between two quotes: a keyword is one of them,
            // whatever the quotes of the comments did to the parity.
            .skip(1)
            .filter(|w| w.len() > 1 && w.chars().all(|c| c.is_ascii_lowercase()))
            .map(str::to_string)
            .collect();
        words.extend(crate::verb::verb_names().into_iter().map(str::to_string));
        words.extend(
            crate::relationship::Word::ALL
                .iter()
                .map(|w| w.text().to_string()),
        );
        words
    }

    /// The tokens spelled like a word of the query, each with the word it
    /// stands for: the token is that word, or the kind or source that word
    /// writes.
    const STANDS_FOR: &[(&str, &str)] = &[
        (
            "context",
            "a `context` line, the record a `context` line writes",
        ),
        ("some", "the word `some`"),
        ("quiet", "the word `quiet`"),
        ("project", "the setting `project(…)` writes"),
        ("package", "the setting `package(…)` writes"),
        ("type", "the setting `type(…)` writes"),
        ("all", "the source `all`, the setting `all` writes"),
        ("label", "a label, which `label` (`@`) writes"),
        ("limits", "the setting `limits(…)` writes"),
    ];

    #[test]
    fn a_token_is_a_query_word_only_when_it_stands_for_it() {
        let query = query_words();
        for expected in [
            "where", "union", "any", "layer", "search", "calls", "func", "hide",
        ] {
            assert!(query.contains(expected), "`{expected}` is a query word");
        }
        let allowed: BTreeSet<&str> = STANDS_FOR.iter().map(|(w, _)| *w).collect();
        for (family, tokens) in families() {
            for (word, _) in tokens {
                assert!(
                    !query.contains(word) || allowed.contains(word),
                    "{family}: `{word}` is a word of the query and stands for none"
                );
            }
        }
    }
}
