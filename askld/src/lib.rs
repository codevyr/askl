pub mod auth;
pub mod cfg;
pub mod command;
pub mod diagnostic;
pub mod execution_context;
pub mod execution_state;
pub mod explain;
pub mod group;
pub mod hierarchy;
pub mod index_store;
pub mod language;
pub mod line_index;
pub mod name_pattern;
pub mod offset_range;
pub mod parser;
pub mod parser_context;
pub mod plan;
pub mod proto;
pub mod relationship;
pub mod scope;
pub mod span;
pub mod statement;
pub mod test_support;
pub mod tracing_instrumentation;
pub mod verb;

#[cfg(test)]
mod adversarial_test;
#[cfg(test)]
mod all_tests;
#[cfg(test)]
mod body_rule_test;
#[cfg(test)]
mod child_word_test;
#[cfg(test)]
mod compiled_notices_test;
#[cfg(test)]
mod compound_test;
#[cfg(test)]
mod context_line_test;
#[cfg(test)]
mod dependency_test;
#[cfg(test)]
mod derive_outcome_test;
#[cfg(test)]
mod drawn_word_test;
#[cfg(test)]
mod edges_among_shown_test;
#[cfg(test)]
mod empty_core_test;
#[cfg(test)]
mod eph_placement_test;
#[cfg(test)]
mod explain_test;
#[cfg(test)]
mod found_nothing_test;
#[cfg(test)]
mod golden;
#[cfg(test)]
mod hiding_notice_test;
#[cfg(test)]
mod hiding_order_test;
#[cfg(test)]
mod kept_comments_test;
#[cfg(test)]
mod label_order_test;
#[cfg(test)]
mod leftover_wordings_test;
#[cfg(test)]
mod listing_exclusion_test;
#[cfg(test)]
mod listing_mode_test;
#[cfg(test)]
mod lower_bound_text_test;
#[cfg(test)]
mod mark_note_test;
#[cfg(test)]
mod no_container_test;
#[cfg(test)]
mod no_not_tested_test;
#[cfg(test)]
mod no_notice_test;
#[cfg(test)]
mod no_read_test;
#[cfg(test)]
mod no_word_test;
#[cfg(test)]
mod not_asked_test;
#[cfg(test)]
mod nothing_carries_test;
#[cfg(test)]
mod offered_text_test;
#[cfg(test)]
mod one_expression_test;
#[cfg(test)]
mod pair_test;
#[cfg(test)]
mod parser_test;
#[cfg(test)]
mod positions_test;
#[cfg(test)]
mod reference_answer;
#[cfg(test)]
mod removed_words_test;
#[cfg(test)]
mod required_test;
#[cfg(test)]
mod set_steps_test;
#[cfg(test)]
mod set_words_test;
#[cfg(test)]
mod sources_test;
#[cfg(test)]
mod sql_trace_test;
#[cfg(test)]
mod statement_name_test;
#[cfg(test)]
mod test_util;
#[cfg(test)]
mod timeout_test;
#[cfg(test)]
mod tree_browser_test;
#[cfg(test)]
mod type_filter_test;
#[cfg(test)]
mod unhide_test;
#[cfg(test)]
mod word_list_test;
