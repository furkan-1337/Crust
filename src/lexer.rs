use crate::span::{Diagnostic, Span};
use crate::token::{FloatSuffix, IntSuffix, InterpLexPart, Token, TokenKind};

pub fn lex(source: &str) -> Result<Vec<Token>, Diagnostic> {
    lex_with_file_id(source, 0)
}

pub fn lex_with_file_id(source: &str, file_id: u16) -> Result<Vec<Token>, Diagnostic> {
    Lexer::new(source, file_id, 0, 1, 1).tokenize()
}

struct Lexer<'a> {
    source: &'a str,
    file_id: u16,
    pos: usize,
    base_offset: usize,
    line: usize,
    col: usize,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str, file_id: u16, base_offset: usize, line: usize, col: usize) -> Self {
        Self {
            source,
            file_id,
            pos: 0,
            base_offset,
            line,
            col,
        }
    }

    fn abs_pos(&self) -> usize {
        self.base_offset + self.pos
    }

    fn span(&self, start: usize, end: usize, line: usize, col: usize) -> Span {
        Span::new(start, end, line, col).with_file_id(self.file_id)
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.source.len()
    }

    fn peek(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn peek_next(&self) -> Option<char> {
        let mut iter = self.source[self.pos..].chars();
        iter.next();
        iter.next()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn match_char(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn skip_trivia(&mut self) -> Result<(), Diagnostic> {
        loop {
            while let Some(ch) = self.peek() {
                if ch.is_whitespace() {
                    self.advance();
                } else {
                    break;
                }
            }

            if self.peek() == Some('/') && self.peek_next() == Some('/') {
                while let Some(ch) = self.peek() {
                    if ch == '\n' {
                        break;
                    }
                    self.advance();
                }
                continue;
            }

            if self.peek() == Some('/') && self.peek_next() == Some('*') {
                let start = self.abs_pos();
                let line = self.line;
                let col = self.col;
                self.advance(); // /
                self.advance(); // *
                let mut closed = false;
                while !self.is_eof() {
                    if self.peek() == Some('*') && self.peek_next() == Some('/') {
                        self.advance();
                        self.advance();
                        closed = true;
                        break;
                    }
                    self.advance();
                }
                if !closed {
                    return Err(Diagnostic::new(
                        "lex",
                        "unterminated block comment",
                        self.span(start, self.abs_pos(), line, col),
                    ));
                }
                continue;
            }

            break;
        }
        Ok(())
    }

    fn tokenize(mut self) -> Result<Vec<Token>, Diagnostic> {
        let mut tokens = Vec::new();

        loop {
            self.skip_trivia()?;
            if self.is_eof() {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    lexeme: String::new(),
                    span: self.span(self.abs_pos(), self.abs_pos(), self.line, self.col),
                });
                break;
            }

            let start_rel = self.pos;
            let start = self.abs_pos();
            let line = self.line;
            let col = self.col;
            let ch = self.advance().unwrap();

            let kind = match ch {
                '(' => TokenKind::LParen,
                ')' => TokenKind::RParen,
                '{' => TokenKind::LBrace,
                '}' => TokenKind::RBrace,
                '[' => TokenKind::LBracket,
                ']' => TokenKind::RBracket,
                ';' => TokenKind::Semicolon,
                ':' => TokenKind::Colon,
                ',' => TokenKind::Comma,
                '.' => {
                    if self.peek() == Some('.') && self.peek_next() == Some('.') {
                        self.advance();
                        self.advance();
                        TokenKind::Ellipsis
                    } else {
                        TokenKind::Dot
                    }
                }
                '~' => TokenKind::Tilde,
                '?' => {
                    if self.match_char('.') {
                        TokenKind::QuestionDot
                    } else if self.match_char('?') {
                        TokenKind::QuestionQuestion
                    } else {
                        TokenKind::Question
                    }
                }
                '+' => {
                    if self.match_char('+') {
                        TokenKind::PlusPlus
                    } else if self.match_char('=') {
                        TokenKind::PlusEq
                    } else {
                        TokenKind::Plus
                    }
                }
                '-' => {
                    if self.match_char('-') {
                        TokenKind::MinusMinus
                    } else if self.match_char('=') {
                        TokenKind::MinusEq
                    } else {
                        TokenKind::Minus
                    }
                }
                '*' => {
                    if self.match_char('=') {
                        TokenKind::StarEq
                    } else {
                        TokenKind::Star
                    }
                }
                '/' => {
                    if self.match_char('=') {
                        TokenKind::SlashEq
                    } else {
                        TokenKind::Slash
                    }
                }
                '%' => {
                    if self.match_char('=') {
                        TokenKind::PercentEq
                    } else {
                        TokenKind::Percent
                    }
                }
                '=' => {
                    if self.match_char('=') {
                        TokenKind::EqEq
                    } else if self.match_char('>') {
                        TokenKind::FatArrow
                    } else {
                        TokenKind::Eq
                    }
                }
                '!' => {
                    if self.match_char('=') {
                        TokenKind::BangEq
                    } else {
                        TokenKind::Bang
                    }
                }
                '<' => {
                    if self.match_char('<') {
                        if self.match_char('=') {
                            TokenKind::ShlEq
                        } else {
                            TokenKind::Shl
                        }
                    } else if self.match_char('=') {
                        TokenKind::LtEq
                    } else {
                        TokenKind::Lt
                    }
                }
                '>' => {
                    if self.match_char('>') {
                        if self.match_char('=') {
                            TokenKind::ShrEq
                        } else {
                            TokenKind::Shr
                        }
                    } else if self.match_char('=') {
                        TokenKind::GtEq
                    } else {
                        TokenKind::Gt
                    }
                }
                '&' => {
                    if self.match_char('&') {
                        TokenKind::AndAnd
                    } else if self.match_char('=') {
                        TokenKind::AmpEq
                    } else {
                        TokenKind::Amp
                    }
                }
                '|' => {
                    if self.match_char('|') {
                        TokenKind::OrOr
                    } else if self.match_char('=') {
                        TokenKind::PipeEq
                    } else {
                        TokenKind::Pipe
                    }
                }
                '^' => {
                    if self.match_char('=') {
                        TokenKind::CaretEq
                    } else {
                        TokenKind::Caret
                    }
                }
                '$' if self.peek() == Some('"') => {
                    self.advance(); // "
                    self.lex_interpolated_string(start, line, col)?
                }
                '"' => self.lex_string(start, line, col)?,
                c if c.is_ascii_digit() => self.lex_number(start_rel, start, line, col)?,
                c if is_ident_start(c) => self.lex_ident(start_rel),
                other => {
                    return Err(Diagnostic::new(
                        "lex",
                        format!("unexpected character '{}'", other),
                        self.span(start, self.abs_pos(), line, col),
                    ));
                }
            };

            let lexeme = self.source[start_rel..self.pos].to_string();
            tokens.push(Token {
                kind,
                lexeme,
                span: self.span(start, self.abs_pos(), line, col),
            });
        }

        Ok(tokens)
    }

    fn lex_escape(&mut self, start: usize, line: usize, col: usize) -> Result<char, Diagnostic> {
        let esc_pos = self.abs_pos();
        let esc_line = self.line;
        let esc_col = self.col;
        let Some(esc) = self.advance() else {
            return Err(Diagnostic::new(
                "lex",
                "unterminated string escape",
                self.span(start, self.abs_pos(), line, col),
            ));
        };
        match esc {
            'n' => Ok('\n'),
            'r' => Ok('\r'),
            't' => Ok('\t'),
            '\\' => Ok('\\'),
            '"' => Ok('"'),
            '0' => Ok('\0'),
            other => Err(Diagnostic::new(
                "lex",
                format!("unknown escape sequence '\\{}'", other),
                self.span(esc_pos, self.abs_pos(), esc_line, esc_col),
            )),
        }
    }

    fn lex_string(&mut self, start: usize, line: usize, col: usize) -> Result<TokenKind, Diagnostic> {
        let mut value = String::new();
        while let Some(ch) = self.peek() {
            if ch == '"' {
                self.advance();
                return Ok(TokenKind::StringLit(value));
            }
            if ch == '\n' {
                return Err(Diagnostic::new(
                    "lex",
                    "unterminated string literal",
                    self.span(start, self.abs_pos(), line, col),
                ));
            }
            if ch == '\\' {
                self.advance();
                value.push(self.lex_escape(start, line, col)?);
            } else {
                self.advance();
                value.push(ch);
            }
        }

        Err(Diagnostic::new(
            "lex",
            "unterminated string literal",
            self.span(start, self.abs_pos(), line, col),
        ))
    }

    fn lex_interpolated_string(
        &mut self,
        start: usize,
        line: usize,
        col: usize,
    ) -> Result<TokenKind, Diagnostic> {
        let mut parts: Vec<InterpLexPart> = Vec::new();
        let mut lit = String::new();

        while let Some(ch) = self.peek() {
            if ch == '"' {
                self.advance();
                if !lit.is_empty() {
                    parts.push(InterpLexPart::Literal(lit));
                }
                return Ok(TokenKind::InterpolatedString(parts));
            }
            if ch == '\n' {
                return Err(Diagnostic::new(
                    "lex",
                    "unterminated interpolated string literal",
                    self.span(start, self.abs_pos(), line, col),
                ));
            }
            if ch == '\\' {
                self.advance();
                lit.push(self.lex_escape(start, line, col)?);
                continue;
            }
            if ch == '{' {
                self.advance();
                if self.match_char('{') {
                    lit.push('{');
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(InterpLexPart::Literal(std::mem::take(&mut lit)));
                }
                let expr_rel_start = self.pos;
                let expr_abs_start = self.abs_pos();
                let expr_line = self.line;
                let expr_col = self.col;

                let expr_rel_end = self.scan_interp_expr_end(expr_abs_start, expr_line, expr_col)?;
                let expr_src = &self.source[expr_rel_start..expr_rel_end];
                let inner_tokens =
                    Lexer::new(expr_src, self.file_id, expr_abs_start, expr_line, expr_col)
                        .tokenize()?;
                if inner_tokens.len() <= 1 {
                    return Err(Diagnostic::new(
                        "lex",
                        "empty interpolation expression",
                        self.span(expr_abs_start, self.abs_pos(), expr_line, expr_col),
                    ));
                }
                parts.push(InterpLexPart::Expr(inner_tokens));
                continue;
            }
            if ch == '}' {
                self.advance();
                if self.match_char('}') {
                    lit.push('}');
                    continue;
                }
                return Err(Diagnostic::new(
                    "lex",
                    "unescaped '}' in interpolated string (use '}}' for a literal brace)",
                    self.span(self.abs_pos() - 1, self.abs_pos(), self.line, self.col - 1),
                ));
            }

            self.advance();
            lit.push(ch);
        }

        Err(Diagnostic::new(
            "lex",
            "unterminated interpolated string literal",
            self.span(start, self.abs_pos(), line, col),
        ))
    }

    fn scan_interp_expr_end(
        &mut self,
        start: usize,
        line: usize,
        col: usize,
    ) -> Result<usize, Diagnostic> {
        let mut depth = 1usize;
        while let Some(ch) = self.peek() {
            if ch == '{' {
                depth += 1;
                self.advance();
            } else if ch == '}' {
                depth -= 1;
                let end_pos = self.pos;
                self.advance();
                if depth == 0 {
                    return Ok(end_pos);
                }
            } else if ch == '$' && self.peek_next() == Some('"') {
                let s_pos = self.abs_pos();
                let s_line = self.line;
                let s_col = self.col;
                self.advance();
                self.advance();
                let _ = self.lex_interpolated_string(s_pos, s_line, s_col)?;
            } else if ch == '"' {
                let s_pos = self.abs_pos();
                let s_line = self.line;
                let s_col = self.col;
                self.advance();
                let _ = self.lex_string(s_pos, s_line, s_col)?;
            } else if ch == '/' && self.peek_next() == Some('/') {
                while let Some(c) = self.peek() {
                    if c == '\n' {
                        break;
                    }
                    self.advance();
                }
            } else if ch == '/' && self.peek_next() == Some('*') {
                self.advance();
                self.advance();
                while !self.is_eof() {
                    if self.peek() == Some('*') && self.peek_next() == Some('/') {
                        self.advance();
                        self.advance();
                        break;
                    }
                    self.advance();
                }
            } else {
                self.advance();
            }
        }

        Err(Diagnostic::new(
            "lex",
            "unterminated '{' in interpolated string",
            self.span(start, self.abs_pos(), line, col),
        ))
    }

    fn lex_int_suffix(&mut self) -> IntSuffix {
        match self.peek() {
            Some('u' | 'U') => {
                self.advance();
                if matches!(self.peek(), Some('l' | 'L')) {
                    self.advance();
                    IntSuffix::UL
                } else {
                    IntSuffix::U
                }
            }
            Some('l' | 'L') => {
                self.advance();
                if matches!(self.peek(), Some('u' | 'U')) {
                    self.advance();
                    IntSuffix::UL
                } else {
                    IntSuffix::L
                }
            }
            _ => IntSuffix::None,
        }
    }

    fn lex_number(
        &mut self,
        start_rel: usize,
        start: usize,
        line: usize,
        col: usize,
    ) -> Result<TokenKind, Diagnostic> {
        let first_char = self.source[start_rel..].chars().next().unwrap_or('0');
        if first_char == '0' && matches!(self.peek(), Some('x' | 'X' | 'b' | 'B')) {
            let radix_char = self.advance().unwrap_or('x');
            let is_hex = matches!(radix_char, 'x' | 'X');
            let radix = if is_hex { 16 } else { 2 };
            let mut digits = String::new();
            while let Some(c) = self.peek() {
                let valid = if is_hex {
                    c.is_ascii_hexdigit()
                } else {
                    c == '0' || c == '1'
                };
                if valid {
                    digits.push(c);
                    self.advance();
                } else if c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
            if digits.is_empty() {
                return Err(Diagnostic::new(
                    "lex",
                    format!(
                        "empty {} integer literal",
                        if is_hex { "hexadecimal" } else { "binary" }
                    ),
                    self.span(start, self.abs_pos(), line, col),
                ));
            }
            let suffix = self.lex_int_suffix();
            if self.peek().is_some_and(is_ident_continue) {
                return Err(Diagnostic::new(
                    "lex",
                    "invalid integer literal suffix",
                    self.span(start, self.abs_pos(), line, col),
                ));
            }
            let val = u64::from_str_radix(&digits, radix).map_err(|_| {
                Diagnostic::new(
                    "lex",
                    format!("integer literal '{}' out of u64 range", &self.source[start_rel..self.pos]),
                    self.span(start, self.abs_pos(), line, col),
                )
            })?;
            return Ok(TokenKind::IntLit(val, suffix));
        }

        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || c == '_' {
                self.advance();
            } else {
                break;
            }
        }

        let mut is_float = false;
        if self.peek() == Some('.') && self.peek_next().is_some_and(|c| c.is_ascii_digit()) {
            is_float = true;
            self.advance(); // .
            while let Some(c) = self.peek() {
                if c.is_ascii_digit() || c == '_' {
                    self.advance();
                } else {
                    break;
                }
            }
        }

        if matches!(self.peek(), Some('e' | 'E')) {
            let has_exp = self.peek_next().is_some_and(|c| c.is_ascii_digit())
                || matches!(self.peek_next(), Some('+' | '-'));
            if has_exp {
                is_float = true;
                self.advance(); // e/E
                if matches!(self.peek(), Some('+' | '-')) {
                    self.advance();
                }
                let mut exp_digits = 0usize;
                while let Some(c) = self.peek() {
                    if c.is_ascii_digit() {
                        exp_digits += 1;
                        self.advance();
                    } else if c == '_' {
                        self.advance();
                    } else {
                        break;
                    }
                }
                if exp_digits == 0 {
                    return Err(Diagnostic::new(
                        "lex",
                        "expected exponent digits in float literal",
                        self.span(start, self.abs_pos(), line, col),
                    ));
                }
            }
        }

        let num_end = self.pos;
        let float_suffix = match self.peek() {
            Some('f' | 'F') => {
                self.advance();
                is_float = true;
                FloatSuffix::F
            }
            Some('d' | 'D') => {
                self.advance();
                is_float = true;
                FloatSuffix::D
            }
            _ => FloatSuffix::None,
        };

        let clean: String = self.source[start_rel..num_end]
            .chars()
            .filter(|&c| c != '_')
            .collect();

        if is_float {
            if self.peek().is_some_and(is_ident_continue) {
                return Err(Diagnostic::new(
                    "lex",
                    "invalid float literal suffix",
                    self.span(start, self.abs_pos(), line, col),
                ));
            }
            let val: f64 = clean.parse().map_err(|_| {
                Diagnostic::new(
                    "lex",
                    format!("invalid float literal '{}'", &self.source[start_rel..self.pos]),
                    self.span(start, self.abs_pos(), line, col),
                )
            })?;
            Ok(TokenKind::FloatLit(val, float_suffix))
        } else {
            let suffix = self.lex_int_suffix();
            if self.peek().is_some_and(is_ident_continue) {
                return Err(Diagnostic::new(
                    "lex",
                    "invalid integer literal suffix",
                    self.span(start, self.abs_pos(), line, col),
                ));
            }
            let val: u64 = clean.parse().map_err(|_| {
                Diagnostic::new(
                    "lex",
                    format!("integer literal '{}' out of u64 range", &self.source[start_rel..self.pos]),
                    self.span(start, self.abs_pos(), line, col),
                )
            })?;
            Ok(TokenKind::IntLit(val, suffix))
        }
    }

    fn lex_ident(&mut self, start_rel: usize) -> TokenKind {
        while let Some(c) = self.peek() {
            if is_ident_continue(c) {
                self.advance();
            } else {
                break;
            }
        }
        let text = &self.source[start_rel..self.pos];
        TokenKind::keyword(text).unwrap_or_else(|| TokenKind::Ident(text.to_string()))
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
