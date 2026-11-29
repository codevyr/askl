#!/usr/bin/env python3
"""Split `index/src/db_diesel/index_impl.rs` into `index/src/db_diesel/read/`.

THE LAYOUT HAS MOVED ON SINCE R1.  The table PLACE below is the layout of
the split itself (commit `f1e6997`).  Later units moved items it lists out of
`read/`: the family builders, the scope semi-joins, the role and walk bodies
and the asks' reads now live in `db_diesel/sql/{references_to,references_in,
containment}.rs`, and `under_test` in `db_diesel/reference_test.rs`.  The
script still reproduces the split from the `index_impl.rs` it was made from;
it does not describe the tree as it is now.

Moves only: every item of `index_impl.rs` lands, byte for byte (its doc
comments and attributes with it), in the module the table PLACE below names.
What the script writes besides the moved items is glue:

  * `read.rs`, the hub, at the depth `index_impl.rs` had: a module doc,
    every `use` of `index_impl.rs` (in their order), `use super::{..}` for
    the sibling modules the moved code names as `super::x`, the `mod` lines,
    and per module `pub use <module>::*;` (or `use`, when it has nothing
    public), so `read` exposes exactly what `index_impl` did.  The items the
    table puts in the hub follow (HUB), and so does every item the table
    does not know, and every item that includes a file by a relative path.
  * `read/<module>.rs`: a module doc and `use super::*;`, then the module's
    items in their original order.  The hub's private items are visible
    there, so what several modules share sits in the hub and needs no
    visibility.  `impl Index` blocks and `mod tests` are split by member:
    a module gets one `impl Index { .. }` per original block it takes
    members from, holding them in their order.
  * the visibility of an item reached across a module boundary (table
    VISIBILITY; empty for the base), and nothing else of an item's text.
  * the path `index_impl` renamed to `read` in `db_diesel.rs` and the
    sibling files of `db_diesel/` (code tokens only, never in a string or a
    comment), the renamed `mod` / `use` line moved to its sorted place so
    rustfmt has nothing to do.

The scanner is hand-written (strings, raw strings, byte strings, chars,
lifetimes, nested block comments); no regex decides structure.  If the input
does not parse cleanly into items the script refuses and writes nothing.

Usage (from the repository root):

    python3 index/tools/split_index_impl.py split index/src/db_diesel/index_impl.rs
        Writes index/src/db_diesel/read.rs and read/*.rs, renames the path in
        the siblings and deletes index/src/db_diesel/index_impl.rs.  With
        `--out DIR` the files go under DIR and the input stays (a dry run;
        siblings are renamed only if DIR has them).

    python3 index/tools/split_index_impl.py verify BASE.rs [--out DIR]
        BASE is the file before the split (`git show <base>:index/src/
        db_diesel/index_impl.rs > base.rs`).  Checks (1) that the files on
        disk are byte for byte what `split` makes of BASE, and (2), parsing
        both sides on their own, that the multiset of item texts is the same
        up to an item's visibility; lists every visibility change and every
        piece of glue.  Exit status 0 only if both hold.

    python3 index/tools/split_index_impl.py list FILE
        Prints the items of FILE: lines, size, module.

Rebasing an open branch over the split
--------------------------------------
The script rebuilds all of `read/` from ONE `index_impl.rs`, so that file
must already hold everything the base had just before the split.  Let S be
the split commit and S^ its parent.

 1. `git rebase S^` -- the ordinary rebase, conflicts resolved in
    `index_impl.rs` where they are readable.
 2. `git rebase S`.  Git stops with "CONFLICT (modify/delete):
    index/src/db_diesel/index_impl.rs deleted in S and modified in ..."; the
    branch's whole file is left in the working tree.
 3. `python3 index/tools/split_index_impl.py split
    index/src/db_diesel/index_impl.rs`: rewrites read.rs and read/*.rs from
    the branch's file and deletes it.  Read the warnings (below), build,
    then `git add -A index/src/db_diesel index/src/db_diesel.rs` and
    `git rebase --continue`.  Each later commit that touches the file stops
    the same way, with that commit's whole file: run the same command.
 4. The warnings:
      * "is not in the table" -- an item the branch added.  It is in
        read.rs, where it sees the hub, its imports and every module's
        public and `pub(super)` items.  Leave it, or add it to PLACE and
        run step 3 again on the file (`git show REBASE_HEAD:index/src/
        db_diesel/index_impl.rs > index/src/db_diesel/index_impl.rs`).
      * "includes a file by a path relative to this file" -- the item stays
        in the hub, where `include_str!("../../..")` still resolves.
      * "table entry not in input" -- the branch removed or renamed an item;
        nothing to do, unless it was renamed: then add the new name.
      * a compile error "... is private" -- the item is now reached from
        another module: add it to VISIBILITY (`pub(super)`), or move it or
        its user to the hub.
 5. Check: `cargo build`, `cargo fmt --all -- --check`, the tests, and
    `verify` against the branch's file to see that it was moves only.

Python 3, standard library only.
"""

import os
import sys

# ---------------------------------------------------------------------------
# Lexer
# ---------------------------------------------------------------------------

WS = "ws"
COMMENT = "comment"
DOC = "doc"
STR = "str"
CHAR = "char"
LIFETIME = "lifetime"
IDENT = "ident"
NUM = "num"
PUNCT = "punct"


class Tok:
    __slots__ = ("kind", "start", "end", "text")

    def __init__(self, kind, start, end, text):
        self.kind = kind
        self.start = start
        self.end = end
        self.text = text

    def __repr__(self):
        return "Tok(%s,%r)" % (self.kind, self.text)


def _is_ident_start(c):
    return c == "_" or c.isalpha()


def _is_ident_char(c):
    return c == "_" or c.isalnum()


def lex(src):
    toks = []
    i = 0
    n = len(src)

    def line_of(pos):
        return src.count("\n", 0, pos) + 1

    while i < n:
        c = src[i]
        start = i
        if c in " \t\r\n":
            while i < n and src[i] in " \t\r\n":
                i += 1
            toks.append(Tok(WS, start, i, src[start:i]))
            continue
        if src.startswith("//", i):
            while i < n and src[i] != "\n":
                i += 1
            text = src[start:i]
            kind = DOC if (text.startswith("///") and not text.startswith("////")) or text.startswith("//!") else COMMENT
            toks.append(Tok(kind, start, i, text))
            continue
        if src.startswith("/*", i):
            depth = 0
            while i < n:
                if src.startswith("/*", i):
                    depth += 1
                    i += 2
                elif src.startswith("*/", i):
                    depth -= 1
                    i += 2
                    if depth == 0:
                        break
                else:
                    i += 1
            if depth != 0:
                raise ScanError("unterminated block comment at line %d" % line_of(start))
            text = src[start:i]
            kind = DOC if text.startswith("/**") and not text.startswith("/***") or text.startswith("/*!") else COMMENT
            toks.append(Tok(kind, start, i, text))
            continue
        # raw strings / byte strings / c strings / raw identifiers
        if c in "brc" and i + 1 < n:
            j = i
            if src.startswith("br", j) or src.startswith("cr", j):
                j += 2
            elif src[j] == "r":
                j += 1
            else:
                j = -1
            if j != -1 and j < n and (src[j] == "#" or src[j] == '"'):
                k = j
                while k < n and src[k] == "#":
                    k += 1
                hashes = k - j
                if k < n and src[k] == '"':
                    close = '"' + "#" * hashes
                    end = src.find(close, k + 1)
                    if end == -1:
                        raise ScanError("unterminated raw string at line %d" % line_of(start))
                    i = end + len(close)
                    toks.append(Tok(STR, start, i, src[start:i]))
                    continue
                if src[i] == "r" and hashes == 1 and k < n and _is_ident_start(src[k]):
                    # raw identifier r#foo
                    i = k
                    while i < n and _is_ident_char(src[i]):
                        i += 1
                    toks.append(Tok(IDENT, start, i, src[start:i]))
                    continue
            if (c == "b" or c == "c") and src[i + 1] == '"':
                i += 1  # fall through to the string scanner below at the quote
                c = '"'
                start_q = start
                i = _scan_string(src, i, line_of)
                toks.append(Tok(STR, start_q, i, src[start_q:i]))
                continue
            if c == "b" and src[i + 1] == "'":
                i = _scan_char(src, i + 1, line_of)
                toks.append(Tok(CHAR, start, i, src[start:i]))
                continue
        if c == '"':
            i = _scan_string(src, i, line_of)
            toks.append(Tok(STR, start, i, src[start:i]))
            continue
        if c == "'":
            # char literal or lifetime / label
            if i + 1 < n and src[i + 1] == "\\":
                i = _scan_char(src, i, line_of)
                toks.append(Tok(CHAR, start, i, src[start:i]))
                continue
            if i + 2 < n and src[i + 2] == "'":
                i += 3
                toks.append(Tok(CHAR, start, i, src[start:i]))
                continue
            if i + 1 < n and _is_ident_start(src[i + 1]):
                i += 1
                while i < n and _is_ident_char(src[i]):
                    i += 1
                toks.append(Tok(LIFETIME, start, i, src[start:i]))
                continue
            raise ScanError("unrecognised quote at line %d" % line_of(start))
        if _is_ident_start(c):
            while i < n and _is_ident_char(src[i]):
                i += 1
            toks.append(Tok(IDENT, start, i, src[start:i]))
            continue
        if c.isdigit():
            while i < n and (_is_ident_char(src[i]) or (src[i] == "." and i + 1 < n and src[i + 1].isdigit())):
                i += 1
            toks.append(Tok(NUM, start, i, src[start:i]))
            continue
        i += 1
        toks.append(Tok(PUNCT, start, i, c))
    return toks


def _scan_string(src, i, line_of):
    start = i
    assert src[i] == '"'
    i += 1
    n = len(src)
    while i < n:
        if src[i] == "\\":
            i += 2
            continue
        if src[i] == '"':
            return i + 1
        i += 1
    raise ScanError("unterminated string at line %d" % line_of(start))


def _scan_char(src, i, line_of):
    start = i
    assert src[i] == "'"
    i += 1
    n = len(src)
    while i < n and src[i] != "'":
        if src[i] == "\\":
            i += 2
            continue
        if src[i] == "\n":
            break
        i += 1
    if i >= n or src[i] != "'":
        raise ScanError("unterminated char literal at line %d" % line_of(start))
    return i + 1



# ---------------------------------------------------------------------------
# Items
# ---------------------------------------------------------------------------

OPEN = {"(": ")", "[": "]", "{": "}"}
CLOSE = {")", "]", "}"}
TRIVIA = (WS, COMMENT, DOC)
BRACE_KINDS = {"fn", "struct", "enum", "union", "trait", "impl", "mod", "extern"}
SEMI_KINDS = {"const", "static", "type", "use"}
QUALIFIERS = {"async", "unsafe", "default", "auto"}


class Item:
    def __init__(self):
        self.kind = None  # fn struct enum union trait impl mod const static type use macro
        self.name = None
        self.key = None
        self.start = None  # char offset, leading trivia included
        self.code_start = None  # char offset of the first attribute / keyword
        self.vis_at = None  # char offset where a visibility sits or would sit
        self.vis = None  # existing visibility text, or None
        self.vis_span = None  # (start, end) of that text
        self.end = None  # char offset after the item (same-line comment included)
        self.open_tok = None  # token index of the body brace (impl, mod)
        self.close_tok = None
        self.members = None  # impl members (Items)
        self.tail = None  # (start, end) of trivia after the last member


class Parser:
    def __init__(self, src):
        self.src = src
        self.toks = lex(src)
        self.match = self._matches()

    def line(self, pos):
        return self.src.count("\n", 0, pos) + 1

    def _matches(self):
        stack = []
        match = {}
        for idx, t in enumerate(self.toks):
            if t.kind != PUNCT:
                continue
            if t.text in OPEN:
                stack.append(idx)
            elif t.text in CLOSE:
                if not stack:
                    raise ScanError("unbalanced %r at line %d" % (t.text, self.line(t.start)))
                o = stack.pop()
                if OPEN[self.toks[o].text] != t.text:
                    raise ScanError(
                        "mismatched %r (line %d) and %r (line %d)"
                        % (self.toks[o].text, self.line(self.toks[o].start), t.text, self.line(t.start))
                    )
                match[o] = idx
        if stack:
            t = self.toks[stack[-1]]
            raise ScanError("unclosed %r at line %d" % (t.text, self.line(t.start)))
        return match

    def sig(self, idx, hi):
        while idx < hi and self.toks[idx].kind in TRIVIA:
            idx += 1
        return idx

    def is_p(self, idx, text):
        t = self.toks[idx]
        return t.kind == PUNCT and t.text == text

    def parse_region(self, lo, hi, region_start, region_end, depth):
        """Items of tokens [lo, hi); returns (items, (tail_start, tail_end))."""
        items = []
        idx = lo
        prev_end = region_start
        while True:
            first = self.sig(idx, hi)
            if first >= hi:
                return items, (prev_end, region_end)
            it = Item()
            it.start = prev_end
            it.code_start = self.toks[first].start
            idx = first
            # attributes
            while self.is_p(idx, "#"):
                j = self.sig(idx + 1, hi)
                if j < hi and self.is_p(j, "!"):
                    if depth != 0 or items:
                        raise ScanError("inner attribute not at file start (line %d)" % self.line(self.toks[idx].start))
                    j = self.sig(j + 1, hi)
                    if not self.is_p(j, "["):
                        raise ScanError("malformed attribute at line %d" % self.line(self.toks[idx].start))
                    end = self.match[j]
                    it.kind = "inner_attr"
                    it.key = "inner_attr " + self.src[self.toks[idx].start:self.toks[end].end]
                    it.name = it.key
                    idx = end + 1
                    break
                if j >= hi or not self.is_p(j, "["):
                    raise ScanError("malformed attribute at line %d" % self.line(self.toks[idx].start))
                idx = self.sig(self.match[j] + 1, hi)
            if it.kind == "inner_attr":
                last = idx - 1
            else:
                last = self.parse_item_body(it, idx, hi, depth)
            it.end = self.extend_line(last, hi)
            items.append(it)
            prev_end = it.end
            idx = last + 1
            while idx < hi and self.toks[idx].end <= prev_end:
                idx += 1

    def extend_line(self, last, hi):
        """End of item: after token `last`, plus a comment on the same line."""
        end = self.toks[last].end
        j = last + 1
        if j < hi and self.toks[j].kind == WS and "\n" not in self.toks[j].text:
            j += 1
        if j < hi and self.toks[j].kind == COMMENT and self.toks[j].text.startswith("//"):
            return self.toks[j].end
        return end

    def ident(self, idx, hi):
        if idx < hi and self.toks[idx].kind == IDENT:
            return self.toks[idx].text
        return None

    def parse_item_body(self, it, idx, hi, depth):
        toks = self.toks
        it.vis_at = toks[idx].start
        if self.ident(idx, hi) == "pub":
            vstart = toks[idx].start
            j = self.sig(idx + 1, hi)
            if j < hi and self.is_p(j, "("):
                inner = self.sig(j + 1, hi)
                word = self.ident(inner, hi)
                if word in ("crate", "super", "self", "in"):
                    idx = self.match[j]
                else:
                    idx = idx  # `pub (` of a tuple field cannot occur at item level
            it.vis = self.src[vstart:toks[idx].end]
            it.vis_span = (vstart, toks[idx].end)
            idx = self.sig(idx + 1, hi)
        # qualifiers and the item keyword
        while True:
            word = self.ident(idx, hi)
            if word is None:
                where = toks[min(idx, hi - 1)]
                raise ScanError(
                    "unexpected %r at line %d" % (toks[idx].text if idx < hi else "end of block", self.line(where.start))
                )
            nxt = self.sig(idx + 1, hi)
            if word in QUALIFIERS and self.ident(nxt, hi) is not None:
                idx = nxt
                continue
            if word == "const" and self.ident(nxt, hi) in ("fn", "unsafe", "async", "extern"):
                idx = nxt
                continue
            if word == "extern":
                if nxt < hi and toks[nxt].kind == STR:
                    after = self.sig(nxt + 1, hi)
                    if self.ident(after, hi) == "fn":
                        idx = after
                        continue
                    it.kind = "extern"
                    it.name = "block"
                    return self.until_body(it, after, hi)
                if self.ident(nxt, hi) == "crate":
                    it.kind = "use"
                    return self.until_semi(it, nxt, hi)
                if self.ident(nxt, hi) == "fn":
                    idx = nxt
                    continue
            if word == "union" and self.ident(nxt, hi) is None:
                raise ScanError("unexpected `union` at line %d" % self.line(toks[idx].start))
            break
        kw_idx = idx
        word = toks[kw_idx].text
        if word in BRACE_KINDS:
            it.kind = word
            if word == "impl":
                last = self.until_body(it, kw_idx + 1, hi)
                header = self.src[toks[kw_idx].start:toks[it.open_tok].start]
                it.name = " ".join(header.split())
                it.key = it.name
                return last
            name_idx = self.sig(kw_idx + 1, hi)
            it.name = self.ident(name_idx, hi)
            if it.name is None:
                raise ScanError("item without a name at line %d" % self.line(toks[kw_idx].start))
            it.key = "%s %s" % (word, it.name)
            return self.until_body(it, name_idx + 1, hi)
        if word in SEMI_KINDS:
            it.kind = word
            if word == "use":
                last = self.until_semi(it, kw_idx + 1, hi)
                it.name = " ".join(self.src[toks[kw_idx].start:toks[last].end].split())
                it.key = it.name
                return last
            name_idx = self.sig(kw_idx + 1, hi)
            it.name = self.ident(name_idx, hi)
            if it.name is None:
                raise ScanError("item without a name at line %d" % self.line(toks[kw_idx].start))
            it.key = "%s %s" % (word, it.name)
            return self.until_semi(it, name_idx + 1, hi)
        # macro invocation or macro_rules!
        bang = self.sig(kw_idx + 1, hi)
        if bang < hi and self.is_p(bang, "!"):
            it.kind = "macro"
            j = self.sig(bang + 1, hi)
            name = word
            if self.ident(j, hi) is not None:
                name = "%s %s" % (word, toks[j].text)
                j = self.sig(j + 1, hi)
            if j >= hi or toks[j].kind != PUNCT or toks[j].text not in OPEN:
                raise ScanError("malformed macro item at line %d" % self.line(toks[kw_idx].start))
            close = self.match[j]
            it.name = name
            it.key = "macro " + name
            if toks[j].text == "{":
                return close
            semi = self.sig(close + 1, hi)
            if semi >= hi or not self.is_p(semi, ";"):
                raise ScanError("macro item without `;` at line %d" % self.line(toks[kw_idx].start))
            return semi
        raise ScanError("unknown item keyword %r at line %d" % (word, self.line(toks[kw_idx].start)))

    def until_body(self, it, idx, hi):
        """First `{` (body, to its match) or `;` outside () and []."""
        toks = self.toks
        while idx < hi:
            t = toks[idx]
            if t.kind == PUNCT:
                if t.text in ("(", "["):
                    idx = self.match[idx] + 1
                    continue
                if t.text == "{":
                    it.open_tok = idx
                    it.close_tok = self.match[idx]
                    return it.close_tok
                if t.text == ";":
                    return idx
            idx += 1
        raise ScanError("item runs past its region (line %d)" % self.line(it.code_start))

    def until_semi(self, it, idx, hi):
        toks = self.toks
        while idx < hi:
            t = toks[idx]
            if t.kind == PUNCT:
                if t.text in OPEN:
                    idx = self.match[idx] + 1
                    continue
                if t.text == ";":
                    return idx
            idx += 1
        raise ScanError("item without `;` (line %d)" % self.line(it.code_start))

    def parse_file(self):
        items, tail = self.parse_region(0, len(self.toks), 0, len(self.src), 0)
        for it in items:
            if it.kind in ("impl", "mod") and it.open_tok is not None:
                o, c = it.open_tok, it.close_tok
                region_start = self.toks[o].end
                # members start on the line after the brace
                nl = self.src.find("\n", region_start)
                if nl != -1 and nl < self.toks[c].start and self.src[region_start:nl].strip() == "":
                    region_start = nl + 1
                region_end = self.toks[c].start
                # the closing brace's own indentation belongs to the block
                ls = self.src.rfind("\n", 0, region_end) + 1
                if self.src[ls:region_end].strip() == "":
                    region_end = ls
                mem, mtail = self.parse_region(o + 1, c, region_start, region_end, 1)
                for m in mem:
                    if it.kind == "impl" and m.kind not in ("fn", "const", "type", "macro"):
                        raise ScanError("unexpected %s inside %s" % (m.kind, it.key))
                    if it.kind == "impl":
                        m.key = m.name
                it.members = mem
                it.tail = mtail
        return items, tail

# ---------------------------------------------------------------------------
# The table
# ---------------------------------------------------------------------------

HUB = "read"

HUB_DOC = """\
//! The reads of the index: the [`Index`] handle and the modules that issue
//! its SQL.  This file holds what the modules share: the imports, the handle,
//! the default read cap, the test fixtures' table (its `include_str!` paths
//! are relative to this file) and the builders of a statement's family reads
//! -- its own rows, its parents, its children, its containers -- which the
//! statement, derive, probe and lookup reads all use.  Each module is
//! re-exported, so `read::X` names what `index_impl::X` named before.
//!
//! Made from `index_impl.rs` by `index/tools/split_index_impl.py` (moves
//! only); an item the script did not know is left here with a warning."""

# Module name -> its doc (one paragraph).  Declared in this order (sorted).
MODULES = {
    "assembly": "Edges among a settled answer: reference edges and containment edges\n"
    "between instances that are both in it.",
    "connect": "Pools, sessions and constructors of [`Index`], and the test fixtures\n"
    "a test database is loaded from.",
    "derive": "Derive reads: a statement's instances read from its neighbour's, as\n"
    "the children of given parents or the parents of given children.",
    "layers": "Ephemeral layers as a whole: kinds, shard identities, the partitioned\n"
    "N-way caching over a chain, and their lifecycle (count, purge, delete).",
    "loader": "The SQL result cache's funnel: every cached read of the index goes\n"
    "through these loads.",
    "lookup": "Point reads outside the statement engine: file contents, name\n"
    "suggestions and checks, projects, source files and root layers.",
    "populate": "One ephemeral layer's transaction: open or find the layer, insert\n"
    "its symbols, instances and references, mark and commit.",
    "probe": "Probes: the reads that size a statement, or find what passes its\n"
    "neighbours' tests, before it is read; and the asks of `which_relate`.",
    "search": "Content search: the byte ranges a text occurs at in indexed objects,\n"
    "and the object ranges a search's scope fuses into its SQL.",
    "statement": "A statement's own read, `find_symbol`: its scope context, the\n"
    "family it reads, and the filters it resolves to ids first.",
}

# Containers split by member, and the prefix their members are named by.
SPLIT = {"impl Index": "Index", "mod tests": "tests"}

# A member every chunk of its container carries (glue, not a move).
REPLICATE = {"tests::use super::*;"}

PLACE = {
    # -- statement -------------------------------------------------------
    "enum ScopeContext": "statement",
    "impl ScopeContext": "statement",
    "struct FamilyDemand": "statement",
    "impl FamilyDemand": "statement",
    "impl Default for FamilyDemand": "statement",
    "struct FamilyDemands": "statement",
    "enum ScopeRole": "statement",
    "fn refs_children_of_expr": "statement",
    "fn refs_parents_of_expr": "statement",
    "Index::resolve_filter_to_ids": "statement",
    "Index::resolve_scope_ids": "statement",
    "Index::find_symbol": "statement",
    "Index::reference_targets": "statement",
    # -- hub: the builders every family read shares -----------------------
    "fn build_current_query": HUB,
    "fn build_current_id_query": HUB,
    "fn build_parents_query": HUB,
    "fn under_test": HUB,
    "fn build_children_query": HUB,
    "fn children_in_scope": HUB,
    "fn build_has_parents_query": HUB,
    "tests::branch_sql_renders_guard_and_stays_chain_free": HUB,
    # -- probe -----------------------------------------------------------
    "fn refs_role_cte_body": "probe",
    "Index::probe_instance_ids": "probe",
    "Index::probe_between": "probe",
    "Index::which_relate": "probe",
    "fn has_role_cte_body": "probe",
    "fn instance_member_sql": "probe",
    "struct ProbeNeighbour": "probe",
    "impl ProbeNeighbour": "probe",
    "struct ProbeSurvivors": "probe",
    "impl diesel::query_builder::QueryId for ProbeSurvivors": "probe",
    "impl diesel::query_builder::Query for ProbeSurvivors": "probe",
    "impl diesel::query_builder::QueryFragment<Pg> for ProbeSurvivors": "probe",
    "enum ProbeRole": "probe",
    "impl ProbeRole": "probe",
    "const PROBE_ROLE_ROWS_PER_CAP": "probe",
    "enum AskSide": "probe",
    "struct Related": "probe",
    "const ASK_REFERENCES_PER_CAP": "probe",
    "enum AskStep": "probe",
    "fn ask_statement": "probe",
    "enum ProbeOutcome": "probe",
    "tests::every_read_renders_its_test_and_any_reference_renders_none": "probe",
    # -- derive ----------------------------------------------------------
    "fn canonical_instance_set": "derive",
    "Index::find_child_instance_ids": "derive",
    "Index::find_parent_instance_ids": "derive",
    # -- assembly --------------------------------------------------------
    "Index::find_edges_between": "assembly",
    "Index::find_has_edges_between": "assembly",
    "struct ContainmentEdge": "assembly",
    "struct ImplicitEdge": "assembly",
    # -- hub -------------------------------------------------------------
    "struct Index": HUB,
    "const DEFAULT_READ_CAP": HUB,
    # -- connect ---------------------------------------------------------
    "const DEFAULT_SQL_CACHE_BYTES": "connect",
    "const EPH_POOL_RECYCLING_QUERY": "connect",
    "const EPH_POOL_IDLE_IN_TXN_TIMEOUT": "connect",
    "const POOL_PLAN_CACHE_MODE": "connect",
    "fn setup_pool_session": "connect",
    "fn eph_pool_manager_config": "connect",
    "Index::from_pool": "connect",
    "Index::with_sql_cache": "connect",
    "Index::from_pool_with_cache": "connect",
    "Index::sql_cache": "connect",
    "Index::build_async_manager": "connect",
    "Index::connect": "connect",
    "Index::validate_canary": "connect",
    "Index::connect_with_test_input": "connect",
    "Index::TEST_INPUT_A": "connect",
    "Index::TEST_INPUT_B": "connect",
    "Index::TEST_INPUT_MODULES": "connect",
    "Index::TEST_INPUT_SYMBOL_TOKENS": "connect",
    "Index::TEST_INPUT_CONTAINMENT": "connect",
    "Index::TEST_INPUT_TREE_BROWSER": "connect",
    "Index::TEST_INPUT_NESTED_FUNC": "connect",
    "Index::TEST_INPUT_TYPE_FILTER": "connect",
    "Index::TEST_INPUT_REFERENCE_ROLES": "connect",
    "Index::TEST_INPUT_RELATION_ROWS": "connect",
    "Index::TEST_INPUT_WITNESS": "connect",
    "Index::TEST_INPUT_ROLE_WORDS": "connect",
    "Index::TEST_INPUT_STRUCT_FIELDS": "connect",
    "Index::TEST_INPUT_NAME_IN_MANY_STRUCTS": "connect",
    "Index::TEST_INPUT_MANY_OCCURRENCES_FEW_PAIRS": "connect",
    "Index::TEST_INPUT_ESCALATION": "connect",
    "Index::TEST_INPUT_REF_IDENTITY": "connect",
    "Index::TEST_INPUT_HIDDEN_CHILDREN": "connect",
    "Index::TEST_INPUT_ONE_NAME_MANY_FILES": "connect",
    "Index::TEST_INPUT_RECURSIVE_MULTI_INSTANCE": "connect",
    "Index::TEST_INPUT_MANY_REFS_ONE_TARGET": "connect",
    "Index::VERB_TEST": "connect",
    "Index::TEST_INPUT_SEARCH": "connect",
    "Index::TEST_INPUT_ONE_NAME_TWO_PROGRAMS": "connect",
    # `include_str!` paths are relative to the file: this one stays at the
    # depth of `index_impl.rs`, i.e. in the hub.
    "Index::TEST_FIXTURES": HUB,
    "Index::load_sql": "connect",
    "Index::number_fixture_tree": "connect",
    "Index::load_test_input": "connect",
    # -- loader ----------------------------------------------------------
    "Index::cached_load": "loader",
    "Index::cached_load_limited": "loader",
    "Index::cached_load_as": "loader",
    "Index::cached_load_partitioned": "loader",
    # -- lookup ----------------------------------------------------------
    "struct MatchedInstance": "lookup",
    "struct ProjectStates": "lookup",
    "impl ProjectStates": "lookup",
    "Index::load_root_layers": "lookup",
    "Index::load_object_projects": "lookup",
    "Index::get_file_contents": "lookup",
    "Index::suggest_symbol_names": "lookup",
    "Index::get_file_contents_bytes": "lookup",
    "Index::get_file_contents_on": "lookup",
    "Index::get_file_contents_bytes_on": "lookup",
    "Index::has_symbol_matching": "lookup",
    "Index::symbol_names_matching": "lookup",
    "Index::instances_matching": "lookup",
    "Index::what_projects_state": "lookup",
    "Index::symbol_exists": "lookup",
    "Index::find_objects_by_path_on": "lookup",
    "Index::resolve_source_file": "lookup",
    "struct ResolvedSourceFile": "lookup",
    "const RESOLVE_SOURCE_FILE_LIMIT": "lookup",
    "struct NameSuggestionRow": "lookup",
    # -- search ----------------------------------------------------------
    "Index::resolve_scope_object_ranges": "search",
    "const SCOPE_FUSION_MAX_RANGES": "search",
    "struct SearchMatchRow": "search",
    "fn make_like_pattern": "search",
    "fn build_search_sql": "search",
    "Index::search_content_matches_on": "search",
    # -- populate --------------------------------------------------------
    "const PLACED_IN_LATERAL": "populate",
    "const DFS_STRIDE": "populate",
    "struct EphSymbolRow": "populate",
    "struct EphInstanceRow": "populate",
    "struct EphRefRow": "populate",
    "fn try_offsets": "populate",
    "fn explain_eph_insert_err": "populate",
    "struct LayerBatch": "populate",
    "impl LayerBatch": "populate",
    "struct IdRow": "populate",
    "struct EphTransaction": "populate",
    "impl<'a> EphTransaction<'a>": "populate",
    "impl Drop for EphTransaction<'_>": "populate",
    "Index::create_eph_layer": "populate",
    "Index::with_eph_layer": "populate",
    # -- layers ----------------------------------------------------------
    "type EphScopedFut": "layers",
    "fn purge_eph_cache": "layers",
    "fn doomed_closure_delete_sql": "layers",
    "enum EphLayerKind": "layers",
    "impl EphLayerKind": "layers",
    "impl std::fmt::Display for EphLayerKind": "layers",
    "struct RootShardRef": "layers",
    "struct LayerOutcome": "layers",
    "enum ShardRole": "layers",
    "struct MaterialisedLayer": "layers",
    "const PLACEMENT_RULE": "layers",
    "fn selection_shard_hash": "layers",
    "fn layer_shard_hash": "layers",
    "fn root_shard_hash": "layers",
    "struct EphLayerMeta": "layers",
    "Index::eph_content_layers_grouped": "layers",
    "Index::with_partitioned_layers": "layers",
    "Index::get_eph_instance_ids_for_layers": "layers",
    "Index::get_eph_instance_ids_for_layer": "layers",
    "Index::get_eph_layer_for_instance": "layers",
    "Index::eph_layer_count": "layers",
    "Index::eph_layer_meta": "layers",
    "Index::count_eph_rows_for_layer": "layers",
    "Index::purge_old_eph_layers": "layers",
    "Index::delete_eph_layer": "layers",
    "Index::touch_eph_layers": "layers",
    "tests::root_shard_hash_scopes_cache_per_root": "layers",
    "tests::layer_shard_hash_is_layer_scoped_and_disjoint": "layers",
    "tests::seed_nway_content": "layers",
    "tests::nway_root": "layers",
    "tests::nway_noop_root_shard": "layers",
    "tests::nway_noop_selection_shard": "layers",
    "tests::nway_noop_layer_shard": "layers",
    "tests::nway_shard_scan_unions_per_layer_and_enumerates_content": "layers",
    "tests::nway_layer_shards_reuse_across_chain_extension": "layers",
    "tests::nway_content_layer_shard": "layers",
    "tests::nway_selection_shard_is_noop_so_no_double_count": "layers",
    "tests::nway_loc_shard_scan_resolves_eph_content_per_layer": "layers",
}

# Items reached across a module boundary after the split, and the visibility
# they get there (as narrow as works: `pub(super)`).  Nothing else of an
# item's text changes.  Empty for the base: what several modules use lives in
# the hub, whose private items every module sees, so no item needed one.  (A
# visibility that pushes a signature past rustfmt's width makes rustfmt wrap
# the moved text; prefer the hub then.)
VISIBILITY = {}


# ---------------------------------------------------------------------------
# Pieces of text
# ---------------------------------------------------------------------------


class Piece:
    """An item's text from the start of its first line (its comments, doc
    comments and attributes included) to its end; `blanks` is the number of
    blank lines before it in its source."""

    def __init__(self, p, it):
        src = p.src
        k = it.start
        while k < it.code_start and src[k] in " \t\r\n":
            k += 1
        ls = src.rfind("\n", 0, k) + 1
        if ls < it.start:
            raise ScanError("text follows an item on its own line (line %d)" % p.line(it.start))
        seg = src[it.start:ls]
        at_line_start = it.start == 0 or src[it.start - 1] == "\n"
        n = seg.count("\n")
        self.blanks = n if at_line_start else max(n - 1, 0)
        self.ls = ls
        self.text = src[ls:it.end]
        self.item = it

    def with_vis(self, vis):
        it = self.item
        t = self.text
        if it.vis_span is not None:
            a, b = it.vis_span[0] - self.ls, it.vis_span[1] - self.ls
            return t[:a] + vis + t[b:]
        a = it.vis_at - self.ls
        return t[:a] + vis + " " + t[a:]

    def without_vis(self):
        it = self.item
        t = self.text
        if it.vis_span is None:
            return t
        a, b = it.vis_span[0] - self.ls, it.vis_span[1] - self.ls
        while b < len(t) and t[b] in " \t\n":
            b += 1
        return t[:a] + t[b:]


def join(entries):
    """entries: (pos, blanks, text); pos = (block, index).  Neighbours in the
    original keep their blank lines, anything else is one blank line apart."""
    out = []
    prev = None
    for pos, blanks, text in entries:
        if prev is not None:
            if pos[0] == prev[0] and pos[1] == prev[1] + 1:
                out.append("\n" * (blanks + 1))
            else:
                out.append("\n\n")
        out.append(text)
        prev = pos
    return "".join(out)


def tail_text(p, cont):
    """Comments after the last member of a container, or None."""
    t = p.src[cont.tail[0]:cont.tail[1]]
    if not t.strip():
        return None
    lines = t.split("\n")
    at_line_start = cont.tail[0] == 0 or p.src[cont.tail[0] - 1] == "\n"
    if not at_line_start:
        if lines[0].strip():
            raise ScanError("text follows the last member of %s on its line" % cont.key)
        lines = lines[1:]
    while lines and not lines[-1].strip():
        lines.pop()
    blanks = 0
    while blanks < len(lines) and not lines[blanks].strip():
        blanks += 1
    return blanks, "\n".join(lines[blanks:])


INCLUDE_MACROS = {"include_str", "include_bytes", "include"}


def includes_a_file(p, it):
    """Does the item call `include_str!` / `include_bytes!` / `include!`?"""
    toks = p.toks
    for idx, t in enumerate(toks):
        if t.start < it.code_start or t.kind != IDENT or t.text not in INCLUDE_MACROS:
            continue
        if t.end > it.end:
            break
        j = p.sig(idx + 1, len(toks))
        if j < len(toks) and p.is_p(j, "!"):
            return True
    return False


def member_key(prefix, m):
    if m.kind in ("use", "inner_attr", "impl"):
        return "%s::%s" % (prefix, m.key)
    return "%s::%s" % (prefix, m.name)


def lex_ident_sorted(names):
    # rustfmt's order inside a `use` list: snake_case, CamelCase, SCREAMING
    def rank(n):
        if n[:1].islower() or n[:1] == "_":
            return 0
        if n.upper() == n:
            return 2
        return 1

    return sorted(names, key=lambda n: (rank(n), n))


# ---------------------------------------------------------------------------
# Split
# ---------------------------------------------------------------------------


class Split:
    def __init__(self, path, src=None):
        if src is None:
            src = open(path, encoding="utf-8").read()
        self.p = Parser(src)
        self.items, self.file_tail = self.p.parse_file()
        self.warnings = []
        self.notes = []
        self.vis_changes = []  # (key, from, to)

    def warn(self, msg):
        self.warnings.append(msg)

    def run(self):
        p = self.p
        names = {it.name for it in self.items if it.kind not in ("use", "impl", "inner_attr")}
        seen = set()
        uses = []  # entries for the hub's imports
        inner = []
        per_mod = {m: [] for m in list(MODULES) + [HUB]}  # (sortkey, pos, blanks, text)
        named = {m: [] for m in list(MODULES) + [HUB]}  # visibilities of named items
        super_names = set()

        def place(key, line, it):
            mod = PLACE.get(key)
            if mod is None:
                self.warn("%s (line %d) is not in the table: left in %s.rs" % (key, line, HUB))
                return HUB
            if mod != HUB and mod not in MODULES:
                raise ScanError("table names an unknown module %r for %s" % (mod, key))
            if mod != HUB and includes_a_file(p, it):
                self.warn(
                    "%s (line %d) includes a file by a path relative to this file: "
                    "left in %s.rs, at the same depth" % (key, line, HUB)
                )
                return HUB
            return mod

        def text_of(key, piece):
            vis = VISIBILITY.get(key)
            if vis is None:
                return piece.text
            self.vis_changes.append((key, piece.item.vis or "(private)", vis))
            return piece.with_vis(vis)

        def collect_super(it, mod):
            if mod == HUB:
                return
            toks = p.toks
            prev_sig = None
            for idx in range(len(toks)):
                t = toks[idx]
                if t.start < it.code_start:
                    continue
                if t.end > it.end:
                    break
                if t.kind in TRIVIA:
                    continue
                if (
                    t.kind == IDENT
                    and t.text == "super"
                    and not (prev_sig is not None and prev_sig.kind == PUNCT and prev_sig.text == ":")
                ):
                    j = p.sig(idx + 1, len(toks))
                    k = p.sig(j + 1, len(toks)) if j < len(toks) else j
                    if j < len(toks) and p.is_p(j, ":") and k < len(toks) and p.is_p(k, ":"):
                        x = p.sig(k + 1, len(toks))
                        if x < len(toks) and toks[x].kind == IDENT and toks[x].text not in names:
                            super_names.add(toks[x].text)
                prev_sig = t

        for idx, it in enumerate(self.items):
            line = p.line(it.code_start)
            if it.kind == "inner_attr":
                inner.append(Piece(p, it).text)
                continue
            if it.kind == "use":
                pc = Piece(p, it)
                uses.append((("top", idx), pc.blanks, pc.text))
                continue
            if it.key in SPLIT and it.members is not None:
                self.split_container(idx, it, per_mod, place, text_of, collect_super, seen)
                continue
            if it.key in seen:
                raise ScanError("two items are called %s; the table cannot tell them apart" % it.key)
            seen.add(it.key)
            mod = place(it.key, line, it)
            pc = Piece(p, it)
            per_mod[mod].append(((idx, -1), ("top", idx), pc.blanks, text_of(it.key, pc)))
            if it.kind not in ("impl", "macro"):
                named[mod].append(VISIBILITY.get(it.key, it.vis))
            collect_super(it, mod)

        for key in PLACE:
            if key not in seen:
                self.notes.append("table entry not in input: %s" % key)
        for key in VISIBILITY:
            if key not in seen:
                self.notes.append("visibility entry not in input: %s" % key)

        files = {}
        mods = [m for m in MODULES if per_mod[m]]
        # What the hub imports of a module: its `pub` items are re-exported
        # (as `index_impl` exported them), items only the siblings reach are
        # imported for them, and a module of `impl` blocks alone is neither.
        exposure = {}
        for m in mods:
            exposure[m] = None
            for v in named[m]:
                if v == "pub":
                    exposure[m] = "pub"
                    break
                if v is not None:
                    exposure[m] = "restricted"
        for m in MODULES:
            if not per_mod[m]:
                self.notes.append("module %s receives nothing: not written" % m)
        for m in mods:
            body = join([(e[1], e[2], e[3]) for e in sorted(per_mod[m], key=lambda e: e[0])])
            doc = "\n".join(("//! " + l) if l else "//!" for l in MODULES[m].split("\n"))
            files["%s/%s.rs" % (HUB, m)] = doc + "\n\nuse super::*;\n\n" + body + "\n"

        parts = [HUB_DOC]
        if inner:
            parts.append("\n".join(inner))
        parts.append(join(uses))
        if super_names:
            parts.append("use super::{%s};" % ", ".join(lex_ident_sorted(super_names)))
        parts.append("\n".join("mod %s;" % m for m in mods))
        reexports = []
        for m in mods:
            vis = exposure[m]
            if vis == "pub":
                reexports.append("pub use %s::*;" % m)
            elif vis is not None:
                reexports.append("use %s::*;" % m)
        if reexports:
            parts.append("\n".join(reexports))
        if per_mod[HUB]:
            parts.append(join([(e[1], e[2], e[3]) for e in sorted(per_mod[HUB], key=lambda e: e[0])]))
        tail = self.file_tail
        t = p.src[tail[0]:tail[1]]
        if t.strip():
            self.warn("comments after the last item: kept at the end of %s.rs" % HUB)
            parts.append(t.strip("\n"))
        files["%s.rs" % HUB] = "\n\n".join(parts) + "\n"
        self.super_names = super_names
        self.modules = mods
        return files

    def split_container(self, idx, cont, per_mod, place, text_of, collect_super, seen):
        p = self.p
        prefix = SPLIT[cont.key]
        chunks = {}  # module -> [member index]
        replicated = []
        mem_keys = []
        for mi, m in enumerate(cont.members):
            key = member_key(prefix, m)
            mem_keys.append(key)
            if key in REPLICATE:
                replicated.append(mi)
                seen.add(key)
                continue
            if key in seen:
                raise ScanError("two members are called %s; the table cannot tell them apart" % key)
            seen.add(key)
            mod = place(key, p.line(m.code_start), m)
            chunks.setdefault(mod, []).append(mi)
            collect_super(m, mod)
        seen.add(cont.key)
        cp = Piece(p, cont)
        lead = p.src[cp.ls:cont.code_start]
        head = p.src[cont.code_start:p.toks[cont.open_tok].end]
        close_ls = p.src.rfind("\n", 0, p.toks[cont.close_tok].start) + 1
        close = p.src[close_ls:cont.end]
        tail = tail_text(p, cont)
        last = len(cont.members) - 1
        for mod, mis in chunks.items():
            allm = sorted(set(mis) | set(replicated))
            first_in = 0 in mis or (0 in replicated and min(mis) == min(i for i in range(len(cont.members)) if i not in replicated))
            entries = []
            for mi in allm:
                pc = Piece(p, cont.members[mi])
                entries.append((("m", mi), pc.blanks, text_of(mem_keys[mi], pc)))
            body = join(entries)
            if allm[0] == 0 and entries[0][1]:
                body = "\n" * entries[0][1] + body
            text = (lead if first_in else "") + head + "\n" + body
            if tail is not None and last in mis:
                text += "\n" + "\n" * tail[0] + tail[1]
            text += "\n" + close
            pos = ("top", idx) if first_in else ("chunk", idx)
            per_mod[mod].append(((idx, min(mis)), pos, cp.blanks if first_in else 1, text))


# ---------------------------------------------------------------------------
# Sibling files: the path `index_impl` becomes `read`
# ---------------------------------------------------------------------------


def rename_in(src, old, new):
    """Rename the identifier `old` (code only) and keep sorted runs sorted."""
    toks = lex(src)
    hits = [t for t in toks if t.kind == IDENT and t.text == old]
    if not hits:
        return src, 0
    out = src
    for t in reversed(hits):
        out = out[:t.start] + new + out[t.end:]
    try:
        out = resort(out, new)
    except ScanError as e:
        print("note: could not re-sort after the rename (%s); run rustfmt" % e, file=sys.stderr)
    return out, len(hits)


def resort(src, name):
    p = Parser(src)
    items, _ = p.parse_file()

    def decl(it):
        if it.kind == "use":
            return "use"
        if it.kind == "mod" and it.open_tok is None:
            return "mod"
        return None

    def mentions(it):
        return any(
            t.kind == IDENT and t.text == name and t.start >= it.code_start and t.end <= it.end for t in p.toks
        )

    def sort_key(it):
        if it.kind == "mod":
            return [it.name]
        return [s.strip() for s in it.key[len("use "):].split("::")]

    edits = []
    i = 0
    while i < len(items):
        kind = decl(items[i])
        if kind is None:
            i += 1
            continue
        j = i + 1
        while j < len(items) and decl(items[j]) == kind:
            pc = Piece(p, items[j])
            if pc.blanks != 0 or pc.text[: items[j].code_start - pc.ls].strip():
                break
            j += 1
        run = items[i:j]
        if any(mentions(it) for it in run) and len(run) > 1:
            pieces = [Piece(p, it) for it in run]
            first_lead = pieces[0].text[: run[0].code_start - pieces[0].ls]
            if first_lead.strip():
                # a comment above the run stays above it
                pieces_text = [pieces[0].text[len(first_lead):]] + [pc.text for pc in pieces[1:]]
            else:
                first_lead = ""
                pieces_text = [pc.text for pc in pieces]
            order = sorted(range(len(run)), key=lambda k: sort_key(run[k]))
            new_text = first_lead + "\n".join(pieces_text[k] for k in order)
            edits.append((pieces[0].ls, run[-1].end, new_text))
        i = j
    for a, b, t in reversed(edits):
        src = src[:a] + t + src[b:]
    return src


def sibling_files(db_dir):
    out = []
    top = db_dir.rstrip("/") + ".rs"
    if os.path.isfile(top):
        out.append(top)
    if os.path.isdir(db_dir):
        for f in sorted(os.listdir(db_dir)):
            if f.endswith(".rs") and f != "index_impl.rs":
                out.append(os.path.join(db_dir, f))
    return out


# ---------------------------------------------------------------------------
# Verify: the files are the script's output, and a permutation of the base
# ---------------------------------------------------------------------------


def atoms_of(p, items, first_item_doc, containers_heads, glue, replicated_count, label):
    """Append the comparable atoms of one file; returns list of
    (label, key, vis_free_text, vis)."""
    out = []
    for n, it in enumerate(items):
        pc = Piece(p, it)
        text = pc.without_vis()
        if n == 0 and first_item_doc:
            lines = text.split("\n")
            k = 0
            while k < len(lines) and (lines[k].startswith("//!") or not lines[k].strip()):
                k += 1
            if k:
                glue.append("%s: module doc (%d lines)" % (label, k))
            text = "\n".join(lines[k:])
        if it.key in SPLIT and it.members is not None:
            prefix = SPLIT[it.key]
            head = p.src[it.code_start:p.toks[it.open_tok].end]
            containers_heads.append(head)
            lead = p.src[pc.ls:it.code_start]
            if n == 0 and first_item_doc:
                lead = "\n".join(l for l in lead.split("\n") if not l.startswith("//!"))
            if lead.strip():
                out.append((label, "lead of " + it.key, lead.strip("\n"), None))
            tl = tail_text(p, it)
            if tl is not None:
                out.append((label, "tail of " + it.key, tl[1], None))
            for m in it.members:
                key = member_key(prefix, m)
                mp = Piece(p, m)
                if key in REPLICATE:
                    replicated_count[key] = replicated_count.get(key, 0) + 1
                    continue
                out.append((label, key, mp.without_vis(), m.vis))
            continue
        out.append((label, it.key, text, it.vis))
    return out


def verify(base_path, out_dir):
    base_src = open(base_path, encoding="utf-8").read()
    sp = Split(base_path, base_src)
    files = sp.run()
    ok = True
    print("== 1. the files are the script's output on the base")
    for rel in sorted(files):
        path = os.path.join(out_dir, rel)
        if not os.path.isfile(path):
            print("  MISSING %s" % rel)
            ok = False
            continue
        disk = open(path, encoding="utf-8").read()
        same = disk == files[rel]
        ok = ok and same
        print("  %s %s (%d lines)" % ("same   " if same else "DIFFERS", rel, disk.count("\n")))
    hub_dir = os.path.join(out_dir, HUB)
    if os.path.isdir(hub_dir):
        for f in sorted(os.listdir(hub_dir)):
            if "%s/%s" % (HUB, f) not in files:
                print("  EXTRA   %s/%s (not made by the script)" % (HUB, f))
                ok = False
    if os.path.exists(os.path.join(out_dir, "index_impl.rs")):
        print("  note: %s still exists" % os.path.join(out_dir, "index_impl.rs"))
    for f in sibling_files(out_dir):
        if any(t.kind == IDENT and t.text == "index_impl" for t in lex(open(f, encoding="utf-8").read())):
            print("  STALE PATH: %s still names index_impl" % f)
            ok = False

    print("== 2. item texts, base vs files on disk (parsed independently)")
    bp = Parser(base_src)
    bitems, _ = bp.parse_file()
    glue_b, heads_b, rep_b = [], [], {}
    base_atoms = atoms_of(bp, bitems, False, heads_b, glue_b, rep_b, "base")
    glue, heads, rep = [], [], {}
    new_atoms = []
    mod_keys = {"mod %s" % m for m in MODULES}
    reexport_keys = {"use %s::*;" % m for m in MODULES}
    for rel in sorted(files):
        path = os.path.join(out_dir, rel)
        if not os.path.isfile(path):
            continue
        np_ = Parser(open(path, encoding="utf-8").read())
        nitems, _ = np_.parse_file()
        atoms = atoms_of(np_, nitems, True, heads, glue, rep, rel)
        for a in atoms:
            label, key, text, vis = a
            if rel == "%s.rs" % HUB and key in mod_keys and text.strip() == key + ";":
                glue.append("%s: `%s;`" % (rel, key))
                continue
            if rel == "%s.rs" % HUB and key in reexport_keys and text.strip().endswith(key):
                glue.append("%s: `%s`" % (rel, text.strip()))
                continue
            if rel == "%s.rs" % HUB and key.startswith("use super::{") and sp.super_names and key == (
                "use super::{%s};" % ", ".join(lex_ident_sorted(sp.super_names))
            ):
                glue.append("%s: `%s` (paths `super::x` the moved code uses)" % (rel, key))
                continue
            if rel != "%s.rs" % HUB and key == "use super::*;" and text.strip() == "use super::*;":
                glue.append("%s: `use super::*;`" % rel)
                continue
            new_atoms.append(a)

    from collections import Counter, defaultdict

    cb = Counter(t for _, _, t, _ in base_atoms)
    cn = Counter(t for _, _, t, _ in new_atoms)
    missing = cb - cn
    extra = cn - cb
    visb = defaultdict(list)
    visn = defaultdict(list)
    keyof = {}
    for _, k, t, v in base_atoms:
        visb[t].append(v or "(private)")
        keyof[t] = k
    where = {}
    for lab, k, t, v in new_atoms:
        visn[t].append(v or "(private)")
        where[t] = lab
    changes = []
    for t in cb & cn:
        if sorted(visb[t]) != sorted(visn[t]):
            changes.append((keyof[t], ",".join(sorted(visb[t])), ",".join(sorted(visn[t])), where.get(t)))
    print("  base atoms: %d; atoms on disk: %d (glue excluded)" % (sum(cb.values()), sum(cn.values())))
    print("  identical text: %d; visibility only: %d" % (sum((cb & cn).values()) - len(changes), len(changes)))
    for k, a, b, w in sorted(changes):
        print("    visibility  %-45s %s -> %s  (%s)" % (k, a, b, w))
    for t, c in missing.items():
        ok = False
        print("  MISSING on disk (%dx): %s" % (c, keyof.get(t, t[:80])))
    for t, c in extra.items():
        ok = False
        print("  EXTRA on disk (%dx): %s" % (c, t.split("\n")[0][:100]))
    hb = set(heads_b)
    for h in heads:
        if h not in hb:
            ok = False
            print("  NEW container header: %r" % h)
    print("  container headers: base %d, on disk %d (split blocks repeat their header)" % (len(heads_b), len(heads)))
    for k in sorted(set(rep_b) | set(rep)):
        print("  replicated member %s: base %d, on disk %d" % (k, rep_b.get(k, 0), rep.get(k, 0)))
    print("  glue (%d):" % len(glue))
    for g in glue:
        print("    " + g)
    print("RESULT: %s" % ("OK, moves only" if ok else "FAILED"))
    return 0 if ok else 1


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def report(sp):
    for w in sp.warnings:
        print("warning: " + w, file=sys.stderr)
    for n in sp.notes:
        print("note: " + n, file=sys.stderr)
    for k, a, b in sp.vis_changes:
        print("visibility: %s: %s -> %s" % (k, a, b), file=sys.stderr)


def cmd_split(args):
    src_path = args[0]
    out_dir = None
    if "--out" in args:
        out_dir = args[args.index("--out") + 1]
    default_dir = os.path.dirname(os.path.abspath(src_path))
    if out_dir is None:
        out_dir = default_dir
    try:
        sp = Split(src_path)
        files = sp.run()
    except ScanError as e:
        print("refusing: %s does not parse into items: %s" % (src_path, e), file=sys.stderr)
        return 2
    for rel, text in files.items():
        path = os.path.join(out_dir, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
    hub_dir = os.path.join(out_dir, HUB)
    for f in sorted(os.listdir(hub_dir)):
        if "%s/%s" % (HUB, f) not in files:
            print("warning: %s/%s was not made by this run (stale?)" % (hub_dir, f), file=sys.stderr)
    for f in sibling_files(out_dir):
        old = open(f, encoding="utf-8").read()
        new, n = rename_in(old, "index_impl", HUB)
        if n:
            with open(f, "w", encoding="utf-8") as fh:
                fh.write(new)
            print("renamed index_impl -> %s in %s (%d)" % (HUB, f, n), file=sys.stderr)
    target = os.path.join(out_dir, "index_impl.rs")
    if os.path.abspath(src_path) == os.path.abspath(target):
        os.remove(target)
        print("removed %s" % target, file=sys.stderr)
    report(sp)
    for rel in sorted(files):
        print("%6d %s" % (files[rel].count("\n"), os.path.join(out_dir, rel)))
    return 0


def cmd_verify(args):
    base = args[0]
    out_dir = "index/src/db_diesel"
    if "--out" in args:
        out_dir = args[args.index("--out") + 1]
    try:
        return verify(base, out_dir)
    except ScanError as e:
        print("refusing: %s" % e, file=sys.stderr)
        return 2


def cmd_list(args):
    try:
        p = Parser(open(args[0], encoding="utf-8").read())
        items, _ = p.parse_file()
    except ScanError as e:
        print("refusing: %s" % e, file=sys.stderr)
        return 2
    for it in items:
        a, b = p.line(it.code_start), p.line(it.end)
        key = it.key
        mod = "(hub: use)" if it.kind == "use" else ("(split)" if key in SPLIT else PLACE.get(key, "?"))
        print("%5d %5d %5d  %-10s %s" % (a, b, b - a + 1, mod, key))
        if key in SPLIT and it.members is not None:
            for m in it.members:
                mk = member_key(SPLIT[key], m)
                a, b = p.line(m.code_start), p.line(m.end)
                mm = "(each)" if mk in REPLICATE else PLACE.get(mk, "?")
                print("%5d %5d %5d    %-10s %s" % (a, b, b - a + 1, mm, mk))
    return 0


def main(argv):
    if len(argv) < 2 or argv[0] not in ("split", "verify", "list"):
        print(__doc__)
        return 2
    return {"split": cmd_split, "verify": cmd_verify, "list": cmd_list}[argv[0]](argv[1:])


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
