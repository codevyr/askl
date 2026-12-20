use core::fmt;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Span {
    input: Arc<String>,
    start: usize,
    end: usize,
}

impl Span {
    /// The words a pest pair covers, without the blanks pest takes in
    /// around them ([`Self::trimmed`]).
    pub fn from_pest(span: pest::Span<'_>, input: Arc<String>) -> Self {
        Self {
            input,
            start: span.start(),
            end: span.end(),
        }
        .trimmed()
    }

    /// THE RANGE OF WRITTEN WORDS: first written character to last, no
    /// blank around it.  A pair pest builds for a rule that ends in an
    /// optional or repeated part (`func` with no arguments, a term no
    /// operator follows) runs on over the blanks after it, which are no part
    /// of what was written; every span made from a pair is cut to its words,
    /// so a message and a node's statement stand at the same characters.
    /// A span of blanks only stays where it is, empty.
    pub fn trimmed(self) -> Self {
        let (start, end) = written_bounds(&self.input, self.start, self.end);
        Self {
            input: self.input,
            start,
            end,
        }
    }

    pub fn entire(input: Arc<String>) -> Self {
        let len = input.len();
        Self {
            input,
            start: 0,
            end: len,
        }
    }

    pub fn synthetic(text: impl Into<String>) -> Self {
        let input = Arc::new(text.into());
        let len = input.len();
        Self {
            input,
            start: 0,
            end: len,
        }
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn end(&self) -> usize {
        self.end
    }

    pub fn as_pest_span(&self) -> pest::Span<'_> {
        pest::Span::new(&self.input, self.start, self.end).expect("valid span")
    }

    pub fn input(&self) -> Arc<String> {
        self.input.clone()
    }

    /// The source text this span covers.
    pub fn as_str(&self) -> &str {
        &self.input[self.start..self.end]
    }

    /// The line the span starts on, at its first written character (a
    /// span not made from a pair may start with blanks).
    pub fn line(&self) -> usize {
        let text = self.as_str();
        let blanks = text.len() - text.trim_start().len();
        let at = (self.start() + blanks).min(self.end());
        self.sub_span(at, at)
            .as_pest_span()
            .start_pos()
            .line_col()
            .0
    }

    /// The full source line containing the span's start.
    pub fn line_text(&self) -> &str {
        let line_start = self.input[..self.start]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let line_end = self.input[self.start..]
            .find('\n')
            .map(|i| self.start + i)
            .unwrap_or(self.input.len());
        &self.input[line_start..line_end]
    }

    pub fn sub_span(&self, start: usize, end: usize) -> Self {
        Self {
            input: self.input.clone(),
            start,
            end,
        }
    }
}

/// `start..end` of `input` cut to its written characters ([`Span::trimmed`]).
fn written_bounds(input: &str, start: usize, end: usize) -> (usize, usize) {
    let text = &input[start..end];
    let from = start + (text.len() - text.trim_start().len());
    let to = (end - (text.len() - text.trim_end().len())).max(from);
    (from, to)
}

/// The words a pest pair covers, without the blanks pest takes in around
/// them: where a refusal built straight from a pair stands
/// ([`Span::trimmed`]).
pub fn written(span: pest::Span<'_>) -> pest::Span<'_> {
    let (start, end) = written_bounds(span.get_input(), span.start(), span.end());
    pest::Span::new(span.get_input(), start, end).expect("within the pair")
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let pest_span = self.as_pest_span();
        let (start_line, start_col) = pest_span.start_pos().line_col();
        let (end_line, end_col) = pest_span.end_pos().line_col();
        if start_line == end_line {
            write!(f, "Line {}:{}-{}", start_line, start_col, end_col)
        } else {
            write!(
                f,
                "Line {}:{} to Line {}:{}",
                start_line, start_col, end_line, end_col
            )
        }
    }
}
