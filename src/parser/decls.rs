use super::*;

impl Parser {
    pub(super) fn parse_interface_decl(&mut self) -> Result<InterfaceDecl, Diagnostic> {
        let start_span = self.expect(TokenKind::Interface, "'interface'")?.span;
        let (name, _) = self.expect_ident("interface name")?;
        let mut type_params = self.parse_type_params()?;
        self.parse_where_clauses(&mut type_params)?;
        self.expect(TokenKind::LBrace, "'{'")?;
        let mut properties = Vec::new();
        let mut methods = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let _ = self.match_kind(TokenKind::Public);
            let member_start = self.peek().span;
            let (return_ty, ty_span) = self.parse_type_expr()?;
            let (mname, name_span) = self.expect_ident("member name")?;
            if self.match_kind(TokenKind::LBrace) {
                let mut has_get = false;
                let mut has_set = false;
                while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                    let (acc, acc_span) = self.expect_ident("'get' or 'set'")?;
                    match acc.as_str() {
                        "get" => {
                            if has_get {
                                return Err(Diagnostic::new(
                                    "parse",
                                    "duplicate 'get' accessor in interface property",
                                    acc_span,
                                ));
                            }
                            has_get = true;
                        }
                        "set" => {
                            if has_set {
                                return Err(Diagnostic::new(
                                    "parse",
                                    "duplicate 'set' accessor in interface property",
                                    acc_span,
                                ));
                            }
                            has_set = true;
                        }
                        other => {
                            return Err(Diagnostic::new(
                                "parse",
                                format!(
                                    "expected 'get' or 'set' in interface property, found '{}'",
                                    other
                                ),
                                acc_span,
                            ));
                        }
                    }
                    self.expect(TokenKind::Semicolon, "';'")?;
                }
                let end_span = self.expect(TokenKind::RBrace, "'}'")?.span;
                if !has_get && !has_set {
                    return Err(Diagnostic::new(
                        "parse",
                        "interface property must declare at least 'get;' or 'set;'",
                        member_start.merge(name_span).merge(end_span),
                    ));
                }
                properties.push(InterfacePropertyDecl {
                    ty: return_ty,
                    name: mname,
                    has_get,
                    has_set,
                    span: member_start.merge(ty_span).merge(end_span),
                });
            } else {
                let params = self.parse_param_list()?;
                let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
                methods.push(InterfaceMethodDecl {
                    return_ty,
                    name: mname,
                    params,
                    span: member_start.merge(ty_span).merge(semi),
                });
            }
        }
        let end_span = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok(InterfaceDecl {
            name,
            type_params,
            properties,
            methods,
            span: start_span.merge(end_span),
        })
    }

    pub(super) fn parse_class_decl(
        &mut self,
        is_abstract: bool,
        attrs: Vec<Attribute>,
    ) -> Result<ClassDecl, Diagnostic> {
        let start_span = self.expect(TokenKind::Class, "'class'")?.span;
        let (name, _) = self.expect_ident("class name")?;
        let mut type_params = self.parse_type_params()?;
        let bases = self.parse_base_list()?;
        self.parse_where_clauses(&mut type_params)?;
        let (fields, properties, constructors, destructor, methods, operators, indexer, end_span) =
            self.parse_class_or_struct_body(&name, "class")?;
        Ok(ClassDecl {
            attrs,
            name,
            type_params,
            is_abstract,
            bases,
            fields,
            properties,
            constructors,
            destructor,
            methods,
            operators,
            indexer,
            span: start_span.merge(end_span),
        })
    }

    pub(super) fn parse_struct_decl(&mut self, attrs: Vec<Attribute>) -> Result<StructDecl, Diagnostic> {
        let start_span = self.expect(TokenKind::Struct, "'struct'")?.span;
        let (name, _) = self.expect_ident("struct name")?;
        let mut type_params = self.parse_type_params()?;
        let interfaces = self.parse_base_list()?;
        self.parse_where_clauses(&mut type_params)?;
        let (fields, properties, constructors, _destructor, methods, operators, indexer, end_span) =
            self.parse_class_or_struct_body(&name, "struct")?;
        Ok(StructDecl {
            attrs,
            name,
            type_params,
            is_record: false,
            interfaces,
            fields,
            properties,
            constructors,
            methods,
            operators,
            indexer,
            span: start_span.merge(end_span),
        })
    }

    pub(super) fn parse_record_decl(&mut self, attrs: Vec<Attribute>) -> Result<StructDecl, Diagnostic> {
        let start_span = self.expect(TokenKind::Record, "'record'")?.span;
        let (name, name_span) = self.expect_ident("record name")?;
        let mut type_params = self.parse_type_params()?;
        let params = self.parse_param_list()?;
        for p in &params {
            if p.is_params || p.default.is_some() || p.pass_mode != ParamPassMode::Value {
                return Err(Diagnostic::new(
                    "parse",
                    "positional record fields cannot use 'params', 'ref'/'in'/'out', or default values",
                    p.span,
                ));
            }
        }
        let interfaces = self.parse_base_list()?;
        self.parse_where_clauses(&mut type_params)?;

        let mut fields = Vec::with_capacity(params.len());
        let mut ctor_body = Vec::with_capacity(params.len());
        for p in &params {
            fields.push(FieldDecl {
                visibility: Visibility::Public,
                is_static: false,
                is_const: true,
                is_weak: false,
                ty: p.ty.clone(),
                name: p.name.clone(),
                init: None,
                span: p.span,
            });
            let assign = Expr::new(
                ExprKind::Assign {
                    target: Box::new(Expr::new(
                        ExprKind::Member {
                            object: Box::new(Expr::new(ExprKind::This, p.span)),
                            name: p.name.clone(),
                        },
                        p.span,
                    )),
                    op: AssignOp::Assign,
                    value: Box::new(Expr::new(ExprKind::Ident(p.name.clone()), p.span)),
                },
                p.span,
            );
            ctor_body.push(Stmt::ExprStmt(assign, p.span));
        }

        let constructors = vec![CtorDecl {
            visibility: Visibility::Public,
            params,
            init: None,
            body: ctor_body,
            span: start_span.merge(name_span),
        }];

        let mut properties = Vec::new();
        let mut methods = Vec::new();
        let mut operators = Vec::new();
        let mut indexer: Option<IndexerDecl> = None;
        let end_span = if self.match_kind(TokenKind::Semicolon) {
            self.tokens[self.pos - 1].span
        } else if self.match_kind(TokenKind::LBrace) {
            while !self.check(&TokenKind::RBrace) && !self.is_eof() {
                let vis = if self.match_kind(TokenKind::Public) {
                    Visibility::Public
                } else if self.match_kind(TokenKind::Private) {
                    Visibility::Private
                } else if self.match_kind(TokenKind::Protected) {
                    Visibility::Protected
                } else {
                    Visibility::Public
                };
                let is_static = self.match_kind(TokenKind::Static);
                let member_start = self.peek().span;
                let (ty, ty_span) = self.parse_type_expr()?;
                if self.match_kind(TokenKind::Operator) {
                    let op_decl = self.parse_operator_decl(
                        member_start,
                        vis,
                        is_static,
                        MethodModifier::Normal,
                        false,
                        false,
                        ty,
                        ty_span,
                    )?;
                    operators.push(op_decl);
                    continue;
                }
                if self.match_kind(TokenKind::This) {
                    if indexer.is_some() {
                        return Err(Diagnostic::new(
                            "parse",
                            format!("record '{}' cannot define multiple indexers", name),
                            member_start,
                        ));
                    }
                    let idx_decl = self.parse_indexer_decl(
                        member_start,
                        vis,
                        is_static,
                        MethodModifier::Normal,
                        false,
                        false,
                        ty,
                        ty_span,
                    )?;
                    indexer = Some(idx_decl);
                    continue;
                }
                let (mname, name_span) = self.expect_ident("member name")?;
                if self.check(&TokenKind::FatArrow) || self.check(&TokenKind::LBrace) {
                    let prop = self.parse_property_decl(
                        member_start,
                        vis,
                        is_static,
                        MethodModifier::Normal,
                        false,
                        false,
                        "record",
                        ty,
                        ty_span,
                        mname,
                        name_span,
                    )?;
                    properties.push(prop);
                    continue;
                }
                let mut m_type_params = self.parse_type_params()?;
                if !self.check(&TokenKind::LParen) {
                    return Err(Diagnostic::new(
                        "parse",
                        "record bodies may only declare methods, properties, operators, or indexers (fields belong in the primary constructor)",
                        member_start,
                    ));
                }
                let mparams = self.parse_param_list()?;
                self.parse_where_clauses(&mut m_type_params)?;
                let (body, m_end) = self.parse_expr_or_block_body(&ty)?;
                methods.push(MethodDecl {
                    attrs: Vec::new(),
                    visibility: vis,
                    is_static,
                    is_extern: false,
                    modifier: MethodModifier::Normal,
                    return_ty: ty,
                    name: mname,
                    type_params: m_type_params,
                    params: mparams,
                    is_variadic: false,
                    body: Some(body),
                    span: member_start.merge(ty_span).merge(m_end),
                });
            }
            self.expect(TokenKind::RBrace, "'}'")?.span
        } else {
            let tok = self.peek();
            return Err(Diagnostic::new(
                "parse",
                format!("expected ';' or '{{' after record declaration, found '{}'", tok.kind),
                tok.span,
            ));
        };

        Ok(StructDecl {
            attrs,
            name,
            type_params,
            is_record: true,
            interfaces,
            fields,
            properties,
            constructors,
            methods,
            operators,
            indexer,
            span: start_span.merge(end_span),
        })
    }

    pub(super) fn parse_enum_decl(&mut self, attrs: Vec<Attribute>) -> Result<EnumDecl, Diagnostic> {
        let start_span = self.expect(TokenKind::Enum, "'enum'")?.span;
        let (name, _) = self.expect_ident("enum name")?;
        let mut type_params = self.parse_type_params()?;
        let mut interfaces = self.parse_base_list()?;
        let underlying_type = if !interfaces.is_empty()
            && !matches!(interfaces[0].0, TypeExpr::Named { .. })
        {
            Some(interfaces.remove(0))
        } else {
            None
        };
        self.parse_where_clauses(&mut type_params)?;
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut variants = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            if self.match_kind(TokenKind::Semicolon) {
                break;
            }
            if self.check(&TokenKind::Public)
                || self.check(&TokenKind::Private)
                || self.check(&TokenKind::Protected)
                || self.check(&TokenKind::Static)
                || self.is_func_decl_ahead()
            {
                break;
            }

            let (vname, vstart) = self.expect_ident("enum variant name")?;
            let mut vend = vstart;
            let mut fields = Vec::new();
            if self.match_kind(TokenKind::LParen) {
                if !self.check(&TokenKind::RParen) {
                    loop {
                        let (ty, ty_span) = self.parse_type_expr()?;
                        let (fname, fspan) = if matches!(self.peek().kind, TokenKind::Ident(_)) {
                            self.expect_ident("variant field name")?
                        } else {
                            (format!("_{}", fields.len()), ty_span)
                        };
                        fields.push(Param {
                            pass_mode: ParamPassMode::Value,
                            is_params: false,
                            ty,
                            name: fname,
                            default: None,
                            span: ty_span.merge(fspan),
                        });
                        if !self.match_kind(TokenKind::Comma) {
                            break;
                        }
                    }
                }
                vend = self.expect(TokenKind::RParen, "')'")?.span;
            }
            let value = if self.match_kind(TokenKind::Eq) {
                let eq_sp = self.tokens[self.pos - 1].span;
                if !fields.is_empty() {
                    return Err(Diagnostic::new(
                        "parse",
                        "enum variants with payload fields cannot specify an explicit integer value",
                        eq_sp,
                    ));
                }
                let expr = self.parse_expr()?;
                vend = expr.span;
                Some(expr)
            } else {
                None
            };
            variants.push(EnumVariantDecl {
                name: vname,
                fields,
                value,
                span: vstart.merge(vend),
            });
            let _ = self.match_kind(TokenKind::Comma);
        }

        let mut methods = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let vis = if self.match_kind(TokenKind::Public) {
                Visibility::Public
            } else if self.match_kind(TokenKind::Private) {
                Visibility::Private
            } else if self.match_kind(TokenKind::Protected) {
                Visibility::Protected
            } else {
                Visibility::Public
            };
            let is_static = self.match_kind(TokenKind::Static);
            let member_start = self.peek().span;
            let (ty, ty_span) = self.parse_type_expr()?;
            let (mname, _) = self.expect_ident("method name")?;
            let mut m_type_params = self.parse_type_params()?;
            let params = self.parse_param_list()?;
            self.parse_where_clauses(&mut m_type_params)?;
            let (body, m_end) = self.parse_expr_or_block_body(&ty)?;
            methods.push(MethodDecl {
                attrs: Vec::new(),
                visibility: vis,
                is_static,
                is_extern: false,
                modifier: MethodModifier::Normal,
                return_ty: ty,
                name: mname,
                type_params: m_type_params,
                params,
                is_variadic: false,
                body: Some(body),
                span: member_start.merge(ty_span).merge(m_end),
            });
        }

        let end_span = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok(EnumDecl {
            attrs,
            name,
            type_params,
            underlying_type,
            interfaces,
            variants,
            methods,
            span: start_span.merge(end_span),
        })
    }

    #[allow(clippy::type_complexity)]
    pub(super) fn parse_class_or_struct_body(
        &mut self,
        name: &str,
        kind_label: &str,
    ) -> Result<
        (
            Vec<FieldDecl>,
            Vec<PropertyDecl>,
            Vec<CtorDecl>,
            Option<DtorDecl>,
            Vec<MethodDecl>,
            Vec<OperatorDecl>,
            Option<IndexerDecl>,
            Span,
        ),
        Diagnostic,
    > {
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut fields = Vec::new();
        let mut properties = Vec::new();
        let mut constructors = Vec::new();
        let mut destructor = None;
        let mut methods = Vec::new();
        let mut operators = Vec::new();
        let mut indexer: Option<IndexerDecl> = None;

        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let member_attrs = if self.check(&TokenKind::LBracket) {
                self.parse_attributes()?
            } else {
                Vec::new()
            };
            let (vis, has_explicit_vis) = if self.match_kind(TokenKind::Public) {
                (Visibility::Public, true)
            } else if self.match_kind(TokenKind::Private) {
                (Visibility::Private, true)
            } else if self.match_kind(TokenKind::Protected) {
                (Visibility::Protected, true)
            } else {
                (Visibility::Public, false)
            };

            let mut is_static = false;
            let mut is_extern = false;
            let mut modifier = MethodModifier::Normal;
            let mut saw_const = false;
            let mut saw_readonly = false;
            let mut is_weak = false;
            loop {
                if self.match_kind(TokenKind::Static) {
                    let sp = self.tokens[self.pos - 1].span;
                    if is_static {
                        return Err(Diagnostic::new("parse", "duplicate 'static' modifier", sp));
                    }
                    is_static = true;
                } else if self.match_kind(TokenKind::Extern) {
                    let sp = self.tokens[self.pos - 1].span;
                    if is_extern {
                        return Err(Diagnostic::new("parse", "duplicate 'extern' modifier", sp));
                    }
                    is_extern = true;
                } else if self.match_kind(TokenKind::Virtual) {
                    let sp = self.tokens[self.pos - 1].span;
                    if modifier != MethodModifier::Normal {
                        return Err(Diagnostic::new(
                            "parse",
                            "multiple inheritance modifiers on member",
                            sp,
                        ));
                    }
                    modifier = MethodModifier::Virtual;
                } else if self.match_kind(TokenKind::Override) {
                    let sp = self.tokens[self.pos - 1].span;
                    if modifier != MethodModifier::Normal {
                        return Err(Diagnostic::new(
                            "parse",
                            "multiple inheritance modifiers on member",
                            sp,
                        ));
                    }
                    modifier = MethodModifier::Override;
                } else if self.match_kind(TokenKind::Abstract) {
                    let sp = self.tokens[self.pos - 1].span;
                    if modifier != MethodModifier::Normal {
                        return Err(Diagnostic::new(
                            "parse",
                            "multiple inheritance modifiers on member",
                            sp,
                        ));
                    }
                    modifier = MethodModifier::Abstract;
                } else if self.match_kind(TokenKind::Const) {
                    let sp = self.tokens[self.pos - 1].span;
                    if saw_const || saw_readonly {
                        return Err(Diagnostic::new(
                            "parse",
                            "duplicate 'const'/'readonly' modifier",
                            sp,
                        ));
                    }
                    saw_const = true;
                } else if self.match_kind(TokenKind::Readonly) {
                    let sp = self.tokens[self.pos - 1].span;
                    if saw_const || saw_readonly {
                        return Err(Diagnostic::new(
                            "parse",
                            "duplicate 'const'/'readonly' modifier",
                            sp,
                        ));
                    }
                    saw_readonly = true;
                } else if self.match_kind(TokenKind::Weak) {
                    let sp = self.tokens[self.pos - 1].span;
                    if is_weak {
                        return Err(Diagnostic::new(
                            "parse",
                            "duplicate 'weak' modifier",
                            sp,
                        ));
                    }
                    is_weak = true;
                } else {
                    break;
                }
            }
            let is_const = saw_const || saw_readonly;

            if self.check(&TokenKind::Tilde) {
                let dtor_start = self.advance().span;
                if has_explicit_vis
                    || is_static
                    || is_extern
                    || !member_attrs.is_empty()
                    || modifier != MethodModifier::Normal
                    || is_const
                    || is_weak
                {
                    return Err(Diagnostic::new(
                        "parse",
                        "destructors cannot have attributes, visibility, or other modifiers",
                        dtor_start,
                    ));
                }
                if kind_label != "class" {
                    return Err(Diagnostic::new(
                        "parse",
                        "structs and records cannot declare destructors",
                        dtor_start,
                    ));
                }
                let (dtor_name, name_span) = self.expect_ident("destructor class name")?;
                if dtor_name != name {
                    return Err(Diagnostic::new(
                        "parse",
                        format!(
                            "destructor name '~{}' does not match class '{}'",
                            dtor_name, name
                        ),
                        dtor_start.merge(name_span),
                    ));
                }
                self.expect(TokenKind::LParen, "'('")?;
                if !self.check(&TokenKind::RParen) {
                    return Err(Diagnostic::new(
                        "parse",
                        "destructors cannot take parameters",
                        self.peek().span,
                    ));
                }
                self.expect(TokenKind::RParen, "')'")?;
                let (body, end_span) = self.parse_block_stmts()?;
                if destructor.is_some() {
                    return Err(Diagnostic::new(
                        "parse",
                        format!("class '{}' cannot define multiple destructors", name),
                        dtor_start,
                    ));
                }
                destructor = Some(DtorDecl {
                    body,
                    span: dtor_start.merge(end_span),
                });
                continue;
            }

            let mut member_start = self.peek().span;
            if let Some(first_attr) = member_attrs.first() {
                member_start = first_attr.span.merge(member_start);
            }
            if !is_const && !is_static && !is_extern && modifier == MethodModifier::Normal {
                if let TokenKind::Ident(ident) = &self.peek().kind {
                    if ident == name && matches!(self.peek_at(1).kind, TokenKind::LParen) {
                        if !member_attrs.is_empty() {
                            return Err(Diagnostic::new(
                                "parse",
                                "attributes are not allowed on constructors",
                                member_attrs[0].span,
                            ));
                        }
                        if is_weak {
                            return Err(Diagnostic::new(
                                "parse",
                                "'weak' modifier cannot be applied to a constructor",
                                member_start,
                            ));
                        }
                        self.advance();
                        let params = self.parse_param_list()?;
                        let init = if self.match_kind(TokenKind::Colon) {
                            if self.match_kind(TokenKind::Base) {
                                let isp = self.tokens[self.pos - 1].span;
                                self.expect(TokenKind::LParen, "'('")?;
                                let args = self.parse_arg_list()?;
                                let esp = self.tokens[self.pos - 1].span;
                                Some(CtorInit::Base(args, isp.merge(esp)))
                            } else if self.match_kind(TokenKind::This) {
                                let isp = self.tokens[self.pos - 1].span;
                                self.expect(TokenKind::LParen, "'('")?;
                                let args = self.parse_arg_list()?;
                                let esp = self.tokens[self.pos - 1].span;
                                Some(CtorInit::This(args, isp.merge(esp)))
                            } else {
                                let tok = self.peek();
                                return Err(Diagnostic::new(
                                    "parse",
                                    format!(
                                        "expected 'base' or 'this' in constructor initializer, found '{}'",
                                        tok.kind
                                    ),
                                    tok.span,
                                ));
                            }
                        } else {
                            None
                        };
                        let (body, end_span) = if self.match_kind(TokenKind::FatArrow) {
                            let expr = self.parse_expr()?;
                            let es = expr.span;
                            let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
                            (vec![Stmt::ExprStmt(expr, es)], semi)
                        } else {
                            self.parse_block_stmts()?
                        };
                        constructors.push(CtorDecl {
                            visibility: vis,
                            params,
                            init,
                            body,
                            span: member_start.merge(end_span),
                        });
                        continue;
                    }
                }
            }

            let (ty, ty_span) = self.parse_type_expr()?;
            if self.match_kind(TokenKind::Operator) {
                if is_extern || !member_attrs.is_empty() {
                    return Err(Diagnostic::new(
                        "parse",
                        "attributes and 'extern' cannot be applied to operators",
                        member_start,
                    ));
                }
                let op_decl = self.parse_operator_decl(
                    member_start,
                    vis,
                    is_static,
                    modifier,
                    is_const,
                    is_weak,
                    ty,
                    ty_span,
                )?;
                operators.push(op_decl);
                continue;
            }
            if self.match_kind(TokenKind::This) {
                if is_extern || !member_attrs.is_empty() {
                    return Err(Diagnostic::new(
                        "parse",
                        "attributes and 'extern' cannot be applied to indexers",
                        member_start,
                    ));
                }
                if indexer.is_some() {
                    return Err(Diagnostic::new(
                        "parse",
                        format!("{} '{}' cannot define multiple indexers", kind_label, name),
                        member_start,
                    ));
                }
                let idx_decl = self.parse_indexer_decl(
                    member_start,
                    vis,
                    is_static,
                    modifier,
                    is_const,
                    is_weak,
                    ty,
                    ty_span,
                )?;
                indexer = Some(idx_decl);
                continue;
            }

            let (member_name, name_span) = self.expect_ident("member name")?;

            if self.check(&TokenKind::Lt) || self.check(&TokenKind::LParen) {
                if is_const {
                    return Err(Diagnostic::new(
                        "parse",
                        "'const'/'readonly' modifier cannot be applied to a method",
                        member_start,
                    ));
                }
                if is_weak {
                    return Err(Diagnostic::new(
                        "parse",
                        "'weak' modifier cannot be applied to a method",
                        member_start,
                    ));
                }
                if is_extern {
                    if !is_static {
                        return Err(Diagnostic::new(
                            "parse",
                            "extern methods must be declared 'static'",
                            member_start,
                        ));
                    }
                    if modifier != MethodModifier::Normal {
                        return Err(Diagnostic::new(
                            "parse",
                            "extern methods cannot be 'virtual', 'override', or 'abstract'",
                            member_start,
                        ));
                    }
                } else if !member_attrs.is_empty() {
                    return Err(Diagnostic::new(
                        "parse",
                        "attributes on type members are only allowed on 'static extern' methods",
                        member_attrs[0].span,
                    ));
                }
                if is_static && modifier != MethodModifier::Normal {
                    return Err(Diagnostic::new(
                        "parse",
                        "static methods cannot be 'virtual', 'override', or 'abstract'",
                        member_start,
                    ));
                }
                if kind_label != "class" && modifier != MethodModifier::Normal {
                    return Err(Diagnostic::new(
                        "parse",
                        format!("{} methods cannot be 'virtual', 'override', or 'abstract'", kind_label),
                        member_start,
                    ));
                }
                let mut m_type_params = self.parse_type_params()?;
                if is_extern && !m_type_params.is_empty() {
                    return Err(Diagnostic::new(
                        "parse",
                        "extern methods cannot have generic type parameters",
                        member_start,
                    ));
                }
                let (params, is_variadic) = self.parse_param_list_ex(is_extern)?;
                self.parse_where_clauses(&mut m_type_params)?;
                let (body, end_span) = if is_extern {
                    if self.check(&TokenKind::LBrace) || self.check(&TokenKind::FatArrow) {
                        return Err(Diagnostic::new(
                            "parse",
                            "extern methods cannot have a body; terminate with ';'",
                            self.peek().span,
                        ));
                    }
                    let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
                    (None, semi)
                } else if modifier == MethodModifier::Abstract {
                    let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
                    (None, semi)
                } else {
                    let (b, end) = self.parse_expr_or_block_body(&ty)?;
                    (Some(b), end)
                };
                methods.push(MethodDecl {
                    attrs: member_attrs,
                    visibility: vis,
                    is_static,
                    is_extern,
                    modifier,
                    return_ty: ty,
                    name: member_name,
                    type_params: m_type_params,
                    params,
                    is_variadic,
                    body,
                    span: member_start.merge(ty_span).merge(end_span),
                });
            } else if self.check(&TokenKind::FatArrow) || self.check(&TokenKind::LBrace) {
                if is_extern || !member_attrs.is_empty() {
                    return Err(Diagnostic::new(
                        "parse",
                        "attributes and 'extern' cannot be applied to properties",
                        member_start,
                    ));
                }
                let prop = self.parse_property_decl(
                    member_start,
                    vis,
                    is_static,
                    modifier,
                    is_const,
                    is_weak,
                    kind_label,
                    ty,
                    ty_span,
                    member_name,
                    name_span,
                )?;
                properties.push(prop);
            } else {
                if is_extern || !member_attrs.is_empty() {
                    return Err(Diagnostic::new(
                        "parse",
                        "attributes and 'extern' cannot be applied to fields",
                        member_start,
                    ));
                }
                let effective_static = is_static || saw_const;
                if modifier != MethodModifier::Normal {
                    return Err(Diagnostic::new(
                        "parse",
                        "fields cannot be 'virtual', 'override', or 'abstract'",
                        member_start,
                    ));
                }
                if is_weak && kind_label != "class" {
                    return Err(Diagnostic::new(
                        "parse",
                        "'weak' modifier is only allowed on class fields and variables; use 'Weak<T>' inside structs/records",
                        member_start,
                    ));
                }
                if is_weak && saw_const {
                    return Err(Diagnostic::new(
                        "parse",
                        "'const' fields cannot be 'weak'",
                        member_start,
                    ));
                }
                let init = if self.match_kind(TokenKind::Eq) {
                    Some(self.parse_var_init_expr()?)
                } else {
                    None
                };
                let semi_span = self.expect(TokenKind::Semicolon, "';'")?.span;
                if saw_const && init.is_none() {
                    return Err(Diagnostic::new(
                        "parse",
                        "'const' field requires an initializer",
                        member_start.merge(name_span),
                    ));
                }
                if is_static && saw_readonly && init.is_none() {
                    return Err(Diagnostic::new(
                        "parse",
                        "'static readonly' field requires an initializer",
                        member_start.merge(name_span),
                    ));
                }
                fields.push(FieldDecl {
                    visibility: vis,
                    is_static: effective_static,
                    is_const,
                    is_weak,
                    ty,
                    name: member_name,
                    init,
                    span: member_start.merge(name_span).merge(semi_span),
                });
            }
        }

        let end_span = self.expect(TokenKind::RBrace, "'}'")?.span;
        Ok((
            fields,
            properties,
            constructors,
            destructor,
            methods,
            operators,
            indexer,
            end_span,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_property_decl(
        &mut self,
        member_start: Span,
        vis: Visibility,
        is_static: bool,
        modifier: MethodModifier,
        is_const: bool,
        is_weak: bool,
        kind_label: &str,
        ty: TypeExpr,
        ty_span: Span,
        name: String,
        name_span: Span,
    ) -> Result<PropertyDecl, Diagnostic> {
        if is_const {
            return Err(Diagnostic::new(
                "parse",
                "properties cannot use 'const' or 'readonly'",
                member_start,
            ));
        }
        if is_weak {
            return Err(Diagnostic::new(
                "parse",
                "properties cannot use 'weak'",
                member_start,
            ));
        }
        if is_static && modifier != MethodModifier::Normal {
            return Err(Diagnostic::new(
                "parse",
                "static properties cannot be 'virtual', 'override', or 'abstract'",
                member_start,
            ));
        }
        if kind_label != "class" && modifier != MethodModifier::Normal {
            return Err(Diagnostic::new(
                "parse",
                format!(
                    "{} properties cannot be 'virtual', 'override', or 'abstract'",
                    kind_label
                ),
                member_start,
            ));
        }

        if self.match_kind(TokenKind::FatArrow) {
            if modifier == MethodModifier::Abstract {
                return Err(Diagnostic::new(
                    "parse",
                    "abstract properties cannot have an expression body",
                    member_start,
                ));
            }
            let expr = self.parse_expr()?;
            let es = expr.span;
            let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
            return Ok(PropertyDecl {
                visibility: vis,
                is_static,
                modifier,
                ty,
                name,
                getter: Some(PropertyAccessorDecl {
                    visibility: None,
                    body: PropertyAccessorBody::Expr(expr),
                    span: es,
                }),
                setter: None,
                setter_is_init: false,
                init: None,
                span: member_start.merge(ty_span).merge(semi),
            });
        }

        self.expect(TokenKind::LBrace, "'{'")?;
        let mut getter: Option<PropertyAccessorDecl> = None;
        let mut setter: Option<PropertyAccessorDecl> = None;
        let mut setter_is_init = false;
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let acc_start = self.peek().span;
            let acc_vis = if self.match_kind(TokenKind::Public) {
                Some(Visibility::Public)
            } else if self.match_kind(TokenKind::Private) {
                Some(Visibility::Private)
            } else if self.match_kind(TokenKind::Protected) {
                Some(Visibility::Protected)
            } else {
                None
            };
            let (acc_name, acc_span) = self.expect_ident("'get', 'set', or 'init'")?;
            let (body, acc_end) = if self.match_kind(TokenKind::Semicolon) {
                (PropertyAccessorBody::Auto, self.tokens[self.pos - 1].span)
            } else if self.match_kind(TokenKind::FatArrow) {
                let expr = self.parse_expr()?;
                let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
                (PropertyAccessorBody::Expr(expr), semi)
            } else {
                let (stmts, bend) = self.parse_block_stmts()?;
                (PropertyAccessorBody::Block(stmts), bend)
            };
            if modifier == MethodModifier::Abstract && !matches!(body, PropertyAccessorBody::Auto)
            {
                return Err(Diagnostic::new(
                    "parse",
                    "abstract property accessors cannot declare a body",
                    acc_span,
                ));
            }
            let acc_decl = PropertyAccessorDecl {
                visibility: acc_vis,
                body,
                span: acc_start.merge(acc_end),
            };
            match acc_name.as_str() {
                "get" => {
                    if getter.is_some() {
                        return Err(Diagnostic::new(
                            "parse",
                            "duplicate 'get' accessor in property",
                            acc_span,
                        ));
                    }
                    getter = Some(acc_decl);
                }
                "set" | "init" => {
                    if setter.is_some() {
                        return Err(Diagnostic::new(
                            "parse",
                            "property cannot declare multiple 'set'/'init' accessors",
                            acc_span,
                        ));
                    }
                    let is_init = acc_name == "init";
                    if is_init && is_static {
                        return Err(Diagnostic::new(
                            "parse",
                            "static properties cannot use 'init' accessor",
                            acc_span,
                        ));
                    }
                    setter_is_init = is_init;
                    setter = Some(acc_decl);
                }
                other => {
                    return Err(Diagnostic::new(
                        "parse",
                        format!(
                            "expected 'get', 'set', or 'init' in property, found '{}'",
                            other
                        ),
                        acc_span,
                    ));
                }
            }
        }
        let mut end_span = self.expect(TokenKind::RBrace, "'}'")?.span;
        if getter.is_none() && setter.is_none() {
            return Err(Diagnostic::new(
                "parse",
                "property must declare at least one 'get', 'set', or 'init' accessor",
                member_start.merge(name_span).merge(end_span),
            ));
        }
        if setter
            .as_ref()
            .is_some_and(|s| matches!(s.body, PropertyAccessorBody::Auto))
            && getter.is_none()
        {
            return Err(Diagnostic::new(
                "parse",
                "auto-implemented properties must also declare a 'get' accessor",
                member_start.merge(name_span).merge(end_span),
            ));
        }

        let init = if self.match_kind(TokenKind::Eq) {
            if modifier == MethodModifier::Abstract {
                return Err(Diagnostic::new(
                    "parse",
                    "abstract properties cannot have an initializer",
                    member_start.merge(name_span),
                ));
            }
            let all_auto = getter
                .as_ref()
                .is_none_or(|g| matches!(g.body, PropertyAccessorBody::Auto))
                && setter
                    .as_ref()
                    .is_none_or(|s| matches!(s.body, PropertyAccessorBody::Auto));
            if !all_auto {
                return Err(Diagnostic::new(
                    "parse",
                    "only auto-implemented properties can have an initializer",
                    member_start.merge(name_span),
                ));
            }
            let init_expr = self.parse_var_init_expr()?;
            end_span = self.expect(TokenKind::Semicolon, "';'")?.span;
            Some(init_expr)
        } else {
            None
        };

        Ok(PropertyDecl {
            visibility: vis,
            is_static,
            modifier,
            ty,
            name,
            getter,
            setter,
            setter_is_init,
            init,
            span: member_start.merge(ty_span).merge(end_span),
        })
    }

    pub(super) fn parse_expr_or_block_body(&mut self, return_ty: &TypeExpr) -> Result<(Vec<Stmt>, Span), Diagnostic> {
        if self.match_kind(TokenKind::FatArrow) {
            let expr = self.parse_expr()?;
            let es = expr.span;
            let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
            let stmt = if *return_ty == TypeExpr::Void {
                Stmt::ExprStmt(expr, es)
            } else {
                Stmt::Return(Some(expr), es)
            };
            Ok((vec![stmt], semi))
        } else {
            self.parse_block_stmts()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_operator_decl(
        &mut self,
        member_start: Span,
        vis: Visibility,
        is_static: bool,
        modifier: MethodModifier,
        is_const: bool,
        is_weak: bool,
        return_ty: TypeExpr,
        ty_span: Span,
    ) -> Result<OperatorDecl, Diagnostic> {
        if !is_static || vis != Visibility::Public {
            return Err(Diagnostic::new(
                "parse",
                "overloaded operators must be declared 'public static'",
                member_start,
            ));
        }
        if modifier != MethodModifier::Normal || is_const || is_weak {
            return Err(Diagnostic::new(
                "parse",
                "operators cannot use 'virtual', 'override', 'abstract', 'const', or 'weak'",
                member_start,
            ));
        }

        let op_tok = self.peek().clone();
        self.advance();
        let params = self.parse_param_list()?;
        let op = match op_tok.kind {
            TokenKind::Plus => match params.len() {
                1 => OverloadOp::UnaryPos,
                2 => OverloadOp::Add,
                _ => {
                    return Err(Diagnostic::new(
                        "parse",
                        "operator '+' expects 1 (unary) or 2 (binary) parameters",
                        op_tok.span,
                    ));
                }
            },
            TokenKind::Minus => match params.len() {
                1 => OverloadOp::UnaryNeg,
                2 => OverloadOp::Sub,
                _ => {
                    return Err(Diagnostic::new(
                        "parse",
                        "operator '-' expects 1 (unary) or 2 (binary) parameters",
                        op_tok.span,
                    ));
                }
            },
            TokenKind::Star => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Mul
            }
            TokenKind::Slash => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Div
            }
            TokenKind::Percent => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Mod
            }
            TokenKind::Amp => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::BitAnd
            }
            TokenKind::Pipe => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::BitOr
            }
            TokenKind::Caret => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::BitXor
            }
            TokenKind::Shl => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Shl
            }
            TokenKind::Shr => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Shr
            }
            TokenKind::EqEq => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Eq
            }
            TokenKind::BangEq => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Ne
            }
            TokenKind::Lt => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Lt
            }
            TokenKind::LtEq => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Le
            }
            TokenKind::Gt => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Gt
            }
            TokenKind::GtEq => {
                Self::require_op_arity(&op_tok, params.len(), 2)?;
                OverloadOp::Ge
            }
            TokenKind::Tilde => {
                Self::require_op_arity(&op_tok, params.len(), 1)?;
                OverloadOp::BitNot
            }
            TokenKind::Bang => {
                Self::require_op_arity(&op_tok, params.len(), 1)?;
                OverloadOp::Not
            }
            other => {
                return Err(Diagnostic::new(
                    "parse",
                    format!("operator '{}' cannot be overloaded", other),
                    op_tok.span,
                ));
            }
        };

        let (body, end_span) = self.parse_block_stmts()?;
        Ok(OperatorDecl {
            visibility: vis,
            return_ty,
            op,
            params,
            body,
            span: member_start.merge(ty_span).merge(end_span),
        })
    }

    pub(super) fn require_op_arity(op_tok: &Token, got: usize, expected: usize) -> Result<(), Diagnostic> {
        if got == expected {
            Ok(())
        } else {
            Err(Diagnostic::new(
                "parse",
                format!(
                    "operator '{}' expects {} parameter(s), found {}",
                    op_tok.kind, expected, got
                ),
                op_tok.span,
            ))
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn parse_indexer_decl(
        &mut self,
        member_start: Span,
        vis: Visibility,
        is_static: bool,
        modifier: MethodModifier,
        is_const: bool,
        is_weak: bool,
        value_ty: TypeExpr,
        ty_span: Span,
    ) -> Result<IndexerDecl, Diagnostic> {
        if is_static || modifier != MethodModifier::Normal || is_const || is_weak {
            return Err(Diagnostic::new(
                "parse",
                "indexers cannot use 'static', 'virtual', 'override', 'abstract', 'const', or 'weak'",
                member_start,
            ));
        }
        self.expect(TokenKind::LBracket, "'['")?;
        let (key_ty, key_span) = self.parse_type_expr()?;
        let (key_name, key_name_span) = self.expect_ident("indexer parameter name")?;
        let key_param = Param {
            pass_mode: ParamPassMode::Value,
            is_params: false,
            ty: key_ty,
            name: key_name,
            default: None,
            span: key_span.merge(key_name_span),
        };
        self.expect(TokenKind::RBracket, "']'")?;
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut getter: Option<Vec<Stmt>> = None;
        let mut setter: Option<Vec<Stmt>> = None;
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let (acc_name, acc_span) = self.expect_ident("'get' or 'set'")?;
            match acc_name.as_str() {
                "get" => {
                    if getter.is_some() {
                        return Err(Diagnostic::new(
                            "parse",
                            "duplicate 'get' accessor in indexer",
                            acc_span,
                        ));
                    }
                    let stmts = if self.match_kind(TokenKind::FatArrow) {
                        let expr = self.parse_expr()?;
                        let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
                        vec![Stmt::Return(Some(expr), acc_span.merge(semi))]
                    } else {
                        self.parse_block_stmts()?.0
                    };
                    getter = Some(stmts);
                }
                "set" => {
                    if setter.is_some() {
                        return Err(Diagnostic::new(
                            "parse",
                            "duplicate 'set' accessor in indexer",
                            acc_span,
                        ));
                    }
                    let stmts = if self.match_kind(TokenKind::FatArrow) {
                        let expr = self.parse_expr()?;
                        let semi = self.expect(TokenKind::Semicolon, "';'")?.span;
                        vec![Stmt::ExprStmt(expr, acc_span.merge(semi))]
                    } else {
                        self.parse_block_stmts()?.0
                    };
                    setter = Some(stmts);
                }
                other => {
                    return Err(Diagnostic::new(
                        "parse",
                        format!("expected 'get' or 'set' in indexer, found '{}'", other),
                        acc_span,
                    ));
                }
            }
        }
        let end_span = self.expect(TokenKind::RBrace, "'}'")?.span;
        if getter.is_none() && setter.is_none() {
            return Err(Diagnostic::new(
                "parse",
                "indexer must declare at least one 'get' or 'set' accessor",
                member_start.merge(end_span),
            ));
        }

        Ok(IndexerDecl {
            visibility: vis,
            value_ty,
            key_param,
            getter,
            setter,
            span: member_start.merge(ty_span).merge(end_span),
        })
    }

    pub(super) fn parse_extern_decl(
        &mut self,
        attrs: Vec<Attribute>,
    ) -> Result<ExternDecl, Diagnostic> {
        let ext_span = self.expect(TokenKind::Extern, "'extern'")?.span;
        let start_span = attrs.first().map(|a| a.span).unwrap_or(ext_span);
        if matches!(
            self.peek().kind,
            TokenKind::Static | TokenKind::Public | TokenKind::Private | TokenKind::Protected
        ) {
            return Err(Diagnostic::new(
                "parse",
                "top-level extern declarations use `[Extern(...)] extern ReturnType Name(...);` without 'static' or visibility modifiers",
                self.peek().span,
            ));
        }
        let (return_ty, _) = self.parse_type_expr()?;
        let (name, _) = self.expect_ident("extern function name")?;
        if self.check(&TokenKind::Lt) {
            return Err(Diagnostic::new(
                "parse",
                "extern declarations cannot have generic type parameters",
                self.peek().span,
            ));
        }
        let (params, is_variadic) = self.parse_param_list_ex(true)?;
        if self.check(&TokenKind::LBrace) || self.check(&TokenKind::FatArrow) {
            return Err(Diagnostic::new(
                "parse",
                "extern declarations cannot have a body; terminate with ';'",
                self.peek().span,
            ));
        }
        let end_span = self.expect(TokenKind::Semicolon, "';'")?.span;
        Ok(ExternDecl {
            attrs,
            return_ty,
            name,
            params,
            is_variadic,
            span: start_span.merge(end_span),
        })
    }

    pub(super) fn parse_func_decl(&mut self) -> Result<FuncDecl, Diagnostic> {
        let (return_ty, start_span) = self.parse_type_expr()?;
        let (name, _) = self.expect_ident("function name")?;
        let mut type_params = self.parse_type_params()?;
        let params = self.parse_param_list()?;
        self.parse_where_clauses(&mut type_params)?;
        let (body, end_span) = self.parse_expr_or_block_body(&return_ty)?;
        Ok(FuncDecl {
            return_ty,
            name,
            type_params,
            params,
            body,
            span: start_span.merge(end_span),
        })
    }

    pub(super) fn parse_param_list(&mut self) -> Result<Vec<Param>, Diagnostic> {
        let (params, _) = self.parse_param_list_ex(false)?;
        Ok(params)
    }

    pub(super) fn parse_param_list_ex(
        &mut self,
        allow_variadic: bool,
    ) -> Result<(Vec<Param>, bool), Diagnostic> {
        self.expect(TokenKind::LParen, "'('")?;
        let mut params = Vec::new();
        let mut saw_default = false;
        let mut saw_params = false;
        let mut is_variadic = false;
        if !self.check(&TokenKind::RParen) {
            loop {
                let param_start = self.peek().span;
                if self.match_kind(TokenKind::Ellipsis) {
                    if !allow_variadic {
                        return Err(Diagnostic::new(
                            "parse",
                            "variadic '...' parameter is only allowed in extern declarations",
                            param_start,
                        ));
                    }
                    if saw_params {
                        return Err(Diagnostic::new(
                            "parse",
                            "variadic '...' cannot be combined with 'params'",
                            param_start,
                        ));
                    }
                    is_variadic = true;
                    if self.check(&TokenKind::Comma) {
                        return Err(Diagnostic::new(
                            "parse",
                            "variadic '...' must be the last item in the parameter list",
                            self.peek().span,
                        ));
                    }
                    break;
                }
                let pass_mode = if self.match_kind(TokenKind::Ref) {
                    ParamPassMode::Ref
                } else if self.match_kind(TokenKind::In) {
                    ParamPassMode::In
                } else if self.match_kind(TokenKind::Out) {
                    ParamPassMode::Out
                } else {
                    ParamPassMode::Value
                };
                let is_params = self.match_kind(TokenKind::Params);
                if pass_mode != ParamPassMode::Value
                    && (is_params
                        || matches!(
                            self.peek().kind,
                            TokenKind::Ref | TokenKind::In | TokenKind::Out
                        ))
                {
                    return Err(Diagnostic::new(
                        "parse",
                        "invalid combination of parameter modifiers ('ref'/'in'/'out'/'params')",
                        param_start,
                    ));
                }
                if is_params
                    && matches!(
                        self.peek().kind,
                        TokenKind::Ref | TokenKind::In | TokenKind::Out
                    )
                {
                    return Err(Diagnostic::new(
                        "parse",
                        "'params' cannot be combined with 'ref', 'in', or 'out'",
                        param_start,
                    ));
                }
                if saw_params {
                    return Err(Diagnostic::new(
                        "parse",
                        "a 'params' parameter must be the last parameter in a parameter list",
                        param_start,
                    ));
                }
                if is_params {
                    saw_params = true;
                }
                let (ty, ty_span) = self.parse_type_expr()?;
                if is_params && !matches!(ty, TypeExpr::Array(_)) {
                    return Err(Diagnostic::new(
                        "parse",
                        "the parameter type following 'params' must be an array type",
                        ty_span,
                    ));
                }
                let (name, name_span) = self.expect_ident("parameter name")?;
                let mut end_span = name_span;
                let default = if self.match_kind(TokenKind::Eq) {
                    if is_params {
                        return Err(Diagnostic::new(
                            "parse",
                            "a 'params' parameter cannot have a default value",
                            self.tokens[self.pos - 1].span,
                        ));
                    }
                    if pass_mode != ParamPassMode::Value {
                        return Err(Diagnostic::new(
                            "parse",
                            format!(
                                "a '{}' parameter cannot have a default value",
                                pass_mode.keyword_str()
                            ),
                            self.tokens[self.pos - 1].span,
                        ));
                    }
                    saw_default = true;
                    let expr = self.parse_expr()?;
                    end_span = expr.span;
                    Some(expr)
                } else {
                    if saw_default && !is_params {
                        return Err(Diagnostic::new(
                            "parse",
                            "optional parameters must appear after all required parameters",
                            name_span,
                        ));
                    }
                    None
                };
                params.push(Param {
                    pass_mode,
                    is_params,
                    ty,
                    name,
                    default,
                    span: param_start.merge(ty_span).merge(end_span),
                });
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen, "')'")?;
        Ok((params, is_variadic))
    }

}
