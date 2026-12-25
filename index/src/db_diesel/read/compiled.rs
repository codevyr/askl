//! A CORE COMPILED AS NESTED TESTS (units A4, A4b; `2-algebra.md` §5,
//! `7-ir.md` §3, §4 and §10, decisions 10 to 12).
//!
//! A core is an acyclic join and its meaning is the full reduction: every
//! statement keeps exactly the rows that take part in a match of the whole
//! core.  "The reduction is compiled as nested tests from the resolved end:
//! one statement; then the rest is read top-down from the survivors"
//! (`2-algebra.md` §5).  One [`CoreRead`] is the whole core, from its root,
//! in ONE statement: it returns every statement's rows, tagged by the
//! statement (`CoreNode::tag`).
//!
//! As SQL, a chain of materialised steps, set at a time, in three passes:
//!
//! ```text
//! WITH core_1_candidates AS MATERIALIZED (<the root's rows>),
//!      -- OUTWARD: each statement beyond, walked from the candidates of
//!      -- the statement before it along their line (fenced at the walk's
//!      -- budget), each walk keeping the pairs it found (near, far); or its
//!      -- ids when it was read whole
//!      core_2_walk_… AS MATERIALIZED (SELECT <near>, <far> … LIMIT budget+1),
//!      core_3_candidates AS MATERIALIZED ((<arm>) UNION (<arm>)),
//!      -- INWARD: a statement's survivors are its candidates with a pair to
//!      -- a survivor of every statement beyond it (a walked line), or that
//!      -- pass the test against it (a line to rows read whole)
//!      core_4_kept AS MATERIALIZED (SELECT DISTINCT … FROM core_2_walk_… w
//!                                   WHERE <far side> IN core_5_survivors),
//!      core_6_survivors AS MATERIALIZED (SELECT … FROM core_1_candidates c
//!                                       WHERE (c.symbol, c.thing) IN
//!                                         (SELECT near_symbol, near_thing FROM core_4_kept)),
//!      -- BACK OUT: the root's rows kept to the read cap; then each
//!      -- statement's survivors that pair with (or pass the test against)
//!      -- the rows kept of its neighbour toward the root, kept to the read
//!      -- cap: the rows of at most cap+1 SYMBOLS, within the kept-rows budget
//!      core_7_kept_symbols AS MATERIALIZED (SELECT DISTINCT c.symbol FROM core_6_survivors c
//!                                           LIMIT cap+1),
//!      core_8_out AS MATERIALIZED (SELECT … FROM core_6_survivors c
//!                                 WHERE c.symbol IN core_7_kept_symbols
//!                                   AND <what it keeps> LIMIT budget+1),
//!      core_9_kept_symbols AS MATERIALIZED (SELECT DISTINCT c.symbol FROM core_5_survivors c
//!                                 WHERE <the line's test against core_8_out> LIMIT cap+1),
//!      core_10_out AS MATERIALIZED (SELECT … FROM core_5_survivors c
//!                                 WHERE <the line's test against core_8_out>
//!                                   AND c.symbol IN core_9_kept_symbols LIMIT budget+1)
//! (SELECT 1, id FROM core_8_out) UNION ALL (SELECT 3, id FROM core_10_out)
//!   UNION ALL (SELECT -1, 0 WHERE count(core_7_kept_symbols) > cap
//!                              OR count(core_8_out) > budget)    -- and of 3
//!   UNION ALL (SELECT <2^40 + 8·tag + arm>, count(*) FROM <each bounded step>)
//! ```
//!
//! The inward pass is the nested test of `7-ir.md` §3; the pass back out is
//! "the rest read top-down from the survivors".  WHY PAIRS, AND WHY ONE READ
//! (A4b, measured on the kernel): A4 tested a statement's candidates back
//! against the survivors beyond it with a per-row test, made for a small
//! resolved neighbour; against a large walked set that test crossed every
//! distinct far symbol with every candidate (`mod("amdgpu") { some func }`:
//! 21.6 million index probes, 16.9 s).  The walk had already found which
//! near row each far row came from; keeping that pair makes the test a
//! semi-join on rows the walk read (the same query: 0.58 s, its extent walk
//! at the 500,000 budget is most of it).  And A4 read the core once per
//! statement, each read walking its far subtree again (`dir("/linux/mm") {
//! some func { "kfree" } }`: 0.77 s in three reads, 0.40 s in one).
//!
//! A line to a statement read whole by itself (its ids given) has no walk
//! and no pairs: it is a test both ways, [`relates`]: the per-row tests,
//! except that "encloses a reference to one of these symbols" is read from
//! the smaller side ([`references_to::smaller_side_test`]), and containment
//! is read by the child's thing (below).
//!
//! A STATEMENT STANDS FOR INSTANCES, OR, WHEN IT SAYS `symbol`, FOR SYMBOLS
//! (`DECISIONS.md` §4h, law M): its braces hold of one of what it stands
//! for.  So a statement's rows are keyed by their THING.  Every row a step
//! reads from the tables carries its thing beside its columns
//! ([`row_columns`]): 0 for a row of type `Containment` (one place of its
//! container, whose thing is its symbol: a container is one thing by
//! nature), 0 for EVERY row of a statement that says `symbol`
//! ([`CoreNode::by_symbol`]: each instance is one place of its symbol), its
//! id otherwise (instance ids are never 0); the type a bind.  A marked
//! statement is thus, to this read, what a container is: one thing in many
//! places, by the same steps.  On every line the parent's side of a pair, of
//! a test and of the AND over a statement's lines is `(symbol, thing)`, so
//! two lines met in two files of one module, or by two definitions of a
//! marked function, keep it.  A statement's CANDIDATES and SURVIVORS are
//! whole things: a statement walked to is every place of each thing the
//! walk reached ([`Steps::driven_things`]; every row of a symbol a
//! reference names, [`Steps::driven`]); its own rows are whole by their
//! words; given ids are made whole by reading every place of each thing 0
//! among them ([`Steps::own_candidates`], unit W1: an earlier read kept
//! only some places); and a test or a kept pair keyed by thing keeps or
//! drops all the places of a thing together.  What a statement KEEPS of
//! them is the rows that witness its lines (below).
//!
//! A LINE REACHES WHAT ITS INDEX ROW RECORDS: a containment row the HELD
//! INSTANCE, a reference row the NAMED SYMBOL (every instance of it: a
//! reference names no instance).  So a child is keyed by its THING along
//! containment and by its SYMBOL along a reference ([`PairKind`],
//! [`ChildKey`]); the held instance's thing, in the child's sense, is the
//! instance itself, or its symbol where the child is a container or says
//! `symbol` (the parent then holds SOME instance of the symbol: a header's
//! declaration of a function whose definition elsewhere met the child's
//! braces).  The direction of the walk says which side is near:
//!
//! - DOWN, a walk from the parent: containment is walked from the parent's
//!   rows (`walk_held`), each pair `(near_symbol, near_thing, symbol, id,
//!   thing)` with the held instance's thing in the child's sense, and the
//!   child's rows are driven by thing ([`Steps::driven_things`]); a
//!   reference line (`walk_referred`), each pair `(near_symbol,
//!   near_thing, symbol)`, drives by symbol ([`Steps::driven`]).  Both arms
//!   of a child that says `symbol` drive once, by symbol.
//! - UP, a walk from the child: containment is walked up from the child's
//!   rows themselves (they are whole things: every instance of a marked
//!   child's symbol is among them), each pair `(near_symbol, near_thing,
//!   symbol, thing)`; a walk from a target starts from the references to
//!   the child's symbols, each pair `(near_symbol, symbol, thing)`; the
//!   parent's things driven as before.
//! - A test against a statement read whole ([`relates`]): a child against
//!   its parent by its thing (some row of it in the parent's extents); a
//!   parent against its child around every instance of the child's things
//!   ([`containment::instances_of_things`]: the child's rows given are the
//!   ones it kept, which need not be every place of its thing).
//! - A leaf tested per row ([`Steps::tested_line`]): a held instance is a
//!   hit when it is a row of the leaf (when the leaf says `symbol`, when
//!   its symbol has one); the stream is the leaf's held rows (every row of
//!   a held symbol, marked) and every row of the symbols referred to.
//!
//! A LINE SELECTS ITS PARENT ONLY WHEN THE INSTANCE AT ITS PARENT END HAS A
//! BODY (`DECISIONS.md` §4j, unit BE; [`fragments::has_body`]).  Every
//! line of a core is between two required statements, so every line
//! selects its parent: a pair, a test and a hit start only at a place of
//! the parent's thing that has a body, the place that holds the child's
//! instance or that the reference sits in.  It is a test of that place,
//! per line, not of the statement's rows: a prototype of a marked
//! statement stays one of its candidates (a walk up from it to the header
//! that holds it is a line the prototype is the CHILD end of), and starts
//! no line.  Where the place is fetched from the tables (a walk up: the
//! declaration around a reference, the holder; a walk down along the
//! references: the declaration the reference sits in) the test is of that
//! row; where it is a step's row (a walk down along containment, a test
//! of parents, a leaf tested per row, the extents a child is tested
//! against) it is the step's column `body` ([`row_columns`]), read where
//! the row was fetched.  The far end of a line asks nothing.
//!
//! What is not keyed so here: drawing (the answer's has-edges are drawn
//! between shown symbols, unit U5).  A label use is given its rows before
//! this read (units U4b, M3): the rows its label holds that its words
//! admit (with `symbol`, every row of their symbols), or read by them as
//! its predicate.  The optional statements are not read by this module: their
//! derives follow the same law and keep their witness rows in
//! `read/derive.rs` (units W2, M2).
//!
//! # WHAT A STATEMENT KEEPS (unit W1; `DECISIONS.md` §4g, 2026-12-11)
//!
//! What matches is decided on things and symbols, above.  What a statement
//! KEEPS (its rows returned: what the answer ships, what the read cap and
//! the kept-rows budget count, what is read out from it) is the rows that
//! witness its lines, a condition of its `out` step besides the line's
//! test ([`Steps::kept_test`]).  Every line of a core is required, so every
//! line narrows:
//!
//! 1. a statement with a child line keeps the rows whose own interval
//!    relates to a child's survivor (its symbol along a reference, its thing
//!    along containment), over its child lines: a row that is its own
//!    thing always does; a place of a thing 0 (a container's, or an
//!    instance of a statement that says `symbol`) when it witnesses a line
//!    itself;
//! 2. a statement with children none of which is in the core (or in this
//!    read) keeps every row; given by ids, the rows it was given;
//! 3. a statement with no children keeps the rows a kept parent row holds,
//!    and every row of a symbol a kept parent row refers to (where the word
//!    admits references only, every row); a symbol none of
//!    whose rows is so kept keeps all of them.
//!
//! The witnesses are read from what the line's read holds already: a walk's
//! rows name both rows of each pair, a test of a parent against a child
//! read whole keeps the parent's rows that relate by id, a tested leaf's
//! hits are a step.  Only a leaf on a line read as a test is tested again.
//!
//! ```text
//! core_N_witness  AS (SELECT w.near AS id FROM <walk down> w            -- 1, child beyond
//!                     WHERE w.near_thing = 0 AND <the child's key> IN <child survivors>)
//! core_N_witness  AS (SELECT w.id AS id FROM <walk up> w                -- 1, child toward the root
//!                     WHERE w.thing = 0 AND <the child's key> IN <child kept>)
//! out: … AND (c.thing <> 0 OR c.id IN core_N_witness OR c.id IN <a test's rows> …)
//!
//! core_N_witness  AS (SELECT w.id AS id FROM <walk down along containment> w  -- 3
//!                     WHERE (w.near_symbol, w.near_thing) IN <parent kept>)
//! core_N_witness  AS (SELECT w.near AS id FROM <walk up along containment> w
//!                     WHERE (w.symbol, w.thing) IN <parent survivors>)
//!       (the referred symbols the same way, from the walk along the references)
//! core_N_witnessed AS (SELECT DISTINCT symbol FROM <leaf survivors> c WHERE <a witness>)
//! out: … AND (<a witness> OR c.symbol NOT IN core_N_witnessed)
//! ```
//!
//! The steps are read whole: not cut, not counted (a walk they read was
//! counted and is cut as it is).  A line is still followed from the whole
//! thing: what is read out from a statement's kept rows is keyed by their
//! things and symbols, which the projection keeps (each kept thing keeps
//! the place through which it relates; each symbol keeps a row), and a
//! test against its kept rows' extents sees every place that holds or
//! names a symbol of the statement beyond (such a place witnesses that
//! line, so it is kept).  A read driven by a statement's kept rows as given
//! ids reads every place of their containers ([`Steps::own_candidates`]).
//!
//! Every walk is bounded (`plan::Budgets`: about 30,000 references from a
//! target, about 500,000 rows for an extent), the root's own rows too, and
//! so is every drive from a walk into the tables ([`Steps::driven`],
//! counted as walked); each statement's rows are kept to the request's read
//! cap.
//!
//! THE READ CAP COUNTS SYMBOLS (`DECISIONS.md` §4g, unit U2;
//! [`SymbolCap`]): a statement keeps the rows of at most `cap + 1` symbols,
//! every row it keeps of each (unit W1: the rows that witness its lines),
//! and at most `cap × KEPT_ROWS_PER_CAP` rows in all (the kept-rows budget,
//! 10,000 at the default cap; not the extent budget, which bounds walks and
//! drives: [`Steps::kept_to_cap`]).  It is cut when it found more than
//! `cap` symbols, which the read says by a mark of its own, `(-tag, 0)`:
//! the rows returned carry no symbol, so the engine cannot count them.  A
//! CUT SAYS WHAT IS MISSING (unit U2b): when its rows ran past the budget
//! with every symbol found (the symbols are counted over all its
//! survivors), it has NOT EVERY INSTANCE READ, a second mark, `(-tag, NOT_EVERY_INSTANCE_READ)`
//! ([`CoreKept::not_every_instance_read`]): every symbol is there, some with only some of
//! their rows, and what is read out from it is cut.  A symbol can still bring many rows (a name
//! referred to brings every row of it: `init_module`, 9,714), and a cap on
//! rows cut answers whole in symbols.
//!
//! A CUT WALK KEEPS WHAT IT FOUND AS A LOWER BOUND (decisions 11, 12): a
//! step that ran past its budget is told by its count (below), and every
//! statement's rows are returned all the same, each marked cut.  Why every
//! row returned is still a row of a full match when walks are cut, with
//! pairs (the reasoning is about what a cut can remove, never add).  A
//! line's relation holds between the parent's THING and the child's KEY
//! (`DECISIONS.md` §4h): some place of the thing holds an instance of the
//! child's thing (the instance itself; any instance of the symbol where the
//! child says `symbol`; any place of a container), or encloses a reference
//! the line admits to the child's symbol; a match assigns a row to every
//! statement so that every line holds of the parent's thing and the child's
//! key; a row lies on a match when a match assigns its statement a row of
//! the same thing.
//!
//! 1. A walk's rows are a SUBSET of the true pairs: its `LIMIT` drops rows,
//!    and every row it keeps satisfies the relation (the join and the role's
//!    test are the relation's text, unchanged by the cut); both keys of a
//!    pair, a thing included, are read from the rows the pair joins, the
//!    far thing in the far statement's sense (its mark is the read's, not
//!    the data's).  A walk up along containment starts from the child's
//!    candidates, which are true rows of it; the pair keys the child by the
//!    thing of the row it started from.  A candidate is admitted only by a
//!    pair the walk kept: walked to along a reference from its parent, every
//!    row of the symbol the pair names (every one relates: a reference names
//!    a symbol); walked to otherwise, every place of the thing the pair
//!    names (every one relates: a place of a thing 0 is the thing).  So
//!    every candidate truly relates to some candidate of its neighbour
//!    toward the root.
//! 2. Inward, by induction from the leaves: a survivor of a statement has,
//!    for each line beyond it, a kept pair (a true relation) to a survivor
//!    there, or passes the test against that statement's survivors (tests
//!    are not cut), each keyed by its thing; so its thing heads a match of
//!    the subtree beyond it.  Two lines may be met at two places of one
//!    thing (two files of a module, two definitions of a marked function):
//!    both pairs are true relations of that one thing, which is what a
//!    match asks.  A cut walk can only make a survivor missing, not make one
//!    wrong.
//! 3. Back out, by induction from the root: a row kept of the root is a
//!    survivor, so the whole core has a match through its thing.  A row
//!    kept of a statement further out is a survivor (a match of its own
//!    subtree) with a true pair (or a passed test) to a kept row of its
//!    neighbour toward the root (to its thing where the neighbour is the
//!    parent; to its key where it is the child), which by induction lies on
//!    a full match; the core is a tree, so replacing that match's part
//!    beyond the line by this row and its own subtree's match gives a full
//!    match through this row: the line holds between the parent's thing and
//!    the child's key, whichever row of either the match had.
//! 4. The read cap only drops rows of a statement's `out` step: the rows of
//!    the symbols past the `cap + 1` kept (whole symbols, every survivor row
//!    of each), or, past the kept-rows budget, rows of a kept symbol, possibly
//!    some places of a thing.  `out` is a subset of the survivors, so (3)
//!    holds for whatever rows it kept; and what is read from it outward only
//!    drops rows too: a pair or a test keyed by the thing of a kept row holds
//!    for every place of it, one keyed by the symbol of a kept row for every
//!    row of it, and one keyed by a dropped place, instance or symbol is
//!    lost, never made.  Choosing the symbols reads the survivors
//!    (`SELECT DISTINCT … LIMIT cap+1`), it adds no row: every row of `out`
//!    is a survivor that passed the line's test.  A drive bounded by its
//!    budget ([`Steps::driven`], [`Steps::driven_things`], and the drive
//!    that reads the places of a given thing 0, [`Steps::own_candidates`])
//!    drops candidates as a cut walk drops pairs: by (1) a candidate is
//!    still admitted only by a kept pair or a passed test, so the read is
//!    cut, never wrong.
//! 5. WHAT A STATEMENT KEEPS (unit W1) only drops rows of `out`, by steps
//!    read whole from the line's own walks and tests (a walk that was cut
//!    cuts the read): it is a condition of `out` beside the line's
//!    test, so every row kept is a survivor that lies on a full match by
//!    (3).  It keeps the THINGS and SYMBOLS of `out`: a kept thing relates
//!    to a child's key through some place, which witnesses that line; a
//!    symbol of a leaf keeps a row (the held or referred one, else all).  So
//!    what is read out from it, keyed by things and symbols, is what would
//!    be read from every place: a walk from a kept thing 0 is keyed by the
//!    thing, a test of the statement beyond (its child) against its kept
//!    rows' extents finds every place that holds or names one of the
//!    child's keys, since such a place witnesses that line, and a test of
//!    its parent against its kept rows reads every instance of its things
//!    ([`containment::instances_of_things`]), not only the kept ones.  The
//!    witnesses of a line are read against the child's survivors (beyond)
//!    or the rows kept of it (toward the root), and those of a leaf against
//!    the parent's rows kept (toward the root) or its survivors (beyond): a
//!    key of either that relates to a kept thing lies on a full match
//!    through it (the tree, as in (3)), so a whole read keeps exactly the
//!    witnesses.  A tested leaf's witnesses are the rows a hit decided; a
//!    place of a thing 0 left undecided cuts the read, since it might
//!    witness the line.
//!
//! A leaf tested per row (below) keeps a thing on a hit at any of its
//! rows (a hit is a held instance or a reference whose SYMBOL has a row of
//! the leaf); a row left undecided cuts the read unless another row of its
//! thing hit, so a thing is dropped as "no" only when each of its rows is.
//!
//! So a cut read returns true rows and possibly not all of them: "at least
//! N".  Where the probe's walk is no answer when cut
//! ([`Relation::complete_sql`] guards it), here nothing is guarded.
//!
//! Read under the request's combined visibility, as the probes are: every
//! layered table of every step names its layers.
//!
//! # A LEAF TESTED PER ROW, NOT WALKED (unit A4f)
//!
//! A line marked [`CoreLine::tested`] (the engine's rule: a `some` leaf
//! whose parent's ids are given) is not walked to the walk budget.  Its
//! parent's survivors are decided per row, and the leaf's rows are streamed
//! out, kept to the read cap (the step numbers are those of a core of two
//! statements with both arms; the steps of an arm the line does not have
//! are left out):
//!
//! ```text
//! core_2_tested_held   per row c: (held, held_read), a LATERAL that reads at
//!                      most k+1 held instances and stops at the first that is
//!                      a row of the leaf (where the leaf says `symbol`: whose
//!                      SYMBOL has one, the held row itself or a lookup by its
//!                      symbol: containment::held_prefix_test)
//! core_3_tested_pairs  per row c not decided above: its first k+1 references
//!                      (references_in::prefix_pairs_from_rows)
//! core_4/5_tested_hits the symbols of the pairs that are the leaf's (each
//!                      tested once), then the rows whose prefix names one
//! core_7_tested        per row: held, refs in {1 yes, 0 no, -1 undecided} and
//!                      the rows each arm read
//! core_8 .. core_17    ROUND 2, per arm: the rows left undecided there; their
//!                      rows on the arm counted to what the rows round 1
//!                      decided did not read of the budget; walked (and the
//!                      instances they hold, or, where the leaf says `symbol`,
//!                      the symbols they reach, tested once each against the
//!                      leaf) only when they fit
//! core_18_decided      the things of the rows a hit decided, in either round
//! ... survivors: (c.symbol, c.thing) IN (SELECT symbol, thing FROM core_18_decided)
//!                      AND the other lines
//! core_20/21_out       the parent's rows kept, to the read cap (in symbols)
//! core_22_outermost, core_23_stream_held, core_24_stream_referred
//!                      the instances the outermost kept rows hold, and the
//!                      symbols ANY kept row refers to, each bounded
//! core_25 .. _28       the leaf: every row of it of the symbols referred to,
//!                      and its rows held, by their things, each a bounded
//!                      drive, then their union (a leaf that says `symbol`:
//!                      every row of the held and referred symbols, one drive)
//! core_29/30_out       the stream kept to the read cap, as any statement's rows
//!                      (the rows of at most cap+1 symbols, unit U2)
//! UNION ALL (SELECT 0, 0 WHERE a row is undecided after round 2, and no row
//!                      of its thing was decided)
//! UNION ALL (SELECT -<leaf>, 0 WHERE a stream arm or its drive ran past the
//!                      extent budget)
//! UNION ALL (SELECT -<leaf>, 0 WHERE the stream has more than cap symbols or
//!                      more rows than the kept-rows budget)
//! ```
//!
//! WHY IT IS TRUE.  A row is decided only on a hit: a held instance that
//! is a row of the leaf (whose SYMBOL has one, where the leaf says
//! `symbol`), or a reference the line's test admits whose SYMBOL has a row
//! of the leaf (the predicate is the leaf's own, [`Steps::rows_of`]'s;
//! `DECISIONS.md` §4h: the line is between the parent's thing and the held
//! instance, or the named symbol); it relates,
//! and so does its thing, of which it is a witness (unit W1: the parent
//! keeps the rows a hit decided; a place of a container left undecided
//! cuts the read).  A row is a "no"
//! only when every arm read all its rows (a prefix that ended before `k +
//! 1`, or a round-2 walk within what it was given) and none was a hit; a
//! thing is dropped as a "no" when each of its rows is.  Any other row is
//! UNDECIDED: when no row of its thing hit, its thing is dropped and the
//! whole core is cut, "at least N" (decision 12), never "no": the rows read
//! out from the parent depend on its rows, and so does every statement
//! inward of it.
//! The leaf's stream reads from the parent's rows kept (`out`) only, so
//! every row it shows is of a symbol that relates to a kept row; whole, it
//! shows all of them (the held arm reaches each held instance from the one
//! outermost kept row around it; the referred arm reads the references of
//! EVERY kept row, since a relation row is attributed only to the
//! declaration it sits directly in, the critic's amendment 3), and it is
//! driven once from the union of the two arms' symbols, so N streamed rows
//! are N distinct rows.  With more than
//! cap symbols it is cut by the cap (unit U2: it keeps the rows of cap+1
//! of them); otherwise it is cut only when a stream arm or its drive ran
//! past the extent budget (the negative marks), which cuts the leaf alone:
//! the parent was decided without it.
//!
//! THE BUDGETS (`7-ir.md` §4 rule 3).  Round 1 reads at most `k + 1` rows
//! per row and arm (`LeafTest::per_row`, `⌊extent budget / rows⌋`), so at
//! most the extent budget (plus one per row) per arm.  Round 2 gives the
//! rows left undecided on an arm what the rows round 1 DECIDED did not read
//! of the budget, and reads their rows from their start: their prefixes are
//! read again, so the test reads at most the budget plus the undecided
//! prefixes (at most `k + 1` per undecided row) per arm.  That is what keeps
//! class (d) out: where the line's walk fits the budget, the undecided rows'
//! rows fit what the decided ones left, so round 2 decides them all; a test
//! is cut only where the walk would be.  (Charging the undecided prefixes
//! to round 1, the reading that keeps the reads within the budget itself,
//! cut `dir("/linux/sound/soc/codecs") { some mod }`, whole by the walk.)
//! Round 2 counts before it walks (the count reads no symbol), and walks
//! only rows that fit, so a line past its budget pays a count, not a walk.
//! The stream's arms read at most the extent budget each.  No `ORDER BY`
//! anywhere: which rows a cut stream shows is the executor's order (cut
//! reads stay unordered).
//!
//! WHERE THE CHOICE LIVES.  This is a hand-built variant of ONE LINE'S READ
//! (`7-ir.md` §4: "a rule that only makes a correct plan faster belongs in
//! that relation's SQL variant"), not a placement: `place_reads` still
//! fuses the leaf into its parent's line read as a test, with the same
//! walk arms and budgets, and the root is the same statement.  What changes
//! is how that one line is spelled.  The choice is the engine's (it reads
//! facts the plan does not: `some`, a label's definition, a later reader)
//! and is handed to the read as [`CoreLine::tested`].
//!
//! Measured through the engine (kernel, dev, `askld:a4f`, warm third run,
//! the read's time in the SQL trace; the request's time against `askld:a4e`
//! in brackets, unit A4f's notes): `mod("amdgpu") { some func }` 63 ms
//! (request 0.86 -> 0.33 s): 923 module rows, whole,
//! where the walk said "at least 923" (round 1 leaves one row of 18,872
//! references undecided, round 2 decides it); `dir("/linux/mm") { some func
//! }` 18 ms (0.27 -> 0.12 s); the files under `amd/include/asic_reg/` with
//! `{ some func }` 510 ms (1.24 -> 0.58 s) and `{ some type }` 531 ms (1.30
//! -> 0.62 s); `dir(".../asic_reg/dcn") { some mod }` 747 ms (1.25 -> 0.72
//! s); `.../nbio` 560 ms (1.32 -> 0.55 s); `mod("amdgpu") { some mod }` 332
//! ms (0.31 -> 0.31 s); `dir("/linux/sound/soc/codecs") { some mod }` 604 ms
//! (0.41 -> 0.60 s: SLOWER, a leaf that matches nowhere costs a walk's
//! worth of prefixes and then the walk of the undecided rows; OPEN (A4f)).

//!
//! # WHAT SURVIVES BELOW A STATEMENT WALKED TO FROM ITS CHILD (unit N2)
//!
//! A statement the read walks to from a statement in its braces (a line
//! toward the parent: the root lies inside its braces) has as its
//! candidates its rows that relate to the candidates of that child, and the
//! child's in turn were reached from inside the braces: no statement outside
//! its braces had a part in them.  The read returns them too, one arm per
//! such statement, `(tag + BELOW_TAG, id)`, to the read cap
//! ([`CoreBelow`]):
//!
//! ```text
//! UNION ALL (SELECT <tag + 2^32>, c.id FROM <core_9_candidates kept to the read cap> c)
//! ```
//!
//! It is what the notice of a slot passed over asks of the statements below
//! a listing (`askld::statement::notices`, unit N2), which it walked down
//! level by level before.  A statement walked to from its parent has
//! candidates that the parent's rows chose, and a given one has its ids:
//! neither is returned.
//!
//! # THE FACTS OF AN EMPTY CORE (unit A5c)
//!
//! When the root kept no row, the read also returns what tells which line
//! emptied the core (the engine's rule is `askld::statement::compiled`,
//! `emptiness_note`), as rows `(-tag, code)` ([`CoreFact`]), each returned
//! when its fact holds; of every statement with a line beyond it:
//!
//! ```text
//! Reaches(x)    EXISTS (SELECT 1 FROM <x's candidates>)
//! Holds(x)      EXISTS (SELECT 1 FROM <x's survivors>)          (not the root)
//! Alone(x, i)   EXISTS (<x's candidates> c WHERE <line i's test>)   (2+ lines)
//! Others(x, i)  EXISTS (<x's candidates> c WHERE <every other line's test>)  (3+ lines)
//! ```
//!
//! Each behind the gate `NOT EXISTS (SELECT 1 FROM <the root's out>)`,
//! written first in its `WHERE`: for a core that is not empty the gate is
//! false and no fact's sub-select runs (`EXPLAIN (ANALYZE)`: "never
//! executed"); no further read is made either way.  The tests are the
//! inward pass's own conditions over its own steps, so a fact reads only
//! what the read made, or would have made had a test not stopped first.
//! A line's "alone" when it is the only one is the statement's survivors'
//! fact, and its "others" the candidates' fact; of two lines, each line's
//! "others" is the other's "alone" ([`CoreFacts`]): those are not asked.
//!
//! # A READ SAYS HOW MANY ROWS IT WALKED (unit E8)
//!
//! Every step bounded by a budget of its own (the root's own rows when not
//! given; each walk: the references of an extent walk, the fenced points of
//! a walk from a target, the pairs of a containment walk; each drive from a
//! walk into the tables, unit U2) is returned as
//! one row `(2^40 + 8·tag + arm, count(*))` ([`CoreWalked`],
//! [`WalkedArm`]): `tag` the statement walked to.  The count is the one the
//! overflow row made before, `(SELECT count(*) FROM step) > budget` under
//! an `OR`: with no step past its budget every such count was taken
//! already, so the read counts nothing more, and the engine compares each
//! with its budget ([`CoreRows`]: one past it cuts every statement, as the
//! overflow row did).  An aggregate over a MATERIALIZED step, after it: no
//! join, nothing the planner can fold into the walk, the walk's plan
//! unchanged.  Measured on dev (`dir("/linux/mm") { some func { "kfree" }
//! }` from the directory, 103,893 references and 13,931 pairs walked;
//! EXPLAIN ANALYZE, third run, four runs each way): the counts took 5.6 and
//! 0.76 ms both before and after; the read 186.7 to 189.2 ms before, 189.1
//! to 193.8 ms after (noise: every node's plan the same).  Where a step
//! did run past its budget, the `OR` stopped at the first and the counts
//! now count the rest too (each at most its budget plus one rows of a
//! step already made).  A leaf tested per row and its stream (unit A4f)
//! keep their own marks and report nothing.
//!
//! # A CORE'S OWN SETS ARE JOINED BY HASH (unit Q3)
//!
//! Every step is a materialised CTE, and PostgreSQL has no statistics for
//! one: it guesses a handful of rows.  Where a step tests rows against a
//! set the read built itself, the test is spelled so that no estimate picks
//! how it runs (`15-plan-flips-diagnosis.md`, F2 and f6):
//!
//! - a step's rows tested against another step (the kept pairs, the
//!   survivors, the rows kept back out, a test step, what a tested leaf
//!   decided, the hits of its pairs) is a hashed lookup, `(x IN (SELECT …
//!   FROM core_…)) IS TRUE` ([`relation::hashed_in`]), never a semi-join
//!   whose method the guess picks (it picked a nested loop over 21,033 x
//!   1,001 rows after some starts: 255 ms or 1,000 ms);
//! - a statement's rows reached from a step (the candidates walked to, the
//!   tested leaf's referred stream) are driven from the step's distinct
//!   keys by a fenced `LATERAL` into the primary keys ([`Steps::driven`]),
//!   and the symbols of a leaf's pairs by `LATERAL … LIMIT 1`: no index on
//!   the statement's words competes with the drive.
//!
//! Left to the planner, and why: a walk's own drive from a step into a
//! table (`pd.id IN (SELECT id FROM core_…)`, the containment joins of
//! `has_pairs_from_rows`), which reads by index from the rows it has; and
//! the interval joins between two steps (`held_test`, the
//! smaller side's join to the candidates, `outermost`), which test a range,
//! not a membership, and so have no hashed spelling.  The `NOT IN` of the
//! marks and the `IN` under the tested `CASE` were never pulled up.
//!
//! # A LEAF WHOLE BY ITS WORDS IS READ FROM THE LINE TO IT (unit P1)
//!
//! A statement whose own probe resolved it is whole, and its ids are every
//! row of its words ([`CoreNode::by_words`]).  Given by ids, the read
//! fetched every one of them before testing them against the line: a merged
//! name (`init_module`, one symbol, 9,714 rows) under one file made the
//! read fetch the 9,714 rows by key (a parallel bitmap scan of the primary
//! key, then `symbols` and `objects` per row: 36 of the 55 ms, 115,465
//! buffers on dev) and carry them through the union, the instances of the
//! test and the test back out (the rest), to keep the one row the file
//! holds.  Spelling the array otherwise does not help (`IN (SELECT
//! unnest(…))`: 73 ms; a hashed test: 1.8 s, a sequential scan): what
//! costs is reading the rows.
//!
//! So a statement whole by its words with no line beyond it, reached by a
//! line, is read in the form that reads fewer rows, decided in the read
//! from bounded counts ([`Steps::words_candidates`]): its ids (`n` rows),
//! or its words from what the line's walks reach, when they reach at most
//! `n` rows.  The forms select the same rows of it that relate along the
//! line, which are all the test of the line reads; the statement stays
//! whole either way (its count, its rows kept, its witnesses).  Measured on
//! dev (EXPLAIN ANALYZE, warm, third run): `bt-bmc.c { has
//! func("init_module") }` 55 -> 0.7 ms (675 buffers), `bt-bmc.c {
//! "init_module" }` 44 -> 1.3 ms, `dir(…/ipmi) { has file { has
//! func("init_module") } }` 48 -> 16 ms (the rest is the walk to the
//! files); a small leaf (one to four rows) pays the planning of the steps
//! that decide, about 1 ms, and a leaf whose neighbour has more rows than
//! it is given (`mod("amdgpu") { { "spinlock_t" } }`, 49,901 against 931)
//! pays a count of them to `n + 1`.

use super::*;
use crate::symbols::InstanceType;
use std::collections::HashSet;

/// The columns every candidates, survivors and out step has, in this order:
/// what a test reads of a candidate `c`.  The last but one says whether the
/// row HAS A BODY ([`fragments::has_body`], unit BE: a line selects its
/// parent only from a row that has one), read where the row is fetched;
/// the last is its THING (`DECISIONS.md` §4g), its key with its symbol: 0
/// for a row of type `Containment` (one place of its container, which is
/// its symbol), its id otherwise ([`Steps::select_rows`] adds it, the type
/// bound).
fn row_columns() -> String {
    format!(
        "symbols.id AS symbol, symbol_instances.id AS id, \
         symbol_instances.object_id AS object_id, \
         symbol_instances.dfs_enter AS dfs_enter, \
         symbol_instances.dfs_exit AS dfs_exit, \
         symbol_instances.nesting_level AS nesting_level, \
         {} AS {}",
        fragments::has_body("symbol_instances"),
        fragments::BODY
    )
}

/// [`row_columns`] of a step's row `c`, with its thing.
const ROW_OF_C: &str = "c.symbol AS symbol, c.id AS id, c.object_id AS object_id, \
     c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, c.nesting_level AS nesting_level, \
     c.body AS body, c.thing AS thing";

/// One statement of a core as the compiled read sees it: what its rows are,
/// and the statements beyond it (away from the root).
#[derive(Debug, Clone)]
pub struct CoreNode {
    /// What the statement's rows are tagged with in the read's output (the
    /// engine's plan value of the statement; never 0, the overflow row's).
    pub tag: usize,
    /// The statement's rows: its filters, its own words, its hidden set.
    pub predicate: NodePredicate,
    /// Leave folded (macro-generated) symbols out: a statement that names
    /// nothing, in the core, without `unnest` (`DECISIONS.md` §4b).
    pub unfolded_only: bool,
    /// The statement was read whole by itself (its probe resolved): its
    /// rows are these ids, bound, and never walked to.  A container row
    /// among them stands for its whole thing: the read reads every place of
    /// it ([`Steps::own_candidates`]), and keeps those that witness a line.
    pub given: Option<Vec<SymbolInstanceId>>,
    /// The ids given are EVERY ROW OF ITS WORDS (unit P1): its own probe
    /// read `predicate` whole under the request's visibility, with no fold
    /// rule.  So the statement can be described to the read in a second way,
    /// by its words, and a leaf reached by a line is: the read takes its
    /// rows from what the line reaches when that is smaller than the ids
    /// ([`Steps::words_candidates`]).
    pub by_words: bool,
    /// The statement has no children at all (none in its braces, in the
    /// core or not): what it keeps is then decided by the line to its
    /// parent ([`Steps::kept_test`]).
    pub childless: bool,
    /// The statement says `symbol` (`DECISIONS.md` §4h): it stands for
    /// symbols, the union of their instances, so every row of it is a place
    /// of its symbol, thing 0, as a container's are ([`row_columns`]).
    pub by_symbol: bool,
    /// ITS SOURCE'S VALUE IS CUT: a label it reads, a layer it was read
    /// from (a `search` past its `limit`), a stage handed on, held a lower
    /// bound.  Its rows are true rows but not necessarily all of them; under
    /// `no` the absence of a row from them is unknown ([`Steps::antijoin`]).
    pub cut_source: bool,
    /// ITS ROWS ARE A VALUE (unit ST2): a label's statement read in place of
    /// a use of it under `no` (`askld::statement::members::graft`).  A label
    /// holds what its statement FOUND, so the statement and its subtree are
    /// read as at the top level, whatever number of `no` they lie under:
    /// what its lines could not ask is not found, and a reference that
    /// states no role is not counted ([`Under::value`]).  Where a read is
    /// placed never changes an answer (`DECISIONS.md` §4e).
    pub value: bool,
    /// The lines to the statements beyond it.
    pub beyond: Vec<CoreLine>,
}

/// A line of a core, from the statement nearer the root to the one beyond
/// it.
#[derive(Debug, Clone)]
pub struct CoreLine {
    /// The line's edge: the child's relationship (`Statement::edge_expr`).
    pub edge: Edge,
    /// The statement beyond is the CHILD of the one nearer (its braces hold
    /// it); otherwise it is its parent.
    pub beyond_is_child: bool,
    pub node: CoreNode,
    /// The statement beyond is TESTED per row of the nearer one, not walked
    /// to (unit A4f, "a `some` leaf is tested, not walked"), under these
    /// bounds.  The engine sets it by its rule
    /// (`askld::statement::compiled`); the read honours it only on a line
    /// from a statement whose ids are given to a CHILD with no statement
    /// beyond it, and walks the line otherwise.
    pub tested: Option<LeafTest>,
    /// The statement beyond is written with `no` (`DECISIONS.md` §4j): the
    /// line is the ANTIJOIN, a test of the nearer statement's rows that
    /// keeps a row only when no line runs from it to a survivor of the
    /// statement beyond ([`Steps::antijoin`]).  It is always a line to a
    /// CHILD, and the statement beyond and its subtree have no rows in the
    /// answer: the read keeps none of them and returns none.
    pub negated: bool,
    /// THE LINE IS DECIDED ON THE PAIR (unit PA2; `DECISIONS.md` "The pair
    /// test"): `calls and writes`, `refs and not calls` are true of one
    /// thing of the parent and one target symbol over all the lines between
    /// them.  `edge` is then the rows the pairs are made of
    /// (`EdgeNf::reads`), and every walk along the line groups them by pair
    /// and keeps the pairs this expression is known true of (may be true
    /// of, under an odd number of `no`): [`Steps::judged`].  `None` for a
    /// row test, read as it always was.
    pub pair: Option<crate::edge::EdgeNf>,
}

/// The bounds of a line tested per row (unit A4f; `7-ir.md` §4 rule 3): the
/// test reads at most `total` rows per arm of the line (containment, the
/// references), the extent budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeafTest {
    /// FIRST ROUND: rows each arm reads of ONE row of the nearer statement,
    /// in index order, before that row is undecided:
    /// `⌊total / its rows⌋` (`askld::plan::Budgets::per_row_prefix`).
    pub per_row: u64,
    /// The budget of the whole test, per arm.  SECOND ROUND: what the rows
    /// the first round decided did not read of it is given to the undecided
    /// rows, counted and, when they fit, walked together; a row still
    /// undecided after it is dropped and the core is cut ("at least N",
    /// decision 12).
    pub total: u64,
}

/// The budgets a compiled read's walks are bounded by (`plan::Budgets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkBudgets {
    /// References read by a walk from a target.
    pub target_walk: u64,
    /// Rows read by an extent walk.
    pub extent_walk: u64,
    /// Rows read of the root's own rows when it is not given: the extent
    /// budget, or, for a root that reads the source `all`, the smaller
    /// budget of a core nothing else starts (the engine's choice, unit C4).
    pub root_rows: u64,
}

/// The compiled read of a core: from its root, every statement of it.
#[derive(Debug, Clone)]
pub struct CoreRead {
    pub root: CoreNode,
    pub budgets: WalkBudgets,
}

/// What the read kept of one statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreKept {
    pub tag: usize,
    /// The statement's rows that lie on a full match: canonical.
    pub ids: Set<SymbolInstanceId, Whole>,
    /// A walk or a drive ran past its budget, or the statement's rows ran
    /// past the read cap (more than `cap` symbols) or the kept-rows budget, or its
    /// neighbour toward the root was cut (its rows were read from part of
    /// that neighbour's): the ids are true rows but not necessarily all of
    /// them.
    pub cut: bool,
    /// NOT EVERY INSTANCE READ (unit U2b): not cut, but its rows ran past the
    /// kept-rows budget with every symbol found (at most `cap`, counted
    /// over all its survivors): every symbol is here, some with only some
    /// of their rows.  What is read out from it is cut.
    pub not_every_instance_read: bool,
}

/// WHAT SURVIVES BELOW A STATEMENT WALKED TO FROM ITS CHILD (unit N2): its
/// candidates.  The read reached it from the candidates of `from`, a
/// statement in its braces, and from nothing else: they are its rows that
/// relate along that line to `from`'s candidates, and its parent (beyond it,
/// read later) had no part in them.  Kept to the read cap as a statement's
/// rows are (the rows of at most `cap + 1` symbols, unit U2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreBelow {
    pub tag: usize,
    /// The child it was walked to from.
    pub from: usize,
    pub ids: Set<SymbolInstanceId, Whole>,
    /// Past the read cap, or a walk of the read ran past its budget: true
    /// rows, not necessarily all of them.
    pub cut: bool,
}

/// WHICH BOUNDED STEP OF A COMPILED READ a count of rows walked is of (unit
/// E8): each is one arm of a walk as the engine plans it
/// (`askld::plan::Walk`), counted in the rows its budget counts and the
/// bounded count of that walk counts (`read/count.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WalkedArm {
    /// The root's own rows, when they are not given: instances, to
    /// [`WalkBudgets::root_rows`].
    Own,
    /// An extent walk along the references (from the statement's parent):
    /// the references inside the seed's extents, to the extent budget
    /// ([`CountedWalk::ReferencesIn`]).
    Referred,
    /// A walk from a target (from the statement's child): the references to
    /// the seed's symbols (the fenced points, not the declarations around
    /// them), to the target budget ([`CountedWalk::ReferencesTo`]).
    Referring,
    /// A walk along containment either way: the pairs, to the extent budget
    /// ([`CountedWalk::HeldBy`], [`CountedWalk::Holding`]).
    Contained,
    /// The DRIVE from a walk into the tables (unit U2, [`Steps::driven`]):
    /// the statement's rows the walk's keys name, every row of a symbol a
    /// reference names or a parent holds, every place of a container, and
    /// (unit U3) every instance of the child's symbols a walk up along
    /// containment starts from, to the extent budget.  One symbol may bring many rows, so the drive is bounded by
    /// its own budget and counted as walked: past it, the read is cut (a cut
    /// there only drops rows, as a cut walk does).
    Driven,
}

impl WalkedArm {
    fn code(self) -> i64 {
        match self {
            WalkedArm::Own => 0,
            WalkedArm::Referred => 1,
            WalkedArm::Referring => 2,
            WalkedArm::Contained => 3,
            WalkedArm::Driven => 4,
        }
    }

    fn of_code(code: i64) -> Self {
        match code {
            0 => WalkedArm::Own,
            1 => WalkedArm::Referred,
            2 => WalkedArm::Referring,
            3 => WalkedArm::Contained,
            _ => WalkedArm::Driven,
        }
    }

    /// The budget the step is bounded by in a read under `budgets`.
    fn budget(self, budgets: &WalkBudgets) -> u64 {
        match self {
            WalkedArm::Own => budgets.root_rows,
            WalkedArm::Referring => budgets.target_walk,
            WalkedArm::Referred | WalkedArm::Contained | WalkedArm::Driven => budgets.extent_walk,
        }
    }
}

/// HOW MANY ROWS ONE BOUNDED STEP OF A COMPILED READ WALKED (unit E8): the
/// root's own rows, or one arm of the walk to statement `tag` from the
/// candidates of `from` (for the root's own rows, `from` is `tag`).  `rows`
/// is the step's `count(*)`: exact up to `budget`, and `budget + 1` (its
/// `LIMIT`) when it stopped there.  Steps the read does not bound by a
/// budget of its own (a leaf tested per row and its stream, unit A4f; a
/// statement given by id) report nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreWalked {
    pub tag: usize,
    pub from: usize,
    pub arm: WalkedArm,
    pub rows: u64,
    pub budget: u64,
}

impl CoreWalked {
    /// The step stopped at its budget: it read `budget + 1` rows and there
    /// may be more.
    pub fn stopped(&self) -> bool {
        self.rows > self.budget
    }
}

/// WHAT THE GROUPED READ OF A LINE DECIDED (unit PA2, [`Steps::judged`]):
/// of the pairs its walk to statement `tag` read, how many the expression is
/// true, unknown and false of, over every grouped read of the lines to it.
/// What `explain` says of a line decided on the pair.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CorePairs {
    pub tag: usize,
    pub yes: u64,
    pub unknown: u64,
    pub no: u64,
    /// A two-table line (unit TT1): which table drove it ([`PairDrove`]);
    /// `None` for a line of the reference table alone.
    pub drove: Option<PairDrove>,
}

/// What a compiled read returned: each statement's kept rows, the root
/// first, then outward in the order of the tree (pre-order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreRows {
    pub kept: Vec<CoreKept>,
    /// How many rows each bounded step walked (unit E8), by statement, then
    /// arm.
    pub walked: Vec<CoreWalked>,
    /// The candidates of each statement walked to from its child
    /// ([`CoreBelow`]), in the order the read walked to them.
    pub below: Vec<CoreBelow>,
    /// The facts of an empty core (unit A5c): `Some` exactly when the root
    /// kept no row.
    pub facts: Option<CoreFacts>,
    /// How many fact rows the read returned: none when the root kept a row.
    pub fact_rows: usize,
    /// What each antijoin of the read found of its parent's rows
    /// ([`CoreUndecided`]).
    pub undecided: Vec<CoreUndecided>,
    /// What each grouped read decided ([`CorePairs`]), by the statement
    /// walked to.
    pub pairs: Vec<CorePairs>,
}

/// WHAT A MEMBERSHIP TEST FOUND (unit ST2, [`Index::core_members`]): the
/// root's rows that lie on a full match of the core, and their symbols.
/// `cut`: a step of the read stopped at its budget, a source it was bound
/// by was cut, or an antijoin left a row undecided: a row of the root's
/// candidates that is not here may still be one, so the caller holds every
/// row it asked about and did not get back as UNDECIDED.  Not cut, a row
/// asked about and not here is NOT FOUND: the statement would not have
/// found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreMembers {
    pub ids: Vec<SymbolInstanceId>,
    pub symbols: Vec<SymbolId>,
    pub cut: bool,
}

/// The tags of a membership test's rows ([`CoreRead::render_members`]): a
/// survivor's id, and a survivor's symbol.  Positive and small, below
/// every [`BELOW_TAG`], [`UNDECIDED_TAG`] and [`WALKED_TAG`] row; the marks
/// tag 0.
const MEMBER_ROW: i64 = 1;
const MEMBER_SYMBOL: i64 = 2;

impl CoreMembers {
    fn of(read: &CoreRead, rows: &[(i64, i64)]) -> Self {
        fn any_cut_source(node: &CoreNode, root: bool) -> bool {
            // A source bound into the read that is a lower bound: its
            // missing rows may hold a match.  Beyond a `no` line its own
            // antijoin leaves the rows it cannot decide undecided, counted.
            (!root && node.cut_source)
                || node
                    .beyond
                    .iter()
                    .any(|l| !l.negated && any_cut_source(&l.node, false))
        }
        let mut cut = any_cut_source(&read.root, true);
        let mut ids = Vec::new();
        let mut symbols = Vec::new();
        for &(tag, value) in rows {
            if tag >= WALKED_TAG {
                let code = tag - WALKED_TAG;
                let arm = WalkedArm::of_code(code % ARMS);
                cut |= u64::try_from(value).unwrap_or(0) > arm.budget(&read.budgets);
            } else if tag >= UNDECIDED_TAG {
                cut |= Tested::of_tag(tag - UNDECIDED_TAG)
                    .is_some_and(|(_, _, why)| why == Tested::Budget)
                    && value > 0;
            } else if tag == 0 {
                cut = true;
            } else if tag == MEMBER_ROW {
                ids.push(value);
            } else if tag == MEMBER_SYMBOL {
                symbols.push(SymbolId(value));
            }
        }
        CoreMembers {
            ids: canonical_ids(SymbolInstanceId::all(ids)),
            symbols: canonical_ids(symbols),
            cut,
        }
    }
}

/// WHAT AN ANTIJOIN FOUND OF ITS PARENT'S ROWS (`no`, roadmap units NO2 and
/// NO3; [`Steps::antijoin`]): one count of the rows of the parent `tag` that
/// the `no` line to the statement `child` tested, by what it found
/// ([`Tested`]), in SYMBOLS.  The one mechanism of what `no` did not test:
/// the notices of unit NO3 are read from these counts, and NO2's undecided
/// rows are two of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreUndecided {
    pub tag: usize,
    /// The `no` statement's tag.
    pub child: usize,
    pub why: Tested,
    /// How many symbols of the parent the count holds.
    pub rows: u64,
}

impl CoreUndecided {
    /// The count of rows dropped only by a reference that states no role
    /// (NO2's name for it).
    pub fn unstated(&self) -> bool {
        self.why == Tested::Unstated
    }
}

/// What an antijoin's count holds ([`CoreUndecided`]).  The parent's rows
/// ASKED are those that start a line (have a body) and pass its other lines;
/// each asked row is kept or left out, and a symbol left out is counted by
/// why when no known line left it out:
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tested {
    /// Undecided: a step of the child's subtree ran past its budget (the
    /// read is cut).  Left out, never kept.
    Budget,
    /// Left out only by a reference that states no role, on a line whose
    /// word asks roles (`DECISIONS.md` §4j choice 4).
    Unstated,
    /// Left out without a line to a survivor of the child whose symbol has
    /// a body: every survivor it relates to is only declared, so the
    /// child's braces could not be asked of it ("Unknown inside `no` is
    /// never a yes").  Counted only where the child has braces.
    Unknown,
    /// The symbols asked.
    Asked,
    /// The symbols the line kept.
    Kept,
}

impl Tested {
    const ALL: [Tested; 5] = [
        Tested::Budget,
        Tested::Unstated,
        Tested::Unknown,
        Tested::Asked,
        Tested::Kept,
    ];

    fn code(self) -> i64 {
        Self::ALL.iter().position(|t| *t == self).expect("listed") as i64
    }

    /// The row tag of the count of `why` of the antijoin from `parent` to
    /// `child`: `UNDECIDED_TAG + 8 · (4096 · parent + child) + code`.
    fn tag(self, parent: usize, child: usize) -> i64 {
        UNDECIDED_TAG + 8 * (4096 * parent as i64 + child as i64) + self.code()
    }

    /// The count a row tag (less [`UNDECIDED_TAG`]) is of.
    fn of_tag(code: i64) -> Option<(usize, usize, Tested)> {
        let why = *Self::ALL.get((code % 8) as usize)?;
        let pair = code / 8;
        Some(((pair / 4096) as usize, (pair % 4096) as usize, why))
    }
}

/// ONE FACT OF AN EMPTY CORE (unit A5c): what the read returns, besides the
/// statements' rows, when its root kept no row, about one statement by its
/// tag; a line by its position among the statement's lines beyond it
/// (`CoreNode::beyond`).  Each is a row `(-tag, code)`, the statement's tag
/// negated and a positive code ([`CoreFact::row`]), returned when the fact
/// holds: a statement's rows have its positive tag (and an instance id of
/// either sign: an ephemeral instance's is negative), the marks tag 0 or a
/// negated tag with id 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoreFact {
    /// The statement's CANDIDATES are not empty: the rows the read reached
    /// it with (walked to from the candidates of its neighbour toward the
    /// root, or its own rows at the root and when given).
    Reaches(usize),
    /// Its SURVIVORS are not empty: some candidate passes the test of every
    /// line beyond it (relates to a survivor beyond each).
    Holds(usize),
    /// Some candidate passes the test of this line ALONE.
    Alone(usize, usize),
    /// Some candidate passes the tests of every line beyond it but this one.
    Others(usize, usize),
}

impl CoreFact {
    /// The fact's row: its statement's tag negated and a positive code.
    pub fn row(self) -> (i64, i64) {
        let tag = |t: usize| -(t as i64);
        let line = |l: usize| l as i64;
        match self {
            CoreFact::Reaches(t) => (tag(t), 1),
            CoreFact::Holds(t) => (tag(t), 2),
            CoreFact::Alone(t, l) => (tag(t), 3 + 2 * line(l)),
            CoreFact::Others(t, l) => (tag(t), 4 + 2 * line(l)),
        }
    }

    /// The fact a row `(tag, code)` is, if it is one.
    fn of_row(tag: i64, code: i64) -> Option<Self> {
        if tag >= 0 || code <= 0 {
            return None;
        }
        let t = tag.unsigned_abs() as usize;
        Some(match code {
            1 => CoreFact::Reaches(t),
            2 => CoreFact::Holds(t),
            n if n % 2 == 1 => CoreFact::Alone(t, ((n - 3) / 2) as usize),
            n => CoreFact::Others(t, ((n - 4) / 2) as usize),
        })
    }
}

/// THE FACTS OF AN EMPTY CORE (unit A5c), as the engine's rule reads them.
/// Each answer is `None` where the read did not ask (a leaf has no lines;
/// a fact the read does not ask is derived from one it does, below) and
/// otherwise whether the fact holds.  Asked only when the root kept no row,
/// so the root's survivors are known empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreFacts {
    root: usize,
    /// How many lines beyond each statement, by tag.
    lines: HashMap<usize, usize>,
    /// The statements with a `no` child: every fact of their lines is asked
    /// ([`Steps::ask_facts`]).
    negated: HashSet<usize>,
    held: HashSet<CoreFact>,
}

impl CoreFacts {
    fn asked(&self, tag: usize) -> Option<usize> {
        self.lines.get(&tag).copied().filter(|&n| n > 0)
    }

    /// [`CoreFact::Reaches`] of a statement with a line beyond it.
    pub fn reaches(&self, tag: usize) -> Option<bool> {
        self.asked(tag)?;
        Some(self.held.contains(&CoreFact::Reaches(tag)))
    }

    /// [`CoreFact::Holds`] of a statement with a line beyond it (the root's
    /// is false: it kept no row).
    pub fn holds(&self, tag: usize) -> Option<bool> {
        self.asked(tag)?;
        Some(tag != self.root && self.held.contains(&CoreFact::Holds(tag)))
    }

    /// [`CoreFact::Alone`] of line `line` of `tag`: of its only line, its
    /// survivors' fact.
    pub fn alone(&self, tag: usize, line: usize) -> Option<bool> {
        let n = self.asked(tag)?;
        if line >= n {
            return None;
        }
        if n == 1 && !self.negated.contains(&tag) {
            return self.holds(tag);
        }
        Some(self.held.contains(&CoreFact::Alone(tag, line)))
    }

    /// [`CoreFact::Others`] of line `line` of `tag`: of its only line, its
    /// candidates' fact; of one of two, the other's "alone".
    pub fn others(&self, tag: usize, line: usize) -> Option<bool> {
        let n = self.asked(tag)?;
        match n {
            _ if line >= n => None,
            _ if self.negated.contains(&tag) => {
                Some(self.held.contains(&CoreFact::Others(tag, line)))
            }
            1 => self.reaches(tag),
            2 => self.alone(tag, 1 - line),
            _ => Some(self.held.contains(&CoreFact::Others(tag, line))),
        }
    }
}

/// How a walked line keeps its pairs (`DECISIONS.md` §4h): A LINE STARTS
/// FROM A PARENT THING; A CONTAINMENT ROW REACHES THE HELD INSTANCE, A
/// REFERENCE ROW THE NAMED SYMBOL.  A parent is keyed by its thing
/// (`(symbol, thing)`): the conditions in its braces hold of one thing, a
/// container is one thing in all its places, and so is a statement that
/// says `symbol`.  A child is keyed as its relation reaches it
/// ([`ChildKey`]): by its SYMBOL along a reference, by its THING along
/// containment (the held instance itself, or, where the child is a
/// container or says `symbol`, its symbol: thing 0).  The direction of the
/// walk says which side of a pair is near.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PairKind {
    /// A walk from the parent, `(near_symbol, near_thing, symbol[, thing])`:
    /// the near thing holds the far thing, or refers to the far SYMBOL (an
    /// extent walk along the references, or along containment).
    Down(ChildKey),
    /// A walk from the child, `(near_symbol[, near_thing], symbol, thing)`:
    /// the far thing holds the near thing, or refers to the near SYMBOL (a
    /// walk from a target, or along containment up from the child's rows).
    Up(ChildKey),
}

/// How the child of a line is keyed: by what the line's relation reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildKey {
    /// A reference names a symbol: every instance of it.
    Symbol,
    /// Containment holds an instance: the child's thing (`(symbol, thing)`).
    Thing,
}

impl ChildKey {
    /// The child's key columns of a walk's row `w`: `near` when the child is
    /// the walk's near side.
    fn of_walk(self, near: bool) -> &'static str {
        match (self, near) {
            (ChildKey::Symbol, true) => "w.near_symbol",
            (ChildKey::Symbol, false) => "w.symbol",
            (ChildKey::Thing, true) => "(w.near_symbol, w.near_thing)",
            (ChildKey::Thing, false) => "(w.symbol, w.thing)",
        }
    }

    /// The key columns of a step's row `c`.
    fn of_row(self) -> &'static str {
        match self {
            ChildKey::Symbol => "c.symbol",
            ChildKey::Thing => "(c.symbol, c.thing)",
        }
    }

    /// The key columns of a step, as its column names.
    fn columns(self) -> &'static str {
        match self {
            ChildKey::Symbol => "symbol",
            ChildKey::Thing => "symbol, thing",
        }
    }

    /// The same, as a kept-pairs step of a walk names its near side.
    fn near_columns(self) -> &'static str {
        match self {
            ChildKey::Symbol => "near_symbol",
            ChildKey::Thing => "near_symbol, near_thing",
        }
    }
}

/// Every test below is of a step's rows against another step of the same
/// read, and is spelled as a hashed lookup ([`relation::hashed_in`], unit
/// Q3): the planner has no join to pick a method for.
impl PairKind {
    /// The kind of a walk along `has` (containment) or a reference, from
    /// the parent (`down`) or from the child.
    fn of(has: bool, down: bool) -> Self {
        let key = if has {
            ChildKey::Thing
        } else {
            ChildKey::Symbol
        };
        if down {
            PairKind::Down(key)
        } else {
            PairKind::Up(key)
        }
    }

    /// The child's key columns of a walk's row `w`.
    fn child_of_walk(self) -> &'static str {
        match self {
            PairKind::Down(key) => key.of_walk(false),
            PairKind::Up(key) => key.of_walk(true),
        }
    }

    /// The pairs of `walk` whose far side is a row of `survivors`.
    fn kept(self, walk: &RelationName, survivors: &RelationName) -> String {
        match self {
            PairKind::Down(ChildKey::Symbol) => format!(
                "SELECT DISTINCT w.near_symbol AS near_symbol, w.near_thing AS near_thing, \
                 w.symbol AS symbol FROM {walk} w WHERE {}",
                survivors.hashed("w.symbol", "symbol")
            ),
            PairKind::Down(ChildKey::Thing) => format!(
                "SELECT DISTINCT w.near_symbol AS near_symbol, w.near_thing AS near_thing, \
                 w.symbol AS symbol, w.thing AS thing FROM {walk} w WHERE {}",
                survivors.hashed("(w.symbol, w.thing)", "symbol, thing")
            ),
            PairKind::Up(ChildKey::Symbol) => format!(
                "SELECT DISTINCT w.near_symbol AS near_symbol, w.symbol AS symbol, \
                 w.thing AS thing FROM {walk} w WHERE {}",
                survivors.hashed("(w.symbol, w.thing)", "symbol, thing")
            ),
            PairKind::Up(ChildKey::Thing) => format!(
                "SELECT DISTINCT w.near_symbol AS near_symbol, w.near_thing AS near_thing, \
                 w.symbol AS symbol, w.thing AS thing FROM {walk} w WHERE {}",
                survivors.hashed("(w.symbol, w.thing)", "symbol, thing")
            ),
        }
    }

    /// Inward: the near row `c` has a kept pair.
    fn near_has_pair(self, kept: &RelationName) -> String {
        match self {
            PairKind::Down(_) => kept.hashed("(c.symbol, c.thing)", "near_symbol, near_thing"),
            PairKind::Up(key) => kept.hashed(key.of_row(), key.near_columns()),
        }
    }

    /// Back out: the far row `c` has a kept pair whose near side is a row of
    /// `out` (the rows kept of the neighbour toward the root).  Two tests,
    /// both hashed: the kept pairs against `out`, then `c` against those
    /// pairs (the first is what flipped, `15-plan-flips-diagnosis.md` F2).
    fn far_pairs_with(self, kept: &RelationName, out: &RelationName) -> String {
        match self {
            PairKind::Down(key) => relation::hashed_in(
                key.of_row(),
                &format!(
                    "SELECT {} FROM {kept} w WHERE {}",
                    match key {
                        ChildKey::Symbol => "w.symbol",
                        ChildKey::Thing => "w.symbol, w.thing",
                    },
                    out.hashed("(w.near_symbol, w.near_thing)", "symbol, thing")
                ),
            ),
            PairKind::Up(key) => relation::hashed_in(
                "(c.symbol, c.thing)",
                &format!(
                    "SELECT w.symbol, w.thing FROM {kept} w WHERE {}",
                    out.hashed(key.of_walk(true), key.columns())
                ),
            ),
        }
    }
}

/// One walk of a walked line: its kind of pairs, its pairs kept inward,
/// the walk itself (its rows name the near and the far row of each pair:
/// what a statement keeps reads them, unit W1), and whether it walked
/// containment (else the references).
struct WalkRead {
    kind: PairKind,
    kept: RelationName,
    walk: RelationName,
    has: bool,
}

/// How a line was read inward, for the pass back out.
enum LineRead {
    /// Walked: its walks, one per kind of relation the edge accepts.
    Walked(Vec<WalkRead>),
    /// The statement beyond was read whole: a test.  When it is the child,
    /// the steps of the test that hold the near statement's rows that
    /// relate to it, by `id` ([`relates`]).
    Given(Vec<RelationName>),
    /// The statement beyond (a leaf) was tested per row of the nearer one
    /// (unit A4f): it has no step of its own inward; back out its rows are
    /// streamed from the rows kept of the nearer one, to the read cap.  With
    /// the rows of the nearer one that a hit decided (`id`): the rows that
    /// witness the line.
    Tested(CoreNode, RelationName),
}

/// A statement as the inward pass left it: its survivors, and its lines.
struct Inward {
    tag: usize,
    /// The statement says `symbol` ([`CoreNode::by_symbol`]).
    by_symbol: bool,
    survivors: RelationName,
    /// Its rows as given ([`CoreNode::given`]), before the read expanded
    /// their containers: what it keeps when nothing narrows it.
    given: Option<RelationName>,
    childless: bool,
    lines: Vec<(Edge, bool, LineRead, Inward)>,
    /// Under an odd number of `no`, the survivors KNOWN to pass: those whose
    /// symbol has a body (the others count as present only because no line
    /// could ask them).  `None` where every survivor is known.
    known: Option<RelationName>,
}

/// A count an antijoin asks of its parent's rows ([`CoreUndecided`]): its
/// row tag, the rows `c` it is over and the condition on them, and whether
/// it counts symbols LEFT OUT (none of whose rows survives the parent's
/// lines).
struct AntijoinCount {
    tag: i64,
    rows: RelationName,
    condition: String,
    left_out: bool,
}

/// The line from a statement to its neighbour toward the root, as the pass
/// back out reads what the statement keeps ([`Steps::kept_test`]): its
/// edge, whether the neighbour is the statement's PARENT, the rows kept of
/// the neighbour, how the line was read, and, read as a test of the
/// statement's rows against the neighbour (its child), the steps that hold
/// the rows that relate.
struct Toward<'a> {
    edge: Edge,
    near_is_parent: bool,
    out: &'a RelationName,
    read: &'a LineRead,
    rows: &'a [RelationName],
}

/// The compiled test "relates to `seed` along `edge`" of the rows of
/// `candidates`, as relations and a condition on `c`: the per-row tests
/// (`references_in::lateral_test`), the arm "encloses a reference to one of
/// the seed's symbols" read from the smaller side, and containment between
/// a parent thing and a child thing (`DECISIONS.md` §4h).  `parent_side`:
/// the seed is the candidates' parent.  Keyed as the line's pairs are
/// ([`PairKind`]): a parent is decided per THING (a place that relates keeps
/// every place of its thing); a child per SYMBOL along a reference, per
/// THING along containment.
///
/// Containment, the seed the child: the parent's rows around some instance
/// of the seed's things ([`containment::instances_of_things`]: the seed's
/// rows are the ones the child kept, which need not be every place of its
/// thing; `seed_by_symbol`, the child says `symbol`).  The seed the parent:
/// the children's things of which some row lies in the seed's extents
/// ([`containment::held_by_test`]; the candidates are whole things, so
/// "some instance of the symbol" where the child says `symbol`).  Both read
/// whole, as every test here: a test is never cut.
///
/// Returned with the relations and the condition: when the candidates are
/// a parent's rows, the steps that hold the rows of theirs that relate, by
/// `id`: the rows that witness the line (unit W1, [`Steps::kept_test`]).
///
/// The line selects the parent (unit BE): a parent's row, or the seed's
/// extent where the seed is the parent, relates only with a body (the
/// column `body` of both, [`row_columns`]).
fn relates(
    seed: &RelationName,
    seed_by_symbol: bool,
    parent_side: bool,
    edge: Edge,
    prefix: &str,
    candidates: &RelationName,
    vis: &EphVisibility,
) -> (Vec<Relation>, String, Vec<RelationName>) {
    let mut relations = Vec::new();
    let mut tests: Vec<String> = Vec::new();
    let mut rows: Vec<RelationName> = Vec::new();
    // Where the seed is a parent that says `symbol`, its rows say of their
    // symbol whether they start the line ([`Steps::asked_as_symbols`]).
    let body = if seed_by_symbol && parent_side {
        relation::hashed_in(
            "x.id",
            &format!("SELECT id FROM {seed} WHERE {}", fragments::BODY),
        )
    } else {
        fragments::has_body("x")
    };
    let extents = Relation::new(
        format!("{prefix}_extents"),
        EphSqlFragment::<diesel::sql_types::BigInt>::builder()
            .sql(format!(
                "SELECT x.symbol AS symbol, x.object_id AS object_id, \
                        x.dfs_enter AS dfs_enter, x.dfs_exit AS dfs_exit, \
                        x.nesting_level AS nesting_level, {body} AS {} \
                 FROM index.symbol_instances x WHERE ",
                fragments::BODY
            ))
            .eph_visibility("x.layer", vis)
            .sql(" AND ")
            .in_set("x.id", &InstanceSet::Of(seed.clone()))
            .build(),
    );
    let extents_name = extents.name().clone();
    relations.push(extents);
    if edge.has() {
        if parent_side {
            let held = Relation::new(
                format!("{prefix}_has"),
                containment::held_by_test(candidates, &extents_name),
            );
            tests.push(held.name().hashed("(c.symbol, c.thing)", "symbol, thing"));
            relations.push(held);
        } else {
            let instances = Relation::new(
                format!("{prefix}_instances"),
                containment::instances_of_things(seed, seed_by_symbol, vis),
            );
            let held = Relation::new(
                format!("{prefix}_has"),
                containment::held_test(candidates, instances.name()),
            );
            tests.push(held.name().hashed("(c.symbol, c.thing)", "symbol, thing"));
            rows.push(held.name().clone());
            relations.push(instances);
            relations.push(held);
        }
    }
    match (edge.refs(), parent_side) {
        (Some(test), true) => {
            let referred = Relation::new(
                format!("{prefix}_refs"),
                references_in::lateral_test(candidates, &extents_name, test, vis),
            );
            tests.push(referred.name().hashed("c.symbol", "symbol"));
            relations.push(referred);
        }
        (Some(test), false) => {
            let steps =
                references_to::smaller_side_test(prefix, candidates, &extents_name, test, vis);
            let refers = steps.last().expect("a test step").name().clone();
            tests.push(refers.hashed("(c.symbol, c.thing)", "symbol, thing"));
            rows.push(refers);
            relations.extend(steps);
        }
        (None, _) => {}
    }
    (relations, format!("({})", tests.join(" OR ")), rows)
}

/// Which form a leaf whole by its words is read in
/// ([`Steps::words_candidates`]): [`Self::DECIDED`] in the engine, a form
/// forced in the tests (unit P1, as unit UE2's `EdgeSide`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GivenSide {
    /// The bounded count of the line's walks decides.
    Decided,
    /// By its ids, as before unit P1 ([`Steps::own_candidates`]).
    #[cfg(test)]
    Ids,
    /// By its words, from the line, whatever the counts (its walks bounded
    /// by the extent budget, as any walk).
    #[cfg(test)]
    Words,
}

/// A walk a line decided on the pair was judged from ([`Steps::judged`]).
struct JudgedWalk {
    tag: usize,
    from: JudgedFrom,
}

/// What a judged walk was judged from.
#[derive(Clone)]
enum JudgedFrom {
    /// One walk of the reference table ([`Steps::judged`]).
    One {
        walk: RelationName,
        counted: RelationName,
        budget: i64,
        down: bool,
    },
    /// The two walks of a two-table line from the parent
    /// ([`Steps::judged_two`]), and which of them this is (`held_side`).
    Two {
        referred: RelationName,
        held: RelationName,
        counted: Vec<(RelationName, i64)>,
        held_side: bool,
    },
}

/// WHICH TABLE DROVE A TWO-TABLE LINE (unit TT1, [`CorePairs::drove`]): the
/// parent's rows (both tables read from them, every line of each pair), or,
/// where the parent was found from the child, the table of the line's
/// driver (`EdgeNf::driver`): containment, the references, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairDrove {
    Parent = 1,
    Containment = 2,
    References = 3,
    Both = 4,
    /// Both ends in hand: the lines to the child's symbols, read by target
    /// from the parent's places (`Steps::lines_between`).
    Child = 5,
}

impl PairDrove {
    fn of_code(code: i64) -> Option<PairDrove> {
        [
            PairDrove::Parent,
            PairDrove::Containment,
            PairDrove::References,
            PairDrove::Both,
            PairDrove::Child,
        ]
        .into_iter()
        .find(|d| *d as i64 == code)
    }

    /// The table a driver edge reads.
    fn of_driver(edge: Edge) -> PairDrove {
        match (edge.has(), edge.refs().is_some()) {
            (true, true) => PairDrove::Both,
            (true, false) => PairDrove::Containment,
            _ => PairDrove::References,
        }
    }
}

/// Steps in the making, with a counter for their names.
struct Steps<'a> {
    vis: &'a EphVisibility,
    /// How a leaf whole by its words is read (unit P1).
    side: GivenSide,
    budgets: WalkBudgets,
    /// What a statement's rows are kept to (unit U2): the rows of at most
    /// `cap + 1` symbols, within the kept-rows budget (10 × the cap).
    cap: SymbolCap,
    relations: Vec<Relation>,
    next: usize,
    /// Rows the outer query returns besides the statements' rows, each
    /// `(tag, condition)`: tag 0 cuts every statement (a tested row left
    /// undecided), a negative tag `-t` the statement tagged `t` (and what
    /// is read out from it): past the read cap in symbols or past the row
    /// budget ([`Steps::kept_to_cap`]), or a tested leaf whose stream ran
    /// past its budget; `-(BELOW_TAG + t)` the rows below `t`
    /// ([`CoreBelow`]) past the cap.
    marks: Vec<(i64, String)>,
    /// Rows `(-tag, NOT_EVERY_INSTANCE_READ)` the outer query returns when the statement
    /// tagged `tag` (or `BELOW_TAG + t`) kept every symbol and ran past the
    /// kept-rows budget ([`Steps::kept_to_cap`], unit U2b): not every instance read.
    not_every_instance_read: Vec<(i64, String)>,
    /// What the read returns when the root kept no row (unit A5c), each
    /// `(fact, condition)`: see [`CoreFact`].
    facts: Vec<(CoreFact, String)>,
    /// The root's tag: its survivors are known empty when the facts are
    /// asked, so they are not asked.
    root: usize,
    /// The candidates of each statement walked to from its child, each
    /// `(tag, the child's tag, candidates)` ([`CoreBelow`]).
    below: Vec<(usize, usize, RelationName)>,
    /// The bounded steps whose rows the read counts (unit E8), each `(the
    /// statement walked to, the arm, the step)` ([`CoreWalked`]).
    walked: Vec<(usize, WalkedArm, RelationName)>,
    /// The rows the read returns of what an antijoin could not decide
    /// ([`CoreUndecided`]), each `(its row's tag, the count)`.
    undecided: Vec<(i64, String)>,
    /// The grouped reads of the lines decided on the pair (unit PA2), each
    /// `(the statement walked to, its verdicts)`: what each decided is
    /// counted ([`CorePairs`]).
    pairs: Vec<(usize, RelationName)>,
    /// Each judged walk, by its name, and what it judged: what an antijoin
    /// reads again by the expression's sure verdict.
    judged_from: HashMap<String, JudgedWalk>,
    /// Which table drove each two-table line (unit TT1), by the statement
    /// walked to ([`CorePairs::drove`]).
    drove: Vec<(usize, PairDrove)>,
}

/// Where a CUT SOURCE ([`CoreNode::cut_source`]) lies in the subtree of a
/// `no` child, counted in the `no` lines between: `(in its own part, beyond
/// a further `no` line)`.  Its own part is the child and what its lines
/// that are not `no` reach.
fn cut_sources(node: &CoreNode) -> (bool, bool) {
    fn any(node: &CoreNode) -> bool {
        node.cut_source || node.beyond.iter().any(|line| any(&line.node))
    }
    let mut own = node.cut_source;
    let mut deeper = false;
    for line in &node.beyond {
        if line.negated {
            deeper |= any(&line.node);
        } else {
            let (o, d) = cut_sources(&line.node);
            own |= o;
            deeper |= d;
        }
    }
    (own, deeper)
}

/// WHERE A STATEMENT STANDS TOWARD `no` (`DECISIONS.md` §4j, "Unknown
/// inside `no` is never a yes"): whether it lies in the subtree of a `no`
/// statement (itself included), and whether under an ODD number of them.
/// What a line selecting it could not ask of a row (the row has no body,
/// [`fragments::has_body_column`]) counts as present under an odd number
/// and as absent under an even one; and a reference that states no role,
/// on a line whose word asks roles, counts where a line that is there
/// keeps nothing of the parent ([`Under::widens`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Under {
    no: bool,
    odd: bool,
}

impl Under {
    /// Where the statement beyond a line from here stands.
    fn beyond(self, negated: bool) -> Under {
        Under {
            no: self.no || negated,
            odd: self.odd != negated,
        }
    }

    /// Where the statement of a VALUE stands ([`CoreNode::value`]): as at
    /// the top level, under the `no` lines it lies under (it is still part
    /// of a test, so nothing of it is kept or asked for facts).
    fn value(self) -> Under {
        Under {
            no: self.no,
            odd: false,
        }
    }

    /// Whether the line's word is widened to the references that state no
    /// role: a `no` line under an even number of `no`, a required line under
    /// an odd number (the reference evaluator's `line_edge`).
    fn widens(self, negated: bool) -> bool {
        self.odd != negated
    }
}

/// `edge` widened to the references that state no role, when its word asks
/// roles: whether such a reference is a call is unknown
/// (`DECISIONS.md` §4j choice 4).
fn unknown_counts(edge: Edge) -> Edge {
    let refs = edge.refs().map(|test| {
        if test.roles() == crate::roles::Roles::NONE {
            test
        } else {
            test.or(crate::edge::RefTest::UNSTATED)
        }
    });
    Edge::of(edge.has(), refs).expect("the line admits what it admitted")
}

/// The rows of [`CoreUndecided`] are tagged from this ([`Tested::tag`]),
/// the count as the id: above every [`BELOW_TAG`] row's tag and below every
/// [`WALKED_TAG`] row's.
const UNDECIDED_TAG: i64 = 1 << 36;

/// The id of a mark row that says a statement has not every instance read (unit U2b):
/// `(-tag, NOT_EVERY_INSTANCE_READ)`.  Negative, so never a fact's code (positive) nor the
/// cut mark's (0).
const NOT_EVERY_INSTANCE_READ: i64 = -1;

/// The rows of [`CoreBelow`] are tagged by their statement's tag plus this:
/// a statement's rows have its tag (a plan value, far smaller), the marks
/// and facts tag 0 or a negated tag.
const BELOW_TAG: i64 = 1 << 32;

/// The rows of [`CoreWalked`] are tagged `WALKED_TAG + ARMS · tag + arm`
/// ([`WalkedArm::code`]), the step's `count(*)` as the id: above every
/// statement's and every [`BELOW_TAG`] row's tag.
const WALKED_TAG: i64 = 1 << 40;

/// How many arm codes a statement's [`CoreWalked`] rows are spaced by.
const ARMS: i64 = 8;

/// The rows of [`CorePairs`] are tagged `PAIRS_TAG + 4 · tag + verdict`
/// (0 true, 1 unknown, 2 false), the count as the id: above every
/// [`WALKED_TAG`] row's tag; `+ 3`, which table drove a two-table line
/// ([`PairDrove`], its code as the id).
const PAIRS_TAG: i64 = 1 << 44;

/// `coalesce((<predicate>) AND NOT symbols.folded, false)` of `node`, over
/// the unaliased `symbols`, `symbol_instances`, `projects` and `objects`:
/// whether a row there is one of the statement's (its words, its hidden set,
/// its fold rule), never NULL.  What [`Steps::rows_of`] filters by, as a
/// column.
fn leaf_hit(node: &CoreNode, vis: &EphVisibility) -> relation::Spliced {
    let mut hit = relation::Spliced::new().sql("coalesce((");
    hit = match node.predicate.compose_current(vis) {
        Some(expr) => hit.part(expr),
        None => hit.sql("true"),
    };
    hit.sql(if node.unfolded_only {
        ") AND NOT symbols.folded, false)"
    } else {
        "), false)"
    })
}

impl Steps<'_> {
    fn name(&mut self, what: &str) -> String {
        self.next += 1;
        format!("core_{}_{what}", self.next)
    }

    fn push(&mut self, relation: Relation) -> RelationName {
        let out = relation.name().clone();
        self.relations.push(relation);
        out
    }

    /// UNDER `symbol` THE SYMBOL IS ASKED AS A WHOLE (`DECISIONS.md` §4j,
    /// unit BS): the candidates `rows` of `node` with their column `body`
    /// said of their SYMBOL when the statement says `symbol` (as they are
    /// otherwise: `rows`).  A row of a marked statement starts a line that
    /// selects it when its symbol has a body
    /// ([`EphSqlBuilder::symbol_has_body`]), whatever its own instance has,
    /// so every test of the column ([`fragments::has_body_column`]) asks
    /// the symbol.  Decided once per symbol, not per row (`init_module`:
    /// 9,714 rows of one symbol): a symbol of which some row read here has
    /// a body has one; the others are probed, each once.
    ///
    /// [`EphSqlBuilder::symbol_has_body`]: crate::db_diesel::mixins::EphSqlBuilder::symbol_has_body
    fn asked_as_symbols(&mut self, node: &CoreNode, rows: RelationName) -> RelationName {
        if !node.by_symbol {
            return rows;
        }
        let bodied = self.bodied(&rows);
        self.raw(
            "marked",
            format!(
                "SELECT c.symbol AS symbol, c.id AS id, c.object_id AS object_id, \
                 c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
                 c.nesting_level AS nesting_level, {} AS {}, c.thing AS thing FROM {rows} c",
                bodied.hashed("c.symbol", "symbol"),
                fragments::BODY
            ),
        )
    }

    /// THE SYMBOLS OF `rows` THAT HAVE A BODY in the layers the request sees
    /// (unit BS, [`EphSqlBuilder::symbol_has_body`]): a symbol of which some
    /// row read here has a body has one; the others are probed, each once.
    /// What [`Self::asked_as_symbols`] asks of a marked statement, and what
    /// makes a row without a body unknown under `no` ([`Steps::inward`]).
    ///
    /// [`EphSqlBuilder::symbol_has_body`]: crate::db_diesel::mixins::EphSqlBuilder::symbol_has_body
    fn bodied(&mut self, rows: &RelationName) -> RelationName {
        let name = self.name("bodied");
        self.push(Relation::new(
            name,
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(format!(
                    "SELECT d.symbol AS symbol FROM (SELECT c.symbol AS symbol, \
                     bool_or(c.{body}) AS {body} FROM {rows} c GROUP BY c.symbol) d \
                     WHERE d.{body} OR ",
                    body = fragments::BODY
                ))
                .symbol_has_body("d.symbol", self.vis)
                .build(),
        ))
    }

    /// A raw step over the read's own relations.
    fn raw(&mut self, what: &str, sql: String) -> RelationName {
        let name = self.name(what);
        self.push(Relation::new(
            name,
            EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                .sql(sql)
                .build(),
        ))
    }

    /// The `symbols ⋈ symbol_instances` rows of `node` that pass its
    /// predicate (and its fold rule), with the [`row_columns`].
    fn rows_of(&self, node: &CoreNode) -> CurrentIdQuery<'static> {
        let mut q = build_current_id_query(self.vis);
        if let Some(expr) = node.predicate.compose_current(self.vis) {
            q = q.filter(expr);
        }
        if node.unfolded_only {
            q = q.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "NOT symbols.folded",
            ));
        }
        q
    }

    /// [`row_columns`] of `q`'s rows, and their thing: one expression for
    /// every row a read takes from the tables: 0 for a container's row (the
    /// types `Containment` and `Sentinel`, bound: a container is one thing
    /// in its places and its own row, `DECISIONS.md` §4g) and for every row
    /// of a statement that says `symbol` (`by_symbol`), the row's id
    /// otherwise.
    fn select_rows(
        q: CurrentIdQuery<'static>,
        by_symbol: bool,
    ) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
        type Row = (
            diesel::sql_types::BigInt,
            diesel::sql_types::BigInt,
            diesel::sql_types::Integer,
            diesel::sql_types::BigInt,
            diesel::sql_types::BigInt,
            diesel::sql_types::Integer,
            diesel::sql_types::Bool,
            diesel::sql_types::BigInt,
        );
        if by_symbol {
            return Box::new(q.select(diesel::dsl::sql::<Row>(&format!(
                "{}, 0::bigint AS thing",
                row_columns()
            ))));
        }
        Box::new(
            q.select(
                diesel::dsl::sql::<Row>(&format!(
                    "{}, CASE WHEN symbol_instances.instance_type IN (",
                    row_columns()
                ))
                .bind::<diesel::sql_types::Integer, _>(InstanceType::Containment as i32)
                .sql(", ")
                .bind::<diesel::sql_types::Integer, _>(InstanceType::Sentinel as i32)
                .sql(") THEN 0 ELSE symbol_instances.id END AS thing"),
            ),
        )
    }

    /// The places of a thing 0 of `node` among `q`'s rows: every row of the
    /// symbol when the statement says `symbol`, the rows of type
    /// `Containment` (bound) of a container otherwise.
    fn places_of(node: &CoreNode, q: CurrentIdQuery<'static>) -> CurrentIdQuery<'static> {
        use crate::schema_diesel::symbol_instances;
        if node.by_symbol {
            q
        } else {
            q.filter(symbol_instances::instance_type.eq(InstanceType::Containment as i32))
        }
    }

    /// The rows of `q` (a statement's rows, [`Self::rows_of`]) of the
    /// SYMBOLS the walks `walks` name (their `symbol` column), DRIVEN FROM
    /// THE WALKS (unit Q3): each distinct symbol looked up in the tables by
    /// its key, in a `LATERAL` the planner cannot flatten (`OFFSET 0`, which
    /// keeps a sub-select out of the join tree), so it runs as a loop from
    /// the walks and nothing else.  Spelled as a test of `q`'s rows against
    /// the walk (`symbols.id IN (SELECT symbol FROM walk)`), the planner
    /// chose between driving from the walk and reading the statement's rows
    /// by an index on its words, at near-equal guessed costs:
    /// `file("…/bt-bmc.c") { has "cleanup_module" or "init_module" }` read
    /// 20,304 symbols by the trigram index (47 ms) after most starts, where
    /// the walk's 80 rows take 0.3 ms (`15-plan-flips-diagnosis.md`, f6).
    /// The symbols are distinct, so each row comes once, as it did from the
    /// test.  A line walked from the parent with both arms (containment and
    /// the references) drives once, from the union of the two walks'
    /// symbols: both reach the child by its symbol (unit U3).
    ///
    /// THE DRIVE IS BOUNDED AND COUNTED AS WALKED (unit U2).  A symbol brings
    /// every instance of it (`init_module`: 9,714), so a drive costs what
    /// the rows it reaches number, not what the walk read: it is a step of
    /// its own, read to the extent budget and counted
    /// ([`WalkedArm::Driven`]) for the statement `tag`; past its budget the
    /// read is cut, as by a walk past its own (the drive only drops rows).
    /// `tag` `None`: the stream of a tested leaf, which keeps its own mark
    /// (the step is returned to be named in it, bounded the same).
    fn driven(
        &mut self,
        tag: Option<usize>,
        node: &CoreNode,
        walks: &[RelationName],
        gate: Option<&str>,
    ) -> RelationName {
        let q = self
            .rows_of(node)
            .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "symbols.id = w.symbol",
            ));
        // Several walks: their symbols under one `DISTINCT`, not a `UNION`,
        // whose estimate is the sum of its inputs (each a walk estimated at
        // its `LIMIT`): that estimate carried into the drive pushed the
        // read's cost past the JIT's thresholds (`dir("…/codecs") { some mod
        // }`: 1.5 s of JIT on a read of 1.1 s, dev).
        let keys = match walks {
            [walk] => format!("SELECT DISTINCT symbol FROM {walk}"),
            _ => format!(
                "SELECT DISTINCT symbol FROM ({}) u",
                walks
                    .iter()
                    .map(|w| format!("(SELECT symbol FROM {w})"))
                    .collect::<Vec<_>>()
                    .join(" UNION ALL ")
            ),
        };
        let body = relation::Spliced::new()
            .sql(format!(
                "SELECT {ROW_OF_C} FROM ({keys}) w CROSS JOIN LATERAL ("
            ))
            .part(Self::select_rows(q, node.by_symbol))
            .sql(" OFFSET 0) c");
        self.drive_step(tag, body, gate)
    }

    /// A drive into the tables as a step of its own, bounded by the extent
    /// budget: counted as walked for `tag` ([`Self::driven`]), or, for a
    /// tested leaf's stream (`None`), with its `LIMIT` in its text.  `gate`:
    /// a one-time condition the drive runs under (unit P1, the form of a
    /// leaf whole by its words: [`Steps::words_candidates`]).
    fn drive_step(
        &mut self,
        tag: Option<usize>,
        body: relation::Spliced,
        gate: Option<&str>,
    ) -> RelationName {
        let body = match gate {
            Some(gate) => body.sql(format!(" WHERE {gate}")),
            None => body,
        };
        let name = self.name("driven");
        let budget = bound(self.budgets.extent_walk);
        match tag {
            Some(tag) => {
                let relation = Relation::new(name, body).counted(budget);
                self.walked
                    .push((tag, WalkedArm::Driven, relation.name().clone()));
                self.push(relation)
            }
            None => self.push(Relation::new(
                name,
                body.sql(format!(" LIMIT {}", budget + 1)),
            )),
        }
    }

    /// THE ROWS OF THE THINGS a walk names (`(symbol, thing)` pairs, the
    /// far side: a walk from a child to its parent, or along containment
    /// from a parent to a child, `DECISIONS.md` §4h), a statement's rows
    /// ([`Self::rows_of`] of `node`): every place of each thing, so a
    /// statement's candidates are whole things.  Two arms, each driven from
    /// the walk's distinct keys by a fenced `LATERAL`, as [`Self::driven`],
    /// and each a drive bounded and counted as walked for `tag` (`None`: a
    /// tested leaf's stream, [`Self::drive_step`]): a thing that is its own
    /// row by its primary key, a thing 0 by its symbol, through
    /// `symbol_instances (symbol, instance_type, layer)`: of a container its
    /// places (the type `Containment`, bound), of a statement that says
    /// `symbol` every row of the symbol ([`Self::places_of`]).
    fn driven_things(
        &mut self,
        tag: Option<usize>,
        node: &CoreNode,
        walk: &RelationName,
        gate: Option<&str>,
    ) -> [RelationName; 2] {
        let own = self
            .rows_of(node)
            .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "symbols.id = w.symbol AND symbol_instances.id = w.thing",
            ));
        let places = Self::places_of(
            node,
            self.rows_of(node)
                .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                    "symbols.id = w.symbol AND symbol_instances.symbol = w.symbol",
                )),
        );
        let by_symbol = node.by_symbol;
        let arm = |keys: &str, q: CurrentIdQuery<'static>| -> relation::Spliced {
            relation::Spliced::new()
                .sql(format!(
                    "SELECT {ROW_OF_C} FROM ({keys}) w CROSS JOIN LATERAL ("
                ))
                .part(Self::select_rows(q, by_symbol))
                .sql(" OFFSET 0) c")
        };
        [
            self.drive_step(
                tag,
                arm(
                    &format!("SELECT DISTINCT symbol, thing FROM {walk} WHERE thing <> 0"),
                    own,
                ),
                gate,
            ),
            self.drive_step(
                tag,
                arm(
                    &format!("SELECT DISTINCT symbol FROM {walk} WHERE thing = 0"),
                    places,
                ),
                gate,
            ),
        ]
    }

    /// The rows of a step, as an arm of a union.
    fn rows_from(step: &RelationName) -> Box<dyn diesel::query_builder::QueryFragment<Pg> + Send> {
        Box::new(relation::Spliced::new().sql(format!("SELECT {ROW_OF_C} FROM {step} c")))
    }

    /// A STATEMENT'S ROWS KEPT TO THE READ CAP (unit U2, [`SymbolCap`]):
    /// of the rows of `source` that pass `test` (a condition on its row
    /// `c`), the rows of at most `cap + 1` SYMBOLS, every such row of each,
    /// at most the kept-rows budget (10 × the cap) of rows in all.  Two steps: the symbols
    /// kept, `SELECT DISTINCT c.symbol … LIMIT cap+1`, then the rows of
    /// those symbols, tested against them by a hash (unit Q3) and bounded
    /// by the kept-rows budget.  Two marks of tag `mark` (negated), unit
    /// U2b: `(-mark, 0)` says symbols are missing (more than `cap`);
    /// `(-mark, NOT_EVERY_INSTANCE_READ)` that the rows ran past the budget, so some of the
    /// symbols kept have not every instance read (all of them, when the first mark is
    /// not given: the symbols step counted every survivor).  No order:
    /// which symbols a cut keeps is the executor's (cut reads stay
    /// unordered).  NOT EVERY INSTANCE READ, IT KEEPS A ROW OF EVERY SYMBOL (unit D2,
    /// [`relation::KeptRows::covered`]): the symbols are counted over every
    /// survivor and the rows read to the budget may hold none of some of
    /// them; then a row of each is kept first, and the budget filled.
    fn kept_to_cap(
        &mut self,
        mark: i64,
        source: &RelationName,
        test: Option<String>,
    ) -> RelationName {
        let symbols_limit = self.cap.symbols().get();
        let rows_limit = self.cap.rows().get();
        let filter = test
            .as_ref()
            .map(|t| format!(" WHERE {t}"))
            .unwrap_or_default();
        let symbols = self.raw(
            "kept_symbols",
            format!(
                "SELECT DISTINCT c.symbol AS symbol FROM {source} c{filter} LIMIT {symbols_limit}"
            ),
        );
        // The rows kept (unit D2, [`relation::KeptRows`]): the survivors
        // were counted whole, so their rows may pass the budget, and a row
        // of each kept symbol is kept when they do.
        let kept = relation::KeptRows {
            counted: &source.to_string(),
            row: ROW_OF_C,
            test: test.as_deref(),
            kept: &symbols,
        };
        let out = self.name("out");
        let names = [
            format!("{out}_rows"),
            format!("{out}_gate"),
            format!("{out}_cover"),
            out,
        ];
        let [plain_body, gate_body, cover_body, out_body] = kept.covered(
            &relation::CoveredNames {
                plain: &names[0],
                gate: &names[1],
                cover: &names[2],
            },
            symbols_limit,
            rows_limit,
        );
        let raw = |name: &str, sql: String| {
            Relation::new(
                name.to_string(),
                EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                    .sql(sql)
                    .build(),
            )
        };
        let plain = self.push(raw(&names[0], plain_body));
        self.push(raw(&names[1], gate_body));
        self.push(raw(&names[2], cover_body));
        let out = self.push(raw(&names[3], out_body));
        self.marks.push((
            -mark,
            format!("(SELECT count(*) FROM {symbols}) >= {symbols_limit}"),
        ));
        // The budget ran out: what `plain` read says so, whichever rows
        // are kept.
        self.not_every_instance_read.push((
            -mark,
            format!("(SELECT count(*) FROM {plain}) >= {rows_limit}"),
        ));
        out
    }

    /// A statement's candidates when nothing is walked to it, and its rows
    /// as given when they are: its ids when given, else (the root) its own
    /// rows, bounded by [`WalkBudgets::root_rows`].
    ///
    /// A GIVEN CONTAINER ROW STANDS FOR ITS WHOLE THING (`DECISIONS.md`
    /// §4g, unit W1, point 4), and so does any given row of a statement that
    /// says `symbol` (§4h: its thing is its symbol).  The ids a statement is given are the rows an
    /// earlier read KEPT of it (a stage), or the rows its labels hold (a
    /// label use, units U4b and M3, already whole), and a container keeps only
    /// the places that witness its lines there; its lines here are followed
    /// from the thing.  So the candidates are the given rows and every place
    /// of each container among them, read through its symbol (the
    /// statement's own words, the type `Containment` bound), driven from the
    /// given rows' distinct symbols by a fenced `LATERAL` and bounded and
    /// counted as a drive ([`WalkedArm::Driven`]: at most the extent budget
    /// of places, past it the read is cut).  The places read so are not
    /// kept for being read: a statement keeps those that witness a line of
    /// this read, and nothing narrows it, the rows it was given
    /// ([`Steps::kept_test`]).
    fn own_candidates(&mut self, node: &CoreNode) -> (RelationName, Option<RelationName>) {
        match &node.given {
            Some(ids) => {
                let (given, expanded) = self.given_rows(node, ids, None);
                let name = self.name("candidates");
                let candidates = self.push(Relation::new(
                    name,
                    relation::UnionOf::new(vec![
                        Self::rows_from(&given),
                        Self::rows_from(&expanded),
                    ]),
                ));
                (candidates, Some(given))
            }
            None => {
                let name = self.name("candidates");
                let relation =
                    Relation::new(name, Self::select_rows(self.rows_of(node), node.by_symbol))
                        .counted(bound(self.budgets.root_rows));
                self.walked
                    .push((node.tag, WalkedArm::Own, relation.name().clone()));
                (self.push(relation), None)
            }
        }
    }

    /// The rows given of `node` (`ids`, bound), and every place of each
    /// thing 0 among them, driven from them ([`Self::own_candidates`]).
    /// `gate`: a one-time condition the given rows are read under, outside a
    /// fence (`OFFSET 0`), so that a false one reads nothing: inside, the
    /// planner took it into the scan and still started the parallel workers
    /// its estimate of the ids had planned (unit P1, dev: 46 ms for no row).
    fn given_rows(
        &mut self,
        node: &CoreNode,
        ids: &[SymbolInstanceId],
        gate: Option<&str>,
    ) -> (RelationName, RelationName) {
        let q = build_current_id_query(self.vis).filter(
            InstanceSet::Ids(canonical_ids(ids.iter().copied())).holds("symbol_instances.id"),
        );
        let name = self.name("given");
        let rows = Self::select_rows(q, node.by_symbol);
        let given = match gate {
            None => self.push(Relation::new(name, rows)),
            Some(gate) => self.push(Relation::new(
                name,
                relation::Spliced::new()
                    .sql("SELECT g.* FROM (")
                    .part(rows)
                    .sql(format!(" OFFSET 0) g WHERE {gate}")),
            )),
        };
        let places = Self::places_of(
            node,
            self.rows_of(node)
                .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                    "symbols.id = w.symbol AND symbol_instances.symbol = w.symbol",
                )),
        );
        let expanded = self.drive_step(
            Some(node.tag),
            relation::Spliced::new()
                .sql(format!(
                    "SELECT {ROW_OF_C} FROM (SELECT DISTINCT symbol FROM {given} \
                     WHERE thing = 0) w CROSS JOIN LATERAL ("
                ))
                .part(Self::select_rows(places, node.by_symbol))
                .sql(" OFFSET 0) c"),
            None,
        );
        (given, expanded)
    }

    /// A LEAF WHOLE BY ITS WORDS, READ FROM THE LINE TO IT (unit P1): the
    /// candidates of `node` (given, [`CoreNode::by_words`], with no line
    /// beyond it) reached from `near` (the candidates of the statement
    /// nearer the root) along `edge`, and its rows as given.
    ///
    /// The statement is whole, and its ids are every row of its words, so
    /// it can be described to the read in two ways that select the same
    /// rows: by its ids ([`Self::own_candidates`]), or by its words.  Its
    /// candidates are read by nothing but the test of this line, both ways
    /// ([`relates`]): a candidate that relates to no candidate of `near`
    /// fails it, and is kept by nothing (not by the pass back out, which
    /// tests it against `near`'s rows kept; nor as a witness, which relates
    /// too).  So only the rows that relate along the line need be read, and
    /// by its words they are what a walk from `near` reaches: the line's
    /// walks ([`Self::walks`]), and every row of the things and symbols they
    /// name that passes the words ([`Self::drives`]; no fold rule, the probe
    /// had none: every row given is among them).  Reading `init_module`
    /// (9,714 rows of one symbol) under `bt-bmc.c` that way reads the 80
    /// rows the file holds, and the one that is the function's.
    ///
    /// WHICH FORM: the one that reads fewer rows, decided from what each
    /// would read (as unit UE2's edge read is): the ids form reads the `n`
    /// rows given; the words form reads `near`'s rows (every walk starts by
    /// reading all of its seed) and then what the walks reach.  So the words
    /// form is taken only when `near` has at most `n` rows and the line's
    /// walks, read from them to `n + 1` rows, read at most `n` (`side`).
    /// What is known before the read decides first: a `near` given more
    /// than `n` ids is read by the ids form with no step of this one
    /// ([`Self::inward`]).  Otherwise `near`'s rows are counted to `n + 1`
    /// (`seed`: they are the walks' seed when they number at most `n`, else
    /// none, and the walks read nothing).  Measured on dev: walked from the
    /// 49,901 candidates of `mod("amdgpu") { { "spinlock_t" } }`'s middle
    /// statement, the walks cost 130 ms before their first row; counted
    /// first, nothing.
    /// Then every walk was read to its end, and every row driven from it is
    /// a row given, so no step of this form can reach a budget: the
    /// statement is read whole either way, and nothing it bounds is cut.
    /// Otherwise the ids form is read as before.  The counts are decisions,
    /// never cuts.  Each form's steps run under a one-time condition on
    /// `side`; the other's read nothing.
    ///
    /// The rows given are those of the form taken: the ids, or the rows
    /// reached (every row given that relates).  Neither form is counted as
    /// a walk of the line ([`CoreWalked`]): the line is a test both ways.
    /// A statement with lines beyond it is read by its ids: its candidates
    /// are read by its own lines and by the facts of an empty core too.
    fn words_candidates(
        &mut self,
        node: &CoreNode,
        near: &RelationName,
        near_by_symbol: bool,
        edge: Edge,
        near_is_parent: bool,
    ) -> (RelationName, Option<RelationName>) {
        let ids = node
            .given
            .as_deref()
            .expect("a statement whole by its words is given");
        let n = ids.len() as u64;
        // Its words without the fold rule: the probe that read the ids
        // had none.
        let words = CoreNode {
            unfolded_only: false,
            given: None,
            ..node.clone()
        };
        // The walks start from `near`'s rows, and read every one of them
        // before their first row: from more than `n` rows they read more
        // than the ids form does, so they are read only from at most `n`
        // (counted to `n + 1`); otherwise from none.
        let few = format!(
            "(SELECT count(*) FROM (SELECT 1 FROM {near} LIMIT {}) s) <= {n}",
            n + 1
        );
        let (seed, limit) = match self.side {
            GivenSide::Decided => (
                self.raw(
                    "seed",
                    format!("SELECT {ROW_OF_C} FROM {near} c WHERE {few}"),
                ),
                n,
            ),
            #[cfg(test)]
            GivenSide::Words | GivenSide::Ids => (near.clone(), self.budgets.extent_walk),
        };
        let (walks, bounded) = self.walks(
            &words,
            &seed,
            near_by_symbol,
            edge,
            near_is_parent,
            Some(bound(limit)),
            None,
        );
        let gate = match self.side {
            GivenSide::Decided => {
                let read = bounded
                    .iter()
                    .map(|w| format!("(SELECT count(*) FROM {w})"))
                    .collect::<Vec<_>>()
                    .join(" + ");
                let side = self.raw("side", format!("SELECT {few} AND ({read}) <= {n} AS words"));
                format!("(SELECT words FROM {side})")
            }
            #[cfg(test)]
            GivenSide::Words => "TRUE".to_string(),
            #[cfg(test)]
            GivenSide::Ids => "FALSE".to_string(),
        };
        let reached = self.drives(&words, &walks, near_is_parent, Some(&gate));
        let (given, expanded) = self.given_rows(node, ids, Some(&format!("NOT {gate}")));
        let mut rows = vec![Self::rows_from(&given)];
        rows.extend(reached.iter().map(Self::rows_from));
        let name = self.name("given");
        let given = self.push(Relation::new(name, relation::UnionOf::new(rows)));
        let name = self.name("candidates");
        let candidates = self.push(Relation::new(
            name,
            relation::UnionOf::new(vec![Self::rows_from(&given), Self::rows_from(&expanded)]),
        ));
        (candidates, Some(given))
    }

    /// The candidates of `node` reached from `seed_rows` (the candidates of
    /// the statement nearer the root, a step of this read; whole things)
    /// along `edge`: one bounded walk per kind of relation the edge accepts,
    /// each keeping its pairs (`DECISIONS.md` §4h).  `seed_is_parent`: the
    /// seed's statement holds this one in its braces: a reference leads to
    /// the SYMBOLS of `node`, every row of each ([`Self::driven`]), and
    /// containment to the THINGS of `node` it holds ([`Self::driven_things`]:
    /// the held instance, or every place of a container's or a marked
    /// statement's symbol; both arms of a marked statement drive by symbol
    /// once).  Otherwise `node` is the parent: the walks start from the
    /// seed's rows (a reference names their symbol; containment holds the
    /// seed's instances, which are every instance of a thing 0) and lead to
    /// its things, every place of each ([`Self::driven_things`]).
    /// `seed_by_symbol`: the seed's statement says `symbol`.
    fn walked_candidates(
        &mut self,
        node: &CoreNode,
        seed_rows: &RelationName,
        seed_by_symbol: bool,
        edge: Edge,
        seed_is_parent: bool,
        pair: Option<&crate::db_diesel::pair_verdict::PairTest>,
    ) -> (RelationName, Vec<(PairKind, RelationName, bool)>) {
        if let Some(pair) = pair.filter(|_| !seed_is_parent) {
            return self.pair_candidates(node, seed_rows, seed_by_symbol, edge, pair);
        }
        let (walks, _) = self.walks(
            node,
            seed_rows,
            seed_by_symbol,
            edge,
            seed_is_parent,
            None,
            pair,
        );
        let arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> = self
            .drives(node, &walks, seed_is_parent, None)
            .iter()
            .map(Self::rows_from)
            .collect();
        let name = self.name("candidates");
        let candidates = self.push(Relation::new(name, relation::UnionOf::new(arms)));
        (candidates, walks)
    }

    /// The walks of [`Self::walked_candidates`], each with its kind and
    /// whether it is along containment; and the steps among them that are
    /// bounded (the walk from a target is bounded on its references, the
    /// declarations around them follow).  Each is bounded by its budget and
    /// counted as walked, or, with `decision` (unit P1,
    /// [`Self::words_candidates`]), read to `decision + 1` rows and not
    /// counted: a count that decides, never a cut.
    fn walks(
        &mut self,
        node: &CoreNode,
        seed_rows: &RelationName,
        seed_by_symbol: bool,
        edge: Edge,
        seed_is_parent: bool,
        decision: Option<i64>,
        pair: Option<&crate::db_diesel::pair_verdict::PairTest>,
    ) -> (Vec<(PairKind, RelationName, bool)>, Vec<RelationName>) {
        let mut walks = Vec::new();
        let mut bounded = Vec::new();
        let vis = self.vis;
        let seed = &InstanceSet::Of(seed_rows.clone());
        let budget = |budget: u64| decision.unwrap_or(bound(budget));
        let facts = pair.is_some();
        // What is known true of an expression with no `not` is decided by
        // the rows of its positive words alone ([`PairTest::rows`]).
        let edge = pair.map_or(edge, |pair| pair.rows(edge));
        // A line over two tables (unit TT1), from the parent: both walks
        // read, then judged together ([`Self::judged_two`]).
        let two = pair.filter(|pair| pair.two_tables() && seed_is_parent);
        if let Some(test) = edge.refs() {
            if seed_is_parent {
                // An extent walk: the symbols referred to from within the
                // seed's instances, each with the instance it is in.
                let name = self.name("walk_referred");
                let walked_to = budget(self.budgets.extent_walk);
                let referred = Relation::new(
                    name,
                    references_in::walk_referred_pairs(seed, test, seed_by_symbol, facts, vis),
                )
                .counted(walked_to);
                let walk = self.push(referred);
                if decision.is_none() {
                    self.walked
                        .push((node.tag, WalkedArm::Referred, walk.clone()));
                }
                bounded.push(walk.clone());
                let walk = match pair {
                    Some(_) if two.is_some() => walk,
                    Some(pair) => self.judged(node.tag, &walk, &walk, walked_to, true, pair),
                    None => walk,
                };
                walks.push((PairKind::of(false, true), walk, false));
            } else {
                // A walk from a target: the references to the seed's
                // symbols (fenced on the references), then the declarations
                // around them, whether or not the references were all read,
                // each with the symbol its reference names.
                let name = self.name("walk_points");
                let walked_to = budget(self.budgets.target_walk);
                let points = Relation::new(
                    name,
                    references_to::walk_points_paired(seed, test, facts, vis),
                )
                .counted(walked_to);
                if decision.is_none() {
                    self.walked
                        .push((node.tag, WalkedArm::Referring, points.name().clone()));
                }
                let name = self.name("walk_referring");
                let around = Relation::new(
                    name,
                    references_to::walk_referring_paired(&points, node.by_symbol, facts, vis),
                );
                let points = self.push(points);
                bounded.push(points.clone());
                let walk = self.push(around);
                let walk = match pair {
                    Some(pair) => self.judged(node.tag, &walk, &points, walked_to, false, pair),
                    None => walk,
                };
                walks.push((PairKind::of(false, false), walk, false));
            }
        }
        if edge.has() {
            // From the seed's rows, either way: each pair keeps the far
            // row's thing in the sense of `node`.
            let name = self.name(if seed_is_parent {
                "walk_held"
            } else {
                "walk_holding"
            });
            let walked_to = budget(self.budgets.extent_walk);
            let related = Relation::new(
                name,
                containment::has_pairs_from_rows(seed_rows, seed_is_parent, node.by_symbol, vis),
            )
            .counted(walked_to);
            let walk = self.push(related);
            if decision.is_none() {
                self.walked
                    .push((node.tag, WalkedArm::Contained, walk.clone()));
            }
            bounded.push(walk.clone());
            walks.push((PairKind::of(true, seed_is_parent), walk, true));
        }
        if let Some(pair) = two {
            // Read from the parent's rows, unless the parent was found from
            // the child by the line's driver (said there first).
            if !self.drove.iter().any(|(tag, _)| *tag == node.tag) {
                self.drove.push((node.tag, PairDrove::Parent));
            }
            // The two walks judged together: each pair's facts from both
            // tables; a kept pair shows its symbol through the referred
            // walk, or the held instances through the held one.
            let budgets = vec![
                bound(self.budgets.extent_walk),
                bound(self.budgets.extent_walk),
            ];
            let referred = walks.iter().find(|(_, _, has)| !has).map(|w| w.1.clone());
            let held = walks.iter().find(|(_, _, has)| *has).map(|w| w.1.clone());
            let referred = referred
                .unwrap_or_else(|| self.raw("walk_referred", Self::NO_REFERRED.to_string()));
            let held = held.unwrap_or_else(|| self.raw("walk_held", Self::NO_HELD.to_string()));
            let counted = bounded.iter().cloned().zip(budgets).collect();
            let (r, h) = self.judged_two(node.tag, &referred, &held, counted, pair);
            walks = vec![
                (PairKind::of(false, true), r, false),
                (PairKind::of(true, true), h, true),
            ];
        }
        (walks, bounded)
    }

    /// THE GATE OF A GROUPED READ (one form for every arm, unit TT1): the
    /// walks a pair is judged on were each read within its budget, a
    /// one-row step of its own, read only by the step that keeps the pairs
    /// (` AND (SELECT whole FROM gate)`, appended to it); nothing where a
    /// pair found true stays true on the lines not read
    /// ([`PairTest::decides_under_a_cut`]).  No count of a walk stands in a
    /// join: a scalar count inside a large join cost the planner 150 ms.
    ///
    /// [`PairTest::decides_under_a_cut`]: crate::db_diesel::pair_verdict::PairTest::decides_under_a_cut
    fn pair_gate(
        &mut self,
        pair: &crate::db_diesel::pair_verdict::PairTest,
        counted: &[(RelationName, i64)],
    ) -> String {
        if pair.decides_under_a_cut() || counted.is_empty() {
            return String::new();
        }
        let whole = counted
            .iter()
            .map(|(walk, budget)| format!("(SELECT count(*) FROM {walk}) <= {budget}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        let gate = self.raw("pair_whole", format!("SELECT {whole} AS whole"));
        format!(" AND (SELECT pw.whole FROM {gate} pw)")
    }

    /// An empty walk of the references from the parent, with its columns.
    const NO_REFERRED: &'static str = "SELECT NULL::bigint AS near, NULL::bigint AS near_symbol, \
         NULL::bigint AS near_thing, NULL::bigint AS symbol, NULL::int2 AS roles, \
         NULL::int2 AS relation WHERE FALSE";
    /// An empty walk along containment from the parent, with its columns.
    const NO_HELD: &'static str = "SELECT NULL::bigint AS near, NULL::bigint AS near_symbol, \
         NULL::bigint AS near_thing, NULL::bigint AS symbol, NULL::bigint AS id, \
         NULL::bigint AS thing WHERE FALSE";

    /// THE READ OVER TWO TABLES (unit TT1; `DECISIONS.md` "The pair test",
    /// §4j working choice 3): a pair's facts come from the references
    /// between the parent's thing and the target symbol (`referred`, a walk
    /// from the parent with each row's `roles` and `relation`) and from
    /// containment (`held`: the parent's places hold an instance of the
    /// target symbol).  Both walks are from the parent's rows (whole things),
    /// so each holds every line of every pair it starts; their rows are
    /// taken together (`pair_rows`, a containment row with NULL facts and
    /// `contained`), grouped by pair `(near_symbol, near_thing, symbol)`,
    /// the eight facts aggregated and the verdict rendered once
    /// (`pair_verdicts`, counted for `explain` as [`Self::judged`]'s).
    ///
    /// WHAT A KEPT PAIR SHOWS ([`EdgeNf::shows_symbol`], PA1's decision 5):
    /// the target symbol, every row of it, through the rows of `referred`
    /// (as a reference word's line), or the instances the parent holds,
    /// through the rows of `held` (as `has`'s line).  So the judged
    /// `referred` keeps the rows of the kept pairs that show the symbol, the
    /// judged `held` those of the kept pairs that show the held instances.
    ///
    /// A walk past its budget: as [`Self::judged`], a pair is decided only
    /// where more lines cannot change it (`decides_under_a_cut`); otherwise
    /// no pair is kept while either walk is past its budget (`counted`).
    ///
    /// [`EdgeNf::shows_symbol`]: crate::edge::EdgeNf::shows_symbol
    fn judged_two(
        &mut self,
        tag: usize,
        referred: &RelationName,
        held: &RelationName,
        counted: Vec<(RelationName, i64)>,
        pair: &crate::db_diesel::pair_verdict::PairTest,
    ) -> (RelationName, RelationName) {
        use crate::db_diesel::pair_verdict::{verdict_sql, SummaryColumns};
        let rows = self.raw(
            "pair_rows",
            format!(
                "SELECT w.near_symbol AS near_symbol, w.near_thing AS near_thing, \
                 w.symbol AS symbol, w.roles AS roles, w.relation AS relation, \
                 FALSE AS contained FROM {referred} w UNION ALL SELECT h.near_symbol, \
                 h.near_thing, h.symbol, NULL::int2, NULL::int2, TRUE FROM {held} h"
            ),
        );
        let keys = "near_symbol, near_thing, symbol";
        let cols = SummaryColumns::two_tables("g");
        // A walk past its budget decides nothing here: its pairs are not
        // grouped at all (the gate before the grouping).
        let gate = self.pair_gate(pair, &counted);
        let verdicts = self.raw(
            "pair_verdicts",
            format!(
                "SELECT g.near_symbol AS near_symbol, g.near_thing AS near_thing, \
                 g.symbol AS symbol, {}, {} AS verdict FROM {rows} g WHERE TRUE{gate} \
                 GROUP BY g.near_symbol, g.near_thing, g.symbol",
                cols.select_list(),
                verdict_sql(&pair.nf, &cols)
            ),
        );
        let facts = SummaryColumns::qualified("v");
        let kept = pair.keep.sql(&verdict_sql(&pair.nf, &facts));
        let shows = crate::db_diesel::pair_verdict::shows_symbol_sql(&pair.nf, pair.keep, &facts);
        let of = |shown: &str| {
            relation::hashed_in(
                "(w.near_symbol, w.near_thing, w.symbol)",
                &format!("SELECT {keys} FROM {verdicts} v WHERE {kept} AND {shown}"),
            )
        };
        let judged_referred = self.raw(
            "judged",
            format!(
                "SELECT w.near AS near, w.near_symbol AS near_symbol, \
                 w.near_thing AS near_thing, w.symbol AS symbol FROM {referred} w WHERE {}",
                of(&shows)
            ),
        );
        let judged_held = self.raw(
            "judged_held",
            format!(
                "SELECT w.near AS near, w.near_symbol AS near_symbol, \
                 w.near_thing AS near_thing, w.symbol AS symbol, w.id AS id, \
                 w.thing AS thing FROM {held} w WHERE {}",
                of(&format!("NOT {shows}"))
            ),
        );
        self.pairs.push((tag, verdicts));
        for (judged, held_side) in [(&judged_referred, false), (&judged_held, true)] {
            self.judged_from.insert(
                judged.to_string(),
                JudgedWalk {
                    tag,
                    from: JudgedFrom::Two {
                        referred: referred.clone(),
                        held: held.clone(),
                        counted: counted.clone(),
                        held_side,
                    },
                },
            );
        }
        (judged_referred, judged_held)
    }

    /// THE LINES OF THE PAIRS BETWEEN TWO SETS OF ROWS IN HAND (units PA2,
    /// TT1; the placement law: a statement whose rows are whole is passed as
    /// what it is): `parents`, rows of the parent (whole things, a step of
    /// this read), and `children`, rows of the child.  The pairs are (a
    /// parent thing, a symbol of the child), and their lines are READ BY
    /// TARGET: the references to the child's symbols that sit in the
    /// parent's places (by the reference's target and object,
    /// `symbol_refs_layer_uq`), and the instances of the child's symbols the
    /// parent's places hold.  Every line between a parent thing and a target
    /// symbol is one of them, so a pair is decided on all its lines however
    /// much else the parent relates to (`mod("amdgpu")`) or the target is
    /// referred to elsewhere (`kfree`).  Each read is bounded in rows read
    /// (the extent budget) and counted: past it, a pair is decided only
    /// where more lines cannot change it ([`Self::judged`]).  Returned as
    /// walks from the parent (`(near, near_symbol, near_thing, symbol[, id,
    /// thing])`), judged; `held` in the child's sense of a thing
    /// (`child_by_symbol`).
    #[allow(clippy::too_many_arguments)]
    fn lines_between(
        &mut self,
        tag: usize,
        parents: &RelationName,
        children: &RelationName,
        child_by_symbol: bool,
        edge: Edge,
        pair: &crate::db_diesel::pair_verdict::PairTest,
    ) -> Vec<(PairKind, RelationName, bool)> {
        let vis = self.vis;
        let edge = pair.rows(edge);
        let budget = bound(self.budgets.extent_walk);
        let targets = self.raw(
            "pair_targets",
            format!("SELECT DISTINCT c.symbol AS symbol FROM {children} c"),
        );
        let mut walks = Vec::new();
        let mut counted = Vec::new();
        let referred = edge.refs().map(|test| {
            let name = self.name("lines_referred");
            let walk = self.push(
                Relation::new(
                    name,
                    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                        .sql(format!(
                            "SELECT c.id AS near, c.symbol AS near_symbol, c.thing AS near_thing, \
                             sr.to_symbol AS symbol, sr.roles AS roles, sr.relation AS relation \
                             FROM {targets} t CROSS JOIN {parents} c JOIN index.symbol_refs sr \
                             ON sr.to_symbol = t.symbol AND {} WHERE {} AND ",
                            fragments::sits_in("sr", "c"),
                            fragments::has_body_column("c")
                        ))
                        .eph_visibility("sr.layer", vis)
                        .sql(crate::db_diesel::reference_test::and_passes("sr", test))
                        .build(),
                )
                .counted(budget),
            );
            self.walked.push((tag, WalkedArm::Referred, walk.clone()));
            counted.push((walk.clone(), budget));
            walk
        });
        let held = (edge.has() && pair.two_tables()).then(|| {
            let name = self.name("lines_held");
            let walk = self.push(
                Relation::new(
                    name,
                    EphSqlFragment::<diesel::sql_types::BigInt>::builder()
                        .sql(
                            "SELECT c.id AS near, c.symbol AS near_symbol, c.thing AS near_thing, \
                             o.symbol AS symbol, o.id AS id, ",
                        )
                        .thing_in("o", child_by_symbol)
                        .sql(format!(
                            " AS thing FROM {targets} t JOIN index.symbol_instances o \
                             ON o.symbol = t.symbol JOIN {parents} c ON c.object_id = o.object_id \
                             AND {} WHERE {} AND ",
                            fragments::contains("c", "o"),
                            fragments::has_body_column("c")
                        ))
                        .eph_visibility("o.layer", vis)
                        .build(),
                )
                .counted(budget),
            );
            self.walked.push((tag, WalkedArm::Contained, walk.clone()));
            counted.push((walk.clone(), budget));
            walk
        });
        if pair.two_tables() {
            let referred = referred
                .unwrap_or_else(|| self.raw("walk_referred", Self::NO_REFERRED.to_string()));
            let held = held.unwrap_or_else(|| self.raw("walk_held", Self::NO_HELD.to_string()));
            let (r, h) = self.judged_two(tag, &referred, &held, counted, pair);
            walks.push((PairKind::of(false, true), r, false));
            walks.push((PairKind::of(true, true), h, true));
        } else {
            let referred = referred.expect("a group expression reads references");
            let judged = self.judged(tag, &referred, &referred, budget, true, pair);
            walks.push((PairKind::of(false, true), judged, false));
        }
        walks
    }

    /// The judged walks of [`Self::lines_between`], from the parent, written
    /// as walks from the child, which is how the line was reached: a
    /// reference to the child's symbols (`(near_symbol, symbol, id,
    /// thing)`), a parent's place holding a child's thing (`(near,
    /// near_symbol, near_thing, symbol, id, thing)`), among `children`.
    fn turned_up(
        &mut self,
        walks: Vec<(PairKind, RelationName, bool)>,
        children: &RelationName,
    ) -> Vec<(PairKind, RelationName, bool)> {
        walks
            .into_iter()
            .map(|(_, down, has)| {
                if has {
                    let up = self.raw(
                        "judged_up_held",
                        format!(
                            "SELECT w.id AS near, w.symbol AS near_symbol, w.thing AS near_thing, \
                             w.near_symbol AS symbol, w.near AS id, w.near_thing AS thing \
                             FROM {down} w WHERE {}",
                            children.hashed("(w.symbol, w.thing)", "symbol, thing")
                        ),
                    );
                    (PairKind::of(true, false), up, true)
                } else {
                    let up = self.raw(
                        "judged_up",
                        format!(
                            "SELECT w.symbol AS near_symbol, w.near_symbol AS symbol, w.near AS id, \
                             w.near_thing AS thing FROM {down} w WHERE {}",
                            children.hashed("w.symbol", "symbol")
                        ),
                    );
                    (PairKind::of(false, false), up, false)
                }
            })
            .collect()
    }

    /// THE PARENTS OF A LINE DECIDED ON THE PAIR, FOUND FROM THE CHILD (unit
    /// PA2): THE DRIVER RULE.  The candidates are what the line's driver
    /// reaches from the child's rows (`EdgeNf::driver`: a positive word of
    /// each conjunction, which every true pair has a row of), walked and
    /// driven as a row test is, bounded as it is; each candidate's pairs are
    /// then judged from its own rows ([`Self::judged_from_parents`]).  A
    /// driver walk cut at its budget leaves candidates out, never makes one
    /// wrong, and every candidate in hand is judged on all its lines: the
    /// answer is a lower bound ("at least"), by the walk's own count.
    fn pair_candidates(
        &mut self,
        parent: &CoreNode,
        children: &RelationName,
        children_by_symbol: bool,
        edge: Edge,
        pair: &crate::db_diesel::pair_verdict::PairTest,
    ) -> (RelationName, Vec<(PairKind, RelationName, bool)>) {
        // A pair that may be true (under an odd number of `no`) need have no
        // row of a positive word: its driver is every row it is made of.
        let driver = match pair.keep {
            crate::db_diesel::pair_verdict::PairKeep::Sure => pair.nf.driver(),
            _ => edge,
        };
        let (walks, _) = self.walks(
            parent,
            children,
            children_by_symbol,
            driver,
            false,
            None,
            None,
        );
        let arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> = self
            .drives(parent, &walks, false, None)
            .iter()
            .map(Self::rows_from)
            .collect();
        let name = self.name("candidates");
        let candidates = self.push(Relation::new(name, relation::UnionOf::new(arms)));
        if pair.two_tables() {
            self.drove.push((parent.tag, PairDrove::of_driver(driver)));
        }
        let down = self.lines_between(
            parent.tag,
            &candidates,
            children,
            children_by_symbol,
            edge,
            pair,
        );
        let up = self.turned_up(down, children);
        (candidates, up)
    }

    /// THE GROUPED READ OF A LINE DECIDED ON THE PAIR (unit PA2;
    /// `DECISIONS.md` "The pair test", §4j working choice 3): the rows of
    /// `walk`, one per reference it read, each with its `roles` and
    /// `relation`, grouped by PAIR (the parent's thing and the target symbol:
    /// `(near_symbol, near_thing, symbol)` of a walk from the parent,
    /// `(symbol, thing, near_symbol)` of one from the target), the seven
    /// facts of each pair aggregated (`pair_verdict::reference_aggregates`)
    /// and its verdict rendered once (`verdict_sql`): TRUE, NULL (unknown)
    /// or FALSE, a step of its own (`pair_verdicts`, counted for `explain`).
    /// The walk's rows are then kept where their pair is one `pair` keeps
    /// ([`PairKeep`](crate::db_diesel::pair_verdict::PairKeep)): every step
    /// after it (the drive, the kept pairs, the witnesses, the pass back out)
    /// reads the judged rows as it read the walk's, so the line holds
    /// between a thing and a symbol exactly where its pair is kept.  All in
    /// SQL, over rows the walk read: no row is read twice.
    ///
    /// WHY THE WALK HOLDS EVERY ROW OF A PAIR.  A walk from the parent reads
    /// every reference inside the places of its candidates that start the
    /// line (whole things: every place of a container, every instance of a
    /// marked symbol), so every line from a thing to a symbol; a walk from
    /// the target every reference to the child's symbols, so every line to
    /// it from any place.  Unless it stopped at its budget (`counted`, read
    /// to `budget + 1`): then a pair may have lines it did not read, and a
    /// pair is decided only where more lines cannot change it, an
    /// expression with no `not` found true ([`PairTest::decides_under_a_cut`]:
    /// a lower bound, decision 12).  Otherwise none is kept: undecided,
    /// never kept, and the read says it is cut by the walk's own count.
    ///
    /// [`PairTest::decides_under_a_cut`]: crate::db_diesel::pair_verdict::PairTest::decides_under_a_cut
    fn judged(
        &mut self,
        tag: usize,
        walk: &RelationName,
        counted: &RelationName,
        budget: i64,
        down: bool,
        pair: &crate::db_diesel::pair_verdict::PairTest,
    ) -> RelationName {
        use crate::db_diesel::pair_verdict::{verdict_sql, SummaryColumns};
        let (keys, columns) = if down {
            (
                ["near_symbol", "near_thing", "symbol"],
                "w.near AS near, w.near_symbol AS near_symbol, w.near_thing AS near_thing, \
                 w.symbol AS symbol",
            )
        } else {
            (
                ["symbol", "thing", "near_symbol"],
                "w.near_symbol AS near_symbol, w.symbol AS symbol, w.id AS id, w.thing AS thing",
            )
        };
        let of = |alias: &str| {
            keys.iter()
                .map(|k| format!("{alias}.{k}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let verdict = verdict_sql(&pair.nf, &SummaryColumns::aggregated("g"));
        // A walk past its budget decides nothing here: its pairs are not
        // grouped at all (the gate before the grouping).
        let gate = self.pair_gate(pair, &[(counted.clone(), budget)]);
        let verdicts = self.raw(
            "pair_verdicts",
            format!(
                "SELECT {}, {verdict} AS verdict FROM {walk} g WHERE TRUE{gate} GROUP BY {}",
                keys.iter()
                    .map(|k| format!("g.{k} AS {k}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                of("g")
            ),
        );
        let kept = relation::hashed_in(
            &format!("({})", of("w")),
            &format!(
                "SELECT {} FROM {verdicts} WHERE {}",
                keys.join(", "),
                pair.keep.sql("verdict")
            ),
        );
        let judged = self.raw(
            "judged",
            format!("SELECT {columns} FROM {walk} w WHERE {kept}"),
        );
        self.pairs.push((tag, verdicts));
        self.judged_from.insert(
            judged.to_string(),
            JudgedWalk {
                tag,
                from: JudgedFrom::One {
                    walk: walk.clone(),
                    counted: counted.clone(),
                    budget,
                    down,
                },
            },
        );
        judged
    }

    /// The rows of `node` the walks `walks` name ([`Self::walked_candidates`]),
    /// as the steps of their drives, each under `gate` when there is one.
    fn drives(
        &mut self,
        node: &CoreNode,
        walks: &[(PairKind, RelationName, bool)],
        seed_is_parent: bool,
        gate: Option<&str>,
    ) -> Vec<RelationName> {
        let mut arms = Vec::new();
        if seed_is_parent && node.by_symbol {
            // Every thing of a marked statement is its symbol: one drive by
            // symbol, from the union of the arms' symbols.
            let from: Vec<RelationName> = walks.iter().map(|(_, w, _)| w.clone()).collect();
            arms.push(self.driven(Some(node.tag), node, &from, gate));
        } else if seed_is_parent {
            let referred: Vec<RelationName> = walks
                .iter()
                .filter(|(_, _, has)| !has)
                .map(|(_, w, _)| w.clone())
                .collect();
            if !referred.is_empty() {
                arms.push(self.driven(Some(node.tag), node, &referred, gate));
            }
            for (_, walk, _) in walks.iter().filter(|(_, _, has)| *has) {
                arms.extend(self.driven_things(Some(node.tag), node, walk, gate));
            }
        } else {
            for (_, walk, _) in walks {
                arms.extend(self.driven_things(Some(node.tag), node, walk, gate));
            }
        }
        arms
    }

    /// INWARD: the survivors of `node` among its `candidates`: those with a
    /// kept pair to a survivor beyond each walked line, and that pass the
    /// test against the survivors beyond each line to rows read whole.
    fn inward(
        &mut self,
        node: &CoreNode,
        candidates: RelationName,
        given: Option<RelationName>,
        under: Under,
    ) -> Inward {
        let under = if node.value { under.value() } else { under };
        let candidates = self.asked_as_symbols(node, candidates);
        let mut tests: Vec<String> = Vec::new();
        let mut antijoins: Vec<String> = Vec::new();
        let mut counts: Vec<AntijoinCount> = Vec::new();
        let mut lines = Vec::new();
        for line in &node.beyond {
            if line.negated {
                let (test, asked) = self.antijoin(node, &candidates, &tests, line, under);
                antijoins.push(test);
                counts.extend(asked);
                continue;
            }
            // A line inside `no` is read as the word says it, widened where
            // an unstated role counts ([`Under::widens`]).
            let line = &CoreLine {
                edge: if under.widens(false) {
                    unknown_counts(line.edge)
                } else {
                    line.edge
                },
                ..line.clone()
            };
            // A line decided on the pair keeps the pairs known true of it,
            // or, where an unknown pair counts as present, those that may be
            // (the sign law, as a word's unstated role above).
            let pair = line.pair.clone().map(|nf| {
                crate::db_diesel::pair_verdict::PairTest::new(
                    nf,
                    crate::db_diesel::pair_verdict::PairKeep::of_sign(under.widens(false)),
                )
            });
            // The per-row leaf path stays closed under `no`: a row it leaves
            // undecided is dropped, which under `no` would keep a parent.
            // And to a line decided on the pair: no row decides it.
            let tested = line
                .tested
                .filter(|_| pair.is_none())
                .filter(|_| !under.no)
                .filter(|_| node.given.is_some() && line.beyond_is_child)
                .filter(|_| line.node.beyond.is_empty() && line.node.given.is_none());
            if let Some(bounds) = tested {
                let (decided, yes) = self.tested_line(&line.node, &candidates, line.edge, bounds);
                tests.push(decided.hashed("(c.symbol, c.thing)", "symbol, thing"));
                lines.push((
                    line.edge,
                    true,
                    LineRead::Tested(line.node.clone(), yes),
                    Inward {
                        tag: line.node.tag,
                        by_symbol: line.node.by_symbol,
                        survivors: decided,
                        given: None,
                        childless: line.node.childless,
                        lines: Vec::new(),
                        known: None,
                    },
                ));
            } else if line.node.given.is_some() && pair.is_none() {
                // Read whole by itself: its ids, bound, or a leaf whole by
                // its words from this line (unit P1); the line is a test.
                // Known before the read: the words form reads from this
                // statement's rows, which are at least its ids when given,
                // so it can read fewer rows than the ids form only when they
                // number at most the `n` ids given (and `n` fits a drive's
                // budget, so that no drive of it can stop).
                let by_words = line.node.by_words
                    && line.node.beyond.is_empty()
                    && line.node.given.as_ref().is_some_and(|ids| {
                        let n = ids.len();
                        u64::try_from(n).is_ok_and(|n| n <= self.budgets.extent_walk)
                            && node.given.as_ref().is_none_or(|near| near.len() <= n)
                    });
                #[cfg(test)]
                let by_words = by_words && self.side != GivenSide::Ids;
                let (beyond, given) = if by_words {
                    self.words_candidates(
                        &line.node,
                        &candidates,
                        node.by_symbol,
                        line.edge,
                        line.beyond_is_child,
                    )
                } else {
                    self.own_candidates(&line.node)
                };
                let beyond = self.inward(&line.node, beyond, given, under);
                let prefix = self.name("test");
                let (steps, test, rows) = relates(
                    &beyond.survivors,
                    beyond.by_symbol,
                    !line.beyond_is_child,
                    line.edge,
                    &prefix,
                    &candidates,
                    self.vis,
                );
                self.relations.extend(steps);
                tests.push(test);
                lines.push((
                    line.edge,
                    line.beyond_is_child,
                    LineRead::Given(rows),
                    beyond,
                ));
            } else {
                let (beyond, walks) = if line.node.given.is_some() {
                    // A LINE DECIDED ON THE PAIR TO ROWS READ WHOLE (unit
                    // PA2): no test of one row decides it, so it is walked
                    // from the PARENT's rows, whichever end is read whole
                    // (every line of a pair starts inside its parent), and
                    // grouped by pair ([`Self::judged`]); the pairs kept
                    // against the statement's own rows, as they are given.
                    let (own, given) = self.own_candidates(&line.node);
                    let beyond = self.inward(&line.node, own, given, under);
                    let pair = pair.as_ref().expect("a line decided on the pair");
                    // Both ends in hand: the lines between them, read by
                    // the child's symbols ([`Self::lines_between`]).
                    let walks = if line.beyond_is_child {
                        if pair.two_tables() {
                            self.drove.push((line.node.tag, PairDrove::Child));
                        }
                        self.lines_between(
                            line.node.tag,
                            &candidates,
                            &beyond.survivors,
                            line.node.by_symbol,
                            line.edge,
                            pair,
                        )
                    } else {
                        if pair.two_tables() {
                            self.drove.push((line.node.tag, PairDrove::Child));
                        }
                        let down = self.lines_between(
                            line.node.tag,
                            &beyond.survivors,
                            &candidates,
                            node.by_symbol,
                            line.edge,
                            pair,
                        );
                        self.turned_up(down, &candidates)
                    };
                    (beyond, walks)
                } else {
                    let (beyond, walks) = self.walked_candidates(
                        &line.node,
                        &candidates,
                        node.by_symbol,
                        line.edge,
                        line.beyond_is_child,
                        pair.as_ref(),
                    );
                    // Walked to from its child: what it can have below it.
                    if !line.beyond_is_child {
                        self.below.push((line.node.tag, node.tag, beyond.clone()));
                    }
                    let beyond = self.inward(&line.node, beyond, None, under);
                    (beyond, walks)
                };
                let mut kept = Vec::new();
                let mut any = Vec::new();
                for (kind, walk, has) in walks {
                    let pairs = self.raw("kept", kind.kept(&walk, &beyond.survivors));
                    any.push(kind.near_has_pair(&pairs));
                    kept.push(WalkRead {
                        kind,
                        kept: pairs,
                        walk,
                        has,
                    });
                }
                tests.push(format!("({})", any.join(" OR ")));
                lines.push((
                    line.edge,
                    line.beyond_is_child,
                    LineRead::Walked(kept),
                    beyond,
                ));
            }
        }
        let all: Vec<String> = tests.iter().chain(&antijoins).cloned().collect();
        let mut known = None;
        let survivors = if all.is_empty() {
            candidates.clone()
        } else if under.odd {
            // Under an odd number of `no` a row no line could ask counts as
            // present: one whose SYMBOL has no body anywhere the request sees
            // (a row without a body whose symbol has one is simply not
            // asked).  The rows that possibly pass; and those known to.
            let bodied = self.bodied(&candidates);
            known = Some(self.raw(
                "known",
                format!(
                    "SELECT {ROW_OF_C} FROM {candidates} c WHERE {} AND ({})",
                    bodied.hashed("c.symbol", "symbol"),
                    all.join(" AND ")
                ),
            ));
            self.raw(
                "survivors",
                format!(
                    "SELECT {ROW_OF_C} FROM {candidates} c WHERE NOT {} OR ({})",
                    bodied.hashed("c.symbol", "symbol"),
                    all.join(" AND ")
                ),
            )
        } else {
            self.raw(
                "survivors",
                format!(
                    "SELECT {ROW_OF_C} FROM {candidates} c WHERE {}",
                    all.join(" AND ")
                ),
            )
        };
        // The facts of an empty core are of its own lines; a statement under
        // `no` is no statement of the core's answer.
        if !under.no {
            self.ask_facts(node, &candidates, &survivors, &tests, &antijoins);
        }
        // What each antijoin found of these rows, in symbols; a symbol is
        // left out when none of its rows survives.
        for count in counts {
            let left_out = if count.left_out {
                format!(" AND c.symbol NOT IN (SELECT s.symbol FROM {survivors} s)")
            } else {
                String::new()
            };
            self.undecided.push((
                count.tag,
                format!(
                    "SELECT count(DISTINCT c.symbol) FROM {} c WHERE {}{left_out}",
                    count.rows, count.condition
                ),
            ));
        }
        Inward {
            tag: node.tag,
            by_symbol: node.by_symbol,
            survivors,
            given,
            childless: node.childless,
            lines,
            known,
        }
    }

    /// THE ANTIJOIN (`DECISIONS.md` §4j, `no`; roadmap unit NO2): the test
    /// on a row `c` of `candidates` (the rows of `node`, the parent) that
    /// `line`, a line to a child written with `no`, keeps it.  The row is
    /// kept when it starts a line selecting its parent (its column `body`,
    /// said of its symbol where the parent says `symbol`) and no line the
    /// child's word admits runs from a place of its thing to a survivor of
    /// the child; `positive`: the tests of the parent's lines read before it
    /// (what the counts below are taken over).
    ///
    /// The child and its subtree are read as a required child's are, with
    /// the sense of the line inverted, and nothing else: DRIVEN FROM THE
    /// PARENT.  A child read whole by itself (its probe resolved it) is a
    /// test of the parent's rows, [`relates`] (read from the smaller side,
    /// never cut); otherwise it is walked to from the parent's candidates
    /// and its survivors are those its own lines keep, each line as a
    /// required child's.  It is never read by itself.  Its subtree lies
    /// under one more `no` ([`Under::beyond`]): what its lines could not
    /// ask counts as present under an odd number, and a reference that
    /// states no role counts where [`Under::widens`] says.
    ///
    /// UNDECIDED, NEVER KEPT.  A walk or a drive of the child's subtree
    /// that ran past its budget may have dropped the line that would remove
    /// a parent: every row it would keep is then undecided, and is dropped
    /// (the step's count cuts the read, so the answer says "at least").
    ///
    /// WHAT IT FOUND, COUNTED (units NO2, NO3; [`Tested`]): returned with
    /// the test, the counts the read makes of the parent's rows, in
    /// symbols, once the parent's survivors are known ([`Steps::inward`]):
    /// those asked, those kept, and of those left out the undecided ones,
    /// those left out only by a reference that states no role (read again
    /// by the word's own test from the rows left out alone), and, where the
    /// child has braces, those left out with no line to a survivor KNOWN to
    /// pass (one whose symbol has a body, [`Inward::known`]).
    fn antijoin(
        &mut self,
        node: &CoreNode,
        candidates: &RelationName,
        positive: &[String],
        line: &CoreLine,
        under: Under,
    ) -> (String, Vec<AntijoinCount>) {
        let below = under.beyond(true);
        // A line decided on the pair (unit PA2): under an even number of
        // `no` above the parent, what may be true of a pair counts as
        // present; under an odd number only what is known.
        let pair = line.pair.clone().map(|nf| {
            crate::db_diesel::pair_verdict::PairTest::new(
                nf,
                crate::db_diesel::pair_verdict::PairKeep::of_sign(under.widens(true)),
            )
        });
        let widened = under.widens(true)
            && match &pair {
                Some(pair) => pair.nf.asks_a_role(),
                None => line
                    .edge
                    .refs()
                    .is_some_and(|t| t.roles() != crate::roles::Roles::NONE),
            };
        let edge = if widened {
            unknown_counts(line.edge)
        } else {
            line.edge
        };
        let first = self.walked.len();
        let body = fragments::has_body_column("c");
        let vis = self.vis;
        // The test "a line runs from the row's thing", and how to read it
        // again by the word's own test from other rows.
        enum Read {
            Given(Inward),
            Walked(Inward, Vec<(PairKind, RelationName, bool)>),
        }
        let read = if line.node.given.is_some() && pair.is_some() {
            // Walked from the parent's rows, as a required line decided on
            // the pair to rows read whole ([`Self::inward`]).
            let (own, given) = self.own_candidates(&line.node);
            let beyond = self.inward(&line.node, own, given, below);
            let pair = pair.as_ref().expect("a line decided on the pair");
            if pair.two_tables() {
                self.drove.push((line.node.tag, PairDrove::Child));
            }
            let walks = self.lines_between(
                line.node.tag,
                candidates,
                &beyond.survivors,
                line.node.by_symbol,
                edge,
                pair,
            );
            Read::Walked(beyond, walks)
        } else if line.node.given.is_some() {
            let by_words = line.node.by_words
                && line.node.beyond.is_empty()
                && line.node.given.as_ref().is_some_and(|ids| {
                    let n = ids.len();
                    u64::try_from(n).is_ok_and(|n| n <= self.budgets.extent_walk)
                        && node.given.as_ref().is_none_or(|near| near.len() <= n)
                });
            #[cfg(test)]
            let by_words = by_words && self.side != GivenSide::Ids;
            let (beyond, given) = if by_words {
                self.words_candidates(&line.node, candidates, node.by_symbol, edge, true)
            } else {
                self.own_candidates(&line.node)
            };
            Read::Given(self.inward(&line.node, beyond, given, below))
        } else {
            let (beyond, walks) = self.walked_candidates(
                &line.node,
                candidates,
                node.by_symbol,
                edge,
                true,
                pair.as_ref(),
            );
            Read::Walked(self.inward(&line.node, beyond, None, below), walks)
        };
        let test = match &read {
            Read::Given(beyond) => {
                let prefix = self.name("antijoin");
                let (steps, test, _) = relates(
                    &beyond.survivors,
                    beyond.by_symbol,
                    false,
                    edge,
                    &prefix,
                    candidates,
                    vis,
                );
                self.relations.extend(steps);
                test
            }
            Read::Walked(beyond, walks) => {
                let any: Vec<String> = walks
                    .iter()
                    .map(|(kind, walk, _)| {
                        let pairs = self.raw("antijoin_kept", kind.kept(walk, &beyond.survivors));
                        kind.near_has_pair(&pairs)
                    })
                    .collect();
                format!("({})", any.join(" OR "))
            }
        };
        // Every bounded step of the child's subtree: one past its budget
        // leaves every row the test would keep undecided.
        let mut stopped: Vec<String> = self.walked[first..]
            .iter()
            .map(|(_, arm, step)| {
                format!(
                    "(SELECT count(*) FROM {step}) > {}",
                    bound(arm.budget(&self.budgets))
                )
            })
            .collect();
        // A CUT SOURCE in the child's subtree (`DECISIONS.md` §4j, "unknown
        // inside `no` is never a yes"): its rows are a lower bound, so the
        // absence of a row from them is unknown.  Each `no` line turns a
        // lower bound into an upper one and back; a statement under an even
        // number of `no` (this parent, `!under.odd`) must hold only what is
        // sure, one under an odd number what is possible (the reference
        // evaluator's two bounds).  So, for a parent under an even number:
        // a cut source in the child's own part (no further `no` between)
        // makes the child's survivors a lower bound, and every row the test
        // would KEEP is undecided; one beyond a further `no` line makes them
        // an upper bound (that line keeps what it cannot rule out), and
        // every row the test DROPS is undecided.  Undecided rows are dropped,
        // counted ([`Tested::Budget`]), and cut the read (a mark of tag 0).
        // Under an odd number the bound is the one that statement holds, and
        // nothing is undecided.
        let (cut_own, cut_deeper) = if under.odd {
            (false, false)
        } else {
            cut_sources(&line.node)
        };
        if cut_own {
            stopped.push("true".to_string());
        }
        let cut = if stopped.is_empty() {
            "false".to_string()
        } else {
            format!("({})", stopped.join(" OR "))
        };
        let before: Vec<&str> = std::iter::once(body.as_str())
            .chain(positive.iter().map(String::as_str))
            .collect();
        let before = before.join(" AND ");
        if cut_own {
            self.marks.push((
                0,
                format!("EXISTS (SELECT 1 FROM {candidates} c WHERE {before} AND NOT {test})"),
            ));
        }
        if cut_deeper {
            self.marks.push((
                0,
                format!("EXISTS (SELECT 1 FROM {candidates} c WHERE {before} AND {test})"),
            ));
        }
        let child = line.node.tag;
        let count =
            |why: Tested, rows: &RelationName, condition: String, left_out: bool| AntijoinCount {
                tag: why.tag(node.tag, child),
                rows: rows.clone(),
                condition,
                left_out,
            };
        let mut counts = vec![
            count(Tested::Asked, candidates, before.clone(), false),
            count(
                Tested::Kept,
                candidates,
                format!("{before} AND NOT {test} AND NOT {cut}"),
                false,
            ),
        ];
        if !stopped.is_empty() {
            counts.push(count(
                Tested::Budget,
                candidates,
                format!("{before} AND NOT {test} AND {cut}"),
                true,
            ));
        }
        if cut_deeper {
            counts.push(count(
                Tested::Budget,
                candidates,
                format!("{before} AND {test} AND NOT {cut}"),
                true,
            ));
        }
        // Where the child's survivors are not all known to pass.
        let known = match &read {
            Read::Given(beyond) | Read::Walked(beyond, _) => beyond.known.clone(),
        };
        if widened || known.is_some() {
            // The rows the line removes, read again by the word's own test:
            // those it no longer reaches were removed by a reference that
            // states no role alone; those it reaches only at survivors not
            // known to pass, by what could not be asked.
            let dropped = self.raw(
                "antijoin_dropped",
                format!(
                    "SELECT {ROW_OF_C} FROM {candidates} c WHERE {before} AND {test} AND NOT {cut}"
                ),
            );
            // The test of the rows left out against `survivors`: by the
            // word's own test (`strict`), or as the line read them.
            let again = |steps: &mut Self, survivors: &RelationName, strict: bool| -> String {
                let strict = strict && widened;
                match &read {
                    Read::Given(beyond) => {
                        let prefix = steps.name("antijoin_stated");
                        let (relations, test, _) = relates(
                            survivors,
                            beyond.by_symbol,
                            false,
                            if strict { line.edge } else { edge },
                            &prefix,
                            &dropped,
                            vis,
                        );
                        steps.relations.extend(relations);
                        test
                    }
                    Read::Walked(_, walks) => {
                        let mut any: Vec<String> = Vec::new();
                        for (kind, walk, has) in walks {
                            let judged = steps
                                .judged_from
                                .get(&walk.to_string())
                                .map(|j| (j.tag, j.from.clone()));
                            let walk = if !strict {
                                walk.clone()
                            } else if let (Some(pair), Some((tag, from))) = (&pair, judged) {
                                // A line decided on the pair: its walk
                                // judged again by what is known true.
                                let sure = crate::db_diesel::pair_verdict::PairTest::new(
                                    pair.nf.clone(),
                                    crate::db_diesel::pair_verdict::PairKeep::Sure,
                                );
                                let again = match from {
                                    JudgedFrom::One {
                                        walk,
                                        counted,
                                        budget,
                                        down,
                                    } => steps.judged(tag, &walk, &counted, budget, down, &sure),
                                    JudgedFrom::Two {
                                        referred,
                                        held,
                                        counted,
                                        held_side,
                                    } => {
                                        let (r, h) =
                                            steps.judged_two(tag, &referred, &held, counted, &sure);
                                        if held_side {
                                            h
                                        } else {
                                            r
                                        }
                                    }
                                };
                                // The same pairs, judged once more: counted
                                // once, where the line read them.
                                steps.pairs.pop();
                                again
                            } else if *has {
                                walk.clone()
                            } else {
                                let refs = line.edge.refs().expect("a word that asks roles");
                                let name = steps.name("antijoin_stated_walk");
                                steps.push(
                                    Relation::new(
                                        name,
                                        references_in::walk_referred_pairs(
                                            &InstanceSet::Of(dropped.clone()),
                                            refs,
                                            node.by_symbol,
                                            false,
                                            vis,
                                        ),
                                    )
                                    .counted(bound(steps.budgets.extent_walk)),
                                )
                            };
                            let pairs = steps.raw("antijoin_stated", kind.kept(&walk, survivors));
                            any.push(kind.near_has_pair(&pairs));
                        }
                        format!("({})", any.join(" OR "))
                    }
                }
            };
            if widened {
                let survivors = match &read {
                    Read::Given(beyond) | Read::Walked(beyond, _) => beyond.survivors.clone(),
                };
                let strict = again(self, &survivors, true);
                counts.push(count(
                    Tested::Unstated,
                    &dropped,
                    format!("NOT {strict}"),
                    true,
                ));
            }
            if let Some(known) = known {
                let strict = again(self, &known, false);
                counts.push(count(
                    Tested::Unknown,
                    &dropped,
                    format!("NOT {strict}"),
                    true,
                ));
            }
        }
        (format!("({body} AND NOT {test} AND NOT {cut})"), counts)
    }

    /// THE FACTS OF AN EMPTY CORE (unit A5c) about `node`, whose
    /// `candidates` and `survivors` are steps of this read and whose lines
    /// beyond have the `tests` (one per line, in order): asked of every
    /// statement with a line beyond it, the smallest set the engine's rule
    /// reads (`askld::statement::compiled::emptiness_note`).  A leaf is
    /// asked nothing (its survivors are its candidates and the rule needs
    /// neither); one line's "alone" is the survivors' fact and its
    /// "others" the candidates', two lines' "others" each the other's
    /// "alone", so neither is asked again.
    ///
    /// A statement with a `no` child (`antijoins`, the antijoins' tests) has
    /// a test besides its lines: neither fact of a line is its survivors'
    /// or its candidates' then, so each line's "alone" and "others" are
    /// asked, the antijoins among the others ([`CoreFacts::alone`]).
    fn ask_facts(
        &mut self,
        node: &CoreNode,
        candidates: &RelationName,
        survivors: &RelationName,
        tests: &[String],
        antijoins: &[String],
    ) {
        if tests.is_empty() {
            return;
        }
        if !antijoins.is_empty() {
            let tag = node.tag;
            self.facts.push((
                CoreFact::Reaches(tag),
                format!("EXISTS (SELECT 1 FROM {candidates})"),
            ));
            if tag != self.root {
                self.facts.push((
                    CoreFact::Holds(tag),
                    format!("EXISTS (SELECT 1 FROM {survivors})"),
                ));
            }
            for (line, test) in tests.iter().enumerate() {
                self.facts.push((
                    CoreFact::Alone(tag, line),
                    format!("EXISTS (SELECT 1 FROM {candidates} c WHERE {test})"),
                ));
                let others: Vec<&str> = tests
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != line)
                    .map(|(_, t)| t.as_str())
                    .chain(antijoins.iter().map(String::as_str))
                    .collect();
                self.facts.push((
                    CoreFact::Others(tag, line),
                    format!(
                        "EXISTS (SELECT 1 FROM {candidates} c WHERE {})",
                        others.join(" AND ")
                    ),
                ));
            }
            return;
        }
        let tag = node.tag;
        self.facts.push((
            CoreFact::Reaches(tag),
            format!("EXISTS (SELECT 1 FROM {candidates})"),
        ));
        if tag != self.root {
            self.facts.push((
                CoreFact::Holds(tag),
                format!("EXISTS (SELECT 1 FROM {survivors})"),
            ));
        }
        if tests.len() >= 2 {
            for (line, test) in tests.iter().enumerate() {
                self.facts.push((
                    CoreFact::Alone(tag, line),
                    format!("EXISTS (SELECT 1 FROM {candidates} c WHERE {test})"),
                ));
            }
        }
        if tests.len() >= 3 {
            for line in 0..tests.len() {
                let others: Vec<&str> = tests
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != line)
                    .map(|(_, t)| t.as_str())
                    .collect();
                self.facts.push((
                    CoreFact::Others(tag, line),
                    format!(
                        "EXISTS (SELECT 1 FROM {candidates} c WHERE {})",
                        others.join(" AND ")
                    ),
                ));
            }
        }
    }

    /// A LEAF TESTED PER ROW (unit A4f): the THINGS of `rows` (the
    /// candidates of a statement given by id) of which some row relates
    /// along `edge` to some row of `leaf`, decided per row under `bounds`,
    /// as a step of `(symbol, thing)`: a place of a container that relates
    /// relates its thing.  And the rows a hit decided, as a step of `id`:
    /// the rows that witness the line (unit W1).  A row left undecided cuts
    /// the read (a mark of tag 0) when no row of its thing was decided, or
    /// when it is a place of a container (it may witness the line, and only
    /// the witnesses are kept).  See the module doc for the two rounds.
    fn tested_line(
        &mut self,
        leaf: &CoreNode,
        rows: &RelationName,
        edge: Edge,
        bounds: LeafTest,
    ) -> (RelationName, RelationName) {
        let vis = self.vis;
        let k = bounds.per_row;
        let total = bounds.total;
        // The line selects its parent (unit BE): a row without a body starts
        // no line, so it is not tested, and no hit decides it.
        let body = fragments::has_body_column("c");
        // ROUND 1, containment: each row's first k+1 held instances, the
        // first hit deciding.
        let held = if edge.has() {
            let name = self.name("tested_held");
            let held = relation::Spliced::new()
                .sql(format!(
                    "SELECT {ROW_OF_C}, h.held AS held, h.held_read AS held_read \
                     FROM {rows} c CROSS JOIN LATERAL "
                ))
                .part(containment::held_prefix_test(
                    k,
                    leaf_hit(leaf, vis),
                    leaf.by_symbol.then(|| {
                        Box::new(self.rows_of(leaf).filter(diesel::dsl::sql::<
                            diesel::sql_types::Bool,
                        >(
                            "symbols.id = g.symbol"
                        )))
                            as Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>
                    }),
                    vis,
                ))
                .sql(format!(" h WHERE {body}"));
            Some(self.push(Relation::new(name, held)))
        } else {
            None
        };
        let near = held.clone().unwrap_or_else(|| rows.clone());
        let held_cols = if held.is_some() {
            "c.held AS held, c.held_read AS held_read"
        } else {
            "0 AS held, 0::bigint AS held_read"
        };
        // ROUND 1, the references: each row's first k+1 references (of the
        // rows containment did not decide), their symbols tested once each.
        let tested = match edge.refs() {
            Some(test) => {
                let name = self.name("tested_pairs");
                // Without a held arm the rows are `rows`, and a row
                // without a body is read here no further.
                let gate = if held.is_some() {
                    "c.held <> 1".to_string()
                } else {
                    body.clone()
                };
                let pairs = self.push(Relation::new(
                    name,
                    references_in::prefix_pairs_from_rows(&near, &gate, k, test, vis),
                ));
                let hits = self.symbols_of_leaf("tested_hits", leaf, &pairs);
                let counts = self.raw(
                    "tested_counts",
                    format!("SELECT near AS id, count(*) AS n FROM {pairs} GROUP BY near"),
                );
                self.raw(
                    "tested",
                    format!(
                        "SELECT {ROW_OF_C}, {held_cols}, \
                         CASE WHEN {held_yes} THEN 0 WHEN c.id IN (SELECT id FROM {hits}) THEN 1 \
                         WHEN coalesce(n.n, 0) <= {k} THEN 0 ELSE -1 END AS refs, \
                         coalesce(n.n, 0) AS refs_read \
                         FROM {near} c LEFT JOIN {counts} n ON n.id = c.id WHERE {body}",
                        held_yes = if held.is_some() { "c.held = 1" } else { "false" },
                    ),
                )
            }
            None => self.raw(
                "tested",
                format!("SELECT {ROW_OF_C}, {held_cols}, 0 AS refs, 0::bigint AS refs_read FROM {near} c"),
            ),
        };
        // ROUND 2: what the rows round 1 DECIDED on an arm did not read of
        // that arm's budget is given to the rows it left undecided there:
        // their rows on the arm are COUNTED to it first (no predicate, so a
        // read of the index alone), and walked together, from their start,
        // only when they fit it; otherwise they stay undecided.  Not what
        // all of round 1 read: the prefixes of the undecided rows are read
        // again, and charged to round 1 they would cut a test whose walk
        // fits the budget (`dir("/linux/sound/soc/codecs") { some mod }`:
        // 213,754 references in round 1, 189 rows undecided whose
        // references, prefixes included, are more than the 286,246 left;
        // the walk of all 716 rows fits 500,000).  So a test is cut only
        // where the line's walk would be: the undecided rows' rows are at
        // most the walk's less what the decided rows read.  And not walked
        // past the budget to learn it: where they do not fit (the line's
        // walk is past its budget), the count stops at what is left, and
        // the walk, which tests each row against the leaf, is not made
        // (`dir(".../asic_reg/dcn") { some mod }`: 435,228 held instances
        // walked to the budget took the read from 0.73 to 1.55 s).
        let left = |arm: &str, other: &str| {
            format!(
                "greatest({total} - (SELECT coalesce(sum({arm}_read), 0) FROM {tested} \
                 WHERE NOT ({arm} = -1 AND {other} <> 1)), 0)"
            )
        };
        let open = "c.held <> 1 AND c.refs <> 1";
        let mut yes = vec![format!(
            "SELECT c.id AS id FROM {tested} c WHERE c.held = 1 OR c.refs = 1"
        )];
        let mut undecided = Vec::new();
        if edge.has() {
            let rows_open = self.raw(
                "open_held",
                format!("SELECT {ROW_OF_C} FROM {tested} c WHERE c.held = -1 AND {open}"),
            );
            let left = left("held", "refs");
            let name = self.name("count_held");
            let counted = self.push(Relation::new(
                name,
                relation::Spliced::new()
                    .sql("SELECT count(*) AS n FROM (")
                    .part(containment::held_count_from_rows(&rows_open, vis))
                    .sql(format!(" LIMIT {left} + 1) x")),
            ));
            let fits = format!("(SELECT n FROM {counted}) <= {left}");
            // The held instances, each tested once against the leaf: the
            // instance itself, or, where the leaf says `symbol`, its symbol
            // (`DECISIONS.md` §4h: a containment row reaches the held
            // instance).
            let name = self.name("second_held");
            let body = relation::Spliced::new()
                .part(containment::has_pairs_from_rows(
                    &rows_open,
                    true,
                    leaf.by_symbol,
                    vis,
                ))
                .sql(format!(" AND {fits} LIMIT {left} + 1"));
            let second = self.push(Relation::new(name, body));
            let hits = if leaf.by_symbol {
                self.symbols_of_leaf("second_held_hits", leaf, &second)
            } else {
                self.instances_of_leaf("second_held_hits", leaf, &second)
            };
            yes.push(format!("SELECT id FROM {hits}"));
            undecided.push(format!("(c.held = -1 AND NOT {fits})"));
        }
        if let Some(test) = edge.refs() {
            let rows_open = self.raw(
                "open_refs",
                format!("SELECT {ROW_OF_C} FROM {tested} c WHERE c.refs = -1 AND {open}"),
            );
            let left = left("refs", "held");
            let name = self.name("count_refs");
            let counted = self.push(Relation::new(
                name,
                relation::Spliced::new()
                    .sql("SELECT count(*) AS n FROM (")
                    .part(references_in::walk_referred_pairs(
                        &InstanceSet::Of(rows_open.clone()),
                        test,
                        false,
                        false,
                        vis,
                    ))
                    .sql(format!(" LIMIT {left} + 1) x")),
            ));
            let fits = format!("(SELECT n FROM {counted}) <= {left}");
            let name = self.name("second_refs");
            let body = relation::Spliced::new()
                .part(references_in::walk_referred_pairs(
                    &InstanceSet::Of(rows_open),
                    test,
                    false,
                    false,
                    vis,
                ))
                .sql(format!(" AND {fits} LIMIT {left} + 1"));
            let second = self.push(Relation::new(name, body));
            let hits = self.symbols_of_leaf("second_hits", leaf, &second);
            yes.push(format!("SELECT id FROM {hits}"));
            undecided.push(format!("(c.refs = -1 AND NOT {fits})"));
        }
        let hits = self.raw(
            "tested_yes",
            yes.iter()
                .map(|arm| format!("({arm})"))
                .collect::<Vec<_>>()
                .join(" UNION "),
        );
        let decided = self.raw(
            "decided",
            format!(
                "SELECT DISTINCT c.symbol AS symbol, c.thing AS thing FROM {tested} c WHERE {}",
                hits.hashed("c.id", "id")
            ),
        );
        // A row neither side decided, of a thing no row decided, or a place
        // of a container: dropped, and the core is a lower bound.
        self.marks.push((
            0,
            format!(
                "EXISTS (SELECT 1 FROM {tested} c WHERE {open} AND \
                 (c.thing = 0 OR (c.symbol, c.thing) NOT IN (SELECT symbol, thing FROM {decided})) \
                 AND ({}))",
                undecided.join(" OR ")
            ),
        ));
        (decided, hits)
    }

    /// The `near` rows of the pairs `pairs` (`near`, `symbol`) whose symbol
    /// is one of `leaf`'s, as `id`: each distinct symbol tested once against
    /// the leaf's rows ([`Self::rows_of`]).
    fn symbols_of_leaf(
        &mut self,
        what: &str,
        leaf: &CoreNode,
        pairs: &RelationName,
    ) -> RelationName {
        // The matching symbols are a step of their own: as an `IN` over the
        // pairs, the planner tested them again for every pair (383,670
        // times, 722 ms, `mod("amdgpu") { some mod }`'s second round).
        // Each distinct symbol is looked up by its key, one row at most
        // (`LATERAL … LIMIT 1`): no index on the leaf's own words competes
        // with the drive from the pairs (unit Q3), and the pairs are then
        // tested against the step by a hash.
        let name = self.name(&format!("{what}_symbols"));
        let leaf_rows = self
            .rows_of(leaf)
            .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "symbols.id = d.symbol",
            ));
        let symbols = self.push(Relation::new(
            name,
            relation::Spliced::new()
                .sql(format!(
                    "SELECT d.symbol AS symbol FROM (SELECT DISTINCT symbol FROM {pairs}) d \
                     CROSS JOIN LATERAL ("
                ))
                .part(leaf_rows)
                .sql(" LIMIT 1) hit"),
        ));
        self.raw(
            what,
            format!(
                "SELECT DISTINCT p.near AS id FROM {pairs} p WHERE {}",
                symbols.hashed("p.symbol", "symbol")
            ),
        )
    }

    /// The `near` rows of the pairs `pairs` (`near`, `symbol`, `id`, a walk
    /// along containment) whose held instance is a row of `leaf`, as `id`
    /// (`DECISIONS.md` §4h: a containment row reaches the held instance):
    /// each distinct held instance looked up once by its key among the
    /// leaf's rows ([`Self::rows_of`]), as [`Self::symbols_of_leaf`] does by
    /// symbol.
    fn instances_of_leaf(
        &mut self,
        what: &str,
        leaf: &CoreNode,
        pairs: &RelationName,
    ) -> RelationName {
        let name = self.name(&format!("{what}_instances"));
        let leaf_rows = self
            .rows_of(leaf)
            .filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
                "symbol_instances.id = d.id",
            ));
        let instances = self.push(Relation::new(
            name,
            relation::Spliced::new()
                .sql(format!(
                    "SELECT d.id AS id FROM (SELECT DISTINCT id FROM {pairs}) d \
                     CROSS JOIN LATERAL ("
                ))
                .part(leaf_rows)
                .sql(" LIMIT 1) hit"),
        ));
        self.raw(
            what,
            format!(
                "SELECT DISTINCT p.near AS id FROM {pairs} p WHERE {}",
                instances.hashed("p.id", "id")
            ),
        )
    }

    /// BACK OUT, a tested leaf (unit A4f): its rows streamed from `out`
    /// (the rows kept of the nearer statement) to the read cap: the leaf's
    /// rows the outermost of them hold (each held instance is reached from
    /// one; `DECISIONS.md` §4h: the held instance, or, where the leaf says
    /// `symbol`, every row of its symbol) and every row of a symbol any of
    /// them refers to, each arm and its drive bounded by the extent budget,
    /// the stream kept to the read cap as any statement's rows
    /// ([`Self::kept_to_cap`]).  A leaf that says `symbol` is driven once
    /// from the union of the two arms' symbols; otherwise the held arm is
    /// driven by its things ([`Self::driven_things`]) and the referred arm by
    /// its symbols, their union one step.  A stream cut by its budget cuts
    /// the leaf alone (a negative mark).
    ///
    /// What the leaf keeps (unit W1, point 3): with no children, the rows
    /// a kept row of the parent holds (the held arm's instances) and every
    /// row of a symbol a kept row refers to (the referred arm's); with
    /// children (optional ones: none is in the core), every row streamed.
    fn tested_out(&mut self, leaf: &CoreNode, edge: Edge, out: &RelationName) -> RelationName {
        let vis = self.vis;
        let budget = bound(self.budgets.extent_walk);
        let mut walks = Vec::new();
        let mut held_walk = None;
        let mut referred_walk = None;
        let mut witnessed = Vec::new();
        if edge.has() {
            let outermost = self.raw(
                "outermost",
                format!(
                    "SELECT {ROW_OF_C} FROM {out} c WHERE NOT EXISTS (SELECT 1 FROM {out} d \
                     WHERE d.object_id = c.object_id AND {})",
                    crate::db_diesel::fragments::contains("d", "c")
                ),
            );
            let name = self.name("stream_held");
            let body = relation::Spliced::new()
                .part(containment::has_pairs_from_rows(
                    &outermost,
                    true,
                    leaf.by_symbol,
                    vis,
                ))
                .sql(format!(" LIMIT {}", budget + 1));
            let held = self.push(Relation::new(name, body));
            witnessed.push(held.hashed("c.id", "id"));
            walks.push(held.clone());
            held_walk = Some(held);
        }
        if let Some(test) = edge.refs() {
            let name = self.name("stream_referred");
            let body = relation::Spliced::new()
                .part(references_in::walk_referred_pairs(
                    &InstanceSet::Of(out.clone()),
                    test,
                    false,
                    false,
                    vis,
                ))
                .sql(format!(" LIMIT {}", budget + 1));
            let referred = self.push(Relation::new(name, body));
            witnessed.push(referred.hashed("c.symbol", "symbol"));
            walks.push(referred.clone());
            referred_walk = Some(referred);
        }
        let mut drives = Vec::new();
        let stream = if leaf.by_symbol || held_walk.is_none() {
            let stream = self.driven(None, leaf, &walks, None);
            drives.push(stream.clone());
            stream
        } else {
            let mut arms: Vec<Box<dyn diesel::query_builder::QueryFragment<Pg> + Send>> =
                Vec::new();
            if let Some(referred) = &referred_walk {
                let rows = self.driven(None, leaf, std::slice::from_ref(referred), None);
                arms.push(Self::rows_from(&rows));
                drives.push(rows);
            }
            let held = held_walk.clone().expect("a held arm");
            for rows in self.driven_things(None, leaf, &held, None) {
                arms.push(Self::rows_from(&rows));
                drives.push(rows);
            }
            let name = self.name("stream");
            self.push(Relation::new(name, relation::UnionOf::new(arms)))
        };
        let past: Vec<String> = walks
            .iter()
            .chain(drives.iter())
            .map(|w| format!("(SELECT count(*) FROM {w}) > {budget}"))
            .collect();
        self.marks.push((-(leaf.tag as i64), past.join(" OR ")));
        // Kept to the read cap as any statement's rows are: the rows of at
        // most `cap + 1` symbols (unit U2), of a leaf with no children the
        // rows that witness the line (unit W1).
        let test = (leaf.childless && edge.has())
            .then(|| self.or_every_row_of_the_rest(&stream, witnessed));
        self.kept_to_cap(leaf.tag as i64, &stream, test)
    }

    /// BACK OUT: the rows kept of each statement beyond `near`, whose rows
    /// kept are `out`: its survivors that pair with (or pass the test
    /// against) them, kept to the read cap ([`Self::kept_to_cap`]: the rows
    /// of at most `cap + 1` symbols).  Pushes `(tag, out)` in pre-order.
    fn outward(&mut self, near: Inward, out: RelationName, kept: &mut Vec<(usize, RelationName)>) {
        kept.push((near.tag, out.clone()));
        let near_by_symbol = near.by_symbol;
        for (edge, beyond_is_child, read, beyond) in near.lines {
            if let LineRead::Tested(leaf, _) = &read {
                let leaf_out = self.tested_out(leaf, edge, &out);
                kept.push((beyond.tag, leaf_out));
                continue;
            }
            let mut toward_rows = Vec::new();
            let test = match &read {
                LineRead::Tested(..) => unreachable!("streamed above"),
                LineRead::Walked(walks) => {
                    let any: Vec<String> = walks
                        .iter()
                        .map(|w| w.kind.far_pairs_with(&w.kept, &out))
                        .collect();
                    format!("({})", any.join(" OR "))
                }
                LineRead::Given(_) => {
                    // The near statement is the parent when the one beyond
                    // is its child.
                    let prefix = self.name("test");
                    let (steps, test, rows) = relates(
                        &out,
                        near_by_symbol,
                        beyond_is_child,
                        edge,
                        &prefix,
                        &beyond.survivors,
                        self.vis,
                    );
                    self.relations.extend(steps);
                    toward_rows = rows;
                    test
                }
            };
            // What it keeps of them (unit W1).
            let toward = Toward {
                edge,
                near_is_parent: beyond_is_child,
                out: &out,
                read: &read,
                rows: &toward_rows,
            };
            let test = match self.kept_test(&beyond, Some(toward)) {
                Some(kept) => format!("{test} AND {kept}"),
                None => test,
            };
            let beyond_out =
                self.kept_to_cap(beyond.tag as i64, &beyond.survivors.clone(), Some(test));
            self.outward(beyond, beyond_out, kept);
        }
    }

    /// WHAT A STATEMENT KEEPS (unit W1; `DECISIONS.md` §4g, 2026-12-11: a
    /// statement keeps the rows that witness its lines), as a condition on
    /// a row `c` of its survivors, `None` when it keeps them all.  Every line
    /// of a core is required, so every line here narrows.  `toward_root`:
    /// the line to the neighbour toward the root ([`Toward`]).
    ///
    /// The witnesses are read from what the line's read already holds, so
    /// nothing is read again: a walk's rows name the near and the far row
    /// of each pair, a test of a parent's rows against a child read whole
    /// keeps the rows that relate, by id ([`relates`]), and a tested leaf's
    /// rows decided by a hit are a step.  Only a leaf reached by a line
    /// read as a test is tested here, against its parent's rows
    /// ([`containment::held_by_test`], [`references_in::lateral_test`]).
    ///
    /// 1. A line to a CHILD: a row is kept when its own interval relates to
    ///    a symbol of the child, the union over the child lines.  A row that
    ///    is its own thing relates as its thing does; a place of a container
    ///    (`thing = 0`) is kept when it is the near row of a pair whose far
    ///    symbol is a survivor of the child (walked down from it), the far
    ///    row of a pair whose near symbol is a row kept of the child (walked
    ///    up to it), a row the test against the child kept, or a row a hit
    ///    decided.  Each such symbol relates to a kept thing of this one only
    ///    through a full match (the tree, as in the soundness argument).
    /// 2. Children and no line to one here (optional children, or a stage
    ///    that reads none): every row; given by ids, the rows given.
    /// 3. No children at all: the rows a kept parent row holds, and every
    ///    row of a symbol a kept parent row refers to (so nothing to test
    ///    where the word admits references only): the far row of a pair of
    ///    a walk down along containment from a kept row of the parent (its
    ///    rows kept, the neighbour toward the root), the near row of a pair
    ///    of a walk up whose far thing survives in the parent (beyond:
    ///    every such thing lies on a full match through this row); and
    ///    every row of a symbol none of whose rows is so kept.
    fn kept_test(&mut self, node: &Inward, toward_root: Option<Toward<'_>>) -> Option<String> {
        let mut witnesses: Vec<String> = Vec::new();
        let mut child_lines = 0;
        for (_, beyond_is_child, read, beyond) in &node.lines {
            if !*beyond_is_child {
                continue;
            }
            child_lines += 1;
            match read {
                LineRead::Tested(_, yes) => witnesses.push(yes.hashed("c.id", "id")),
                LineRead::Given(rows) => {
                    witnesses.extend(rows.iter().map(|r| r.hashed("c.id", "id")))
                }
                LineRead::Walked(walks) => {
                    for w in walks {
                        let PairKind::Down(key) = w.kind else {
                            unreachable!("a line to a child beyond is walked down")
                        };
                        let step = self.raw(
                            "witness",
                            format!(
                                "SELECT w.near AS id FROM {} w WHERE w.near_thing = 0 AND {}",
                                w.walk,
                                beyond
                                    .survivors
                                    .hashed(w.kind.child_of_walk(), key.columns())
                            ),
                        );
                        witnesses.push(step.hashed("c.id", "id"));
                    }
                }
            }
        }
        if let Some(t) = &toward_root {
            if !t.near_is_parent {
                child_lines += 1;
                match t.read {
                    LineRead::Walked(walks) => {
                        for w in walks {
                            let PairKind::Up(key) = w.kind else {
                                unreachable!("a line to a child toward the root is walked up")
                            };
                            let step = self.raw(
                                "witness",
                                format!(
                                    "SELECT w.id AS id FROM {} w WHERE w.thing = 0 AND {}",
                                    w.walk,
                                    t.out.hashed(w.kind.child_of_walk(), key.columns())
                                ),
                            );
                            witnesses.push(step.hashed("c.id", "id"));
                        }
                    }
                    _ => witnesses.extend(t.rows.iter().map(|r| r.hashed("c.id", "id"))),
                }
            }
        }
        if child_lines > 0 {
            let mut any = vec!["c.thing <> 0".to_string()];
            any.extend(witnesses);
            return Some(format!("({})", any.join(" OR ")));
        }
        let given = node.given.as_ref().map(|g| g.hashed("c.id", "id"));
        if !node.childless {
            return given;
        }
        // The line to the parent: toward the root, or beyond.
        let (edge, read, parent_rows, parent_near) = match &toward_root {
            Some(t) if t.near_is_parent => (t.edge, t.read, t.out.clone(), true),
            _ => match node.lines.iter().find(|(_, child, _, _)| !child) {
                Some((edge, _, read, beyond)) => (*edge, read, beyond.survivors.clone(), false),
                None => return given,
            },
        };
        if !edge.has() {
            return None;
        }
        let mut tests = Vec::new();
        match read {
            LineRead::Walked(walks) => {
                for w in walks {
                    let (col, key) = match (w.has, parent_near) {
                        (true, true) => ("w.id AS id", "(w.near_symbol, w.near_thing)"),
                        (false, true) => ("w.symbol AS symbol", "(w.near_symbol, w.near_thing)"),
                        (true, false) => ("w.near AS id", "(w.symbol, w.thing)"),
                        (false, false) => ("w.near_symbol AS symbol", "(w.symbol, w.thing)"),
                    };
                    let step = self.raw(
                        "witness",
                        format!(
                            "SELECT {col} FROM {} w WHERE {}",
                            w.walk,
                            parent_rows.hashed(key, "symbol, thing")
                        ),
                    );
                    tests.push(if w.has {
                        step.hashed("c.id", "id")
                    } else {
                        step.hashed("c.symbol", "symbol")
                    });
                }
            }
            _ => {
                let vis = self.vis;
                let name = self.name("witness_held_by");
                let held = self.push(Relation::new(
                    name,
                    containment::held_by_test(&node.survivors, &parent_rows),
                ));
                tests.push(held.hashed("c.id", "id"));
                if let Some(test) = edge.refs() {
                    let name = self.name("witness_referred");
                    let referred = self.push(Relation::new(
                        name,
                        references_in::lateral_test(&node.survivors, &parent_rows, test, vis),
                    ));
                    tests.push(referred.hashed("c.symbol", "symbol"));
                }
            }
        }
        Some(self.or_every_row_of_the_rest(&node.survivors, tests))
    }

    /// `tests` (conditions on a row `c` of `rows`: the rows that witness a
    /// statement's line to its parent), or a row of a symbol no row of which
    /// passes them: the line reached that symbol through an
    /// instance that is not one of the statement's rows (its rows are a
    /// layer's, or named by id); it keeps all its rows, so that the symbols a
    /// statement keeps are the symbols it matched.
    fn or_every_row_of_the_rest(&mut self, rows: &RelationName, tests: Vec<String>) -> String {
        let any = format!("({})", tests.join(" OR "));
        let witnessed = self.raw(
            "witnessed",
            format!("SELECT DISTINCT c.symbol AS symbol FROM {rows} c WHERE {any}"),
        );
        format!("({any} OR NOT {})", witnessed.hashed("c.symbol", "symbol"))
    }
}

/// A budget as the relation takes it.
fn bound(rows: u64) -> i64 {
    i64::try_from(rows).unwrap_or(i64::MAX - 1)
}

/// The outer query of a compiled read: `(statement tag, id)` rows.
pub(super) struct CoreOut {
    sql: String,
}

impl diesel::query_builder::QueryId for CoreOut {
    type QueryId = ();
    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::Query for CoreOut {
    type SqlType = (diesel::sql_types::BigInt, diesel::sql_types::BigInt);
}

impl diesel::query_builder::QueryFragment<Pg> for CoreOut {
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
    ) -> diesel::QueryResult<()> {
        out.push_sql(&self.sql);
        Ok(())
    }
}

impl CoreRead {
    /// The read as SQL under `vis`, each statement's rows read to `limit`.
    pub(super) fn render(&self, vis: &EphVisibility, limit: ReadLimit) -> With<CoreOut> {
        self.render_as(vis, limit, GivenSide::Decided)
    }

    /// [`Self::render`] with the form of a leaf whole by its words given
    /// (unit P1): [`GivenSide::Decided`] in the engine, forced in the tests.
    pub(super) fn render_as(
        &self,
        vis: &EphVisibility,
        limit: ReadLimit,
        side: GivenSide,
    ) -> With<CoreOut> {
        let mut steps = Steps {
            vis,
            side,
            budgets: self.budgets,
            cap: SymbolCap::of_limit(limit),
            relations: Vec::new(),
            next: 0,
            marks: Vec::new(),
            not_every_instance_read: Vec::new(),
            facts: Vec::new(),
            root: self.root.tag,
            below: Vec::new(),
            walked: Vec::new(),
            undecided: Vec::new(),
            pairs: Vec::new(),
            judged_from: HashMap::new(),
            drove: Vec::new(),
        };
        let (candidates, given) = steps.own_candidates(&self.root);
        let root = steps.inward(&self.root, candidates, given, Under::default());
        let kept = steps.kept_test(&root, None);
        let root_out = steps.kept_to_cap(root.tag as i64, &root.survivors.clone(), kept);
        let mut kept = Vec::new();
        steps.outward(root, root_out.clone(), &mut kept);
        // What survives below a statement walked to from its child, kept to
        // the read cap as a statement's rows are (unit U2), its own mark.
        let below: Vec<(usize, RelationName)> = std::mem::take(&mut steps.below)
            .into_iter()
            .map(|(tag, _, candidates)| {
                let out = steps.kept_to_cap(BELOW_TAG + tag as i64, &candidates, None);
                (tag, out)
            })
            .collect();
        // The facts, behind the gate: asked only when the root kept no row,
        // the gate first so that a core that is not empty reads none of them.
        let gate = format!("NOT EXISTS (SELECT 1 FROM {root_out})");
        let sql =
            kept.iter()
                .map(|(tag, out)| {
                    format!("(SELECT {tag}::bigint AS statement, c.id AS id FROM {out} c)")
                })
                .chain(below.iter().map(|(tag, out)| {
                    format!(
                        "(SELECT {}::bigint AS statement, c.id AS id FROM {out} c)",
                        BELOW_TAG + *tag as i64
                    )
                }))
                .chain(
                    steps.marks.iter().map(|(tag, when)| {
                        format!("(SELECT ({tag})::bigint, 0::bigint WHERE {when})")
                    }),
                )
                .chain(steps.not_every_instance_read.iter().map(|(tag, when)| {
                    format!(
                    "(SELECT ({tag})::bigint, ({NOT_EVERY_INSTANCE_READ})::bigint WHERE {when})"
                )
                }))
                .chain(steps.facts.iter().map(|(fact, when)| {
                    let (tag, code) = fact.row();
                    format!("(SELECT ({tag})::bigint, {code}::bigint WHERE {gate} AND {when})")
                }))
                // How many rows each bounded step walked (unit E8): its
                // count, once, where the overflow row counted it to compare
                // it with the budget; the engine compares it now.
                .chain(steps.walked.iter().map(|(tag, arm, step)| {
                    format!(
                        "(SELECT {}::bigint, count(*) FROM {step})",
                        WALKED_TAG + ARMS * *tag as i64 + arm.code()
                    )
                }))
                // What an antijoin could not decide, and what only an
                // unstated role removed (`no`): counted, for its notices.
                .chain(
                    steps
                        .undecided
                        .iter()
                        .map(|(tag, count)| format!("(SELECT {tag}::bigint, ({count}))")),
                )
                // What each grouped read decided (unit PA2): its pairs
                // true, unknown and false, counted over its own step.
                .chain(steps.pairs.iter().map(|(tag, verdicts)| {
                    let tag = PAIRS_TAG + 4 * *tag as i64;
                    format!(
                        "(SELECT {tag}::bigint + v.code, count(*) FROM (SELECT CASE \
                         WHEN verdict IS TRUE THEN 0 WHEN verdict IS NULL THEN 1 ELSE 2 END \
                         AS code FROM {verdicts}) v GROUP BY v.code)"
                    )
                }))
                // Which table drove each two-table line (unit TT1).
                .chain(steps.drove.iter().map(|(tag, drove)| {
                    let tag = PAIRS_TAG + 4 * *tag as i64 + 3;
                    format!("(SELECT {tag}::bigint, {}::bigint)", *drove as i64)
                }))
                .collect::<Vec<_>>()
                .join(" UNION ALL ");
        With::new(steps.relations, CoreOut { sql })
            .or_overflow_row(format!("0::bigint, {}::bigint", relation::PROBE_OVERFLOW))
    }

    /// The same read with the statement tagged `tag` standing for symbols
    /// ([`CoreNode::by_symbol`]): the core as it would be read with `symbol`
    /// written on that statement (`DECISIONS.md` §4h).  Every other node,
    /// its rows given or walked, its lines and their tests, is unchanged.
    pub fn with_symbol(&self, tag: usize) -> CoreRead {
        fn mark(node: &mut CoreNode, tag: usize) {
            if node.tag == tag {
                node.by_symbol = true;
            }
            for line in &mut node.beyond {
                mark(&mut line.node, tag);
            }
        }
        let mut read = self.clone();
        mark(&mut read.root, tag);
        read
    }

    /// The same read without the `no` line from the statement tagged
    /// `parent` to the one tagged `child` (an antijoin, [`CoreLine::negated`]):
    /// the core as it would be read were that line not tested.  Every other
    /// node and line is unchanged.
    pub fn without_no_line(&self, parent: usize, child: usize) -> CoreRead {
        fn drop_line(node: &mut CoreNode, parent: usize, child: usize) {
            if node.tag == parent {
                node.beyond
                    .retain(|line| !(line.negated && line.node.tag == child));
            }
            for line in &mut node.beyond {
                drop_line(&mut line.node, parent, child);
            }
        }
        let mut read = self.clone();
        drop_line(&mut read.root, parent, child);
        read
    }

    /// THE SAME CORE READ FROM THE STATEMENT TAGGED `tag` (unit ST2): every
    /// line kept, each on the path from the old root flipped (its far end
    /// becomes its near one: `beyond_is_child` turned round), so that the
    /// read starts from that statement's rows.  A core is a tree, and its
    /// meaning (the full reduction) does not depend on where its read
    /// starts: the survivors of a statement are the same from any root (the
    /// argument of this module holds for whichever root the read starts
    /// from).  The leaves tested per row (unit A4f) are a spelling of one
    /// line for one root, so none is kept: every line is walked or tested
    /// by [`relates`].  `None` when the statement lies beyond a `no` line
    /// (an antijoin is read from its parent only) or is not in the read.
    pub fn rooted_at(&self, tag: usize) -> Option<CoreRead> {
        fn holds(node: &CoreNode, tag: usize) -> bool {
            node.tag == tag || node.beyond.iter().any(|l| holds(&l.node, tag))
        }
        fn untested(node: &mut CoreNode) {
            for line in &mut node.beyond {
                line.tested = None;
                untested(&mut line.node);
            }
        }
        fn reroot(mut node: CoreNode, tag: usize) -> Option<CoreNode> {
            if node.tag == tag {
                return Some(node);
            }
            let at = node.beyond.iter().position(|l| holds(&l.node, tag))?;
            if node.beyond[at].negated {
                return None;
            }
            let line = node.beyond.remove(at);
            let mut far = line.node;
            far.beyond.push(CoreLine {
                edge: line.edge,
                beyond_is_child: !line.beyond_is_child,
                node,
                tested: None,
                negated: false,
                pair: line.pair,
            });
            reroot(far, tag)
        }
        let mut root = self.root.clone();
        untested(&mut root);
        Some(CoreRead {
            root: reroot(root, tag)?,
            budgets: self.budgets,
        })
    }

    /// THE MEMBERSHIP TEST OF A STATEMENT (unit ST2), as SQL under `vis`:
    /// the read's own candidates and inward pass ([`Steps::inward`]), the
    /// same steps, budgets and layer conditions as [`Self::render`], and
    /// every survivor of the root, with its symbol: the root's rows that lie
    /// on a full match of the core.  Survivors are true whether or not a step
    /// was cut (each walk only drops pairs), so a survivor is FOUND; a row
    /// of the root's candidates that is not one is NOT FOUND only when no
    /// step stopped: the read returns every bounded step's count, its marks
    /// and the counts of its antijoins, and [`Index::core_members`] says
    /// cut when any of them says a row may be missing.  Neither the pass
    /// back out nor the read cap (the survivors of the root are at most its
    /// candidates, which the caller bounds) nor the facts are read.
    fn render_members(&self, vis: &EphVisibility, limit: ReadLimit) -> With<CoreOut> {
        let mut steps = Steps {
            vis,
            side: GivenSide::Decided,
            budgets: self.budgets,
            cap: SymbolCap::of_limit(limit),
            relations: Vec::new(),
            next: 0,
            marks: Vec::new(),
            not_every_instance_read: Vec::new(),
            facts: Vec::new(),
            root: self.root.tag,
            below: Vec::new(),
            walked: Vec::new(),
            undecided: Vec::new(),
            pairs: Vec::new(),
            judged_from: HashMap::new(),
            drove: Vec::new(),
        };
        let (candidates, given) = steps.own_candidates(&self.root);
        let root = steps.inward(&self.root, candidates, given, Under::default());
        let sql = [
            format!(
                "(SELECT {MEMBER_ROW}::bigint, c.id FROM {} c)",
                root.survivors
            ),
            format!(
                "(SELECT DISTINCT {MEMBER_SYMBOL}::bigint, c.symbol FROM {} c)",
                root.survivors
            ),
        ]
        .into_iter()
        .chain(
            steps
                .marks
                .iter()
                .map(|(_, when)| format!("(SELECT 0::bigint, 0::bigint WHERE {when})")),
        )
        .chain(steps.walked.iter().map(|(tag, arm, step)| {
            format!(
                "(SELECT {}::bigint, count(*) FROM {step})",
                WALKED_TAG + ARMS * *tag as i64 + arm.code()
            )
        }))
        .chain(
            steps
                .undecided
                .iter()
                .map(|(tag, count)| format!("(SELECT {tag}::bigint, ({count}))")),
        )
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
        With::new(steps.relations, CoreOut { sql })
            .or_overflow_row(format!("0::bigint, {}::bigint", relation::PROBE_OVERFLOW))
    }

    /// [`Self::render_members`] with its binds (`diesel::debug_query`): what
    /// a measurement runs by hand.
    pub fn debug_members_sql(&self, eph: &EphContext) -> String {
        let vis = EphVisibility::combined(eph);
        format!(
            "{}",
            diesel::debug_query::<Pg, _>(&self.render_members(&vis, ReadLimit::of(eph)))
        )
    }

    /// WHETHER THE CORE HAS A FULL MATCH (unit M4), as SQL under `vis`: the
    /// read's own candidates and inward pass ([`Steps::inward`]), the same
    /// steps, budgets and layer conditions as [`Self::render`], and of the
    /// root's survivors one row (`LIMIT 1`).  A survivor of the root lies on
    /// a full match of the core, whether or not a walk was cut (each walk
    /// only drops pairs: the argument above), so a row is a match; no row
    /// proves nothing when a step stopped at its budget, and the read does
    /// not ask which: either way the caller says nothing.  Neither the pass
    /// back out, nor the facts, nor the counts of the steps are read.
    fn render_match(&self, vis: &EphVisibility, limit: ReadLimit) -> With<CoreOut> {
        let mut steps = Steps {
            vis,
            side: GivenSide::Decided,
            budgets: self.budgets,
            cap: SymbolCap::of_limit(limit),
            relations: Vec::new(),
            next: 0,
            marks: Vec::new(),
            not_every_instance_read: Vec::new(),
            facts: Vec::new(),
            root: self.root.tag,
            below: Vec::new(),
            walked: Vec::new(),
            undecided: Vec::new(),
            pairs: Vec::new(),
            judged_from: HashMap::new(),
            drove: Vec::new(),
        };
        let (candidates, given) = steps.own_candidates(&self.root);
        let root = steps.inward(&self.root, candidates, given, Under::default());
        let sql = format!(
            "SELECT {}::bigint AS statement, c.id AS id FROM {} c LIMIT 1",
            root.tag, root.survivors
        );
        With::new(steps.relations, CoreOut { sql })
    }

    /// [`Self::render_match`] with its binds (`diesel::debug_query`).
    pub fn debug_match_sql(&self, eph: &EphContext) -> String {
        let vis = EphVisibility::combined(eph);
        format!(
            "{}",
            diesel::debug_query::<Pg, _>(&self.render_match(&vis, ReadLimit::of(eph)))
        )
    }

    /// The read's SQL under `eph`'s combined visibility with its binds
    /// (`diesel::debug_query`): what the plan corpus explains on dev.
    pub fn debug_sql(&self, eph: &EphContext) -> String {
        let vis = EphVisibility::combined(eph);
        format!(
            "{}",
            diesel::debug_query::<Pg, _>(&self.render(&vis, ReadLimit::of(eph)))
        )
    }
}

impl CoreRows {
    /// What the `(tag, id)` rows of `read` say: each statement's ids, and
    /// whether they are a lower bound.  Whether a statement's rows ran past
    /// the read cap is the read's own mark (unit U2: the cap counts
    /// symbols, which the rows here do not carry, [`Steps::kept_to_cap`]).
    fn of(read: &CoreRead, rows: &[(i64, i64)]) -> Self {
        // How many rows each bounded step walked, with the statement its
        // walk started from (the neighbour toward the root).
        let mut near_of: HashMap<usize, usize> = HashMap::new();
        fn nearer(node: &CoreNode, near_of: &mut HashMap<usize, usize>) {
            for line in &node.beyond {
                near_of.insert(line.node.tag, node.tag);
                nearer(&line.node, near_of);
            }
        }
        nearer(&read.root, &mut near_of);
        let mut walked: Vec<CoreWalked> = rows
            .iter()
            .filter(|(tag, _)| (WALKED_TAG..PAIRS_TAG).contains(tag))
            .map(|&(tag, n)| {
                let code = tag - WALKED_TAG;
                let arm = WalkedArm::of_code(code % ARMS);
                let tag = (code / ARMS) as usize;
                CoreWalked {
                    tag,
                    from: match arm {
                        WalkedArm::Own => tag,
                        _ => near_of.get(&tag).copied().unwrap_or(tag),
                    },
                    arm,
                    rows: u64::try_from(n).unwrap_or(0),
                    budget: arm.budget(&read.budgets),
                }
            })
            .collect();
        walked.sort_by_key(|w| (w.tag, w.arm));
        // A step past its budget cuts the read, as the overflow row (`0,
        // 0`) of a bounded step that is not counted does.
        let overflow = rows.iter().any(|(tag, _)| *tag == 0) || walked.iter().any(|w| w.stopped());
        // A negative tag with id 0 marks the statement it negates cut (its
        // rows past the read cap in symbols or past the kept-rows budget, or a
        // tested leaf whose stream ran past its budget), `BELOW_TAG + t` the
        // rows below `t`; with a positive id it is a fact of an empty core.
        let marked: HashSet<usize> = rows
            .iter()
            .filter(|(tag, id)| *tag < 0 && *id == 0)
            .map(|(tag, _)| tag.unsigned_abs() as usize)
            .collect();
        // `(-tag, NOT_EVERY_INSTANCE_READ)`: every symbol kept, rows past the budget (unit
        // U2b).  Below a statement it cuts, as it did before it had a mark
        // of its own: those rows are read from, never shown.
        let not_every_instance_read: HashSet<usize> = rows
            .iter()
            .filter(|(tag, id)| *tag < 0 && *id == NOT_EVERY_INSTANCE_READ)
            .map(|(tag, _)| tag.unsigned_abs() as usize)
            .collect();
        let mut by_tag: HashMap<usize, Vec<i64>> = HashMap::new();
        let mut below_of: HashMap<usize, Vec<i64>> = HashMap::new();
        let mut undecided: Vec<CoreUndecided> = Vec::new();
        for (tag, id) in rows {
            if *tag >= WALKED_TAG {
                continue;
            }
            if *tag >= UNDECIDED_TAG {
                if let Some((parent, child, why)) = Tested::of_tag(*tag - UNDECIDED_TAG) {
                    undecided.push(CoreUndecided {
                        tag: parent,
                        child,
                        why,
                        rows: u64::try_from(*id).unwrap_or(0),
                    });
                }
            } else if *tag >= BELOW_TAG {
                below_of
                    .entry((*tag - BELOW_TAG) as usize)
                    .or_default()
                    .push(*id);
            } else if *tag > 0 {
                by_tag.entry(*tag as usize).or_default().push(*id);
            }
        }
        // The statements walked to from their child, as the read walked to
        // them (`Steps::inward`: a line toward a parent is never tested).
        let mut below = Vec::new();
        fn walked_up(
            node: &CoreNode,
            overflow: bool,
            marked: &HashSet<usize>,
            not_every_instance_read: &HashSet<usize>,
            below_of: &mut HashMap<usize, Vec<i64>>,
            below: &mut Vec<CoreBelow>,
        ) {
            for line in &node.beyond {
                if !line.beyond_is_child && line.node.given.is_none() {
                    let ids = below_of.remove(&line.node.tag).unwrap_or_default();
                    let mark = BELOW_TAG as usize + line.node.tag;
                    below.push(CoreBelow {
                        tag: line.node.tag,
                        from: node.tag,
                        cut: overflow
                            || marked.contains(&mark)
                            || not_every_instance_read.contains(&mark),
                        ids: Set::canonical(SymbolInstanceId::all(ids)),
                    });
                }
                walked_up(
                    &line.node,
                    overflow,
                    marked,
                    not_every_instance_read,
                    below_of,
                    below,
                );
            }
        }
        walked_up(
            &read.root,
            overflow,
            &marked,
            &not_every_instance_read,
            &mut below_of,
            &mut below,
        );
        let mut kept = Vec::new();
        struct Walk<'a> {
            overflow: bool,
            marked: &'a HashSet<usize>,
            not_every_instance_read: &'a HashSet<usize>,
        }
        fn walk(
            node: &CoreNode,
            near_cut: bool,
            how: &Walk<'_>,
            by_tag: &mut HashMap<usize, Vec<i64>>,
            kept: &mut Vec<CoreKept>,
        ) {
            let ids = by_tag.remove(&node.tag).unwrap_or_default();
            let cut = how.overflow || near_cut || how.marked.contains(&node.tag);
            // Not every instance read (unit U2b): every symbol kept, rows past the
            // budget.  What is read out from part of its rows is a lower
            // bound: cut.
            let not_every_instance_read = !cut && how.not_every_instance_read.contains(&node.tag);
            kept.push(CoreKept {
                tag: node.tag,
                ids: Set::canonical(SymbolInstanceId::all(ids)),
                cut,
                not_every_instance_read,
            });
            // What a `no` statement tested is kept by nothing and returned
            // by nothing.
            for line in node.beyond.iter().filter(|l| !l.negated) {
                walk(
                    &line.node,
                    cut || not_every_instance_read,
                    how,
                    by_tag,
                    kept,
                );
            }
        }
        let how = Walk {
            overflow,
            marked: &marked,
            not_every_instance_read: &not_every_instance_read,
        };
        walk(&read.root, false, &how, &mut by_tag, &mut kept);
        let held: HashSet<CoreFact> = rows
            .iter()
            .filter_map(|&(tag, code)| CoreFact::of_row(tag, code))
            .collect();
        let fact_rows = rows
            .iter()
            .filter(|&&(tag, code)| CoreFact::of_row(tag, code).is_some())
            .count();
        let facts = kept[0].ids.ids().is_empty().then(|| {
            let mut lines = HashMap::new();
            let mut negated = HashSet::new();
            fn count(
                node: &CoreNode,
                lines: &mut HashMap<usize, usize>,
                negated: &mut HashSet<usize>,
            ) {
                let own = node.beyond.iter().filter(|l| !l.negated);
                lines.insert(node.tag, own.clone().count());
                if node.beyond.iter().any(|l| l.negated) {
                    negated.insert(node.tag);
                }
                for line in own {
                    count(&line.node, lines, negated);
                }
            }
            count(&read.root, &mut lines, &mut negated);
            CoreFacts {
                root: read.root.tag,
                lines,
                negated,
                held,
            }
        });
        undecided.sort_by_key(|u| (u.tag, u.child, u.why));
        let mut pairs: Vec<CorePairs> = Vec::new();
        for &(tag, n) in rows.iter().filter(|(tag, _)| *tag >= PAIRS_TAG) {
            let code = tag - PAIRS_TAG;
            let of = (code / 4) as usize;
            let at = match pairs.iter().position(|p| p.tag == of) {
                Some(at) => at,
                None => {
                    pairs.push(CorePairs {
                        tag: of,
                        ..CorePairs::default()
                    });
                    pairs.len() - 1
                }
            };
            if code % 4 == 3 {
                pairs[at].drove = PairDrove::of_code(n);
                continue;
            }
            let n = u64::try_from(n).unwrap_or(0);
            match code % 4 {
                0 => pairs[at].yes += n,
                1 => pairs[at].unknown += n,
                _ => pairs[at].no += n,
            }
        }
        pairs.sort_by_key(|p| p.tag);
        CoreRows {
            kept,
            walked,
            below,
            facts,
            fact_rows,
            undecided,
            pairs,
        }
    }
}

impl Index {
    /// The compiled read of a core ([`CoreRead`]), each statement's rows read
    /// to the request's read cap, under the request's combined visibility.
    pub async fn read_core(&self, read: &CoreRead, eph: &EphContext) -> Result<CoreRows> {
        let _span = tracing::info_span!("read_core").entered();
        let vis = EphVisibility::combined(eph);
        let limit = ReadLimit::of(eph);
        // Loaded without a traced limit: the read has one `LIMIT` per
        // statement, not one for its rows, and a trace that compared the
        // rows of every statement together with one statement's limit would
        // call a whole read cut.  Each statement's cut is in `CoreRows`.
        let rows: std::sync::Arc<Vec<(i64, i64)>> =
            self.cached_load(read.render(&vis, limit)).await?;
        Ok(CoreRows::of(read, &rows))
    }

    /// THE MEMBERSHIP TEST OF THE ROOT OF `read` (unit ST2,
    /// [`CoreRead::render_members`]): one bounded read, under the request's
    /// combined visibility, of the root's rows that lie on a full match.
    pub async fn core_members(&self, read: &CoreRead, eph: &EphContext) -> Result<CoreMembers> {
        let _span = tracing::info_span!("core_members").entered();
        let vis = EphVisibility::combined(eph);
        let rows: std::sync::Arc<Vec<(i64, i64)>> = self
            .cached_load(read.render_members(&vis, ReadLimit::of(eph)))
            .await?;
        Ok(CoreMembers::of(read, &rows))
    }

    /// Whether the core of `read` has a full match ([`CoreRead::render_match`]):
    /// one bounded read, under the request's combined visibility.  `false`
    /// when it has none or when a step stopped at its budget before one was
    /// found.
    pub async fn core_has_match(&self, read: &CoreRead, eph: &EphContext) -> Result<bool> {
        let _span = tracing::info_span!("core_has_match").entered();
        let vis = EphVisibility::combined(eph);
        let rows: std::sync::Arc<Vec<(i64, i64)>> = self
            .cached_load(read.render_match(&vis, ReadLimit::of(eph)))
            .await?;
        Ok(!rows.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db_diesel::ExactNameMixin;

    fn eph() -> EphContext {
        EphContext::rooted(vec![RootLayer {
            project_id: 1,
            id: 424242,
            name: "p1".to_string(),
            hash: vec![0x42; 32],
        }])
    }

    fn text<Q: diesel::query_builder::QueryFragment<Pg>>(query: &Q) -> String {
        format!("{}", diesel::debug_query::<Pg, _>(query))
    }

    fn named(name: &str) -> NodePredicate {
        NodePredicate::leaf(ExactNameMixin::new(name))
    }

    fn node(tag: usize, predicate: NodePredicate, beyond: Vec<CoreLine>) -> CoreNode {
        CoreNode {
            tag,
            predicate,
            unfolded_only: false,
            given: None,
            by_words: false,
            childless: beyond.iter().all(|line| !line.beyond_is_child),
            by_symbol: false,
            cut_source: false,
            value: false,
            beyond,
        }
    }

    const BUDGETS: WalkBudgets = WalkBudgets {
        target_walk: 30_000,
        extent_walk: 500_000,
        root_rows: 500_000,
    };

    fn ids(raw: &[i64]) -> Vec<SymbolInstanceId> {
        SymbolInstanceId::all(raw.iter().copied())
    }

    /// `"a" { func { "b" } }` from the root `"a"`: the root's own rows
    /// bounded by the extent budget, the middle walked from them, `"b"`
    /// walked from the middle, every walk keeping its pairs; inward, each
    /// statement keeps the candidates with a pair to a survivor beyond (no
    /// test back against a walked set); back out, each statement's
    /// survivors that pair with the rows kept of its neighbour, to the read
    /// cap; one output, tagged by statement.  Nothing is guarded by a
    /// completeness test, every bounded step reports its overflow, and no
    /// order is paid.
    /// THE CHECK OF A MARK (unit M4): the read with one statement standing
    /// for symbols, its own steps to the root's survivors and one row of
    /// them.  Only the named statement is marked; the pass back out, the
    /// facts and the counts are not read; every step is bounded as in the
    /// read, and reads under the request's layers.
    #[test]
    fn the_check_of_a_mark_is_the_inward_pass_with_one_statement_marked() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            root: node(
                1,
                named("a"),
                vec![CoreLine {
                    tested: None,
                    negated: false,
                    edge: Edge::EVERY_REFERENCE,
                    beyond_is_child: true,
                    node: node(2, named("b"), vec![]),
                    pair: None,
                }],
            ),
            budgets: BUDGETS,
        };
        let marked = read.with_symbol(2);
        assert!(!marked.root.by_symbol);
        assert!(marked.root.beyond[0].node.by_symbol);
        assert!(!read.root.beyond[0].node.by_symbol, "the read is unchanged");

        let sql = text(&marked.render_match(&vis, ReadLimit::one_more_than(8)));
        let full = text(&marked.render(&vis, ReadLimit::one_more_than(8)));
        // The same steps as the read, as far as the root's survivors.
        let steps = sql.split(" SELECT 1::bigint AS statement").next().unwrap();
        assert!(
            full.starts_with(steps.trim_end()),
            "the check's steps are the read's own:\n{sql}\n{full}"
        );
        assert!(
            sql.contains("SELECT 1::bigint AS statement, c.id AS id FROM core_")
                && sql.contains("_survivors c LIMIT 1"),
            "one survivor of the root: {sql}"
        );
        assert!(sql.contains(" LIMIT 500001) "), "bounded: {sql}");
        assert!(
            sql.contains("0::bigint AS thing"),
            "the marked statement: {sql}"
        );
        assert!(!sql.contains("kept_symbols"), "no pass back out: {sql}");
        assert!(!sql.contains("count(*)"), "no counts: {sql}");
        assert!(sql.contains("424242"), "the request's layers: {sql}");
    }

    #[test]
    fn a_core_is_one_read_that_keeps_the_pairs_of_its_walks() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            root: node(
                1,
                named("a"),
                vec![CoreLine {
                    tested: None,
                    negated: false,
                    edge: Edge::EVERY_REFERENCE,
                    beyond_is_child: true,
                    node: CoreNode {
                        unfolded_only: true,
                        ..node(
                            2,
                            NodePredicate::and(vec![]),
                            vec![CoreLine {
                                tested: None,
                                negated: false,
                                edge: Edge::EVERY_REFERENCE,
                                beyond_is_child: true,
                                node: node(3, named("b"), vec![]),
                                pair: None,
                            }],
                        )
                    },
                    pair: None,
                }],
            ),
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(8)));
        assert!(
            sql.starts_with("WITH core_1_candidates AS MATERIALIZED (SELECT "),
            "{sql}"
        );
        // A walk down along the references starts only at a parent's
        // instance that has a body (unit BE).
        assert!(
            sql.contains(&format!(
                "sr.to_symbol AS symbol FROM index.symbol_refs sr {} WHERE {} AND",
                fragments::enclosing_join(
                    fragments::RefRow::stored("sr"),
                    "index.symbol_instances",
                    "pd"
                ),
                fragments::has_body("pd")
            )),
            "{sql}"
        );
        assert!(
            sql.contains(" LIMIT 500001) "),
            "the root is bounded: {sql}"
        );
        for step in [
            // Every row read from the tables has its thing, the type bound.
            "symbol_instances.nesting_level AS nesting_level, symbol_instances.",
            " IS NOT NULL AS body, CASE WHEN symbol_instances.instance_type IN ($",
            ", core_2_walk_referred AS MATERIALIZED (SELECT pd.id AS near, \
               pd.symbol AS near_symbol, CASE WHEN pd.instance_type IN ($",
            " THEN 0 ELSE pd.id END AS near_thing, sr.to_symbol AS symbol ",
            // Each statement walked to is driven from its walk, the drive a
            // step of its own, bounded by the extent budget (unit U2).
            ", core_3_driven AS MATERIALIZED (SELECT c.symbol AS symbol, ",
            "FROM (SELECT DISTINCT symbol FROM core_2_walk_referred) w CROSS JOIN LATERAL (SELECT ",
            " OFFSET 0) c LIMIT 500001) ",
            ", core_4_candidates AS MATERIALIZED ((SELECT c.symbol AS symbol, c.id AS id, \
               c.object_id AS object_id, c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
               c.nesting_level AS nesting_level, c.body AS body, c.thing AS thing FROM core_3_driven c)) ",
            ", core_5_walk_referred AS MATERIALIZED (SELECT pd.id AS near, ",
            ", core_7_candidates AS MATERIALIZED ((",
            // A parent is keyed by its thing, the child it refers to by its
            // symbol.
            ", core_8_kept AS MATERIALIZED (SELECT DISTINCT w.near_symbol AS near_symbol, \
               w.near_thing AS near_thing, w.symbol AS symbol \
               FROM core_5_walk_referred w WHERE (w.symbol IN (SELECT symbol FROM core_7_candidates)) IS TRUE)",
            ", core_9_survivors AS MATERIALIZED (SELECT c.symbol AS symbol, c.id AS id, \
               c.object_id AS object_id, c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
               c.nesting_level AS nesting_level, c.body AS body, c.thing AS thing FROM core_4_candidates c \
               WHERE (((c.symbol, c.thing) IN (SELECT near_symbol, near_thing FROM core_8_kept)) IS TRUE))",
            ", core_10_kept AS MATERIALIZED (SELECT DISTINCT w.near_symbol AS near_symbol, \
               w.near_thing AS near_thing, w.symbol AS symbol \
               FROM core_2_walk_referred w WHERE (w.symbol IN (SELECT symbol FROM core_9_survivors)) IS TRUE)",
            ", core_11_survivors AS MATERIALIZED (",
            // WHAT A STATEMENT KEEPS (unit W1): a statement with a child
            // line keeps the rows that witness it, a row that is its own
            // thing always; a place of a container when it is the near row
            // of a pair of its walk whose symbol survives in the child.
            ", core_12_witness AS MATERIALIZED (SELECT w.near AS id FROM core_2_walk_referred w \
               WHERE w.near_thing = 0 AND (w.symbol IN (SELECT symbol FROM core_9_survivors)) IS TRUE)",
            ", core_15_witness AS MATERIALIZED (SELECT w.near AS id FROM core_5_walk_referred w \
               WHERE w.near_thing = 0 AND (w.symbol IN (SELECT symbol FROM core_7_candidates)) IS TRUE)",
            // THE READ CAP COUNTS SYMBOLS (unit U2): each statement keeps the
            // rows of at most cap + 1 symbols, every row of each it keeps,
            // within the kept-rows budget (10 × the cap).
            ", core_13_kept_symbols AS MATERIALIZED (SELECT DISTINCT c.symbol AS symbol \
               FROM core_11_survivors c WHERE (c.thing <> 0 OR \
               (c.id IN (SELECT id FROM core_12_witness)) IS TRUE) LIMIT 9)",
            ", core_14_out_rows AS MATERIALIZED (SELECT c.symbol AS symbol, c.id AS id, \
               c.object_id AS object_id, c.dfs_enter AS dfs_enter, c.dfs_exit AS dfs_exit, \
               c.nesting_level AS nesting_level, c.body AS body, c.thing AS thing FROM core_11_survivors c \
               WHERE (c.thing <> 0 OR (c.id IN (SELECT id FROM core_12_witness)) IS TRUE) \
               AND (c.symbol IN (SELECT symbol FROM core_13_kept_symbols)) IS TRUE LIMIT 81)",
            ", core_16_kept_symbols AS MATERIALIZED (SELECT DISTINCT c.symbol AS symbol \
               FROM core_9_survivors c WHERE ((c.symbol IN (SELECT w.symbol FROM core_10_kept w \
               WHERE ((w.near_symbol, w.near_thing) IN (SELECT symbol, thing FROM core_14_out)) IS TRUE)) IS TRUE) \
               AND (c.thing <> 0 OR (c.id IN (SELECT id FROM core_15_witness)) IS TRUE) LIMIT 9)",
            "FROM core_9_survivors c WHERE ((c.symbol IN (SELECT w.symbol FROM core_10_kept w \
               WHERE ((w.near_symbol, w.near_thing) IN (SELECT symbol, thing FROM core_14_out)) IS TRUE)) IS TRUE) \
               AND (c.thing <> 0 OR (c.id IN (SELECT id FROM core_15_witness)) IS TRUE) \
               AND (c.symbol IN (SELECT symbol FROM core_16_kept_symbols)) IS TRUE LIMIT 81)",
            // The leaf "b", reached by a reference: every row of its symbols.
            "FROM core_7_candidates c WHERE ((c.symbol IN (SELECT w.symbol FROM core_8_kept w \
               WHERE ((w.near_symbol, w.near_thing) IN (SELECT symbol, thing FROM core_17_out)) IS TRUE)) IS TRUE) \
               AND (c.symbol IN (SELECT symbol FROM core_18_kept_symbols)) IS TRUE LIMIT 81)",
            " (SELECT 1::bigint AS statement, c.id AS id FROM core_14_out c) \
               UNION ALL (SELECT 2::bigint AS statement, c.id AS id FROM core_17_out c) \
               UNION ALL (SELECT 3::bigint AS statement, c.id AS id FROM core_19_out c) ",
            // Past the cap in symbols: the statement is cut (and what is
            // read out from it).
            "UNION ALL (SELECT (-1)::bigint, 0::bigint WHERE (SELECT count(*) FROM core_13_kept_symbols) >= 9) \
             UNION ALL (SELECT (-2)::bigint, 0::bigint WHERE (SELECT count(*) FROM core_16_kept_symbols) >= 9) \
             UNION ALL (SELECT (-3)::bigint, 0::bigint WHERE (SELECT count(*) FROM core_18_kept_symbols) >= 9) ",
            // Past the kept-rows budget: not every instance read (unit U2b), its own
            // mark (what is read out from it is cut).
            "UNION ALL (SELECT (-1)::bigint, (-1)::bigint WHERE (SELECT count(*) FROM core_14_out_rows) >= 81) \
             UNION ALL (SELECT (-2)::bigint, (-1)::bigint WHERE (SELECT count(*) FROM core_17_out_rows) >= 81) \
             UNION ALL (SELECT (-3)::bigint, (-1)::bigint WHERE (SELECT count(*) FROM core_19_out_rows) >= 81) ",
            "UNION ALL (SELECT (-2)::bigint, 1::bigint WHERE NOT EXISTS (SELECT 1 FROM core_14_out) ",
            // Every bounded step says how many rows it walked (unit E8):
            // the root's own rows, then each walk and each drive (unit U2),
            // tagged by statement and arm.
            "UNION ALL (SELECT 1099511627784::bigint, count(*) FROM core_1_candidates) \
             UNION ALL (SELECT 1099511627793::bigint, count(*) FROM core_2_walk_referred) \
             UNION ALL (SELECT 1099511627796::bigint, count(*) FROM core_3_driven) \
             UNION ALL (SELECT 1099511627801::bigint, count(*) FROM core_5_walk_referred) \
             UNION ALL (SELECT 1099511627804::bigint, count(*) FROM core_6_driven)",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        assert!(
            !sql.contains("_test_")
                && sql.matches("LATERAL").count()
                    == sql.matches(") w CROSS JOIN LATERAL (").count(),
            "no line is tested back against a walked set: {sql}"
        );
        assert_eq!(sql.matches("NOT symbols.folded").count(), 1, "{sql}");
        assert!(!sql.contains("<= 500000"), "nothing is guarded: {sql}");
        // Past its budget is told from the count: no step is counted twice.
        assert!(!sql.contains("> 500000"), "{sql}");
        assert!(!sql.contains("SELECT 0::bigint, 0::bigint WHERE"), "{sql}");
        assert_eq!(
            sql.matches("count(*) FROM core_2_walk_referred)").count(),
            1,
            "{sql}"
        );
        assert!(!sql.contains("ORDER BY"), "{sql}");
        assert!(
            !sql.contains("instance_type = 5"),
            "a type is a bind: {sql}"
        );
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// A statement read whole by itself is not walked to but bound, and its
    /// line is a test both ways: inward the nearer statement's candidates
    /// against it, back out it against the rows kept of the nearer one.
    /// "Encloses a reference to one of these symbols" is read from the
    /// smaller side; a walk from a target keeps the symbol its reference
    /// names, a walk along containment, made from the child's rows, the
    /// held instance's thing (`DECISIONS.md` §4h).  A parent is kept by its
    /// thing: walked to from its child, every place of each thing reached;
    /// tested against its child, decided per thing (around every instance
    /// of the child's kept things); a child is decided by its symbol along
    /// a reference, by its thing along containment.
    #[test]
    fn a_line_to_rows_read_whole_is_a_test_both_ways() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = CoreRead {
            root: CoreNode {
                given: Some(ids(&[3, 1, 2])),
                ..node(
                    1,
                    named("a"),
                    vec![CoreLine {
                        tested: None,
                        negated: false,
                        edge: Edge::ALL,
                        beyond_is_child: false,
                        node: node(
                            2,
                            NodePredicate::and(vec![]),
                            vec![CoreLine {
                                tested: None,
                                negated: false,
                                edge: Edge::ALL,
                                beyond_is_child: false,
                                node: CoreNode {
                                    given: Some(ids(&[9, 8])),
                                    ..node(3, named("b"), vec![])
                                },
                                pair: None,
                            }],
                        ),
                        pair: None,
                    }],
                )
            },
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(4)));
        let holding = format!(
            "{} JOIN index.symbols os ON os.id = o.symbol WHERE ",
            crate::db_diesel::fragments::contains("o", "c")
        );
        assert!(sql.contains(&holding), "{holding}: {sql}");
        for step in [
            "core_4_walk_points AS MATERIALIZED (SELECT sr.to_symbol AS near_symbol, ",
            " LIMIT 30001) ",
            "core_5_walk_referring AS MATERIALIZED (SELECT pt.near_symbol AS near_symbol, \
               pd.symbol AS symbol, pd.id AS id, CASE WHEN pd.instance_type IN ($",
            " THEN 0 ELSE pd.id END AS thing FROM core_4_walk_points pt ",
            // Containment walked up from the root's own rows (`DECISIONS.md`
            // §4h: a containment row reaches the held instance), from the
            // step's own columns (A4d); the far thing in the middle's sense.
            "core_6_walk_holding AS MATERIALIZED (SELECT c.id AS near, c.symbol AS near_symbol, \
               c.thing AS near_thing, o.symbol AS symbol, o.id AS id, \
               CASE WHEN o.instance_type IN ($",
            " THEN 0 ELSE o.id END AS thing FROM core_3_candidates c JOIN index.symbol_instances o \
               ON o.object_id = c.object_id AND ",
            // A parent walked to from its child is every place of each
            // thing the walk reached: a thing that is its own row by its
            // key, a container by its symbol and type.
            "FROM (SELECT DISTINCT symbol, thing FROM core_5_walk_referring WHERE thing <> 0) w \
               CROSS JOIN LATERAL (",
            "FROM (SELECT DISTINCT symbol FROM core_5_walk_referring WHERE thing = 0) w \
               CROSS JOIN LATERAL (",
            "FROM (SELECT DISTINCT symbol, thing FROM core_6_walk_holding WHERE thing <> 0) w \
               CROSS JOIN LATERAL (",
            "FROM (SELECT DISTINCT symbol FROM core_6_walk_holding WHERE thing = 0) w \
               CROSS JOIN LATERAL (",
            "symbols.id = w.symbol AND symbol_instances.symbol = w.symbol) \
               AND (\"index\".\"symbol_instances\".\"instance_type\" = $",
            // Inward: the middle's candidates against `b`, which is their
            // parent: by their THING along containment (a row of theirs in
            // `b`'s extents), by their symbol along the references.
            "core_15_test_extents AS MATERIALIZED (",
            "core_15_test_has AS MATERIALIZED (SELECT c.id AS id, c.symbol AS symbol, \
               c.thing AS thing FROM core_11_candidates c JOIN core_15_test_extents n \
               ON n.object_id = c.object_id AND ",
            "core_15_test_refs AS MATERIALIZED (SELECT d.symbol AS symbol ",
            "FROM core_11_candidates c WHERE (((c.symbol, c.thing) IN (SELECT symbol, thing \
               FROM core_15_test_has)) IS TRUE OR (c.symbol IN (SELECT symbol FROM core_15_test_refs)) IS TRUE))",
            // The root against the middle by the pairs: the root is the
            // child of both, keyed by its symbol along the references and
            // by its thing along containment.
            "WHERE ((c.symbol IN (SELECT near_symbol FROM core_17_kept)) IS TRUE \
               OR ((c.symbol, c.thing) IN (SELECT near_symbol, near_thing FROM core_18_kept)) IS TRUE)",
            // Back out: `b` against the rows kept of the middle, its child:
            // containment around every instance of the middle's things (a
            // kept row that is its own thing as itself, the places of a
            // container), the references from the smaller side.
            "core_29_test_instances AS MATERIALIZED ((SELECT r.symbol AS symbol, r.id AS id, ",
            "FROM core_28_out r WHERE r.thing <> 0) UNION (SELECT x.symbol AS symbol, ",
            "FROM (SELECT DISTINCT symbol FROM core_28_out WHERE thing = 0) d CROSS JOIN LATERAL \
               (SELECT x.* FROM index.symbol_instances x WHERE x.symbol = d.symbol AND x.instance_type = $",
            "core_29_test_has AS MATERIALIZED (SELECT c.id AS id, c.symbol AS symbol, c.thing AS thing \
               FROM core_14_candidates c JOIN core_29_test_instances n ON n.object_id = c.object_id \
               AND ",
            "core_29_test_probes AS MATERIALIZED (SELECT (SELECT count(*) FROM core_14_candidates) \
               * (SELECT count(DISTINCT symbol) FROM core_29_test_extents) AS probes)",
            "core_29_test_visits AS MATERIALIZED (SELECT count(*) AS refs FROM (SELECT 1 ",
            "LIMIT (SELECT probes FROM core_29_test_probes) + 1) x)",
            "core_29_test_refs AS MATERIALIZED ((SELECT c.id AS id, c.symbol AS symbol, \
               c.thing AS thing FROM (SELECT DISTINCT symbol FROM core_29_test_extents) n \
               JOIN index.symbol_refs sr ON sr.to_symbol = n.symbol JOIN core_14_candidates c ON ",
            // The line selects `b`: a row of it relates only with a body
            // (unit BE), on either side.
            "WHERE c.body AND NOT ((SELECT refs FROM core_29_test_visits) <= (SELECT probes FROM core_29_test_probes))))",
            // ... and `b`, a parent, decided per thing.
            "WHERE (((c.symbol, c.thing) IN (SELECT symbol, thing FROM core_29_test_has)) IS TRUE \
               OR ((c.symbol, c.thing) IN (SELECT symbol, thing FROM core_29_test_refs)) IS TRUE) \
               AND (c.thing <> 0 OR (c.id IN (SELECT id FROM core_29_test_has)) IS TRUE \
               OR (c.id IN (SELECT id FROM core_29_test_refs)) IS TRUE) \
               AND (c.symbol IN (SELECT symbol FROM core_30_kept_symbols)) IS TRUE LIMIT 41)",
            // WHAT A STATEMENT KEEPS (unit W1).  The root, a leaf, keeps
            // the rows its parent's surviving things hold (the near rows of
            // the walk up along containment), every row of a symbol one
            // refers to, and every row of a symbol no row of which is so
            // kept.
            "core_20_witness AS MATERIALIZED (SELECT w.near_symbol AS symbol FROM core_5_walk_referring w \
               WHERE ((w.symbol, w.thing) IN (SELECT symbol, thing FROM core_16_survivors)) IS TRUE)",
            "core_21_witness AS MATERIALIZED (SELECT w.near AS id FROM core_6_walk_holding w \
               WHERE ((w.symbol, w.thing) IN (SELECT symbol, thing FROM core_16_survivors)) IS TRUE)",
            "core_22_witnessed AS MATERIALIZED (SELECT DISTINCT c.symbol AS symbol FROM core_19_survivors c ",
            // The middle keeps its places that are the far rows of a pair
            // whose near key is the root's, kept: its symbol along the
            // references, its thing along containment.
            "core_25_witness AS MATERIALIZED (SELECT w.id AS id FROM core_5_walk_referring w \
               WHERE w.thing = 0 AND (w.near_symbol IN (SELECT symbol FROM core_24_out)) IS TRUE)",
            "core_26_witness AS MATERIALIZED (SELECT w.id AS id FROM core_6_walk_holding w \
               WHERE w.thing = 0 AND ((w.near_symbol, w.near_thing) IN (SELECT symbol, thing FROM core_24_out)) IS TRUE)",
            // A given statement reads every place of the containers among
            // its ids (unit W1, point 4).
            "core_2_driven AS MATERIALIZED (SELECT c.symbol AS symbol, ",
            "FROM (SELECT DISTINCT symbol FROM core_1_given WHERE thing = 0) w CROSS JOIN LATERAL (",
            "core_13_driven AS MATERIALIZED (SELECT c.symbol AS symbol, ",
            "FROM (SELECT DISTINCT symbol FROM core_12_given WHERE thing = 0) w CROSS JOIN LATERAL (",
            // Back out, the middle by its thing, from the root's key.
            "((c.symbol, c.thing) IN (SELECT w.symbol, w.thing FROM core_17_kept w \
               WHERE (w.near_symbol IN (SELECT symbol FROM core_24_out)) IS TRUE)) IS TRUE",
            "((c.symbol, c.thing) IN (SELECT w.symbol, w.thing FROM core_18_kept w \
               WHERE ((w.near_symbol, w.near_thing) IN (SELECT symbol, thing FROM core_24_out)) IS TRUE)) IS TRUE",
            // What survives below the middle, walked to from its child, is
            // kept to the read cap as a statement's rows are (unit U2).
            "core_32_kept_symbols AS MATERIALIZED (SELECT DISTINCT c.symbol AS symbol \
               FROM core_11_candidates c LIMIT 5)",
            "UNION ALL (SELECT 4294967298::bigint AS statement, c.id AS id FROM core_33_out c)",
            "UNION ALL (SELECT (-4294967298)::bigint, 0::bigint WHERE \
               (SELECT count(*) FROM core_32_kept_symbols) >= 5",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        // A LINE SELECTS ITS PARENT ONLY FROM A BODY (unit BE): the
        // declaration a walk up reaches, the holder it reaches, the parent's
        // rows tested against a child read whole, and the parent's extents a
        // child is tested against.
        for step in [
            format!(
                "AS thing FROM core_4_walk_points pt JOIN index.symbol_instances pd ON \
                 pd.object_id = pt.object_id AND {} WHERE {} AND",
                crate::db_diesel::attribution::belongs_to("pt", "pd"),
                fragments::has_body("pd")
            ),
            format!(
                "JOIN index.symbols os ON os.id = o.symbol WHERE {} AND",
                fragments::has_body("o")
            ),
            format!("{} WHERE c.body", fragments::contains("c", "n")),
            format!(
                "x.nesting_level AS nesting_level, {} AS body",
                fragments::has_body("x")
            ),
            format!("{} WHERE n.body", fragments::contains("n", "c")),
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        let binds = sql.split("-- binds: ").nth(1).expect("binds");
        assert!(
            binds.contains("[1, 2, 3]") && binds.contains("[8, 9]"),
            "{binds}"
        );
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// The index of the parenthesis that closes the one opened at `open`.
    fn closing(sql: &str, open: usize) -> usize {
        let mut depth = 0usize;
        for (i, ch) in sql[open..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return open + i;
                    }
                }
                _ => {}
            }
        }
        panic!("unbalanced at {open}: {sql}")
    }

    /// The index of the parenthesis that opens the one closed at `close`.
    fn opening(sql: &str, close: usize) -> usize {
        let mut depth = 0usize;
        for (i, ch) in sql[..=close].char_indices().rev() {
            match ch {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        return i;
                    }
                }
                _ => {}
            }
        }
        panic!("unbalanced at {close}: {sql}")
    }

    /// A CORE'S OWN SETS ARE JOINED BY HASH (unit Q3): every membership
    /// test `x IN (SELECT … FROM core_…)` in `sql` whose rows `x` are a
    /// step's (`c.`, `w.`, `p.`) is one the planner cannot pull up into a
    /// join: wrapped as `(x IN (…)) IS TRUE`, or a `NOT IN`, or under a
    /// `CASE`; and no row of the tables a statement's rows are read from
    /// (`symbols`, `symbol_instances`, unaliased) is tested against a step:
    /// those are driven from the step.  Returns how many tests it saw
    /// wrapped.
    fn assert_own_sets_hashed(sql: &str, at: &str) -> usize {
        let needle = " IN (SELECT ";
        let mut wrapped = 0;
        let mut from = 0;
        while let Some(found) = sql[from..].find(needle) {
            let at_in = from + found;
            from = at_in + needle.len();
            let sub_open = at_in + " IN ".len();
            let sub_close = closing(sql, sub_open);
            let sub = &sql[sub_open..=sub_close];
            if !sub.contains(" FROM core_") || sub.contains(" JOIN index.") {
                continue;
            }
            let before = &sql[..at_in];
            if before.ends_with(" NOT") {
                continue;
            }
            let operand_start = if before.ends_with(')') {
                opening(sql, at_in - 1)
            } else {
                before.rfind([' ', '(']).map_or(0, |i| i + 1)
            };
            let operand = &sql[operand_start..at_in];
            assert!(
                !operand.contains("symbols.") && !operand.contains("symbol_instances."),
                "a statement's rows tested against a step, not driven from it, {at}: \
                 `{operand} IN {sub}`:\n{sql}"
            );
            if sql[..operand_start].ends_with("WHEN ") {
                continue;
            }
            let step_rows = ["c.", "w.", "p.", "(c.", "(w."]
                .iter()
                .any(|p| operand.starts_with(p));
            if !step_rows {
                // A walk's drive from a step into a table by its alias
                // (`pd.id IN (SELECT id FROM core_…)`): not a test.
                continue;
            }
            assert!(
                sql[..operand_start].ends_with('(')
                    && sql[sub_close + 1..].starts_with(") IS TRUE"),
                "a test of a step's rows the planner may turn into a join, {at}: \
                 `{operand} IN {sub}`:\n{sql}"
            );
            wrapped += 1;
        }
        wrapped
    }

    /// A CORE'S OWN SETS ARE JOINED BY HASH (unit Q3, `15-plan-flips-
    /// diagnosis.md`, F2 and f6): at every place of the compiled read where
    /// a step's rows are tested against a set the same read built (the kept
    /// pairs, a statement's survivors, the rows kept back out, a test step,
    /// the rows a tested leaf decided, the hits of its pairs), the test is
    /// spelled so that PostgreSQL runs it as a hashed SubPlan, never a join
    /// whose method an estimate picks; and where a step's rows lead into the
    /// tables (a statement's candidates walked to, the leaf's stream, the
    /// symbols of a leaf's pairs), the read is driven from the step's
    /// distinct keys by a fenced `LATERAL`: no index on the statement's own
    /// words competes with it.  Walks in both directions, each kind of pair
    /// alone and together, lines to rows read whole, a tested leaf.
    #[test]
    fn a_cores_own_sets_are_joined_by_hash() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let line = |edge, beyond_is_child, node| CoreLine {
            tested: None,
            negated: false,
            edge,
            beyond_is_child,
            node,
            pair: None,
        };
        // "a" { _ { "b" } } walked down, and "a" walked up from "b" twice:
        // every pair kind, alone (one kind on the line) and together.
        let mut reads = Vec::new();
        for edge in [Edge::ALL, Edge::HAS, Edge::EVERY_REFERENCE] {
            reads.push((
                format!("down {edge:?}"),
                CoreRead {
                    root: node(
                        1,
                        named("a"),
                        vec![line(
                            edge,
                            true,
                            node(
                                2,
                                NodePredicate::and(vec![]),
                                vec![line(edge, true, node(3, named("b"), vec![]))],
                            ),
                        )],
                    ),
                    budgets: BUDGETS,
                },
            ));
            reads.push((
                format!("up {edge:?}"),
                CoreRead {
                    root: node(
                        1,
                        named("b"),
                        vec![line(
                            edge,
                            false,
                            node(
                                2,
                                NodePredicate::and(vec![]),
                                vec![line(edge, false, node(3, named("a"), vec![]))],
                            ),
                        )],
                    ),
                    budgets: BUDGETS,
                },
            ));
            // Lines to rows read whole, both ways.
            reads.push((
                format!("given {edge:?}"),
                CoreRead {
                    root: node(
                        1,
                        named("a"),
                        vec![
                            line(
                                edge,
                                true,
                                CoreNode {
                                    given: Some(ids(&[9, 8])),
                                    ..node(2, named("b"), vec![])
                                },
                            ),
                            line(
                                edge,
                                false,
                                CoreNode {
                                    given: Some(ids(&[7])),
                                    ..node(3, named("c"), vec![])
                                },
                            ),
                        ],
                    ),
                    budgets: BUDGETS,
                },
            ));
            // A tested leaf under a given parent.
            reads.push((
                format!("tested {edge:?}"),
                CoreRead {
                    root: CoreNode {
                        given: Some(ids(&[1, 2, 3])),
                        ..node(
                            1,
                            named("a"),
                            vec![CoreLine {
                                tested: Some(LeafTest {
                                    per_row: 7,
                                    total: 21,
                                }),
                                negated: false,
                                ..line(edge, true, node(2, named("b"), vec![]))
                            }],
                        )
                    },
                    budgets: BUDGETS,
                },
            ));
        }
        for (at, read) in &reads {
            let sql = text(&read.render(&vis, ReadLimit::one_more_than(8)));
            let wrapped = assert_own_sets_hashed(&sql, at);
            assert!(wrapped > 0, "{at}: no test seen:\n{sql}");
            assert!(!sql.contains("ORDER BY"), "{at}: {sql}");
            assert!(
                !sql.contains("SET LOCAL") && !sql.contains("enable_"),
                "no planner setting, {at}: {sql}"
            );
            let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
            assert!(missing.is_empty(), "{at}: {missing:?}: {sql}");
        }
        // The drives, as they read.
        let down = text(&reads[0].1.render(&vis, ReadLimit::one_more_than(8)));
        for step in [
            // A reference reaches the child's symbol, containment the held
            // instance (`DECISIONS.md` §4h): one drive by symbol, one by
            // thing.
            "FROM (SELECT DISTINCT symbol FROM core_2_walk_referred) w CROSS JOIN LATERAL (SELECT ",
            "FROM (SELECT DISTINCT symbol, thing FROM core_3_walk_held WHERE thing <> 0) w \
             CROSS JOIN LATERAL (SELECT ",
            "FROM (SELECT DISTINCT symbol FROM core_3_walk_held WHERE thing = 0) w \
             CROSS JOIN LATERAL (SELECT ",
            // Each drive a step of its own, bounded (unit U2).
            "AND symbols.id = w.symbol) OFFSET 0) c LIMIT 500001)",
            "AND symbols.id = w.symbol AND symbol_instances.id = w.thing) OFFSET 0) c LIMIT 500001)",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(down.contains(&step), "{step}: {down}");
        }
        assert!(!down.contains("symbol_instances.id = w.id"), "{down}");
        let down_has = text(&reads[4].1.render(&vis, ReadLimit::one_more_than(8)));
        assert!(
            down_has.contains(
                "FROM (SELECT DISTINCT symbol, thing FROM core_2_walk_held WHERE thing <> 0) w \
                 CROSS JOIN LATERAL (SELECT "
            ),
            "{down_has}"
        );
        // A child that says `symbol` is driven by symbol, both arms once,
        // and every row of it is thing 0.
        let marked = |node: CoreNode| CoreNode {
            by_symbol: true,
            ..node
        };
        let down_marked = CoreRead {
            root: node(
                1,
                named("a"),
                vec![line(
                    Edge::ALL,
                    true,
                    marked(node(
                        2,
                        NodePredicate::and(vec![]),
                        vec![line(Edge::ALL, true, node(3, named("b"), vec![]))],
                    )),
                )],
            ),
            budgets: BUDGETS,
        };
        let down_marked = text(&down_marked.render(&vis, ReadLimit::one_more_than(8)));
        for step in [
            " 0::bigint AS thing FROM core_1_candidates c JOIN index.symbol_instances o",
            "FROM (SELECT DISTINCT symbol FROM ((SELECT symbol FROM core_2_walk_referred) \
             UNION ALL (SELECT symbol FROM core_3_walk_held)) u) w CROSS JOIN LATERAL (SELECT ",
            " IS NOT NULL AS body, 0::bigint AS thing FROM ",
            // Its kept pairs are keyed by its thing (its symbol, thing 0).
            "w.symbol AS symbol, w.thing AS thing FROM core_3_walk_held w \
             WHERE ((w.symbol, w.thing) IN (SELECT symbol, thing FROM ",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(down_marked.contains(&step), "{step}: {down_marked}");
        }
        assert_own_sets_hashed(&down_marked, "down, marked");
        // Walked to from the child, a parent's rows are its things: each by
        // its key, a container by its symbol and type.
        let up = text(&reads[1].1.render(&vis, ReadLimit::one_more_than(8)));
        for step in [
            "FROM (SELECT DISTINCT symbol, thing FROM core_3_walk_referring WHERE thing <> 0) w \
             CROSS JOIN LATERAL (SELECT ",
            "AND symbols.id = w.symbol AND symbol_instances.id = w.thing) OFFSET 0) c LIMIT 500001)",
            "FROM (SELECT DISTINCT symbol FROM core_3_walk_referring WHERE thing = 0) w \
             CROSS JOIN LATERAL (SELECT ",
            // Up along containment from the child's own rows (§4h).
            "core_4_walk_holding AS MATERIALIZED (SELECT c.id AS near, c.symbol AS near_symbol, ",
            "FROM core_1_candidates c JOIN index.symbol_instances o",
            "FROM (SELECT DISTINCT symbol, thing FROM core_4_walk_holding WHERE thing <> 0) w \
             CROSS JOIN LATERAL (SELECT ",
            "FROM (SELECT DISTINCT symbol FROM core_4_walk_holding WHERE thing = 0) w \
             CROSS JOIN LATERAL (SELECT ",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(up.contains(&step), "{step}: {up}");
        }
        assert!(!up.contains("symbol_instances AS MATERIALIZED"), "{up}");
        let tested = text(&reads[3].1.render(&vis, ReadLimit::one_more_than(8)));
        for step in [
            "FROM (SELECT DISTINCT symbol FROM core_5_tested_pairs) d CROSS JOIN LATERAL (SELECT ",
            "AND symbols.id = d.symbol) LIMIT 1) hit)",
            // A held instance is a hit when it is a row of the leaf (§4h):
            // the leaf's predicate over the held row itself.
            "(SELECT g.own AS hit FROM (SELECT coalesce(",
            " AS own, symbols.id AS symbol FROM index.symbol_instances JOIN index.symbols ",
            // Round 2 tests the held instances once each.
            "FROM (SELECT DISTINCT id FROM core_12_second_held) d CROSS JOIN LATERAL (SELECT ",
            "AND symbol_instances.id = d.id) LIMIT 1) hit)",
            // The stream: the leaf's rows held (by thing) and every row of
            // the symbols referred to.
            "FROM (SELECT DISTINCT symbol FROM core_27_stream_referred) w CROSS JOIN LATERAL (SELECT ",
            "FROM (SELECT DISTINCT symbol, thing FROM core_26_stream_held WHERE thing <> 0) w \
             CROSS JOIN LATERAL (SELECT ",
            // ... of which the leaf, with no children, keeps the rows held
            // and those of the symbols referred to (unit W1).
            "WHERE ((c.id IN (SELECT id FROM core_26_stream_held)) IS TRUE \
             OR (c.symbol IN (SELECT symbol FROM core_27_stream_referred)) IS TRUE))",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(tested.contains(&step), "{step}: {tested}");
        }
        assert!(!tested.contains("ELSE EXISTS ("), "{tested}");
        // A tested leaf that says `symbol`: a held instance is a hit when
        // its symbol has a row of the leaf, the stream one drive by symbol.
        let tested_marked = CoreRead {
            root: CoreNode {
                given: Some(ids(&[1, 2, 3])),
                ..node(
                    1,
                    named("a"),
                    vec![CoreLine {
                        tested: Some(LeafTest {
                            per_row: 7,
                            total: 21,
                        }),
                        negated: false,
                        ..line(Edge::ALL, true, marked(node(2, named("b"), vec![])))
                    }],
                )
            },
            budgets: BUDGETS,
        };
        let tested_marked = text(&tested_marked.render(&vis, ReadLimit::one_more_than(8)));
        for step in [
            "(SELECT CASE WHEN g.own THEN true ELSE EXISTS (SELECT ",
            "AND symbols.id = g.symbol)) END AS hit FROM (SELECT coalesce(",
            "FROM (SELECT DISTINCT symbol FROM core_12_second_held) d CROSS JOIN LATERAL (SELECT ",
            "FROM (SELECT DISTINCT symbol FROM ((SELECT symbol FROM core_26_stream_held) \
             UNION ALL (SELECT symbol FROM core_27_stream_referred)) u) w CROSS JOIN LATERAL (SELECT ",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(tested_marked.contains(&step), "{step}: {tested_marked}");
        }
        assert_own_sets_hashed(&tested_marked, "tested, marked");
    }

    /// The cores the rows test reads on the agreement fixture
    /// (`sql/agreement.rs`: `/ops.h` and `/b.c`, a root and an ephemeral
    /// layer), each under its name.
    fn fixture_cores() -> Vec<(&'static str, CoreRead)> {
        use crate::db_diesel::mixins::{
            CompositeFilter, LeafNameMixin, SymbolTypeMixin, SYMBOL_TYPE_FUNCTION,
        };
        let any = || NodePredicate::and(vec![]);
        let func = || NodePredicate::leaf(SymbolTypeMixin::new(SYMBOL_TYPE_FUNCTION));
        let leaf_or = |a: &str, b: &str| {
            NodePredicate::new(CompositeFilter::or(vec![
                CompositeFilter::leaf(LeafNameMixin::new(a, false)),
                CompositeFilter::leaf(LeafNameMixin::new(b, false)),
            ]))
        };
        let line = |edge, beyond_is_child, node| CoreLine {
            tested: None,
            negated: false,
            edge,
            beyond_is_child,
            node,
            pair: None,
        };
        let given = |tag, raw: &[i64], predicate| CoreNode {
            given: Some(ids(raw)),
            ..node(tag, predicate, vec![])
        };
        let unfolded = |n: CoreNode| CoreNode {
            unfolded_only: true,
            ..n
        };
        let read = |root| CoreRead {
            root,
            budgets: BUDGETS,
        };
        let three_down = || {
            node(
                1,
                named("/b.c"),
                vec![line(
                    Edge::ALL,
                    true,
                    node(
                        2,
                        named("caller"),
                        vec![line(Edge::ALL, true, node(3, named("plain"), vec![]))],
                    ),
                )],
            )
        };
        let tested = |predicate, per_row, total| CoreNode {
            given: Some(ids(&[600, 610, 620, -620, 510, 10, 500])),
            ..node(
                1,
                any(),
                vec![CoreLine {
                    tested: Some(LeafTest { per_row, total }),
                    negated: false,
                    ..line(Edge::ALL, true, unfolded(node(2, predicate, vec![])))
                }],
            )
        };
        vec![
            (
                "two down",
                read(node(
                    1,
                    named("/b.c"),
                    vec![line(Edge::ALL, true, unfolded(node(2, any(), vec![])))],
                )),
            ),
            ("three down", read(three_down())),
            (
                "three down by reference",
                read(node(
                    1,
                    named("/ops.h"),
                    vec![line(
                        Edge::EVERY_REFERENCE,
                        true,
                        node(
                            2,
                            any(),
                            vec![line(
                                Edge::EVERY_REFERENCE,
                                true,
                                node(3, named("plain"), vec![]),
                            )],
                        ),
                    )],
                )),
            ),
            (
                "three up",
                read(node(
                    1,
                    named("plain"),
                    vec![line(
                        Edge::ALL,
                        false,
                        node(
                            2,
                            any(),
                            vec![line(Edge::HAS, false, node(3, named("/"), vec![]))],
                        ),
                    )],
                )),
            ),
            (
                "two up by reference",
                read(node(
                    1,
                    named("plain"),
                    vec![line(Edge::EVERY_REFERENCE, false, node(2, func(), vec![]))],
                )),
            ),
            (
                "four, branching",
                read(node(
                    1,
                    named("/b.c"),
                    vec![
                        line(
                            Edge::ALL,
                            true,
                            node(
                                2,
                                named("caller"),
                                vec![line(
                                    Edge::HAS,
                                    true,
                                    node(
                                        3,
                                        named("helper"),
                                        vec![line(
                                            Edge::ALL,
                                            true,
                                            node(4, named("plain"), vec![]),
                                        )],
                                    ),
                                )],
                            ),
                        ),
                        line(Edge::ALL, true, node(5, named("my_read"), vec![])),
                    ],
                )),
            ),
            (
                "given, both ways",
                read(CoreNode {
                    given: Some(ids(&[610, 31])),
                    ..node(
                        1,
                        any(),
                        vec![
                            line(Edge::ALL, true, node(2, named("plain"), vec![])),
                            line(Edge::ALL, true, given(3, &[620, -620], named("helper"))),
                            line(Edge::HAS, false, given(4, &[600], named("/b.c"))),
                        ],
                    )
                }),
            ),
            (
                "a ring: own rows between whole statements",
                read(node(
                    1,
                    leaf_or("caller", "helper"),
                    vec![
                        line(Edge::ALL, true, given(2, &[41, -41, 40], named("plain"))),
                        line(Edge::HAS, false, given(3, &[600], named("/b.c"))),
                    ],
                )),
            ),
            ("tested, any", read(tested(any(), 1, 4))),
            ("tested, wide", read(tested(any(), 100, 500_000))),
            ("tested, plain", read(tested(named("plain"), 1, 6))),
            (
                "cut walks",
                CoreRead {
                    root: three_down(),
                    budgets: WalkBudgets {
                        target_walk: 1,
                        extent_walk: 2,
                        root_rows: 1,
                    },
                },
            ),
            (
                "from all",
                CoreRead {
                    root: node(
                        1,
                        any(),
                        vec![line(Edge::ALL, true, node(2, named("plain"), vec![]))],
                    ),
                    budgets: WalkBudgets {
                        root_rows: 10_000,
                        ..BUDGETS
                    },
                },
            ),
            (
                "from all, cut",
                CoreRead {
                    root: node(
                        1,
                        any(),
                        vec![line(Edge::ALL, true, node(2, named("plain"), vec![]))],
                    ),
                    budgets: WalkBudgets {
                        root_rows: 3,
                        ..BUDGETS
                    },
                },
            ),
            (
                "names or'ed under a file",
                read(node(
                    1,
                    named("/b.c"),
                    vec![line(
                        Edge::HAS,
                        true,
                        node(2, leaf_or("plain", "helper"), vec![]),
                    )],
                )),
            ),
            (
                "empty",
                read(node(
                    1,
                    named("/b.c"),
                    vec![
                        line(Edge::ALL, true, node(2, named("caller"), vec![])),
                        line(Edge::ALL, true, node(3, named("gen_only"), vec![])),
                    ],
                )),
            ),
        ]
    }

    /// `(tag, id)` rows as the expectations below write them: `[(1, 2), …]`.
    fn parse_rows(text: &str) -> Vec<(i64, i64)> {
        let inner = text.trim().trim_start_matches('[').trim_end_matches(']');
        if inner.is_empty() {
            return Vec::new();
        }
        inner
            .trim_start_matches('(')
            .trim_end_matches(')')
            .split("), (")
            .map(|pair| {
                let (a, b) = pair.split_once(", ").expect("a pair");
                (a.parse().expect("a tag"), b.parse().expect("an id"))
            })
            .collect()
    }

    /// THE ROWS OF A COMPILED READ ARE THOSE OF THE TEXT BEFORE UNIT Q3:
    /// every core of [`fixture_cores`], under the root layer alone and with
    /// the ephemeral layer, read at a cap that keeps every row (100) and at
    /// two that may cut (8, 1), against the rows the text of `54d812f1`
    /// returned (recorded from it, [`EXPECTED_FIXTURE_ROWS`]: `(tag, id)`,
    /// marks and facts included, as a multiset).  A read no cap cuts returns
    /// exactly those rows.  Under a cap that counts SYMBOLS (unit U2) the
    /// rule is the cut's own: a statement the read does not call cut holds
    /// exactly the rows the uncut read gives it (one symbol may have more
    /// rows than the cap: it is whole); a cut statement holds some of them
    /// (cut reads stay unordered: which ones is the executor's); the facts
    /// are those recorded; every row is one of the rows the read returns
    /// uncut.
    ///
    /// Re-recorded at unit U3, the one change of answers since: a `has`
    /// line reaches the child's symbol, so a child walked to or tested
    /// along containment has every row of each symbol held (`names or'ed
    /// under a file`: `/b.c` holds 41, and 40 is the other row of its
    /// symbol), and a parent walked to from its child is reached from every
    /// instance of the child's symbols.  At the caps that cut, which
    /// symbols a cut statement keeps is the executor's.
    ///
    /// Re-recorded at unit W1: a child with no braces reached by `has`
    /// keeps the instances its parent's kept rows hold (`names or'ed under
    /// a file`: 41, not 40, the other row of its symbol).  At a cap of 1
    /// two cut reads keep other rows (the executor's choice).
    #[tokio::test(flavor = "current_thread")]
    async fn the_rows_of_a_core_are_those_of_the_text_before() -> anyhow::Result<()> {
        use crate::db_diesel::sql::agreement::{database, Fixture};
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;
        let mut seen = String::new();
        let mut kept_of: HashMap<String, CoreRows> = HashMap::new();
        for (context, eph) in f.contexts() {
            let vis = EphVisibility::combined(eph);
            for (name, read) in fixture_cores() {
                for cap in [100, 8, 1] {
                    let limit = ReadLimit::one_more_than(cap);
                    let rows: std::sync::Arc<Vec<(i64, i64)>> =
                        f.index.cached_load(read.render(&vis, limit)).await?;
                    // What the text before returned: the counts of rows
                    // walked are unit E8's, in place of its overflow row,
                    // which a step past its budget gave; the marks of a
                    // statement past the cap are unit U2's, in place of its
                    // `cap + 1` rows.
                    let rows_all = rows.to_vec();
                    let kept = CoreRows::of(&read, &rows_all);
                    let mut rows: Vec<(i64, i64)> = rows
                        .iter()
                        .copied()
                        .filter(|(tag, id)| {
                            *tag < WALKED_TAG
                                && !(*tag < 0 && (*id == 0 || *id == NOT_EVERY_INSTANCE_READ))
                        })
                        .collect();
                    if kept.walked.iter().any(|w| w.stopped()) {
                        rows.push((0, relation::PROBE_OVERFLOW));
                    }
                    rows.sort_unstable();
                    kept_of.insert(format!("{context} | {name} | {cap}"), kept);
                    seen.push_str(&format!("{context} | {name} | {cap} | {rows:?}\n"));
                }
            }
        }
        if std::env::var("ASKL_Q3_RECORD").is_ok() {
            eprintln!("RECORDED\n{seen}");
        }
        let split = |line: &str| -> (String, usize, Vec<(i64, i64)>) {
            let parts: Vec<&str> = line.splitn(4, " | ").collect();
            assert_eq!(parts.len(), 4, "{line}");
            (
                format!("{} | {}", parts[0], parts[1]),
                parts[2].parse().expect("a cap"),
                parse_rows(parts[3]),
            )
        };
        let expected: Vec<_> = EXPECTED_FIXTURE_ROWS.lines().map(split).collect();
        let got: Vec<_> = seen.lines().map(split).collect();
        assert_eq!(expected.len(), got.len(), "{seen}");
        let mut uncut: HashMap<String, Vec<(i64, i64)>> = HashMap::new();
        let mut cut_reads = 0;
        let mut whole_past_rows = 0;
        let of_tag = |rows: &[(i64, i64)], tag: i64| -> Vec<(i64, i64)> {
            rows.iter().copied().filter(|(t, _)| *t == tag).collect()
        };
        for ((read, cap, want), (read_got, cap_got, rows)) in expected.iter().zip(&got) {
            assert_eq!((read, cap), (read_got, cap_got));
            let at = format!("{read} at cap {cap}");
            let kept = &kept_of[&format!("{read} | {cap}")];
            let facts = |rows: &[(i64, i64)]| -> Vec<(i64, i64)> {
                rows.iter().copied().filter(|(tag, _)| *tag <= 0).collect()
            };
            // The marks of a tested leaf whose stream ran past its budget
            // and the overflow are recorded; the facts are the same.
            assert_eq!(facts(rows), facts(want), "{at}: marks and facts");
            if *cap == 100 {
                assert!(
                    kept.kept.iter().all(|k| !k.cut) || want.contains(&(0, 0)),
                    "{at}"
                );
                assert_eq!(rows, want, "{at}");
                uncut.insert(read.clone(), rows.clone());
                continue;
            }
            let whole = &uncut[read];
            let mut any_cut = false;
            for k in &kept.kept {
                let tag = k.tag as i64;
                let mine = of_tag(rows, tag);
                // Not every instance read (unit U2b) holds some of its rows, as a cut
                // statement does.
                if k.cut || k.not_every_instance_read {
                    any_cut = true;
                    for row in &mine {
                        assert!(
                            whole.contains(row),
                            "{at}: {row:?} is not a row of the read"
                        );
                    }
                } else {
                    assert_eq!(mine, of_tag(whole, tag), "{at}: statement {tag} is whole");
                    if mine.len() > *cap {
                        whole_past_rows += 1;
                    }
                }
            }
            if any_cut {
                cut_reads += 1;
            }
        }
        assert!(cut_reads > 3, "the caps cut reads: {cut_reads}");
        assert!(
            whole_past_rows > 3,
            "statements with more rows than the cap are whole: {whole_past_rows}"
        );
        Ok(())
    }

    const EXPECTED_FIXTURE_ROWS: &str = "\
roots | two down | 100 | [(1, 600), (2, 30), (2, 31), (2, 40), (2, 41), (2, 70), (2, 610), (2, 620)]
roots | two down | 8 | [(1, 600), (2, 30), (2, 31), (2, 40), (2, 41), (2, 70), (2, 610), (2, 620)]
roots | two down | 1 | [(1, 600), (2, 40), (2, 41), (2, 610)]
roots | three down | 100 | [(1, 600), (2, 610), (3, 40), (3, 41)]
roots | three down | 8 | [(1, 600), (2, 610), (3, 40), (3, 41)]
roots | three down | 1 | [(1, 600), (2, 610), (3, 40), (3, 41)]
roots | three down by reference | 100 | [(-2, 1), (-1, 1)]
roots | three down by reference | 8 | [(-2, 1), (-1, 1)]
roots | three down by reference | 1 | [(-2, 1), (-1, 1)]
roots | three up | 100 | [(1, 40), (1, 41), (2, 10), (2, 20), (2, 60), (2, 510), (3, 500), (4294967298, 10), (4294967298, 20), (4294967298, 60), (4294967298, 500), (4294967298, 510), (4294967298, 600), (4294967298, 610), (4294967298, 620), (4294967299, 500)]
roots | three up | 8 | [(1, 40), (1, 41), (2, 10), (2, 20), (2, 60), (2, 510), (3, 500), (4294967298, 10), (4294967298, 20), (4294967298, 60), (4294967298, 500), (4294967298, 510), (4294967298, 600), (4294967298, 610), (4294967298, 620), (4294967299, 500)]
roots | three up | 1 | [(1, 40), (1, 41), (2, 10), (2, 510), (3, 500), (4294967298, 10), (4294967298, 610), (4294967299, 500)]
roots | two up by reference | 100 | [(1, 40), (1, 41), (2, 610), (2, 620), (4294967298, 610), (4294967298, 620)]
roots | two up by reference | 8 | [(1, 40), (1, 41), (2, 610), (2, 620), (4294967298, 610), (4294967298, 620)]
roots | two up by reference | 1 | [(1, 40), (1, 41), (2, 610), (2, 620), (4294967298, 610), (4294967298, 620)]
roots | four, branching | 100 | [(1, 600), (2, 610), (3, 620), (4, 40), (4, 41), (5, 30), (5, 31)]
roots | four, branching | 8 | [(1, 600), (2, 610), (3, 620), (4, 40), (4, 41), (5, 30), (5, 31)]
roots | four, branching | 1 | [(1, 600), (2, 610), (3, 620), (4, 40), (4, 41), (5, 30), (5, 31)]
roots | given, both ways | 100 | [(1, 610), (2, 40), (2, 41), (3, 620), (4, 600)]
roots | given, both ways | 8 | [(1, 610), (2, 40), (2, 41), (3, 620), (4, 600)]
roots | given, both ways | 1 | [(1, 610), (2, 40), (2, 41), (3, 620), (4, 600)]
roots | a ring: own rows between whole statements | 100 | [(1, 610), (1, 620), (2, 40), (2, 41), (3, 600)]
roots | a ring: own rows between whole statements | 8 | [(1, 610), (1, 620), (2, 40), (2, 41), (3, 600)]
roots | a ring: own rows between whole statements | 1 | [(1, 610), (1, 620), (2, 40), (2, 41), (3, 600)]
roots | tested, any | 100 | [(1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100), (2, 110), (2, 510), (2, 610), (2, 620)]
roots | tested, any | 8 | [(1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100)]
roots | tested, any | 1 | [(1, 510), (1, 610), (2, 10), (2, 20)]
roots | tested, wide | 100 | [(1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100), (2, 110), (2, 510), (2, 610), (2, 620)]
roots | tested, wide | 8 | [(1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100)]
roots | tested, wide | 1 | [(1, 510), (1, 610), (2, 10), (2, 20)]
roots | tested, plain | 100 | [(1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 40), (2, 41)]
roots | tested, plain | 8 | [(1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 40), (2, 41)]
roots | tested, plain | 1 | [(1, 510), (1, 610), (2, 40), (2, 41)]
roots | cut walks | 100 | [(0, 0), (1, 600), (2, 610), (3, 40), (3, 41)]
roots | cut walks | 8 | [(0, 0), (1, 600), (2, 610), (3, 40), (3, 41)]
roots | cut walks | 1 | [(0, 0), (1, 600), (2, 610), (3, 40), (3, 41)]
roots | from all | 100 | [(1, 10), (1, 20), (1, 60), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 40), (2, 41)]
roots | from all | 8 | [(1, 10), (1, 20), (1, 60), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, 40), (2, 41)]
roots | from all | 1 | [(1, 10), (1, 610), (2, 40), (2, 41)]
roots | from all, cut | 100 | [(0, 0), (1, 10), (1, 20), (1, 500), (1, 510), (2, 40), (2, 41)]
roots | from all, cut | 8 | [(0, 0), (1, 10), (1, 20), (1, 500), (1, 510), (2, 40), (2, 41)]
roots | from all, cut | 1 | [(0, 0), (1, 20), (1, 510), (2, 40), (2, 41)]
roots | names or'ed under a file | 100 | [(1, 600), (2, 41), (2, 620)]
roots | names or'ed under a file | 8 | [(1, 600), (2, 41), (2, 620)]
roots | names or'ed under a file | 1 | [(1, 600), (2, 41), (2, 620)]
roots | empty | 100 | [(-1, 1), (-1, 3)]
roots | empty | 8 | [(-1, 1), (-1, 3)]
roots | empty | 1 | [(-1, 1), (-1, 3)]
chained | two down | 100 | [(1, 600), (2, -620), (2, -41), (2, 30), (2, 31), (2, 40), (2, 41), (2, 70), (2, 110), (2, 610), (2, 620)]
chained | two down | 8 | [(1, 600), (2, -620), (2, -41), (2, 30), (2, 31), (2, 40), (2, 41), (2, 70), (2, 110), (2, 610), (2, 620)]
chained | two down | 1 | [(1, 600), (2, -41), (2, 40), (2, 41), (2, 610)]
chained | three down | 100 | [(1, 600), (2, 610), (3, -41), (3, 40), (3, 41)]
chained | three down | 8 | [(1, 600), (2, 610), (3, -41), (3, 40), (3, 41)]
chained | three down | 1 | [(1, 600), (2, 610), (3, -41), (3, 40), (3, 41)]
chained | three down by reference | 100 | [(-2, 1), (-1, 1)]
chained | three down by reference | 8 | [(-2, 1), (-1, 1)]
chained | three down by reference | 1 | [(-2, 1), (-1, 1)]
chained | three up | 100 | [(1, -41), (1, 40), (1, 41), (2, 10), (2, 20), (2, 60), (2, 510), (3, 500), (4294967298, -620), (4294967298, 10), (4294967298, 20), (4294967298, 60), (4294967298, 500), (4294967298, 510), (4294967298, 600), (4294967298, 610), (4294967298, 620), (4294967299, 500)]
chained | three up | 8 | [(1, -41), (1, 40), (1, 41), (2, 10), (2, 20), (2, 60), (2, 510), (3, 500), (4294967298, -620), (4294967298, 10), (4294967298, 20), (4294967298, 60), (4294967298, 500), (4294967298, 510), (4294967298, 600), (4294967298, 610), (4294967298, 620), (4294967299, 500)]
chained | three up | 1 | [(1, -41), (1, 40), (1, 41), (2, 10), (2, 510), (3, 500), (4294967298, 10), (4294967298, 610), (4294967299, 500)]
chained | two up by reference | 100 | [(1, -41), (1, 40), (1, 41), (2, -620), (2, 610), (2, 620), (4294967298, -620), (4294967298, 610), (4294967298, 620)]
chained | two up by reference | 8 | [(1, -41), (1, 40), (1, 41), (2, -620), (2, 610), (2, 620), (4294967298, -620), (4294967298, 610), (4294967298, 620)]
chained | two up by reference | 1 | [(1, -41), (1, 40), (1, 41), (2, -620), (2, 610), (2, 620), (4294967298, -620), (4294967298, 610), (4294967298, 620)]
chained | four, branching | 100 | [(1, 600), (2, 610), (3, -620), (3, 620), (4, -41), (4, 40), (4, 41), (5, 30), (5, 31)]
chained | four, branching | 8 | [(1, 600), (2, 610), (3, -620), (3, 620), (4, -41), (4, 40), (4, 41), (5, 30), (5, 31)]
chained | four, branching | 1 | [(1, 600), (2, 610), (3, -620), (3, 620), (4, -41), (4, 40), (4, 41), (5, 30), (5, 31)]
chained | given, both ways | 100 | [(1, 610), (2, -41), (2, 40), (2, 41), (3, -620), (3, 620), (4, 600)]
chained | given, both ways | 8 | [(1, 610), (2, -41), (2, 40), (2, 41), (3, -620), (3, 620), (4, 600)]
chained | given, both ways | 1 | [(1, 610), (2, -41), (2, 40), (2, 41), (3, -620), (3, 620), (4, 600)]
chained | a ring: own rows between whole statements | 100 | [(1, -620), (1, 610), (1, 620), (2, -41), (2, 40), (2, 41), (3, 600)]
chained | a ring: own rows between whole statements | 8 | [(1, -620), (1, 610), (1, 620), (2, -41), (2, 40), (2, 41), (3, 600)]
chained | a ring: own rows between whole statements | 1 | [(1, -620), (1, 610), (1, 620), (2, -41), (2, 40), (2, 41), (3, 600)]
chained | tested, any | 100 | [(1, -620), (1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -620), (2, -41), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100), (2, 110), (2, 510), (2, 610), (2, 620)]
chained | tested, any | 8 | [(1, -620), (1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -41), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100)]
chained | tested, any | 1 | [(1, 510), (1, 610), (2, 10), (2, 20)]
chained | tested, wide | 100 | [(1, -620), (1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -620), (2, -41), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100), (2, 110), (2, 510), (2, 610), (2, 620)]
chained | tested, wide | 8 | [(1, -620), (1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -41), (2, 10), (2, 20), (2, 30), (2, 31), (2, 40), (2, 41), (2, 60), (2, 70), (2, 80), (2, 90), (2, 100)]
chained | tested, wide | 1 | [(1, 510), (1, 610), (2, 10), (2, 20)]
chained | tested, plain | 100 | [(1, -620), (1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -41), (2, 40), (2, 41)]
chained | tested, plain | 8 | [(1, -620), (1, 10), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -41), (2, 40), (2, 41)]
chained | tested, plain | 1 | [(1, 510), (1, 610), (2, -41), (2, 40), (2, 41)]
chained | cut walks | 100 | [(0, 0), (1, 600), (2, 610), (3, -41), (3, 40), (3, 41)]
chained | cut walks | 8 | [(0, 0), (1, 600), (2, 610), (3, -41), (3, 40), (3, 41)]
chained | cut walks | 1 | [(0, 0), (1, 600), (2, 610), (3, -41), (3, 40), (3, 41)]
chained | from all | 100 | [(1, -620), (1, 10), (1, 20), (1, 60), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -41), (2, 40), (2, 41)]
chained | from all | 8 | [(1, -620), (1, 10), (1, 20), (1, 60), (1, 500), (1, 510), (1, 600), (1, 610), (1, 620), (2, -41), (2, 40), (2, 41)]
chained | from all | 1 | [(1, 10), (1, 610), (2, -41), (2, 40), (2, 41)]
chained | from all, cut | 100 | [(0, 0), (1, 10), (1, 20), (1, 500), (1, 510), (2, -41), (2, 40), (2, 41)]
chained | from all, cut | 8 | [(0, 0), (1, 10), (1, 20), (1, 500), (1, 510), (2, -41), (2, 40), (2, 41)]
chained | from all, cut | 1 | [(0, 0), (1, 20), (1, 510), (2, -41), (2, 40), (2, 41)]
chained | names or'ed under a file | 100 | [(1, 600), (2, -620), (2, -41), (2, 41), (2, 620)]
chained | names or'ed under a file | 8 | [(1, 600), (2, -620), (2, -41), (2, 41), (2, 620)]
chained | names or'ed under a file | 1 | [(1, 600), (2, -620), (2, -41), (2, 41), (2, 620)]
chained | empty | 100 | [(-1, 1), (-1, 3)]
chained | empty | 8 | [(-1, 1), (-1, 3)]
chained | empty | 1 | [(-1, 1), (-1, 3)]
";

    /// The overflow row cuts every statement and their rows stay; a
    /// statement the read marks past the read cap (unit U2: more symbols
    /// than the cap, or rows past the kept-rows budget) is cut, and so is every
    /// statement read back out from it, not its siblings.  How many rows a
    /// statement came back with says nothing: one symbol may have many.
    #[test]
    fn a_cut_read_keeps_its_rows_as_a_lower_bound() {
        let leaf = |tag| node(tag, named("x"), vec![]);
        let line = |n| CoreLine {
            tested: None,
            negated: false,
            edge: Edge::ALL,
            beyond_is_child: true,
            node: n,
            pair: None,
        };
        // 1 { 2 { 3 } ; 4 }
        let read = CoreRead {
            root: node(
                1,
                named("x"),
                vec![
                    line(node(2, named("x"), vec![line(leaf(3))])),
                    line(leaf(4)),
                ],
            ),
            budgets: BUDGETS,
        };
        let cuts = |rows: &[(i64, i64)]| {
            CoreRows::of(&read, rows)
                .kept
                .iter()
                .map(|k| (k.tag, k.ids.ids().len(), k.cut))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (3, 7), (4, 8)]),
            vec![(1, 1, false), (2, 1, false), (3, 1, false), (4, 1, false)]
        );
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (2, 9), (2, 10), (3, 7), (4, 8)]),
            vec![(1, 1, false), (2, 3, false), (3, 1, false), (4, 1, false)]
        );
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (2, 9), (2, 10), (3, 7), (4, 8), (-2, 0)]),
            vec![(1, 1, false), (2, 3, true), (3, 1, true), (4, 1, false)]
        );
        assert_eq!(
            cuts(&[(1, 5), (0, relation::PROBE_OVERFLOW), (4, 8)]),
            vec![(1, 1, true), (2, 0, true), (3, 0, true), (4, 1, true)]
        );
        // NOT EVERY INSTANCE READ (unit U2b): every symbol, rows past the budget.  The
        // statement is not cut, it is in part; what is read out from it is
        // cut; its siblings are not.  A cut mark of the same statement wins.
        let parts = |rows: &[(i64, i64)]| {
            CoreRows::of(&read, rows)
                .kept
                .iter()
                .map(|k| (k.tag, k.cut, k.not_every_instance_read))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parts(&[
                (1, 5),
                (2, 6),
                (3, 7),
                (4, 8),
                (-2, NOT_EVERY_INSTANCE_READ)
            ]),
            vec![
                (1, false, false),
                (2, false, true),
                (3, true, false),
                (4, false, false)
            ]
        );
        assert_eq!(
            parts(&[
                (1, 5),
                (2, 6),
                (3, 7),
                (4, 8),
                (-2, NOT_EVERY_INSTANCE_READ),
                (-2, 0)
            ]),
            vec![
                (1, false, false),
                (2, true, false),
                (3, true, false),
                (4, false, false)
            ]
        );
        // A negative mark cuts its statement alone (a tested leaf whose
        // stream ran past its budget).
        assert_eq!(
            cuts(&[(1, 5), (2, 6), (3, 7), (4, 8), (-4, 0)]),
            vec![(1, 1, false), (2, 1, false), (3, 1, false), (4, 1, true)]
        );
        // The rows a bounded step walked (unit E8): within its budget they
        // cut nothing; one step past it cuts every statement, as the
        // overflow row does.
        let walked = |tag: i64, arm: WalkedArm, n: i64| (WALKED_TAG + ARMS * tag + arm.code(), n);
        let within = [
            (1, 5),
            (2, 6),
            (3, 7),
            (4, 8),
            walked(1, WalkedArm::Own, 500_000),
            walked(3, WalkedArm::Referred, 12),
            walked(3, WalkedArm::Contained, 0),
            walked(3, WalkedArm::Driven, 40),
        ];
        assert_eq!(
            cuts(&within),
            vec![(1, 1, false), (2, 1, false), (3, 1, false), (4, 1, false)]
        );
        assert_eq!(
            CoreRows::of(&read, &within).walked,
            vec![
                CoreWalked {
                    tag: 1,
                    from: 1,
                    arm: WalkedArm::Own,
                    rows: 500_000,
                    budget: 500_000
                },
                CoreWalked {
                    tag: 3,
                    from: 2,
                    arm: WalkedArm::Referred,
                    rows: 12,
                    budget: 500_000
                },
                CoreWalked {
                    tag: 3,
                    from: 2,
                    arm: WalkedArm::Contained,
                    rows: 0,
                    budget: 500_000
                },
                CoreWalked {
                    tag: 3,
                    from: 2,
                    arm: WalkedArm::Driven,
                    rows: 40,
                    budget: 500_000
                },
            ]
        );
        let past = [(1, 5), (4, 8), walked(4, WalkedArm::Referring, 30_001)];
        assert_eq!(
            cuts(&past),
            vec![(1, 1, true), (2, 0, true), (3, 0, true), (4, 1, true)]
        );
        assert!(CoreRows::of(&read, &past).walked[0].stopped());
        // A drive past its budget cuts every statement as a walk does.
        let driven = [(1, 5), (4, 8), walked(2, WalkedArm::Driven, 500_001)];
        assert_eq!(
            cuts(&driven),
            vec![(1, 1, true), (2, 0, true), (3, 0, true), (4, 1, true)]
        );
    }

    /// A LEAF TESTED PER ROW (unit A4f): the given parent's rows decided
    /// per row (a prefix of `per_row + 1` rows per arm, then a second round
    /// bounded by what the first did not read) and kept per thing, the leaf
    /// streamed from the
    /// rows kept to the read cap, each stream arm bounded by the extent
    /// budget; a mark of tag 0 for a row left undecided, a negative one for
    /// a stream past its budget; no walk of the line to the budget, no
    /// order, every layered table naming its layers.  A line marked tested
    /// from a parent that is not given is walked.
    #[test]
    fn a_tested_leaf_is_decided_per_row_and_streamed_to_the_cap() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let read = |given: Option<Vec<SymbolInstanceId>>| CoreRead {
            root: CoreNode {
                given,
                ..node(
                    1,
                    named("a"),
                    vec![CoreLine {
                        edge: Edge::ALL,
                        beyond_is_child: true,
                        node: CoreNode {
                            unfolded_only: true,
                            ..node(2, NodePredicate::and(vec![]), vec![])
                        },
                        tested: Some(LeafTest {
                            per_row: 7,
                            total: 21,
                        }),
                        negated: false,
                        pair: None,
                    }],
                )
            },
            budgets: BUDGETS,
        };
        let sql = text(&read(Some(ids(&[1, 2, 3]))).render(&vis, ReadLimit::one_more_than(4)));
        for step in [
            "core_4_tested_held AS MATERIALIZED (SELECT c.symbol AS symbol, ",
            " LIMIT 8) g) UNION ALL (SELECT NULL::boolean)) y) z WHERE z.hit IS NOT FALSE OR z.rn > 7 LIMIT 1) h",
            "core_5_tested_pairs AS MATERIALIZED (SELECT c.id AS near, x.symbol AS symbol FROM core_4_tested_held c CROSS JOIN LATERAL",
            " LIMIT 8) x WHERE c.held <> 1)",
            "greatest(21 - (SELECT coalesce(sum(held_read), 0) FROM core_9_tested \
               WHERE NOT (held = -1 AND refs <> 1)), 0)",
            "greatest(21 - (SELECT coalesce(sum(refs_read), 0) FROM core_9_tested \
               WHERE NOT (refs = -1 AND held <> 1)), 0)",
            "core_11_count_held AS MATERIALIZED (SELECT count(*) AS n FROM (SELECT 1 FROM core_10_open_held c ",
            "AND (SELECT n FROM core_11_count_held) <= greatest(",
            // Decided per thing: a row that relates keeps every place of
            // its container, and a row left undecided cuts the read only
            // when no row of its thing was decided.
            "core_21_decided AS MATERIALIZED (SELECT DISTINCT c.symbol AS symbol, c.thing AS thing \
               FROM core_9_tested c WHERE (c.id IN (",
            "FROM core_3_candidates c WHERE ((c.symbol, c.thing) IN \
               (SELECT symbol, thing FROM core_21_decided)) IS TRUE)",
            "(c.symbol, c.thing) NOT IN (SELECT symbol, thing FROM core_21_decided)",
            // Round 2 along containment tests the held INSTANCES
            // (`DECISIONS.md` §4h: a containment row reaches the held
            // instance), each once.
            "core_13_second_held_hits_instances AS MATERIALIZED (SELECT d.id AS id \
               FROM (SELECT DISTINCT id FROM core_12_second_held) d CROSS JOIN LATERAL (",
            " LIMIT 500001)",
            // The leaf's stream: every row of the symbols referred to, and
            // the leaf's rows held (by their things), each a bounded drive,
            // their union kept to the read cap as any statement's rows (unit
            // U2).
            "FROM (SELECT DISTINCT symbol FROM core_27_stream_referred) w",
            "FROM (SELECT DISTINCT symbol, thing FROM core_26_stream_held WHERE thing <> 0) w",
            "FROM (SELECT DISTINCT symbol FROM core_26_stream_held WHERE thing = 0) w",
            "core_31_stream AS MATERIALIZED ((SELECT ",
            // ... kept to the cap: the rows held, those of a symbol
            // referred to, and every row of a symbol no row of which is so
            // kept (unit W1).
            "core_33_kept_symbols AS MATERIALIZED (SELECT DISTINCT c.symbol AS symbol \
               FROM core_31_stream c WHERE (((c.id IN (SELECT id FROM core_26_stream_held)) IS TRUE \
               OR (c.symbol IN (SELECT symbol FROM core_27_stream_referred)) IS TRUE) \
               OR NOT (c.symbol IN (SELECT symbol FROM core_32_witnessed)) IS TRUE) LIMIT 5)",
            // The parent keeps the rows a hit decided (its places of a
            // container left undecided cut the read).
            "core_20_tested_yes AS MATERIALIZED (",
            "(c.thing = 0 OR (c.symbol, c.thing) NOT IN (SELECT symbol, thing FROM core_21_decided))",
            "(SELECT (0)::bigint, 0::bigint WHERE EXISTS (SELECT 1 FROM core_9_tested c",
            "(SELECT (-2)::bigint, 0::bigint WHERE (SELECT count(*) FROM core_26_stream_held) > 500000 \
               OR (SELECT count(*) FROM core_27_stream_referred) > 500000 \
               OR (SELECT count(*) FROM core_28_driven) > 500000 \
               OR (SELECT count(*) FROM core_29_driven) > 500000 \
               OR (SELECT count(*) FROM core_30_driven) > 500000)",
            "AND NOT symbols.folded, false)",
        ] {
            let step = step.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(sql.contains(&step), "{step}: {sql}");
        }
        assert!(
            !sql.contains("walk_referred AS") && !sql.contains("walk_held AS"),
            "the line is not walked: {sql}"
        );
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
        let walked = text(&read(None).render(&vis, ReadLimit::one_more_than(4)));
        assert!(
            walked.contains("walk_referred AS") && !walked.contains("tested"),
            "{walked}"
        );
    }

    /// THE FACTS OF AN EMPTY CORE (unit A5c): asked of every statement with
    /// a line beyond it, each behind the gate on the root's rows, the gate
    /// written first; nothing ordered, every layered table naming its
    /// layers.
    #[test]
    fn the_facts_of_an_empty_core_are_behind_the_gate() {
        let eph = eph();
        let vis = EphVisibility::combined(&eph);
        let line = |n| CoreLine {
            tested: None,
            negated: false,
            edge: Edge::ALL,
            beyond_is_child: true,
            node: n,
            pair: None,
        };
        // 1 { 2 { 3 } ; 4 ; 5 }
        let read = CoreRead {
            root: node(
                1,
                named("a"),
                vec![
                    line(node(2, named("b"), vec![line(node(3, named("c"), vec![]))])),
                    line(node(4, named("d"), vec![])),
                    line(node(5, named("e"), vec![])),
                ],
            ),
            budgets: BUDGETS,
        };
        let sql = text(&read.render(&vis, ReadLimit::one_more_than(8)));
        let gate = "WHERE NOT EXISTS (SELECT 1 FROM core_";
        // Statement 2 (one line): reaches and holds; statement 1 (the root,
        // three lines): reaches, alone and others per line; the leaves
        // nothing.
        for (tag, code) in [
            (-2, 1),
            (-2, 2),
            (-1, 1),
            (-1, 3),
            (-1, 5),
            (-1, 7),
            (-1, 4),
            (-1, 6),
            (-1, 8),
        ] {
            let row = format!("(SELECT ({tag})::bigint, {code}::bigint {gate}");
            assert!(sql.contains(&row), "{row}: {sql}");
        }
        // (A statement's own mark of a cut, `(-tag, 0)`, is no fact.)
        for absent in [
            "(SELECT (-1)::bigint, 2::bigint",
            "(SELECT (-3)::bigint, 1::bigint",
            "(SELECT (-3)::bigint, 2::bigint",
            "(SELECT (-4)::bigint, 1::bigint",
            "(SELECT (-5)::bigint, 1::bigint",
        ] {
            assert!(!sql.contains(absent), "{absent}: {sql}");
        }
        assert_eq!(sql.matches(gate).count(), 9, "{sql}");
        assert!(!sql.contains("ORDER BY"), "{sql}");
        let missing = crate::db_diesel::sql::layers_named::unnamed_layers(&sql);
        assert!(missing.is_empty(), "{missing:?}: {sql}");
    }

    /// The facts come back only when the root kept no row, and are told
    /// from the statements' rows (an ephemeral instance's id is negative)
    /// and from the marks; the facts not asked are derived.
    #[test]
    fn the_facts_are_read_from_their_rows() {
        let line = |n| CoreLine {
            tested: None,
            negated: false,
            edge: Edge::ALL,
            beyond_is_child: true,
            node: n,
            pair: None,
        };
        // 1 { 2 { 3 } ; 4 }
        let read = CoreRead {
            root: node(
                1,
                named("x"),
                vec![
                    line(node(2, named("x"), vec![line(node(3, named("x"), vec![]))])),
                    line(node(4, named("x"), vec![])),
                ],
            ),
            budgets: BUDGETS,
        };
        // Not empty: an ephemeral row of 3 and the root's row; no facts.
        let rows = CoreRows::of(&read, &[(1, 5), (3, -77), (2, 6), (4, 8)]);
        assert_eq!(rows.facts, None);
        assert_eq!(rows.kept[2].ids.ids().len(), 1);
        assert_eq!(rows.fact_rows, 0);
        // Empty: 2 reached rows that kept none; 1's first line passes alone.
        let facts = [
            CoreFact::Reaches(2),
            CoreFact::Reaches(1),
            CoreFact::Alone(1, 0),
        ];
        let raw: Vec<(i64, i64)> = facts.iter().map(|f| f.row()).collect();
        let rows = CoreRows::of(&read, &raw);
        assert_eq!(rows.fact_rows, 3);
        assert!(rows.kept.iter().all(|k| k.ids.ids().is_empty() && !k.cut));
        let f = rows.facts.expect("the root kept no row");
        assert_eq!(f.reaches(2), Some(true));
        assert_eq!(f.holds(2), Some(false));
        assert_eq!(f.alone(2, 0), Some(false), "one line: its survivors");
        assert_eq!(f.others(2, 0), Some(true), "one line: its candidates");
        assert_eq!(f.holds(1), Some(false), "the root kept none");
        assert_eq!(f.alone(1, 0), Some(true));
        assert_eq!(f.alone(1, 1), Some(false));
        assert_eq!(f.others(1, 0), Some(false), "two lines: the other alone");
        assert_eq!(f.others(1, 1), Some(true));
        assert_eq!(f.reaches(3), None, "a leaf is asked nothing");
        assert_eq!(f.alone(1, 2), None);
    }

    /// Every row of `predicate` under `vis`, as a probe that resolved reads
    /// them (no fold rule): the ids of a statement whole by its words.
    async fn rows_of_words(
        f: &crate::db_diesel::sql::agreement::Fixture,
        vis: &EphVisibility,
        predicate: &NodePredicate,
    ) -> Vec<SymbolInstanceId> {
        let mut q = build_current_id_query(vis);
        if let Some(expr) = predicate.compose_current(vis) {
            q = q.filter(expr);
        }
        let ids: Vec<i64> = f
            .rows(q.select(diesel::dsl::sql::<diesel::sql_types::BigInt>(
                "symbol_instances.id",
            )))
            .await;
        SymbolInstanceId::all(ids)
    }

    /// `read` with every statement beyond the root that has no line beyond
    /// it given by its words under `vis` (its ids every row of its
    /// predicate, [`CoreNode::by_words`]): the leaves unit P1 reads from the
    /// line to them.
    async fn leaves_by_words(
        f: &crate::db_diesel::sql::agreement::Fixture,
        vis: &EphVisibility,
        read: &CoreRead,
    ) -> CoreRead {
        fn leaves(node: &CoreNode, out: &mut Vec<(usize, NodePredicate)>) {
            for line in &node.beyond {
                if line.node.beyond.is_empty() {
                    out.push((line.node.tag, line.node.predicate.clone()));
                }
                leaves(&line.node, out);
            }
        }
        fn mark(node: &mut CoreNode, given: &HashMap<usize, Vec<SymbolInstanceId>>) {
            if let Some(ids) = given.get(&node.tag) {
                node.given = Some(ids.clone());
                node.by_words = true;
            }
            for line in &mut node.beyond {
                mark(&mut line.node, given);
            }
        }
        let mut found = Vec::new();
        leaves(&read.root, &mut found);
        let mut given = HashMap::new();
        for (tag, predicate) in found {
            given.insert(tag, rows_of_words(f, vis, &predicate).await);
        }
        let mut read = read.clone();
        mark(&mut read.root, &given);
        read
    }

    /// Every statement's tag, from the root.
    fn tags(node: &CoreNode) -> Vec<usize> {
        let mut out = vec![node.tag];
        for line in &node.beyond {
            out.extend(tags(&line.node));
        }
        out
    }

    /// The rows of a read but its counts of rows walked: each statement's
    /// rows, the marks and the facts, sorted.
    fn answer_rows(rows: &[(i64, i64)]) -> Vec<(i64, i64)> {
        let mut rows: Vec<(i64, i64)> = rows
            .iter()
            .copied()
            .filter(|(tag, _)| *tag < WALKED_TAG)
            .collect();
        rows.sort_unstable();
        rows
    }

    /// UNIT P1, THE AGREEMENT: A LEAF WHOLE BY ITS WORDS READS THE SAME ROWS
    /// IN EITHER FORM.  Every core of [`fixture_cores`] with each of its
    /// leaves given by its words ([`leaves_by_words`]: given ids, a
    /// container's places among them, a walked leaf made a given one), as it
    /// is and with each statement marked `symbol` in turn, under the root
    /// layer alone and with the ephemeral layer, at a cap that keeps every
    /// row and at two that cut: read by the ids (the shape before P1,
    /// [`GivenSide::Ids`]), by the words whatever the counts
    /// ([`GivenSide::Words`]) and as the engine reads it
    /// ([`GivenSide::Decided`]).  Where nothing is cut the three return the
    /// same rows, marks and facts; at a cap that cuts, the same marks and
    /// facts, and the same rows of every statement the read does not call
    /// cut (which rows a cut statement keeps is the executor's).
    #[tokio::test(flavor = "current_thread")]
    async fn a_leaf_whole_by_its_words_reads_the_rows_of_its_ids() -> anyhow::Result<()> {
        use crate::db_diesel::sql::agreement::{database, Fixture};
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;
        let (mut compared, mut words_taken, mut marked) = (0, 0, 0);
        for (context, eph) in f.contexts() {
            let vis = EphVisibility::combined(eph);
            for (name, read) in fixture_cores() {
                let read = leaves_by_words(&f, &vis, &read).await;
                let mut reads = vec![(name.to_string(), read.clone())];
                for tag in tags(&read.root) {
                    reads.push((format!("{name}, {tag} marked"), read.with_symbol(tag)));
                }
                for (label, read) in reads {
                    for cap in [100, 8, 1] {
                        let limit = ReadLimit::one_more_than(cap);
                        let at = format!("{context} | {label} | {cap}");
                        let mut got = Vec::new();
                        for side in [GivenSide::Ids, GivenSide::Words, GivenSide::Decided] {
                            let rows: std::sync::Arc<Vec<(i64, i64)>> = f
                                .index
                                .cached_load(read.render_as(&vis, limit, side))
                                .await?;
                            got.push((side, rows.to_vec()));
                        }
                        let (_, ids) = &got[0];
                        let kept = CoreRows::of(&read, ids);
                        for (side, rows) in &got[1..] {
                            let other = CoreRows::of(&read, rows);
                            assert_eq!(
                                kept.walked.iter().any(|w| w.stopped()),
                                other.walked.iter().any(|w| w.stopped()),
                                "{at} {side:?}: a step past its budget"
                            );
                            assert_eq!(kept.facts, other.facts, "{at} {side:?}: facts");
                            let marks = |rows: &[(i64, i64)]| -> Vec<(i64, i64)> {
                                answer_rows(rows)
                                    .into_iter()
                                    .filter(|(t, _)| *t <= 0)
                                    .collect()
                            };
                            assert_eq!(marks(ids), marks(rows), "{at} {side:?}: marks and facts");
                            assert_eq!(kept.kept.len(), other.kept.len(), "{at} {side:?}");
                            for (a, b) in kept.kept.iter().zip(&other.kept) {
                                assert_eq!(
                                    (a.tag, a.cut, a.not_every_instance_read),
                                    (b.tag, b.cut, b.not_every_instance_read),
                                    "{at} {side:?}"
                                );
                                if !a.cut && !a.not_every_instance_read {
                                    assert_eq!(a.ids, b.ids, "{at} {side:?}: {} is whole", a.tag);
                                }
                            }
                            if kept
                                .kept
                                .iter()
                                .all(|k| !k.cut && !k.not_every_instance_read)
                            {
                                assert_eq!(answer_rows(ids), answer_rows(rows), "{at} {side:?}");
                            }
                        }
                        compared += 1;
                        if label.contains("marked") {
                            marked += 1;
                        }
                        // Which form the engine's read took: the ids form's
                        // given step reads nothing when the words form is.
                        let text = text(&read.render(&vis, limit));
                        if text.contains("_side AS MATERIALIZED") {
                            words_taken += 1;
                        }
                    }
                }
            }
        }
        assert!(compared > 300, "{compared}");
        assert!(marked > 200, "{marked}");
        assert!(
            words_taken > 100,
            "reads that decide between the forms: {words_taken}"
        );
        Ok(())
    }

    /// `EXPLAIN (ANALYZE)` of a query, as text lines.
    struct Explained<Q>(Q);

    impl<Q> diesel::query_builder::QueryId for Explained<Q> {
        type QueryId = ();
        const HAS_STATIC_QUERY_ID: bool = false;
    }

    impl<Q> diesel::query_builder::Query for Explained<Q> {
        type SqlType = diesel::sql_types::Text;
    }

    impl<Q: diesel::query_builder::QueryFragment<Pg>> diesel::query_builder::QueryFragment<Pg>
        for Explained<Q>
    {
        fn walk_ast<'b>(
            &'b self,
            mut out: diesel::query_builder::AstPass<'_, 'b, Pg>,
        ) -> diesel::QueryResult<()> {
            out.push_sql("EXPLAIN (ANALYZE, COSTS OFF, TIMING OFF, SUMMARY OFF) ");
            self.0.walk_ast(out.reborrow())
        }
    }

    /// Whether the step `name` read a table, in the lines of an `EXPLAIN
    /// (ANALYZE)`: some scan of its plan, outside the one-time conditions it
    /// reads (`InitPlan`), ran (a step under a false one-time condition
    /// reads nothing: its scans say `never executed`).
    fn ran(plan: &[String], name: &str) -> bool {
        let indent = |l: &str| l.len() - l.trim_start().len();
        let at = plan
            .iter()
            .position(|l| l.trim() == format!("CTE {name}"))
            .unwrap_or_else(|| panic!("no step {name} in\n{}", plan.join("\n")));
        let mut init: Option<usize> = None;
        for line in &plan[at + 1..] {
            let depth = indent(line);
            if depth <= indent(&plan[at]) {
                break;
            }
            if let Some(i) = init {
                if depth > i {
                    continue;
                }
                init = None;
            }
            if line.trim_start().starts_with("InitPlan") {
                init = Some(depth);
                continue;
            }
            if line.contains("Scan on") && !line.contains("never executed") {
                return true;
            }
        }
        false
    }

    /// UNIT P1, THE FIXTURE CASE: ONE SYMBOL WITH MANY ROWS UNDER A `has`
    /// LINE FROM A SMALL PARENT.  `many` is one function with 31 rows: one
    /// in `/b.c`, thirty in `/m.c`.  `/b.c { has many }`, both whole by
    /// their words: the walk from the file reaches 8 rows, fewer than the 31
    /// given, so the read takes the words form (the ids form's given step is
    /// never executed, the drive from the walk is) and keeps the file and
    /// the one row it holds.  `/m.c { has many }`: the walk reaches 30 rows,
    /// still fewer, and keeps the thirty.  `/b.c { has helper }`, `helper`
    /// one row: the walk reaches more than one, so the ids are read (the
    /// words form's drives never are).  Each answer is the one the ids form
    /// gives.
    #[tokio::test(flavor = "current_thread")]
    async fn one_symbol_with_many_rows_under_a_small_parent_is_read_from_the_parent(
    ) -> anyhow::Result<()> {
        use crate::db_diesel::mixins::{SymbolTypeMixin, SYMBOL_TYPE_FUNCTION};
        use crate::db_diesel::sql::agreement::{database, Fixture};
        use diesel::connection::SimpleConnection;
        use diesel::Connection;
        let docker = testcontainers::clients::Cli::default();
        let (_node, url) = database(&docker).await?;
        let f = Fixture::load(&url).await?;
        let mut many = String::from(
            "SET search_path TO index, public;
             INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash, layer)
             VALUES (3, 1, 'm.c', '/m.c', 'cc', 'hm', 1000001);
             INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope, layer)
             VALUES (63, '/m.c', 1, 2, NULL, 1000001), (64, 'many', 1, 1, 1, 1000001);
             INSERT INTO symbol_instances
                 (id, symbol, object_id, offset_range, content_range, instance_type, layer, nesting_level, dfs_enter, dfs_exit)
             VALUES (700, 63, 3, int4range(0, 4000), int4range(0, 4000), 6, 1000001, 0, 1024, 65536),
                    (690, 64, 2, int4range(1000, 1050), int4range(1000, 1050), 1, 1000001, 1, 15360, 16384)",
        );
        for k in 0..30 {
            many.push_str(&format!(
                ", ({}, 64, 3, int4range({}, {}), int4range({1}, {2}), 1, 1000001, 1, {}, {})",
                701 + k,
                100 * k,
                100 * k + 50,
                2048 + 1024 * k,
                2048 + 1024 * k + 512
            ));
        }
        many.push(';');
        diesel::pg::PgConnection::establish(&url)?.batch_execute(&many)?;
        let vis = EphVisibility::combined(&f.roots);
        let func = |name: &str| {
            NodePredicate::and(vec![
                crate::db_diesel::mixins::CompositeFilter::leaf(SymbolTypeMixin::new(
                    SYMBOL_TYPE_FUNCTION,
                )),
                crate::db_diesel::mixins::CompositeFilter::leaf(ExactNameMixin::new(name)),
            ])
        };
        let whole = |tag, predicate: NodePredicate, beyond| CoreNode {
            by_words: true,
            ..node(tag, predicate, beyond)
        };
        let core = |file: &str, child: &str| CoreRead {
            root: whole(
                1,
                named(file),
                vec![CoreLine {
                    edge: Edge::HAS,
                    beyond_is_child: true,
                    node: whole(2, func(child), vec![]),
                    tested: None,
                    negated: false,
                    pair: None,
                }],
            ),
            budgets: BUDGETS,
        };
        let limit = ReadLimit::one_more_than(100);
        for (file, child, words, want) in [
            ("/b.c", "many", true, vec![(1, 600), (2, 690)]),
            (
                "/m.c",
                "many",
                true,
                std::iter::once((1, 700))
                    .chain((701..=730).map(|id| (2, id)))
                    .collect(),
            ),
            ("/b.c", "helper", false, vec![(1, 600), (2, 620)]),
        ] {
            let read = leaves_by_words(&f, &vis, &core(file, child)).await;
            let mut read = read;
            read.root.given = Some(rows_of_words(&f, &vis, &named(file)).await);
            let given = read.root.beyond[0].node.given.clone().unwrap_or_default();
            assert_eq!(given.len(), if child == "many" { 31 } else { 1 }, "{child}");
            let at = format!("{file} {{ has {child} }}");
            // The answer, as the ids form gives it.
            for side in [GivenSide::Decided, GivenSide::Ids] {
                let rows: std::sync::Arc<Vec<(i64, i64)>> = f
                    .index
                    .cached_load(read.render_as(&vis, limit, side))
                    .await?;
                assert_eq!(answer_rows(&rows), want, "{at} {side:?}");
            }
            // The plan it chose.
            let plan: Vec<String> = f.rows(Explained(read.render(&vis, limit))).await;
            let steps: Vec<String> = plan
                .iter()
                .filter_map(|l| l.trim().strip_prefix("CTE ").map(str::to_string))
                .collect();
            let given_ids = steps
                .iter()
                .filter(|s| s.ends_with("_given"))
                .nth(1)
                .expect("the leaf's ids step");
            let side = steps
                .iter()
                .position(|s| s.ends_with("_side"))
                .expect("a side");
            let drives: Vec<&String> = steps[side..]
                .iter()
                .take_while(|s| !s.ends_with("_given"))
                .filter(|s| s.ends_with("_driven"))
                .collect();
            assert!(!drives.is_empty(), "{at}: {steps:?}");
            assert_eq!(
                ran(&plan, given_ids),
                !words,
                "{at}: the ids\n{}",
                plan.join("\n")
            );
            for drive in drives {
                assert_eq!(
                    ran(&plan, drive),
                    words,
                    "{at}: {drive}\n{}",
                    plan.join("\n")
                );
            }
        }
        Ok(())
    }
}
