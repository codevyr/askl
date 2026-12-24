# Askl limitations

- **Read-only.** Askl explores an existing index; it never modifies code.
- **Indexed languages.** Coverage is limited to what has been indexed (currently
  includes C; other languages depend on the available indexers). `askl_projects`
  shows what is present.
- **Symbol focus.** The graph is about functions/methods, types, data, macros,
  fields, files, directories, and modules. It is not a line-level diff or a
  runtime trace.
- **Static edges.** Call/reference edges come from static analysis. Indirect
  calls (function pointers, virtual dispatch) may be missing; `field`/`method`
  help model dispatch, but coverage is not guaranteed. A line the index lacks
  can be drawn by the query: `"a" { forced(calls) "b" }`.
- **No published index states roles or has `declares` / `holds` rows yet.**
  `calls`, `writes`, `takes` / `reads`, `declares` and `holds` find nothing
  on today's projects and say so in `warnings` ("the `linux` index states no
  roles; `calls` cannot match there. `{ refs … }` lists its references").
  That is not "nothing calls x": ask with a bare `{ }`, `refs` or `has`, and
  read the code for what a reference does.  Today's indices record what a
  macro declared and what a slot holds as ordinary references, so the bare
  scope and `refs` list them.
- **A word on an edge is what the text does, not what runs.** `calls` is a
  literal fact.  It does not follow a slot to what the slot holds:
  `vfs_read` calls `file_operations.read`, and the functions are one hop
  further (`⇢`): `"vfs_read" { field { func } }`.  An optional statement that leaves
  such a slot out (`"vfs_read" { func }`) says so in `warnings` and gives the
  query that follows it (`"vfs_read" { calls field { holds func } }`) only on
  an index that states roles and what slots hold; today it says nothing, so
  ask for the fields yourself.  `fn = s->cb; fn()` is a call through no
  callee the index can name, and `*p = x` a write to no field it can name.
  Invoking a function-like macro is not a call.  An edge without a word
  states nothing.
- **An unstated role is unknown, never "no".** Even where an index states
  roles, a name in a `#define` body or a macro argument states none; no role
  word matches it, and the answer counts what it passed over.
- **`and` / `not` between relationship words run between reference words
  only.** `calls and writes`, `refs and not calls` test the pair (one parent
  instance and one target symbol, over all its lines). `has` beside a
  reference word in one conjunction (`has and not refs`, `calls and has`)
  and a bare `not calls` are refused when the query runs ("not supported
  yet: the engine cannot run it").
- **A role a reference does not state leaves its pair unknown.** On a C
  index, references to types, constants and macros state no role, so an
  unnarrowed `refs and not calls` listing is mostly undecided: the answer
  counts and names them; a type word (`refs and not calls func`) asks what
  can be decided.
- **One name is one symbol (C).** Every driver's `DEVICE_NAME` and every
  module's `init_module` is the same node. The report shows such a symbol at
  the definition nearest to whoever led to it and marks the choice:
  `(1 of 47 definitions)`. That is exact when a definition is in the file
  that refers to it and a guess otherwise, and a path through such a node
  (`a -> DEVICE_NAME -> b`) may join two unrelated files.
  What REFERS is one instance, though: `"main" { "print_version" }` keeps the
  `main` that makes the call, not every program's `main`, and a header
  declaration is not a caller. A required child asks only an instance that
  has a body (a definition, a file that was read): a prototype, an `extern`
  or a comment is never kept through it, even where its signature names the
  child; write `symbol` on the parent to ask the symbol as a whole: when
  it has a body anywhere, the lines of all its instances count, a
  declaration's too.
  The answer says so where it matters: "N symbols in `…` are only
  declared here" where a definition exists elsewhere, "`…` is only declared
  in this index" where none does, and "the `…` index states no bodies"
  where the index was made before indexers recorded them (index it again).
- **`no` keeps a parent only on what is known.** Under `no`, what the
  braces reach that has no body anywhere in the index (a function declared
  and defined nowhere) counts as found, a reference that states no role
  counts as a line under `no calls`, and a parent whose test ran past the read's limit is left out (the answer
  says "at least N"): `no` never keeps a parent on what was not read.
  `no calls "x"` is literal: no direct line; a call through a macro in
  between is two lines, written as two statements.
  The answer says what `no` did not test: a parent left out for what could
  not be asked ("each relates to a `func` that is only declared in this
  index") or for an unstated role ("`no refs …` asks for no reference at
  all"), and a parent kept although it relates to what is hidden ("write
  `unhide` on it"), to folded symbols ("add `unnest`") or holds a file the
  index did not read.
- **`search()` is literal.** No regex — the query matches an exact byte sequence.
- **A `search()` match has one place.** Text inside a macro invocation that
  generated several declarations is reported under one of them. Scope by the
  function or file that contains the invocation, not by a generated symbol.
- **`search`/`loc`/layer literals and labels are sources:** they cannot
  appear inside `or`/`and`/`not`; join them with `union`
  (`search("a") union search("b")`) and filter them with `where`
  (`search("a") where project("linux")`); `minus` and `intersect` compare
  them by symbol (`#a minus instances(#b)` by instance; see Sources).
- **Set steps compare symbols, not names**: the same function in two
  projects is two symbols, so `intersect` across projects keeps none.
- **A cut right side of `minus` is tested per row, within a budget**: each
  row of the left side in hand is asked of the right side's own statement;
  a row that test cannot decide within its budget, a left side cut past the
  probe cap (its rows not in hand), and a right side with no such test (a
  cut `search` or `layer { }`, a label held by a statement read with
  `nested`) leave rows undecided, not kept, and the answer says it is
  incomplete. Narrow the left side, or the right side until it is whole.
- **Not run yet**: a set step that compares two `search` / `loc` / `layer
  { }` sources of one statement (label one of them first), or the symbols
  of `all` in braces.
- **Result caps.** Results are capped per statement (default 100 distinct
  symbols). The `limit` argument raises the default for the whole request;
  `limits(symbols=N, listing=M)` written on a statement raises it for that
  statement (on a `context` line, for every statement of its block),
  `listing` bounding the instances and out-edges a node lists. When a result is truncated the report says so — narrow the query
  rather than raising the cap blindly.
