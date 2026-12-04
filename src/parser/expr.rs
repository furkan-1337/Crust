use super::*;

impl Parser {
    pub(super) fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_assignment()
    }

    pub(super) fn parse_assignment(&mut self) -> Result<Expr, Diagnostic> {
        // Lambda Form 1: `x => ...`
        if matches!(self.peek().kind, TokenKind::Ident(_))
            && matches!(self.peek_at(1).kind, TokenKind::FatArrow)
        {
            let (name, nspan) = self.expect_ident("lambda parameter")?;
            let params = vec![LambdaParam {
                ty: None,
                name,
                span: nspan,
            }];
            return self.parse_lambda_after_params(nspan, params);
        }

        // Lambda Form 2: `(params) => ...`
        if self.is_lambda_paren_ahead() {
            let start = self.expect(TokenKind::LParen, "'('")?.span;
            let mut params = Vec::new();
            if !self.check(&TokenKind::RParen) {
                loop {
                    if self.is_lambda_typed_param_ahead() {
                        let (ty, ty_span) = self.parse_type_expr()?;
                        let (name, nspan) = self.expect_ident("lambda parameter name")?;
                        params.push(LambdaParam {
                            ty: Some(ty),
                            name,
                            span: ty_span.merge(nspan),
                        });
                    } else {
                        let (name, nspan) = self.expect_ident("lambda parameter name")?;
                        params.push(LambdaParam {
                            ty: None,
                            name,
                            span: nspan,
                        });
                    }
                    if !self.match_kind(TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(TokenKind::RParen, "')'")?;
            return self.parse_lambda_after_params(start, params);
        }

        let expr = self.parse_catch_when()?;
        let op = match self.peek().kind {
            TokenKind::Eq => Some(AssignOp::Assign),
            TokenKind::PlusEq => Some(AssignOp::AddAssign),
            TokenKind::MinusEq => Some(AssignOp::SubAssign),
            TokenKind::StarEq => Some(AssignOp::MulAssign),
            TokenKind::SlashEq => Some(AssignOp::DivAssign),
            TokenKind::PercentEq => Some(AssignOp::ModAssign),
            TokenKind::AmpEq => Some(AssignOp::BitAndAssign),
            TokenKind::PipeEq => Some(AssignOp::BitOrAssign),
            TokenKind::CaretEq => Some(AssignOp::BitXorAssign),
            TokenKind::ShlEq => Some(AssignOp::ShlAssign),
            TokenKind::ShrEq => Some(AssignOp::ShrAssign),
            _ => None,
        };

        if let Some(op) = op {
            let op_span = self.advance().span;
            if !is_assignable(&expr.kind) {
                return Err(Diagnostic::new(
                    "parse",
                    "invalid assignment target",
                    expr.span.merge(op_span),
                ));
            }
            let value = self.parse_assignment()?;
            let span = expr.span.merge(value.span);
            return Ok(Expr::new(
                ExprKind::Assign {
                    target: Box::new(expr),
                    op,
                    value: Box::new(value),
                },
                span,
            ));
        }

        Ok(expr)
    }

    pub(super) fn parse_lambda_after_params(
        &mut self,
        start: Span,
        params: Vec<LambdaParam>,
    ) -> Result<Expr, Diagnostic> {
        self.expect(TokenKind::FatArrow, "'=>'")?;
        if self.check(&TokenKind::LBrace) {
            let (stmts, end_span) = self.parse_block_stmts()?;
            Ok(Expr::new(
                ExprKind::Lambda {
                    params,
                    body: LambdaBody::Block(stmts),
                },
                start.merge(end_span),
            ))
        } else {
            let body_expr = self.parse_assignment()?;
            let end_span = body_expr.span;
            Ok(Expr::new(
                ExprKind::Lambda {
                    params,
                    body: LambdaBody::Expr(Box::new(body_expr)),
                },
                start.merge(end_span),
            ))
        }
    }

    pub(super) fn parse_catch_when(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_coalesce()?;
        loop {
            if self.match_kind(TokenKind::Catch) {
                expr = self.parse_catch_rhs(expr)?;
            } else if self.match_kind(TokenKind::When) {
                expr = self.parse_when_rhs(Some(expr))?;
            } else {
                break;
            }
        }
        Ok(expr)
    }

    pub(super) fn parse_catch_rhs(&mut self, expr: Expr) -> Result<Expr, Diagnostic> {
        let catch_var = if matches!(self.peek().kind, TokenKind::LParen)
            && matches!(self.peek_at(1).kind, TokenKind::Ident(_))
            && matches!(self.peek_at(2).kind, TokenKind::RParen)
            && matches!(
                self.peek_at(3).kind,
                TokenKind::FatArrow | TokenKind::LBrace
            )
        {
            self.advance(); // (
            let (name, _) = self.expect_ident("exception variable")?;
            self.expect(TokenKind::RParen, "')'")?;
            Some(name)
        } else {
            None
        };

        let (handler, end_span) = if catch_var.is_some() && self.match_kind(TokenKind::FatArrow) {
            let rhs = self.parse_coalesce()?;
            let sp = rhs.span;
            (ValueBlockOrExpr::Expr(Box::new(rhs)), sp)
        } else if self.check(&TokenKind::LBrace) {
            let vb = self.parse_value_block()?;
            let sp = match &vb {
                ValueBlockOrExpr::Block { span, .. } => *span,
                ValueBlockOrExpr::Expr(e) => e.span,
            };
            (vb, sp)
        } else if catch_var.is_none() {
            let rhs = self.parse_coalesce()?;
            let sp = rhs.span;
            (ValueBlockOrExpr::Expr(Box::new(rhs)), sp)
        } else {
            let tok = self.peek();
            return Err(Diagnostic::new(
                "parse",
                format!("expected '=>' or '{{' after 'catch (var)', found '{}'", tok.kind),
                tok.span,
            ));
        };

        let span = expr.span.merge(end_span);
        Ok(Expr::new(
            ExprKind::CatchExpr {
                expr: Box::new(expr),
                catch_var,
                handler,
            },
            span,
        ))
    }

    /// Checks whether the current token position starts an enum destructuring pattern:
    /// `EnumName(.Sub)*(<TypeArgs>)?.VariantName(`.
    pub(super) fn is_enum_variant_destructure_ahead(&self) -> bool {
        let mut idx = self.pos;
        if idx >= self.tokens.len() || !matches!(self.tokens[idx].kind, TokenKind::Ident(_)) {
            return false;
        }
        idx += 1;
        let mut segs = 1usize;
        while idx + 1 < self.tokens.len()
            && matches!(self.tokens[idx].kind, TokenKind::Dot)
            && matches!(self.tokens[idx + 1].kind, TokenKind::Ident(_))
        {
            idx += 2;
            segs += 1;
        }
        // Check for `<TypeArgs>.Variant(` first (enum path + `<...>` + `.Variant(`)
        if idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::Lt) {
            if let Some(after_gt) = self.skip_type_args(idx) {
                return after_gt + 2 < self.tokens.len()
                    && matches!(self.tokens[after_gt].kind, TokenKind::Dot)
                    && matches!(self.tokens[after_gt + 1].kind, TokenKind::Ident(_))
                    && matches!(self.tokens[after_gt + 2].kind, TokenKind::LParen);
            }
            return false;
        }
        // Without type args: at least 2 dot-separated segments ending with `(` right after last ident.
        segs >= 2 && idx < self.tokens.len() && matches!(self.tokens[idx].kind, TokenKind::LParen)
    }

    pub(super) fn parse_when_rhs(&mut self, subject: Option<Expr>) -> Result<Expr, Diagnostic> {
        let start = subject
            .as_ref()
            .map(|e| e.span)
            .unwrap_or_else(|| self.tokens[self.pos - 1].span);
        self.expect(TokenKind::LBrace, "'{'")?;
        let mut arms = Vec::new();

        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let arm_start = self.peek().span;
            let mut patterns = Vec::new();

            if subject.is_some() {
                loop {
                    if self.is_enum_variant_destructure_ahead() {
                        let (first_seg, pstart) = self.expect_ident("enum name")?;
                        let mut segs = vec![first_seg];
                        while matches!(self.peek().kind, TokenKind::Dot)
                            && matches!(self.peek_at(1).kind, TokenKind::Ident(_))
                        {
                            self.advance();
                            let (seg, _) = self.expect_ident("identifier")?;
                            segs.push(seg);
                        }
                        let (enum_path, enum_type_args, variant_name) =
                            if self.check(&TokenKind::Lt) {
                                let (targs, _) = self.parse_type_args_list()?;
                                self.expect(TokenKind::Dot, "'.'")?;
                                let (vname, _) = self.expect_ident("variant name")?;
                                (segs, targs, vname)
                            } else {
                                let vname = segs.pop().unwrap();
                                (segs, Vec::new(), vname)
                            };
                        self.expect(TokenKind::LParen, "'('")?;
                        let mut bindings = Vec::new();
                        if !self.check(&TokenKind::RParen) {
                            loop {
                                if let TokenKind::Ident(s) = &self.peek().kind {
                                    if s == "_" {
                                        let sp = self.advance().span;
                                        bindings.push(EnumBind::Wildcard(sp));
                                    } else {
                                        let (bname, bsp) = self.expect_ident("binding variable")?;
                                        bindings.push(EnumBind::Binding(bname, bsp));
                                    }
                                } else {
                                    let tok = self.peek();
                                    return Err(Diagnostic::new(
                                        "parse",
                                        format!(
                                            "expected pattern variable or '_', found '{}'",
                                            tok.kind
                                        ),
                                        tok.span,
                                    ));
                                }
                                if !self.match_kind(TokenKind::Comma) {
                                    break;
                                }
                            }
                        }
                        let pend = self.expect(TokenKind::RParen, "')'")?.span;
                        patterns.push(WhenPattern::EnumVariant {
                            enum_path,
                            enum_type_args,
                            variant_name,
                            bindings,
                            span: pstart.merge(pend),
                        });
                    } else if let TokenKind::Ident(s) = &self.peek().kind {
                        if s == "_" && matches!(self.peek_at(1).kind, TokenKind::FatArrow | TokenKind::Comma | TokenKind::If) {
                            let sp = self.advance().span;
                            patterns.push(WhenPattern::Wildcard(sp));
                        } else {
                            let pat_expr = self.parse_coalesce()?;
                            patterns.push(WhenPattern::Expr(pat_expr));
                        }
                    } else if self.match_kind(TokenKind::Var) {
                        let (bname, bspan) = self.expect_ident("pattern binding name")?;
                        patterns.push(WhenPattern::Binding(bname, bspan));
                    } else {
                        let pat_expr = self.parse_coalesce()?;
                        patterns.push(WhenPattern::Expr(pat_expr));
                    }

                    if !self.match_kind(TokenKind::Comma) {
                        break;
                    }
                }
            } else if let TokenKind::Ident(s) = &self.peek().kind {
                if s == "_" && matches!(self.peek_at(1).kind, TokenKind::FatArrow) {
                    let sp = self.advance().span;
                    patterns.push(WhenPattern::Wildcard(sp));
                } else {
                    let cond_expr = self.parse_coalesce()?;
                    patterns.push(WhenPattern::Expr(cond_expr));
                }
            } else {
                let cond_expr = self.parse_coalesce()?;
                patterns.push(WhenPattern::Expr(cond_expr));
            }

            let guard = if subject.is_some() && self.match_kind(TokenKind::If) {
                Some(self.parse_coalesce()?)
            } else {
                None
            };

            self.expect(TokenKind::FatArrow, "'=>'")?;

            let (body, is_block, arm_end) = if self.check(&TokenKind::LBrace) {
                let vb = self.parse_value_block()?;
                let sp = match &vb {
                    ValueBlockOrExpr::Block { span, .. } => *span,
                    ValueBlockOrExpr::Expr(e) => e.span,
                };
                (vb, true, sp)
            } else {
                let e = self.parse_expr()?;
                let sp = e.span;
                (ValueBlockOrExpr::Expr(Box::new(e)), false, sp)
            };

            arms.push(WhenArm {
                patterns,
                guard,
                body,
                span: arm_start.merge(arm_end),
            });

            if !self.check(&TokenKind::RBrace) {
                if is_block {
                    let _ = self.match_kind(TokenKind::Comma);
                } else {
                    self.expect(TokenKind::Comma, "',' or '}'")?;
                }
            }
        }

        let end = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok(Expr::new(
            ExprKind::WhenExpr {
                subject: subject.map(Box::new),
                arms,
            },
            start.merge(end),
        ))
    }

    pub(super) fn parse_value_block(&mut self) -> Result<ValueBlockOrExpr, Diagnostic> {
        let start = self.expect(TokenKind::LBrace, "'{'")?.span;
        let mut stmts = Vec::new();
        let mut tail = None;

        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let is_stmt_keyword = self.is_type_decl_ahead()
                || matches!(
                    self.peek().kind,
                    TokenKind::LBrace
                        | TokenKind::If
                        | TokenKind::While
                        | TokenKind::For
                        | TokenKind::Foreach
                        | TokenKind::Try
                        | TokenKind::Throw
                        | TokenKind::Break
                        | TokenKind::Continue
                        | TokenKind::Return
                );
            if is_stmt_keyword {
                stmts.push(self.parse_stmt(false)?);
            } else {
                let expr = self.parse_expr()?;
                let sp = expr.span;
                if self.match_kind(TokenKind::Semicolon) {
                    stmts.push(Stmt::ExprStmt(expr, sp));
                } else if self.check(&TokenKind::RBrace) {
                    tail = Some(Box::new(expr));
                    break;
                } else {
                    let tok = self.peek();
                    return Err(Diagnostic::new(
                        "parse",
                        format!("expected ';' or '}}', found '{}'", tok.kind),
                        tok.span,
                    ));
                }
            }
        }

        let end = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok(ValueBlockOrExpr::Block {
            stmts,
            tail,
            span: start.merge(end),
        })
    }

    pub(super) fn parse_coalesce(&mut self) -> Result<Expr, Diagnostic> {
        let left = self.parse_or()?;
        if self.match_kind(TokenKind::QuestionQuestion) {
            let right = self.parse_coalesce()?;
            let span = left.span.merge(right.span);
            return Ok(Expr::new(
                ExprKind::NullCoalesce {
                    left: Box::new(left),
                    right: Box::new(right),
                },
                span,
            ));
        }
        Ok(left)
    }

    pub(super) fn parse_or(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_and()?;
        while self.match_kind(TokenKind::OrOr) {
            let right = self.parse_and()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op: BinOp::Or,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_and(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_bit_or()?;
        while self.match_kind(TokenKind::AndAnd) {
            let right = self.parse_bit_or()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op: BinOp::And,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_bit_or(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_bit_xor()?;
        while self.match_kind(TokenKind::Pipe) {
            let right = self.parse_bit_xor()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitOr,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_bit_xor(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_bit_and()?;
        while self.match_kind(TokenKind::Caret) {
            let right = self.parse_bit_and()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitXor,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_bit_and(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_equality()?;
        while self.match_kind(TokenKind::Amp) {
            let right = self.parse_equality()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op: BinOp::BitAnd,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_equality(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_comparison()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::EqEq => BinOp::Eq,
                TokenKind::BangEq => BinOp::Ne,
                _ => break,
            };
            self.advance();
            let right = self.parse_comparison()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_comparison(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_shift()?;
        loop {
            if self.match_kind(TokenKind::Is) {
                let (ty, ty_span) = self.parse_type_expr()?;
                let mut end = ty_span;
                let binding = if let TokenKind::Ident(s) = &self.peek().kind {
                    if s == "_" {
                        end = self.advance().span;
                        None
                    } else {
                        let (bname, bsp) = self.expect_ident("pattern variable")?;
                        end = bsp;
                        Some(bname)
                    }
                } else {
                    None
                };
                let span = expr.span.merge(end);
                expr = Expr::new(
                    ExprKind::IsType {
                        expr: Box::new(expr),
                        ty,
                        binding,
                    },
                    span,
                );
            } else if self.match_kind(TokenKind::As) {
                let (ty, ty_span) = self.parse_type_expr()?;
                let span = expr.span.merge(ty_span);
                expr = Expr::new(
                    ExprKind::AsType {
                        expr: Box::new(expr),
                        ty,
                    },
                    span,
                );
            } else {
                let op = match self.peek().kind {
                    TokenKind::Lt => BinOp::Lt,
                    TokenKind::LtEq => BinOp::Le,
                    TokenKind::Gt => BinOp::Gt,
                    TokenKind::GtEq => BinOp::Ge,
                    _ => break,
                };
                self.advance();
                let right = self.parse_shift()?;
                let span = expr.span.merge(right.span);
                expr = Expr::new(
                    ExprKind::Binary {
                        op,
                        left: Box::new(expr),
                        right: Box::new(right),
                    },
                    span,
                );
            }
        }
        Ok(expr)
    }

    pub(super) fn parse_shift(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_term()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Shl => BinOp::Shl,
                TokenKind::Shr => BinOp::Shr,
                _ => break,
            };
            self.advance();
            let right = self.parse_term()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_term(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_factor()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_factor()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_factor(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_unary()?;
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                TokenKind::Percent => BinOp::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_unary()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    pub(super) fn parse_unary(&mut self) -> Result<Expr, Diagnostic> {
        if self.is_cast_ahead() {
            let start = self.advance().span; // (
            let (ty, _) = self.parse_type_expr()?;
            self.expect(TokenKind::RParen, "')'")?;
            let expr = self.parse_unary()?;
            let span = start.merge(expr.span);
            return Ok(Expr::new(
                ExprKind::Cast {
                    ty,
                    expr: Box::new(expr),
                },
                span,
            ));
        }

        match self.peek().kind {
            TokenKind::Await => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr::new(ExprKind::Await(Box::new(expr)), span))
            }
            TokenKind::Bang => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Tilde => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::BitNot,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Plus => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Plus,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::Minus => {
                let start = self.advance().span;
                let expr = self.parse_unary()?;
                let span = start.merge(expr.span);
                Ok(Expr::new(
                    ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span,
                ))
            }
            TokenKind::PlusPlus | TokenKind::MinusMinus => {
                let is_inc = matches!(self.peek().kind, TokenKind::PlusPlus);
                let start = self.advance().span;
                let target = self.parse_unary()?;
                if !is_assignable(&target.kind) {
                    return Err(Diagnostic::new(
                        "parse",
                        "invalid increment/decrement target",
                        start.merge(target.span),
                    ));
                }
                let span = start.merge(target.span);
                Ok(Expr::new(
                    ExprKind::Update {
                        target: Box::new(target),
                        op: if is_inc { UpdateOp::Inc } else { UpdateOp::Dec },
                        prefix: true,
                    },
                    span,
                ))
            }
            _ => self.parse_postfix(),
        }
    }

    pub(super) fn parse_postfix(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_primary()?;

        loop {
            if matches!(
                expr.kind,
                ExprKind::Ident(_) | ExprKind::Member { .. }
            ) && self.check(&TokenKind::Lt)
                && self.try_scan_expr_type_args(self.pos).is_some()
            {
                let (type_args, tspan) = self.parse_type_args_list()?;
                let span = expr.span.merge(tspan);
                expr = Expr::new(
                    ExprKind::TypeApply {
                        target: Box::new(expr),
                        type_args,
                    },
                    span,
                );
            } else if self.match_kind(TokenKind::LParen) {
                let args = self.parse_arg_list()?;
                let end = self.tokens[self.pos - 1].span;
                let span = expr.span.merge(end);
                expr = Expr::new(
                    ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    },
                    span,
                );
            } else if self.match_kind(TokenKind::Dot) {
                let (name, name_span) = self.expect_ident("member name")?;
                let span = expr.span.merge(name_span);
                expr = Expr::new(
                    ExprKind::Member {
                        object: Box::new(expr),
                        name,
                    },
                    span,
                );
            } else if self.match_kind(TokenKind::QuestionDot) {
                let (name, name_span) = self.expect_ident("member name")?;
                if self.match_kind(TokenKind::LParen) {
                    let args = self.parse_arg_list()?;
                    let end = self.tokens[self.pos - 1].span;
                    let span = expr.span.merge(end);
                    expr = Expr::new(
                        ExprKind::NullConditionalCall {
                            object: Box::new(expr),
                            method: name,
                            args,
                        },
                        span,
                    );
                } else {
                    let span = expr.span.merge(name_span);
                    expr = Expr::new(
                        ExprKind::NullConditionalMember {
                            object: Box::new(expr),
                            name,
                        },
                        span,
                    );
                }
            } else if self.match_kind(TokenKind::LBracket) {
                let index = self.parse_expr()?;
                let end = self.expect(TokenKind::RBracket, "']'")?.span;
                let span = expr.span.merge(end);
                expr = Expr::new(
                    ExprKind::Index {
                        object: Box::new(expr),
                        index: Box::new(index),
                    },
                    span,
                );
            } else if self.match_kind(TokenKind::With) {
                self.expect(TokenKind::LBrace, "'{'")?;
                let mut updates = Vec::new();
                if !self.check(&TokenKind::RBrace) {
                    loop {
                        let (fname, fspan) = self.expect_ident("field name")?;
                        self.expect(TokenKind::Eq, "'='")?;
                        let val_expr = self.parse_expr()?;
                        let uspan = fspan.merge(val_expr.span);
                        updates.push((fname, val_expr, uspan));
                        if !self.match_kind(TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RBrace) {
                            break;
                        }
                    }
                }
                let end = self.expect(TokenKind::RBrace, "'}'")?.span;
                let span = expr.span.merge(end);
                expr = Expr::new(
                    ExprKind::WithExpr {
                        base: Box::new(expr),
                        updates,
                    },
                    span,
                );
            } else if matches!(self.peek().kind, TokenKind::PlusPlus | TokenKind::MinusMinus) {
                let is_inc = matches!(self.peek().kind, TokenKind::PlusPlus);
                let end = self.advance().span;
                if !is_assignable(&expr.kind) {
                    return Err(Diagnostic::new(
                        "parse",
                        "invalid increment/decrement target",
                        expr.span.merge(end),
                    ));
                }
                let span = expr.span.merge(end);
                expr = Expr::new(
                    ExprKind::Update {
                        target: Box::new(expr),
                        op: if is_inc { UpdateOp::Inc } else { UpdateOp::Dec },
                        prefix: false,
                    },
                    span,
                );
            } else {
                break;
            }
        }

        Ok(expr)
    }

    pub(super) fn parse_arg_list(&mut self) -> Result<Vec<CallArg>, Diagnostic> {
        let mut args = Vec::new();
        let mut saw_named = false;
        if !self.check(&TokenKind::RParen) {
            loop {
                let start = self.peek().span;
                let name = if matches!(self.peek().kind, TokenKind::Ident(_))
                    && matches!(self.peek_at(1).kind, TokenKind::Colon)
                {
                    let (n, _) = self.expect_ident("argument name")?;
                    self.expect(TokenKind::Colon, "':'")?;
                    saw_named = true;
                    Some(n)
                } else {
                    if saw_named {
                        return Err(Diagnostic::new(
                            "parse",
                            "positional argument cannot follow a named argument",
                            start,
                        ));
                    }
                    None
                };

                let pass_mode = if self.match_kind(TokenKind::Ref) {
                    ParamPassMode::Ref
                } else if self.match_kind(TokenKind::In) {
                    ParamPassMode::In
                } else if self.match_kind(TokenKind::Out) {
                    ParamPassMode::Out
                } else {
                    ParamPassMode::Value
                };

                let (out_decl, value, end_span) = if pass_mode == ParamPassMode::Out {
                    if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "_")
                        && matches!(self.peek_at(1).kind, TokenKind::Comma | TokenKind::RParen)
                    {
                        let sp = self.advance().span;
                        (
                            Some(OutVarDecl {
                                ty: None,
                                name: None,
                                span: sp,
                            }),
                            Expr::new(ExprKind::Discard, sp),
                            sp,
                        )
                    } else if self.match_kind(TokenKind::Var) {
                        let vsp = self.tokens[self.pos - 1].span;
                        let (vname, nsp) = self.expect_ident("'out' variable name")?;
                        if vname == "_" {
                            return Err(Diagnostic::new(
                                "parse",
                                "use 'out _' instead of 'out var _' to discard an 'out' argument",
                                vsp.merge(nsp),
                            ));
                        }
                        let sp = vsp.merge(nsp);
                        (
                            Some(OutVarDecl {
                                ty: None,
                                name: Some(vname),
                                span: sp,
                            }),
                            Expr::new(ExprKind::Discard, sp),
                            sp,
                        )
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
                        let (vname, nsp) = self.expect_ident("'out' variable name")?;
                        if vname == "_" {
                            return Err(Diagnostic::new(
                                "parse",
                                "use 'out _' instead of an explicit type with '_' discard",
                                tsp.merge(nsp),
                            ));
                        }
                        let sp = tsp.merge(nsp);
                        (
                            Some(OutVarDecl {
                                ty: Some(ty),
                                name: Some(vname),
                                span: sp,
                            }),
                            Expr::new(ExprKind::Discard, sp),
                            sp,
                        )
                    } else {
                        let v = self.parse_expr()?;
                        let sp = v.span;
                        (None, v, sp)
                    }
                } else {
                    let v = self.parse_expr()?;
                    let sp = v.span;
                    (None, v, sp)
                };

                let span = start.merge(end_span);
                args.push(CallArg {
                    name,
                    pass_mode,
                    out_decl,
                    value,
                    span,
                });
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen, "')'")?;
        Ok(args)
    }

    pub(super) fn parse_tuple_elem(&mut self) -> Result<(Option<String>, Expr), Diagnostic> {
        if matches!(self.peek().kind, TokenKind::Ident(_))
            && matches!(self.peek_at(1).kind, TokenKind::Colon)
        {
            let (name, _) = self.expect_ident("tuple element label")?;
            self.expect(TokenKind::Colon, "':'")?;
            let expr = self.parse_expr()?;
            Ok((Some(name), expr))
        } else {
            Ok((None, self.parse_expr()?))
        }
    }

    pub(super) fn parse_primary(&mut self) -> Result<Expr, Diagnostic> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::IntLit(v, suffix) => {
                self.advance();
                Ok(Expr::new(ExprKind::Int(v, suffix), tok.span))
            }
            TokenKind::FloatLit(v, suffix) => {
                self.advance();
                Ok(Expr::new(ExprKind::Float(v, suffix), tok.span))
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Ok(Expr::new(ExprKind::String(s), tok.span))
            }
            TokenKind::InterpolatedString(lex_parts) => {
                self.advance();
                let mut parts = Vec::with_capacity(lex_parts.len());
                for part in lex_parts {
                    match part {
                        InterpLexPart::Literal(s) => parts.push(InterpPart::Literal(s)),
                        InterpLexPart::Expr(inner_toks) => {
                            let mut sub_parser = Parser::new(&inner_toks, false);
                            let expr = sub_parser.parse_expr()?;
                            if !sub_parser.is_eof() {
                                let extra = sub_parser.peek();
                                return Err(Diagnostic::new(
                                    "parse",
                                    format!(
                                        "unexpected token '{}' in interpolation expression",
                                        extra.kind
                                    ),
                                    extra.span,
                                ));
                            }
                            parts.push(InterpPart::Expr(expr));
                        }
                    }
                }
                Ok(Expr::new(
                    ExprKind::InterpolatedString(parts),
                    tok.span,
                ))
            }
            TokenKind::True => {
                self.advance();
                Ok(Expr::new(ExprKind::Bool(true), tok.span))
            }
            TokenKind::False => {
                self.advance();
                Ok(Expr::new(ExprKind::Bool(false), tok.span))
            }
            TokenKind::Null => {
                self.advance();
                Ok(Expr::new(ExprKind::Null, tok.span))
            }
            TokenKind::This => {
                self.advance();
                Ok(Expr::new(ExprKind::This, tok.span))
            }
            TokenKind::Base => {
                self.advance();
                Ok(Expr::new(ExprKind::Base, tok.span))
            }
            TokenKind::When => {
                self.advance();
                self.parse_when_rhs(None)
            }
            TokenKind::Default => {
                self.advance();
                if self.match_kind(TokenKind::LParen) {
                    let (ty, _) = self.parse_type_expr()?;
                    let end = self.expect(TokenKind::RParen, "')'")?.span;
                    Ok(Expr::new(ExprKind::Default(Some(ty)), tok.span.merge(end)))
                } else {
                    Ok(Expr::new(ExprKind::Default(None), tok.span))
                }
            }
            TokenKind::Sizeof => {
                self.advance();
                self.expect(TokenKind::LParen, "'('")?;
                let (ty, _) = self.parse_type_expr()?;
                let end = self.expect(TokenKind::RParen, "')'")?.span;
                Ok(Expr::new(ExprKind::SizeOf(ty), tok.span.merge(end)))
            }
            TokenKind::Alignof => {
                self.advance();
                self.expect(TokenKind::LParen, "'('")?;
                let (ty, _) = self.parse_type_expr()?;
                let end = self.expect(TokenKind::RParen, "')'")?.span;
                Ok(Expr::new(ExprKind::AlignOf(ty), tok.span.merge(end)))
            }
            TokenKind::Offsetof => {
                self.advance();
                self.expect(TokenKind::LParen, "'('")?;
                let (ty, _) = self.parse_type_expr()?;
                self.expect(TokenKind::Comma, "','")?;
                let (field, _) = self.expect_ident("field name")?;
                let end = self.expect(TokenKind::RParen, "')'")?.span;
                Ok(Expr::new(
                    ExprKind::OffsetOf { ty, field },
                    tok.span.merge(end),
                ))
            }
            // Allow `sbyte.Parse`, ..., `double.Parse`, `bool.Parse`, `string.Join`, `string.FromBytes`
            ref k
                if (Self::is_numeric_type_token(k)
                    || matches!(k, TokenKind::Bool | TokenKind::StringKw))
                    && matches!(self.peek_at(1).kind, TokenKind::Dot) =>
            {
                let kw = tok.kind.to_string();
                self.advance();
                Ok(Expr::new(ExprKind::Ident(kw), tok.span))
            }
            TokenKind::Ident(name) => {
                self.advance();
                Ok(Expr::new(ExprKind::Ident(name), tok.span))
            }
            TokenKind::New => self.parse_new_expr(),
            TokenKind::Stackalloc => self.parse_stackalloc_expr(),
            TokenKind::LParen => {
                let start = self.advance().span;
                let (first_name, first_expr) = self.parse_tuple_elem()?;
                if self.match_kind(TokenKind::Comma) {
                    let mut elems = vec![(first_name, first_expr)];
                    loop {
                        let (n, e) = self.parse_tuple_elem()?;
                        elems.push((n, e));
                        if !self.match_kind(TokenKind::Comma) {
                            break;
                        }
                    }
                    let end = self.expect(TokenKind::RParen, "')'")?.span;
                    Ok(Expr::new(ExprKind::TupleLit(elems), start.merge(end)))
                } else {
                    if first_name.is_some() {
                        return Err(Diagnostic::new(
                            "parse",
                            "tuple literals must have at least two elements",
                            start.merge(first_expr.span),
                        ));
                    }
                    let end = self.expect(TokenKind::RParen, "')'")?.span;
                    Ok(Expr::new(first_expr.kind, start.merge(end)))
                }
            }
            TokenKind::LBracket => {
                let start = self.advance().span;
                let mut elements = Vec::new();
                if !self.check(&TokenKind::RBracket) {
                    loop {
                        elements.push(self.parse_expr()?);
                        if !self.match_kind(TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RBracket) {
                            break;
                        }
                    }
                }
                let end = self.expect(TokenKind::RBracket, "']'")?.span;
                Ok(Expr::new(ExprKind::ArrayLit(elements), start.merge(end)))
            }
            _ => Err(Diagnostic::new(
                "parse",
                format!("unexpected token '{}'", tok.kind),
                tok.span,
            )),
        }
    }

    pub(super) fn parse_new_expr(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.expect(TokenKind::New, "'new'")?.span;
        let tok = self.peek().clone();
        let (mut base_ty, base_span) = if let Some(prim) = Self::parse_primitive_type_expr(&tok.kind)
        {
            self.advance();
            (prim, tok.span)
        } else {
            match tok.kind {
                TokenKind::LParen if self.skip_tuple_type_head(self.pos).is_some() => {
                    self.parse_tuple_type_expr()?
                }
                TokenKind::Ident(_) => {
                    let (path, mut sp) = self.parse_qualified_ident("type name")?;
                    let type_args = if self.check(&TokenKind::Lt) {
                        let (args, asp) = self.parse_type_args_list()?;
                        sp = sp.merge(asp);
                        args
                    } else {
                        Vec::new()
                    };
                    (TypeExpr::Named { path, type_args }, sp)
                }
                _ => {
                    return Err(Diagnostic::new(
                        "parse",
                        format!("expected type name after 'new', found '{}'", tok.kind),
                        tok.span,
                    ));
                }
            }
        };

        while self.match_kind(TokenKind::Question) {
            base_ty = TypeExpr::Nullable(Box::new(base_ty));
        }

        if self.match_kind(TokenKind::LParen) {
            if !matches!(base_ty, TypeExpr::Named { .. }) {
                return Err(Diagnostic::new(
                    "parse",
                    "cannot instantiate primitive type with 'new'",
                    base_span,
                ));
            }
            let args = self.parse_arg_list()?;
            let mut end = self.tokens[self.pos - 1].span;
            let initializer = if self.check(&TokenKind::LBrace) {
                let (entries, bspan) = self.parse_initializer_block()?;
                end = bspan;
                Some(entries)
            } else {
                None
            };
            return Ok(Expr::new(
                ExprKind::NewObject {
                    class_ty: base_ty,
                    args,
                    initializer,
                },
                start.merge(end),
            ));
        }

        if self.check(&TokenKind::LBrace) {
            if !matches!(base_ty, TypeExpr::Named { .. }) {
                return Err(Diagnostic::new(
                    "parse",
                    "cannot instantiate primitive type with 'new'",
                    base_span,
                ));
            }
            let (entries, bspan) = self.parse_initializer_block()?;
            return Ok(Expr::new(
                ExprKind::NewObject {
                    class_ty: base_ty,
                    args: Vec::new(),
                    initializer: Some(entries),
                },
                start.merge(bspan),
            ));
        }

        if self.match_kind(TokenKind::LBracket) {
            if self.match_kind(TokenKind::RBracket) {
                let mut elem_ty =
                    self.parse_new_array_elem_suffixes(TypeExpr::Array(Box::new(base_ty)));
                if self.check(&TokenKind::LBrace) {
                    let init_elem_ty = match elem_ty {
                        TypeExpr::Array(inner) => *inner,
                        other => other,
                    };
                    let (elements, brace_span) = self.parse_brace_array_elements()?;
                    return Ok(Expr::new(
                        ExprKind::NewArrayInit {
                            elem_ty: init_elem_ty,
                            elements,
                        },
                        start.merge(brace_span),
                    ));
                }
                if self.match_kind(TokenKind::LBracket) {
                    let size = self.parse_expr()?;
                    let mut end = self.expect(TokenKind::RBracket, "']'")?.span;
                    loop {
                        if self.match_kind(TokenKind::Question) {
                            end = self.tokens[self.pos - 1].span;
                            elem_ty = TypeExpr::Nullable(Box::new(elem_ty));
                        } else if matches!(self.peek().kind, TokenKind::LBracket)
                            && matches!(self.peek_at(1).kind, TokenKind::RBracket)
                        {
                            self.advance();
                            end = self.advance().span;
                            elem_ty = TypeExpr::Array(Box::new(elem_ty));
                        } else {
                            break;
                        }
                    }
                    return Ok(Expr::new(
                        ExprKind::NewArray {
                            elem_ty,
                            size: Box::new(size),
                        },
                        start.merge(end),
                    ));
                }
                return Err(Diagnostic::new(
                    "parse",
                    "expected '{' or '[' after array type in 'new' expression",
                    self.peek().span,
                ));
            }

            let size = self.parse_expr()?;
            let mut end = self.expect(TokenKind::RBracket, "']'")?.span;
            let mut elem_ty = base_ty;
            loop {
                if self.match_kind(TokenKind::Question) {
                    end = self.tokens[self.pos - 1].span;
                    elem_ty = TypeExpr::Nullable(Box::new(elem_ty));
                } else if matches!(self.peek().kind, TokenKind::LBracket)
                    && matches!(self.peek_at(1).kind, TokenKind::RBracket)
                {
                    self.advance();
                    end = self.advance().span;
                    elem_ty = TypeExpr::Array(Box::new(elem_ty));
                } else {
                    break;
                }
            }
            return Ok(Expr::new(
                ExprKind::NewArray {
                    elem_ty,
                    size: Box::new(size),
                },
                start.merge(end),
            ));
        }

        Err(Diagnostic::new(
            "parse",
            "expected '(', '{', or '[' after type in 'new' expression",
            self.peek().span,
        ))
    }

    pub(super) fn parse_stackalloc_expr(&mut self) -> Result<Expr, Diagnostic> {
        let start = self.expect(TokenKind::Stackalloc, "'stackalloc'")?.span;
        let (elem_ty, _) = self.parse_type_expr()?;
        self.expect(TokenKind::LBracket, "'['")?;
        let size = self.parse_expr()?;
        let end = self.expect(TokenKind::RBracket, "']'")?.span;
        Ok(Expr::new(
            ExprKind::StackAlloc {
                elem_ty,
                size: Box::new(size),
            },
            start.merge(end),
        ))
    }

    pub(super) fn parse_initializer_block(&mut self) -> Result<(Vec<InitializerEntry>, Span), Diagnostic> {
        let start = self.expect(TokenKind::LBrace, "'{'")?.span;
        let mut entries = Vec::new();
        if !self.check(&TokenKind::RBrace) {
            loop {
                let entry_start = self.peek().span;
                if self.match_kind(TokenKind::LBracket) {
                    let index = self.parse_expr()?;
                    self.expect(TokenKind::RBracket, "']'")?;
                    self.expect(TokenKind::Eq, "'='")?;
                    let value = self.parse_expr()?;
                    let sp = entry_start.merge(value.span);
                    entries.push(InitializerEntry::Index {
                        index,
                        value,
                        span: sp,
                    });
                } else if self.match_kind(TokenKind::LBrace) {
                    let mut args = Vec::new();
                    if !self.check(&TokenKind::RBrace) {
                        loop {
                            args.push(self.parse_expr()?);
                            if !self.match_kind(TokenKind::Comma) {
                                break;
                            }
                            if self.check(&TokenKind::RBrace) {
                                break;
                            }
                        }
                    }
                    let end_brace = self.expect(TokenKind::RBrace, "'}'")?.span;
                    if args.is_empty() {
                        return Err(Diagnostic::new(
                            "parse",
                            "collection initializer element group cannot be empty",
                            entry_start.merge(end_brace),
                        ));
                    }
                    entries.push(InitializerEntry::Add {
                        args,
                        span: entry_start.merge(end_brace),
                    });
                } else if matches!(self.peek().kind, TokenKind::Ident(_))
                    && matches!(self.peek_at(1).kind, TokenKind::Eq)
                {
                    let (name, _) = self.expect_ident("member name")?;
                    self.expect(TokenKind::Eq, "'='")?;
                    let value = self.parse_expr()?;
                    let sp = entry_start.merge(value.span);
                    entries.push(InitializerEntry::Member {
                        name,
                        value,
                        span: sp,
                    });
                } else {
                    let expr = self.parse_expr()?;
                    let sp = expr.span;
                    entries.push(InitializerEntry::Add {
                        args: vec![expr],
                        span: sp,
                    });
                }
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RBrace) {
                    break;
                }
            }
        }
        let end = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok((entries, start.merge(end)))
    }

    pub(super) fn parse_new_array_elem_suffixes(&mut self, mut ty: TypeExpr) -> TypeExpr {
        loop {
            if self.match_kind(TokenKind::Question) {
                ty = TypeExpr::Nullable(Box::new(ty));
            } else if matches!(self.peek().kind, TokenKind::LBracket)
                && matches!(self.peek_at(1).kind, TokenKind::RBracket)
            {
                self.advance();
                self.advance();
                ty = TypeExpr::Array(Box::new(ty));
            } else {
                break;
            }
        }
        ty
    }
}

pub(super) fn is_assignable(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Ident(_) | ExprKind::Member { .. } | ExprKind::Index { .. }
    )
}

pub(super) fn top_level_span(item: &TopLevel) -> Span {
    match item {
        TopLevel::Using(u) => u.span,
        TopLevel::Namespace(n) => n.span,
        TopLevel::Class(c) => c.span,
        TopLevel::Struct(s) => s.span,
        TopLevel::Enum(e) => e.span,
        TopLevel::Interface(i) => i.span,
        TopLevel::Function(f) => f.span,
        TopLevel::Extern(e) => e.span,
        TopLevel::Stmt(s) => stmt_span(s),
    }
}

pub(super) fn stmt_span(stmt: &Stmt) -> Span {
    match stmt {
        Stmt::VarDecl { span, .. }
        | Stmt::Deconstruct { span, .. }
        | Stmt::Block(_, span)
        | Stmt::If { span, .. }
        | Stmt::While { span, .. }
        | Stmt::For { span, .. }
        | Stmt::ForEach { span, .. }
        | Stmt::Break(span)
        | Stmt::Continue(span)
        | Stmt::Return(_, span)
        | Stmt::Try { span, .. }
        | Stmt::Throw(_, span)
        | Stmt::ExprStmt(_, span)
        | Stmt::UsingDecl { span, .. }
        | Stmt::UsingBlock { span, .. } => *span,
    }
}
