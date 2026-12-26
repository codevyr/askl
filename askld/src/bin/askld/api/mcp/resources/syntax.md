# Askl query syntax

Askl is a pattern-matching language over an indexed code graph. A query is one or
more **statements**. A statement is written with **words** — names, type
words, sources, relationship words, tests — and an optional `{ }` **scope**
that expresses a relationship to nested statements. Newlines or `;` separate
statements; a `{` must be on the same line as its words to attach.

## Names — where a statement starts
- `"name"` — exact, **case-sensitive**. With no separator it matches the **last
  path component** (leaf): `"main"` matches `main`, not `domain` or `main_helper`.
  With `.` `/` `:` it is a token pattern over the full symbol path
  (`"http.Handler"` needs both tokens in order).
- `g"pat*"` — **glob** (wildcards are opt-in; a `*` in a plain `"..."` is literal).
  `*` = any run. Anchored to the whole leaf, so use `*x*` for "contains".
  Smart-case: all-lowercase = case-insensitive, any uppercase = case-sensitive.
  Needs a run of >=3 literal characters to use the index.
- A type word with a name: `func("n")` (= `func "n"`), `type("n")`,
  `data("n")`, `macro("n")`, `field("n")`/`method("n")`, `mod("n")`,
  `file("n")`, `dir("n")`.
- `search("literal")` — full-text over raw source bytes; one result symbol per
  match. **Literal only — no regex** (`search("a|b")` matches the text `a|b`; to OR
  literals, `search("a") union search("b")` or `search("a"); search("b")`). It
  is a **source** (see Sources): filter it with `where`. To find a
  **symbol by name, prefer a glob `g"*name*"`** (indexed, cheaper) — use `search()`
  only for non-symbol text. `>=3` chars, smart-case, options `whole_word=true`,
  `case="sensitive"|"insensitive"`, `limit=500`.
- **One expression per kind per statement.** The kinds are name, type,
  project, package and relationship. Different kinds side by side all hold,
  in any order: `func "main"` = `"main" func`, `project("p") func("main")`.
  Two of one kind side by side are an error that prints both ways to join
  them: `"a" "b"` → `"a" and "b"` or `"a" or "b"`; `macro func` → `macro or
  func`; `"main" not "len"` → `"main" and not "len"`. A type word with a
  name is the type and the name together, so `func("a") func("b")` and `func("a")
  data` are two types too: write `func("a") or func("b")`. Several names
  at once: `"a" or "b"` (one branch, one no-match warning for the group).
  `or` may join kinds: `"main" or func`, `project("a") or package("b")`.
- **A combination that can never match is an error** that says to use `or`:
  `"a" and "b"` (a symbol has one name), `func and data`, `project("a") and
  project("b")` — also as one part of a larger expression.
  Inside a scope `or` versus `;` is the contrast: `X { A or B }` disjoins,
  `X { A ; B }` conjoins. See Scopes.

## Sources — `where`, `union`, `minus`, `intersect`, `all`, `quiet`
- A **source** is a set fixed before any candidate is looked at: a label use
  `#x` (what the statement labelled `@x` selected, also `use("x")`),
  `search("…")`, `loc("file", line)`, `layer { }`, and `all` (the whole
  index; top level only).
- **A label is used only by the top-level statements after the one that
  defines it** (`@x "a"; "b" { #x }`); a use before it is an error, and a
  use inside the same top-level statement is refused as not executable yet:
  define the label in an earlier statement, separated by `;`. Each
  top-level statement is answered whole before the next starts, so a label
  holds its statement's final rows, for a `#x` and for a `@x` inside a
  later `layer { }` alike.
- **A source is followed by `where` and the tests that filter it**:
  `#x where func`, `search("TODO") where project("linux")`, `all where func`
  (every function, budget-bounded). After `where` a name filters too:
  `#x where "a"` is the rows of x named a. A test beside a source without
  `where` is an error that prints the `where` form (`#x func` →
  `#x where func`); so is a test before the source or after the tests
  of its `where` ended (one `where` per statement). A statement with no
  source has no `where`.
- **`union` joins sources**: `#x union #y`, `search("a") union search("b")`.
  Two sources side by side are an error that offers `union`. `and`, `or`,
  `not` join tests and never take a source: `search("a") or search("b")` →
  `search("a") union search("b")`; `#x and func` → `#x where func`.
- **Parentheses where `union` meets `where`**: `(#x union #y) where func`;
  `#x union #y where func` is an error. A filtered source in parentheses is
  that source: `(#x where func)`.
- **The set steps `union`, `minus`, `intersect`** combine sources by their
  rows; a set expression is the head of its statement, so its other words
  (`where`, `symbol`, a relationship word, `some`, `no`) and its braces act
  on the result: `quiet @all func(g"vfs_*"); quiet @k func { "kfree" };
  #all minus #k`.
  - `#a minus #b`: the rows of `a` whose symbol is not among `b`'s.
    `#a intersect #b`: the rows of `a` and of `b` whose symbol is among the
    other's (either order gives the same). They compare **symbols**: a row
    stays or goes with every row of its symbol.
  - `#a minus instances(#b)`, `#a intersect instances(#b)` compare exact
    instances: the rows of `a` that are not rows of `b`, the rows in both.
    `instances( )` stands on the right side only.
  - Two different set words need parentheses: `(#a minus #b) union #c` or
    `#a minus (#b union #c)`; one word chains, `#a minus #b minus #c` read
    left to right. An operand filtered in its own parentheses is filtered
    alone: `#a union (#b where func)`.
  - In braces, `all` is what the parent relates to, and is written only left
    of `minus`: `"vfs_read" { all minus #w }` lists what vfs_read relates to
    outside `w`. A set expression in braces is a statement like any other,
    required when it holds a start (`minus` by its left side, `union` by
    every operand, `intersect` by either): `"a" { #x minus #y }` keeps `a`
    only when one of its relations is in the result.
  - By symbol is not by name: the same function in two projects is two
    symbols, and a `search` match is a symbol of its own. Sides that can
    share no symbol say so: "`#x` and `#y` come from different projects
    (`linux`, `ucx`) and share no symbol, so `intersect` keeps none" (or
    "…, so `minus` removed nothing").
  - An empty `minus` whose exact form keeps rows says so: "every symbol in
    `#x` is also in `#y`, so `minus` keeps none. `#y` holds other instances
    of them: write `#x minus instances(#y)` to remove only the same
    instances."
  - A set step asks nothing of its rows, which `no` does: `#all minus #k`
    keeps a function that is only declared (its symbol is not in `k`),
    while `func(g"vfs_*") { no "kfree" }` does not keep it (it cannot be
    asked). An operand whose own statement left something out keeps its
    own notice; the step adds none.
  - A cut operand: a cut left side of `minus`, or a cut operand of `union`,
    gives a lower bound ("at least"). A cut RIGHT side of `minus` is tested
    per row: each row of the left side in hand is asked of the right
    side's own statement (would it have found that row's symbol; with
    `instances( )`, that row), so `#all minus #k` with a whole `#all` is
    exact however much `#k` was cut. A cut operand of `intersect` is tested
    the same way against the other side's symbols: exact beside a whole
    side, a lower bound when both are cut. The same holds under `no`: `{ no
    #k }` with a cut `#k` keeps what `{ no func { "kfree" } }` keeps. A row
    the test cannot decide within its budget (or a cut `search` / `layer {
    }`, which has no such test) is undecided, not kept, and the answer says
    it is incomplete.
  - The refusals, each with what to write: two set words without
    parentheses; `{ minus #x }` (write `all minus #x`); `all` in braces
    elsewhere (write its tests alone, `{ func }`); a test as an operand
    (`#x minus func` → `#x where not func`); a statement as an operand
    (label it: `quiet @k func { "kfree" }`, then `#a minus #k`); `symbol` on
    one operand (`(#x union #y) symbol`); `instances( )` on the left. Not
    run yet: two `search` / `loc` / `layer { }` operands in one expression
    that compares (label one first), and a step that would compare the
    symbols of `all` in braces.
- A match of `search` is a symbol of its own, never a function:
  `search("a") where func` is an error; the functions holding a match are
  `func { has search("a") }`.
- **`quiet`** in front of a top-level statement computes it and its labels
  and draws nothing of it: `quiet @k func { "kmalloc" }; #k where
  package("fs")` shows only the second statement's rows.

## Scopes — relationships
- `"x" { }`  what `x` relates to: for a function, what it calls and references.
- `{ "x" }`  what relates to `x`: its callers and users, and what contains it.
- `"a" { "b" { "c" } }`  a relates to b, b to c.
- **A bare `{ }` accepts every relationship.** There are four; they are
  disjoint, and each is one mark of the report:
  - `has`      `▸`  containment (the indexer's tree, not byte ranges)
  - `refs`     `→`  an ordinary reference: a token of the source names the target
  - `declares` `↦`  the source macro's invocation declared the target
  - `holds`    `⇢`  a slot (struct field, interface method) and a function
    stored in it or implementing it

  Written on a statement, a word narrows that statement's `{ }` to its
  relationship: `file("/proj/x.c") { has func }` is the functions in the file;
  bare `{ func }` also lists the ones it refers to. Two functions can only
  refer to each other. See **Relationship words**.
- **`;` inside a scope conjoins — `or` disjoins.** `X { A ; B }` are two
  *statements* in one scope and keep `X` only where it relates to *both*:
  `dir("/proj") { has mod ; has file }` lists directories holding a module **and**
  a file. `X { A or B }` is one statement and keeps `X` if it relates to
  *either*: `dir("/proj") { has mod or file }` lists directories holding a
  module **or** a file. A child that matches nothing empties the
  whole conjunction, so `"x" { "b" ; "typo" }` returns nothing.
  (At the **top level**, `;` just separates statements and their results are
  unioned into one answer — it only conjoins inside `{ }`.)
- A bare scope includes containment for every kind of parent, so
  `file("/proj/x.c") { func }` lists the functions in the file with no `has`.
- `X { }` lists what is inside `X` at **any depth**, except **folded** symbols:
  ones nobody wrote down in normal code, i.e. what macros generated for
  themselves (`__compiletime_assert_N`, an unused `name##_show`).  Folding only
  hides — `X { }` still lists what sits *inside* a folded declaration.
- `X { unnest }` lists the folded symbols too.  `X { nested }` lists exactly
  one level down.  The mode goes **inside** the braces, on the statement whose
  reach it bounds (upward: `unnest { "x" }`), and acts on that statement
  only; `context nested` in braces holds it for every statement of them.
  **A mode decides whether folded symbols take part in a statement that
  names nothing, never what a relationship means**: `unnest` brings them in
  on any unnamed statement, optional or between two names
  (`file("x.c") { unnest func { "y" } }`); `nested` lists one level on an
  optional statement and changes nothing on a statement between two names (`has` stays
  containment at any depth); on a statement that names something neither
  changes anything.
- Naming a symbol always finds it, folded or not: `X { "__compiletime_assert_7" }`.
- An optional statement that passed over folded symbols says so in `warnings`: "`{ }`
  leaves out 1 folded (macro-generated) symbol: `__se_sys_read`. Add `unnest`
  …"; with `unnest` on that statement they are listed. (Not said of a statement
  between two names, where what `unnest` lets in must still relate to them.)
  Heed it in a call chain: a generated function nobody names breaks the chain
  there (`"__x64_sys_read" { }` lists no callee), and `unnest` on that
  statement shows the hop.  An optional statement a limit cut says "at least N symbols in …" instead.
- **Macros (C).** Using a macro is an edge from whoever typed the use:
  `f -> BUILD_BUG_ON`. What is typed in a macro's arguments belongs to that
  same function, not to a declaration the macro generated
  (`BUILD_BUG_ON(sizeof(struct x))` in `f` gives `f -> x`). A helper handed to
  a generating macro has an edge from **each** generated function that uses it:
  `KHASH_INIT(x, int, my_hash)` gives `kh_get_x -> my_hash` and
  `kh_put_x -> my_hash`, while `KHASH_INIT` itself is an edge from the file.
- **`#include` inside a function or an initializer (C).** A dispatcher or
  table built from a header of `__SYSCALL(0, sys_read)` lines refers to what
  those lines name: `"x64_sys_call" { func }` lists the system calls.  The
  header refers to them as well.
- **A macro leads to what its invocations declared.** `DEFINE_MUTEX(lock)`
  gives `file -> DEFINE_MUTEX -> lock`, not `lock -> DEFINE_MUTEX`; a function
  written `PROFILE_FUNC(int, send, x) { … }` is reached from `PROFILE_FUNC`
  and does not lead to it.  `macro("DEFINE_MUTEX") { }` lists every mutex
  declared with it; `{ "lock" }` shows `DEFINE_MUTEX` beside the users.  A
  macro that only redeclares (`EXPORT_SYMBOL(foo)`) has no edge to `foo`.  A
  macro is ONE node: `A -> MACRO -> d` does not mean `A`'s invocation
  declared `d`, so do not read a path through a macro as a call chain.
  (`declares` asks for exactly these edges; see Relationship words for what
  today's indices record.)
- "at least N symbols in `<statement>`: the read that found them stopped at
  its limit, so each is a true match and there may be more" (any statement:
  one read by itself, a label use, a statement of a nested query, an
  optional statement whose read or whose neighbour was cut) and "none found
  in `<statement>` within the read's limit; there may be some" (the same,
  with no row kept) mean a limit cut that statement's answer; a `search`
  says it of its matches ("at least N matches in `search(…)`: …").  "the 1
  symbol in `<statement>` is here, but not every instance of it was read:
  …" / "all N symbols in `<statement>` are here, but not every instance of
  them was read: …" mean every symbol was found and the read stopped at its
  limit of rows: some instances are missing (the node's popup lists them
  all), and a line from them may be.  Folded symbols an optional statement
  leaves out never cause them.  Counts then read "at least N symbols", or
  "N of at least M symbols" (M is how far the reading got, not a total), and
  JSON carries `"incomplete": true`; `"truncated"` alone ("N of M symbols
  are shown") means everything was found and `limits(symbols=)` shows more
  of it.

## Instances and `symbol` — what a statement stands for
- **A statement stands for instances.** A symbol can have several: a
  declaration in a header, a definition in a `.c` file, one per driver for a
  name they all define. The conditions in a statement's braces must hold of
  ONE instance. `has` reaches the instance its parent holds; a reference
  names a symbol, so it reaches every instance of it. So
  `file("/linux/include/linux/fs.h") { has func("vfs_read") { "rw_verify_area" } }`
  is empty: `fs.h` holds the declaration, and the definition makes the call.
- **`symbol`**, a word of the statement like `some` or `quiet`, makes it
  stand for symbols: its braces hold of all its instances together, one
  instance may meet one condition and another the next.
  `… { has func("vfs_read") symbol { "rw_verify_area" } }` is kept.
  `file("/linux/include/linux/slab.h") { has func symbol { "kfree" } }` reads
  a header as an API: the 7 functions declared there whose bodies use
  `kfree`. Without `symbol`, `{ has func { } }` on a header lists what the
  prototypes name.
- **A required child is asked of the parent's instances that have a
  body**: a definition, a file the indexer read, a directory or a module
  (through its files). A prototype, an `extern`, a forward declaration and
  a comment are not asked, so
  `file("/linux/include/linux/slab.h") { has func { "gfp_t" } }` keeps the
  functions the header defines, not the prototypes whose signatures name
  `gfp_t`, and a function only declared in the index relates to nothing
  through a required child. The same holds for
  the statements found through a named child (`{ { "kfree" } }`). A child
  listed from its parent asks nothing: `"vfs_read" { }` lists what a
  prototype names too.
- **Under `symbol` the symbol is asked as a whole**: when one of its
  instances has a body anywhere, the lines of ALL its instances count, the
  declarations' too: `… { has func symbol { "kfree" } }` asks the
  definition elsewhere, and `data("cgroup_mutex") symbol { "mutex" }` is
  kept through `extern struct mutex cgroup_mutex;`, though the definition
  `DEFINE_MUTEX(cgroup_mutex)` names only the macro. A symbol only declared
  everywhere has no body and is not asked, with the word or without.
- A module, a directory, a Go package is one thing, with or without the
  word, however many files it spans. A label use `#a` stands for the
  instances its label found; `#a symbol` for their symbols.
- When only another instance would match, the empty answer's note says so
  and names the statement to mark: "`"__weak"` matched symbols, but none of
  them relate to `func("hyperv_cleanup")`. Another instance of the same
  symbol does: write `func("hyperv_cleanup") symbol`."
- **What was not asked is said** (in `warnings`, at the statement's words):
  - "1,515 symbols in `has func` are only declared here, so `{ "x" }` was
    not asked of them: write `has func symbol` to ask their definitions."
    → the answer is not empty, and the statement met prototypes of
    functions defined elsewhere that its braces did not ask; run the form
    it names to ask those definitions too. Said only where a definition
    exists elsewhere; a count that a read's limit stopped says "at least".
  - "`func("printf")` is only declared in this index: it has no body to
    ask about `{ "size_t" }`." → the empty answer is about the index: no
    instance of that statement has a body to ask (said of
    `func("printf") symbol` too). Nothing in the braces can change it;
    list what its declaration names, if anything, with `{ }` instead
    (`func("malloc") { }` lists `size_t` on ucx).
  - "the `linux` index states no bodies, so `type("file")` could not be
    asked about `{ has field("f_op") }`: index the project again with a
    current indexer." → the index is older than the rule: its instances
    without a body may be definitions. The answer stands as far as it
    goes; a current index answers it whole.
- **Caution: a name the index merges is one symbol with thousands of
  instances** (the kernel's `init_module`, `cleanup_module`: one per
  driver). `symbol` on it asks for all of them, and the answer may be cut:
  `file("/linux/drivers/char/ipmi/bt-bmc.c") { has func symbol { } }` says
  "all 27 symbols in `has func symbol` are here, but not every instance of
  them was read: …"; without the word it is the file's own functions, whole.

## Required and optional statements — which children filter, `some`, `no`
- **A child is required when it starts from something
  definite**: a name, a glob, or a source (`#x`, `search(…)`, `loc(…)`).
  The parent is kept only if it relates to a row of it. Several required
  children must all hold.
- **Any other child is optional**: only a type, a project, a package, a
  relationship word, a `not` of a name, or nothing. It shows what the
  parent relates to and never removes it: `"main" { data }` is main, with
  the data it relates to if any. `{ not "printf" }` lists what the parent
  relates to that is not named printf. An `or` starts from something only
  when every part does: `"p" { "x" or macro }` is optional. An optional
  statement that finds nothing says so in `warnings`, under any parent:
  "`data` found nothing that relates to `"main"`" (a bare `"leaf" { }` says
  it of `{ }`; above its core, `func { "main" }`, of what it was read from).
  It is a fact about a complete answer: nothing of that kind relates there.
  It is not said where something else is why: a limit cut the read ("none
  found in … there may be some"), a `hide` hid the rows, the only matches
  were folded ("leaves out N folded …"), or a relationship word passed rows
  over; nor below a level that is itself empty.
- **A statement between two that start is required too**: in
  `dir("/linux/mm") { has func { calls "kfree" } }` the functions are kept
  only if they call kfree, and the directory only if it has such a function.
- **`some`** in front of a child makes it required whatever it names:
  `"main" { some writes data }` is main only if it writes some data (and
  that data is drawn). `some` tests the line its own statement names. It is
  read from the parent's rows: `"vfs_read" { some func }` does not read
  every function. `some` beside a name changes nothing. `some` on a
  top-level statement is an error (it has no parent). A `some` that fails
  says why in `warnings`: "`some data` found nothing that relates to
  `"vfs_read"`, so `"vfs_read"` is left out".
- **`no`** in front of a child keeps the parent only when it has NO such
  child: `func(g"vfs_*") { no "kfree" }` is the vfs_ functions that refer to
  no kfree. It is read from the parent's rows (kfree's callers are never
  listed) and nothing of the `no` statement is shown. What the word in front
  of a statement in braces does to its parent:

  | in front | the parent is kept when | shown |
  |---|---|---|
  | `some`, or the statement names a start | it has a body, and the statement finds something it relates to | what was found |
  | nothing, and it names no start (a listing) | always | what it relates to |
  | `no` | it has a body, and the statement finds nothing it relates to | nothing of the `no` statement |
  | `forced` | always | a line drawn to every row of the statement |

  "Has a body": a prototype, an `extern` or a function only declared is
  never kept through `no` (`func("printf") { no "x" }` is empty); write
  `symbol` on the parent to ask a symbol as a whole.
- **Braces act on the statement they follow.** `no "b" { "c" }` is "no b
  that relates to c"; `"a" { no "b" { no "c" } }` is "every b of a relates to
  c". A `no` statement that keeps its parent has no rows, so in its braces
  only what takes part in the test is allowed; the rest is refused, with
  what to write: a listing (`no func { data }`: write `some data`), a label
  (`no @k "x"`: label a statement outside `no`) and `forced` (`no "b" {
  forced "c" }`: write `forced "c"` or `{ forced "c" }` beside the `no`
  statement). `"a" { no "b" ; forced "c" }` draws c from each kept a;
  `"a" { no "b" ; { forced "c" } }` from what each kept a relates to.
- **Unknown inside `no` is never a yes.** What the braces under `no` reach
  is unknown when it has no body anywhere in the index (a function declared
  and defined nowhere): it counts as found, so the parent is NOT kept.
  `"main" { no func { "malloc" } }` leaves out a main that calls a function
  the index only declares; a callee with a prototype and a definition is
  judged by its definition. A reference that states no role
  counts as a line under `no calls`. A `no` statement without braces (`no
  "b"`) asks nothing of its rows: a b only declared is a b. Where a read
  stops at its limit, the parents it could not decide are left out and the
  answer says "at least N".
- **`no calls "x"` means no direct line.** A call through a macro or a
  helper is a longer path, and a longer path is written one statement per
  hop: `"a" { no calls func { calls "x" } }` is "a calls no function that
  calls x".
- **What `no` did not test is said** (in `warnings`, at the `no`
  statement's words, of the parent's answer):
  - "`"kfreee"` matched no symbols, so `no "kfreee"` kept every
    `func(g"vfs_*")`" → a name under `no` (or in its braces) found
    nothing, so nothing was tested: check the spelling (the spellings that
    find something are offered, as for any name).
  - "3 symbols in `func(g"ucp_tag_send*")` are left out: each relates to a
    `func` that is only declared in this index, so `{ "malloc" }` could not
    be asked of it." → what they relate to has no body anywhere, so whether
    it calls malloc is unknown, and unknown is never a yes.
  - "2 symbols in `func(g"vfs_*")` are left out: each refers to `"kfree"`
    without stating a role, so `no calls` could not be decided for it. `no
    refs "kfree"` asks for no reference at all." → the index does not say
    whether those references are calls; run the form it names to leave out
    every parent that refers to it at all.
  - "4 symbols in `func(g"vfs_*")` are kept although they relate to what
    `hide("printk")` (line 1) hides: `no calls func` did not test it. Write
    `unhide` on it (`no calls func unhide`) to test everything." → said only
    when hiding changed which parents are kept.
  - "4 symbols in `func(g"__x64_sys_*")` are kept although they relate to
    folded (macro-generated) symbols: `no calls func` did not test them. Add
    `unnest` to test them (`unnest no calls func`), or name one." → a `no`
    statement that names nothing leaves folded symbols out, as a listing
    does; said only when that changed which parents are kept. A `no`
    statement that names something tests folded symbols too.
  - "every `func("kvfree")` relates to `"kfree"`, so `no "kfree"` keeps
    none" → the empty answer is the test's: every parent asked has the line.
    Beside another line of the parent (`func("kvfree") { "vfree"; no
    "kfree" }`): "every `func("kvfree")` that passes its other tests relates
    to `"kfree"`, so `no "kfree"` keeps none" → rows passed the other lines,
    and `no` left out each of them. Where none passed them, the note of
    those lines is said instead.
  - "3 symbols in `dir` are kept although they hold files the index did not
    read: `no "kfree"` did not test those files." → a file no compilation
    opened has no lines to test.
  - A parent only declared gets the sentences above for `{ }`, quoting the
    braces (`{ no "kfree" }`); a cut read says "at least N". A call through
    a macro or a slot under `no` gets no notice: it is not a direct line.
- **`no "b"` is not `some … and not "b"`.** `"a" { no "b" }` keeps an a that
  relates to no b at all. `"a" { some func and not "b" }` keeps an a that
  relates to some function other than b, whether or not it also relates to
  b.
- `no` names no start: `func { no "kfree" }` starts from nothing and is
  refused, offering `all where func { no "kfree" }` (every function that
  refers to no kfree, read within its budget: "at least N"). `no` on a
  top-level statement, on a `context` line, beside `some` or beside
  `forced` is an error.
- **A top-level statement, with its children, must start from something
  definite somewhere.** `func { package("k8s.io/klog") }` names nothing and
  is an error that offers both forms that start from every match:
  `all where func { some package("k8s.io/klog") }` (functions that relate to
  klog) and `all where func { package("k8s.io/klog") }` (every function, with
  what it relates to in klog). Braces alone (`{ }`) are refused the same way.
- `select` is not a word: `all where` at the top level, `some` in braces.

## Relationship words — how a statement is reached from its parent
- **A word says how the statement it is written on is reached from its
  parent**, wherever it stands among that statement's terms (`func { calls
  "x" }` = `func { "x" calls }`): downward (`"x" { has }`: what x contains)
  or upward (`{ has "x" }`: what contains x). Each child has its own word
  (`"a" { calls "b"; has "c" }`); a child with none is reached by any of the
  four. A statement says it once.
- **A word on a top-level statement is refused**: it has no parent. The
  error offers both directions: `calls "kfree"` → `{ calls "kfree" }` (who
  calls kfree) or `"kfree" { calls }` (what kfree calls).
- The four relationships: `type("file_operations") { has field }`;
  `"vfs_read" { refs }`; `macro("DEFINE_MUTEX") { declares data }` (what its
  invocations declared) against `macro("DEFINE_MUTEX") { refs }` (what its
  body names); `field("file_operations.read") { holds func }` (the functions
  stored in the slot).
- **Role words narrow `refs`** to the references that state what the text
  does to the target: `calls` (it is the callee of a call), `writes` (it is
  assigned or initialised), `takes` = `reads` (a function's address is taken;
  data or a field is read). `func { calls field("platform_driver.probe") }`
  is who calls through the slot, `func { writes … }` who assigns it.
- **TODAY NO PUBLISHED INDEX STATES ROLES OR HAS `declares` / `holds` ROWS.**
  On every current project `calls`, `writes`, `takes`, `reads`, `declares`
  and `holds` find nothing, and `warnings` says why (texts below). **That is
  not "nothing calls x".** Today ask with a bare `{ }`, `refs` or `has`:
  they list every reference whatever it does, and today's indices record
  what a macro declared and what a slot holds as ordinary references, so
  `macro("DEFINE_MUTEX") { data }` and `field("file_operations.read") { func }`
  answer now. Read the code (`projection="body"`) for which reference is a
  call. `askl_projects` does not report what an index states; the warning does.
- **An unstated role is unknown, never "no".** Where an index does state
  roles, a name in a `#define` body or a macro argument may still state none:
  no role word matches it, and the answer counts what it passed over.
- **`calls` is literal.** `vfs_read` calls the slot `file_operations.read`,
  not the functions stored in it. The hop is written:
  `"vfs_read" { calls field { holds func } }`. With bare scopes, today:
  `"vfs_read" { field { func } }`. `"vfs_read" { func { func } }` skips the
  slot (a field is not a function) and so drops every function behind it.
- **Join words with `or`** (and parentheses): `"x" { has or refs }`,
  `"vfs_read" { calls or holds func }`; a pair matches if any of its edges
  does. All four joined are the bare scope. Refused, each with what to write
  in the error: a conjunction no pair can make true (`calls and
  not refs`: "can never match: a call is a reference. Keep one of them";
  `calls and not calls`); `not (not calls)` (a double negation), a word joined to a test with `or` (`"x" { func or calls "y" }`, "keep a child
  that is a function or that is reached by a call": not supported yet; the
  error offers `calls func "y"` for a child that is both and two statements,
  `func "y"; calls "y"`, for either), two words side by side in one
  statement (`has refs` → `has and refs` or `has or refs`: one relationship
  expression per statement).
- **`and` / `not` between relationship words test the PAIR, not one line**:
  one instance of the parent (with a body; under `symbol`, the symbol; a
  container, itself) and one target symbol, over all the lines between
  them. `"vfs_read" { calls and writes }` is what `vfs_read` both calls and
  assigns (possibly by two different lines); `"vfs_read" { refs and not
  calls }` is what it refers to and never calls; `func { calls and writes
  field("platform_driver.probe") }`, the functions that call and assign that
  slot; `func(g"vfs_*") { no refs and not calls func }`, the `vfs_*`
  functions that call every function they mention. Works on a listing,
  under `some` and `no`, on a `context` line, with a name, a type word, a
  label use or a set expression as the child.
  - `has` beside a reference word is true of a pair when the parent holds
    an instance of the target symbol: `file("/linux/fs/read_write.c") { has
    and not refs func }` is the functions the file holds and nothing in it
    refers to; `"vfs_read" { calls and has }` what it both holds and calls.
    A true pair with `has` in its conjunction shows the instances the
    parent holds (a prototype in the header, not the definition
    elsewhere); with reference words only, every row of the symbol.
  - A bare `not calls` is literal: what the parent relates to at all, by
    any of the four relationships, and never calls (`file(…) { not calls
    func }`: the functions the file holds or names and calls nowhere in
    it). It is not `no calls` (the parent calls nothing) and not `writes or
    takes` (some line that is not a call).
  - `has and not refs func` on a C file leaves out every exported function:
    `EXPORT_SYMBOL(f)` is a reference to `f` from its own file. For the
    file's API write `has and not calls func`.
  - Over ONE parent the set steps say the same: `F { has and not refs func
    }` is `quiet F { @r refs func }; F { has (all minus #r) where func }`,
    and `F { not calls func }` is `quiet F { @c calls func }; F { (all minus
    #c) where func }` where every line states its role. They differ where a
    line states no role (`minus` asks nothing and lists it; the pair test
    shows what is known and counts the rest), and under several parents (a
    label forgets which parent a row came from: `dir(…) { has file { has
    and not refs func } }` asks each file its own question).
  - `nested` chooses which rows of a true pair are shown (one level down),
    never what the pair is: `has` and the references count at any depth.
  - Where the child names ONE symbol it equals the sibling lines:
    `refs and not calls "x"` is `{ refs "x" ; no calls "x" }`. It differs
    where the child is several symbols (a glob, a type word, a name met
    twice: the pair asks "of one target", the lines "some target … and no
    target"), in a listing under several parents, and in what a role that
    is not stated does.
  - A reference that states no role leaves a role word UNKNOWN on its pair
    (types, constants and macro uses state none on a C index). A pair is
    shown or kept only where the expression is known true; under `no` an
    unknown pair counts as present (the parent is left out). Each is said:
    - "`refs and not calls` passed over 15 symbols that `"vfs_read"` names
      without stating a role: `size_t`, `EBADF`, `loff_t` and 12 more.
      Whether they are what `refs and not calls` asks for is not known;
      `refs` in its place lists them, and a type word (`refs and not calls
      func`) asks only what states a role" (a listing; the last clause only
      when the statement wrote nothing beside its words and some symbol
      passed over is a type or a macro) → add the type word, or list with
      `refs`.
    - "2 symbols in `func` are left out: each refers to `"kfree"` without
      stating a role, so `refs and not calls` could not be decided for it.
      `refs "kfree"` in its place lists them." (a required child); under
      `no`, "… so `no refs and not calls` could not be decided for it. `no
      refs "kfree"` asks for no reference at all."
    - "the `linux` index states no roles; `calls and writes` cannot match
      there. `refs` in place of `calls and writes` lists its references" (an
      expression without `not` that needs a stated role).
  - "nothing `"vfs_read"` relates to is both `calls` and `has`, so `calls
    and has` keeps none: `calls or has` lists either": an empty `and` of
    words whose `or` was checked to find something.
  - "nothing `mod("amdgpu")` relates to is `has and not refs`, so `has and
    not refs` keeps none: `"amdgpu_device_init"` alone lists what it relates
    to": an empty answer whose pairs were all decided false (here: amdgpu
    holds it and refers to it).
  - Either of these two is the whole reason: the note "… matched symbols,
    but none of them relate to …" is not said beside it. Where neither is
    said (no line between the two at all, or a pair left undecided), that
    note stands.
  - A pair is read from its parent: every line of it starts there, so a
    target with many references (`"kfree"`) costs only the parent's own
    references and what it holds. A parent found from the child is found by
    a positive word of the expression (`takes` in `takes and not calls
    "kfree"`; `has`, the holders of the child, in `has and not refs`; for a
    bare `not calls`, every line of both tables), and each one found is
    decided on all its lines of both tables. Where both ends are known (a
    name or a glob below a module), the pair's lines are read by the child's
    symbols: `mod("amdgpu") { has and not refs "amdgpu_device_init" }` is
    decided whatever else the module relates to. Where that search stops at its budget
    (`refs and not calls "kfree"`: `refs` is every reference to it) the
    parents found are decided and the answer says "at least".
- **A word belongs to its own statement, and no other** (as a type word
  does): in `file { has "foo" { "bar" } }` the file contains `foo`, and
  `bar` is reached from `foo` by any relationship. A `context` line in
  braces holds a word for every statement of them, at any depth; a
  statement's own word replaces it for that statement only:
  `"a" { refs "b" { context refs; "c" } }` = `"a" { refs "b" { refs "c" } }`;
  `"main" { context calls; { } }` is two levels of calls;
  `dir("/proj/d") { context has; file { func("init_module") } }`
  is the files that contain `init_module`, not the ones that mention it. It
  gives the word to statements that exist; it adds no hop.
- **What `warnings` says about a word, and what to do:**
  - "the `linux` index states no roles; `calls` cannot match there. `{ refs
    … }` lists its references" → the empty answer says nothing about the
    code. Re-run with `refs` or a bare scope.
  - "the `linux` index has no `declares` rows: nothing in it records what a
    macro declares" (likewise `holds`, "what a slot holds") → use a bare scope.
  - "`holds` related nothing: only a slot holds (a field, or an interface
    method), and `"vfs_read"` selects none" (likewise "only a macro
    declares") → the word was asked of the wrong kind of source.
  - "`calls` passed over 2 symbols that `"caller"` names without stating a
    role: `maybe`, `plain`. Whether it calls
    them is not known; `{ refs … }` lists them" → they may be calls; look at
    them with `refs`.
  - "nothing calls `"my_read"` directly; `slot` holds it (`⇢`): `{ calls
    field { holds "my_read" } }` goes through the slot" → run that query.
  - "`refs` lists only ordinary references (`→`); `field("slot")` holds 1
    symbol that `"my_read"` matches (`⇢`): `my_read`. `{ holds … }` or
    `{ … }` lists it" → use the word it names, or a bare scope.
  - "`func` passed over 1 slot that `"via"` calls through: `slot`; follow it:
    `"via" { calls field { holds func } }`" → run that query: the statement
    left out a slot and the functions behind it. Where the slot holds more
    than one read takes, it says "at least", "what it holds was not checked
    against the statements below", and "To follow it": the slot was passed
    over, but whether following it adds rows is not known; run the query to
    see.

  The last four need an index that states roles or has those rows; they are
  quoted from the engine's tests, with its names.

## Drawing a line yourself — `forced`
- `"a" { forced "b" }` draws a line from `a` to every symbol `b` names,
  whether or not the index has one: for a call the index cannot see (a
  function pointer, a callback registered at run time). `forced` is a word
  of the statement it is written on and may stand anywhere among its terms;
  what follows is an ordinary statement (`forced project("p") func "b"`,
  `forced "b" or "c"`, `forced #label`), with braces of its own if wanted.
- **A drawn line requires nothing.** The forced statement is selected by
  itself: `a` keeps its rows whatever `b` matches, and `b` is shown even
  where `a` matched nothing. It narrows nothing and bridges nothing; a
  parent with only a forced child still needs its own name.
- **A drawn line states what its `forced` says**, and nothing otherwise:
  `forced(calls) "b"` draws a call. Words: `calls`, `writes`, `takes` =
  `reads`, `holds`, `declares` (`refs` is plain `forced`), joined with `and`:
  `forced(calls and writes) "b"`. No relationship applies to a drawn line:
  a word beside `forced` is refused, offering the one spelling (`"a" { calls
  forced "b" }` → "write `forced(calls) "b"`"; `has forced "b"`:
  containment cannot be drawn), and a `context` relationship of the block
  does not reach a forced statement (`"a" { context calls; forced "b" }`
  draws its line). Its block's project, type, package and hiding do hold
  for what it selects.
- Refused: `forced` at the top level (a line needs a parent to start from),
  a relationship word beside it, `or` / `not` / `has` inside `forced( … )`,
  `forced` inside an expression, `forced` twice in one statement.

## Tests — constrain, add nothing
- A **bare** type word is a test: `func`, `type`, `data`, `macro`, `field`,
  `mod`, `file`, `dir`. **It holds for the statement it is written
  in, and no other.** `func { "x" }` is the functions that use `x`, whatever
  `x` is (data, a macro, a type); `"x" { func { } }` leaves the innermost
  scope open to every type. To hold a type for every statement of a block,
  write it on a `context` line in the braces: `data { context data; { "x" } }`
  (several kinds on one line: `context has data`).
- **`any("x")`** is the name at every type: `any("ioctl")` finds the
  function, the macro and the struct (the same as `"ioctl"`). `any` always
  takes its argument; `any(type)` drops for its statement a type a `context`
  line holds.
- **A name starts, a type word narrows:** `func("x")` names something, so its
  statement starts from it; bare `func` names nothing and only narrows its
  statement (in braces it is optional: see Required and optional
  statements). This is the most common point of confusion.
- `project("name")` restrict to one project (list names with the `askl_projects`
  tool). `package("path")` keep only symbols under a package path.
  `hide(E)` leaves out what `E` selects (`hide("x")`: what the name `"x"`
  selects, its leaf). **Every word acts on the statement it is written on,
  and no other**: `project("linux") "main" { }` restricts `main`, not what
  it relates to.
- `context <words>`, a line of its own, holds its words for every statement
  of its block, at every depth: at the top level the whole query, in braces
  every statement of the braces and not the statement that owns them.
  `context func hide(package("test")); "vfs_read" { }` keeps functions and
  leaves the `test` package out of every scope; `"main" { context calls;
  { } }` is two levels of calls; `"main" hide(package("fmt")) { context
  hide(package("fmt")) }` leaves `fmt` out of `main` and of everything
  below it. On a `context` line `hide(E)` hides for the block, on a
  statement for that statement only; hidings add up along the nesting. One
  setting of each kind in force: a nearer `context` line, or a statement's
  own word, replaces a farther one of its kind; two `context` lines in one
  block that both set a project (or a type, a relationship, …) are refused,
  wherever they stand; `project("a") or project("b")` is one setting.
  `any(type)`, `any(project)`, `any(package)`, `any(relationship)` cancel
  the setting of their kind: `"x" { context func; { context any(type) } }`
  gives the grandchildren every type again.
  Braces that hold only `context` lines are empty braces. A `context` line
  selects nothing: no names, sources or labels in it, no braces, and no
  `not E` (write `hide(E)`).
- **Hiding comes before selecting.** What is hidden is not found, not even
  by its name: under `context hide(package("fmt"))`, `"Sprintf"` is the
  Sprintf of every other package, and finding nothing that way is an empty
  answer, not an error. `unhide(B)` shows again what `B` selects of what is
  hidden before it (by set: `context hide(package("k8s.io")); "main" {
  context unhide(package("k8s.io/klog")) }`); a bare `unhide` shows
  everything again. On a statement it acts on that statement only
  (`"Sprintf" unhide` finds the hidden Sprintf); on a `context` line for
  the block. **The words apply in order, and the last word that covers a
  symbol decides**: farther-out blocks first, then the hiding words of the
  block's `context` lines as written (lines in order, words left to right),
  then the statement's own words. So `context hide(package("os"))
  unhide(package("os"))` shows `os`; `context unhide(package("os"))
  hide(package("os"))` hides it; `context hide(package("k8s.io"))
  unhide(package("k8s.io/klog"))` hides k8s.io except klog; `context unhide
  hide(X)` shows again what was hidden outside, then hides X; `context
  hide(X) unhide` shows everything. A `context` line holds for every
  statement of its block wherever it stands among them. `unhide` never
  selects and is never refused, at the top level either. Hiding is local: a
  symbol another statement selects is in the answer with its lines.
- **What `warnings` says about hiding** (notices, never refusals):
  - "`"d"` is empty because `hide(package("test"))` (line 1) hides what it
    would find: `test.d`. Write `unhide` on it (`"d" unhide`) to find it
    here" (in braces, also "or `context unhide(…)` in the braces of `…` for
    every statement there"). Said only when the statement, run without the
    hiding, would have found those rows.
  - "`unhide("b")` (line 1) shows nothing again: no `hide` comes before
    it" (or "`unhide` (line 1) before it already shows everything", or
    "what it selects is never what `hide(…)` (line 1) hides"): an `unhide`
    reaches only what is hidden before it in that order.
  - "`hide(package("fmt"))` on `"main"` hides nothing `"main"` would find: a
    word on a statement covers that statement alone. To hide it in its
    braces, take it off `"main"` and write `context hide(package("fmt"))` on
    a line of them".
  - "`setupProbes` is also listed by `{ { } }` (line 3), which does not hide
    `package("net/http")` as `"setupProbes"` does in its braces: write `not
    "setupProbes"` there": sibling statements are independent.
- **Scoping to a project is cheaper as an argument than as a word:** pass
  `projects: ["linux"]` to `askl_run` and the other projects stop existing for
  that call, instead of being filtered out of the results afterwards. Use
  `project("name")` inside the query when a single query must span projects and
  name one of them.

## Boolean operators — or / and / not / ( )
- Precedence `not` > `and` > `or`; parentheses group. Operators bind tighter
  than whitespace: `func or method "foo"` is the type group and, beside it,
  the name `"foo"`.
- `"open" or "close"` is ONE branch: one no-match warning for the group
  (two names side by side are an error: one name expression per statement).
- `or` and `and` join any kinds: `project("a") or project("b")`, `func or
  method`, `"main" or func`, `project("a") or package("b")`. Different kinds
  side by side mean `and`, so `project("a") and func` = `project("a") func`.
  An `or` starts from something only when every part does: `"main" or func`
  is every function and main, and alone at the top it selects nothing, as
  `func` alone does.
- `not` excludes by negating the SAME test the term without it makes:
  `not "test"` excludes symbols whose **leaf** is `test` (so `not "foo"`
  keeps `foo.bar`). `func and not g"test_*"` = functions except test_*.
  Beside a name, `not` joins with `and`: `"main" and not "len"`. `not E`
  tests the one statement it is written on; `hide(…)` and `unhide(…)`
  stand beside anything.
- A `context` line holds a group as one setting: `context project("a") or
  project("b")`, `context func or method`. It is **replaced wholesale** by a
  statement's own term of the same kind.
- **One line per expression, unless a `(` is open**: an operator at the END
  of a line continues onto the next (`"a" or` ⏎ `"b"`), but a line STARTING
  with `or`/`and` is a new statement and errors. Newlines are free inside
  `( )`.
- Not allowed inside expressions: the sources (`search`, `loc`, `layer`,
  `#x`, `all`: they join with `union`, `search("a") union search("b")`, see
  Sources), a label `@x`, and `some`, `no`, `forced`, `symbol` and `limits` (words
  of the statement: write them beside the expression).
- Relationship words are an expression of their own, joined with `or` only
  (`{ has or refs "x" }` = either), never mixed with a test in one
  expression: see Relationship words.

## Paths
- `file()`/`dir()` arguments starting with `/` are **exact** and paths are
  **project-prefixed** (the prefix is the project's root — see `askl_projects`):
  `file("/linux/fs/read_write.c")`, not `"fs/read_write.c"`.
- A **partial** path (has `/` but no leading `/`, e.g. `file("fs/read_write.c")`)
  is a leaf-anchored pattern and can match **several** files (here also
  `.../ecryptfs/read_write.c`). Use the exact `/project/…` path to pin one.
- A simple name (no `/` `:`) is a leaf match: `file("read_write.c")`.
- `dir("kueue", match="contains")` matches "kueue" anywhere in the path.

## Rules
- Every top-level statement must start from something definite (a name, a
  glob, a source) at some nesting level; see Required and optional statements.
- A scope only yields results if the relationship actually exists in the code.

## Reading an edge
- A pair is drawn once, with EVERY relationship it has, one mark each:
  `▸` contains; `→` refers to (a token of the source names the target); `↦`
  declares (the source's invocation declared the target: `DEFINE_MUTEX ↦
  lock`); `⇢` holds (a slot and a function stored in it, an interface method
  and an implementation).  `▸,→ bt_inb` under a file: the file contains
  `bt_inb` and something in it refers to `bt_inb`.  The report does not pick
  one; its legend names the marks it used.
- Words after the type say what the text does to the target, where the index
  states it: `→ handler  (func, takes)`.  `calls`: it is the callee of a
  call.  `writes`: it is assigned or initialised.  `takes`: a function's
  address is passed, stored or returned.  `reads`: the value of data or of a
  field is used.  JSON carries the same words as `kinds` on an edge.  They
  are the role words of a query: `{ calls "x" }` asks for the edges drawn
  `calls`.
- **No word means nothing is stated**, not "not called": an index that states
  no roles (every published one today) and a name in a `#define` body say
  nothing about what they do.

## Recipes — the short list (more in the `askl://cookbook` resource)
- Find a symbol by fuzzy name:   `g"*color*"`  (prefer over `search()` for names)
- Who calls X:                   `func { "vfs_read" }`
- What X calls:                  `"vfs_read" { func }`
- Functions in a file:           `file("/proj/fs/read_write.c") { func }`
- Only what X contains:           `file("/proj/fs/read_write.c") { has func }`
- Implementations of an ops field: `"reg_mr" { func }`  — a struct field's
  children are the functions assigned to it in initializers, so this one query
  lists every `.reg_mr = xxx_reg_mr` implementation; don't grep for `.field =`.
- A call through an ops table:   `"vfs_read" { field { func } }`  (name the
  field or a function to narrow; `{ func { func } }` skips the slot)
- A call the index cannot see:   `"dispatch" { forced(calls) "my_handler" }`
- Everything inside X, generated symbols too: `mod("amdgpu") { unnest func }`
- Full-text (non-symbol text):   `search("EXPORT_SYMBOL", whole_word=true) where project("linux")`

To read a listed symbol's **body**, re-run the query with `projection="body"`
on `askl_run` — exact definition, no line-range guessing.  Use `askl_read`
(file + line range) only for non-symbol regions.
