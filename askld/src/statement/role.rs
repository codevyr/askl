//! REQUIRED AND OPTIONAL STATEMENTS, STATED (decision 7; roadmap unit L4;
//! `DECISIONS.md` §1 "Children").
//!
//! The rule, in one place:
//!
//! > **A statement is required when it names a start -- a name, a glob, a
//! > source -- is written with `some`, or lies between two that do; the
//! > required statements of a top-level statement are its core; every other
//! > statement is optional: it shows what its neighbour relates to and never
//! > removes it.**
//!
//! Each part of the rule is one function here, and every place of the engine
//! that tells a required statement from an optional one asks it:
//!
//! - [`names_a_start`]: what the statement's words say.  A name or a glob,
//!   written as a test on the statement (`"main"`, `g"vfs_*"`,
//!   `func("main")`, `"a" and not "b"`) or after a source's `where`; or a
//!   source (`#x`, `search(…)`, `loc(…)`, `layer { }`, `all`).  An `or` names
//!   a start only when every part does (the user, 2026-12-01, "Listing":
//!   `"p" { "x" or macro }` is optional); a name under `not` names nothing
//!   (`{ not "b" }` keeps its literal meaning, an optional statement); a type
//!   word, a project, a package, a relationship word, `hide`, `unhide` and a
//!   label definition (`@x`) name nothing.  Read by [`starts`], by the
//!   top-level refusal ([`super::anchor`]) and by the notices, which describe
//!   how a statement was read: a statement that names nothing is derived
//!   from its neighbour, whatever its role.
//! - [`starts`]: names a start, or is written with `some`
//!   ([`super::ChildKind::Some`]) or `no` ([`super::ChildKind::No`], which
//!   starts its own component only).  What law 8 counts as a terminal.
//! - [`roles`]: the core is every statement that starts and every statement
//!   on a route between two that do ([`super::core::core_roles`], which says
//!   what "between" means once a label use closes a cycle).  The executor
//!   reads the role of each statement ([`super::Role`]): an optional
//!   statement seeds a neighbour with no rows and never narrows one that has
//!   them.
//!
//! A SET EXPRESSION HOLDS A START (`28-lens-d.md` L5, unit ST1a): `union`
//! when every operand does, `minus` when its left side does, `intersect`
//! when either does ([`crate::verb::SetExpression::holds_a_start`]).  `all`
//! in braces is what the parent relates to and holds none, so `{ all minus
//! #x }` is a listing (`DECISIONS.md` §4j working choice 9); every other
//! source names a start.

use super::core::{core_roles, CoreRecord, Role};
use super::ChildKind;
use crate::command::Command;
use crate::verb::{AnchorKind, Verb};

/// Whether one word of a statement names where to start: a source, or a
/// name or a glob as a positive test.
pub(crate) fn word_names_a_start(verb: &dyn Verb) -> bool {
    verb.is_source() || verb.anchor_kind() == Some(AnchorKind::Name) || verb.has_name_constraint()
}

/// Whether the statement's words name a start: a name, a glob, or a source
/// expression that holds one.
pub(crate) fn names_a_start(command: &Command) -> bool {
    let Some(expression) = command.set_expression() else {
        return command
            .all_verbs()
            .any(|verb| word_names_a_start(verb.as_ref()));
    };
    expression.holds_a_start(&|_| true)
        || command
            .all_verbs()
            .any(|verb| !verb.is_source() && word_names_a_start(verb.as_ref()))
}

/// Whether a statement starts something: it names a start, or it is
/// written with `some`.  `names_a_start` is [`names_a_start`] of its
/// command (the statement record holds it, folded once).
///
/// A `no` statement starts too, but only its own component: it and its
/// subtree are resolved by themselves before the parent is tested
/// (`DECISIONS.md` §4j choices 5 and 6), so its line to the parent is no
/// edge of law 8 (the statement records cut it), and it
/// starts nothing for the parent (`super::anchor::tree_names_a_start`).
/// Inside, it is what the statements of its braces are required toward.
pub(crate) fn starts(names_a_start: bool, kind: &ChildKind) -> bool {
    names_a_start || matches!(kind, ChildKind::Some | ChildKind::No)
}

/// Each statement's role, in the order of `records`: every statement that
/// [`starts`] and every one between two that do is required, and they are
/// the core; every other statement is optional.
pub(crate) fn roles(records: &[CoreRecord]) -> Vec<Role> {
    core_roles(records)
}
