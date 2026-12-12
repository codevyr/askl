//! A string a client sent, as the server's log shows it.
//!
//! The log is read by tools that trust its lines (`perf/askl_perf.py` takes
//! a line that starts with the SQL trace tag as the trace module's), and a
//! client string written raw can hold a newline and start a line of its
//! own.  So a client string is logged escaped (`{:?}`: quoted, a newline
//! written `\n`, a control character `\u{..}`) and cut to a bound, never
//! raw.

use std::fmt;

/// The most characters of a client's name (a JSON-RPC method, a tool name)
/// the log shows.
pub const NAME_CHARS: usize = 128;

/// The most characters of a client's query text, or of an error that
/// quotes it, the log shows.
pub const QUERY_CHARS: usize = 4_096;

/// `text` as the log shows it: escaped, at most `max_chars` of it, then how
/// many characters were left out.
pub struct ClientText<'a> {
    text: &'a str,
    max_chars: usize,
}

impl<'a> ClientText<'a> {
    /// A name the client chose: a method, a tool.
    pub fn name(text: &'a str) -> Self {
        Self {
            text,
            max_chars: NAME_CHARS,
        }
    }

    /// A query text, or an error message that quotes one.
    pub fn query(text: &'a str) -> Self {
        Self {
            text,
            max_chars: QUERY_CHARS,
        }
    }
}

impl fmt::Display for ClientText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.text.char_indices().nth(self.max_chars) {
            None => write!(f, "{:?}", self.text),
            Some((cut, _)) => {
                let more = self.text[cut..].chars().count();
                write!(
                    f,
                    "{:?}... ({more} more {})",
                    &self.text[..cut],
                    askld::diagnostic::noun(more, "character", "characters")
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `sql_trace_log.rs` starts each of its lines with.
    const TRACE_TAG: &str = crate::sql_trace_log::LINE_TAG;

    #[test]
    fn a_newline_and_the_trace_tag_stay_on_the_line() {
        let method =
            format!("x\n{TRACE_TAG}{{\"request\":1,\"endpoint\":\"/query\"}}\r\n{TRACE_TAG}{{}}");
        let logged = format!("MCP request: {}", ClientText::name(&method));
        assert_eq!(logged.lines().count(), 1, "{logged}");
        assert!(!logged.contains('\r'), "{logged}");
        assert!(logged.starts_with("MCP request: \"x\\n"), "{logged}");
        assert!(!logged
            .lines()
            .any(|line| line.trim_start().starts_with(TRACE_TAG)));
    }

    #[test]
    fn a_control_character_is_escaped() {
        let logged = ClientText::name("a\u{1b}[2Jb").to_string();
        assert_eq!(logged, "\"a\\u{1b}[2Jb\"");
    }

    #[test]
    fn it_is_cut_to_its_bound_on_a_character_boundary() {
        let long = "é".repeat(NAME_CHARS + 5);
        let logged = ClientText::name(&long).to_string();
        assert_eq!(
            logged,
            format!("{:?}... (5 more characters)", "é".repeat(NAME_CHARS))
        );
        let exact = "a".repeat(NAME_CHARS);
        assert_eq!(ClientText::name(&exact).to_string(), format!("{exact:?}"));
        let query = "q".repeat(QUERY_CHARS + 1);
        assert!(ClientText::query(&query)
            .to_string()
            .ends_with("... (1 more character)"));
    }
}
