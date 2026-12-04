use super::*;

impl Parser {
    pub(super) fn parse_using_decl(&mut self) -> Result<UsingDecl, Diagnostic> {
        let start = self.expect(TokenKind::Using, "'using'")?.span;
        let kind = if let TokenKind::StringLit(file_path) = self.peek().kind.clone() {
            self.advance();
            UsingKind::File(file_path)
        } else if matches!(self.peek().kind, TokenKind::Ident(_))
            && matches!(self.peek_at(1).kind, TokenKind::Eq)
        {
            let (alias, _) = self.expect_ident("using alias")?;
            self.expect(TokenKind::Eq, "'='")?;
            let (path, _) = self.parse_qualified_ident("namespace or type path")?;
            UsingKind::Alias { alias, path }
        } else {
            let (path, _) = self.parse_qualified_ident("namespace path")?;
            UsingKind::Namespace(path)
        };
        let end = self.expect(TokenKind::Semicolon, "';'")?.span;
        Ok(UsingDecl {
            kind,
            span: start.merge(end),
        })
    }

    pub(super) fn parse_namespace_decl(&mut self) -> Result<NamespaceDecl, Diagnostic> {
        let start = self.expect(TokenKind::Namespace, "'namespace'")?.span;
        let (path, path_span) = self.parse_qualified_ident("namespace name")?;
        if self.match_kind(TokenKind::Semicolon) {
            let semi_span = self.tokens[self.pos - 1].span;
            let mut items = Vec::new();
            let mut last_span = semi_span;
            while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                let item = self.parse_top_level()?;
                last_span = top_level_span(&item);
                items.push(item);
            }
            Ok(NamespaceDecl {
                path,
                items,
                is_file_scoped: true,
                span: start.merge(last_span),
            })
        } else if self.match_kind(TokenKind::LBrace) {
            let mut items = Vec::new();
            while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                items.push(self.parse_top_level()?);
            }
            let end = self.expect(TokenKind::RBrace, "'}'")?.span;
            Ok(NamespaceDecl {
                path,
                items,
                is_file_scoped: false,
                span: start.merge(path_span).merge(end),
            })
        } else {
            let tok = self.peek();
            Err(Diagnostic::new(
                "parse",
                format!("expected '{{' or ';' after namespace name, found '{}'", tok.kind),
                tok.span,
            ))
        }
    }

    pub(super) fn parse_type_params(&mut self) -> Result<Vec<TypeParam>, Diagnostic> {
        let mut params = Vec::new();
        if !self.match_kind(TokenKind::Lt) {
            return Ok(params);
        }
        loop {
            let (name, span) = self.expect_ident("type parameter name")?;
            params.push(TypeParam {
                name,
                constraints: Vec::new(),
                span,
            });
            if !self.match_kind(TokenKind::Comma) {
                break;
            }
        }
        self.expect_gt_in_type()?;
        Ok(params)
    }

    pub(super) fn parse_where_clauses(&mut self, type_params: &mut [TypeParam]) -> Result<(), Diagnostic> {
        while matches!(&self.peek().kind, TokenKind::Ident(s) if s == "where") {
            let wspan = self.advance().span;
            let (pname, pspan) = self.expect_ident("type parameter name after 'where'")?;
            let Some(tp) = type_params.iter_mut().find(|p| p.name == pname) else {
                return Err(Diagnostic::new(
                    "parse",
                    format!("unknown type parameter '{}' in 'where' constraint", pname),
                    wspan.merge(pspan),
                ));
            };
            self.expect(TokenKind::Colon, "':'")?;
            loop {
                let (constraint, cspan) = if self.match_kind(TokenKind::Struct) {
                    (GenericConstraint::Struct, self.tokens[self.pos - 1].span)
                } else if self.match_kind(TokenKind::Class) {
                    (GenericConstraint::Class, self.tokens[self.pos - 1].span)
                } else if self.match_kind(TokenKind::New) {
                    let nsp = self.tokens[self.pos - 1].span;
                    self.expect(TokenKind::LParen, "'('")?;
                    let r = self.expect(TokenKind::RParen, "')'")?.span;
                    (GenericConstraint::New, nsp.merge(r))
                } else if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "unmanaged") {
                    let sp = self.advance().span;
                    (GenericConstraint::Unmanaged, sp)
                } else if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "notnull") {
                    let sp = self.advance().span;
                    (GenericConstraint::NotNull, sp)
                } else {
                    let (bound_ty, bspan) = self.parse_type_expr()?;
                    (GenericConstraint::BaseType(bound_ty), bspan)
                };
                tp.constraints.push((constraint, cspan));
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
            }
        }
        Ok(())
    }

    pub(super) fn parse_type_args_list(&mut self) -> Result<(Vec<TypeExpr>, Span), Diagnostic> {
        let start = self.expect(TokenKind::Lt, "'<'")?.span;
        let mut args = Vec::new();
        loop {
            let (ty, _) = self.parse_type_expr()?;
            args.push(ty);
            if !self.match_kind(TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect_gt_in_type()?;
        Ok((args, start.merge(end)))
    }

    pub(super) fn parse_primitive_type_expr(kind: &TokenKind) -> Option<TypeExpr> {
        match kind {
            TokenKind::SByte => Some(TypeExpr::SByte),
            TokenKind::Byte => Some(TypeExpr::Byte),
            TokenKind::Short => Some(TypeExpr::Short),
            TokenKind::UShort => Some(TypeExpr::UShort),
            TokenKind::Int => Some(TypeExpr::Int),
            TokenKind::UInt => Some(TypeExpr::UInt),
            TokenKind::Long => Some(TypeExpr::Long),
            TokenKind::ULong => Some(TypeExpr::ULong),
            TokenKind::NInt => Some(TypeExpr::NInt),
            TokenKind::NUInt => Some(TypeExpr::NUInt),
            TokenKind::Float => Some(TypeExpr::Float),
            TokenKind::Double => Some(TypeExpr::Double),
            TokenKind::Bool => Some(TypeExpr::Bool),
            TokenKind::StringKw => Some(TypeExpr::String),
            _ => None,
        }
    }

    pub(super) fn parse_tuple_type_expr(&mut self) -> Result<(TypeExpr, Span), Diagnostic> {
        let start = self.expect(TokenKind::LParen, "'('")?.span;
        let mut elems = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let (ety, _) = self.parse_type_expr()?;
                let ename = if matches!(self.peek().kind, TokenKind::Ident(_))
                    && matches!(self.peek_at(1).kind, TokenKind::Comma | TokenKind::RParen)
                {
                    Some(self.expect_ident("tuple element name")?.0)
                } else {
                    None
                };
                elems.push((ename, ety));
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
            }
        }
        let end = self.expect(TokenKind::RParen, "')'")?.span;
        if elems.len() < 2 {
            return Err(Diagnostic::new(
                "parse",
                "tuple types must have at least two elements",
                start.merge(end),
            ));
        }
        Ok((TypeExpr::Tuple(elems), start.merge(end)))
    }

    pub(super) fn parse_type_expr(&mut self) -> Result<(TypeExpr, Span), Diagnostic> {
        let tok = self.peek().clone();
        let (mut ty, mut span) = if let Some(prim) = Self::parse_primitive_type_expr(&tok.kind) {
            self.advance();
            (prim, tok.span)
        } else {
            match &tok.kind {
                TokenKind::Void => {
                    self.advance();
                    (TypeExpr::Void, tok.span)
                }
                TokenKind::LParen => self.parse_tuple_type_expr()?,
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
                        format!("expected type name, found '{}'", tok.kind),
                        tok.span,
                    ));
                }
            }
        };

        loop {
            if self.match_kind(TokenKind::Question) {
                let qspan = self.tokens[self.pos - 1].span;
                span = span.merge(qspan);
                ty = TypeExpr::Nullable(Box::new(ty));
            } else if matches!(self.peek().kind, TokenKind::LBracket)
                && matches!(self.peek_at(1).kind, TokenKind::RBracket)
            {
                self.advance(); // [
                let rbr = self.advance().span; // ]
                span = span.merge(rbr);
                ty = TypeExpr::Array(Box::new(ty));
            } else {
                break;
            }
        }

        Ok((ty, span))
    }

    pub(super) fn parse_base_list(&mut self) -> Result<Vec<(TypeExpr, Span)>, Diagnostic> {
        let mut bases = Vec::new();
        if self.match_kind(TokenKind::Colon) {
            loop {
                let (bty, bspan) = self.parse_type_expr()?;
                bases.push((bty, bspan));
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
            }
        }
        Ok(bases)
    }

}
