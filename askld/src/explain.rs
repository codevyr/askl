//! `askl explain`: what the engine built from one query and what it did with
//! it on the database, printed as numbered values, in two parts, in one line
//! shape, in tokens.
//!
//! THE LAW: **the IR part is everything the parsed query determines; the
//! execution part is everything that happened on the database, printed in
//! the order it happened.**  The IR part ([`IrPart`]) is built by
//! [`crate::plan::build::of_query`], from the parse alone, with no database;
//! the execution starts from the same function and keeps what it returned
//! ([`ExecutionContext::ir`]), so the IR part of an executed query is, byte
//! for byte, the IR part printed from a fresh parse of it (held by the
//! tests).  The execution part ([`Execution`]) is rendered from what the
//! execution left behind and nothing else: the request's probe facts
//! ([`crate::statement::probe::ProbeFacts`]), the placement the engine made
//! of each tree, as it kept it
//! ([`crate::statement::compiled::CompiledFacts::placements`]), what the
//! compiled cores read and kept, each statement's final selection, the SQL
//! trace of the request (every statement it issued, with who it was issued
//! for: [`index::db_diesel::sql_trace::Issuer`]) and the answer.  It
//! computes nothing the engine did not.  The server answers `POST
//! /query?format=explain` with it (`text/plain`); the tests keep snapshots
//! of it ([`Style::Snapshot`]).
//!
//! ## The line grammar
//!
//! **Every line is an operation, then the one thing it is about, then named
//! attributes, then ` : ` and its type.**
//!
//! ```text
//! line     := heading | value | plain | detail | entry | prose | blank
//! heading  := label ":" (" " attr)*          -- limits:, start of %1:, …
//! value    := name " = " body                -- name: %n, or Rk (a placed read)
//! plain    := body                           -- at the margin: a core, a stop
//! detail   := "     " body                   -- belongs to the line above
//! entry    := "       " body                 -- a context entry of a record
//! prose    := "     " text                   -- only under warnings:, error:
//! body     := op [" " subject] (" " attr)* [" : " type]
//! subject  := ref (" " ref)* | quoted (" " quoted)* | word
//! attr     := word | "#" hex | key "=" atom ("," atom)*   -- a bare word is a flag
//! atom     := ref | n | n "+" | n "/" n | ref "(" n ")" | word | Row
//!           | word ":" ref | quoted | n "." ddd "ms" | "?" | size | size "/" n
//! size     := (n | [n] ".." n | n "..") ["~" n] | "~" n | "?"   -- an estimate (unit E6)
//! type     := "Set<" Row [", " mode] ">" [" " n] | mode
//! mode     := whole | cut | runtime
//! quoted   := "`" text "`"                   -- the query's own words; a backtick inside doubled
//! word     := [a-z][a-z0-9_]* ("|" word)*    -- "|" joins relationship words only
//! ```
//!
//! The type is always last, so ` : ` splits a line in two, and nothing
//! before it holds a space but between parts (the record's fields are
//! padded to one column).  `n+` is a count that stopped: more than n.
//! `n/b` is a count against its budget.  An estimate's size is `n`
//! measured, `l..h` (`..h` from 0) between two ends, `l..` at least `l`, a
//! guess `~g` after what is known (`~g` alone: nothing else), `?` nothing
//! known; a work is its rows over its budget.  `%m(k)` is a value with k
//! instances.  `word:%n` is a step that names a value.  The only text that
//! is not tokens is in backticks (the query's own words) or is prose: the
//! query under `query:`, the notices under `warnings:` as the user gets
//! them, the failure under `error:`, the `sections=` refusal, and the
//! meanings in the legend (below).  The tests parse every line of every
//! snapshot with this grammar, and the legend's lines with its own
//! (`explain_test::every_line_parses`).
//!
//! ## The vocabulary
//!
//! Every token is one lowercase word that names one thing; a token is
//! spelled like a word of the query language only when it stands for that
//! word (`some`, `quiet`, `context`, `project`, `all`, …).  Each family is
//! an enum of [`vocab`] with the token's `word()` and its `meaning()`, the
//! sentence the token stands for; the printer writes tokens only through
//! them.  The families: the operation of a line ([`vocab::Op`]), the
//! record's fields ([`vocab::Field`]), the role ([`vocab::Role`]) and why
//! a statement is required ([`vocab::RoleWhy`]), the kinds of a context
//! entry ([`vocab::Entry`]), an operand's source ([`vocab::Source`]), why
//! a root ([`vocab::RootWhy`]), a placed read's stage ([`vocab::Stage`]),
//! driver ([`vocab::Driver`]) and mode ([`vocab::Mode`]), a walk's kind
//! ([`vocab::WalkKind`]), why a stop ([`vocab::StopWhy`]), how a compiled
//! read kept a statement ([`vocab::KeptHow`]), a SQL statement's step ([`vocab::Step`]), path
//! ([`vocab::Path`]), cache branch ([`vocab::Branch`]) and cache outcome
//! ([`vocab::Cache`]), the bare flags ([`vocab::Flag`]) and the keys
//! ([`vocab::Key`]).  The relationship words (`has`, `refs`, `calls`, …)
//! are the query's, joined by `|`; the row types (`Instance`, `Reference`)
//! are the IR's type names.
//!
//! A value is written `%n = …`; values are numbered in the order they are
//! printed, the IR's first, so the IR's numbers do not depend on the run
//! and an execution line names an IR value (a statement, a condition, an
//! operand), a probe or a compiled read by number.  A placed read is named
//! `Rk`.
//!
//! ## The format
//!
//! ```text
//! askl explain
//! query:
//!    1 | mod("modx") { some { "lock" } }
//!
//! == IR ==
//! %1 = statement `mod("modx") { … }` line=1 : Set<Instance>
//!      in       top
//!      role     required why=start
//!      own      `mod("modx")`
//!      relates  none
//!      context  none
//! %2 = statement `some { … }` line=1 : Set<Instance>
//!      in       %1
//!      some
//!      role     required why=some
//!      own      none
//!      relates  has|refs|declares|holds bare
//!      context  none
//! %3 = statement `"lock"` line=1 : Set<Instance>
//!      …
//! %4 = condition %2 in=%1 edge=has|refs|declares|holds visits=Reference,Instance bodies : Set<Instance>
//! %5 = condition %3 in=%2 edge=has|refs|declares|holds visits=Reference,Instance bodies : Set<Instance>
//! core %1 %2 %3 lines=%4,%5
//!
//! == execution ==
//! limits: read=5 keeps=50 probe=5 edge=0 symbols=0
//! budgets: target=30000 extent=500000 all=10000 tests=48 depth=8
//!
//! preparation:
//! %6 = read cached_read plain #bfc7f4e051b644ca nolimit
//!
//! start of %1:
//! probes:
//! %7 = probe %1 : Set<Instance, whole> 1
//! %8 = read %1 step=probe:%7 cached_read plain #dca488b56bf01fed limit=6 rows=1 : whole
//! %9 = probe %3 : Set<Instance, whole> 1
//! %10 = read %3 step=probe:%9 cached_read plain #ae555f65db1549f2 limit=6 rows=1 : whole
//! counts:
//! %11 = read %1 step=count cached_read plain #67441becfeb15015 nolimit
//! …
//! placement:
//! core %1 %2 %3 root=%1 why=cheapest rows=1
//! R1 = read %1 driver=own : whole
//! R2 = read %3 driver=own : whole
//! R3 = read %4 driver=walk from=%1 : whole
//!      arm refs kind=extent budget=500000 visits=Reference count=1
//!      arm has kind=extent budget=500000 visits=Instance count=10
//!      test %2 depth=1
//!      test %5 depth=2
//!      ids %3 fenced
//!
//! reads of %1:
//! compiled:
//! core %1 %2 %3 root=%1
//! %14 = compiled %1
//!      kept %1 how=ids : Set<Instance, whole> 1
//!      kept %2 how=walk along=%4 from=%1 : Set<Instance, whole> 1
//!      kept %3 how=ids along=%5 from=%2 : Set<Instance, whole> 1
//! %15 = read %1 step=compiled:%14 cached_read plain #b95884257f7eaf9d nolimit
//! %16 = read %1 step=rows:%14 cached_read persistent #17adc25f033687c1 limit=6 rows=0 : whole
//! …
//!
//! results:
//! value %1 symbols=1 : Set<Instance, whole> 1
//! value %2 symbols=1 : Set<Instance, whole> 1
//! value %3 symbols=1 : Set<Instance, whole> 1
//!
//! after the statements:
//! %28 = read step=answer cached_read persistent #1dd4e09a966a2651 nolimit
//! %29 = read step=answer cached_read persistent #4ef2decde04c65a1 nolimit
//!
//! answer:
//!      totals instances=3 symbols=3 shown=3 references=2 edges=2 containment=1
//! warnings:
//!      none
//! ```
//!
//! Timed (what the server answers: [`Execution::elapsed`] is given), each
//! read ends with how long it took, before its type, and the explanation
//! with the request's time and its slowest reads:
//!
//! ```text
//! %8 = read %1 step=probe:%7 cached_read plain miss #dca488b56bf01fed limit=6 rows=1 took=0.412ms : whole
//! …
//! warnings:
//!      none
//!
//! time:
//!      request took=880.412ms statements=21 summed=2869.375ms
//! slowest:
//!      slow %17 took=221.740ms for=%1 step=rows:%14 cached_read persistent #7094a47168d73c64
//!      …
//! ```
//!
//! The first line, then `query:`, the query with its line numbers: every
//! `line=N` below is one of these.
//!
//! ### The IR part
//!
//! `== IR ==`, then every instruction of the IR in number order, then one
//! line per core.  Nothing in it is a fact of a run: no mode, no count, no
//! root, no placed read, no probe, no read, no time.
//!
//! - **A statement** (`%n = statement `…` line=N : Set<Instance>`), every
//!   statement of the query in pre-order (a statement, then the statements
//!   of its braces): its own words (`{ … }` stands for its braces), the
//!   line they start on, and its row type (`Set<Symbol>` for a statement
//!   written with `symbol`, which stands for symbols), with no mode (a mode says what a
//!   read returned; nothing of the IR has been read).  Then its record, one
//!   field per line:
//!   - `in %p`, the statement whose braces hold it, or `in top`;
//!   - `quiet`, written with `quiet`: computed and not drawn, its braces
//!     neither (decision 23);
//!   - `drawn `forced(…)``, a line drawn from its parent that requires
//!     nothing;
//!   - `some`, written with `some`;
//!   - `role required why=…` or `role optional`: a statement is required
//!     when it names a start (`why=start`), is written with `some`
//!     (`why=some`), or lies between two that do (`why=between`); the
//!     required statements of a top-level statement are its core; every
//!     other statement is optional (decision 7);
//!   - `own`, the terms it wrote itself, each quoted, or `own none`;
//!   - `relates`, its relationship to the statement it is in: the words
//!     that asked for it joined by `|` (`` `any(relationship)` `` quoted)
//!     with `line=N`, and `carried` when they reach the braces below too;
//!     `<edge> bare` with the edge read when no word was written; `none` at
//!     the top level;
//!   - `context`, the record of its block, what the `context` lines of the
//!     blocks around it hold for it, one entry per line, `<kind> `term`
//!     line=N`: the settings in force by kind (`project`, `package`,
//!     `type`, `all`, `relationship`; a setting cancelled by `any(kind)` is
//!     the setting of its kind), then the hidden list and what is shown
//!     again, outside in (`hidden`, `shown`), the `limits`, the `label`s and
//!     a `nesting` marker; only what holds for the statement, so not a
//!     setting its own term of the kind, its own relationship word, its own
//!     limit or nesting marker replaced
//!     ([`crate::statement::context::BlockContext::holding`]); `context
//!     none` when nothing holds for it.
//! - **A `context` line** (`%n = context `…` line=N`): numbered among the
//!   statements, where it is written, and no instruction of the IR: no
//!   record, no role, no type.  What it holds shows in the records of the
//!   statements it holds for.
//! - **A condition** (`%n = condition %c in=%p edge=… visits=… :
//!   Set<Instance>`): the line by which `%c` is reached from `%p`, both of a
//!   core, as a read of its own; `edge=` the relationship words its test
//!   admits ([`Edge::words`]: `has`, then `refs` for every ordinary
//!   reference or the role words `calls`, `writes`, `takes`, then
//!   `declares`, `holds`; a bare `{ }` admits all four), `visits=` the row
//!   types that read visits, and `bodies`: both ends are required, so the
//!   line selects its parent, and starts only where what the parent stands
//!   for has a body: an instance that has one, or, when the parent says
//!   `symbol`, any instance of a symbol that has one (`DECISIONS.md` §4j,
//!   units BE and BS; one word for both: the statement's own line shows
//!   its mark).  An optional statement
//!   found from its child says `bodies` after its `driver=kept from=`, for
//!   the same reason; one listed from its parent does not.
//! - **An operand** (`%n = operand %s source=… text=`…` [from=%d] :
//!   Set<Symbol>`): a source of statement `%s`: `source=label` with the
//!   statement `from=` that defines it, `undefined` (a label not defined),
//!   `materialised` (into a layer), `all` (every row).
//! - **A core** (`core %1 %2 %3 lines=%4,%5`): the required statements of
//!   one top-level statement joined by their conditions, and those
//!   conditions; a drawn statement is not joined to its parent.  Read from
//!   the IR alone ([`crate::plan::place::cores`]); the placement chooses
//!   each core's root.
//!
//! ### The execution part
//!
//! `== execution ==`, then the request's caps and budgets, then what the
//! engine did, in the order it did it.  A heading is printed only when
//! something stands under it; a tree the run did nothing for (a `context`
//! line) prints none.
//!
//! - `limits:` the request's `read=` cap (a read cut at it is `cut`),
//!   `probe=` cap (a probe resolves at most this many instances),
//!   per-node `edge=` cap (`0`: none) and per-statement `symbols=` cap (the
//!   answer shows at most this many symbols of each statement, and its edges
//!   are read among them; `0`: none).
//! - `budgets:` the budgets the plan is placed under
//!   ([`crate::plan::Budgets`]): a walk from a `target=` in references, an
//!   `extent=` walk in rows, `tests=` K tests and `depth=` D levels in one
//!   read.
//! - `preparation:` the reads issued before the query ran: the root layers.
//! - `start of %t:` for each top-level statement `%t`, in the order written,
//!   what the engine did to start its tree (`run_trees`):
//!   `materialise:` the reads that made its ephemeral layers (phase M);
//!   `probes:` wave 0, each probe followed by its reads; `given:` the rows
//!   of the label uses of the cores the compiled core takes, read before the
//!   tree is placed (unit C1); `counts:` the walks
//!   counted to choose a compiled core's root (unit A4d); `placement:` the
//!   placement the engine made of the tree right after them, as it kept it
//!   (none for a tree it did not place: the execution failed before it);
//!   `own reads:` its statements' own reads (phase R).
//! - `reads of %t:` right after the start of the same statement, the
//!   reads that finish its tree before the next one starts (unit C5):
//!   `compiled:` each core of two or more statements, each core read in
//!   stages first with its rounds (unit G1a), its compiled read and what it
//!   kept, then that read's statements; `given:` the rows of its lone label
//!   uses (a label use in no core of two statements), read by id from their
//!   labels (unit C1); `optional statements:` last, the reads of the tree's
//!   optional statements, each from the final rows of its neighbour toward
//!   its core, outward from the cores (unit O1b).
//! - `results:` each statement's value, `value %s symbols=N :
//!   Set<Instance, whole|cut> N`, the instances it selected in the end (cut:
//!   a limit cut something out of it) and how many symbols; a statement the
//!   run never reached is not listed.
//! - `after the statements:` the reads issued once every statement ran:
//!   `step=notices` (the warnings and notices said once every statement
//!   ran) and `step=answer` (the edges and the containment drawn between
//!   the answer's rows).
//! - `answer:` the engine's answer, `totals instances= symbols= shown=
//!   references= edges= containment=`: its instances and symbols before the
//!   request's per-statement symbol cap, how many of the symbols it shows
//!   under that cap, and the references (drawn as that many edges) and the
//!   containment read among the shown symbols; the listing cap is applied
//!   when the response is assembled, which `format=explain` does not do.
//!   `edgecapped symbols=N` when shown symbols had more out-edges to shown
//!   symbols than the edge cap; `warnings:` its warnings in the
//!   order they are shown, each with its kind, line and words, as prose.  A
//!   query that failed while executing ends with `error:` and the message
//!   instead; what ran before the failure is printed above it.
//! - Timed only: `time:`, `request took=` the request's wall time (the
//!   preparation and the run, as the server measured them), `statements=`
//!   how many statements are printed and `summed=` what they took summed
//!   (statements of one request run concurrently, so the sum is more than
//!   the wall time when they overlap), and `unfinished=N` when some never
//!   finished; `slowest:`, the five statements that took longest (ties by
//!   number), each `slow %n took=… for=%s step=…` with its path, cache
//!   branch and shape (`for=` absent for one outside every statement's
//!   work): the statement to look at first, found by one request.
//!
//! The line formats under those headings:
//!
//! - **A probe** (`%n = probe %s : <type>`): the statement probed on its
//!   own words, bound by no neighbour, and its outcome as its type:
//!   `Set<Instance, whole> N`, resolved to the exact instance set, or
//!   `Set<Instance, cut>`, capped at the probe cap.
//! - **A read** (`%n = read %s step=… <path> [<branch>] [hit|miss] #<shape>
//!   …`): one SQL statement the engine issued for statement `%s`, in
//!   `step=materialise` (its ephemeral layers), `probe:%p`, `count` (a
//!   count of a walk), `given` (a label use's rows, read from its labels'
//!   rows by id), `own` (its own read, phase R), `compiled:%c` (the
//!   read of a compiled core, issued for its root), `rows:%c` (what that
//!   read kept of the statement, read back with its families) or
//!   `after:%m` (an optional statement read from the final rows of `%m`, its
//!   neighbour toward its core);
//!   `step=notices` and `step=answer` with no statement; neither for one
//!   issued outside every statement's work.  Then the path (`cached_read`,
//!   `direct_load`, `fetch_more`, `layer_populate`: a statement of a
//!   layer's populate transaction is a `populate` value, not a `read`), the
//!   cache branch of a cached read, whether the result cache answered it
//!   (`hit` / `miss`; live only), the shape (`#` and the first 16 hex
//!   digits of the SHA-256 of its text, as the golden files and `perf/`
//!   name it), and, for a read whose rows the engine compares with a limit,
//!   `limit=L rows=R` and its mode as its type: `: whole`, or `ordered :
//!   cut` / `unordered : cut` when it returned as many rows as its limit
//!   (N8's marks); `rows=?` and no type when it never returned.  `nolimit`
//!   for the others: they return what they ask for, and some are existence
//!   checks.  Timed, `took=Tms` before the type, how long the engine waited
//!   for it ([`SqlRecord::took_us`], milliseconds to the microsecond; a
//!   cache hit is near zero; `took=?` for one whose future never finished).
//! - **The placement**: one line per core placed, `core <statements>
//!   root=%r why=… …`, its root and why: `why=cheapest [rows=C]`, of
//!   every statement the core can be read from, the one whose read the
//!   estimator finds cheapest by work (unit E4), with its own count;
//!   `why=first`, nothing known of any alternative's work, so the first
//!   written that names a start; `why=budgeted [rows=C/B]`,
//!   nothing names a start, so the statement whose own read the estimator
//!   finds smallest (unit E3) drives the core, its rows and each walk from
//!   them read to the budget `all=` B of the `budgets:` line (unit C4).
//!   Under a core whose root was chosen among two or more statements, with
//!   something known of one (not `why=first`, not `why=budgeted`), one line
//!   per statement it could be read from, the chosen one too, in the order
//!   compared: `alternative %s work=…[ : cut]`, what the estimator said each
//!   ask of that read works (its own rows, then each arm of each walk from
//!   rows in hand, outward; atoms as `work=` below) and `: cut` when it is
//!   known to be cut (an ask past its budget, or an own read already cut),
//!   which ranks it last: what [`crate::plan::estimate::Estimator::choose`]
//!   compared, printed as it was computed.  Then the reads of the tree, in the order they can run,
//!   `Rk = read %v [stage=before|after] driver=… : <mode>`: the stage of an
//!   operand's read (before its statement) or an optional statement's
//!   (after the core); the driver `own` (its own words), `ids from=%o,%p`
//!   (its operands' ids), `value from=%d` (a label's value, read whole),
//!   `materialised` (its layer), `walk from=%x` with one `arm` detail per
//!   arm (`arm refs|has kind=target|extent budget=B visits=<Row> [fenced]
//!   [count=C]`), or `kept from=%n` (the final rows of its neighbour `%n`,
//!   the next statement toward its core: its parent below the core, its
//!   child above it); the mode `whole`, `cut` (a lower bound) or `runtime` (decided when
//!   read, not counted to its budget).  Before the mode, what the estimator
//!   ([`crate::plan::estimate`]) said of the read when it was placed (unit
//!   E6; none for a read `driver=kept`, which it is not asked of):
//!   `work=` per arm of a walk (one for an own read), in order, the rows it
//!   reads over the budget they are a share of (`3533/500000`: exact, the
//!   estimator's own rational, and the budget it is held to in sight);
//!   `kept=`, the rows it keeps of the
//!   statement it reads (a walk: the one it reaches; the union of its
//!   arms); `known=`, how the two are known, in that order (`measured`,
//!   `bound`, `atleast`, `guess`, `unknown`); and `actual=`, how many rows of that
//!   statement the run kept in the end (a stage read: what it kept itself),
//!   when the run kept any.  The rest of the read only removes rows, so the
//!   actual is at most what the read kept: a measured or bound `kept=` it
//!   exceeds is a false claim, which a debug build refuses
//!   ([`estimate_violations`]).  Then `walked=` (unit E8), what each arm of
//!   the executed read walked, in the form of `work=`: `n/B` exactly,
//!   `l../B` (`l` = B + 1) when the arm's step stopped at its budget, `?/B`
//!   for an arm the read walked nothing on to a budget (a statement given by
//!   id, a leaf tested per row); printed when some arm walked.  A measured
//!   or bound `work=` it contradicts is refused the same way.  Under a read: `test %v depth=d` for
//!   each instruction fused into it, `ids %v [fenced]` for each whole value
//!   bound into it that does not drive it.  Then `unplaced %a %b …` (what a
//!   core that stopped left) and each stop, `stop %s why=tests tests=T
//!   budget=K`, `stop %s why=depth depth=D budget=K`
//!   ([`crate::plan::place::Stop::line`]).
//! - **A compiled core**: `core <statements> root=%r`, then the compiled
//!   read as a value (`%n = compiled %r`) and, per statement, `kept %s
//!   how=… : Set<Instance, whole|cut> N`, how it was read (`how=own`, its
//!   own rows; `how=ids`, its ids read whole, and with `along=%l from=%f`
//!   tested along that line both ways against what was kept of `%f`;
//!   `how=walk along=%l from=%f`, walked; `how=perrow along=%l from=%f
//!   per=P total=T`, tested per row) and what was kept of it (cut: a lower
//!   bound), and for an empty core the line its facts name (`emptied %l
//!   receiver=%s neighbour=%m`).  `how=staged` (its ids given by a whole
//!   stage) and `how=cutstaged` (what a cut stage kept, bound as a test)
//!   for a core read in stages.
//! - **A core read in stages** (unit G1a, too big for one read), before
//!   its compiled core: the heading `stages of <statements>: why=tests
//!   tests=T budget=K` (or `why=depth depth=D budget=K`: the stop of its
//!   one read), then each round, `round N:`, with its stage reads as the placement
//!   planned them, `Sk = read %v stage=staged driver=walk from=%w : mode`
//!   (its arms, `test %v depth=1`, `ids %u fenced` for its other bound
//!   neighbours; `driver=own` when nothing of the core was known), each
//!   followed by its SQL (`step=stage:Sk`) and what it kept of the
//!   statement (`kept %v how=… : Set<Instance, whole|cut> N`); under a
//!   stage read walked from the cheapest of two or more neighbours, an
//!   `alternative` line per neighbour, as under a core; a round that
//!   hands statements on cut lists them, `kept %v how=cutstaged : …`.  A
//!   RING (unit G1b: a cut statement read in one read with the pending
//!   statements around it) is printed in the same shape, `Sk = read %v
//!   stage=ring driver=walk from=%w : mode`, `%v` the cut statement it is
//!   read around, its pending statements its tests (each at its distance
//!   from `%w`), the whole statements beyond them `ids … fenced`, and, when
//!   the ring was chosen among rings around two or more cut statements, an
//!   `alternative` line per cut statement it could be read around; then its
//!   SQL (`step=stage:Sk`) and what it kept of each pending statement.
//!
//! ## In part
//!
//! [`Sections::Ir`] (`sections=ir`) prints the IR part alone, from `== IR
//! ==` to its last core line: no first line, no query (the IR names the
//! query's lines by number), no execution.  The server computes it from the
//! parse alone ([`IrPart::of_query`]): no database, no run, so a query that
//! would fail while executing, or run out of time, has its IR all the same,
//! and a project that is not indexed is not checked.  A query that does not
//! parse, or is refused before its IR (a top-level statement that names
//! nothing), is its `error:` alone.  [`Sections::All`] (the default) prints
//! everything; a query with no IR is the first line and its `error:`.
//!
//! ## The legend
//!
//! [`Legend::On`] (`legend=true`, with either sections) ends the
//! explanation with a `legend:` section: one line per token this
//! explanation printed, with its meaning, and nothing else.
//!
//! ```text
//! legend:
//!      op    core                 a core: the required statements of one top-level statement, …
//!      field role                 its role, required or optional, and for a required statement …
//!      role  required             it must have rows for its parent to keep a row: …
//!      key   why=                 why it is so: one of the words written after why=
//!      key   why=cheapest         of every statement the core can be read from, the one whose read works the least …
//!      word  cached_read          a read through the result cache
//!      mode  whole                it holds every row it asks for
//! ```
//!
//! ```text
//! legend   := "legend:" (NL entry)*          -- after everything else, a blank line before it
//! entry    := "     " group " "+ token " "+ meaning
//! group    := op | field | role | entry | key | word | mode
//! token    := word | key "=" [word]
//! meaning  := text                           -- prose, to the end of the line
//! ```
//!
//! The group says where the token stands on a line ([`vocab::Group`]): `op`
//! the operation, `field` the first word of a statement's record line,
//! `role` the word after `role`, `entry` the first word of a context entry,
//! `key` a key (`why=`) and each word written after it (`why=cheapest`, under
//! its key), `word` a bare word (a flag, a read's path, cache branch and
//! cache outcome; also a flag written after a key), `mode` the
//! mode in a type.  The entries are sorted by group, in that order, then by
//! token.  The group and the token hold no space, so a line splits into
//! group, token and meaning at its first two runs of spaces; a token is
//! looked up by its group and its text (`key why=cheapest`, `op core`).  A line
//! that is `legend:` at the margin is the legend's heading and nothing
//! else: every other section's prose is indented or numbered.  The line
//! grammar above leaves the legend to its own (`explain_test::legend_line`).
//!
//! The printer writes every token through its family's `word()`
//! ([`vocab`]), which records it while [`vocab::collect`] runs: the legend
//! is what one rendering handed out, so it names every token printed and no
//! other (`explain_test::the_legend_names_every_printed_token_and_no_other`).
//! An explanation that printed no token (a query that does not parse, or is
//! refused before its IR) has no legend; a query that failed while
//! executing has its legend after its error (and its time).  The full
//! legend, every token of every family, is [`full_legend`], kept as the
//! golden file `askld/explain/legend.txt`.
//!
//! ## Snapshots
//!
//! [`Style::Snapshot`] prints what is the same from run to run on a shared
//! test database, as the golden files do: whether the result cache answered
//! a read is left out (the cache's history decides it), so are the
//! statements of a layer's populate transaction and the LRU touch of the
//! layers found (they run only for the first query that needs the layer),
//! and the reads under one heading are sorted (a compiled read before the
//! rows read back of it, the notices before the answer, then by statement,
//! the optional statements in the order their reads were placed, then by
//! line; statements of joined futures are issued in the order their
//! connections come); each probe still comes before its reads.  The live
//! style keeps the order the reads were issued in.  Nothing ephemeral is
//! printed in either style: no ids, no binds.  Times are printed only when
//! the caller gives the request's wall time ([`Execution::elapsed`]; the
//! server always does): the snapshots give none, except the one that holds
//! the timed format, which gives a fixed wall time and fixed per-statement
//! times in place of the measured ones.

pub mod vocab;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;

use index::db_diesel::sql_trace::{Issuer, SqlPath, SqlRecord, Step};
use index::db_diesel::Operand;
use index::edge::Edge;

use crate::execution_context::{statement_key, ExecutionContext};
use crate::parser::Rule;
use crate::plan::Ir;
use crate::span::Span;
use crate::statement::context::InForce;
use crate::statement::{ExecutionResult, Role, Statement};
use crate::verb::{Dimension, Hiding, SetWord};
use vocab::{
    Branch, Cache, ComparedBy, Driver as DriverWord, Entry, Field, Flag, KeptHow, Key,
    Known as KnownWord, Mode, Op, Path, Relation, Role as RoleWord, RoleWhy, RootWhy as RootWord,
    Source as SourceWord, Stage as StageWord, Step as StepWord, WalkKind as WalkWord,
};

/// What is printed of what may differ between two runs of one query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Everything, each value's reads in the order they were issued: what
    /// the server answers.
    Live,
    /// What is the same from run to run (see the module's documentation).
    Snapshot,
}

/// Which parts are printed (`sections=` on `/query?format=explain`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sections {
    /// The IR part alone: the `== IR ==` block, from the parse; for a query
    /// that does not parse or is refused before its IR, its `error:` alone.
    Ir,
    /// Everything (the default): the first line, the query, the IR part and
    /// the execution part.
    All,
}

impl Sections {
    /// The value of `sections=`: absent is [`Sections::All`].
    pub fn from_name(name: Option<&str>) -> Result<Sections, String> {
        match name {
            None | Some("all") => Ok(Sections::All),
            Some("ir") => Ok(Sections::Ir),
            Some(other) => Err(format!(
                "unknown sections '{other}'; expected 'ir' or 'all'"
            )),
        }
    }
}

/// Whether the explanation ends with its legend (`legend=` on
/// `/query?format=explain`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Legend {
    /// No legend (the default).
    Off,
    /// The `legend:` section after everything else.
    On,
}

impl Legend {
    /// The value of `legend=`: absent is [`Legend::Off`].
    pub fn from_name(name: Option<&str>) -> Result<Legend, String> {
        match name {
            None | Some("false") => Ok(Legend::Off),
            Some("true") => Ok(Legend::On),
            Some(other) => Err(format!(
                "unknown legend '{other}'; expected 'true' or 'false'"
            )),
        }
    }
}

/// `text`, printed by `print`, and with [`Legend::On`] its legend after it:
/// the tokens `print` wrote ([`vocab::collect`]), none when it wrote none.
fn with_legend(legend: Legend, print: impl FnOnce() -> String) -> String {
    if legend == Legend::Off {
        return print();
    }
    let (mut out, printed) = vocab::collect(print);
    if !printed.is_empty() {
        out.push('\n');
        out.push_str(&legend_section(&printed));
    }
    out
}

/// The `legend:` section of `tokens`: one line per token, by group, then
/// by its text.
fn legend_section(tokens: &BTreeSet<vocab::Token>) -> String {
    let mut out = String::from("legend:\n");
    for token in tokens {
        let _ = writeln!(
            out,
            "{INDENT}{:<5} {:<20} {}",
            token.group.name(),
            token.text,
            token.meaning
        );
    }
    out
}

/// The full legend: every token of every family, with its meaning, in the
/// format of the `legend:` section (the golden file
/// `askld/explain/legend.txt`, which the docs' vocabulary copies).
pub fn full_legend() -> String {
    legend_section(&vocab::every_token())
}

/// The IR part of an explanation: everything the parsed query determines.
/// Built from the parse alone ([`IrPart::of_query`]) or taken from the
/// execution, which starts from the same function
/// ([`IrPart::of_executed`]); either way it holds nothing of a run.
pub struct IrPart {
    query: String,
    /// The parsed query: its root statement.
    root: Rc<Statement>,
    /// Every statement in pre-order (the root left out), `context` lines
    /// among them: statement `i` is value `%(i+1)`.
    statements: Vec<Rc<Statement>>,
    ir: Ir,
    /// The top-level statement each statement is written in, by position
    /// among the top-level statements: one per statement, as `statements`.
    trees: Vec<usize>,
}

impl IrPart {
    /// The IR part of `query`, whose parse is `root`, from the parse alone
    /// ([`crate::plan::build::of_query`]): no database.  `root` must be a
    /// fresh parse (the function writes the statements' records: the
    /// dependency graph and the roles).  `Err` is the refusal of a query
    /// refused before its IR.
    pub fn of_query(query: &str, root: &Rc<Statement>) -> Result<IrPart, pest::error::Error<Rule>> {
        let (statements, ir, _) = crate::plan::build::of_query(root)?;
        Ok(IrPart::new(query, root, statements, ir))
    }

    /// The IR part of an executed query: the IR the execution started from
    /// ([`ExecutionContext::ir`]); `None` when the query was refused before
    /// its IR.
    pub fn of_executed(
        query: &str,
        root: &Rc<Statement>,
        ctx: &ExecutionContext,
    ) -> Option<IrPart> {
        let ir = ctx.ir.clone()?;
        let mut statements = Vec::new();
        let _ = crate::scope::visit::<_, ()>(root.scope(), &mut |s| {
            statements.push(s);
            Ok(true)
        });
        Some(IrPart::new(query, root, statements, ir))
    }

    fn new(query: &str, root: &Rc<Statement>, statements: Vec<Rc<Statement>>, ir: Ir) -> IrPart {
        let root_key = statement_key(root);
        let number: HashMap<usize, usize> = statements
            .iter()
            .enumerate()
            .map(|(i, s)| (statement_key(s), i))
            .collect();
        let mut trees: Vec<usize> = Vec::with_capacity(statements.len());
        let mut tops = 0;
        for s in &statements {
            let parent = s
                .written_parent()
                .map(|p| statement_key(&p))
                .filter(|key| *key != root_key)
                .and_then(|key| number.get(&key).copied());
            let tree = match parent {
                Some(p) => trees[p],
                None => {
                    tops += 1;
                    tops - 1
                }
            };
            trees.push(tree);
        }
        IrPart {
            query: query.to_string(),
            root: root.clone(),
            statements,
            ir,
            trees,
        }
    }

    /// Each statement's value number, by identity ([`statement_key`]).
    fn numbers(&self) -> HashMap<usize, usize> {
        self.statements
            .iter()
            .enumerate()
            .map(|(i, s)| (statement_key(s), i + 1))
            .collect()
    }

    /// The tree (by position) of statement value `%v`.
    fn tree_of(&self, v: usize) -> Option<usize> {
        v.checked_sub(1).and_then(|i| self.trees.get(i)).copied()
    }

    /// The value number of each tree's top-level statement, by position.
    fn tops(&self) -> Vec<usize> {
        let mut tops = Vec::new();
        for (i, tree) in self.trees.iter().enumerate() {
            if *tree == tops.len() {
                tops.push(i + 1);
            }
        }
        tops
    }

    /// The first number after the IR's: the execution numbers on from it.
    fn next_value(&self) -> usize {
        let last = self.ir.instructions().last().map_or(0, |i| i.value);
        last.max(self.statements.len()) + 1
    }

    /// The IR block, from `== IR ==` to its last core line: every
    /// instruction in number order (the statements and the `context` lines
    /// in pre-order, then the conditions and the operands), then one line
    /// per core.
    pub fn render(&self) -> String {
        use crate::plan::{Op as IrOp, Source};

        let number = self.numbers();
        let name = |key: usize| match number.get(&key) {
            Some(n) => format!("%{n}"),
            None => "%?".to_string(),
        };
        let mut out = String::from("== IR ==\n");
        for (i, s) in self.statements.iter().enumerate() {
            if s.is_context_line() {
                let words = s.command().place();
                let _ = writeln!(
                    out,
                    "%{} = {} {} {}",
                    i + 1,
                    Op::Context,
                    quoted(&crate::plan::build::statement_text(s)),
                    kv(Key::Line, line(words))
                );
            } else {
                statement(&mut out, &self.root, i + 1, s, &name);
            }
        }
        for instruction in self.ir.instructions() {
            let row = instruction.op.row_type().word();
            match &instruction.op {
                IrOp::Condition(c) => {
                    let visits: Vec<&str> = c.visits().into_iter().map(|r| r.word()).collect();
                    // Both ends are required: the line selects its parent,
                    // and asks it of its bodies (unit BE).
                    let _ = writeln!(
                        out,
                        "%{} = {} %{} {} {} {} {} : Set<{row}>",
                        instruction.value,
                        Op::Condition,
                        c.child,
                        kv(Key::In, format!("%{}", c.parent)),
                        line_test(c, &self.statements),
                        kv(Key::Visits, visits.join(",")),
                        Flag::Bodies
                    );
                }
                IrOp::Antijoin(c) => {
                    let visits: Vec<&str> = c.visits().into_iter().map(|r| r.word()).collect();
                    // The line of a `no` child selects its parent too, and
                    // asks it of its bodies (`DECISIONS.md` §4j).
                    let _ = writeln!(
                        out,
                        "%{} = {} %{} {} {} {} {} : Set<{row}>",
                        instruction.value,
                        Op::Antijoin,
                        c.child,
                        kv(Key::In, format!("%{}", c.parent)),
                        line_test(c, &self.statements),
                        kv(Key::Visits, visits.join(",")),
                        Flag::Bodies
                    );
                }
                IrOp::Operand(o) => {
                    let source = match o.source {
                        Source::Label { provider: Some(p) } => format!(
                            "{} {} {}",
                            kv(Key::Source, SourceWord::Label),
                            kv(Key::Text, quoted(&o.text)),
                            kv(Key::From, format!("%{p}"))
                        ),
                        Source::Label { provider: None } => format!(
                            "{} {}",
                            kv(Key::Source, SourceWord::Undefined),
                            kv(Key::Text, quoted(&o.text))
                        ),
                        Source::Materialised => format!(
                            "{} {}",
                            kv(Key::Source, SourceWord::Materialised),
                            kv(Key::Text, quoted(&o.text))
                        ),
                        Source::All => format!(
                            "{} {}",
                            kv(Key::Source, SourceWord::All),
                            kv(Key::Text, quoted(&o.text))
                        ),
                    };
                    let _ = writeln!(
                        out,
                        "%{} = {} %{} {source} : Set<{row}>",
                        instruction.value,
                        Op::Operand,
                        o.statement
                    );
                }
                IrOp::SetStep(step) => {
                    let op = match step.word {
                        SetWord::Union => Op::Union,
                        SetWord::Minus => Op::Minus,
                        SetWord::Intersect => Op::Intersect,
                    };
                    // `union` compares nothing.
                    let by = match (step.word, step.by_rows) {
                        (SetWord::Union, _) => String::new(),
                        (_, false) => format!(" {}", kv(Key::By, ComparedBy::Symbols)),
                        (_, true) => format!(" {}", kv(Key::By, ComparedBy::Rows)),
                    };
                    let _ = writeln!(
                        out,
                        "%{} = {op} %{} %{}{by} : Set<{row}>",
                        instruction.value, step.left, step.right
                    );
                }
                IrOp::Statement(_) => {}
            }
        }
        for tree in 0..self.tops().len() {
            for (members, lines) in crate::plan::place::cores(&self.ir, tree) {
                let lines: Vec<usize> = lines.iter().map(|(v, _)| *v).collect();
                let lines = if lines.is_empty() {
                    String::new()
                } else {
                    format!(" {}", kv(Key::Lines, listed(&lines)))
                };
                let _ = writeln!(out, "{} {}{lines}", Op::Core, numbered(&members));
            }
        }
        out
    }

    /// [`IrPart::render`], and with [`Legend::On`] the legend of its
    /// tokens after it.
    pub fn render_with(&self, legend: Legend) -> String {
        with_legend(legend, || self.render())
    }
}

/// The execution part of an explanation: everything that happened on the
/// database, as the execution left it.
pub struct Execution<'a> {
    pub ctx: &'a ExecutionContext,
    /// The answer, or the message the execution failed with.
    pub outcome: Result<&'a ExecutionResult, &'a str>,
    /// What the request issued, in order.
    pub records: &'a [SqlRecord],
    /// The request's wall time.  Given, each read prints how long it took
    /// ([`SqlRecord::took_us`]) and the explanation ends with the request's
    /// time and its slowest reads; `None` prints no time (the snapshots).
    pub elapsed: Option<std::time::Duration>,
}

/// One executed query's explanation: its IR part and its execution part.
pub struct Explanation<'a> {
    /// The IR the execution started from; `None` for a query refused
    /// before its IR (its execution's outcome says why).
    pub ir: Option<IrPart>,
    pub execution: Execution<'a>,
}

/// Where value bodies are indented to.
const INDENT: &str = "     ";

/// The line a span starts on, at its first written character.
fn line(span: &Span) -> usize {
    span.line()
}

/// The entry a predicate kind is printed with.
fn kind_entry(kind: Dimension) -> Entry {
    match kind {
        Dimension::Project => Entry::Project,
        Dimension::All => Entry::All,
        Dimension::Type => Entry::Type,
        Dimension::Package => Entry::Package,
    }
}

/// An edge: the relationship words it admits, joined by `|`
/// ([`Edge::words`]).  The edges an explanation prints are a statement's
/// relationship, which words make (a written word, the bare braces); the
/// one edge no words make, the unstated references an answer reads for what
/// a role word passed over, is no statement's and never printed.
/// What a line tests: the relationship words its row test admits
/// (`edge=`), or, where it is more than a row test, the expression as
/// written and its class (`pair=… class=…`).
fn line_test(c: &crate::plan::ConditionOp, statements: &[Rc<Statement>]) -> String {
    match &c.pair {
        None => kv(Key::Edge, edge_words(c.edge)),
        Some(pair) => {
            // The child's words as written; the statements are numbered
            // from 1 in the order of `statements`.
            let written = statements
                .get(c.child.wrapping_sub(1))
                .and_then(|s| s.relationship().written())
                .unwrap_or_else(|| pair.ast().to_string());
            let class = match pair.class() {
                index::edge::EdgeClass::TwoTable => vocab::PairClass::Twotable,
                _ => vocab::PairClass::Group,
            };
            format!(
                "{} {}",
                kv(Key::Pair, quoted(&written)),
                kv(Key::Class, class)
            )
        }
    }
}

fn edge_words(edge: Edge) -> String {
    edge.words()
        .expect("a statement's edge is made of relationship words")
        .into_iter()
        .map(relation_word)
        .collect::<Vec<_>>()
        .join("|")
}

/// A relationship word as the explanation prints it: through its token, so
/// that the legend has its line ([`Relation`]).
fn relation_word(text: &str) -> &'static str {
    Relation::of(text)
        .expect("every relationship word has its token")
        .word()
}

/// An attribute, `key=value`.
fn kv(key: Key, value: impl std::fmt::Display) -> String {
    format!("{key}={value}")
}

/// The query's own words, in backticks; a backtick inside is doubled.
fn quoted(text: &str) -> String {
    format!("`{}`", text.replace('`', "``"))
}

/// Values by number as subjects, `%a %b`.
fn numbered(values: &[usize]) -> String {
    values
        .iter()
        .map(|v| format!("%{v}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Values by number as an attribute's value, `%a,%b`.
fn listed(values: &[usize]) -> String {
    values
        .iter()
        .map(|v| format!("%{v}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// A set value: its row type, its mode and its size.
fn set_value(row: &str, cut: bool, len: usize) -> String {
    let mode = if cut { Mode::Cut } else { Mode::Whole };
    format!("Set<{row}, {mode}> {len}")
}

impl Explanation<'_> {
    /// The explanation, as text: every part.
    pub fn render(&self, style: Style) -> String {
        self.render_in(style, Sections::All)
    }

    /// The explanation, as text: the parts asked for.  A query refused
    /// before its IR is its error alone (after the first line, all of it).
    pub fn render_in(&self, style: Style, sections: Sections) -> String {
        let Some(ir) = &self.ir else {
            return refused_in(self.execution.outcome.err().unwrap_or_default(), sections);
        };
        if sections == Sections::Ir {
            return ir.render();
        }
        let mut out = String::from(HEADER);
        out.push_str("query:\n");
        for (at, text) in ir.query.lines().enumerate() {
            let _ = writeln!(out, "{:>4} | {text}", at + 1);
        }
        out.push('\n');
        out.push_str(&ir.render());
        out.push('\n');
        self.execution.render(&mut out, ir, style);
        out
    }

    /// [`Explanation::render_in`], and with [`Legend::On`] the legend of
    /// the tokens it printed after everything else (after the error of a
    /// query that failed; none for a query refused before its IR, which
    /// printed none).
    pub fn render_with(&self, style: Style, sections: Sections, legend: Legend) -> String {
        with_legend(legend, || self.render_in(style, sections))
    }
}

/// One statement instruction and its record: what the statement is
/// written as, never what it selected.
fn statement(
    out: &mut String,
    root: &Rc<Statement>,
    n: usize,
    statement: &Rc<Statement>,
    name: &dyn Fn(usize) -> String,
) {
    let command = statement.command();
    let words = command.place();
    // What the statement stands for: its instances, or, written with
    // `symbol`, its symbols.
    let rows = if statement.stands_for_symbols() {
        "Symbol"
    } else {
        "Instance"
    };
    let _ = writeln!(
        out,
        "%{n} = {} {} {} : Set<{rows}>",
        Op::Statement,
        quoted(&crate::plan::build::statement_text(statement)),
        kv(Key::Line, line(words))
    );

    let parent = statement
        .written_parent()
        .map(|p| statement_key(&p))
        .filter(|key| *key != statement_key(root));
    let field = |out: &mut String, label: Field, text: &str| {
        let _ = writeln!(
            out,
            "{}",
            format!("{INDENT}{:<8} {text}", label.word()).trim_end()
        );
    };
    field(
        out,
        Field::In,
        &parent.map_or_else(|| Flag::Top.word().to_string(), name),
    );
    if statement.is_quiet() {
        field(out, Field::Quiet, "");
    }
    if let crate::statement::ChildKind::Drawn(line) = statement.kind() {
        field(out, Field::Drawn, &quoted(&line.written()));
    }
    match statement.kind() {
        crate::statement::ChildKind::Some => field(out, Field::Some, ""),
        crate::statement::ChildKind::No => field(out, Field::No, ""),
        _ => {}
    }
    // The role, and which part of the rule gave it
    // (`crate::statement::role`).
    let role = match statement.get_state().role {
        Role::Required => {
            let why = if statement.names_a_start() {
                RoleWhy::Start
            } else if matches!(statement.kind(), crate::statement::ChildKind::No) {
                RoleWhy::No
            } else if statement.starts() {
                RoleWhy::Some
            } else {
                RoleWhy::Between
            };
            format!("{} {}", RoleWord::Required, kv(Key::Why, why))
        }
        Role::Optional => RoleWord::Optional.word().to_string(),
    };
    field(out, Field::Role, &role);
    let own: Vec<String> = command
        .own_terms()
        .map(|term| quoted(term.span().as_str().trim()))
        .collect();
    field(
        out,
        Field::Own,
        &if own.is_empty() {
            Flag::None.word().to_string()
        } else {
            own.join(" ")
        },
    );

    let context = statement.context();
    let relationship = context.relationship();
    let relates = match relationship.in_force() {
        InForce::Written(setting) => {
            let value = setting.value();
            let words =
                if value.is_any() || value.words().is_empty() || value.expr().pair().is_some() {
                    quoted(&value.written().unwrap_or_default())
                } else {
                    value
                        .words()
                        .iter()
                        .map(|w| relation_word(w.text()))
                        .collect::<Vec<_>>()
                        .join("|")
                };
            let mut text = format!("{words} {}", kv(Key::Line, line(setting.place())));
            if relationship.carries() {
                let _ = write!(text, " {}", Flag::Carried);
            }
            text
        }
        InForce::Bare(_) if parent.is_none() => Flag::None.word().to_string(),
        InForce::Bare(bare) => format!("{} {}", edge_words(bare.expr().row_test()), Flag::Bare),
    };
    field(out, Field::Relates, &relates);

    let mut entries: Vec<String> = Vec::new();
    let mut entry = |kind: Entry, place: &Span| {
        entries.push(format!(
            "{kind} {} {}",
            quoted(place.as_str().trim()),
            kv(Key::Line, line(place))
        ));
    };
    // What holds for the statement, and not what its own terms replaced
    // (unit N8).
    let holding = context.holding(statement.command());
    for (kind, settings) in &holding.kinds {
        for setting in settings {
            entry(kind_entry(*kind), setting.place());
        }
    }
    if let Some(setting) = holding.line_relationship {
        entry(Entry::Relationship, setting.place());
    }
    // The hidden list and what is shown again, in the order they apply
    // (farther out first, then as written): what a statement selects
    // under is folded from them in this order (`crate::statement::
    // hidden`).
    for setting in holding.hiding {
        match setting.value().hiding() {
            Some(Hiding::Hide { .. }) => entry(Entry::Hidden, setting.place()),
            Some(Hiding::Unhide { .. }) => entry(Entry::Shown, setting.place()),
            None => {}
        }
    }
    for setting in holding.limits {
        entry(Entry::Limits, setting.place());
    }
    for setting in holding.labels {
        entry(Entry::Label, setting.place());
    }
    if let Some(setting) = holding.nesting {
        entry(Entry::Nesting, setting.place());
    }
    if entries.is_empty() {
        field(out, Field::Context, Flag::None.word());
    } else {
        field(out, Field::Context, "");
        for entry in entries {
            let _ = writeln!(out, "{INDENT}  {entry}");
        }
    }
}

/// The explanation of a query that could not be run at all (it does not
/// parse, it names a project that is not indexed, it is refused before its
/// IR): the error alone.
pub fn refused(message: &str) -> String {
    refused_in(message, Sections::All)
}

/// [`refused`], in the parts asked for: the IR part of a query that has no
/// IR is its error alone; all of it is the first line and the error.
pub fn refused_in(message: &str, sections: Sections) -> String {
    let mut out = String::new();
    if sections == Sections::All {
        out.push_str(HEADER);
    }
    error(&mut out, message);
    out
}

/// Where a read stands in the execution part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// Before the query ran (the root layers).
    Preparation,
    /// In a tree's start (`run_trees`), by position: `materialise:`,
    /// `probes:` (wave 0), `given:`, `counts:`, `own reads:`.
    Start(usize, StartPart),
    /// In what finishes a tree (`run_trees`, after its start): `compiled:`,
    /// `given:`, then `optional statements:` (unit O1b).
    Reads(usize, ReadsPart),
    /// After every statement: the notices, the answer, and anything that
    /// was issued for no statement once the query started.
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartPart {
    Materialise,
    Probes,
    Given,
    Counts,
    Own,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadsPart {
    Compiled,
    Given,
    Optional,
}

/// What the execution part prints as it goes: the next value number, the
/// numbers given to probes and compiled reads, and each read printed (for
/// the slowest).
struct Printer<'r> {
    style: Style,
    timed: bool,
    next: usize,
    /// Each statement's value number, by identity.
    number: HashMap<usize, usize>,
    /// Each probe's value, by its position among the request's probes.
    probe_number: HashMap<usize, usize>,
    /// Each compiled read's value, by its position among the request's
    /// compiled reads.
    compiled_number: HashMap<usize, usize>,
    /// The position of each optional statement's placed read (by its value):
    /// the order its reads print in, in the snapshot style, the order they
    /// ran in (outward from the cores, unit O1b).
    optional_order: HashMap<usize, usize>,
    printed: Vec<(usize, Shown<'r>)>,
}

impl<'r> Printer<'r> {
    fn name(&self, key: usize) -> String {
        match self.number.get(&key) {
            Some(n) => format!("%{n}"),
            None => "%?".to_string(),
        }
    }

    /// The step a statement was issued in, as the value of `step=`: its
    /// token, and `:%n` when the step names a value (a probe, a compiled
    /// read, the neighbour an optional statement is read from).
    fn step_atom(&self, step: Step) -> String {
        let named = |word: StepWord, n: Option<&usize>| match n {
            Some(n) => format!("{word}:%{n}"),
            None => word.word().to_string(),
        };
        match step {
            Step::Materialise => StepWord::Materialise.word().to_string(),
            Step::Probe(p) => named(StepWord::Probe, self.probe_number.get(&p)),
            Step::Read => StepWord::Own.word().to_string(),
            Step::Count(_) => StepWord::Count.word().to_string(),
            Step::Given => StepWord::Given.word().to_string(),
            Step::Compiled(k) => named(StepWord::Compiled, self.compiled_number.get(&k)),
            Step::CompiledRows(k) => named(StepWord::Rows, self.compiled_number.get(&k)),
            Step::Marked(k) => named(StepWord::Marked, self.compiled_number.get(&k)),
            Step::Spared(k) => named(StepWord::Spared, self.compiled_number.get(&k)),
            Step::After(from) => named(StepWord::After, self.number.get(&from)),
            Step::Stage(k) => format!("{}:S{}", StepWord::Stage.word(), k + 1),
            Step::Notices => StepWord::Notices.word().to_string(),
            Step::Answer => StepWord::Answer.word().to_string(),
        }
    }

    /// Print `records` as numbered reads: in the order issued live; in the
    /// snapshot style by statement, then by step (a compiled read before
    /// the rows read back of it, the notices before the answer), then by
    /// text.
    fn reads(&mut self, out: &mut String, records: Vec<&'r SqlRecord>) {
        let mut lines: Vec<((usize, usize), Shown<'r>)> = records
            .into_iter()
            .map(|record| {
                let issuer = record.issuer;
                let statement = issuer
                    .and_then(|Issuer { statement, .. }| {
                        statement.and_then(|s| self.number.get(&s))
                    })
                    .copied();
                let head = Head {
                    statement,
                    step: issuer.map(|i| self.step_atom(i.step)),
                };
                let rank = match issuer.map(|i| i.step) {
                    Some(Step::Compiled(_)) => 0,
                    Some(Step::Notices) => 0,
                    Some(Step::Answer) => 1,
                    None => 2,
                    Some(_) => 1,
                };
                let key = match (issuer.map(|i| i.step), statement) {
                    (Some(Step::After(_)), Some(s)) => {
                        (rank, self.optional_order.get(&s).copied().unwrap_or(s))
                    }
                    _ => (rank, statement.unwrap_or(usize::MAX)),
                };
                (
                    key,
                    Shown {
                        line: read_line(record, &head, self.style, self.timed),
                        head,
                        record,
                    },
                )
            })
            .collect();
        if self.style == Style::Snapshot {
            lines.sort_by(|a, b| (a.0, &a.1.line).cmp(&(b.0, &b.1.line)));
        }
        for (_, shown) in lines {
            let _ = writeln!(out, "%{} = {}", self.next, shown.line);
            self.printed.push((self.next, shown));
            self.next += 1;
        }
    }
}

impl Execution<'_> {
    /// The execution block, after the IR part `ir`: in the order the engine
    /// ran (the preparation; each tree's start; what finishes each tree; the
    /// final values; what was read after every statement), then the answer
    /// or the error, then the time.
    fn render(&self, out: &mut String, ir: &IrPart, style: Style) {
        let ctx = self.ctx;
        out.push_str("== execution ==\n");
        let _ = writeln!(
            out,
            "limits: {} {} {} {} {}",
            kv(Key::Read, ctx.eph.read_cap()),
            kv(
                Key::Keeps,
                ctx.eph.read_cap() * index::db_diesel::KEPT_ROWS_PER_CAP
            ),
            kv(Key::Probe, ctx.probe_cap),
            kv(Key::Edge, ctx.eph.edge_cap()),
            kv(Key::Symbols, ctx.symbol_cap)
        );
        let budgets = &ctx.budgets;
        let _ = writeln!(
            out,
            "budgets: {} {} {} {} {}",
            kv(Key::Target, budgets.target_walk),
            kv(Key::Extent, budgets.extent_walk),
            kv(Key::All, budgets.all_rows),
            kv(Key::Tests, budgets.tests),
            kv(Key::Depth, budgets.depth)
        );

        let mut p = Printer {
            style,
            timed: self.elapsed.is_some(),
            next: ir.next_value(),
            number: ir.numbers(),
            probe_number: HashMap::new(),
            compiled_number: HashMap::new(),
            optional_order: HashMap::new(),
            printed: Vec::new(),
        };
        let number = ir.numbers();
        let tree_of_key = |key: usize| number.get(&key).and_then(|v| ir.tree_of(*v));
        let activations = ctx.probes.activations();

        // Where each read stands.
        let shown: Vec<&SqlRecord> = self
            .records
            .iter()
            .filter(|r| {
                style == Style::Live || (r.path != SqlPath::LayerPopulate && !r.is_layer_touch())
            })
            .collect();
        let first_issued = shown
            .iter()
            .position(|r| r.issuer.is_some())
            .unwrap_or(shown.len());
        let slots: Vec<(Slot, &SqlRecord)> = shown
            .iter()
            .enumerate()
            .map(|(at, record)| {
                let slot = match record.issuer {
                    None if at < first_issued => Slot::Preparation,
                    None => Slot::After,
                    Some(Issuer {
                        statement: Some(key),
                        step,
                    }) => match (tree_of_key(key), step) {
                        (None, _) | (_, Step::Notices | Step::Answer) => Slot::After,
                        (Some(t), Step::Materialise) => Slot::Start(t, StartPart::Materialise),
                        (Some(t), Step::Probe(_)) => Slot::Start(t, StartPart::Probes),
                        (Some(t), Step::Count(_)) => Slot::Start(t, StartPart::Counts),
                        // A label use of a core the compiler takes is given
                        // its rows before the tree is placed; a lone one
                        // after the tree's cores (unit C1).
                        (Some(t), Step::Given) if ctx.compiled.given_before_placement(key) => {
                            Slot::Start(t, StartPart::Given)
                        }
                        (Some(t), Step::Given) => Slot::Reads(t, ReadsPart::Given),
                        (Some(t), Step::Read) => Slot::Start(t, StartPart::Own),
                        (
                            Some(t),
                            Step::Compiled(_)
                            | Step::CompiledRows(_)
                            | Step::Marked(_)
                            | Step::Spared(_)
                            | Step::Stage(_),
                        ) => Slot::Reads(t, ReadsPart::Compiled),
                        (Some(t), Step::After(_)) => Slot::Reads(t, ReadsPart::Optional),
                    },
                    Some(Issuer {
                        statement: None, ..
                    }) => Slot::After,
                };
                (slot, *record)
            })
            .collect();
        let in_slot = |slot: Slot| -> Vec<&SqlRecord> {
            slots
                .iter()
                .filter(|(s, _)| *s == slot)
                .map(|(_, r)| *r)
                .collect()
        };

        let preparation = in_slot(Slot::Preparation);
        if !preparation.is_empty() {
            out.push_str("\npreparation:\n");
            p.reads(out, preparation);
        }

        // The placement the engine made of each tree it placed, joined
        // (its reads numbered `Rk` across the trees).
        let placements = &ctx.compiled.placements;
        let placed = crate::plan::Placed::joined(&ir.ir, placements, ctx.budgets);
        p.optional_order = placed
            .reads
            .iter()
            .enumerate()
            .filter(|(_, r)| r.stage == crate::plan::place::Stage::Optional)
            .map(|(at, r)| (r.of, at))
            .collect();
        let tops = ir.tops();
        // What each statement kept in the end, which each placed read is
        // printed against (unit E6, [`final_rows`]).
        let finals = final_rows(&ir.statements, ctx);

        // Each tree, in the order written: its start, then what finishes it,
        // since the engine answers one tree whole before the next starts.
        let facts = &ctx.compiled;
        for (tree, top) in tops.iter().enumerate() {
            let mut block = String::new();
            let materialise = in_slot(Slot::Start(tree, StartPart::Materialise));
            if !materialise.is_empty() {
                block.push_str("materialise:\n");
                p.reads(&mut block, materialise);
            }
            let reads = in_slot(Slot::Start(tree, StartPart::Probes));
            let probes: Vec<(usize, &crate::execution_context::ProbeActivation)> = activations
                .iter()
                .enumerate()
                .filter(|(_, a)| tree_of_key(a.statement) == Some(tree))
                .collect();
            if !probes.is_empty() || !reads.is_empty() {
                block.push_str("probes:\n");
                for (position, probe) in probes {
                    probe_line(&mut block, &mut p, position, probe);
                    let of_probe: Vec<&SqlRecord> = reads
                        .iter()
                        .copied()
                        .filter(|r| r.issuer.map(|i| i.step) == Some(Step::Probe(position)))
                        .collect();
                    p.reads(&mut block, of_probe);
                }
                // Reads of a probe that never settled (the execution
                // failed first).
                let unsettled: Vec<&SqlRecord> = reads
                    .iter()
                    .copied()
                    .filter(|r| match r.issuer.map(|i| i.step) {
                        Some(Step::Probe(at)) => !p.probe_number.contains_key(&at),
                        _ => true,
                    })
                    .collect();
                p.reads(&mut block, unsettled);
            }
            // The label uses' rows, the count reads and the placement come
            // after wave 0.
            let given = in_slot(Slot::Start(tree, StartPart::Given));
            if !given.is_empty() {
                block.push_str("given:\n");
                p.reads(&mut block, given);
            }
            let counts = in_slot(Slot::Start(tree, StartPart::Counts));
            if !counts.is_empty() {
                block.push_str("counts:\n");
                p.reads(&mut block, counts);
            }
            if placements.iter().any(|(t, _)| *t == tree) {
                let mut text = String::new();
                let walked = tree_walked(facts, tree);
                placement(&mut text, &ir.ir, &placed, tree, &finals, &walked);
                if !text.is_empty() {
                    block.push_str("placement:\n");
                    block.push_str(&text);
                }
            }
            let own = in_slot(Slot::Start(tree, StartPart::Own));
            if !own.is_empty() {
                block.push_str("own reads:\n");
                p.reads(&mut block, own);
            }
            if !block.is_empty() {
                let _ = write!(out, "\nstart of %{top}:\n{block}");
            }

            let mut block = String::new();
            let compiled_reads = in_slot(Slot::Reads(tree, ReadsPart::Compiled));
            let cores: Vec<&crate::statement::compiled::CompiledCore> =
                facts.cores.iter().filter(|c| c.tree == tree).collect();
            let mut staged_shown: HashSet<usize> = HashSet::new();
            if !cores.is_empty() || !compiled_reads.is_empty() {
                block.push_str("compiled:\n");
                for core in cores {
                    // A core read in stages: its rounds first (unit G1a).
                    if let Some(staging) = facts
                        .stagings
                        .iter()
                        .find(|s| s.tree == tree && s.statements == core.statements)
                    {
                        staged_rounds(
                            &mut block,
                            &mut p,
                            staging,
                            &compiled_reads,
                            ctx.budgets,
                            &mut staged_shown,
                        );
                    }
                    compiled_core(&mut block, &mut p, core);
                    let of_core: Vec<&SqlRecord> = compiled_reads
                        .iter()
                        .copied()
                        .filter(|r| match r.issuer.map(|i| i.step) {
                            Some(
                                Step::Compiled(k)
                                | Step::CompiledRows(k)
                                | Step::Marked(k)
                                | Step::Spared(k),
                            ) => k == core.read,
                            _ => false,
                        })
                        .collect();
                    p.reads(&mut block, of_core);
                }
                // Reads of a compiled read the facts do not hold (the
                // execution failed before they were kept).
                let unkept: Vec<&SqlRecord> = compiled_reads
                    .iter()
                    .copied()
                    .filter(|r| match r.issuer.map(|i| i.step) {
                        Some(
                            Step::Compiled(k)
                            | Step::CompiledRows(k)
                            | Step::Marked(k)
                            | Step::Spared(k),
                        ) => !p.compiled_number.contains_key(&k),
                        Some(Step::Stage(k)) => !staged_shown.contains(&k),
                        _ => true,
                    })
                    .collect();
                p.reads(&mut block, unkept);
            }
            let given = in_slot(Slot::Reads(tree, ReadsPart::Given));
            if !given.is_empty() {
                block.push_str("given:\n");
                p.reads(&mut block, given);
            }
            // The optional statements, read last, outward from the cores,
            // each from its neighbour's final rows (unit O1b).
            let optional = in_slot(Slot::Reads(tree, ReadsPart::Optional));
            if !optional.is_empty() {
                block.push_str("optional statements:\n");
                p.reads(&mut block, optional);
            }
            if !block.is_empty() {
                let _ = write!(out, "\nreads of %{top}:\n{block}");
            }
        }

        // Each statement's final value; a statement the run never reached
        // (it failed first) has none and is not listed.
        let mut results = String::new();
        for (i, statement) in ir.statements.iter().enumerate() {
            if statement.is_context_line() || !statement.is_computed(ctx) {
                continue;
            }
            let Some(selection) = statement.get_selection(ctx) else {
                continue;
            };
            let symbols: BTreeSet<i64> = selection.nodes.iter().map(|n| n.symbol.id).collect();
            let (cut, len) = match selection.instance_ids() {
                Operand::Whole(ids) => (false, ids.len()),
                Operand::Cut(ids) => (true, ids.len()),
            };
            let _ = writeln!(
                results,
                "{} %{} {} : {}",
                Op::Value,
                i + 1,
                kv(Key::Symbols, symbols.len()),
                set_value("Instance", cut, len)
            );
            // What each of its set steps combined (unit ST1b), in the order
            // the IR numbers them.
            if let Some(value) = ctx
                .compiled
                .set_values
                .get(&crate::execution_context::statement_key(statement))
            {
                let numbers = ir.ir.instructions().iter().filter_map(|n| match &n.op {
                    crate::plan::Op::SetStep(step) if step.statement == i + 1 => Some(n.value),
                    _ => None,
                });
                let count = |n: Option<usize>| n.map_or("?".to_string(), |n| n.to_string());
                for (number, step) in numbers.zip(&value.steps) {
                    use crate::statement::set_value::StepState;
                    let (undecided, mode) = match step.state {
                        StepState::Whole => (String::new(), Mode::Whole),
                        StepState::Cut => (String::new(), Mode::Cut),
                        StepState::Undecided { symbols, at_least } => (
                            format!(
                                " {}",
                                kv(
                                    Key::Undecided,
                                    format!("{symbols}{}", if at_least { "+" } else { "" })
                                )
                            ),
                            Mode::Cut,
                        ),
                    };
                    // What its per-row test asked and found (unit ST2).
                    let tested = step.tested.map_or(String::new(), |t| {
                        let undecided = if matches!(step.state, StepState::Undecided { .. }) {
                            String::new()
                        } else if t.undecided > 0 || t.at_least {
                            format!(
                                " {}",
                                kv(
                                    Key::Undecided,
                                    format!("{}{}", t.undecided, if t.at_least { "+" } else { "" })
                                )
                            )
                        } else {
                            String::new()
                        };
                        format!(
                            " {} {} {}{undecided}",
                            kv(Key::Tested, t.asked),
                            kv(Key::Found, t.found),
                            kv(Key::Notfound, t.not_found)
                        )
                    });
                    let _ = writeln!(
                        results,
                        "{} %{number} {} {} {}{tested}{undecided} : {mode}",
                        Op::Step,
                        kv(Key::Left, count(step.left)),
                        kv(Key::Right, count(step.right)),
                        kv(Key::Out, count(step.out)),
                    );
                }
            }
        }
        if !results.is_empty() {
            let _ = write!(out, "\nresults:\n{results}");
        }

        let after = in_slot(Slot::After);
        if !after.is_empty() {
            out.push_str("\nafter the statements:\n");
            p.reads(out, after);
        }

        match self.outcome {
            Ok(res) => answer(out, res),
            Err(message) => error(out, message),
        }
        if let Some(elapsed) = self.elapsed {
            timing(out, elapsed, p.printed);
        }
    }
}

/// WHAT EACH STATEMENT KEPT IN THE END, by its value (statement `i` of
/// `statements` is `%(i+1)`): how many instances its final selection holds,
/// for each statement the run computed.  Every read of a statement's core
/// kept at least these rows of it, since the rest of the core only removes
/// rows; a placed read is printed and checked against them (unit E6).
pub(crate) fn final_rows(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
) -> BTreeMap<usize, u64> {
    let mut finals = BTreeMap::new();
    for (i, statement) in statements.iter().enumerate() {
        if statement.is_context_line() || !statement.is_computed(ctx) {
            continue;
        }
        let Some(selection) = statement.get_selection(ctx) else {
            continue;
        };
        let len = match selection.instance_ids() {
            Operand::Whole(ids) => ids.len(),
            Operand::Cut(ids) => ids.len(),
        };
        finals.insert(i + 1, len as u64);
    }
    finals
}

/// THE ACTUAL OF A PLACED READ of the placement of a tree (`Rk`): what the
/// statement its estimate counts kept in the end ([`final_rows`]).
fn final_actual(read: &crate::plan::place::Read, finals: &BTreeMap<usize, u64>) -> Option<u64> {
    read.said
        .as_ref()
        .and_then(|said| finals.get(&said.keeps).copied())
}

/// THE ACTUAL OF A STAGE OR RING READ (`Sk`): what that read itself kept of
/// the statement its estimate counts, of `kept`, the read's kept lines.
fn stage_actual(
    read: &crate::plan::place::Read,
    kept: &[crate::statement::compiled::CompiledStatement],
) -> Option<u64> {
    let said = read.said.as_ref()?;
    kept.iter()
        .find(|k| k.statement == said.keeps)
        .map(|k| k.rows as u64)
}

/// WHAT EACH ARM OF A PLACED READ WALKED (unit E8), one per arm of its
/// estimate's work (`Said::work`), with the arm's relation (`None` for an
/// own read): the bounded step of `walked` (the steps of the compiled reads
/// the read may be) that walked the same arm, to the statement the read
/// reaches, from the statement it is driven from; `None` where no step did
/// (a line to a statement given by id, a leaf tested per row, a statement
/// given its rows: nothing walked to a budget).
fn walked_arms(
    read: &crate::plan::place::Read,
    walked: &[index::db_diesel::CoreWalked],
) -> Vec<(
    Option<crate::plan::Walk>,
    Option<crate::plan::estimate::Walked>,
)> {
    use crate::plan::place::Driver;
    use crate::plan::{Arm, End};
    use index::db_diesel::WalkedArm;
    let Some(said) = read.said.as_ref() else {
        return Vec::new();
    };
    let find = |tag: usize, from: usize, arm: WalkedArm| {
        walked
            .iter()
            .find(|w| w.tag == tag && w.from == from && w.arm == arm)
            .map(|w| crate::plan::estimate::Walked {
                rows: w.rows,
                budget: w.budget,
                stopped: w.stopped(),
            })
    };
    match &read.driver {
        Driver::Walk { from, arms } => arms
            .iter()
            .map(|a| {
                let arm = match (a.walk.from, a.walk.arm) {
                    (End::Parent, Arm::References) => WalkedArm::Referred,
                    (End::Child, Arm::References) => WalkedArm::Referring,
                    (_, Arm::Containment) => WalkedArm::Contained,
                };
                (Some(a.walk), find(said.keeps, *from, arm))
            })
            .collect(),
        Driver::Own => vec![(None, find(read.of, read.of, WalkedArm::Own))],
        _ => said.work.iter().map(|_| (None, None)).collect(),
    }
}

/// The bounded steps of the compiled reads of tree `tree` (`Rk` of its
/// placement may be any of them).
fn tree_walked(
    facts: &crate::statement::compiled::CompiledFacts,
    tree: usize,
) -> Vec<index::db_diesel::CoreWalked> {
    facts
        .cores
        .iter()
        .filter(|c| c.tree == tree)
        .flat_map(|c| c.walked.iter().copied())
        .collect()
}

/// EVERY PLACED READ AGAINST ITS ESTIMATE (unit E6): of the reads the
/// explanation prints with an estimate and an actual (the placement of each
/// tree, `Rk`, and the stage and ring reads, `Sk`), those whose actual
/// contradicts what the estimator said
/// ([`crate::plan::estimate::Said::contradicted_by`]: a measured or bound
/// `kept` exceeded), each described.  Empty when every estimate held.  Run
/// on every query a debug build answers (`Statement::compute_nodes`), so
/// the test suite gates the claims law 2 makes; `statements` and
/// `ctx` as the execution left them.
pub(crate) fn estimate_violations(
    statements: &[Rc<Statement>],
    ctx: &ExecutionContext,
) -> Vec<String> {
    use crate::statement::staged::StageRound;
    let Some(ir) = ctx.ir.as_ref() else {
        return Vec::new();
    };
    let finals = final_rows(statements, ctx);
    let mut violations = Vec::new();
    let mut check = |name: String,
                     read: &crate::plan::place::Read,
                     actual: Option<u64>,
                     walked: &[index::db_diesel::CoreWalked]| {
        let Some(said) = read.said.as_ref() else {
            return;
        };
        if let Some(actual) = actual {
            if said.contradicted_by(actual) {
                violations.push(format!(
                    "{name} (read %{} of %{}): kept={} known={:?} actual={actual}",
                    read.of,
                    said.keeps,
                    said.kept.atom(),
                    said.kept.provenance()
                ));
            }
        }
        // What the read walked against its work (unit E8).  Not against
        // what it kept: a walk bounds no read's kept rows (law 3, unit U3).
        let arms = walked_arms(read, walked);
        let per_arm: Vec<Option<crate::plan::estimate::Walked>> =
            arms.iter().map(|(_, w)| *w).collect();
        for at in said.work_contradicted_by(&per_arm) {
            violations.push(format!(
                "{name} (read %{} of %{}): arm {} work={} known={:?} walked={}",
                read.of,
                said.keeps,
                at + 1,
                said.work[at].atom(),
                said.work[at].provenance(),
                per_arm[at].map(|w| w.atom()).unwrap_or_default()
            ));
        }
    };
    for (tree, placed) in &ctx.compiled.placements {
        let walked = tree_walked(&ctx.compiled, *tree);
        for (at, read) in placed.reads.iter().enumerate() {
            if ir.tree_of(read.of) == Some(*tree) {
                check(
                    format!("tree {tree} read {}", at + 1),
                    read,
                    final_actual(read, &finals),
                    &walked,
                );
            }
        }
    }
    for staging in &ctx.compiled.stagings {
        for round in &staging.rounds {
            match round {
                StageRound::Read(reads) => {
                    for stage in reads {
                        check(
                            format!("S{}", stage.number + 1),
                            &stage.read,
                            stage_actual(&stage.read, std::slice::from_ref(&stage.kept)),
                            &stage.walked,
                        );
                    }
                }
                StageRound::Ring(ring) => check(
                    format!("S{}", ring.number + 1),
                    &ring.read,
                    stage_actual(&ring.read, &ring.kept),
                    &ring.walked,
                ),
                StageRound::Hand(_) => {}
            }
        }
    }
    violations
}

/// One probe as a value: the statement probed, on its own words, and its
/// outcome.
fn probe_line(
    out: &mut String,
    p: &mut Printer,
    position: usize,
    probe: &crate::execution_context::ProbeActivation,
) {
    // Resolved, the exact instance set; capped (at the probe cap,
    // `limits: probe=`), a cut set.
    let outcome = match probe.resolved {
        Some(n) => set_value("Instance", false, n),
        None => format!("Set<Instance, {}>", Mode::Cut),
    };
    let _ = writeln!(
        out,
        "%{} = {} {} : {outcome}",
        p.next,
        Op::Probe,
        p.name(probe.statement)
    );
    p.probe_number.insert(position, p.next);
    p.next += 1;
}

/// One compiled core: its statements and root, the compiled read as a
/// value, and what it kept of each statement.
fn compiled_core(
    out: &mut String,
    p: &mut Printer,
    core: &crate::statement::compiled::CompiledCore,
) {
    let _ = writeln!(
        out,
        "{} {} {}",
        Op::Core,
        numbered(&core.statements),
        kv(Key::Root, format!("%{}", core.root))
    );
    p.compiled_number.insert(core.read, p.next);
    let _ = writeln!(out, "%{} = {} %{}", p.next, Op::Compiled, core.root);
    for one in &core.kept {
        kept_line(out, one);
    }
    // The antijoins the read tested (`no`, unit NO2): nothing of them is
    // kept.
    for &(no, parent, whole) in &core.antijoins {
        let _ = writeln!(
            out,
            "{INDENT}{} %{no} {} {}",
            Op::Antijoin,
            kv(Key::In, format!("%{parent}")),
            kv(Key::How, if whole { KeptHow::Ids } else { KeptHow::Walk })
        );
    }
    // What each grouped read decided (unit PA2): its pairs true, unknown
    // and false, by the statement its line reaches.
    // A line over two tables (unit TT1) says which table drove it.
    for pairs in &core.pairs {
        let drove = pairs
            .drove
            .map(|drove| {
                use index::db_diesel::PairDrove as D;
                let word = match drove {
                    D::Parent => vocab::PairDrove::Parent,
                    D::Containment => vocab::PairDrove::Containment,
                    D::References => vocab::PairDrove::References,
                    D::Both => vocab::PairDrove::Both,
                    D::Child => vocab::PairDrove::Child,
                };
                format!(" {}", kv(Key::Drove, word))
            })
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "{INDENT}{} %{} {}{drove}",
            Op::Grouped,
            pairs.tag,
            kv(
                Key::Pairs,
                format!("{},{},{}", pairs.yes, pairs.unknown, pairs.no)
            )
        );
    }
    // The line an empty core's facts name (unit A5c).
    if let Some(e) = core.emptied {
        let _ = writeln!(
            out,
            "{INDENT}{} %{} {} {}",
            Op::Emptied,
            e.along,
            kv(Key::Receiver, format!("%{}", e.receiver)),
            kv(Key::Neighbour, format!("%{}", e.neighbour))
        );
    }
    p.next += 1;
}

/// What a compiled read (or a stage read) kept of one statement: `kept %s
/// how=… : Set<Instance, whole|cut> N`.
fn kept_line(out: &mut String, one: &crate::statement::compiled::CompiledStatement) {
    let from_along = |from: usize, along: usize| {
        format!(
            "{} {}",
            kv(Key::Along, format!("%{along}")),
            kv(Key::From, format!("%{from}"))
        )
    };
    let how = match (one.from, one.along, one.given) {
        (Some(from), Some(along), _) if one.cut_staged => {
            format!(
                "{} {}",
                kv(Key::How, KeptHow::Cutstaged),
                from_along(from, along)
            )
        }
        (_, _, _) if one.cut_staged => kv(Key::How, KeptHow::Cutstaged),
        (Some(from), Some(along), _) if one.staged => {
            format!(
                "{} {}",
                kv(Key::How, KeptHow::Staged),
                from_along(from, along)
            )
        }
        (_, _, _) if one.staged => kv(Key::How, KeptHow::Staged),
        (Some(from), Some(along), _) if one.cut_label => {
            format!(
                "{} {}",
                kv(Key::How, KeptHow::Cutlabel),
                from_along(from, along)
            )
        }
        (_, _, _) if one.cut_label => kv(Key::How, KeptHow::Cutlabel),
        (Some(from), Some(along), false) if one.tested.is_some() => {
            let bounds = one.tested.expect("guarded");
            format!(
                "{} {} {} {}",
                kv(Key::How, KeptHow::Perrow),
                from_along(from, along),
                kv(Key::Per, bounds.per_row),
                kv(Key::Total, bounds.total)
            )
        }
        (Some(from), Some(along), false) => {
            format!(
                "{} {}",
                kv(Key::How, KeptHow::Walk),
                from_along(from, along)
            )
        }
        (Some(from), Some(along), true) => {
            format!("{} {}", kv(Key::How, KeptHow::Ids), from_along(from, along))
        }
        (_, _, false) => kv(Key::How, KeptHow::Own),
        (_, _, true) => kv(Key::How, KeptHow::Ids),
    };
    // What it kept is a lower bound exactly when its set is cut.
    let _ = writeln!(
        out,
        "{INDENT}{} %{} {how} : {}",
        Op::Kept,
        one.statement,
        set_value("Instance", one.lower_bound, one.rows)
    );
}

/// The placement the engine made of tree `tree` (by position), from
/// `placed`, the placements of every tree placed, joined: each core's root
/// and why (its membership is the IR's), the reads in the order they can
/// run, what was placed nowhere and the stops.
fn placement(
    out: &mut String,
    ir: &Ir,
    placed: &crate::plan::Placed,
    tree: usize,
    finals: &BTreeMap<usize, u64>,
    walked: &[index::db_diesel::CoreWalked],
) {
    use crate::plan::place::{Placement, RootWhy};

    for core in placed.cores.iter().filter(|c| c.tree == tree) {
        let root = |r: usize, why: RootWord| {
            format!("{} {}", kv(Key::Root, format!("%{r}")), kv(Key::Why, why))
        };
        let r = core.root;
        let reason = match core.why {
            RootWhy::Cheapest(Some(count)) => format!(
                "{} {}",
                root(r, RootWord::Cheapest),
                kv(Key::Rows, count.atom())
            ),
            RootWhy::Cheapest(None) => root(r, RootWord::Cheapest),
            RootWhy::First => root(r, RootWord::First),
            RootWhy::Budgeted(Some(count)) => format!(
                "{} {}",
                root(r, RootWord::Budgeted),
                kv(
                    Key::Rows,
                    format!("{}/{}", count.atom(), placed.budgets.all_rows)
                )
            ),
            RootWhy::Budgeted(None) => root(r, RootWord::Budgeted),
        };
        let _ = writeln!(out, "{} {} {reason}", Op::Core, numbered(&core.statements));
        alternatives(out, &core.compared);
    }
    for (at, read) in placed.reads.iter().enumerate() {
        if ir.tree_of(read.of) != Some(tree) {
            continue;
        }
        // What its statement kept in the end: at most what this read kept
        // of it (unit E6).
        // An optional statement found from its child: the line selects it,
        // and asks it of its bodies (unit BE).
        let bodies = matches!(
            read.driver,
            crate::plan::place::Driver::Kept(from)
                if ir.statement(from).and_then(|s| s.parent) == Some(read.of)
        );
        placed_read(
            out,
            &format!("R{}", at + 1),
            read,
            final_actual(read, finals),
            walked,
            bodies,
        );
    }
    // What was placed nowhere (a core that stopped).  A set step is no read:
    // the engine combines it from its operands, which are placed.
    let unplaced: Vec<usize> = ir
        .instructions()
        .iter()
        .filter(|i| !matches!(i.op, crate::plan::Op::SetStep(_)))
        .map(|i| i.value)
        .filter(|v| ir.tree_of(*v) == Some(tree))
        .filter(|v| !placed.placement.contains_key(v))
        .collect();
    if !unplaced.is_empty() {
        let _ = writeln!(out, "{} {}", Op::Unplaced, numbered(&unplaced));
    }
    debug_assert!(placed
        .placement
        .values()
        .all(|p| matches!(p, Placement::Read(r) | Placement::Fused { read: r, .. } if *r < placed.reads.len())));
    for stop in placed
        .stops
        .iter()
        .filter(|s| ir.tree_of(s.statement()) == Some(tree))
    {
        let _ = writeln!(out, "{}", stop.line(&placed.budgets));
    }
}

/// One read the placement planned, named `name` (`Rk`, or `Sk` for a
/// stage read): its driver, stage and mode, then its arms, its tests and the
/// ids bound into it.
fn placed_read(
    out: &mut String,
    name: &str,
    read: &crate::plan::place::Read,
    actual: Option<u64>,
    walked: &[index::db_diesel::CoreWalked],
    bodies: bool,
) {
    use crate::plan::place::{Driver, ReadMode, Stage, WalkKind};
    let mut arms = Vec::new();
    let driver = match &read.driver {
        Driver::Own => kv(Key::Driver, DriverWord::Own),
        Driver::Given(p) => format!(
            "{} {}",
            kv(Key::Driver, DriverWord::Value),
            kv(Key::From, format!("%{p}"))
        ),
        Driver::Materialised => kv(Key::Driver, DriverWord::Materialised),
        Driver::Operands(o) => format!(
            "{} {}",
            kv(Key::Driver, DriverWord::Ids),
            kv(Key::From, listed(o))
        ),
        Driver::Walk { from, arms: walked } => {
            for a in walked {
                let mut arm = format!(
                    "{INDENT}{} {} {} {} {}",
                    Op::Arm,
                    match a.walk.arm {
                        crate::plan::Arm::References => "refs",
                        crate::plan::Arm::Containment => "has",
                    },
                    kv(
                        Key::Kind,
                        match a.kind {
                            WalkKind::Target => WalkWord::Target,
                            WalkKind::Extent => WalkWord::Extent,
                        }
                    ),
                    kv(Key::Budget, a.budget),
                    kv(Key::Visits, a.rows.word())
                );
                if a.fenced {
                    let _ = write!(arm, " {}", Flag::Fenced);
                }
                if let Some(c) = a.count {
                    let _ = write!(arm, " {}", kv(Key::Count, c.atom()));
                }
                arms.push(arm);
            }
            format!(
                "{} {}",
                kv(Key::Driver, DriverWord::Walk),
                kv(Key::From, format!("%{from}"))
            )
        }
        Driver::Kept(p) => format!(
            "{} {}{}",
            kv(Key::Driver, DriverWord::Kept),
            kv(Key::From, format!("%{p}")),
            if bodies {
                format!(" {}", Flag::Bodies)
            } else {
                String::new()
            }
        ),
    };
    let stage = match read.stage {
        Stage::Operand => format!(" {}", kv(Key::Stage, StageWord::Before)),
        Stage::Core => String::new(),
        Stage::Optional => format!(" {}", kv(Key::Stage, StageWord::After)),
        Stage::Staged => format!(" {}", kv(Key::Stage, StageWord::Staged)),
        Stage::Ring => format!(" {}", kv(Key::Stage, StageWord::Ring)),
    };
    let mode = match read.mode {
        ReadMode::Whole => Mode::Whole,
        ReadMode::Cut => Mode::Cut,
        ReadMode::AtRunTime => Mode::Runtime,
    };
    // What the estimator said before the read, and what it kept (unit E6).
    let mut said = String::new();
    if let Some(e) = &read.said {
        let work: Vec<String> = e.work.iter().map(|w| w.atom()).collect();
        let _ = write!(
            said,
            " {} {} {}",
            kv(Key::Work, work.join(",")),
            kv(Key::Kept, e.kept.atom()),
            kv(
                Key::Known,
                format!(
                    "{},{}",
                    known_word(e.work_provenance()),
                    known_word(e.kept.provenance())
                )
            )
        );
        if let Some(n) = actual {
            let _ = write!(said, " {}", kv(Key::Actual, n));
        }
        // What each arm walked, as the read returned it (unit E8): only
        // where some arm's step reported, `?` for an arm whose did not.
        let arms = walked_arms(read, walked);
        if arms.iter().any(|(_, w)| w.is_some()) {
            let atoms: Vec<String> = arms
                .iter()
                .zip(&e.work)
                .map(|((_, w), work)| match w {
                    Some(w) => w.atom(),
                    None => format!("?/{}", work.lo().budget()),
                })
                .collect();
            let _ = write!(said, " {}", kv(Key::Walked, atoms.join(",")));
        }
    }
    let _ = writeln!(
        out,
        "{name} = {} %{}{stage} {driver}{said} : {mode}",
        Op::Read,
        read.of
    );
    for arm in arms {
        let _ = writeln!(out, "{arm}");
    }
    for (value, depth) in &read.tests {
        let _ = writeln!(
            out,
            "{INDENT}{} %{value} {}",
            Op::Test,
            kv(Key::Depth, depth)
        );
    }
    for bound in &read.bound {
        let _ = writeln!(
            out,
            "{INDENT}{} %{}{}",
            Op::Ids,
            bound.value,
            if bound.fenced {
                format!(" {}", Flag::Fenced)
            } else {
                String::new()
            }
        );
    }
    alternatives(out, &read.compared);
}

/// The alternatives a choice of the line above was made among, one line
/// each, in the order compared: the alternative, what the estimator said
/// each of its asks works (as `work=` of a placed read), and `: cut` when
/// it is known to be cut.  What the choice computed, printed as it was.
fn alternatives(out: &mut String, compared: &[crate::plan::place::Alternative]) {
    for alternative in compared {
        let work: Vec<String> = alternative.weighed.work.iter().map(|w| w.atom()).collect();
        let cut = if alternative.weighed.total.over {
            format!(" : {}", Mode::Cut)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "{INDENT}{} %{} {}{cut}",
            Op::Alternative,
            alternative.of,
            kv(Key::Work, work.join(","))
        );
    }
}

/// How an estimate is known, as its token.
fn known_word(known: crate::plan::estimate::Provenance) -> KnownWord {
    use crate::plan::estimate::Provenance;
    match known {
        Provenance::Measured => KnownWord::Measured,
        Provenance::Bound => KnownWord::Bound,
        Provenance::AtLeast => KnownWord::Atleast,
        Provenance::Guess => KnownWord::Guess,
        Provenance::Unknown => KnownWord::Unknown,
    }
}

/// THE ROUNDS OF A CORE READ IN STAGES (unit G1a): the core and why it is
/// staged, then each round, its stage reads as placed, each with its SQL
/// statements (of `records`, whose stage reads it marks as `shown`) and
/// what it kept of its statement; a round that hands statements on cut lists
/// them.
fn staged_rounds<'r>(
    out: &mut String,
    p: &mut Printer<'r>,
    staging: &crate::statement::staged::Staging,
    records: &[&'r SqlRecord],
    budgets: crate::plan::Budgets,
    shown: &mut HashSet<usize>,
) {
    use crate::plan::place::Stop;
    use crate::statement::staged::StageRound;
    let why = match staging.stop {
        Some(Stop::TooManyTests { tests, .. }) => format!(
            " {} {} {}",
            kv(Key::Why, vocab::StopWhy::Tests),
            kv(Key::Tests, tests),
            kv(Key::Budget, budgets.tests)
        ),
        Some(Stop::TooDeep { depth, .. }) => format!(
            " {} {} {}",
            kv(Key::Why, vocab::StopWhy::Depth),
            kv(Key::Depth, depth),
            kv(Key::Budget, budgets.depth)
        ),
        None => String::new(),
    };
    let _ = writeln!(out, "stages of {}:{why}", numbered(&staging.statements));
    for (at, round) in staging.rounds.iter().enumerate() {
        let _ = writeln!(out, "round {}:", at + 1);
        match round {
            StageRound::Read(reads) => {
                for stage in reads {
                    let actual = stage_actual(&stage.read, std::slice::from_ref(&stage.kept));
                    placed_read(
                        out,
                        &format!("S{}", stage.number + 1),
                        &stage.read,
                        actual,
                        &stage.walked,
                        false,
                    );
                    let of_stage: Vec<&SqlRecord> = records
                        .iter()
                        .copied()
                        .filter(|r| r.issuer.map(|i| i.step) == Some(Step::Stage(stage.number)))
                        .collect();
                    shown.insert(stage.number);
                    p.reads(out, of_stage);
                    kept_line(out, &stage.kept);
                }
            }
            StageRound::Ring(ring) => {
                let actual = stage_actual(&ring.read, &ring.kept);
                placed_read(
                    out,
                    &format!("S{}", ring.number + 1),
                    &ring.read,
                    actual,
                    &ring.walked,
                    false,
                );
                let of_ring: Vec<&SqlRecord> = records
                    .iter()
                    .copied()
                    .filter(|r| r.issuer.map(|i| i.step) == Some(Step::Stage(ring.number)))
                    .collect();
                shown.insert(ring.number);
                p.reads(out, of_ring);
                for kept in &ring.kept {
                    kept_line(out, kept);
                }
            }
            StageRound::Hand(handed) => {
                for (v, rows) in handed {
                    let _ = writeln!(
                        out,
                        "{INDENT}{} %{v} {} : {}",
                        Op::Kept,
                        kv(Key::How, KeptHow::Cutstaged),
                        set_value("Instance", true, *rows)
                    );
                }
            }
        }
    }
}

/// The first line of every explanation.
const HEADER: &str = "askl explain\n";

/// The error section; a blank line before it unless it is all there is.
fn error(out: &mut String, message: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str("error:\n");
    for text in message.lines() {
        let _ = writeln!(out, "{}", format!("{INDENT}{text}").trim_end());
    }
}

/// A statement as printed: its line, who it was for, and its record.
struct Shown<'r> {
    line: String,
    head: Head,
    record: &'r SqlRecord,
}

/// Who a SQL statement was issued for: the statement (`%s`, the line's
/// subject) and the step (`step=`); neither for one issued outside every
/// statement's work.
#[derive(Debug, Clone, Default)]
struct Head {
    statement: Option<usize>,
    step: Option<String>,
}

impl Head {
    /// The subject and the step, as a read line prints them after its
    /// operation: ` %s step=…`, or what of it there is.
    fn text(&self) -> String {
        let mut text = String::new();
        if let Some(n) = self.statement {
            let _ = write!(text, " %{n}");
        }
        if let Some(step) = &self.step {
            let _ = write!(text, " {}", kv(Key::Step, step));
        }
        text
    }
}

/// How many of the slowest statements the timed explanation lists.
const SLOWEST: usize = 5;

/// A time in microseconds, as the explanation prints it: milliseconds to
/// the microsecond.
fn millis(us: u64) -> String {
    format!("{}.{:03}ms", us / 1000, us % 1000)
}

/// The timed explanation's tail: the request's wall time, what the
/// statements printed took in all, and the slowest of them by time (ties by
/// number), each with its value number, who it was for and its shape.
fn timing(out: &mut String, elapsed: std::time::Duration, printed: Vec<(usize, Shown)>) {
    let wall = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
    let summed: u64 = printed.iter().filter_map(|(_, s)| s.record.took_us).sum();
    let unfinished = printed
        .iter()
        .filter(|(_, s)| s.record.took_us.is_none())
        .count();
    out.push_str("\ntime:\n");
    let _ = writeln!(
        out,
        "{INDENT}{} {} {} {}{}",
        Op::Request,
        kv(Key::Took, millis(wall)),
        kv(Key::Statements, printed.len()),
        kv(Key::Summed, millis(summed)),
        if unfinished > 0 {
            format!(" {}", kv(Key::Unfinished, unfinished))
        } else {
            String::new()
        }
    );
    let mut slowest: Vec<&(usize, Shown)> = printed
        .iter()
        .filter(|(_, s)| s.record.took_us.is_some())
        .collect();
    slowest.sort_by_key(|(n, s)| (std::cmp::Reverse(s.record.took_us), *n));
    if slowest.is_empty() {
        return;
    }
    out.push_str("slowest:\n");
    for (n, shown) in slowest.into_iter().take(SLOWEST) {
        let mut line = format!(
            "{INDENT}{} %{n} {}",
            Op::Slow,
            kv(Key::Took, millis(shown.record.took_us.unwrap_or(0)))
        );
        if let Some(s) = shown.head.statement {
            let _ = write!(line, " {}", kv(Key::For, format!("%{s}")));
        }
        if let Some(step) = &shown.head.step {
            let _ = write!(line, " {}", kv(Key::Step, step));
        }
        let _ = write!(line, " {}", Path::of(shown.record.path));
        if let Some(cache) = shown.record.cache {
            let _ = write!(line, " {}", Branch::of(cache.branch));
        }
        let _ = writeln!(out, "{line} #{}", shown.record.shape());
    }
}

/// One SQL statement as a value, after its `%n = `: `read` (or `populate`),
/// who it was for, its path, branch, cache outcome (live only) and shape,
/// its limit and rows, with `timed` how long it took, and its mode.
fn read_line(record: &SqlRecord, head: &Head, style: Style, timed: bool) -> String {
    let mut line = String::from(match record.path {
        SqlPath::LayerPopulate => Op::Populate.word(),
        _ => Op::Read.word(),
    });
    line.push_str(&head.text());
    let _ = write!(line, " {}", Path::of(record.path));
    if let Some(cache) = record.cache {
        let _ = write!(line, " {}", Branch::of(cache.branch));
        if style == Style::Live {
            let _ = write!(line, " {}", Cache::of(cache.outcome));
        }
    }
    let _ = write!(line, " #{}", record.shape());
    let mut mode = None;
    match record.limit {
        None => {
            let _ = write!(line, " {}", Flag::Nolimit);
        }
        Some(limit) => {
            let _ = write!(line, " {}", kv(Key::Limit, limit.limit.get()));
            match limit.rows {
                None => {
                    let _ = write!(line, " {}", kv(Key::Rows, "?"));
                }
                Some(rows) => {
                    let _ = write!(line, " {}", kv(Key::Rows, rows));
                    mode = Some(match record.cut() {
                        Some(cut) => {
                            let _ = write!(line, " {}", Flag::of_cut(cut));
                            Mode::Cut
                        }
                        None => Mode::Whole,
                    });
                }
            }
        }
    }
    if timed {
        let took = record.took_us.map_or("?".to_string(), millis);
        let _ = write!(line, " {}", kv(Key::Took, took));
    }
    if let Some(mode) = mode {
        let _ = write!(line, " : {mode}");
    }
    line
}

/// The answer's size and its warnings.
fn answer(out: &mut String, res: &ExecutionResult) {
    let symbols: BTreeSet<i64> = res.nodes.0.iter().map(|n| n.symbol.id).collect();
    let pairs: BTreeSet<(i64, i64)> = res
        .edges
        .0
        .iter()
        .map(|(from, to, _)| (from.symbol_id.0, to.symbol_id.0))
        .collect();
    out.push_str("\nanswer:\n");
    let _ = writeln!(
        out,
        "{INDENT}{} {} {} {} {} {} {}",
        Op::Totals,
        kv(Key::Instances, res.nodes.0.len()),
        kv(Key::Symbols, symbols.len()),
        kv(Key::Shown, res.shown.symbols().len()),
        kv(Key::References, res.edges.0.len()),
        kv(Key::Edges, pairs.len()),
        kv(Key::Containment, res.has_edges.0.len()),
    );
    if !res.edges_truncated.is_empty() {
        let _ = writeln!(
            out,
            "{INDENT}{} {}",
            Op::Edgecapped,
            kv(Key::Symbols, res.edges_truncated.len())
        );
    }
    // The warnings are prose: the notices as the user gets them.
    out.push_str("warnings:\n");
    if res.warnings.is_empty() {
        let _ = writeln!(out, "{INDENT}none");
    }
    for w in &res.warnings {
        let _ = writeln!(
            out,
            "{INDENT}{:?} line {} `{}`: {}",
            w.kind,
            line(&w.span),
            w.span.as_str().trim(),
            w.message
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::db_diesel::sql_trace::{
        CacheBranch, CacheOutcome, CacheUse, ReadLimit, TracedLimit,
    };

    fn record(cache: Option<CacheUse>, limit: Option<(i64, Option<usize>)>) -> SqlRecord {
        SqlRecord {
            path: if cache.is_some() {
                SqlPath::CachedRead
            } else {
                SqlPath::DirectLoad
            },
            cache,
            sql: "SELECT a FROM t LIMIT $1".to_string(),
            binds: Vec::new(),
            rendered: String::new(),
            limit: limit.map(|(limit, rows)| TracedLimit {
                limit: ReadLimit::rows(limit),
                ordered: false,
                rows,
            }),
            issuer: None,
            took_us: None,
        }
    }

    /// Who a read was for: statement `n` in `step`.
    fn head(n: Option<usize>, step: Option<&str>) -> Head {
        Head {
            statement: n,
            step: step.map(str::to_string),
        }
    }

    /// Timed, a read says how long it took, in milliseconds to the
    /// microsecond; one whose future never finished says `?`.
    #[test]
    fn a_timed_read_says_how_long_it_took() {
        let shape = record(None, None).shape();
        let took = SqlRecord {
            took_us: Some(291_402),
            ..record(None, Some((6, Some(2))))
        };
        assert_eq!(
            read_line(&took, &head(Some(2), Some("own")), Style::Snapshot, true),
            format!("read %2 step=own direct_load #{shape} limit=6 rows=2 took=291.402ms : whole")
        );
        assert_eq!(
            read_line(&record(None, None), &Head::default(), Style::Live, true),
            format!("read direct_load #{shape} nolimit took=?")
        );
        assert_eq!(
            read_line(&took, &Head::default(), Style::Live, false),
            format!("read direct_load #{shape} limit=6 rows=2 : whole")
        );
    }

    /// A read says its path, branch, shape, limit, rows and mode; whether
    /// the cache answered it only live.
    #[test]
    fn a_read_says_its_path_shape_limit_rows_and_mode() {
        let cached = Some(CacheUse {
            branch: CacheBranch::Persistent,
            outcome: CacheOutcome::Hit,
        });
        let shape = record(None, None).shape();
        assert_eq!(shape.len(), index::db_diesel::sql_trace::SHAPE_HASH_LEN);
        assert_eq!(
            read_line(
                &record(cached, Some((6, Some(6)))),
                &head(Some(2), Some("own")),
                Style::Live,
                false
            ),
            format!(
                "read %2 step=own cached_read persistent hit #{shape} limit=6 rows=6 unordered : cut"
            )
        );
        assert_eq!(
            read_line(
                &record(cached, Some((6, Some(2)))),
                &Head::default(),
                Style::Snapshot,
                false
            ),
            format!("read cached_read persistent #{shape} limit=6 rows=2 : whole")
        );
        assert_eq!(
            read_line(
                &record(None, Some((6, None))),
                &Head::default(),
                Style::Live,
                false
            ),
            format!("read direct_load #{shape} limit=6 rows=?")
        );
        assert_eq!(
            read_line(
                &record(None, None),
                &head(None, Some("answer")),
                Style::Live,
                false
            ),
            format!("read step=answer direct_load #{shape} nolimit")
        );
    }
}
