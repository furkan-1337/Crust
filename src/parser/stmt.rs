use super::*;

impl Parser {
    pub(super) fn parse_block_stmts(&mut self) -> Result<(Vec<Stmt>, Span), Diagnostic> {
        let start = self.expect(TokenKind::LBrace, "'{'")?.span;
        let mut stmts = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            stmts.push(self.parse_stmt(false)?);
        }
        let end = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok((stmts, start.merge(end)))
    }

    pub(super) fn parse_stmt_top_level(&mut self) -> Result<Stmt, Diagnostic> {
        self.parse_stmt(true)
    }

    pub(super) fn parse_stmt(&mut self, allow_repl_bare: bool) -> Result<Stmt, Diagnostic> {
        if self.is_deconstruct_stmt_ahead() {
            return self.parse_deconstruct_stmt(false, allow_repl_bare);
        }
        if self.is_type_decl_ahead() {
            return self.parse_var_decl(allow_repl_bare);
        }

        match &self.peek().kind {
            TokenKind::LBrace => {
                let (stmts, span) = self.parse_block_stmts()?;
                Ok(Stmt::Block(stmts, span))
            }
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::While => self.parse_while_stmt(),
            TokenKind::For => self.parse_for_stmt(),
            TokenKind::Foreach => self.parse_foreach_stmt(),
            TokenKind::Using => self.parse_using_stmt(),
            TokenKind::Try => self.parse_try_stmt(),
            TokenKind::Throw => {
                let start = self.advance().span;
                let expr = self.parse_expr()?;
                let end = self.expect(TokenKind::Semicolon, "';'")?.span;
                Ok(Stmt::Throw(expr, start.merge(end)))
            }
            TokenKind::Break => {
                let start = self.advance().span;
                let end = self.expect(TokenKind::Semicolon, "';'")?.span;
                Ok(Stmt::Break(start.merge(end)))
            }
            TokenKind::Continue => {
                let start = self.advance().span;
                let end = self.expect(TokenKind::Semicolon, "';'")?.span;
                Ok(Stmt::Continue(start.merge(end)))
            }
            TokenKind::Return => {
                let start = self.advance().span;
                if self.match_kind(TokenKind::Semicolon) {
                    Ok(Stmt::Return(None, start))
                } else {
                    let expr = self.parse_expr()?;
                    let end = self.expect(TokenKind::Semicolon, "';'")?.span;
                    Ok(Stmt::Return(Some(expr), start.merge(end)))
                }
            }
            _ => {
                let expr = self.parse_expr()?;
                let span = expr.span;
                if self.match_kind(TokenKind::Semicolon) {
                    if allow_repl_bare {
                        self.trailing_bare_expr = false;
                    }
                    Ok(Stmt::ExprStmt(expr, span))
                } else if self.repl_mode && allow_repl_bare && self.is_eof() {
                    self.trailing_bare_expr = true;
                    Ok(Stmt::ExprStmt(expr, span))
                } else {
                    let tok = self.peek();
                    Err(Diagnostic::new(
                        "parse",
                        format!("expected ';', found '{}'", tok.kind),
                        tok.span,
                    ))
                }
            }
        }
    }

    pub(super) fn parse_try_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(TokenKind::Try, "'try'")?.span;
        let (try_block, mut end_span) = self.parse_block_stmts()?;

        let mut catch_var = None;
        let mut catch_type = None;
        let mut catch_block = None;
        if self.match_kind(TokenKind::Catch) {
            if self.match_kind(TokenKind::LParen) {
                if matches!(self.peek().kind, TokenKind::Ident(_))
                    && matches!(self.peek_at(1).kind, TokenKind::RParen)
                {
                    let (name, _) = self.expect_ident("exception variable")?;
                    catch_var = Some(name);
                } else {
                    let (ty, _) = self.parse_type_expr()?;
                    let (name, _) = self.expect_ident("exception variable")?;
                    catch_type = Some(ty);
                    catch_var = Some(name);
                }
                self.expect(TokenKind::RParen, "')'")?;
            }
            let (cb, cb_end) = self.parse_block_stmts()?;
            end_span = cb_end;
            catch_block = Some(cb);
        }

        let finally_block = if self.match_kind(TokenKind::Finally) {
            let (fb, fb_end) = self.parse_block_stmts()?;
            end_span = fb_end;
            Some(fb)
        } else {
            None
        };

        if catch_block.is_none() && finally_block.is_none() {
            return Err(Diagnostic::new(
                "parse",
                "'try' statement must have at least one 'catch' or 'finally' clause",
                start.merge(end_span),
            ));
        }

        Ok(Stmt::Try {
            try_block,
            catch_var,
            catch_type,
            catch_block,
            finally_block,
            span: start.merge(end_span),
        })
    }

    pub(super) fn parse_var_decl(&mut self, allow_repl_bare: bool) -> Result<Stmt, Diagnostic> {
        let mut start_span = None;
        let mut is_const = false;
        let mut is_weak = false;
        loop {
            if self.match_kind(TokenKind::Const) || self.match_kind(TokenKind::Readonly) {
                let sp = self.tokens[self.pos - 1].span;
                if is_const {
                    return Err(Diagnostic::new(
                        "parse",
                        "duplicate 'const'/'readonly' modifier",
                        sp,
                    ));
                }
                start_span.get_or_insert(sp);
                is_const = true;
            } else if self.match_kind(TokenKind::Weak) {
                let sp = self.tokens[self.pos - 1].span;
                if is_weak {
                    return Err(Diagnostic::new(
                        "parse",
                        "duplicate 'weak' modifier",
                        sp,
                    ));
                }
                start_span.get_or_insert(sp);
                is_weak = true;
            } else {
                break;
            }
        }

        let (ty, decl_span) = if self.match_kind(TokenKind::Var) {
            let vspan = self.tokens[self.pos - 1].span;
            if self.check(&TokenKind::LParen) {
                if is_const || is_weak {
                    return Err(Diagnostic::new(
                        "parse",
                        "'const', 'readonly', and 'weak' modifiers cannot be used with tuple deconstruction",
                        start_span.unwrap_or(vspan),
                    ));
                }
                return self.parse_deconstruct_after_var(vspan, allow_repl_bare);
            }
            (None, vspan)
        } else if (is_const || is_weak)
            && matches!(self.peek().kind, TokenKind::Ident(_))
            && matches!(self.peek_at(1).kind, TokenKind::Eq)
        {
            (None, start_span.unwrap())
        } else {
            let (t, s) = self.parse_type_expr()?;
            (Some(t), s)
        };
        let start_span = start_span.unwrap_or(decl_span);
        if is_weak && ty.is_none() {
            return Err(Diagnostic::new(
                "parse",
                "'weak' variable declaration requires an explicit nullable reference type (e.g. 'weak Node? w = ...;')",
                start_span,
            ));
        }

        let (name, name_span) = self.expect_ident("variable name")?;
        let init = if self.match_kind(TokenKind::Eq) {
            Some(self.parse_var_init_expr()?)
        } else {
            if ty.is_none() {
                return Err(Diagnostic::new(
                    "parse",
                    "'var' / inferred declaration requires an initializer",
                    name_span,
                ));
            }
            if is_const {
                return Err(Diagnostic::new(
                    "parse",
                    "'const'/'readonly' variable declaration requires an initializer",
                    name_span,
                ));
            }
            None
        };

        let end_span = if self.match_kind(TokenKind::Semicolon) {
            if allow_repl_bare {
                self.trailing_bare_expr = false;
            }
            self.tokens[self.pos - 1].span
        } else if self.repl_mode && allow_repl_bare && self.is_eof() {
            name_span
        } else {
            let tok = self.peek();
            return Err(Diagnostic::new(
                "parse",
                format!("expected ';', found '{}'", tok.kind),
                tok.span,
            ));
        };

        Ok(Stmt::VarDecl {
            is_const,
            is_weak,
            ty,
            name,
            init,
            span: start_span.merge(end_span),
        })
    }

    pub(super) fn parse_var_init_expr(&mut self) -> Result<Expr, Diagnostic> {
        if self.check(&TokenKind::LBrace) {
            let (elements, span) = self.parse_brace_array_elements()?;
            return Ok(Expr::new(ExprKind::ArrayLit(elements), span));
        }
        self.parse_expr()
    }

    pub(super) fn parse_brace_array_elements(&mut self) -> Result<(Vec<Expr>, Span), Diagnostic> {
        let start = self.expect(TokenKind::LBrace, "'{'")?.span;
        let mut elements = Vec::new();
        if !self.check(&TokenKind::RBrace) {
            loop {
                elements.push(self.parse_expr()?);
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RBrace) {
                    break;
                }
            }
        }
        let end = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok((elements, start.merge(end)))
    }

    pub(super) fn parse_if_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(TokenKind::If, "'if'")?.span;
        self.expect(TokenKind::LParen, "'('")?;
        let cond = self.parse_expr()?;
        self.expect(TokenKind::RParen, "')'")?;
        let then_branch = Box::new(self.parse_stmt(false)?);
        let mut end = stmt_span(&then_branch);
        let else_branch = if self.match_kind(TokenKind::Else) {
            let eb = self.parse_stmt(false)?;
            end = stmt_span(&eb);
            Some(Box::new(eb))
        } else {
            None
        };
        Ok(Stmt::If {
            cond,
            then_branch,
            else_branch,
            span: start.merge(end),
        })
    }

    pub(super) fn parse_while_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(TokenKind::While, "'while'")?.span;
        self.expect(TokenKind::LParen, "'('")?;
        let cond = self.parse_expr()?;
        self.expect(TokenKind::RParen, "')'")?;
        let body = Box::new(self.parse_stmt(false)?);
        let end = stmt_span(&body);
        Ok(Stmt::While {
            cond,
            body,
            span: start.merge(end),
        })
    }

    pub(super) fn parse_for_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(TokenKind::For, "'for'")?.span;
        self.expect(TokenKind::LParen, "'('")?;

        let init = if self.match_kind(TokenKind::Semicolon) {
            None
        } else if self.is_type_decl_ahead() {
            Some(Box::new(self.parse_var_decl(false)?))
        } else {
            let expr = self.parse_expr()?;
            let span = expr.span;
            self.expect(TokenKind::Semicolon, "';'")?;
            Some(Box::new(Stmt::ExprStmt(expr, span)))
        };

        let cond = if self.match_kind(TokenKind::Semicolon) {
            None
        } else {
            let expr = self.parse_expr()?;
            self.expect(TokenKind::Semicolon, "';'")?;
            Some(expr)
        };

        let step = if self.check(&TokenKind::RParen) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.expect(TokenKind::RParen, "')'")?;

        let body = Box::new(self.parse_stmt(false)?);
        let end = stmt_span(&body);
        Ok(Stmt::For {
            init,
            cond,
            step,
            body,
            span: start.merge(end),
        })
    }

    pub(super) fn parse_deconstruct_stmt(
        &mut self,
        is_var_prefix: bool,
        allow_repl_bare: bool,
    ) -> Result<Stmt, Diagnostic> {
        let start = self.peek().span;
        let targets = self.parse_deconstruct_targets(is_var_prefix)?;
        self.expect(TokenKind::Eq, "'='")?;
        let value = self.parse_expr()?;
        let val_span = value.span;
        let end_span = if self.match_kind(TokenKind::Semicolon) {
            if allow_repl_bare {
                self.trailing_bare_expr = false;
            }
            self.tokens[self.pos - 1].span
        } else if self.repl_mode && allow_repl_bare && self.is_eof() {
            val_span
        } else {
            let tok = self.peek();
            return Err(Diagnostic::new(
                "parse",
                format!("expected ';', found '{}'", tok.kind),
                tok.span,
            ));
        };
        Ok(Stmt::Deconstruct {
            targets,
            value,
            is_var_prefix,
            span: start.merge(end_span),
        })
    }

    pub(super) fn parse_deconstruct_after_var(
        &mut self,
        var_span: Span,
        allow_repl_bare: bool,
    ) -> Result<Stmt, Diagnostic> {
        let Stmt::Deconstruct {
            targets,
            value,
            is_var_prefix,
            span,
        } = self.parse_deconstruct_stmt(true, allow_repl_bare)?
        else {
            unreachable!()
        };
        Ok(Stmt::Deconstruct {
            targets,
            value,
            is_var_prefix,
            span: var_span.merge(span),
        })
    }

    pub(super) fn parse_deconstruct_targets(
        &mut self,
        is_var_prefix: bool,
    ) -> Result<Vec<DeconstructTarget>, Diagnostic> {
        let start = self.expect(TokenKind::LParen, "'('")?.span;
        let mut targets = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                if self.check(&TokenKind::LParen) {
                    let nstart = self.peek().span;
                    let nested = self.parse_deconstruct_targets(is_var_prefix)?;
                    let nend = self.tokens[self.pos - 1].span;
                    targets.push(DeconstructTarget::Nested(nested, nstart.merge(nend)));
                } else if is_var_prefix {
                    if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "_")
                        && matches!(self.peek_at(1).kind, TokenKind::Comma | TokenKind::RParen)
                    {
                        let sp = self.advance().span;
                        targets.push(DeconstructTarget::Discard(sp));
                    } else {
                        let (name, nspan) = self.expect_ident("variable name in deconstruction")?;
                        if name == "_" {
                            targets.push(DeconstructTarget::Discard(nspan));
                        } else {
                            targets.push(DeconstructTarget::Var {
                                ty: None,
                                name,
                                span: nspan,
                            });
                        }
                    }
                } else if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "_")
                    && matches!(self.peek_at(1).kind, TokenKind::Comma | TokenKind::RParen)
                {
                    let sp = self.advance().span;
                    targets.push(DeconstructTarget::Discard(sp));
                } else if self.match_kind(TokenKind::Var) {
                    let vspan = self.tokens[self.pos - 1].span;
                    if self.check(&TokenKind::LParen) {
                        let nested = self.parse_deconstruct_targets(true)?;
                        let nend = self.tokens[self.pos - 1].span;
                        targets.push(DeconstructTarget::Nested(nested, vspan.merge(nend)));
                    } else {
                        let (name, nspan) = self.expect_ident("variable name in deconstruction")?;
                        if name == "_" {
                            targets.push(DeconstructTarget::Discard(nspan));
                        } else {
                            targets.push(DeconstructTarget::Var {
                                ty: None,
                                name,
                                span: vspan.merge(nspan),
                            });
                        }
                    }
                } else if self.skip_type_expr(self.pos).is_some_and(|after_ty| {
                    matches!(
                        self.tokens.get(after_ty).map(|t| &t.kind),
                        Some(TokenKind::Ident(_))
                    ) && matches!(
                        self.tokens.get(after_ty + 1).map(|t| &t.kind),
                        Some(TokenKind::Comma | TokenKind::RParen)
                    )
                }) {
                    let (ty, tsp) = self.parse_type_expr()?;
                    let (name, nsp) = self.expect_ident("variable name in deconstruction")?;
                    if name == "_" {
                        return Err(Diagnostic::new(
                            "parse",
                            "cannot use '_' with an explicit type in deconstruction",
                            tsp.merge(nsp),
                        ));
                    }
                    targets.push(DeconstructTarget::Var {
                        ty: Some(ty),
                        name,
                        span: tsp.merge(nsp),
                    });
                } else {
                    let expr = self.parse_expr()?;
                    if !is_assignable(&expr.kind) {
                        return Err(Diagnostic::new(
                            "parse",
                            "invalid deconstruction target",
                            expr.span,
                        ));
                    }
                    targets.push(DeconstructTarget::Existing(expr));
                }

                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
            }
        }
        let end = self.expect(TokenKind::RParen, "')'")?.span;
        if targets.len() < 2 {
            return Err(Diagnostic::new(
                "parse",
                "deconstruction requires at least two target elements",
                start.merge(end),
            ));
        }
        Ok(targets)
    }

    pub(super) fn foreach_targets_valid(targets: &[DeconstructTarget]) -> Result<(), Span> {
        for t in targets {
            match t {
                DeconstructTarget::Var { .. } | DeconstructTarget::Discard(_) => {}
                DeconstructTarget::Existing(e) => return Err(e.span),
                DeconstructTarget::Nested(sub, _) => Self::foreach_targets_valid(sub)?,
            }
        }
        Ok(())
    }

    pub(super) fn parse_foreach_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(TokenKind::Foreach, "'foreach'")?.span;
        self.expect(TokenKind::LParen, "'('")?;
        let binding = if self.match_kind(TokenKind::Var) {
            if self.check(&TokenKind::LParen) {
                let targets = self.parse_deconstruct_targets(true)?;
                ForEachBinding::Deconstruct {
                    targets,
                    is_var_prefix: true,
                }
            } else {
                let (name, _) = self.expect_ident("loop variable name")?;
                ForEachBinding::Single { ty: None, name }
            }
        } else if self.check(&TokenKind::LParen) && self.is_foreach_deconstruct_paren_ahead() {
            let targets = self.parse_deconstruct_targets(false)?;
            if let Err(bad_span) = Self::foreach_targets_valid(&targets) {
                return Err(Diagnostic::new(
                    "parse",
                    "foreach deconstruction elements must declare variables (with 'var' or explicit types) or '_'",
                    bad_span,
                ));
            }
            ForEachBinding::Deconstruct {
                targets,
                is_var_prefix: false,
            }
        } else {
            let (parsed_ty, _) = self.parse_type_expr()?;
            let (name, _) = self.expect_ident("loop variable name")?;
            ForEachBinding::Single {
                ty: Some(parsed_ty),
                name,
            }
        };
        self.expect(TokenKind::In, "'in'")?;
        let iterable = self.parse_expr()?;
        self.expect(TokenKind::RParen, "')'")?;
        let body = Box::new(self.parse_stmt(false)?);
        let end = stmt_span(&body);
        Ok(Stmt::ForEach {
            binding,
            iterable,
            body,
            span: start.merge(end),
        })
    }

    pub(super) fn parse_using_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(TokenKind::Using, "'using'")?.span;
        if self.match_kind(TokenKind::LParen) {
            let is_var_decl = matches!(self.peek().kind, TokenKind::Var) || {
                if let Some(after_ty) = self.skip_type_expr(self.pos) {
                    after_ty + 1 < self.tokens.len()
                        && matches!(self.tokens[after_ty].kind, TokenKind::Ident(_))
                        && matches!(self.tokens[after_ty + 1].kind, TokenKind::Eq)
                } else {
                    false
                }
            };
            let (var_decl, resource) = if is_var_decl {
                let ty = if self.match_kind(TokenKind::Var) {
                    None
                } else {
                    Some(self.parse_type_expr()?.0)
                };
                let (name, _) = self.expect_ident("using variable name")?;
                self.expect(TokenKind::Eq, "'='")?;
                let init = self.parse_expr()?;
                (Some((ty, name)), init)
            } else {
                (None, self.parse_expr()?)
            };
            self.expect(TokenKind::RParen, "')'")?;
            let body = Box::new(self.parse_stmt(false)?);
            let end = stmt_span(&body);
            return Ok(Stmt::UsingBlock {
                var_decl,
                resource,
                body,
                span: start.merge(end),
            });
        }
        let ty = if self.match_kind(TokenKind::Var) {
            None
        } else {
            Some(self.parse_type_expr()?.0)
        };
        let (name, _) = self.expect_ident("using variable name")?;
        self.expect(TokenKind::Eq, "'='")?;
        let init = self.parse_expr()?;
        let end = self.expect(TokenKind::Semicolon, "';'")?.span;
        Ok(Stmt::UsingDecl {
            ty,
            name,
            init,
            span: start.merge(end),
        })
    }

}
