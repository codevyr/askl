//! The words of `askl explain`: every token the explanation prints, one
//! enum per family, each token with its word and its meaning.
//!
//! THE LAW: **every token is one lowercase word that names one thing; a
//! token is spelled like a word of the query language only when it stands
//! for that word.**  The printer ([`super`]) writes a token only through
//! [`word`](Op::word) of one of these enums; [`meaning`](Op::meaning) is the
//! sentence the token stands for (what the explanation printed before it
//! was written in tokens), for a legend to print.  The same word in two
//! families means the same thing (`own` is always "its own words").
//!
//! The trace words of a SQL statement (its path, cache branch and cache
//! outcome) are the trace log's and `perf/`'s too; [`Path`] keeps their
//! spelling, `cached_read` with its underscore.
//!
//! Not tokens: the query's own words (in backticks), the row types
//! (`Instance`, `Reference`: type names, capitalised), numbers, value names
//! (`%n`, `Rk`, `Sk`), shapes (`#…`), and the prose sections (`query:`,
//! `warnings:`, `error:`).
//!
//! THE LEGEND: each family stands in one place of a line ([`At`]), so each
//! token is one entry of the legend ([`Token`]): its group (where a reader
//! finds it: the operation, a record's field, the role, a context entry, a
//! key and the words after it, a bare word, the mode) and its text there
//! (`core`, `why=`, `why=cheapest`).  [`collect`] records every token
//! [`word`](Op::word) hands out while a closure runs, which is how the
//! printer knows the tokens it printed: it writes no token but through
//! `word()` (or `Display`, which calls it).

use std::cell::RefCell;
use std::collections::BTreeSet;

use index::db_diesel::sql_trace::{CacheBranch, CacheOutcome, Cut, SqlPath};

/// Where a family's tokens stand on a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// The operation a line starts with.
    Op,
    /// The first word of a line of a statement's record.
    Field,
    /// After the field `role`.
    Role,
    /// The first word of a context entry.
    Entry,
    /// A key, before its `=`.
    Key,
    /// A word after the key's `=`.
    After(Key),
    /// A bare word: a flag, or a word of its own.
    Word,
    /// The mode, in the type after ` : `.
    Mode,
}

/// The legend's groups, in the legend's order: where a reader finds a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Op,
    Field,
    Role,
    Entry,
    Key,
    Word,
    Mode,
}

impl Group {
    /// Every group, in the legend's order.
    pub const ALL: &'static [Group] = &[
        Group::Op,
        Group::Field,
        Group::Role,
        Group::Entry,
        Group::Key,
        Group::Word,
        Group::Mode,
    ];

    /// The group's name, as the legend prints it.
    pub fn name(self) -> &'static str {
        match self {
            Group::Op => "op",
            Group::Field => "field",
            Group::Role => "role",
            Group::Entry => "entry",
            Group::Key => "key",
            Group::Word => "word",
            Group::Mode => "mode",
        }
    }

    /// Where the group's tokens stand.
    pub fn meaning(self) -> &'static str {
        match self {
            Group::Op => "the operation: the first word of a line, after `%n = ` or `Rk = ` when the line names a value",
            Group::Field => "a field of a statement's record: the first word of an indented line under a statement",
            Group::Role => "a statement's role: the word after the field `role`",
            Group::Entry => "the kind of a context entry: the first word of a line indented under the field `context`",
            Group::Key => "a key, written `key=`, and each word written after it, `key=word`",
            Group::Word => "a bare word: a flag, a read's path, its cache branch or whether the cache answered it",
            Group::Mode => "the mode of what a read returned: the type after ` : `, or inside `Set<…>`",
        }
    }
}

/// One entry of the legend: a token, in its group, as the explanation
/// prints it there, and its meaning.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Token {
    pub group: Group,
    /// `core`, `why=`, `why=cheapest`.
    pub text: String,
    pub meaning: &'static str,
}

impl Token {
    fn new(at: At, word: &'static str, meaning: &'static str) -> Token {
        let (group, text) = match at {
            At::Op => (Group::Op, word.to_string()),
            At::Field => (Group::Field, word.to_string()),
            At::Role => (Group::Role, word.to_string()),
            At::Entry => (Group::Entry, word.to_string()),
            At::Key => (Group::Key, format!("{word}=")),
            At::After(key) => (Group::Key, format!("{}={word}", key.spelled())),
            At::Word => (Group::Word, word.to_string()),
            At::Mode => (Group::Mode, word.to_string()),
        };
        Token {
            group,
            text,
            meaning,
        }
    }
}

thread_local! {
    /// The tokens handed out while [`collect`] runs on this thread.
    static PRINTED: RefCell<Option<BTreeSet<Token>>> = const { RefCell::new(None) };
}

fn record(at: At, word: &'static str, meaning: &'static str) {
    PRINTED.with(|printed| {
        if let Some(printed) = printed.borrow_mut().as_mut() {
            printed.insert(Token::new(at, word, meaning));
        }
    });
}

/// Run `print`, and return what it returned with every token handed out
/// while it ran (on this thread).  The printer is synchronous, so these are
/// the tokens it wrote.
pub fn collect<T>(print: impl FnOnce() -> T) -> (T, BTreeSet<Token>) {
    /// Puts back what was being collected before, however `print` ends.
    struct Restore(Option<BTreeSet<Token>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            PRINTED.with(|printed| *printed.borrow_mut() = before);
        }
    }
    let restore = Restore(PRINTED.with(|printed| printed.replace(Some(BTreeSet::new()))));
    let out = print();
    let printed = PRINTED.with(|printed| printed.borrow_mut().take().unwrap_or_default());
    drop(restore);
    (out, printed)
}

/// One family of tokens: an enum whose every value has a word and a
/// meaning, standing at `$at` on a line.
macro_rules! tokens {
    (
        $(#[$doc:meta])*
        $name:ident ($at:expr) {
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

            /// Where the family's tokens stand on a line.
            pub const AT: At = $at;

            /// The token as the explanation prints it; recorded as printed
            /// while [`collect`] runs.
            pub fn word(self) -> &'static str {
                let word = self.spelled();
                record(Self::AT, word, self.meaning());
                word
            }

            /// The token's word, not recorded.
            fn spelled(self) -> &'static str {
                match self {
                    $($name::$variant => $word,)*
                }
            }

            /// The token's entry in the legend.
            pub fn token(self) -> Token {
                Token::new(Self::AT, self.spelled(), self.meaning())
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
    Op (At::Op) {
        Statement => "statement", "a statement of the query, numbered in pre-order: its own words, the line they start on, its row type";
        Context => "context", "a `context` line: numbered among the statements, no instruction of the IR; what it holds shows in the records of the statements it holds for";
        Condition => "condition", "the link by which a statement is reached from its parent (in=) when both are statements of one core, as a read of its own";
        Antijoin => "antijoin", "the test by which a statement written with no removes from its parent (in=) every row from which a line runs to what the statement ended with; the statement is resolved by itself first, and nothing it finds is drawn; under a compiled read, the antijoin that read tested of its parent's rows, driven from them, and how the statement was read (how=ids: whole by itself, a test from the smaller side; how=walk: walked to from the parent's rows), nothing of it kept";
        Operand => "operand", "a source of a statement: a label's value, a materialised layer, or every row";
        Union => "union", "a set step of a statement's head: the rows of either value";
        Minus => "minus", "a set step of a statement's head: the rows of the first value whose key (by=) is not among the second's";
        Intersect => "intersect", "a set step of a statement's head: the rows of each value whose key (by=) is among the other's";
        Core => "core", "a core: the required statements of one top-level statement, read together, joined by their conditions (lines=)";
        Read => "read", "a read: named Rk, a read the placement planned; named Sk, a stage read the placement planned for a core read in stages; named %n, one SQL statement the engine issued";
        Populate => "populate", "one SQL statement of a layer's populate transaction";
        Probe => "probe", "a probe of a statement: a read kept to the probe cap as a statement's read is to the read cap (its symbols, then their rows) that finds the instances the statement selects: whole when it has at most the probe cap in symbols and their rows fit 10 × the probe cap";
        Compiled => "compiled", "the compiled read of a core, issued for its root: one SQL statement that walks outward from the root, keeps the rows every condition admits, and reads each statement back out from what its neighbour kept";
        Kept => "kept", "what the compiled read kept of a statement, and how the statement was read";
        Emptied => "emptied", "the condition that emptied a compiled core which kept nothing, with the statement the fact is said on and the statement it names";
        Grouped => "grouped", "the grouped read of a line decided on the pair, to the statement it names: the references the compiled read walked along it, grouped by pair (one thing of the parent and one target symbol), each pair's facts aggregated and its expression decided once; how many pairs it is true, unknown and false of (pairs=); a pair is kept only where the expression is known true, or may be under an odd number of no";
        Arm => "arm", "one arm of a walk: the relation it walks (refs or has), its kind, its budget, the row type it visits and, when counted, how many it reaches";
        Alternative => "alternative", "one of the ways the choice on the line above was chosen among, each printed, the chosen one too, in the order compared: on a core, a statement it can be read from (root=); on a stage read, a neighbour it can be walked from (from=), or a statement its core can be read from; on a ring, a cut statement it can be read around; with what the estimator said its read works (work=), and the type cut when it is known to be cut; none when fewer than two were compared or nothing was known of any";
        Test => "test", "an instruction fused into the read above as a test, nested depth= levels down";
        Ids => "ids", "a statement read whole whose ids are bound into the read above without driving it";
        Unplaced => "unplaced", "the instructions the placement left unplaced because their core stopped";
        Stop => "stop", "a statement the placement cannot read, and why";
        Value => "value", "a statement's value: the instances it selected in the end";
        Step => "step", "a set step as it ran: how many symbols its two values held (left=, right=) and its result (out=), ? where they were not read, and whether the result is whole or cut";
        Totals => "totals", "the size of the engine's answer: its instances and symbols before the request's symbol cap, how many symbols it shows, and the references, edges and containment read among those; before the listing cap";
        Edgecapped => "edgecapped", "how many shown symbols have more out-edges to shown symbols than the edge cap";
        Request => "request", "the request's wall time, and what its statements took summed (they may overlap)";
        Slow => "slow", "one of the SQL statements that took longest";
    }
}

tokens! {
    /// A field of a statement's record.
    Field (At::Field) {
        In => "in", "the statement whose braces hold it; top when none does";
        Quiet => "quiet", "written with quiet: computed but not drawn, and neither are the statements in its braces";
        Drawn => "drawn", "written with forced: a relation to its parent that is drawn and requires nothing";
        Some => "some", "written with some: required, whatever it names";
        No => "no", "written with no: its parent keeps a row only when it has no such child; resolved by itself, and not drawn";
        Role => "role", "its role, required or optional, and for a required statement why it is required (why=)";
        Own => "own", "the terms it wrote itself";
        Relates => "relates", "its relationship to the statement it is in";
        Context => "context", "the record of its block: what the context lines of the blocks around it hold for it";
    }
}

tokens! {
    /// A statement's role.
    Role (At::Role) {
        Required => "required", "it must have rows for its parent to keep a row: it names a start, is written with some, or lies between two that do";
        Optional => "optional", "shown with what the statement next to it toward its core kept: its parent, or, when it stands above its core, its child; it removes nothing from it";
    }
}

tokens! {
    /// Which part of the rule made a statement required (`why=`).
    RoleWhy (At::After(Key::Why)) {
        Start => "start", "it names where to start: a name, a glob, or a source that is not all";
        Some => "some", "written with some: required, whatever it names";
        No => "no", "written with no: it starts its own component, resolved by itself before its parent is tested";
        Between => "between", "it lies between two statements that are required because they name a start or are written with some";
    }
}

tokens! {
    /// The kind of an entry of a statement's context record.
    Entry (At::Entry) {
        Project => "project", "the project setting in force";
        Package => "package", "the package setting in force";
        Type => "type", "the type setting in force";
        All => "all", "the all setting in force";
        Relationship => "relationship", "the relationship a context line holds for the block";
        Hidden => "hidden", "a term of the hidden list";
        Shown => "shown", "a term shown again by unhide";
        Limits => "limits", "the limits in force";
        Label => "label", "a label in force";
        Nesting => "nesting", "the nesting setting in force: unnest or nested, from a context line";
    }
}

tokens! {
    /// Where an operand's rows come from (`source=`).
    Source (At::After(Key::Source)) {
        Label => "label", "the value of the statement that defines the label";
        Undefined => "undefined", "a label that no statement defines";
        Materialised => "materialised", "the rows a source materialised into an ephemeral layer";
        All => "all", "every row";
    }
}

tokens! {
    /// What a set step compares a row by (`by=`).
    ComparedBy (At::After(Key::By)) {
        Symbols => "symbols", "its symbol: a row stays or goes with every row of its symbol";
        Rows => "rows", "the row itself: the right side is written instances( … ), its exact instances";
    }
}

tokens! {
    /// Why a core's root is the statement it is (`why=` on a placed core).
    RootWhy (At::After(Key::Why)) {
        Cheapest => "cheapest", "of every statement the core can be read from, the one whose read works the least (rows over the budget they are read under, summed; a range certainly below another first, else measured, else guessed, unknown the largest), a tie to the lower number; rows=: its own count";
        First => "first", "nothing is known of the work of any statement the core can be read from: the first written that names a start";
        Budgeted => "budgeted", "nothing names where to start: of the core's statements, the one whose own read the estimator finds smallest drives the core (by what is known of the sizes, then one with a test of its own before the same words without it, then the first written); its rows and each walk from them are read to the budget all= (rows=count/budget)";
    }
}

tokens! {
    /// When a placed read runs, beside its statement (`stage=`); absent for
    /// a read of the core.
    Stage (At::After(Key::Stage)) {
        Before => "before", "read before its statement: an operand";
        After => "after", "read after the core: an optional statement";
        Staged => "staged", "a stage of a core too big for one read: the statement read by itself, walked to from=, bound by the ids of the other statements it is next to that are whole (or, with none, of those handed on)";
        Ring => "ring", "a ring of a core too big for one read: a cut stage's statement read in one read with the pending statements around it (its tests), from from=, bound by the ids of the whole statements beyond them; whole, each of them is whole";
    }
}

tokens! {
    /// What drives a placed read (`driver=`).
    Driver (At::After(Key::Driver)) {
        Own => "own", "its own words, through the index";
        Value => "value", "the value of a label's statement, read whole";
        Materialised => "materialised", "the rows its source materialised into its layer";
        Ids => "ids", "the ids of its operands, joined when more than one";
        Walk => "walk", "a walk from a statement read whole, one arm per relation";
        Kept => "kept", "the final rows of its neighbour from=, the next statement toward its core";
    }
}

tokens! {
    /// The kind of a walk (`kind=` on an arm).
    WalkKind (At::After(Key::Kind)) {
        Target => "target", "a walk from a target: its budget is in references";
        Extent => "extent", "a walk of an extent: its budget is in the rows it visits";
    }
}

tokens! {
    /// What a read returns (the type after ` : `).
    Mode (At::Mode) {
        Whole => "whole", "it holds every row it asks for";
        Cut => "cut", "a limit cut something out of it: a lower bound";
        Runtime => "runtime", "decided when read: not counted to its budget";
    }
}

tokens! {
    /// Why the placement cannot read a statement (`why=` on a stop).
    StopWhy (At::After(Key::Why)) {
        Tests => "tests", "one of its reads would hold more tests than the budget a read may hold";
        Depth => "depth", "one of its reads would nest its tests deeper than the budget a read may nest";
    }
}

tokens! {
    /// How a compiled read read a statement (`how=` on a kept line).
    KeptHow (At::After(Key::How)) {
        Own => "own", "its own rows";
        Ids => "ids", "its ids read whole; with along=, tested along that condition both ways and read back out against what was kept of from=";
        Cutlabel => "cutlabel", "the rows a cut label gave it, bound as a test of its rows (with along=, both ways) and read back out against what was kept of from=: every statement of the core is then cut";
        Walk => "walk", "walked along the condition along=, read back out from what was kept of from=";
        Perrow => "perrow", "tested per row of from= along the condition along=, not walked: at most per= rows per row and arm, then, for the rows left undecided, what the decided rows did not read of total= per arm; read out from what was kept of from= to the read cap";
        Staged => "staged", "its ids, given by a whole stage of its core (a core too big for one read): with along=, tested along that condition both ways and read back out against what was kept of from=";
        Cutstaged => "cutstaged", "the rows a cut stage kept of it, handed on cut: bound as a test of its rows (with along=, both ways) and read back out against what was kept of from=; every statement of the core is then cut";
    }
}

tokens! {
    /// How an estimate is known (`known=` on a placed read, unit E6).
    Known (At::After(Key::Known)) {
        Measured => "measured", "exactly: counted, or read whole";
        Bound => "bound", "at most an upper end, from counts, and at least a lower end when one is given";
        Atleast => "atleast", "at least a lower end above zero, from counts; no upper end (a guess beside it is printed ~g)";
        Guess => "guess", "only a guess: no upper end and no lower end above zero; never checked";
        Unknown => "unknown", "nothing is known of it";
    }
}

tokens! {
    /// The step a SQL statement was issued in (`step=`).
    Step (At::After(Key::Step)) {
        Materialise => "materialise", "making the statement's ephemeral layers";
        Probe => "probe", "issued for the probe it names (probe:%n)";
        Own => "own", "the statement's own read";
        Count => "count", "a count of a walk, made to choose a compiled core's root";
        Given => "given", "the rows its source gives it: its labels' rows that pass its own words, read by id, before its tree is placed (a label use in no core of two statements: after its tree's cores); or its layers' rows that pass its own words, to the probe cap";
        Compiled => "compiled", "the compiled read it names (compiled:%n), issued for its root";
        Rows => "rows", "what the compiled read it names (rows:%n) kept of the statement, read back with its families";
        Marked => "marked", "whether the empty core of the compiled read it names (marked:%n) has a match with `symbol` written on the statement: the check of its note's last sentence";
        Spared => "spared", "whether the empty core of the compiled read it names (spared:%n) has a match with one of its `no` lines not tested: whether a row passed the lines beside it";
        After => "after", "an optional statement read from the final rows of the statement it names (after:%n), its neighbour toward its core, once its tree's cores are final";
        Stage => "stage", "the stage read it names (stage:Sk): the statement read by itself, a stage of a core too big for one read";
        Notices => "notices", "the warnings and notices said once every statement ran";
        Answer => "answer", "the edges and the containment drawn between the answer's rows";
    }
}

tokens! {
    /// A bare word that is a flag or a value of its own.
    Flag (At::Word) {
        Top => "top", "at the top level: in no statement's braces";
        None => "none", "nothing: no statement, no term, no relationship, no walk counted";
        Bare => "bare", "no relationship word was written: the edge read is the bare one";
        Carried => "carried", "the words reach the braces below too";
        Fenced => "fenced", "read apart, as a materialised part of the SQL statement: on an arm, read no further than its budget";
        Bodies => "bodies", "the line selects its parent: it starts only where what the parent stands for has a body: at an instance that has one (a definition, a file that was read, a place of a container), never at a declaration or a comment; under `symbol`, at any instance of a symbol one of whose instances has one";
        Nolimit => "nolimit", "no limit: it returns what it asks for";
        Ordered => "ordered", "it returned as many rows as its limit, in order";
        Unordered => "unordered", "it returned as many rows as its limit, in no order";
    }
}

tokens! {
    /// What must be read to decide a line's expression (`class=`).
    PairClass (At::After(Key::Class)) {
        Group => "group", "references only, with and or not: the references of each pair, grouped by pair";
        Twotable => "twotable", "containment and references in one conjunction, or a conjunction with no positive word: one table drives, the other is tested per pair";
    }
}

tokens! {
    /// Which table found the pairs of a line over two tables (`drove=`).
    PairDrove (At::After(Key::Drove)) {
        Parent => "parent", "the parent's rows: both tables read from them, every line of each pair";
        Containment => "containment", "the parent found from the child by containment (the line's driver is has): the holders of the child's rows, each judged on both tables";
        References => "references", "the parent found from the child by the references (the line's driver is a reference word), each judged on both tables";
        Both => "both", "the parent found from the child by both tables (a conjunction with no positive word, or one driver of each), each judged on both tables";
        Child => "child", "both ends in hand: the lines to the child's symbols, read by target from the parent's places, both tables";
    }
}

tokens! {
    /// A relationship word, as a statement's record (`relates`) and a
    /// condition (`edge=`) print it: the query's word, standing for it.
    Relation (At::Word) {
        Has => "has", "the relationship word has: asks for containment, the parent contains the child";
        Refs => "refs", "the relationship word refs: asks for ordinary references, a token of the parent names the child (not what a macro declares or a slot holds)";
        Declares => "declares", "the relationship word declares: asks for what the invocations of a macro declared";
        Holds => "holds", "the relationship word holds: asks for what a slot holds, the functions stored in a struct field or the implementations of an interface method";
        Calls => "calls", "the relationship word calls: asks for the references whose token is the callee of a call, a call through a struct field too";
        Writes => "writes", "the relationship word writes: asks for the references whose token is assigned or initialised";
        Takes => "takes", "the relationship word takes: asks for the references whose token is used without being called or written, a function's address passed, stored or returned";
        Reads => "reads", "the relationship word reads, the same as takes as it reads for data and fields: asks for the references whose value is used";
    }
}

impl Relation {
    /// The token of the relationship word spelled `text`.
    pub fn of(text: &str) -> Option<Relation> {
        Relation::ALL
            .iter()
            .copied()
            .find(|word| word.spelled() == text)
    }
}

tokens! {
    /// The path a SQL statement took (the trace log's word).
    Path (At::Word) {
        CachedRead => "cached_read", "a read through the result cache";
        DirectLoad => "direct_load", "a read that bypasses the result cache";
        LayerPopulate => "layer_populate", "a statement of a layer's populate transaction";
        FetchMore => "fetch_more", "a page fetched after the first";
    }
}

tokens! {
    /// The result cache's branch a cached read took (the trace log's word).
    Branch (At::Word) {
        Plain => "plain", "the plain branch: no layer";
        Persistent => "persistent", "the persistent half of a layered read";
        Ephemeral => "ephemeral", "the ephemeral half of a layered read";
    }
}

tokens! {
    /// Whether the result cache answered a read (live only).
    Cache (At::Word) {
        Hit => "hit", "the result cache answered it";
        Miss => "miss", "the database answered it";
    }
}

tokens! {
    /// The key of an attribute, `key=value`.
    Key (At::Key) {
        Line => "line", "the line of the query it is written on, as numbered under query:";
        In => "in", "the statement it is reached from";
        Edge => "edge", "on a condition, the relationship words its test admits; under limits:, the edge cap per symbol (0: none)";
        Pair => "pair", "on a condition, in place of edge=: the relationship expression it tests, as written, which is true of a pair (one instance of the parent and one target symbol, over all the lines between them) and decided by no row alone; class=group is read grouped by pair, class=twotable grouped by pair over the references and containment together";
        Pairs => "pairs", "on a grouped read, how many pairs its expression is true of, unknown of (a reference that states no role), and false of, in that order";
        Class => "class", "on a condition with pair=, what must be read to decide its expression";
        Drove => "drove", "on a grouped read of a line over two tables (class=twotable), which table found its pairs";
        Visits => "visits", "the row types its read visits";
        Left => "left", "on a set step, how many symbols its first value held";
        Right => "right", "on a set step, how many symbols its second value held";
        Out => "out", "on a set step, how many symbols its result held";
        Undecided => "undecided", "on a set step, how many symbols of its first value it left undecided and did not keep (n+: at least n, rows past the probe cap were not in hand): its second value is the right side of minus and was cut, so absence from it is unknown, and the per-row test (tested=) could not decide them within its budget, or no such test exists; the result is cut";
        Tested => "tested", "on a set step with a cut value whose absences it uses (the right side of minus) or completes (an operand of intersect), how many symbols in hand it asked of that value's own statement, read from their rows: found= of them it would have found (removed by minus, kept by intersect), notfound= it would not";
        Found => "found", "on a set step, of the symbols tested=, how many the cut value's statement would have found";
        Notfound => "notfound", "on a set step, of the symbols tested=, how many the cut value's statement would not have found";
        Source => "source", "where its rows come from";
        Text => "text", "the source as written";
        By => "by", "what a set step compares a row by";
        From => "from", "the value it is read from";
        Lines => "lines", "the conditions that join the statements of the core";
        Root => "root", "the statement the core is read from";
        Why => "why", "why it is so: one of the words written after why=";
        Rows => "rows", "how many rows: on a placed core, its root's; on a read, how many it returned (?: it never returned)";
        Stage => "stage", "when it runs beside its statement";
        Driver => "driver", "what drives the read";
        Kind => "kind", "the kind of the walk";
        Budget => "budget", "the budget it is held to: an arm's in the rows it visits, a stop's in tests or levels";
        Count => "count", "how many rows a count read counted for the arm (n+: more than n)";
        Depth => "depth", "how many levels down tests nest: a test's level; under budgets:, the most one read may nest; on a stop, how deep a read would nest";
        Tests => "tests", "how many tests: under budgets:, the most one read may hold; on a stop, how many a read would hold";
        How => "how", "how it was read";
        Along => "along", "the condition it was read along";
        Per => "per", "how many rows one row may read per arm";
        Total => "total", "how many rows all rows together may read per arm";
        Receiver => "receiver", "the statement the fact is said on";
        Neighbour => "neighbour", "the statement the fact names";
        Read => "read", "the read cap, in symbols: every read that keeps a statement's rows (its own read, a compiled core's, a derive's) keeps the rows of at most this many symbols, every row of each, within keeps= rows; past the cap in symbols it is cut, past keeps= with every symbol found not every instance of them is read (a derive, which counts its symbols over rows read to keeps=, is cut)";
        Keeps => "keeps", "under limits:, the most rows a statement's read keeps (10 × the read cap; a probe's, 10 × the probe cap); a read past it with every symbol found has not read every instance of them, a lower bound of rows";
        Probe => "probe", "the probe cap, in symbols: a probe resolves a statement of at most this many symbols whose rows fit 10 × this";
        Target => "target", "the budget of a walk from a target, in references";
        Extent => "extent", "the budget of an extent walk and of each drive from a walk into the tables, in rows";
        All => "all", "the budget of a core nothing names a start of: the most rows its driver and each walk from it read";
        Step => "step", "the step it was issued in";
        Limit => "limit", "the limit its rows are compared with: as many rows as the limit means it was cut";
        Took => "took", "how long it took";
        Instances => "instances", "how many instances the answer holds";
        Symbols => "symbols", "how many symbols; under limits:, the symbol cap per statement: the answer shows at most this many symbols of each statement and reads its edges among them (0: none)";
        Shown => "shown", "how many of the answer's symbols it shows under the symbol cap";
        References => "references", "how many references";
        Edges => "edges", "how many edges the references are drawn as";
        Containment => "containment", "how many containment edges";
        Statements => "statements", "how many SQL statements";
        Summed => "summed", "what they took summed";
        Unfinished => "unfinished", "how many never finished";
        For => "for", "the statement it was issued for";
        Work => "work", "on a placed read, what the estimator said it reads before it ran: per arm of a walk (one for an own read), in order; on an alternative, per read its way would make (its own rows first when it reads them, then each arm of each walk from rows in hand, outward), in order; the rows over the budget they are a share of, rows/budget; the rows n measured, l..h or ..h a bound, l.. at least l, ~g a guess, ? unknown";
        Kept => "kept", "on a placed read, what the estimator said it keeps of the statement it reads (a walk: the statement it reaches) before it ran: n measured, l..h or ..h a bound, l.. at least l, ~g a guess, ? unknown";
        Known => "known", "on a placed read, how its work= and its kept= are known, in that order: measured, bound, atleast, guess or unknown";
        Actual => "actual", "on a placed read, how many rows of the statement its kept= counts the executed read kept after the rest of its read narrowed them: at most what it kept itself, so it contradicts kept= only by exceeding its upper end";
        Walked => "walked", "on a placed read, how many rows each arm of the executed read walked, in the form of work= (per arm, in order, rows/budget): n exactly, l.. at least l when the walk stopped at its budget (l is the budget plus one), ? where the read walked nothing to a budget on that arm (a statement given by id, a leaf tested per row); printed only when some arm walked";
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

/// Every token of every family, as the legend names it: one entry per
/// group and text (a word printed after one key by two families means one
/// thing: `a_word_after_one_key_means_one_thing`).
pub fn every_token() -> BTreeSet<Token> {
    fn of<T: Copy>(all: &[T], token: fn(T) -> Token) -> Vec<Token> {
        all.iter().map(|t| token(*t)).collect()
    }
    [
        of(Op::ALL, Op::token),
        of(Field::ALL, Field::token),
        of(Role::ALL, Role::token),
        of(RoleWhy::ALL, RoleWhy::token),
        of(Entry::ALL, Entry::token),
        of(Source::ALL, Source::token),
        of(ComparedBy::ALL, ComparedBy::token),
        of(RootWhy::ALL, RootWhy::token),
        of(Stage::ALL, Stage::token),
        of(Driver::ALL, Driver::token),
        of(WalkKind::ALL, WalkKind::token),
        of(Mode::ALL, Mode::token),
        of(StopWhy::ALL, StopWhy::token),
        of(KeptHow::ALL, KeptHow::token),
        of(Known::ALL, Known::token),
        of(Step::ALL, Step::token),
        of(Flag::ALL, Flag::token),
        of(PairClass::ALL, PairClass::token),
        of(PairDrove::ALL, PairDrove::token),
        of(Relation::ALL, Relation::token),
        of(Path::ALL, Path::token),
        of(Branch::ALL, Branch::token),
        of(Cache::ALL, Cache::token),
        of(Key::ALL, Key::token),
    ]
    .concat()
    .into_iter()
    .collect()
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
            "compared by",
            of(ComparedBy::ALL, ComparedBy::word, ComparedBy::meaning),
        ),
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
        ("known", of(Known::ALL, Known::word, Known::meaning)),
        ("step", of(Step::ALL, Step::word, Step::meaning)),
        ("flag", of(Flag::ALL, Flag::word, Flag::meaning)),
        (
            "pair class",
            of(PairClass::ALL, PairClass::word, PairClass::meaning),
        ),
        (
            "pair drove",
            of(PairDrove::ALL, PairDrove::word, PairDrove::meaning),
        ),
        (
            "relation",
            of(Relation::ALL, Relation::word, Relation::meaning),
        ),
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
        {
            for word in ["core", "condition", "listing", "required", "optional"] {
                assert_ne!(why, word);
            }
        }
    }

    /// The words of the query language: the keywords of `askl.pest` and the
    /// engine's list of its words (`verb/words.rs`).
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
        words.extend(crate::verb::words().iter().map(|w| w.text.to_string()));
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
        ("union", "the set word `union`"),
        ("minus", "the set word `minus`"),
        ("intersect", "the set word `intersect`"),
        (
            "instances",
            "the instances of the answer, which `instances( … )` makes a set step compare",
        ),
        ("no", "the word `no`"),
        ("quiet", "the word `quiet`"),
        ("project", "the setting `project(…)` writes"),
        ("package", "the setting `package(…)` writes"),
        ("type", "the setting `type(…)` writes"),
        ("all", "the source `all`, the setting `all` writes"),
        ("label", "a label, which `label` (`@`) writes"),
        ("limits", "the setting `limits(…)` writes"),
        ("has", "the relationship word `has`"),
        ("refs", "the relationship word `refs`"),
        ("declares", "the relationship word `declares`"),
        ("holds", "the relationship word `holds`"),
        ("calls", "the relationship word `calls`"),
        ("writes", "the relationship word `writes`"),
        ("takes", "the relationship word `takes`"),
        ("reads", "the relationship word `reads`"),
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
