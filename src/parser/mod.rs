use crate::ast::*;
use crate::span::{Diagnostic, Span};
use crate::token::{InterpLexPart, Token, TokenKind};
use crate::types::{OverloadOp, ParamPassMode};

pub fn parse(tokens: &[Token]) -> Result<Program, Diagnostic> {
    let mut parser = Parser::new(tokens, false);
    parser.parse_program()
}

/// Parses REPL input. Returns `(program, trailing_bare_expr)` where `trailing_bare_expr`
/// is `true` when the last top-level item is an expression statement without a trailing `;`.
pub fn parse_repl(tokens: &[Token]) -> Result<(Program, bool), Diagnostic> {
    let mut parser = Parser::new(tokens, true);
    let program = parser.parse_program()?;
    let bare = parser.trailing_bare_expr;
    Ok((program, bare))
}

pub(super) struct Parser {
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) repl_mode: bool,
    pub(super) trailing_bare_expr: bool,
}

mod decls;
mod expr;
mod stmt;
mod types;
use expr::{is_assignable, stmt_span, top_level_span};
impl Parser {
    pub(super) fn new(tokens: &[Token], repl_mode: bool) -> Self {
        Self {
            tokens: tokens.to_vec(),
            pos: 0,
            repl_mode,
            trailing_bare_expr: false,
        }
    }

    pub(super) fn peek(&self) -> &Token {
        self.peek_at(0)
    }

    pub(super) fn peek_at(&self, offset: usize) -> &Token {
        let idx = (self.pos + offset).min(self.tokens.len().saturating_sub(1));
        &self.tokens[idx]
    }

    pub(super) fn is_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    pub(super) fn advance(&mut self) -> &Token {
        let idx = self.pos;
        if !self.is_eof() {
            self.pos += 1;
        }
        &self.tokens[idx]
    }

    pub(super) fn check(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(kind)
    }

    pub(super) fn match_kind(&mut self, kind: TokenKind) -> bool {
        if self.check(&kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn expect(&mut self, kind: TokenKind, expected: &str) -> Result<&Token, Diagnostic> {
        if self.check(&kind) {
            Ok(self.advance())
        } else {
            let tok = self.peek();
            Err(Diagnostic::new(
                "parse",
                format!("expected {}, found '{}'", expected, tok.kind),
                tok.span,
            ))
        }
    }

    pub(super) fn expect_ident(&mut self, what: &str) -> Result<(String, Span), Diagnostic> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Ok((name, tok.span))
            }
            _ => Err(Diagnostic::new(
                "parse",
                format!("expected {}, found '{}'", what, tok.kind),
                tok.span,
            )),
        }
    }

    pub(super) fn is_primitive_type_token(kind: &TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::SByte
                | TokenKind::Byte
                | TokenKind::Short
                | TokenKind::UShort
                | TokenKind::Int
                | TokenKind::UInt
                | TokenKind::Long
                | TokenKind::ULong
                | TokenKind::NInt
                | TokenKind::NUInt
                | TokenKind::Float
                | TokenKind::Double
                | TokenKind::Bool
                | TokenKind::StringKw
        )
    }

    pub(super) fn is_numeric_type_token(kind: &TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::SByte
                | TokenKind::Byte
                | TokenKind::Short
                | TokenKind::UShort
                | TokenKind::Int
                | TokenKind::UInt
                | TokenKind::Long
                | TokenKind::ULong
                | TokenKind::NInt
                | TokenKind::NUInt
                | TokenKind::Float
                | TokenKind::Double
        )
    }

    pub(super) fn expect_gt_in_type(&mut self) -> Result<Span, Diagnostic> {
        if self.check(&TokenKind::Gt) {
            return Ok(self.advance().span);
        }
        if self.check(&TokenKind::Shr) {
            let span = self.tokens[self.pos].span;
            // Split `>>` in place into `>` + `>`, consuming only the first one.
            self.tokens[self.pos].kind = TokenKind::Gt;
            self.tokens[self.pos].lexeme = ">".to_string();
            return Ok(span);
        }
        let tok = self.peek();
        Err(Diagnostic::new(
            "parse",
            format!("expected '>', found '{}'", tok.kind),
            tok.span,
        ))
    }

    pub(super) fn skip_type_suffixes(&self, mut idx: usize) -> usize {
        while idx < self.tokens.len() {
            if matches!(self.tokens[idx].kind, TokenKind::Question) {
                idx += 1;
            } else if idx + 1 < self.tokens.len()
                && matches!(self.tokens[idx].kind, TokenKind::LBracket)
                && matches!(self.tokens[idx + 1].kind, TokenKind::RBracket)
            {
                idx += 2;
            } else {
                break;
            }
        }
        idx
    }

    pub(super) fn skip_type_args(&self, idx: usize) -> Option<usize> {
        let (next, pending_gt) = self.skip_type_args_inner(idx)?;
        if pending_gt == 0 {
            Some(next)
        } else {
            None
        }
    }

    pub(super) fn skip_type_args_inner(&self, mut idx: usize) -> Option<(usize, u8)> {
        if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::Lt) {
            return None;
        }
        idx += 1;
        loop {
            let (next_idx, pending_gt) = self.skip_type_expr_inner(idx)?;
            idx = next_idx;
            if pending_gt > 0 {
                return Some((idx, pending_gt - 1));
            }
            if idx >= self.tokens.len() {
                return None;
            }
            match &self.tokens[idx].kind {
                TokenKind::Comma => idx += 1,
                TokenKind::Gt => return Some((idx + 1, 0)),
                TokenKind::Shr => return Some((idx + 1, 1)),
                _ => return None,
            }
        }
    }

    pub(super) fn skip_type_param_list_ahead(&self, mut idx: usize) -> Option<usize> {
        if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::Lt) {
            return None;
        }
        idx += 1;
        loop {
            if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::Ident(_)) {
                return None;
            }
            idx += 1;
            if idx >= self.tokens.len() {
                return None;
            }
            match &self.tokens[idx].kind {
                TokenKind::Comma => idx += 1,
                TokenKind::Gt => return Some(idx + 1),
                _ => return None,
            }
        }
    }

    /// Scans a full `TypeExpr` (including `A.B`, `<T, U>`, `?`, `[]`) starting at `idx`.
    pub(super) fn skip_type_expr(&self, idx: usize) -> Option<usize> {
        let (next, pending_gt) = self.skip_type_expr_inner(idx)?;
        if pending_gt == 0 {
            Some(next)
        } else {
            None
        }
    }

    pub(super) fn skip_tuple_type_head(&self, mut idx: usize) -> Option<usize> {
        if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::LParen) {
            return None;
        }
        idx += 1;
        let mut count = 0usize;
        loop {
            let (next_idx, pending_gt) = self.skip_type_expr_inner(idx)?;
            if pending_gt != 0 {
                return None;
            }
            idx = next_idx;
            if idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::Ident(_)) {
                idx += 1;
            }
            count += 1;
            if idx >= self.tokens.len() {
                return None;
            }
            match &self.tokens[idx].kind {
                TokenKind::Comma => idx += 1,
                TokenKind::RParen => {
                    idx += 1;
                    break;
                }
                _ => return None,
            }
        }
        if count >= 2 {
            Some(idx)
        } else {
            None
        }
    }

    pub(super) fn skip_deconstruct_parens_ahead(&self, start_idx: usize) -> Option<(usize, usize)> {
        if !matches!(
            self.tokens.get(start_idx).map(|t| &t.kind),
            Some(TokenKind::LParen)
        ) {
            return None;
        }
        let mut idx = start_idx + 1;
        let mut paren_depth = 1i32;
        let mut bracket_depth = 0i32;
        let mut brace_depth = 0i32;
        let mut depth1_commas = 0usize;
        while idx < self.tokens.len() {
            match &self.tokens[idx].kind {
                TokenKind::LParen => paren_depth += 1,
                TokenKind::RParen => {
                    paren_depth -= 1;
                    if paren_depth == 0 {
                        return if bracket_depth == 0 && brace_depth == 0 {
                            Some((idx + 1, depth1_commas))
                        } else {
                            None
                        };
                    }
                }
                TokenKind::LBracket => bracket_depth += 1,
                TokenKind::RBracket => bracket_depth -= 1,
                TokenKind::LBrace => brace_depth += 1,
                TokenKind::RBrace => {
                    if brace_depth == 0 {
                        return None;
                    }
                    brace_depth -= 1;
                }
                TokenKind::Comma if paren_depth == 1 && bracket_depth == 0 && brace_depth == 0 => {
                    depth1_commas += 1;
                }
                TokenKind::FatArrow | TokenKind::Semicolon | TokenKind::Eof => return None,
                _ => {}
            }
            idx += 1;
        }
        None
    }

    pub(super) fn is_deconstruct_stmt_ahead(&self) -> bool {
        let Some((after, commas)) = self.skip_deconstruct_parens_ahead(self.pos) else {
            return false;
        };
        commas >= 1
            && self
                .tokens
                .get(after)
                .is_some_and(|t| matches!(t.kind, TokenKind::Eq))
    }

    pub(super) fn is_foreach_deconstruct_paren_ahead(&self) -> bool {
        let Some((after, commas)) = self.skip_deconstruct_parens_ahead(self.pos) else {
            return false;
        };
        commas >= 1
            && self
                .tokens
                .get(after)
                .is_some_and(|t| matches!(t.kind, TokenKind::In))
    }

    pub(super) fn skip_type_expr_inner(&self, mut idx: usize) -> Option<(usize, u8)> {
        if idx >= self.tokens.len() {
            return None;
        }
        let mut pending_gt = 0u8;
        match &self.tokens[idx].kind {
            k if Self::is_primitive_type_token(k) || matches!(k, TokenKind::Void) => {
                idx += 1;
            }
            TokenKind::LParen => {
                idx = self.skip_tuple_type_head(idx)?;
            }
            TokenKind::Ident(_) => {
                idx += 1;
                while idx + 1 < self.tokens.len()
                    && matches!(self.tokens[idx].kind, TokenKind::Dot)
                    && matches!(self.tokens[idx + 1].kind, TokenKind::Ident(_))
                {
                    idx += 2;
                }
                if idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::Lt) {
                    let (next, rem) = self.skip_type_args_inner(idx)?;
                    idx = next;
                    pending_gt = rem;
                }
            }
            _ => return None,
        }
        if pending_gt == 0 {
            idx = self.skip_type_suffixes(idx);
        }
        Some((idx, pending_gt))
    }

    /// Disambiguates C#-style declarations (`Type name`, `Type<T>?[] name`,
    /// `var name`, `const ...`, `readonly ...`, `weak ...`) from expressions.
    pub(super) fn is_type_decl_ahead(&self) -> bool {
        let mut idx = self.pos;
        let mut saw_decl_modifier = false;
        while idx < self.tokens.len() {
            match self.tokens[idx].kind {
                TokenKind::Const | TokenKind::Readonly | TokenKind::Weak => {
                    saw_decl_modifier = true;
                    idx += 1;
                }
                _ => break,
            }
        }
        if idx >= self.tokens.len() {
            return false;
        }
        // Support inferred `const x = ...;` / `readonly x = ...;` (and let `parse_var_decl` report `'weak'` needing explicit type)
        if saw_decl_modifier
            && matches!(self.tokens[idx].kind, TokenKind::Ident(_))
            && idx + 1 < self.tokens.len()
            && matches!(self.tokens[idx + 1].kind, TokenKind::Eq)
        {
            return true;
        }

        if matches!(self.tokens[idx].kind, TokenKind::Var) {
            return true;
        }

        let Some(after_ty) = self.skip_type_expr(idx) else {
            return false;
        };
        after_ty < self.tokens.len() && matches!(self.tokens[after_ty].kind, TokenKind::Ident(_))
    }

    /// Checks whether a top-level or member declaration is a function/method
    /// (`Type name(...)` or `Type name<T>(...)`) rather than a variable/field.
    pub(super) fn is_func_decl_ahead(&self) -> bool {
        let Some(mut idx) = self.skip_type_expr(self.pos) else {
            return false;
        };
        if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::Ident(_)) {
            return false;
        }
        idx += 1;
        if idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::Lt) {
            let Some(after_tp) = self.skip_type_param_list_ahead(idx) else {
                return false;
            };
            idx = after_tp;
        }
        idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::LParen)
    }

    /// C# ECMA-334 disambiguation for `<TypeArgs>` in postfix expressions.
    pub(super) fn try_scan_expr_type_args(&self, start_idx: usize) -> Option<usize> {
        let after_gt = self.skip_type_args(start_idx)?;
        let next = self.tokens.get(after_gt).map(|t| &t.kind)?;
        if matches!(
            next,
            TokenKind::LParen
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Colon
                | TokenKind::Semicolon
                | TokenKind::Comma
                | TokenKind::Dot
                | TokenKind::Question
                | TokenKind::EqEq
                | TokenKind::BangEq
        ) {
            Some(after_gt)
        } else {
            None
        }
    }

    /// Checks whether current `(` starts a parenthesized lambda `(params) => ...`.
    pub(super) fn is_lambda_paren_ahead(&self) -> bool {
        if !matches!(self.peek().kind, TokenKind::LParen) {
            return false;
        }
        let mut idx = self.pos + 1;
        let mut paren_depth = 1i32;
        while idx < self.tokens.len() {
            match &self.tokens[idx].kind {
                TokenKind::LParen => paren_depth += 1,
                TokenKind::RParen => {
                    paren_depth -= 1;
                    if paren_depth == 0 {
                        return self
                            .tokens
                            .get(idx + 1)
                            .is_some_and(|t| matches!(t.kind, TokenKind::FatArrow));
                    }
                }
                TokenKind::LBrace | TokenKind::RBrace | TokenKind::Semicolon | TokenKind::Eof => {
                    return false;
                }
                _ => {}
            }
            idx += 1;
        }
        false
    }

    pub(super) fn is_lambda_typed_param_ahead(&self) -> bool {
        let Some(after_ty) = self.skip_type_expr(self.pos) else {
            return false;
        };
        after_ty + 1 < self.tokens.len()
            && matches!(self.tokens[after_ty].kind, TokenKind::Ident(_))
            && matches!(
                self.tokens[after_ty + 1].kind,
                TokenKind::Comma | TokenKind::RParen
            )
    }

    /// Disambiguates C-style cast `(Type)expr` from parenthesized expressions `(x) - y`.
    pub(super) fn is_cast_ahead(&self) -> bool {
        if !matches!(self.peek().kind, TokenKind::LParen) {
            return false;
        }
        let is_prim = Self::is_primitive_type_token(&self.peek_at(1).kind);
        let Some(after_ty) = self.skip_type_expr(self.pos + 1) else {
            return false;
        };
        if !matches!(
            self.tokens.get(after_ty).map(|t| &t.kind),
            Some(TokenKind::RParen)
        ) {
            return false;
        }
        let Some(next) = self.tokens.get(after_ty + 1).map(|t| &t.kind) else {
            return false;
        };
        if matches!(next, TokenKind::FatArrow) {
            return false;
        }
        if is_prim {
            matches!(
                next,
                TokenKind::Minus
                    | TokenKind::Plus
                    | TokenKind::Tilde
                    | TokenKind::Bang
                    | TokenKind::LParen
                    | TokenKind::Sizeof
                    | TokenKind::Alignof
                    | TokenKind::Offsetof
                    | TokenKind::SByte
                    | TokenKind::Byte
                    | TokenKind::Short
                    | TokenKind::UShort
                    | TokenKind::Int
                    | TokenKind::UInt
                    | TokenKind::Long
                    | TokenKind::ULong
                    | TokenKind::NInt
                    | TokenKind::NUInt
                    | TokenKind::Float
                    | TokenKind::Double
                    | TokenKind::Bool
                    | TokenKind::Ident(_)
                    | TokenKind::IntLit(_, _)
                    | TokenKind::FloatLit(_, _)
                    | TokenKind::StringLit(_)
                    | TokenKind::InterpolatedString(_)
                    | TokenKind::True
                    | TokenKind::False
                    | TokenKind::Null
                    | TokenKind::New
                    | TokenKind::This
                    | TokenKind::Base
                    | TokenKind::When
                    | TokenKind::Default
                    | TokenKind::PlusPlus
                    | TokenKind::MinusMinus
            )
        } else {
            matches!(
                next,
                TokenKind::Bang
                    | TokenKind::Tilde
                    | TokenKind::LParen
                    | TokenKind::Sizeof
                    | TokenKind::Alignof
                    | TokenKind::Offsetof
                    | TokenKind::Ident(_)
                    | TokenKind::IntLit(_, _)
                    | TokenKind::FloatLit(_, _)
                    | TokenKind::StringLit(_)
                    | TokenKind::InterpolatedString(_)
                    | TokenKind::True
                    | TokenKind::False
                    | TokenKind::Null
                    | TokenKind::New
                    | TokenKind::This
                    | TokenKind::Base
                    | TokenKind::When
                    | TokenKind::Default
            ) || ((Self::is_numeric_type_token(next) || matches!(next, TokenKind::Bool))
                && matches!(
                    self.tokens.get(after_ty + 2).map(|t| &t.kind),
                    Some(TokenKind::Dot)
                ))
        }
    }

    pub(super) fn parse_program(&mut self) -> Result<Program, Diagnostic> {
        let mut items = Vec::new();
        while !self.is_eof() {
            items.push(self.parse_top_level()?);
        }
        Ok(Program { items })
    }

    pub(super) fn looks_like_attr_decl_ahead(&self) -> bool {
        let mut idx = self.pos;
        let mut count = 0usize;
        while idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::LBracket) {
            idx += 1;
            if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::Ident(_)) {
                return false;
            }
            idx += 1;
            if idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::LParen) {
                idx += 1;
                if idx < self.tokens.len() && !matches!(self.tokens[idx].kind, TokenKind::RParen) {
                    loop {
                        if idx >= self.tokens.len()
                            || !matches!(
                                self.tokens[idx].kind,
                                TokenKind::Ident(_) | TokenKind::StringLit(_)
                            )
                        {
                            return false;
                        }
                        idx += 1;
                        if idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::Eq) {
                            idx += 1;
                            if idx >= self.tokens.len()
                                || !matches!(
                                    self.tokens[idx].kind,
                                    TokenKind::Ident(_) | TokenKind::StringLit(_)
                                )
                            {
                                return false;
                            }
                            idx += 1;
                        }
                        if idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::Comma) {
                            idx += 1;
                        } else {
                            break;
                        }
                    }
                }
                if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::RParen) {
                    return false;
                }
                idx += 1;
            }
            if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::RBracket) {
                return false;
            }
            idx += 1;
            count += 1;
        }
        count > 0
            && idx < self.tokens.len()
            && matches!(
                self.tokens[idx].kind,
                TokenKind::Struct
                    | TokenKind::Record
                    | TokenKind::Class
                    | TokenKind::Abstract
                    | TokenKind::Enum
                    | TokenKind::Extern
            )
    }

    pub(super) fn parse_attributes(&mut self) -> Result<Vec<Attribute>, Diagnostic> {
        let mut attrs = Vec::new();
        while self.check(&TokenKind::LBracket) {
            let start = self.advance().span;
            let (name, mut end) = self.expect_ident("attribute name")?;
            let mut args = Vec::new();
            let mut named = Vec::new();
            if self.match_kind(TokenKind::LParen) {
                if !self.check(&TokenKind::RParen) {
                    loop {
                        match self.peek().kind.clone() {
                            TokenKind::Ident(s) => {
                                self.advance();
                                if self.match_kind(TokenKind::Eq) {
                                    let val = match self.peek().kind.clone() {
                                        TokenKind::StringLit(v) | TokenKind::Ident(v) => {
                                            self.advance();
                                            v
                                        }
                                        _ => {
                                            let tok = self.peek();
                                            return Err(Diagnostic::new(
                                                "parse",
                                                format!(
                                                    "expected attribute argument string or identifier after '{} =', found '{}'",
                                                    s, tok.kind
                                                ),
                                                tok.span,
                                            ));
                                        }
                                    };
                                    named.push((s, val));
                                } else {
                                    args.push(s);
                                }
                            }
                            TokenKind::StringLit(s) => {
                                self.advance();
                                if self.check(&TokenKind::Eq) {
                                    return Err(Diagnostic::new(
                                        "parse",
                                        "named attribute argument key must be an identifier, not a string literal",
                                        self.peek().span,
                                    ));
                                }
                                args.push(s);
                            }
                            _ => {
                                let tok = self.peek();
                                return Err(Diagnostic::new(
                                    "parse",
                                    format!(
                                        "expected attribute argument identifier or string, found '{}'",
                                        tok.kind
                                    ),
                                    tok.span,
                                ));
                            }
                        }
                        if !self.match_kind(TokenKind::Comma) {
                            break;
                        }
                    }
                }
                end = self.expect(TokenKind::RParen, "')'")?.span;
            }
            let rbr = self.expect(TokenKind::RBracket, "']'")?.span;
            end = end.merge(rbr);
            attrs.push(Attribute {
                name,
                args,
                named,
                span: start.merge(end),
            });
        }
        Ok(attrs)
    }

    pub(super) fn parse_top_level(&mut self) -> Result<TopLevel, Diagnostic> {
        if self.looks_like_attr_decl_ahead() {
            let attrs = self.parse_attributes()?;
            let first_span = attrs[0].span;
            return match &self.peek().kind {
                TokenKind::Abstract => {
                    let _ = self.advance();
                    let mut cls = self.parse_class_decl(true, attrs)?;
                    cls.span = first_span.merge(cls.span);
                    Ok(TopLevel::Class(cls))
                }
                TokenKind::Class => {
                    let mut cls = self.parse_class_decl(false, attrs)?;
                    cls.span = first_span.merge(cls.span);
                    Ok(TopLevel::Class(cls))
                }
                TokenKind::Struct => {
                    let mut st = self.parse_struct_decl(attrs)?;
                    st.span = first_span.merge(st.span);
                    Ok(TopLevel::Struct(st))
                }
                TokenKind::Record => {
                    let mut rec = self.parse_record_decl(attrs)?;
                    rec.span = first_span.merge(rec.span);
                    Ok(TopLevel::Struct(rec))
                }
                TokenKind::Enum => {
                    let mut en = self.parse_enum_decl(attrs)?;
                    en.span = first_span.merge(en.span);
                    Ok(TopLevel::Enum(en))
                }
                TokenKind::Extern => {
                    let mut ext = self.parse_extern_decl(attrs)?;
                    ext.span = first_span.merge(ext.span);
                    Ok(TopLevel::Extern(ext))
                }
                _ => Err(Diagnostic::new(
                    "parse",
                    "attributes are only allowed on class, struct, record, enum, or extern declarations",
                    self.peek().span,
                )),
            };
        }

        match &self.peek().kind {
            TokenKind::Using if self.is_using_stmt_ahead() => {
                Ok(TopLevel::Stmt(self.parse_using_stmt()?))
            }
            TokenKind::Using => Ok(TopLevel::Using(self.parse_using_decl()?)),
            TokenKind::Namespace => Ok(TopLevel::Namespace(self.parse_namespace_decl()?)),
            TokenKind::Abstract => {
                let abs_span = self.advance().span;
                let mut cls = self.parse_class_decl(true, Vec::new())?;
                cls.span = abs_span.merge(cls.span);
                Ok(TopLevel::Class(cls))
            }
            TokenKind::Class => Ok(TopLevel::Class(self.parse_class_decl(false, Vec::new())?)),
            TokenKind::Struct => Ok(TopLevel::Struct(self.parse_struct_decl(Vec::new())?)),
            TokenKind::Record => Ok(TopLevel::Struct(self.parse_record_decl(Vec::new())?)),
            TokenKind::Enum => Ok(TopLevel::Enum(self.parse_enum_decl(Vec::new())?)),
            TokenKind::Interface => Ok(TopLevel::Interface(self.parse_interface_decl()?)),
            TokenKind::Extern => Ok(TopLevel::Extern(self.parse_extern_decl(Vec::new())?)),
            TokenKind::Public | TokenKind::Private | TokenKind::Protected => Err(Diagnostic::new(
                "parse",
                "visibility modifiers ('public'/'private'/'protected') are only allowed on type members",
                self.peek().span,
            )),
            _ if self.is_func_decl_ahead() => Ok(TopLevel::Function(self.parse_func_decl()?)),
            _ => Ok(TopLevel::Stmt(self.parse_stmt_top_level()?)),
        }
    }

    pub(super) fn is_using_stmt_ahead(&self) -> bool {
        if !matches!(self.peek().kind, TokenKind::Using) {
            return false;
        }
        match self.peek_at(1).kind {
            TokenKind::LParen | TokenKind::Var => true,
            _ => {
                if let Some(after_ty) = self.skip_type_expr(self.pos + 1) {
                    after_ty + 1 < self.tokens.len()
                        && matches!(self.tokens[after_ty].kind, TokenKind::Ident(_))
                        && matches!(self.tokens[after_ty + 1].kind, TokenKind::Eq)
                } else {
                    false
                }
            }
        }
    }

    pub(super) fn parse_qualified_ident(&mut self, what: &str) -> Result<(Vec<String>, Span), Diagnostic> {
        let (first, mut span) = self.expect_ident(what)?;
        let mut path = vec![first];
        while self.match_kind(TokenKind::Dot) {
            let (seg, seg_span) = self.expect_ident(what)?;
            span = span.merge(seg_span);
            path.push(seg);
        }
        Ok((path, span))
    }

}
