use super::*;
use super::builtins::*;
use super::fn_ctx::*;
use super::resolve::*;

impl<'a> FnChecker<'a> {
    pub(super) fn check_stmt(&mut self, stmt: &Stmt) -> Result<TypedStmt, Diagnostic> {
        match stmt {
            Stmt::VarDecl {
                is_const,
                is_weak,
                ty,
                name,
                init,
                span,
            } => {
                let (decl_ty, checked_init) = match (ty, init) {
                    (Some(te), Some(init_expr)) => {
                        let t = self.resolve_value_type(te, *span)?;
                        if *is_weak {
                            validate_weak_storage_type(
                                &t,
                                &self.env.classes,
                                &self.env.enums,
                                &self.env.interfaces,
                                *span,
                            )?;
                        }
                        let checked = self.check_expr_expect(init_expr, &t)?;
                        (t, Some(checked))
                    }
                    (Some(te), None) => {
                        let t = self.resolve_value_type(te, *span)?;
                        if *is_weak {
                            validate_weak_storage_type(
                                &t,
                                &self.env.classes,
                                &self.env.enums,
                                &self.env.interfaces,
                                *span,
                            )?;
                        } else if t.requires_explicit_init(&self.env.classes, &self.env.enums) {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "variable '{}' of type '{}' must be initialized (or use '{}?')",
                                    name,
                                    self.fmt_ty(&t),
                                    self.fmt_ty(&t)
                                ),
                                *span,
                            ));
                        }
                        (t, None)
                    }
                    (None, Some(init_expr)) => {
                        if *is_weak {
                            return Err(Diagnostic::new(
                                "type",
                                "'weak' variable declaration requires an explicit nullable reference type",
                                *span,
                            ));
                        }
                        let checked = self.check_expr(init_expr)?;
                        if checked.ty == Type::Void
                            || checked.ty == Type::Null
                            || checked.ty == Type::Never
                        {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "cannot infer type of '{}' from '{}'",
                                    name,
                                    self.fmt_ty(&checked.ty)
                                ),
                                *span,
                            ));
                        }
                        let t = checked.ty.clone();
                        (t, Some(checked))
                    }
                    (None, None) => {
                        return Err(Diagnostic::new(
                            "type",
                            "inferred variable declaration requires an initializer",
                            *span,
                        ));
                    }
                };

                if self.cur().is_top_level && self.cur().scopes.len() == self.cur().top_using_depth {
                    if self.env.global_map.contains_key(name)
                        || self.env.func_map.contains_key(name)
                        || self.env.class_map.contains_key(name)
                        || self.env.enum_map.contains_key(name)
                        || self.env.interface_map.contains_key(name)
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!("global '{}' is already defined", name),
                            *span,
                        ));
                    }
                    let gid = GlobalId(self.env.globals.len());
                    self.env.globals.push(GlobalInfo {
                        id: gid,
                        name: name.clone(),
                        ty: decl_ty.clone(),
                        is_const: *is_const,
                        is_weak: *is_weak,
                        mutated: false,
                    });
                    self.env.global_map.insert(name.clone(), gid);
                    Ok(TypedStmt::GlobalDecl {
                        slot: gid.0 as u16,
                        ty: decl_ty,
                        is_const: *is_const,
                        is_weak: *is_weak,
                        effectively_immutable: *is_const,
                        init: checked_init,
                    })
                } else {
                    self.declare_local(name.clone(), decl_ty.clone(), *is_const, *is_weak, *span)?;
                    Ok(TypedStmt::LocalDecl {
                        name: name.clone(),
                        ty: decl_ty,
                        is_const: *is_const,
                        is_weak: *is_weak,
                        effectively_immutable: *is_const,
                        init: checked_init,
                    })
                }
            }
            Stmt::Deconstruct {
                targets,
                value,
                is_var_prefix,
                span,
            } => {
                let checked_val = self.check_expr(value)?;
                let mut stmts =
                    self.lower_deconstruct(targets, checked_val, *is_var_prefix, *span)?;
                let last = stmts
                    .pop()
                    .unwrap_or_else(|| TypedStmt::Block(Vec::new()));
                self.cur_mut().pending_out_decls.extend(stmts);
                Ok(last)
            }
            Stmt::Block(stmts, _) => Ok(TypedStmt::Block(self.check_scoped_block_vec(stmts)?)),
            Stmt::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                let checked_cond = self.check_bool_expr(cond)?;
                let eff = self.extract_cond_effects(cond)?;
                let saved_narrowed = self.cur().narrowed.clone();
                let before_outs = self.cur().assigned_outs.clone();

                let need_then_scope = !eff.is_bindings.is_empty() && !self.cur().is_top_level;
                if need_then_scope {
                    self.push_scope();
                }
                let then_res = (|| {
                    self.apply_cond_effects(&eff)?;
                    self.check_scoped_stmt(then_branch)
                })();
                if need_then_scope {
                    self.pop_scope();
                }
                let checked_then = then_res?;
                let then_outs = self.cur().assigned_outs.clone();

                self.cur_mut().narrowed = saved_narrowed.clone();
                self.cur_mut().assigned_outs = before_outs.clone();
                self.apply_narrowings(&eff.null_else_nn);
                let checked_else = match else_branch {
                    Some(eb) => Some(Box::new(self.check_scoped_stmt(eb)?)),
                    None => None,
                };
                let else_outs = self.cur().assigned_outs.clone();

                let then_div = stmt_diverges(&checked_then);
                let else_div = checked_else.as_ref().is_some_and(|eb| stmt_diverges(eb));
                let merged_outs = if checked_else.is_some() {
                    if then_div && else_div {
                        before_outs
                    } else if then_div {
                        else_outs
                    } else if else_div {
                        then_outs
                    } else {
                        then_outs.intersection(&else_outs).cloned().collect()
                    }
                } else {
                    before_outs
                };
                self.cur_mut().assigned_outs = merged_outs;

                self.cur_mut().narrowed = saved_narrowed;
                if stmt_diverges(&checked_then) && !eff.null_else_nn.is_empty() {
                    self.apply_narrowings(&eff.null_else_nn);
                } else if checked_else.as_ref().is_some_and(|eb| stmt_diverges(eb)) {
                    self.apply_narrowings(&eff.null_then_nn);
                    for (vname, tty) in &eff.type_narrowings {
                        self.cur_mut().narrowed.insert(vname.clone(), tty.clone());
                    }
                }

                Ok(TypedStmt::If {
                    cond: checked_cond,
                    then_branch: Box::new(checked_then),
                    else_branch: checked_else,
                })
            }
            Stmt::While { cond, body, .. } => {
                let checked_cond = self.check_bool_expr(cond)?;
                let eff = self.extract_cond_effects(cond)?;
                let saved_narrowed = self.cur().narrowed.clone();
                let before_outs = self.cur().assigned_outs.clone();
                let need_scope = !eff.is_bindings.is_empty() && !self.cur().is_top_level;
                if need_scope {
                    self.push_scope();
                }
                let body_res = (|| {
                    self.apply_cond_effects(&eff)?;
                    self.cur_mut().loop_depth += 1;
                    let res = self.check_scoped_stmt(body);
                    self.cur_mut().loop_depth -= 1;
                    res
                })();
                if need_scope {
                    self.pop_scope();
                }
                self.cur_mut().assigned_outs = before_outs;
                self.cur_mut().narrowed = saved_narrowed;
                Ok(TypedStmt::While {
                    cond: checked_cond,
                    body: Box::new(body_res?),
                })
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
                ..
            } => {
                self.push_scope();
                let mut init_box = None;
                let res = (|| {
                    init_box = match init {
                        Some(i) => Some(Box::new(self.check_stmt(i)?)),
                        None => None,
                    };
                    let before_outs = self.cur().assigned_outs.clone();
                    let checked_cond = match cond {
                        Some(c) => Some(self.check_bool_expr(c)?),
                        None => None,
                    };
                    let checked_step = match step {
                        Some(st) => Some(self.check_expr(st)?),
                        None => None,
                    };
                    self.cur_mut().loop_depth += 1;
                    let checked_body = self.check_scoped_stmt(body);
                    self.cur_mut().loop_depth -= 1;
                    self.cur_mut().assigned_outs = before_outs;
                    Ok(TypedStmt::For {
                        init: init_box.take(),
                        cond: checked_cond,
                        step: checked_step,
                        body: Box::new(checked_body?),
                    })
                })();
                let entries = self.pop_scope();
                let mut stmt_out = res?;
                if let (TypedStmt::For { init: Some(ref mut ib), .. }, Some(entries)) =
                    (&mut stmt_out, entries)
                {
                    if let TypedStmt::LocalDecl {
                        name,
                        is_const,
                        effectively_immutable,
                        ..
                    } = &mut **ib
                    {
                        if let Some(entry) = entries.get(name) {
                            *effectively_immutable = *is_const || !entry.mutated;
                        }
                    }
                }
                Ok(stmt_out)
            }
            Stmt::ForEach {
                binding,
                iterable,
                body,
                span,
            } => {
                let checked_iter = self.check_expr(iterable)?;
                let iter_span = iterable.span;
                let uid = self.foreach_counter;
                self.foreach_counter += 1;
                let src_name = format!("$fe_src_{}", uid);
                let len_name = format!("$fe_len_{}", uid);
                let idx_name = format!("$fe_idx_{}", uid);
                let before_loop_outs = self.cur().assigned_outs.clone();

                let check_single_var_ty = |this: &mut Self,
                                           elem_ty: &Type,
                                           ty: &Option<TypeExpr>,
                                           sp: Span|
                 -> Result<Type, Diagnostic> {
                    let loop_var_ty = if let Some(tex) = ty {
                        this.resolve_value_type(tex, sp)?
                    } else {
                        elem_ty.clone()
                    };
                    if elem_ty != &loop_var_ty {
                        let probe = TypedExpr::new(TypedExprKind::Null, elem_ty.clone(), sp);
                        this.coerce_assignable(probe, &loop_var_ty, sp)
                            .map_err(|_| {
                                Diagnostic::new(
                                    "type",
                                    format!(
                                        "foreach element type '{}' cannot be assigned to declared type '{}'",
                                        this.fmt_ty(elem_ty),
                                        this.fmt_ty(&loop_var_ty)
                                    ),
                                    sp,
                                )
                            })?;
                    }
                    Ok(loop_var_ty)
                };

                if let Type::Channel(elem_ty) = checked_iter.ty.clone() {
                    let single_loop_var_ty = match binding {
                        ForEachBinding::Single { ty, .. } => {
                            Some(check_single_var_ty(self, &elem_ty, ty, *span)?)
                        }
                        ForEachBinding::Deconstruct { .. } => None,
                    };
                    self.push_scope();
                    let ch_res = (|| -> Result<TypedStmt, Diagnostic> {
                        let ch_ty = Type::Channel(elem_ty.clone());
                        self.declare_local(src_name.clone(), ch_ty.clone(), true, false, *span)?;
                        let src_decl = TypedStmt::LocalDecl {
                            name: src_name.clone(),
                            ty: ch_ty.clone(),
                            is_const: true,
                            is_weak: false,
                            effectively_immutable: true,
                            init: Some(checked_iter),
                        };
                        let cond = TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_CHAN_WAIT_NEXT,
                                args: vec![TypedExpr::new(
                                    TypedExprKind::LocalGet {
                                        name: src_name.clone(),
                                        is_weak: false,
                                    },
                                    ch_ty.clone(),
                                    *span,
                                )],
                            },
                            Type::Bool,
                            *span,
                        );
                        self.cur_mut().loop_depth += 1;
                        self.push_scope();
                        let body_res = (|| -> Result<Vec<TypedStmt>, Diagnostic> {
                            let take_raw = TypedExpr::new(
                                TypedExprKind::CallStd {
                                    symbol: crate::stdlib::concurrency::SYM_CHAN_TAKE_READY,
                                    args: vec![TypedExpr::new(
                                        TypedExprKind::LocalGet {
                                            name: src_name.clone(),
                                            is_weak: false,
                                        },
                                        ch_ty.clone(),
                                        *span,
                                    )],
                                },
                                *elem_ty,
                                *span,
                            );
                            let mut stmts = match binding {
                                ForEachBinding::Single { name, .. } => {
                                    let loop_var_ty = single_loop_var_ty.unwrap();
                                    let is_weak_elem = matches!(loop_var_ty, Type::Weak(_));
                                    let elem_init =
                                        self.coerce_assignable(take_raw, &loop_var_ty, *span)?;
                                    self.declare_local(
                                        name.clone(),
                                        loop_var_ty.clone(),
                                        true,
                                        is_weak_elem,
                                        *span,
                                    )?;
                                    vec![TypedStmt::LocalDecl {
                                        name: name.clone(),
                                        ty: loop_var_ty,
                                        is_const: true,
                                        is_weak: is_weak_elem,
                                        effectively_immutable: true,
                                        init: Some(elem_init),
                                    }]
                                }
                                ForEachBinding::Deconstruct {
                                    targets,
                                    is_var_prefix,
                                } => self.lower_deconstruct(targets, take_raw, *is_var_prefix, *span)?,
                            };
                            stmts.push(self.check_scoped_stmt(body)?);
                            Ok(stmts)
                        })();
                        let entries = self.pop_scope();
                        self.cur_mut().loop_depth -= 1;
                        let mut body_stmts = body_res?;
                        if let Some(entries) = entries {
                            self.apply_scope_immutability(&mut body_stmts, &entries);
                        }
                        Ok(TypedStmt::Block(vec![
                            src_decl,
                            TypedStmt::While {
                                cond,
                                body: Box::new(TypedStmt::Block(body_stmts)),
                            },
                        ]))
                    })();
                    self.pop_scope();
                    self.cur_mut().assigned_outs = before_loop_outs;
                    return ch_res;
                }

                enum ForeachSource {
                    Array,
                    List,
                    MapPair(Box<Type>, Box<Type>, String),
                }
                let (source_ty, source_init, elem_ty, mode, extra_dict_decl) = match checked_iter.ty.clone() {
                    Type::Array(et) => (
                        Type::Array(et.clone()),
                        checked_iter,
                        *et,
                        ForeachSource::Array,
                        None,
                    ),
                    Type::SpanView { elem: et, readonly } => (
                        Type::SpanView {
                            elem: et.clone(),
                            readonly,
                        },
                        checked_iter,
                        *et,
                        ForeachSource::Array,
                        None,
                    ),
                    Type::List(et) => (
                        Type::List(et.clone()),
                        checked_iter,
                        *et,
                        ForeachSource::List,
                        None,
                    ),
                    Type::Set(et) => {
                        let arr_ty = Type::Array(et.clone());
                        let arr_init = TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_SET_TO_ARRAY,
                                args: vec![checked_iter],
                            },
                            arr_ty.clone(),
                            iter_span,
                        );
                        (arr_ty, arr_init, *et, ForeachSource::Array, None)
                    }
                    Type::Map(kt, vt) => match binding {
                        ForEachBinding::Single { .. } => {
                            let arr_ty = Type::Array(kt.clone());
                            let arr_init = TypedExpr::new(
                                TypedExprKind::CallStd {
                                    symbol: crate::stdlib::collections::SYM_MAP_KEYS,
                                    args: vec![checked_iter],
                                },
                                arr_ty.clone(),
                                iter_span,
                            );
                            (arr_ty, arr_init, *kt, ForeachSource::Array, None)
                        }
                        ForEachBinding::Deconstruct { targets, .. } => {
                            if targets.len() != 2 {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "deconstructing 'Dictionary<{}, {}>' in 'foreach' requires 2 targets (key and value), found {}",
                                        self.fmt_ty(&kt),
                                        self.fmt_ty(&vt),
                                        targets.len()
                                    ),
                                    *span,
                                ));
                            }
                            let dict_name = format!("$fe_dict_{}", uid);
                            let dict_ty = Type::Map(kt.clone(), vt.clone());
                            let dict_decl = TypedStmt::LocalDecl {
                                name: dict_name.clone(),
                                ty: dict_ty.clone(),
                                is_const: true,
                                is_weak: false,
                                effectively_immutable: true,
                                init: Some(checked_iter),
                            };
                            let arr_ty = Type::Array(kt.clone());
                            let arr_init = TypedExpr::new(
                                TypedExprKind::CallStd {
                                    symbol: crate::stdlib::collections::SYM_MAP_KEYS,
                                    args: vec![TypedExpr::new(
                                        TypedExprKind::LocalGet {
                                            name: dict_name.clone(),
                                            is_weak: false,
                                        },
                                        dict_ty,
                                        iter_span,
                                    )],
                                },
                                arr_ty.clone(),
                                iter_span,
                            );
                            (
                                arr_ty,
                                arr_init,
                                *kt.clone(),
                                ForeachSource::MapPair(kt, vt, dict_name),
                                Some(dict_decl),
                            )
                        }
                    },
                    Type::String => {
                        let arr_ty = Type::Array(Box::new(Type::String));
                        let arr_init = TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::string::SYM_STR_CHARS,
                                args: vec![checked_iter],
                            },
                            arr_ty.clone(),
                            iter_span,
                        );
                        (arr_ty, arr_init, Type::String, ForeachSource::Array, None)
                    }
                    other => {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot iterate over type '{}' in 'foreach'; expected array, Span<T>, ReadOnlySpan<T>, List<T>, HashSet<T>, Dictionary<K, V>, Channel<T>, or string",
                                self.fmt_ty(&other)
                            ),
                            iter_span,
                        ));
                    }
                };

                let single_loop_var_ty = match binding {
                    ForEachBinding::Single { ty, .. } => {
                        Some(check_single_var_ty(self, &elem_ty, ty, *span)?)
                    }
                    ForEachBinding::Deconstruct { .. } => None,
                };

                self.push_scope();
                let outer_res = (|| -> Result<TypedStmt, Diagnostic> {
                    if let ForeachSource::MapPair(ref kt, ref vt, ref dname) = mode {
                        self.declare_local(
                            dname.clone(),
                            Type::Map(kt.clone(), vt.clone()),
                            true,
                            false,
                            *span,
                        )?;
                    }
                    self.declare_local(src_name.clone(), source_ty.clone(), true, false, *span)?;
                    let src_decl = TypedStmt::LocalDecl {
                        name: src_name.clone(),
                        ty: source_ty.clone(),
                        is_const: true,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(source_init),
                    };

                    let src_get_len = TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: src_name.clone(),
                            is_weak: false,
                        },
                        source_ty.clone(),
                        *span,
                    );
                    let len_expr = match mode {
                        ForeachSource::Array | ForeachSource::MapPair(_, _, _) => TypedExpr::new(
                            TypedExprKind::ArrayLength(Box::new(src_get_len)),
                            Type::Int,
                            *span,
                        ),
                        ForeachSource::List => TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_LIST_COUNT,
                                args: vec![src_get_len],
                            },
                            Type::Int,
                            *span,
                        ),
                    };
                    self.declare_local(len_name.clone(), Type::Int, true, false, *span)?;
                    let len_decl = TypedStmt::LocalDecl {
                        name: len_name.clone(),
                        ty: Type::Int,
                        is_const: true,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(len_expr),
                    };

                    self.push_scope();
                    let for_res = (|| -> Result<TypedStmt, Diagnostic> {
                        self.declare_local(idx_name.clone(), Type::Int, false, false, *span)?;
                        let idx_init = TypedStmt::LocalDecl {
                            name: idx_name.clone(),
                            ty: Type::Int,
                            is_const: false,
                            is_weak: false,
                            effectively_immutable: false,
                            init: Some(TypedExpr::new(
                                TypedExprKind::Num(NumVal::Int(0)),
                                Type::Int,
                                *span,
                            )),
                        };
                        let cond = TypedExpr::new(
                            TypedExprKind::Binary {
                                op: TypedBinOp::LtNum(NumKind::Int),
                                left: Box::new(TypedExpr::new(
                                    TypedExprKind::LocalGet {
                                        name: idx_name.clone(),
                                        is_weak: false,
                                    },
                                    Type::Int,
                                    *span,
                                )),
                                right: Box::new(TypedExpr::new(
                                    TypedExprKind::LocalGet {
                                        name: len_name.clone(),
                                        is_weak: false,
                                    },
                                    Type::Int,
                                    *span,
                                )),
                            },
                            Type::Bool,
                            *span,
                        );
                        let step = TypedExpr::new(
                            TypedExprKind::Update {
                                target: TypedTarget::Local(idx_name.clone()),
                                op: UpdateOp::Inc,
                                prefix: false,
                                num_kind: NumKind::Int,
                            },
                            Type::Int,
                            *span,
                        );

                        self.cur_mut().loop_depth += 1;
                        self.push_scope();
                        let body_res = (|| -> Result<Vec<TypedStmt>, Diagnostic> {
                            let src_ref = TypedExpr::new(
                                TypedExprKind::LocalGet {
                                    name: src_name.clone(),
                                    is_weak: false,
                                },
                                source_ty.clone(),
                                *span,
                            );
                            let idx_ref = TypedExpr::new(
                                TypedExprKind::LocalGet {
                                    name: idx_name.clone(),
                                    is_weak: false,
                                },
                                Type::Int,
                                *span,
                            );
                            let raw_elem = match &mode {
                                ForeachSource::Array | ForeachSource::MapPair(_, _, _) => {
                                    TypedExpr::new(
                                        TypedExprKind::IndexGet {
                                            object: Box::new(src_ref),
                                            index: Box::new(idx_ref),
                                        },
                                        elem_ty.clone(),
                                        *span,
                                    )
                                }
                                ForeachSource::List => TypedExpr::new(
                                    TypedExprKind::CallStd {
                                        symbol: crate::stdlib::collections::SYM_LIST_GET,
                                        args: vec![src_ref, idx_ref],
                                    },
                                    elem_ty.clone(),
                                    *span,
                                ),
                            };
                            let mut stmts = match (&mode, binding) {
                                (
                                    ForeachSource::MapPair(kt, vt, dict_name),
                                    ForEachBinding::Deconstruct {
                                        targets,
                                        is_var_prefix,
                                    },
                                ) => {
                                    let k_tmp = format!("$fe_k_{}", uid);
                                    let k_decl = TypedStmt::LocalDecl {
                                        name: k_tmp.clone(),
                                        ty: (**kt).clone(),
                                        is_const: true,
                                        is_weak: false,
                                        effectively_immutable: true,
                                        init: Some(raw_elem),
                                    };
                                    let k_get = TypedExpr::new(
                                        TypedExprKind::LocalGet {
                                            name: k_tmp,
                                            is_weak: false,
                                        },
                                        (**kt).clone(),
                                        *span,
                                    );
                                    let v_expr = TypedExpr::new(
                                        TypedExprKind::CallStd {
                                            symbol: crate::stdlib::collections::SYM_MAP_GET,
                                            args: vec![
                                                TypedExpr::new(
                                                    TypedExprKind::LocalGet {
                                                        name: dict_name.clone(),
                                                        is_weak: false,
                                                    },
                                                    Type::Map(kt.clone(), vt.clone()),
                                                    *span,
                                                ),
                                                k_get.clone(),
                                            ],
                                        },
                                        (**vt).clone(),
                                        *span,
                                    );
                                    let tup_elem_types = vec![(**kt).clone(), (**vt).clone()];
                                    let tup_cid = self.env.intern_tuple_class(&tup_elem_types);
                                    let tup_ty = Type::Tuple(Box::new(TupleType {
                                        class_id: tup_cid,
                                        elems: vec![
                                            (None, (**kt).clone()),
                                            (None, (**vt).clone()),
                                        ],
                                    }));
                                    let pair_expr = TypedExpr::new(
                                        TypedExprKind::WithStruct {
                                            base: Box::new(TypedExpr::new(
                                                TypedExprKind::NewStruct {
                                                    class_id: tup_cid.0 as u16,
                                                    ctor_id: None,
                                                    args: Vec::new(),
                                                },
                                                Type::Class(tup_cid),
                                                *span,
                                            )),
                                            updates: vec![(0, k_get), (1, v_expr)],
                                        },
                                        tup_ty,
                                        *span,
                                    );
                                    let mut v = vec![k_decl];
                                    v.extend(self.lower_deconstruct(
                                        targets,
                                        pair_expr,
                                        *is_var_prefix,
                                        *span,
                                    )?);
                                    v
                                }
                                (_, ForEachBinding::Single { name, .. }) => {
                                    let loop_var_ty = single_loop_var_ty.unwrap();
                                    let is_weak_elem = matches!(loop_var_ty, Type::Weak(_));
                                    let elem_init =
                                        self.coerce_assignable(raw_elem, &loop_var_ty, *span)?;
                                    self.declare_local(
                                        name.clone(),
                                        loop_var_ty.clone(),
                                        true,
                                        is_weak_elem,
                                        *span,
                                    )?;
                                    vec![TypedStmt::LocalDecl {
                                        name: name.clone(),
                                        ty: loop_var_ty,
                                        is_const: true,
                                        is_weak: is_weak_elem,
                                        effectively_immutable: true,
                                        init: Some(elem_init),
                                    }]
                                }
                                (
                                    _,
                                    ForEachBinding::Deconstruct {
                                        targets,
                                        is_var_prefix,
                                    },
                                ) => self.lower_deconstruct(
                                    targets,
                                    raw_elem,
                                    *is_var_prefix,
                                    *span,
                                )?,
                            };
                            stmts.push(self.check_scoped_stmt(body)?);
                            Ok(stmts)
                        })();
                        let entries = self.pop_scope();
                        self.cur_mut().loop_depth -= 1;
                        let mut body_stmts = body_res?;
                        if let Some(entries) = entries {
                            self.apply_scope_immutability(&mut body_stmts, &entries);
                        }
                        Ok(TypedStmt::For {
                            init: Some(Box::new(idx_init)),
                            cond: Some(cond),
                            step: Some(step),
                            body: Box::new(TypedStmt::Block(body_stmts)),
                        })
                    })();
                    self.pop_scope();
                    let mut outer_stmts = Vec::new();
                    if let Some(ddecl) = extra_dict_decl {
                        outer_stmts.push(ddecl);
                    }
                    outer_stmts.push(src_decl);
                    outer_stmts.push(len_decl);
                    outer_stmts.push(for_res?);
                    Ok(TypedStmt::Block(outer_stmts))
                })();
                self.pop_scope();
                self.cur_mut().assigned_outs = before_loop_outs;
                outer_res
            }
            Stmt::Break(span) => {
                if self.cur().loop_depth == 0 {
                    return Err(Diagnostic::new(
                        "type",
                        "'break' can only be used inside a loop",
                        *span,
                    ));
                }
                Ok(TypedStmt::Break)
            }
            Stmt::Continue(span) => {
                if self.cur().loop_depth == 0 {
                    return Err(Diagnostic::new(
                        "type",
                        "'continue' can only be used inside a loop",
                        *span,
                    ));
                }
                Ok(TypedStmt::Continue)
            }
            Stmt::Return(expr_opt, span) => {
                if self.cur().is_top_level {
                    return Err(Diagnostic::new(
                        "type",
                        "'return' cannot be used at top-level outside a function",
                        *span,
                    ));
                }
                let expected_opt = self.cur().return_ty.clone();
                let res_stmt = match (expr_opt, expected_opt) {
                    (None, Some(Type::Void)) => TypedStmt::Return(None),
                    (None, Some(expected)) => {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "non-void function must return a value of type '{}'",
                                self.fmt_ty(&expected)
                            ),
                            *span,
                        ));
                    }
                    (Some(_), Some(Type::Void)) => {
                        return Err(Diagnostic::new(
                            "type",
                            if self.cur().is_ctor {
                                "constructor cannot return a value"
                            } else {
                                "void function cannot return a value"
                            },
                            *span,
                        ));
                    }
                    (Some(expr), Some(expected)) => {
                        let checked = self.check_expr_expect(expr, &expected)?;
                        TypedStmt::Return(Some(checked))
                    }
                    // Inferred lambda return
                    (None, None) => {
                        let f = self.cur_mut();
                        f.has_explicit_return = true;
                        f.inferred_returns.push((Type::Void, *span));
                        TypedStmt::Return(None)
                    }
                    (Some(expr), None) => {
                        let checked = self.check_expr(expr)?;
                        let rty = checked.ty.clone();
                        let f = self.cur_mut();
                        f.has_explicit_return = true;
                        f.inferred_returns.push((rty, *span));
                        TypedStmt::Return(Some(checked))
                    }
                };
                self.verify_all_out_assigned(*span)?;
                Ok(res_stmt)
            }
            Stmt::Try {
                try_block,
                catch_var,
                catch_type,
                catch_block,
                finally_block,
                span,
            } => {
                let (catch_ty, catch_class_id) = if let Some(ct) = catch_type {
                    let resolved = self.resolve_value_type(ct, *span)?;
                    let Type::Class(cid) = resolved else {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "catch type must be 'Exception' or a subclass, found '{}'",
                                self.fmt_ty(&resolved)
                            ),
                            *span,
                        ));
                    };
                    if !self.env.is_subclass_of(cid, EXCEPTION_CLASS_ID) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "catch type '{}' does not inherit from 'Exception'",
                                self.fmt_ty(&resolved)
                            ),
                            *span,
                        ));
                    }
                    let filter_cid = if cid == EXCEPTION_CLASS_ID {
                        None
                    } else {
                        Some(cid.0 as u16)
                    };
                    (resolved, filter_cid)
                } else {
                    (Type::Class(EXCEPTION_CLASS_ID), None)
                };

                let before_outs = self.cur().assigned_outs.clone();
                let checked_try = self.check_scoped_block_vec(try_block)?;
                let try_outs = self.cur().assigned_outs.clone();
                let try_div = stmts_diverge(&checked_try);

                let mut catch_outs = HashSet::new();
                let mut catch_div = false;
                let checked_catch = if let Some(cb) = catch_block {
                    self.cur_mut().assigned_outs = before_outs.clone();
                    self.push_scope();
                    let res = (|| {
                        if let Some(cv) = catch_var {
                            self.declare_local(cv.clone(), catch_ty.clone(), false, false, *span)?;
                        }
                        self.check_stmt_sequence(cb)
                    })();
                    let entries = self.pop_scope();
                    let mut out = res?;
                    if let Some(entries) = entries {
                        self.apply_scope_immutability(&mut out, &entries);
                    }
                    catch_outs = self.cur().assigned_outs.clone();
                    catch_div = stmts_diverge(&out);
                    Some(out)
                } else {
                    None
                };

                let mut merged_outs = if checked_catch.is_some() {
                    if try_div && catch_div {
                        before_outs.clone()
                    } else if try_div {
                        catch_outs
                    } else if catch_div {
                        try_outs
                    } else {
                        try_outs.intersection(&catch_outs).cloned().collect()
                    }
                } else if try_div {
                    before_outs.clone()
                } else {
                    try_outs
                };

                let checked_finally = if let Some(fb) = finally_block {
                    self.cur_mut().assigned_outs = before_outs;
                    let out = self.check_scoped_block_vec(fb)?;
                    merged_outs.extend(self.cur().assigned_outs.iter().cloned());
                    Some(out)
                } else {
                    None
                };
                self.cur_mut().assigned_outs = merged_outs;

                Ok(TypedStmt::Try {
                    try_block: checked_try,
                    catch_var: catch_var.clone(),
                    catch_class_id,
                    catch_block: checked_catch,
                    finally_block: checked_finally,
                })
            }
            Stmt::Throw(expr, span) => {
                let checked = self.check_expr(expr)?;
                let valid = matches!(checked.ty, Type::Class(cid) if self.env.is_subclass_of(cid, EXCEPTION_CLASS_ID));
                if !valid {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'throw' expects 'Exception' or a subclass, found '{}'",
                            self.fmt_ty(&checked.ty)
                        ),
                        *span,
                    ));
                }
                Ok(TypedStmt::Throw(checked))
            }
            Stmt::ExprStmt(expr, _) => {
                let checked = self.check_expr(expr)?;
                Ok(TypedStmt::ExprStmt(checked))
            }
            Stmt::UsingDecl { span, .. } => Err(Diagnostic::new(
                "type",
                "embedded statement cannot be a 'using' variable declaration; wrap it in a block '{ ... }'",
                *span,
            )),
            Stmt::UsingBlock {
                var_decl,
                resource,
                body,
                span,
            } => {
                let (decl_ty_opt, name, owns_temp) = match var_decl {
                    Some((te_opt, vname)) => (te_opt.as_ref(), vname.clone(), false),
                    None => {
                        let id = self.foreach_counter;
                        self.foreach_counter += 1;
                        (None, format!("$using_{}", id), true)
                    }
                };
                let (res_ty, checked_res) =
                    self.check_using_resource_expr(decl_ty_opt, resource, *span)?;
                self.push_scope();
                let res = (|| {
                    self.declare_local(name.clone(), res_ty.clone(), !owns_temp, false, *span)?;
                    let decl_stmt = TypedStmt::LocalDecl {
                        name: name.clone(),
                        ty: res_ty.clone(),
                        is_const: !owns_temp,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(checked_res),
                    };
                    let body_stmt = self.check_scoped_stmt(body)?;
                    let dispose_stmt = self.build_dispose_stmt(&name, &res_ty, *span);
                    let try_stmt = TypedStmt::Try {
                        try_block: vec![body_stmt],
                        catch_var: None,
                        catch_class_id: None,
                        catch_block: None,
                        finally_block: Some(vec![dispose_stmt]),
                    };
                    Ok(vec![decl_stmt, try_stmt])
                })();
                let entries = self.pop_scope();
                let mut out = res?;
                if let Some(entries) = entries {
                    self.apply_scope_immutability(&mut out, &entries);
                }
                Ok(TypedStmt::Block(out))
            }
        }
    }

    pub(super) fn is_disposable_type(&self, ty: &Type) -> bool {
        let base = match ty {
            Type::Nullable(inner) => inner.as_ref(),
            other => other,
        };
        match base {
            Type::Interface(iid) => *iid == IDISPOSABLE_INTERFACE_ID,
            Type::Class(_) | Type::Enum(_) | Type::FfiCallback => {
                self.env.implements_interface(base, IDISPOSABLE_INTERFACE_ID)
            }
            _ => false,
        }
    }

    pub(super) fn check_using_resource_expr(
        &mut self,
        expected_ty: Option<&TypeExpr>,
        resource: &Expr,
        span: Span,
    ) -> Result<(Type, TypedExpr), Diagnostic> {
        let (ty, checked) = match expected_ty {
            Some(te) => {
                let t = self.resolve_value_type(te, span)?;
                let c = self.check_expr_expect(resource, &t)?;
                (t, c)
            }
            None => {
                let c = self.check_expr(resource)?;
                if matches!(c.ty, Type::Void | Type::Null | Type::Never) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'using' resource type '{}' must implement 'IDisposable'",
                            self.fmt_ty(&c.ty)
                        ),
                        span,
                    ));
                }
                (c.ty.clone(), c)
            }
        };
        if !self.is_disposable_type(&ty) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "'{}': type used in a 'using' statement must implement 'IDisposable'",
                    self.fmt_ty(&ty)
                ),
                span,
            ));
        }
        Ok((ty, checked))
    }

    pub(super) fn build_dispose_stmt(&self, var_name: &str, ty: &Type, span: Span) -> TypedStmt {
        let recv = TypedExpr::new(
            TypedExprKind::LocalGet {
                name: var_name.to_string(),
                is_weak: false,
            },
            ty.clone(),
            span,
        );
        let base = match ty {
            Type::Nullable(inner) => inner.as_ref(),
            other => other,
        };
        let dispose_call = if *base == Type::FfiCallback {
            TypedStmt::ExprStmt(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::ffi::SYM_CALLBACK_DISPOSE,
                    args: vec![recv.clone()],
                },
                Type::Void,
                span,
            ))
        } else {
            TypedStmt::ExprStmt(TypedExpr::new(
                TypedExprKind::CallInterface {
                    receiver: Box::new(recv.clone()),
                    iface_id: IDISPOSABLE_INTERFACE_ID.0 as u16,
                    method_idx: 0,
                    args: Vec::new(),
                },
                Type::Void,
                span,
            ))
        };
        let needs_null_guard = matches!(ty, Type::Nullable(_) | Type::Interface(_))
            || matches!(
                ty,
                Type::Class(cid) if self.env.classes[cid.0].kind == ClassKind::Class
            );
        if needs_null_guard {
            TypedStmt::If {
                cond: TypedExpr::new(
                    TypedExprKind::Binary {
                        op: TypedBinOp::Ne,
                        left: Box::new(recv),
                        right: Box::new(TypedExpr::new(TypedExprKind::Null, Type::Null, span)),
                    },
                    Type::Bool,
                    span,
                ),
                then_branch: Box::new(dispose_call),
                else_branch: None,
            }
        } else {
            dispose_call
        }
    }

    pub(super) fn check_stmt_sequence(&mut self, stmts: &[Stmt]) -> Result<Vec<TypedStmt>, Diagnostic> {
        let mut out = Vec::with_capacity(stmts.len());
        for (idx, stmt) in stmts.iter().enumerate() {
            if let Stmt::UsingDecl {
                ty,
                name,
                init,
                span,
            } = stmt
            {
                let (res_ty, checked_init) =
                    self.check_using_resource_expr(ty.as_ref(), init, *span)?;
                out.extend(std::mem::take(&mut self.cur_mut().pending_out_decls));
                self.declare_local(name.clone(), res_ty.clone(), true, false, *span)?;
                out.push(TypedStmt::LocalDecl {
                    name: name.clone(),
                    ty: res_ty.clone(),
                    is_const: true,
                    is_weak: false,
                    effectively_immutable: true,
                    init: Some(checked_init),
                });
                let rest = self.check_stmt_sequence(&stmts[idx + 1..])?;
                let dispose_stmt = self.build_dispose_stmt(name, &res_ty, *span);
                out.push(TypedStmt::Try {
                    try_block: rest,
                    catch_var: None,
                    catch_class_id: None,
                    catch_block: None,
                    finally_block: Some(vec![dispose_stmt]),
                });
                break;
            }
            let typed_stmt = self.check_stmt(stmt)?;
            out.extend(std::mem::take(&mut self.cur_mut().pending_out_decls));
            out.push(typed_stmt);
        }
        Ok(out)
    }

    pub(super) fn check_top_stmt_sequence(
        &mut self,
        stmts: &[(NameScope, Stmt)],
    ) -> Result<Vec<TypedStmt>, Diagnostic> {
        let mut out = Vec::with_capacity(stmts.len());
        for (idx, (scope, stmt)) in stmts.iter().enumerate() {
            self.cur_mut().scope = scope.clone();
            if let Stmt::UsingDecl {
                ty,
                name,
                init,
                span,
            } = stmt
            {
                let (res_ty, checked_init) =
                    self.check_using_resource_expr(ty.as_ref(), init, *span)?;
                out.extend(std::mem::take(&mut self.cur_mut().pending_out_decls));
                let pushed_scope = self.cur().scopes.is_empty();
                if pushed_scope {
                    self.push_scope();
                    self.cur_mut().top_using_depth += 1;
                }
                let seq_res = (|| {
                    self.declare_local(name.clone(), res_ty.clone(), true, false, *span)?;
                    let decl_stmt = TypedStmt::LocalDecl {
                        name: name.clone(),
                        ty: res_ty.clone(),
                        is_const: true,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(checked_init),
                    };
                    let rest = self.check_top_stmt_sequence(&stmts[idx + 1..])?;
                    let dispose_stmt = self.build_dispose_stmt(name, &res_ty, *span);
                    let try_stmt = TypedStmt::Try {
                        try_block: rest,
                        catch_var: None,
                        catch_class_id: None,
                        catch_block: None,
                        finally_block: Some(vec![dispose_stmt]),
                    };
                    Ok(vec![decl_stmt, try_stmt])
                })();
                let popped = if pushed_scope {
                    self.cur_mut().top_using_depth -= 1;
                    self.pop_scope()
                } else {
                    None
                };
                let mut block_stmts = seq_res?;
                if let Some(entries) = popped {
                    self.apply_scope_immutability(&mut block_stmts, &entries);
                }
                if pushed_scope {
                    out.push(TypedStmt::Block(block_stmts));
                } else {
                    out.extend(block_stmts);
                }
                break;
            }
            let typed_stmt = self.check_stmt(stmt)?;
            out.extend(std::mem::take(&mut self.cur_mut().pending_out_decls));
            out.push(typed_stmt);
        }
        Ok(out)
    }

    pub(super) fn check_scoped_block_vec(&mut self, stmts: &[Stmt]) -> Result<Vec<TypedStmt>, Diagnostic> {
        self.push_scope();
        let res = self.check_stmt_sequence(stmts);
        let entries = self.pop_scope();
        let mut out = res?;
        if let Some(entries) = entries {
            self.apply_scope_immutability(&mut out, &entries);
        }
        Ok(out)
    }

    pub(super) fn check_scoped_stmt(&mut self, stmt: &Stmt) -> Result<TypedStmt, Diagnostic> {
        match stmt {
            Stmt::Block(_, _) => self.check_stmt(stmt),
            _ => {
                self.push_scope();
                let res = self.check_stmt(stmt);
                let entries = self.pop_scope();
                let extra = std::mem::take(&mut self.cur_mut().pending_out_decls);
                res.map(|s| {
                    let mut vec = extra;
                    vec.push(s);
                    if let Some(entries) = entries {
                        self.apply_scope_immutability(&mut vec, &entries);
                    }
                    TypedStmt::Block(vec)
                })
            }
        }
    }

    pub(super) fn lower_deconstruct(
        &mut self,
        targets: &[DeconstructTarget],
        rhs_expr: TypedExpr,
        is_var_prefix: bool,
        span: Span,
    ) -> Result<Vec<TypedStmt>, Diagnostic> {
        if targets.len() < 2 {
            return Err(Diagnostic::new(
                "type",
                "deconstruction requires at least 2 elements",
                span,
            ));
        }
        let uid = self.next_temp_id();
        let mut stmts = Vec::new();
        let mut extracted: Vec<(TypedExpr, Span)> = Vec::with_capacity(targets.len());

        match rhs_expr.ty.clone() {
            Type::Tuple(tt) => {
                if tt.elems.len() != targets.len() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot deconstruct tuple of length {} into {} targets",
                            tt.elems.len(),
                            targets.len()
                        ),
                        span,
                    ));
                }
                let rhs_tmp = format!("$dec_rhs_{}", uid);
                let rhs_ty = rhs_expr.ty.clone();
                stmts.push(TypedStmt::LocalDecl {
                    name: rhs_tmp.clone(),
                    ty: rhs_ty.clone(),
                    is_const: true,
                    is_weak: false,
                    effectively_immutable: true,
                    init: Some(rhs_expr),
                });
                for (i, (_, elem_ty)) in tt.elems.iter().enumerate() {
                    let fget = TypedExpr::new(
                        TypedExprKind::FieldGet {
                            object: Box::new(TypedExpr::new(
                                TypedExprKind::LocalGet {
                                    name: rhs_tmp.clone(),
                                    is_weak: false,
                                },
                                rhs_ty.clone(),
                                span,
                            )),
                            field_idx: i as u16,
                            is_weak: false,
                        },
                        elem_ty.clone(),
                        span,
                    );
                    extracted.push((fget, span));
                }
            }
            Type::Class(cid) => {
                let cands: Vec<FuncId> = self.env.classes[cid.0]
                    .methods
                    .get("Deconstruct")
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|&fid| {
                        let sig = &self.env.functions[fid.0];
                        let sig_key = MethodSigKey::from_params("Deconstruct", &sig.params);
                        let owner_cid = self.env.classes[cid.0].method_owners[&sig_key];
                        !sig.is_static
                            && sig.return_ty == Type::Void
                            && sig.params.len() == targets.len()
                            && sig
                                .params
                                .iter()
                                .all(|p| p.pass_mode == ParamPassMode::Out)
                            && self.can_access_class_member(owner_cid, sig.visibility)
                    })
                    .collect();
                if cands.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "type '{}' does not define a matching 'Deconstruct' method with {} 'out' parameter(s)",
                            self.fmt_ty(&rhs_expr.ty),
                            targets.len()
                        ),
                        span,
                    ));
                }
                if cands.len() > 1 {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "ambiguous 'Deconstruct' method on '{}'",
                            self.fmt_ty(&rhs_expr.ty)
                        ),
                        span,
                    ));
                }
                let fid = cands[0];
                let sig = self.env.functions[fid.0].clone();
                let sig_key = MethodSigKey::from_params("Deconstruct", &sig.params);
                let vtable_slot = self.env.classes[cid.0].vtable_slots.get(&sig_key).copied();

                let recv_tmp = format!("$dec_recv_{}", uid);
                let recv_ty = rhs_expr.ty.clone();
                stmts.push(TypedStmt::LocalDecl {
                    name: recv_tmp.clone(),
                    ty: recv_ty.clone(),
                    is_const: true,
                    is_weak: false,
                    effectively_immutable: true,
                    init: Some(rhs_expr),
                });

                let mut call_args = Vec::with_capacity(sig.params.len());
                for (i, p) in sig.params.iter().enumerate() {
                    let out_tmp = format!("$dec_out_{}_{}", uid, i);
                    self.cur_mut().captured_locals.insert(out_tmp.clone());
                    stmts.push(TypedStmt::LocalDecl {
                        name: out_tmp.clone(),
                        ty: p.ty.clone(),
                        is_const: false,
                        is_weak: false,
                        effectively_immutable: false,
                        init: None,
                    });
                    call_args.push(TypedExpr::new(
                        TypedExprKind::LocalCell(out_tmp.clone()),
                        p.ty.clone(),
                        span,
                    ));
                    extracted.push((
                        TypedExpr::new(
                            TypedExprKind::LocalGet {
                                name: out_tmp,
                                is_weak: false,
                            },
                            p.ty.clone(),
                            span,
                        ),
                        span,
                    ));
                }
                let recv_get = TypedExpr::new(
                    TypedExprKind::LocalGet {
                        name: recv_tmp,
                        is_weak: false,
                    },
                    recv_ty,
                    span,
                );
                let call_kind = if let Some(slot) = vtable_slot {
                    TypedExprKind::CallVirtual {
                        receiver: Box::new(recv_get),
                        vtable_slot: slot as u16,
                        args: call_args,
                    }
                } else {
                    TypedExprKind::CallMethod {
                        receiver: Box::new(recv_get),
                        func_id: fid.0 as u16,
                        args: call_args,
                    }
                };
                stmts.push(TypedStmt::ExprStmt(TypedExpr::new(
                    call_kind,
                    Type::Void,
                    span,
                )));
            }
            other => {
                return Err(Diagnostic::new(
                    "type",
                    format!("cannot deconstruct value of type '{}'", self.fmt_ty(&other)),
                    span,
                ));
            }
        }

        for (target, (elem_val, _)) in targets.iter().zip(extracted.into_iter()) {
            match target {
                DeconstructTarget::Discard(_) => {}
                DeconstructTarget::Var {
                    ty: decl_ty_opt,
                    name,
                    span: vspan,
                } => {
                    let (decl_ty, init_val) = if let Some(te) = decl_ty_opt {
                        let t = self.resolve_value_type(te, *vspan)?;
                        let coerced = self.coerce_assignable(elem_val, &t, *vspan)?;
                        (t, coerced)
                    } else {
                        if elem_val.ty == Type::Void
                            || elem_val.ty == Type::Null
                            || elem_val.ty == Type::Never
                        {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "cannot infer type of '{}' from '{}'",
                                    name,
                                    self.fmt_ty(&elem_val.ty)
                                ),
                                *vspan,
                            ));
                        }
                        (elem_val.ty.clone(), elem_val)
                    };
                    let is_weak = matches!(decl_ty, Type::Weak(_));
                    if self.cur().is_top_level
                        && self.cur().scopes.len() == self.cur().top_using_depth
                    {
                        if self.env.global_map.contains_key(name)
                            || self.env.func_map.contains_key(name)
                            || self.env.class_map.contains_key(name)
                            || self.env.enum_map.contains_key(name)
                            || self.env.interface_map.contains_key(name)
                        {
                            return Err(Diagnostic::new(
                                "type",
                                format!("global '{}' is already defined", name),
                                *vspan,
                            ));
                        }
                        let gid = GlobalId(self.env.globals.len());
                        self.env.globals.push(GlobalInfo {
                            id: gid,
                            name: name.clone(),
                            ty: decl_ty.clone(),
                            is_const: false,
                            is_weak,
                            mutated: false,
                        });
                        self.env.global_map.insert(name.clone(), gid);
                        stmts.push(TypedStmt::GlobalDecl {
                            slot: gid.0 as u16,
                            ty: decl_ty,
                            is_const: false,
                            is_weak,
                            effectively_immutable: false,
                            init: Some(init_val),
                        });
                    } else {
                        self.declare_local(name.clone(), decl_ty.clone(), false, is_weak, *vspan)?;
                        stmts.push(TypedStmt::LocalDecl {
                            name: name.clone(),
                            ty: decl_ty,
                            is_const: false,
                            is_weak,
                            effectively_immutable: false,
                            init: Some(init_val),
                        });
                    }
                }
                DeconstructTarget::Existing(lhs_expr) => {
                    let assign_expr =
                        self.assign_checked_value(lhs_expr, elem_val, lhs_expr.span)?;
                    stmts.push(TypedStmt::ExprStmt(assign_expr));
                }
                DeconstructTarget::Nested(sub_targets, nspan) => {
                    stmts.extend(self.lower_deconstruct(
                        sub_targets,
                        elem_val,
                        is_var_prefix,
                        *nspan,
                    )?);
                }
            }
        }
        Ok(stmts)
    }

}
