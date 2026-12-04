use std::fmt;

/// Source location span (file index + byte offsets + 1-based line/col).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub file_id: u16,
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(start: usize, end: usize, line: usize, col: usize) -> Self {
        Self {
            file_id: 0,
            start,
            end,
            line,
            col,
        }
    }

    pub fn with_file_id(mut self, file_id: u16) -> Self {
        self.file_id = file_id;
        self
    }

    pub fn merge(self, other: Span) -> Span {
        if self.start <= other.start {
            Span {
                file_id: self.file_id,
                start: self.start,
                end: self.end.max(other.end),
                line: self.line,
                col: self.col,
            }
        } else {
            Span {
                file_id: other.file_id,
                start: other.start,
                end: self.end.max(other.end),
                line: other.line,
                col: other.col,
            }
        }
    }
}

/// Structured compiler/lexer/parser/typechecker error diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub phase: &'static str,
    pub message: String,
    pub span: Span,
}

impl Diagnostic {
    pub fn new(phase: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            phase,
            message: message.into(),
            span,
        }
    }

    /// Formats the diagnostic with the offending source line and caret pointer.
    pub fn format(&self, source: &str) -> String {
        let header = format!(
            "error[{}] at {}:{}: {}",
            self.phase, self.span.line, self.span.col, self.message
        );
        self.format_with_header(header, source)
    }

    /// Formats the diagnostic across a table of `(path, source)` files indexed by `span.file_id`.
    pub fn format_in_files(&self, files: &[(String, String)]) -> String {
        if let Some((path, source)) = files.get(self.span.file_id as usize) {
            let header = format!(
                "error[{}] at {}:{}:{}: {}",
                self.phase, path, self.span.line, self.span.col, self.message
            );
            self.format_with_header(header, source)
        } else {
            self.to_string()
        }
    }

    fn format_with_header(&self, mut out: String, source: &str) -> String {
        if self.span.line > 0 {
            if let Some(line_text) = source.lines().nth(self.span.line - 1) {
                let line_num = self.span.line.to_string();
                let pad = " ".repeat(line_num.len());
                let col_idx = self.span.col.saturating_sub(1);
                let line_chars = line_text.chars().count();
                let caret_offset = col_idx.min(line_chars);
                let token_chars = self.span.end.saturating_sub(self.span.start).max(1);
                let max_carets = line_chars.saturating_sub(caret_offset).max(1);
                let caret_len = token_chars.min(max_carets).max(1);

                let prefix_spaces: String = line_text
                    .chars()
                    .take(caret_offset)
                    .map(|c| if c == '\t' { '\t' } else { ' ' })
                    .collect();
                let carets = "^".repeat(caret_len);

                out.push_str(&format!(
                    "\n {} |\n {} | {}\n {} | {}{}",
                    pad, line_num, line_text, pad, prefix_spaces, carets
                ));
            }
        }

        out
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "error[{}] at {}:{}: {}",
            self.phase, self.span.line, self.span.col, self.message
        )
    }
}
