//! The hand-built SQL of the reads, one module per relation.
//!
//! EACH RELATION HAS ONE MODULE OF READS.  A relation is what a read walks:
//!
//! - [`references_to`]: who refers to these symbols -- the references to the
//!   symbols of a set of instances, and the declarations they sit in;
//! - [`references_in`]: what these instances refer to -- the references that
//!   sit in a set of instances, and the symbols they name;
//! - [`containment`]: what contains, or is contained by, these instances, by
//!   the depth-first numbering.
//!
//! The reads stay hand-built variants, readable as SQL: they differ in
//! projection and in which side the planner may start from, and those
//! differences are measured (`+ 0`, `LATERAL … LIMIT 1`, MATERIALIZED).  So
//! each module holds its relation's variants side by side, says in its doc
//! what each is for and the hint it carries, and has an agreement test: on
//! one fixture database every variant answers the same rows for the same
//! input wherever their domains overlap, so a variant that silently
//! disagrees with its siblings fails a test.
//!
//! What the variants repeat is three fragments, each written once in
//! [`super::fragments`]: they are shared across the relations (the
//! containment test is also how a reference belongs to a declaration; the
//! declaration a reference sits in is read by both reference relations; the
//! symbols of a set are the target of references to it and the scope of
//! references in another).  A test (`spelled_once`) fails if one is spelled
//! out again outside its helper and an explicit allow-list.
//!
//! The text of a variant is part of the SQL-cache key and of the plan; the
//! golden files (`askld/golden/sql.dict`) are the proof that a move did not
//! change it.

pub(crate) mod containment;
pub(crate) mod references_in;
pub(crate) mod references_to;

#[cfg(test)]
pub(crate) mod agreement;
#[cfg(test)]
mod enclosing_by_index;
#[cfg(test)]
mod instances_of_a_symbol_by_index;
#[cfg(test)]
pub(crate) mod layers_named;
#[cfg(test)]
mod partition;
#[cfg(test)]
mod spelled_once;
#[cfg(test)]
mod targets_by_value;

// What the variants are written with, named the way the code moved here from
// `read.rs` and `cte.rs` names it (`super::mixins::…`).
use super::{fragments, mixins, reference_test, relation, AskSide};
