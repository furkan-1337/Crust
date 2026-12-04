use super::*;
use super::builtins::*;
use super::fn_ctx::*;
use super::generics::*;
use super::members::*;
use super::resolve::*;

impl<'a> FnChecker<'a> {
    pub(super) fn try_resolve_enum(
        &mut self,
        path: &[String],
        type_args: &[TypeExpr],
        span: Span,
    ) -> Result<Option<EnumId>, Diagnostic> {
        let scope = self.cur().scope.clone();
        match resolve_type_target(self.env, path, &scope, span)? {
            Some(ResolvedTypeTarget::Concrete(Type::Enum(eid))) => {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("enum '{}' is not generic", path.join(".")),
                        span,
                    ));
                }
                Ok(Some(eid))
            }
            Some(ResolvedTypeTarget::GenericEnum(cname)) => {
                if type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("generic enum '{}' requires type arguments", path.join(".")),
                        span,
                    ));
                }
                let mut args = Vec::with_capacity(type_args.len());
                for ta in type_args {
                    args.push(self.resolve_value_type(ta, span)?);
                }
                let eid = instantiate_generic_enum(
                    self.env,
                    &cname,
                    args,
                    self.worklist,
                    self.mono_stack,
                    span,
                )?;
                Ok(Some(eid))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn check_catch_expr(
        &mut self,
        inner: &Expr,
        catch_var: Option<&str>,
        handler: &ValueBlockOrExpr,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let checked_inner = self.check_expr(inner)?;
        let res_ty = checked_inner.ty.clone();

        self.push_scope();
        let res = (|| {
            if let Some(cv) = catch_var {
                self.declare_local(cv.to_string(), Type::Class(EXCEPTION_CLASS_ID), false, false, span)?;
            }
            match handler {
                ValueBlockOrExpr::Expr(e) => {
                    if res_ty == Type::Void {
                        let ce = self.check_expr(e)?;
                        if ce.ty != Type::Void && ce.ty != Type::Never {
                            return Err(Diagnostic::new(
                                "type",
                                "catch fallback for 'void' expression must also be 'void' or diverge",
                                e.span,
                            ));
                        }
                        Ok((Vec::new(), Some(Box::new(ce))))
                    } else {
                        let ce = self.check_expr_expect(e, &res_ty)?;
                        Ok((Vec::new(), Some(Box::new(ce))))
                    }
                }
                ValueBlockOrExpr::Block {
                    stmts,
                    tail,
                    span: bspan,
                } => {
                    let c_stmts = self.check_stmt_sequence(stmts)?;
                    let c_tail = match tail {
                        Some(t) => {
                            if res_ty == Type::Void {
                                let ct = self.check_expr(t)?;
                                if ct.ty != Type::Void && ct.ty != Type::Never {
                                    return Err(Diagnostic::new(
                                        "type",
                                        "catch block for 'void' expression cannot yield a value",
                                        t.span,
                                    ));
                                }
                                Some(Box::new(ct))
                            } else {
                                Some(Box::new(self.check_expr_expect(t, &res_ty)?))
                            }
                        }
                        None => {
                            if res_ty != Type::Void && !stmts_diverge(&c_stmts) {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "catch block must return/throw or end with a fallback expression of type '{}'",
                                        self.fmt_ty(&res_ty)
                                    ),
                                    *bspan,
                                ));
                            }
                            None
                        }
                    };
                    Ok((c_stmts, c_tail))
                }
            }
        })();
        let entries = self.pop_scope();
        let (mut handler_stmts, handler_tail) = res?;
        if let Some(entries) = entries {
            self.apply_scope_immutability(&mut handler_stmts, &entries);
        }

        Ok(TypedExpr::new(
            TypedExprKind::CatchExpr {
                expr: Box::new(checked_inner),
                catch_var: catch_var.map(|s| s.to_string()),
                handler_stmts,
                handler_tail,
            },
            res_ty,
            span,
        ))
    }

    pub(super) fn pattern_matches_enum(
        &mut self,
        enum_path: &[String],
        enum_type_args: &[TypeExpr],
        eid: EnumId,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        let scope = self.cur().scope.clone();
        if !enum_type_args.is_empty() {
            let mut args = Vec::with_capacity(enum_type_args.len());
            for ta in enum_type_args {
                args.push(self.resolve_value_type(ta, span)?);
            }
            if let Some(ResolvedTypeTarget::GenericEnum(cname)) =
                resolve_type_target(self.env, enum_path, &scope, span)?
            {
                let peid = instantiate_generic_enum(
                    self.env,
                    &cname,
                    args,
                    self.worklist,
                    self.mono_stack,
                    span,
                )?;
                return Ok(peid == eid);
            }
            return Ok(false);
        }

        if let Some(origin_cname) = self.env.enum_origin.get(&eid).map(|(c, _)| c.clone()) {
            if let Some(ResolvedTypeTarget::GenericEnum(cname)) =
                resolve_type_target(self.env, enum_path, &scope, span)?
            {
                return Ok(cname == origin_cname);
            }
        }

        if let Some(ResolvedTypeTarget::Concrete(Type::Enum(peid))) =
            resolve_type_target(self.env, enum_path, &scope, span)?
        {
            return Ok(peid == eid);
        }
        Ok(false)
    }

    pub(super) fn check_when_expr(
        &mut self,
        subject: Option<&Expr>,
        arms: &[WhenArm],
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if arms.is_empty() {
            return Err(Diagnostic::new(
                "type",
                "'when' expression must have at least one branch",
                span,
            ));
        }

        let checked_subj = match subject {
            Some(s) => Some(self.check_expr(s)?),
            None => None,
        };
        let subj_ty = checked_subj.as_ref().map(|s| s.ty.clone());
        if subj_ty == Some(Type::Void) {
            return Err(Diagnostic::new(
                "type",
                "'when' subject cannot be 'void'",
                span,
            ));
        }

        let subj_enum_id = match &subj_ty {
            Some(Type::Enum(eid)) => Some(*eid),
            Some(Type::Nullable(inner)) => match inner.as_ref() {
                Type::Enum(eid) => Some(*eid),
                _ => None,
            },
            _ => None,
        };

        let mut has_catch_all = false;
        let mut seen_true = false;
        let mut seen_false = false;
        let mut seen_null = false;
        let mut covered_variants: HashSet<usize> = HashSet::new();

        struct CheckedArmDraft {
            patterns: Vec<TypedWhenPattern>,
            binding: Option<String>,
            guard: Option<TypedExpr>,
            stmts: Vec<TypedStmt>,
            tail: Option<Box<TypedExpr>>,
            yield_ty: Type,
            span: Span,
        }

        let mut drafts = Vec::with_capacity(arms.len());

        for arm in arms {
            let unguarded = arm.guard.is_none();
            let mut typed_patterns = Vec::with_capacity(arm.patterns.len());
            let mut arm_binding: Option<(String, Type, Span)> = None;
            let mut arm_payload_bindings: Vec<(String, Type, Span)> = Vec::new();
            let mut cond_eff: Option<CondEffects> = None;

            for pat in &arm.patterns {
                match (&subj_ty, pat) {
                    (Some(_), WhenPattern::Wildcard(_)) => {
                        if unguarded && arm.patterns.len() == 1 {
                            has_catch_all = true;
                        }
                        typed_patterns.push(TypedWhenPattern::Wildcard);
                    }
                    (Some(st), WhenPattern::Binding(bname, bspan)) => {
                        if arm.patterns.len() > 1 {
                            return Err(Diagnostic::new(
                                "type",
                                "'var' pattern binding cannot be combined with other patterns in the same arm",
                                *bspan,
                            ));
                        }
                        let bind_ty = if let Some(inner) = st.unwrap_nullable() {
                            if seen_null {
                                inner.clone()
                            } else {
                                st.clone()
                            }
                        } else {
                            st.clone()
                        };
                        arm_binding = Some((bname.clone(), bind_ty, *bspan));
                        if unguarded {
                            has_catch_all = true;
                        }
                        typed_patterns.push(TypedWhenPattern::Binding);
                    }
                    (
                        Some(_),
                        WhenPattern::EnumVariant {
                            enum_path,
                            enum_type_args,
                            variant_name,
                            bindings,
                            span: pspan,
                        },
                    ) => {
                        let Some(eid) = subj_enum_id else {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "cannot match enum variant '{}.{}' against non-enum type '{}'",
                                    enum_path.join("."),
                                    variant_name,
                                    self.fmt_ty(subj_ty.as_ref().unwrap())
                                ),
                                *pspan,
                            ));
                        };
                        if !self.pattern_matches_enum(enum_path, enum_type_args, eid, *pspan)? {
                            let en_name = &self.env.enums[eid.0].name;
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "expected variant of enum '{}', found '{}.{}'",
                                    en_name,
                                    enum_path.join("."),
                                    variant_name
                                ),
                                *pspan,
                            ));
                        }
                        let en = &self.env.enums[eid.0];
                        let Some(&vidx) = en.variant_map.get(variant_name) else {
                            return Err(Diagnostic::new(
                                "type",
                                format!("enum '{}' has no variant '{}'", en.name, variant_name),
                                *pspan,
                            ));
                        };
                        let var_info = &en.variants[vidx];
                        if bindings.len() != var_info.field_types.len() {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "variant '{}.{}' has {} field(s), found {} binding(s)",
                                    en.name,
                                    variant_name,
                                    var_info.field_types.len(),
                                    bindings.len()
                                ),
                                *pspan,
                            ));
                        }
                        let has_named_bindings =
                            bindings.iter().any(|b| matches!(b, EnumBind::Binding(_, _)));
                        if has_named_bindings && arm.patterns.len() > 1 {
                            return Err(Diagnostic::new(
                                "type",
                                "destructured bindings cannot be combined with ',' multi-patterns in one 'when' arm (use '_' for fields)",
                                *pspan,
                            ));
                        }
                        let mut seen_b = HashSet::new();
                        let mut pat_binds = Vec::with_capacity(bindings.len());
                        for (i, b) in bindings.iter().enumerate() {
                            match b {
                                EnumBind::Wildcard(_) => pat_binds.push(None),
                                EnumBind::Binding(bname, bsp) => {
                                    if !seen_b.insert(bname.clone()) {
                                        return Err(Diagnostic::new(
                                            "type",
                                            format!("duplicate pattern binding '{}'", bname),
                                            *bsp,
                                        ));
                                    }
                                    arm_payload_bindings.push((
                                        bname.clone(),
                                        var_info.field_types[i].clone(),
                                        *bsp,
                                    ));
                                    pat_binds.push(Some(bname.clone()));
                                }
                            }
                        }
                        if unguarded {
                            covered_variants.insert(vidx);
                        }
                        typed_patterns.push(TypedWhenPattern::EnumVariant {
                            variant_idx: vidx as u16,
                            bindings: pat_binds,
                        });
                    }
                    (Some(st), WhenPattern::Expr(pe)) => {
                        if let (
                            Some(eid),
                            ExprKind::Member {
                                object,
                                name: vname,
                            },
                        ) = (subj_enum_id, &pe.kind)
                        {
                            if let Some((enum_path, enum_targs)) =
                                extract_path_and_type_args(object)
                            {
                                if !self.is_shadowed(&enum_path[0])
                                    && self.pattern_matches_enum(
                                        &enum_path,
                                        enum_targs,
                                        eid,
                                        pe.span,
                                    )?
                                {
                                    let en = &self.env.enums[eid.0];
                                    let Some(&vidx) = en.variant_map.get(vname) else {
                                        return Err(Diagnostic::new(
                                            "type",
                                            format!(
                                                "enum '{}' has no variant '{}'",
                                                en.name, vname
                                            ),
                                            pe.span,
                                        ));
                                    };
                                    let var_info = &en.variants[vidx];
                                    if !var_info.field_types.is_empty() {
                                        return Err(Diagnostic::new(
                                            "type",
                                            format!(
                                                "variant '{}.{}' carries {} field(s); destructure it as '{}.{}(...)'",
                                                en.name,
                                                vname,
                                                var_info.field_types.len(),
                                                en.name,
                                                vname
                                            ),
                                            pe.span,
                                        ));
                                    }
                                    if unguarded {
                                        covered_variants.insert(vidx);
                                    }
                                    if let Some(nk) = en.underlying {
                                        let val = en.variant_values[vidx];
                                        typed_patterns.push(TypedWhenPattern::Equals(
                                            TypedExpr::new(
                                                TypedExprKind::MakeIntEnum {
                                                    enum_id: eid.0 as u16,
                                                    value: Box::new(TypedExpr::new(
                                                        TypedExprKind::Num(NumVal::from_i128(
                                                            nk, val,
                                                        )),
                                                        Type::from_num_kind(nk),
                                                        pe.span,
                                                    )),
                                                },
                                                Type::Enum(eid),
                                                pe.span,
                                            ),
                                        ));
                                    } else {
                                        typed_patterns.push(TypedWhenPattern::EnumVariant {
                                            variant_idx: vidx as u16,
                                            bindings: Vec::new(),
                                        });
                                    }
                                    continue;
                                }
                            }
                        }

                        let checked_pe = self.check_expr(pe)?;
                        let dummy_raw = Expr {
                            kind: ExprKind::This,
                            span: pe.span,
                        };
                        let dummy_subj = TypedExpr::new(TypedExprKind::Null, st.clone(), pe.span);
                        let (_, coerced_pe) =
                            self.unify_equality(&dummy_raw, dummy_subj, pe, checked_pe, pe.span)?;
                        if unguarded {
                            if matches!(pe.kind, ExprKind::Null) {
                                seen_null = true;
                            } else if *st == Type::Bool {
                                match pe.kind {
                                    ExprKind::Bool(true) => seen_true = true,
                                    ExprKind::Bool(false) => seen_false = true,
                                    _ => {}
                                }
                            }
                        }
                        typed_patterns.push(TypedWhenPattern::Equals(coerced_pe));
                    }
                    (None, WhenPattern::Wildcard(_)) => {
                        if unguarded {
                            has_catch_all = true;
                        }
                        typed_patterns.push(TypedWhenPattern::Wildcard);
                    }
                    (None, WhenPattern::Expr(pe)) => {
                        let checked_cond = self.check_bool_expr(pe)?;
                        cond_eff = Some(self.extract_cond_effects(pe)?);
                        typed_patterns.push(TypedWhenPattern::Cond(checked_cond));
                    }
                    (None, WhenPattern::Binding(_, bspan))
                    | (None, WhenPattern::EnumVariant { span: bspan, .. }) => {
                        return Err(Diagnostic::new(
                            "type",
                            "pattern binding requires a 'when' subject",
                            *bspan,
                        ));
                    }
                }
            }

            let saved_narrowed = self.cur().narrowed.clone();
            self.push_scope();
            let arm_res = (|| {
                if let Some((bname, bty, bspan)) = arm_binding.as_ref() {
                    self.declare_local(bname.clone(), bty.clone(), false, false, *bspan)?;
                }
                for (bname, bty, bspan) in &arm_payload_bindings {
                    self.declare_local(bname.clone(), bty.clone(), false, false, *bspan)?;
                }
                if let Some(eff) = &cond_eff {
                    self.apply_cond_effects(eff)?;
                }
                let checked_guard = match &arm.guard {
                    Some(g) => Some(self.check_bool_expr(g)?),
                    None => None,
                };
                match &arm.body {
                    ValueBlockOrExpr::Expr(e) => {
                        let ce = self.check_expr(e)?;
                        let yty = ce.ty.clone();
                        Ok((checked_guard, Vec::new(), Some(Box::new(ce)), yty))
                    }
                    ValueBlockOrExpr::Block { stmts, tail, .. } => {
                        let c_stmts = self.check_stmt_sequence(stmts)?;
                        let (c_tail, yty) = match tail {
                            Some(t) => {
                                let ct = self.check_expr(t)?;
                                let y = ct.ty.clone();
                                (Some(Box::new(ct)), y)
                            }
                            None => {
                                let y = if stmts_diverge(&c_stmts) {
                                    Type::Never
                                } else {
                                    Type::Void
                                };
                                (None, y)
                            }
                        };
                        Ok((checked_guard, c_stmts, c_tail, yty))
                    }
                }
            })();
            let entries = self.pop_scope();
            self.cur_mut().narrowed = saved_narrowed;
            let (checked_guard, mut c_stmts, c_tail, yield_ty) = arm_res?;
            if let Some(entries) = entries {
                self.apply_scope_immutability(&mut c_stmts, &entries);
            }

            drafts.push(CheckedArmDraft {
                patterns: typed_patterns,
                binding: arm_binding.map(|(n, _, _)| n),
                guard: checked_guard,
                stmts: c_stmts,
                tail: c_tail,
                yield_ty,
                span: arm.span,
            });
        }

        let mut unified_ty: Option<Type> = None;
        for d in &drafts {
            if d.yield_ty == Type::Never {
                continue;
            }
            unified_ty = Some(match unified_ty {
                None => d.yield_ty.clone(),
                Some(cur) => self.unify_branch_types(cur, d.yield_ty.clone(), d.span)?,
            });
        }
        let result_ty = unified_ty.unwrap_or(Type::Never);
        let result_is_void = result_ty == Type::Void;

        if result_ty != Type::Void && result_ty != Type::Never {
            let enum_exhaustive = match &subj_ty {
                Some(Type::Enum(eid)) => {
                    !self.env.enums[eid.0].is_flags
                        && covered_variants.len() == self.env.enums[eid.0].variants.len()
                }
                Some(Type::Nullable(inner)) => match inner.as_ref() {
                    Type::Enum(eid) => {
                        !self.env.enums[eid.0].is_flags
                            && seen_null
                            && covered_variants.len() == self.env.enums[eid.0].variants.len()
                    }
                    _ => false,
                },
                _ => false,
            };
            let exhaustive = has_catch_all
                || enum_exhaustive
                || (subj_ty == Some(Type::Bool) && seen_true && seen_false);

            if !exhaustive {
                if let Some(eid) = subj_enum_id {
                    if self.env.enums[eid.0].is_flags {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "non-exhaustive 'when' on [Flags] enum '{}'; add a '_' wildcard branch",
                                self.env.enums[eid.0].name
                            ),
                            span,
                        ));
                    }
                    let missing: Vec<&str> = self.env.enums[eid.0]
                        .variants
                        .iter()
                        .filter(|v| !covered_variants.contains(&v.index))
                        .map(|v| v.name.as_str())
                        .collect();
                    let null_hint = if subj_ty
                        .as_ref()
                        .is_some_and(|t| t.unwrap_nullable().is_some())
                        && !seen_null
                    {
                        " (and 'null')"
                    } else {
                        ""
                    };
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "non-exhaustive 'when' on enum '{}'; missing variant(s): {}{}",
                            self.env.enums[eid.0].name,
                            missing.join(", "),
                            null_hint
                        ),
                        span,
                    ));
                }
                return Err(Diagnostic::new(
                    "type",
                    "non-exhaustive 'when' expression; add a '_' wildcard branch",
                    span,
                ));
            }
        }

        let mut typed_arms = Vec::with_capacity(drafts.len());
        for d in drafts {
            let coerced_tail = match d.tail {
                Some(t) => {
                    if result_is_void || result_ty == Type::Never {
                        Some(t)
                    } else {
                        let sp = t.span;
                        Some(Box::new(self.coerce_assignable(*t, &result_ty, sp)?))
                    }
                }
                None => None,
            };
            typed_arms.push(TypedWhenArm {
                patterns: d.patterns,
                binding: d.binding,
                guard: d.guard,
                stmts: d.stmts,
                tail: coerced_tail,
            });
        }

        Ok(TypedExpr::new(
            TypedExprKind::WhenExpr {
                subject: checked_subj.map(Box::new),
                arms: typed_arms,
                result_is_void,
            },
            result_ty,
            span,
        ))
    }

    pub(super) fn unify_branch_types(&self, a: Type, b: Type, span: Span) -> Result<Type, Diagnostic> {
        if a == b {
            return Ok(a);
        }
        if let (Some(na), Some(nb)) = (a.num_kind(), b.num_kind()) {
            if let Some(common) = NumKind::common_binary_type(na, nb) {
                return Ok(Type::from_num_kind(common));
            }
        }
        if let (Type::Class(ca), Type::Class(cb)) = (&a, &b) {
            let mut cur = Some(*ca);
            while let Some(anc) = cur {
                if self.env.is_subclass_of(*cb, anc) {
                    return Ok(Type::Class(anc));
                }
                cur = self.env.classes[anc.0].base_class;
            }
        }
        if let (Type::Weak(wa), Type::Weak(wb)) = (&a, &b) {
            let inner = self.unify_branch_types((**wa).clone(), (**wb).clone(), span)?;
            return Ok(Type::Weak(Box::new(inner)));
        }
        if a == Type::Null
            && (b.is_reference()
                || b.unwrap_nullable().is_some()
                || b == Type::String
                || matches!(b, Type::Enum(_) | Type::Weak(_)))
        {
            return Ok(Type::nullable(b));
        }
        if b == Type::Null
            && (a.is_reference()
                || a.unwrap_nullable().is_some()
                || a == Type::String
                || matches!(a, Type::Enum(_) | Type::Weak(_)))
        {
            return Ok(Type::nullable(a));
        }
        if let Some(ai) = a.unwrap_nullable() {
            if *ai == b || self.env.is_assignable_subtype(&b, ai) {
                return Ok(a);
            }
            if let (Some(na), Some(nb)) = (ai.num_kind(), b.num_kind()) {
                if let Some(common) = NumKind::common_binary_type(na, nb) {
                    return Ok(Type::nullable(Type::from_num_kind(common)));
                }
            }
        }
        if let Some(bi) = b.unwrap_nullable() {
            if *bi == a || self.env.is_assignable_subtype(&a, bi) {
                return Ok(b);
            }
            if let (Some(na), Some(nb)) = (a.num_kind(), bi.num_kind()) {
                if let Some(common) = NumKind::common_binary_type(na, nb) {
                    return Ok(Type::nullable(Type::from_num_kind(common)));
                }
            }
        }
        Err(Diagnostic::new(
            "type",
            format!(
                "incompatible branch types in 'when'/array: '{}' vs '{}'",
                self.fmt_ty(&a),
                self.fmt_ty(&b)
            ),
            span,
        ))
    }

    pub(super) fn binop_to_overload(op: BinOp) -> Option<OverloadOp> {
        match op {
            BinOp::Add => Some(OverloadOp::Add),
            BinOp::Sub => Some(OverloadOp::Sub),
            BinOp::Mul => Some(OverloadOp::Mul),
            BinOp::Div => Some(OverloadOp::Div),
            BinOp::Mod => Some(OverloadOp::Mod),
            BinOp::BitAnd => Some(OverloadOp::BitAnd),
            BinOp::BitOr => Some(OverloadOp::BitOr),
            BinOp::BitXor => Some(OverloadOp::BitXor),
            BinOp::Shl => Some(OverloadOp::Shl),
            BinOp::Shr => Some(OverloadOp::Shr),
            BinOp::Eq => Some(OverloadOp::Eq),
            BinOp::Ne => Some(OverloadOp::Ne),
            BinOp::Lt => Some(OverloadOp::Lt),
            BinOp::Le => Some(OverloadOp::Le),
            BinOp::Gt => Some(OverloadOp::Gt),
            BinOp::Ge => Some(OverloadOp::Ge),
            BinOp::And | BinOp::Or => None,
        }
    }

    pub(super) fn match_op_arg(
        &self,
        raw_expr: &Expr,
        checked: &TypedExpr,
        expected: &Type,
    ) -> Option<(u8, TypedExpr)> {
        if checked.ty == *expected {
            return Some((0, checked.clone()));
        }
        if let Some(nk) = expected.num_kind() {
            if let Ok(Some(lit)) = self.try_check_literal_for_num(raw_expr, nk) {
                return Some((1, lit));
            }
        }
        if let Ok(widened) = self.coerce_assignable(checked.clone(), expected, raw_expr.span) {
            return Some((2, widened));
        }
        None
    }

    pub(super) fn try_resolve_binary_operator(
        &self,
        op: BinOp,
        left_raw: &Expr,
        lhs: &TypedExpr,
        right_raw: &Expr,
        rhs: &TypedExpr,
        span: Span,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        let Some(overload_op) = Self::binop_to_overload(op) else {
            return Ok(None);
        };
        // Keep null comparisons working cleanly via standard equality.
        if matches!(op, BinOp::Eq | BinOp::Ne) && (lhs.ty == Type::Null || rhs.ty == Type::Null) {
            return Ok(None);
        }

        let mut candidates: Vec<OperatorSig> = Vec::new();
        if let Type::Class(lcid) = lhs.ty {
            for s in &self.env.classes[lcid.0].operators {
                if s.op == overload_op && s.params.len() == 2 {
                    candidates.push(s.clone());
                }
            }
        }
        if let Type::Class(rcid) = rhs.ty {
            if lhs.ty != Type::Class(rcid) {
                for s in &self.env.classes[rcid.0].operators {
                    if s.op == overload_op && s.params.len() == 2 {
                        candidates.push(s.clone());
                    }
                }
            }
        }
        if candidates.is_empty() {
            return Ok(None);
        }

        let mut best_score: Option<u8> = None;
        let mut matches_at_best: Vec<(OperatorSig, TypedExpr, TypedExpr)> = Vec::new();
        for sig in candidates {
            let Some((s0, a0)) = self.match_op_arg(left_raw, lhs, &sig.params[0]) else {
                continue;
            };
            let Some((s1, a1)) = self.match_op_arg(right_raw, rhs, &sig.params[1]) else {
                continue;
            };
            let total = s0 + s1;
            match best_score {
                None => {
                    best_score = Some(total);
                    matches_at_best.push((sig, a0, a1));
                }
                Some(cur) if total < cur => {
                    best_score = Some(total);
                    matches_at_best.clear();
                    matches_at_best.push((sig, a0, a1));
                }
                Some(cur) if total == cur => {
                    matches_at_best.push((sig, a0, a1));
                }
                _ => {}
            }
        }

        if matches_at_best.is_empty() {
            return Ok(None);
        }
        if matches_at_best.len() > 1 {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "ambiguous operator '{}' call for operands '{}' and '{}'",
                    overload_op.symbol(),
                    self.fmt_ty(&lhs.ty),
                    self.fmt_ty(&rhs.ty)
                ),
                span,
            ));
        }

        let (sig, a0, a1) = matches_at_best.pop().unwrap();
        Ok(Some(TypedExpr::new(
            TypedExprKind::CallFunc {
                func_id: sig.func_id.0 as u16,
                args: vec![a0, a1],
            },
            sig.return_ty,
            span,
        )))
    }

    pub(super) fn is_unsuffixed_num_literal(expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Int(_, IntSuffix::None) | ExprKind::Float(_, FloatSuffix::None) => true,
            ExprKind::Unary {
                op: UnaryOp::Neg | UnaryOp::Plus,
                expr: inner,
            } => Self::is_unsuffixed_num_literal(inner),
            _ => false,
        }
    }

    pub(super) fn unify_binary_numerics(
        &self,
        left_raw: &Expr,
        lhs: TypedExpr,
        right_raw: &Expr,
        rhs: TypedExpr,
        span: Span,
    ) -> Result<(TypedExpr, TypedExpr, NumKind), Diagnostic> {
        let Some(la) = lhs.ty.num_kind() else {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "numeric operator requires numeric operands, found '{}' and '{}'",
                    self.fmt_ty(&lhs.ty),
                    self.fmt_ty(&rhs.ty)
                ),
                span,
            ));
        };
        let Some(rb) = rhs.ty.num_kind() else {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "numeric operator requires numeric operands, found '{}' and '{}'",
                    self.fmt_ty(&lhs.ty),
                    self.fmt_ty(&rhs.ty)
                ),
                span,
            ));
        };

        if la != rb {
            let l_un = Self::is_unsuffixed_num_literal(left_raw);
            let r_un = Self::is_unsuffixed_num_literal(right_raw);
            if r_un && !l_un {
                if let Ok(Some(lit)) = self.try_check_literal_for_num(right_raw, la) {
                    if !lit.ty.is_float() || la == NumKind::Double || matches!(&lit.kind, TypedExprKind::Num(NumVal::Float(v)) if v.is_finite()) {
                        return Ok((lhs, lit, la));
                    }
                }
            } else if l_un && !r_un {
                if let Ok(Some(lit)) = self.try_check_literal_for_num(left_raw, rb) {
                    if !lit.ty.is_float() || rb == NumKind::Double || matches!(&lit.kind, TypedExprKind::Num(NumVal::Float(v)) if v.is_finite()) {
                        return Ok((lit, rhs, rb));
                    }
                }
            }
        }

        let Some(common) = NumKind::common_binary_type(la, rb) else {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "operator cannot be applied to operands of type '{}' and '{}' without explicit cast",
                    self.fmt_ty(&lhs.ty),
                    self.fmt_ty(&rhs.ty)
                ),
                span,
            ));
        };
        let target_ty = Type::from_num_kind(common);
        let l = self.coerce_assignable(lhs, &target_ty, left_raw.span)?;
        let r = self.coerce_assignable(rhs, &target_ty, right_raw.span)?;
        Ok((l, r, common))
    }

    pub(super) fn check_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if op == BinOp::And {
            let lhs = self.check_expr(left)?;
            if lhs.ty != Type::Bool {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "logical '&&' requires 'bool' left operand, found '{}'",
                        self.fmt_ty(&lhs.ty)
                    ),
                    span,
                ));
            }
            let eff = self.extract_cond_effects(left)?;
            let saved_narrowed = self.cur().narrowed.clone();
            let need_scope = !eff.is_bindings.is_empty() && !self.cur().is_top_level;
            if need_scope {
                self.push_scope();
            }
            let rhs_res = (|| {
                self.apply_cond_effects(&eff)?;
                self.check_expr(right)
            })();
            if need_scope {
                self.pop_scope();
            }
            self.cur_mut().narrowed = saved_narrowed;
            let rhs = rhs_res?;
            if rhs.ty != Type::Bool {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "logical '&&' requires 'bool' right operand, found '{}'",
                        self.fmt_ty(&rhs.ty)
                    ),
                    span,
                ));
            }
            return Ok(TypedExpr::new(
                TypedExprKind::Binary {
                    op: TypedBinOp::And,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                Type::Bool,
                span,
            ));
        }

        let lhs = self.check_expr(left)?;
        let rhs = self.check_expr(right)?;

        if matches!(lhs.ty, Type::Class(_)) || matches!(rhs.ty, Type::Class(_)) {
            if let Some(overloaded) =
                self.try_resolve_binary_operator(op, left, &lhs, right, &rhs, span)?
            {
                return Ok(overloaded);
            }
        }

        match op {
            BinOp::Or => {
                if lhs.ty != Type::Bool || rhs.ty != Type::Bool {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "logical operator requires 'bool' operands, found '{}' and '{}'",
                            self.fmt_ty(&lhs.ty),
                            self.fmt_ty(&rhs.ty)
                        ),
                        span,
                    ));
                }
                Ok(TypedExpr::new(
                    TypedExprKind::Binary {
                        op: TypedBinOp::Or,
                        left: Box::new(lhs),
                        right: Box::new(rhs),
                    },
                    Type::Bool,
                    span,
                ))
            }
            BinOp::And => unreachable!(),
            BinOp::Eq | BinOp::Ne => {
                let typed_op = if op == BinOp::Eq {
                    TypedBinOp::Eq
                } else {
                    TypedBinOp::Ne
                };
                let (l, r) = self.unify_equality(left, lhs, right, rhs, span)?;
                Ok(TypedExpr::new(
                    TypedExprKind::Binary {
                        op: typed_op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    Type::Bool,
                    span,
                ))
            }
            BinOp::Add if lhs.ty == Type::String || rhs.ty == Type::String => {
                if lhs.ty == Type::Void || rhs.ty == Type::Void {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot concatenate 'void' with 'string'",
                        span,
                    ));
                }
                let l = if lhs.ty == Type::String {
                    lhs
                } else {
                    let s = lhs.span;
                    TypedExpr::new(TypedExprKind::ToString(Box::new(lhs)), Type::String, s)
                };
                let r = if rhs.ty == Type::String {
                    rhs
                } else {
                    let s = rhs.span;
                    TypedExpr::new(TypedExprKind::ToString(Box::new(rhs)), Type::String, s)
                };
                Ok(TypedExpr::new(
                    TypedExprKind::Binary {
                        op: TypedBinOp::ConcatString,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    Type::String,
                    span,
                ))
            }
            BinOp::Shl | BinOp::Shr => {
                let Some(nk) = lhs.ty.num_kind().filter(|k| k.is_int()) else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "shift operator requires integer left operand, found '{}'",
                            self.fmt_ty(&lhs.ty)
                        ),
                        span,
                    ));
                };
                let rhs_ty_fmt = self.fmt_ty(&rhs.ty);
                let shift_amt = if Self::is_unsuffixed_num_literal(right) {
                    self.try_check_literal_for_num(right, NumKind::Int)?
                        .unwrap_or(rhs)
                } else {
                    self.coerce_assignable(rhs, &Type::Int, right.span).map_err(|_| {
                        Diagnostic::new(
                            "type",
                            format!(
                                "shift count must be 'int' (or smaller integer), found '{}'",
                                rhs_ty_fmt
                            ),
                            right.span,
                        )
                    })?
                };
                let typed_op = if op == BinOp::Shl {
                    TypedBinOp::Shl(nk)
                } else {
                    TypedBinOp::Shr(nk)
                };
                Ok(TypedExpr::new(
                    TypedExprKind::Binary {
                        op: typed_op,
                        left: Box::new(lhs),
                        right: Box::new(shift_amt),
                    },
                    Type::from_num_kind(nk),
                    span,
                ))
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => {
                if let (Type::Enum(eid1), Type::Enum(eid2)) = (lhs.ty.clone(), rhs.ty.clone()) {
                    if eid1 == eid2 {
                        if let Some(nk) = self.env.enums[eid1.0].underlying {
                            let typed_op = match op {
                                BinOp::BitAnd => TypedBinOp::BitAnd(nk),
                                BinOp::BitOr => TypedBinOp::BitOr(nk),
                                BinOp::BitXor => TypedBinOp::BitXor(nk),
                                _ => unreachable!(),
                            };
                            let inner_ty = Type::from_num_kind(nk);
                            let raw = TypedExpr::new(
                                TypedExprKind::Binary {
                                    op: typed_op,
                                    left: Box::new(TypedExpr::new(
                                        TypedExprKind::UnboxIntEnum(Box::new(lhs)),
                                        inner_ty.clone(),
                                        left.span,
                                    )),
                                    right: Box::new(TypedExpr::new(
                                        TypedExprKind::UnboxIntEnum(Box::new(rhs)),
                                        inner_ty.clone(),
                                        right.span,
                                    )),
                                },
                                inner_ty,
                                span,
                            );
                            return Ok(TypedExpr::new(
                                TypedExprKind::MakeIntEnum {
                                    enum_id: eid1.0 as u16,
                                    value: Box::new(raw),
                                },
                                Type::Enum(eid1),
                                span,
                            ));
                        }
                    }
                }
                if !lhs.ty.is_integer() || !rhs.ty.is_integer() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "bitwise operator requires integer operands, found '{}' and '{}'",
                            self.fmt_ty(&lhs.ty),
                            self.fmt_ty(&rhs.ty)
                        ),
                        span,
                    ));
                }
                let (l, r, common) = self.unify_binary_numerics(left, lhs, right, rhs, span)?;
                if !common.is_int() {
                    return Err(Diagnostic::new(
                        "type",
                        "bitwise operator requires integer operands",
                        span,
                    ));
                }
                let typed_op = match op {
                    BinOp::BitAnd => TypedBinOp::BitAnd(common),
                    BinOp::BitOr => TypedBinOp::BitOr(common),
                    BinOp::BitXor => TypedBinOp::BitXor(common),
                    _ => unreachable!(),
                };
                Ok(TypedExpr::new(
                    TypedExprKind::Binary {
                        op: typed_op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    Type::from_num_kind(common),
                    span,
                ))
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                let (l, r, common) = self.unify_binary_numerics(left, lhs, right, rhs, span)?;
                let typed_op = match op {
                    BinOp::Add => TypedBinOp::AddNum(common),
                    BinOp::Sub => TypedBinOp::SubNum(common),
                    BinOp::Mul => TypedBinOp::MulNum(common),
                    BinOp::Div => TypedBinOp::DivNum(common),
                    BinOp::Mod => TypedBinOp::ModNum(common),
                    _ => unreachable!(),
                };
                Ok(TypedExpr::new(
                    TypedExprKind::Binary {
                        op: typed_op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    Type::from_num_kind(common),
                    span,
                ))
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if let (Type::Enum(eid1), Type::Enum(eid2)) = (&lhs.ty, &rhs.ty) {
                    if eid1 == eid2 {
                        if let Some(nk) = self.env.enums[eid1.0].underlying {
                            let typed_op = match op {
                                BinOp::Lt => TypedBinOp::LtNum(nk),
                                BinOp::Le => TypedBinOp::LeNum(nk),
                                BinOp::Gt => TypedBinOp::GtNum(nk),
                                BinOp::Ge => TypedBinOp::GeNum(nk),
                                _ => unreachable!(),
                            };
                            let inner_ty = Type::from_num_kind(nk);
                            return Ok(TypedExpr::new(
                                TypedExprKind::Binary {
                                    op: typed_op,
                                    left: Box::new(TypedExpr::new(
                                        TypedExprKind::UnboxIntEnum(Box::new(lhs)),
                                        inner_ty.clone(),
                                        left.span,
                                    )),
                                    right: Box::new(TypedExpr::new(
                                        TypedExprKind::UnboxIntEnum(Box::new(rhs)),
                                        inner_ty,
                                        right.span,
                                    )),
                                },
                                Type::Bool,
                                span,
                            ));
                        }
                    }
                }
                let (l, r, common) = self.unify_binary_numerics(left, lhs, right, rhs, span)?;
                let typed_op = match op {
                    BinOp::Lt => TypedBinOp::LtNum(common),
                    BinOp::Le => TypedBinOp::LeNum(common),
                    BinOp::Gt => TypedBinOp::GtNum(common),
                    BinOp::Ge => TypedBinOp::GeNum(common),
                    _ => unreachable!(),
                };
                Ok(TypedExpr::new(
                    TypedExprKind::Binary {
                        op: typed_op,
                        left: Box::new(l),
                        right: Box::new(r),
                    },
                    Type::Bool,
                    span,
                ))
            }
        }
    }

    pub(super) fn unify_equality(
        &self,
        left_raw: &Expr,
        lhs: TypedExpr,
        right_raw: &Expr,
        rhs: TypedExpr,
        span: Span,
    ) -> Result<(TypedExpr, TypedExpr), Diagnostic> {
        if matches!(lhs.ty, Type::SpanView { .. }) || matches!(rhs.ty, Type::SpanView { .. }) {
            return Err(Diagnostic::new(
                "type",
                "operator '==' / '!=' cannot be applied to Span<T> or ReadOnlySpan<T>; use '.SequenceEqual(...)' instead",
                span,
            ));
        }
        if lhs.ty == rhs.ty && lhs.ty != Type::Void {
            return Ok((lhs, rhs));
        }
        if self.env.is_assignable_subtype(&lhs.ty, &rhs.ty)
            || self.env.is_assignable_subtype(&rhs.ty, &lhs.ty)
        {
            return Ok((lhs, rhs));
        }
        if lhs.ty.is_numeric() && rhs.ty.is_numeric() {
            let (l, r, _) = self.unify_binary_numerics(left_raw, lhs, right_raw, rhs, span)?;
            return Ok((l, r));
        }
        if lhs.ty == Type::Null && rhs.ty.unwrap_nullable().is_some() {
            return Ok((lhs, rhs));
        }
        if rhs.ty == Type::Null && lhs.ty.unwrap_nullable().is_some() {
            return Ok((lhs, rhs));
        }
        if let Some(li) = lhs.ty.unwrap_nullable() {
            if *li == rhs.ty || self.env.is_assignable_subtype(&rhs.ty, li) {
                return Ok((lhs, rhs));
            }
            if let (Some(na), Some(nb)) = (li.num_kind(), rhs.ty.num_kind()) {
                if Self::is_unsuffixed_num_literal(right_raw) {
                    if let Ok(Some(lit)) = self.try_check_literal_for_num(right_raw, na) {
                        return Ok((lhs, lit));
                    }
                }
                if nb.can_implicitly_widen_to(na) {
                    let r = self.coerce_assignable(rhs, li, right_raw.span)?;
                    return Ok((lhs, r));
                }
                if na.can_implicitly_widen_to(nb) {
                    let target = Type::from_num_kind(nb);
                    let l = TypedExpr::new(
                        TypedExprKind::CastNum {
                            expr: Box::new(lhs),
                            from: na,
                            to: nb,
                        },
                        target,
                        left_raw.span,
                    );
                    return Ok((l, rhs));
                }
            }
        }
        if let Some(ri) = rhs.ty.unwrap_nullable() {
            if *ri == lhs.ty || self.env.is_assignable_subtype(&lhs.ty, ri) {
                return Ok((lhs, rhs));
            }
            if let (Some(na), Some(nb)) = (lhs.ty.num_kind(), ri.num_kind()) {
                if Self::is_unsuffixed_num_literal(left_raw) {
                    if let Ok(Some(lit)) = self.try_check_literal_for_num(left_raw, nb) {
                        return Ok((lit, rhs));
                    }
                }
                if na.can_implicitly_widen_to(nb) {
                    let l = self.coerce_assignable(lhs, ri, left_raw.span)?;
                    return Ok((l, rhs));
                }
                if nb.can_implicitly_widen_to(na) {
                    let target = Type::from_num_kind(na);
                    let r = TypedExpr::new(
                        TypedExprKind::CastNum {
                            expr: Box::new(rhs),
                            from: nb,
                            to: na,
                        },
                        target,
                        right_raw.span,
                    );
                    return Ok((lhs, r));
                }
            }
        }
        if matches!((&lhs.ty, &rhs.ty), (Type::Tuple(_), Type::Tuple(_))) {
            if let Ok(r_coerced) = self.coerce_assignable(rhs.clone(), &lhs.ty, span) {
                return Ok((lhs, r_coerced));
            }
            if let Ok(l_coerced) = self.coerce_assignable(lhs.clone(), &rhs.ty, span) {
                return Ok((l_coerced, rhs));
            }
        }
        Err(Diagnostic::new(
            "type",
            format!(
                "cannot compare '{}' and '{}'",
                self.fmt_ty(&lhs.ty),
                self.fmt_ty(&rhs.ty)
            ),
            span,
        ))
    }

    pub(super) fn resolve_target(
        &mut self,
        target: &Expr,
        is_direct_assign: bool,
    ) -> Result<(TypedTarget, Type, bool), Diagnostic> {
        match &target.kind {
            ExprKind::This => {
                if self.cur().is_ctor || (!is_direct_assign && self.cur().can_mutate_this_struct) {
                    if let Some(cid) = self.current_class_id() {
                        if self.env.classes[cid.0].kind != ClassKind::Class {
                            return Ok((
                                TypedTarget::Local("this".to_string()),
                                Type::Class(cid),
                                false,
                            ));
                        }
                    }
                }
                Err(Diagnostic::new(
                    "type",
                    "cannot assign directly to 'this'",
                    target.span,
                ))
            }
            ExprKind::Ident(name) => {
                match self.resolve_variable(name, false) {
                    ResolvedBinding::Local(ty, is_const, is_weak) => {
                        if is_const {
                            let msg = if self
                                .lookup_local_declared(name)
                                .is_some_and(|e| e.pass_mode == ParamPassMode::In)
                            {
                                format!("cannot modify readonly 'in' parameter '{}'", name)
                            } else {
                                format!("cannot modify 'const'/'readonly' variable '{}'", name)
                            };
                            return Err(Diagnostic::new("type", msg, target.span));
                        }
                        if !is_direct_assign {
                            self.check_out_read(name, target.span)?;
                        }
                        self.mark_local_mutated(name);
                        if is_direct_assign {
                            self.cur_mut().narrowed.remove(name);
                        }
                        // Use declared type as target type so reassignments like `int? p = ...; p = null` work after narrowing.
                        let decl_ty = self.lookup_local_declared(name).unwrap().ty.clone();
                        let _ = ty;
                        return Ok((TypedTarget::Local(name.clone()), decl_ty, is_weak));
                    }
                    ResolvedBinding::Upvalue(idx, _, is_const, is_weak) => {
                        if is_const {
                            return Err(Diagnostic::new(
                                "type",
                                format!("cannot modify 'const'/'readonly' variable '{}'", name),
                                target.span,
                            ));
                        }
                        self.resolve_variable(name, true);
                        if is_direct_assign {
                            self.cur_mut().narrowed.remove(name);
                        }
                        let cap_ty = self.cur().captures[idx as usize].1.clone();
                        return Ok((TypedTarget::Upvalue(idx), cap_ty, is_weak));
                    }
                    ResolvedBinding::IllegalByRefCapture(n) => {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot capture 'ref', 'in', or 'out' parameter '{}' inside a lambda",
                                n
                            ),
                            target.span,
                        ));
                    }
                    ResolvedBinding::NotFound => {}
                }
                if let Some(cid) = self.current_class_id() {
                    if let Some(&fidx) = self.env.classes[cid.0].field_map.get(name) {
                        let field_info = self.env.classes[cid.0].fields[fidx].clone();
                        let cls_kind = self.env.classes[cid.0].kind;
                        if !self.can_access_class_member(field_info.owner_class, field_info.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("field '{}' is not accessible", name),
                                target.span,
                            ));
                        }
                        if cls_kind != ClassKind::Class {
                            if !self.cur().can_mutate_this_struct {
                                return Err(Diagnostic::new(
                                    "type",
                                    "cannot mutate 'this' field inside a struct/record method; structs are value types — return a new value or use 'with'",
                                    target.span,
                                ));
                            }
                            if field_info.is_const && !is_direct_assign {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!("cannot modify 'const'/'readonly' field '{}'", name),
                                    target.span,
                                ));
                            }
                            return Ok((
                                TypedTarget::StructField {
                                    owner: Box::new(TypedTarget::Local("this".to_string())),
                                    field_idx: fidx as u16,
                                },
                                field_info.ty,
                                false,
                            ));
                        }
                        if field_info.is_const
                            && !(self.cur().is_ctor
                                && is_direct_assign
                                && field_info.owner_class == cid)
                        {
                            return Err(Diagnostic::new(
                                "type",
                                format!("cannot modify 'const'/'readonly' field '{}'", name),
                                target.span,
                            ));
                        }
                        let (this_expr, _) = self.resolve_this_expr(target.span)?;
                        return Ok((
                            TypedTarget::Field {
                                object: Box::new(this_expr),
                                field_idx: fidx as u16,
                            },
                            field_info.ty,
                            field_info.is_weak,
                        ));
                    }
                    if let Some(&sfidx) = self.env.classes[cid.0].static_field_map.get(name) {
                        let sf = self.env.classes[cid.0].static_fields[sfidx].clone();
                        if !self.can_access_class_member(sf.owner_class, sf.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("static field '{}' is not accessible", name),
                                target.span,
                            ));
                        }
                        if sf.is_const {
                            return Err(Diagnostic::new(
                                "type",
                                format!("cannot modify 'const'/'readonly' static field '{}'", name),
                                target.span,
                            ));
                        }
                        self.env.globals[sf.global_id.0].mutated = true;
                        return Ok((
                            TypedTarget::Global(sf.global_id.0 as u16),
                            sf.ty,
                            sf.is_weak,
                        ));
                    }
                }
                if let Some(gid) = resolve_global_target(self.env, name, &self.cur().scope) {
                    let g = &mut self.env.globals[gid.0];
                    if g.is_const {
                        return Err(Diagnostic::new(
                            "type",
                            format!("cannot modify 'const'/'readonly' global '{}'", name),
                            target.span,
                        ));
                    }
                    g.mutated = true;
                    let ty = g.ty.clone();
                    let is_weak = g.is_weak;
                    if is_direct_assign {
                        self.cur_mut().narrowed.remove(name);
                    }
                    return Ok((TypedTarget::Global(gid.0 as u16), ty, is_weak));
                }
                Err(Diagnostic::new(
                    "type",
                    format!("undefined variable '{}'", name),
                    target.span,
                ))
            }
            ExprKind::Member { object, name } => {
                if matches!(object.kind, ExprKind::Base) {
                    let (this_expr, owner) = self.resolve_this_expr(target.span)?;
                    let MethodOwner::Class(cid) = owner else {
                        return Err(Diagnostic::new(
                            "type",
                            "'base' can only be used inside a class",
                            target.span,
                        ));
                    };
                    let Some(bcid) = self.env.classes[cid.0].base_class else {
                        return Err(Diagnostic::new(
                            "type",
                            "class has no base class",
                            target.span,
                        ));
                    };
                    let base_cls = &self.env.classes[bcid.0];
                    let Some(&fidx) = base_cls.field_map.get(name) else {
                        return Err(Diagnostic::new(
                            "type",
                            format!("base class '{}' has no field '{}'", base_cls.name, name),
                            target.span,
                        ));
                    };
                    let field = &base_cls.fields[fidx];
                    if !self.can_access_class_member(field.owner_class, field.visibility) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("field '{}.{}' is not accessible", base_cls.name, name),
                            target.span,
                        ));
                    }
                    if field.is_const {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot modify 'const'/'readonly' field '{}.{}'",
                                base_cls.name, name
                            ),
                            target.span,
                        ));
                    }
                    let ty = field.ty.clone();
                    let is_weak = field.is_weak;
                    return Ok((
                        TypedTarget::Field {
                            object: Box::new(this_expr),
                            field_idx: fidx as u16,
                        },
                        ty,
                        is_weak,
                    ));
                }

                if let Some(MethodOwner::Class(cid)) =
                    self.try_resolve_static_owner(object, target.span)?
                {
                    let cls_name = self.env.classes[cid.0].name.clone();
                    if let Some(&sfidx) = self.env.classes[cid.0].static_field_map.get(name) {
                        let sf = self.env.classes[cid.0].static_fields[sfidx].clone();
                        if !self.can_access_class_member(sf.owner_class, sf.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("static field '{}.{}' is not accessible", cls_name, name),
                                target.span,
                            ));
                        }
                        if sf.is_const {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "cannot modify 'const'/'readonly' static field '{}.{}'",
                                    cls_name, name
                                ),
                                target.span,
                            ));
                        }
                        self.env.globals[sf.global_id.0].mutated = true;
                        return Ok((
                            TypedTarget::Global(sf.global_id.0 as u16),
                            sf.ty,
                            sf.is_weak,
                        ));
                    }
                    if self.env.classes[cid.0].field_map.contains_key(name) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "instance field '{}.{}' cannot be accessed on type '{}'",
                                cls_name, name, cls_name
                            ),
                            target.span,
                        ));
                    }
                    return Err(Diagnostic::new(
                        "type",
                        format!("type '{}' has no assignable static field '{}'", cls_name, name),
                        target.span,
                    ));
                }

                let is_this = matches!(object.kind, ExprKind::This);
                let checked_obj = self.check_expr(object)?;
                self.resolve_member_field_target(
                    object,
                    checked_obj,
                    name,
                    is_this,
                    is_direct_assign,
                    target.span,
                )
            }
            ExprKind::Index { object, index } => {
                let checked_obj = self.check_expr(object)?;
                let checked_idx = self.check_expr_expect(index, &Type::Int)?;
                match checked_obj.ty.clone() {
                    Type::Array(elem_ty) => Ok((
                        TypedTarget::Index {
                            object: Box::new(checked_obj),
                            index: Box::new(checked_idx),
                        },
                        *elem_ty,
                        false,
                    )),
                    Type::SpanView {
                        elem: elem_ty,
                        readonly: false,
                    } => Ok((
                        TypedTarget::Index {
                            object: Box::new(checked_obj),
                            index: Box::new(checked_idx),
                        },
                        *elem_ty,
                        false,
                    )),
                    Type::SpanView { readonly: true, .. } => Err(Diagnostic::new(
                        "type",
                        "cannot modify element of 'ReadOnlySpan'",
                        target.span,
                    )),
                    other => Err(Diagnostic::new(
                        "type",
                        format!("cannot index into '{}'", self.fmt_ty(&other)),
                        target.span,
                    )),
                }
            }
            _ => Err(Diagnostic::new(
                "type",
                "invalid assignment target",
                target.span,
            )),
        }
    }

    pub(super) fn assign_to_binop(op: AssignOp) -> Option<BinOp> {
        match op {
            AssignOp::Assign => None,
            AssignOp::AddAssign => Some(BinOp::Add),
            AssignOp::SubAssign => Some(BinOp::Sub),
            AssignOp::MulAssign => Some(BinOp::Mul),
            AssignOp::DivAssign => Some(BinOp::Div),
            AssignOp::ModAssign => Some(BinOp::Mod),
            AssignOp::BitAndAssign => Some(BinOp::BitAnd),
            AssignOp::BitOrAssign => Some(BinOp::BitOr),
            AssignOp::BitXorAssign => Some(BinOp::BitXor),
            AssignOp::ShlAssign => Some(BinOp::Shl),
            AssignOp::ShrAssign => Some(BinOp::Shr),
        }
    }

    pub(super) fn resolve_compound_op(
        &mut self,
        target_ty: &Type,
        op: AssignOp,
        value: &Expr,
        span: Span,
    ) -> Result<(TypedCompoundOp, TypedExpr), Diagnostic> {
        if op == AssignOp::AddAssign && *target_ty == Type::String {
            let checked_val = self.check_expr(value)?;
            if checked_val.ty == Type::Void {
                return Err(Diagnostic::new(
                    "type",
                    "cannot concatenate 'void' to 'string'",
                    value.span,
                ));
            }
            let val = if checked_val.ty == Type::String {
                checked_val
            } else {
                let s = checked_val.span;
                TypedExpr::new(TypedExprKind::ToString(Box::new(checked_val)), Type::String, s)
            };
            return Ok((TypedCompoundOp::ConcatString, val));
        }

        let bin_op = Self::assign_to_binop(op)
            .expect("resolve_compound_op called with non-compound AssignOp");

        if let Some(nk) = target_ty.num_kind() {
            match op {
                AssignOp::ShlAssign | AssignOp::ShrAssign => {
                    if !nk.is_int() {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "shift compound assignment requires integer target, found '{}'",
                                self.fmt_ty(target_ty)
                            ),
                            span,
                        ));
                    }
                    let checked_val = self.check_expr_expect(value, &Type::Int)?;
                    let tbin = if op == AssignOp::ShlAssign {
                        TypedBinOp::Shl(nk)
                    } else {
                        TypedBinOp::Shr(nk)
                    };
                    return Ok((TypedCompoundOp::BinOp(tbin), checked_val));
                }
                AssignOp::BitAndAssign | AssignOp::BitOrAssign | AssignOp::BitXorAssign => {
                    if !nk.is_int() {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "bitwise compound assignment requires integer target, found '{}'",
                                self.fmt_ty(target_ty)
                            ),
                            span,
                        ));
                    }
                    let checked_val = self.check_expr_expect(value, target_ty)?;
                    let tbin = match op {
                        AssignOp::BitAndAssign => TypedBinOp::BitAnd(nk),
                        AssignOp::BitOrAssign => TypedBinOp::BitOr(nk),
                        AssignOp::BitXorAssign => TypedBinOp::BitXor(nk),
                        _ => unreachable!(),
                    };
                    return Ok((TypedCompoundOp::BinOp(tbin), checked_val));
                }
                AssignOp::AddAssign
                | AssignOp::SubAssign
                | AssignOp::MulAssign
                | AssignOp::DivAssign
                | AssignOp::ModAssign => {
                    let checked_val = self.check_expr_expect(value, target_ty)?;
                    let tbin = match op {
                        AssignOp::AddAssign => TypedBinOp::AddNum(nk),
                        AssignOp::SubAssign => TypedBinOp::SubNum(nk),
                        AssignOp::MulAssign => TypedBinOp::MulNum(nk),
                        AssignOp::DivAssign => TypedBinOp::DivNum(nk),
                        AssignOp::ModAssign => TypedBinOp::ModNum(nk),
                        _ => unreachable!(),
                    };
                    return Ok((TypedCompoundOp::BinOp(tbin), checked_val));
                }
                AssignOp::Assign => unreachable!(),
            }
        }

        if let Type::Class(_) = target_ty {
            let dummy_lhs = TypedExpr::new(TypedExprKind::Null, target_ty.clone(), span);
            let dummy_raw = Expr {
                kind: ExprKind::This,
                span,
            };
            let rhs = self.check_expr(value)?;
            if let Some(call_expr) =
                self.try_resolve_binary_operator(bin_op, &dummy_raw, &dummy_lhs, value, &rhs, span)?
            {
                if call_expr.ty != *target_ty
                    && !self.env.is_assignable_subtype(&call_expr.ty, target_ty)
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "operator '{}' returns '{}' which cannot be assigned to '{}'",
                            Self::binop_to_overload(bin_op)
                                .map(|o| o.symbol())
                                .unwrap_or("?"),
                            self.fmt_ty(&call_expr.ty),
                            self.fmt_ty(target_ty)
                        ),
                        span,
                    ));
                }
                if let TypedExprKind::CallFunc { func_id, mut args } = call_expr.kind {
                    let coerced_rhs = args.pop().unwrap();
                    return Ok((TypedCompoundOp::OverloadFunc(func_id), coerced_rhs));
                }
            }
        }

        Err(Diagnostic::new(
            "type",
            format!(
                "compound assignment is not supported for target type '{}'",
                self.fmt_ty(target_ty)
            ),
            span,
        ))
    }

    pub(super) fn eval_assign_source(
        &mut self,
        src: AssignSource<'_>,
        expected: &Type,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        match src {
            AssignSource::Raw(e) => self.check_expr_expect(e, expected),
            AssignSource::Checked(te) => self.coerce_assignable(te, expected, span),
        }
    }

    pub(super) fn hoist_target_subexprs(
        &mut self,
        target: TypedTarget,
        span: Span,
    ) -> (Vec<TypedStmt>, TypedTarget) {
        match target {
            TypedTarget::Local(_) | TypedTarget::Global(_) | TypedTarget::Upvalue(_) => {
                (Vec::new(), target)
            }
            TypedTarget::Field { object, field_idx } => {
                let obj_ty = object.ty.clone();
                let obj_tmp = format!("$tgt_obj_{}", self.next_temp_id());
                let decl = TypedStmt::LocalDecl {
                    name: obj_tmp.clone(),
                    ty: obj_ty.clone(),
                    is_const: true,
                    is_weak: false,
                    effectively_immutable: true,
                    init: Some(*object),
                };
                let clean = TypedTarget::Field {
                    object: Box::new(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: obj_tmp,
                            is_weak: false,
                        },
                        obj_ty,
                        span,
                    )),
                    field_idx,
                };
                (vec![decl], clean)
            }
            TypedTarget::Index { object, index } => {
                let id = self.next_temp_id();
                let arr_ty = object.ty.clone();
                let idx_ty = index.ty.clone();
                let arr_tmp = format!("$tgt_arr_{}", id);
                let idx_tmp = format!("$tgt_idx_{}", id);
                let d1 = TypedStmt::LocalDecl {
                    name: arr_tmp.clone(),
                    ty: arr_ty.clone(),
                    is_const: true,
                    is_weak: false,
                    effectively_immutable: true,
                    init: Some(*object),
                };
                let d2 = TypedStmt::LocalDecl {
                    name: idx_tmp.clone(),
                    ty: idx_ty.clone(),
                    is_const: true,
                    is_weak: false,
                    effectively_immutable: true,
                    init: Some(*index),
                };
                let clean = TypedTarget::Index {
                    object: Box::new(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: arr_tmp,
                            is_weak: false,
                        },
                        arr_ty,
                        span,
                    )),
                    index: Box::new(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: idx_tmp,
                            is_weak: false,
                        },
                        idx_ty,
                        span,
                    )),
                };
                (vec![d1, d2], clean)
            }
            TypedTarget::StructField { owner, field_idx } => {
                let (stmts, clean_owner) = self.hoist_target_subexprs(*owner, span);
                (
                    stmts,
                    TypedTarget::StructField {
                        owner: Box::new(clean_owner),
                        field_idx,
                    },
                )
            }
        }
    }

    pub(super) fn lookup_target_type(&self, target: &TypedTarget) -> Type {
        match target {
            TypedTarget::Local(name) => self
                .lookup_local_declared(name)
                .map(|e| e.ty.clone())
                .unwrap_or(Type::Void),
            TypedTarget::Global(slot) => self.env.globals[*slot as usize].ty.clone(),
            TypedTarget::Upvalue(idx) => self.cur().captures[*idx as usize].1.clone(),
            TypedTarget::Field { object, field_idx } => {
                if let Type::Class(cid) = object.ty {
                    self.env.classes[cid.0].fields[*field_idx as usize].ty.clone()
                } else {
                    Type::Void
                }
            }
            TypedTarget::Index { object, .. } => {
                if let Type::Array(elem_ty) | Type::SpanView { elem: elem_ty, .. } = &object.ty {
                    (**elem_ty).clone()
                } else {
                    Type::Void
                }
            }
            TypedTarget::StructField { owner, field_idx } => {
                match self.lookup_target_type(owner) {
                    Type::Class(cid) => {
                        self.env.classes[cid.0].fields[*field_idx as usize].ty.clone()
                    }
                    Type::Tuple(tt) => tt.elems[*field_idx as usize].1.clone(),
                    _ => Type::Void,
                }
            }
        }
    }

    pub(super) fn build_target_read_expr(
        &self,
        target: &TypedTarget,
        target_ty: &Type,
        span: Span,
    ) -> TypedExpr {
        let kind = match target {
            TypedTarget::Local(name) => TypedExprKind::LocalGet {
                name: name.clone(),
                is_weak: false,
            },
            TypedTarget::Global(slot) => TypedExprKind::GlobalGet {
                slot: *slot,
                is_weak: false,
            },
            TypedTarget::Upvalue(idx) => TypedExprKind::UpvalueGet {
                idx: *idx,
                is_weak: false,
            },
            TypedTarget::Field { object, field_idx } => TypedExprKind::FieldGet {
                object: object.clone(),
                field_idx: *field_idx,
                is_weak: false,
            },
            TypedTarget::Index { object, index } => TypedExprKind::IndexGet {
                object: object.clone(),
                index: index.clone(),
            },
            TypedTarget::StructField { owner, field_idx } => {
                let owner_ty = self.lookup_target_type(owner);
                let owner_expr = self.build_target_read_expr(owner, &owner_ty, span);
                TypedExprKind::FieldGet {
                    object: Box::new(owner_expr),
                    field_idx: *field_idx,
                    is_weak: false,
                }
            }
        };
        TypedExpr::new(kind, target_ty.clone(), span)
    }

    pub(super) fn finish_assign(
        &mut self,
        typed_target: TypedTarget,
        target_ty: Type,
        is_weak_target: bool,
        op: AssignOp,
        value: AssignSource<'_>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if op == AssignOp::Assign {
            let checked_val = self.eval_assign_source(value, &target_ty, span)?;
            if let TypedTarget::Local(ref lname) = typed_target {
                self.mark_out_assigned(lname);
            }
            Ok(TypedExpr::new(
                TypedExprKind::Assign {
                    target: typed_target,
                    op,
                    value: Box::new(checked_val),
                    compound_op: None,
                    is_weak_target,
                },
                target_ty,
                span,
            ))
        } else if matches!(
            op,
            AssignOp::BitAndAssign | AssignOp::BitOrAssign | AssignOp::BitXorAssign
        ) && matches!(
            target_ty,
            Type::Enum(eid) if self.env.enums[eid.0].underlying.is_some()
        ) {
            let Type::Enum(eid) = target_ty else {
                unreachable!()
            };
            let nk = self.env.enums[eid.0].underlying.unwrap();
            let rhs_val = self.eval_assign_source(value, &target_ty, span)?;
            let (setup_stmts, clean_target) = self.hoist_target_subexprs(typed_target, span);
            let cur_val = self.build_target_read_expr(&clean_target, &target_ty, span);
            let inner_ty = Type::from_num_kind(nk);
            let bin_op = match op {
                AssignOp::BitAndAssign => TypedBinOp::BitAnd(nk),
                AssignOp::BitOrAssign => TypedBinOp::BitOr(nk),
                AssignOp::BitXorAssign => TypedBinOp::BitXor(nk),
                _ => unreachable!(),
            };
            let combined = TypedExpr::new(
                TypedExprKind::MakeIntEnum {
                    enum_id: eid.0 as u16,
                    value: Box::new(TypedExpr::new(
                        TypedExprKind::Binary {
                            op: bin_op,
                            left: Box::new(TypedExpr::new(
                                TypedExprKind::UnboxIntEnum(Box::new(cur_val)),
                                inner_ty.clone(),
                                span,
                            )),
                            right: Box::new(TypedExpr::new(
                                TypedExprKind::UnboxIntEnum(Box::new(rhs_val)),
                                inner_ty.clone(),
                                span,
                            )),
                        },
                        inner_ty,
                        span,
                    )),
                },
                target_ty.clone(),
                span,
            );
            let assign_expr = TypedExpr::new(
                TypedExprKind::Assign {
                    target: clean_target,
                    op: AssignOp::Assign,
                    value: Box::new(combined),
                    compound_op: None,
                    is_weak_target: false,
                },
                target_ty.clone(),
                span,
            );
            if setup_stmts.is_empty() {
                Ok(assign_expr)
            } else {
                Ok(TypedExpr::new(
                    TypedExprKind::BlockExpr {
                        stmts: setup_stmts,
                        tail: Box::new(assign_expr),
                    },
                    target_ty,
                    span,
                ))
            }
        } else {
            let AssignSource::Raw(raw_val) = value else {
                unreachable!("compound assignment always takes raw expr");
            };
            let (cop, val) = self.resolve_compound_op(&target_ty, op, raw_val, span)?;
            Ok(TypedExpr::new(
                TypedExprKind::Assign {
                    target: typed_target,
                    op,
                    value: Box::new(val),
                    compound_op: Some(cop),
                    is_weak_target: false,
                },
                target_ty,
                span,
            ))
        }
    }

    pub(super) fn assign_checked_value(
        &mut self,
        target: &Expr,
        checked_val: TypedExpr,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        self.check_assign_inner(target, AssignOp::Assign, AssignSource::Checked(checked_val), span)
    }

    pub(super) fn check_assign(
        &mut self,
        target: &Expr,
        op: AssignOp,
        value: &Expr,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        self.check_assign_inner(target, op, AssignSource::Raw(value), span)
    }

    pub(super) fn check_assign_inner(
        &mut self,
        target: &Expr,
        op: AssignOp,
        value: AssignSource<'_>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let active_init_local = self.init_target_local.take();
        if let ExprKind::Index { object, index } = &target.kind {
            let checked_obj = self.check_expr(object)?;
            match checked_obj.ty.clone() {
                Type::Array(elem_ty) => {
                    let checked_idx = self.check_expr_expect(index, &Type::Int)?;
                    let typed_target = TypedTarget::Index {
                        object: Box::new(checked_obj),
                        index: Box::new(checked_idx),
                    };
                    return self.finish_assign(typed_target, *elem_ty, false, op, value, span);
                }
                Type::SpanView {
                    elem: elem_ty,
                    readonly: false,
                } => {
                    let checked_idx = self.check_expr_expect(index, &Type::Int)?;
                    let typed_target = TypedTarget::Index {
                        object: Box::new(checked_obj),
                        index: Box::new(checked_idx),
                    };
                    return self.finish_assign(typed_target, *elem_ty, false, op, value, span);
                }
                Type::SpanView { readonly: true, .. } => {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot assign to element of 'ReadOnlySpan'",
                        target.span,
                    ));
                }
                Type::List(elem_ty) => {
                    let checked_idx = self.check_expr_expect(index, &Type::Int)?;
                    let (compound_op, checked_val) = if op == AssignOp::Assign {
                        (None, self.eval_assign_source(value, &elem_ty, span)?)
                    } else {
                        let AssignSource::Raw(raw_val) = value else {
                            unreachable!();
                        };
                        let (cop, cval) = self.resolve_compound_op(&elem_ty, op, raw_val, span)?;
                        (Some(cop), cval)
                    };
                    return Ok(TypedExpr::new(
                        TypedExprKind::BuiltinIndexSet {
                            object: Box::new(checked_obj),
                            index: Box::new(checked_idx),
                            value: Box::new(checked_val),
                            get_std: Some(crate::stdlib::collections::SYM_LIST_GET),
                            set_std: crate::stdlib::collections::SYM_LIST_SET,
                            compound_op,
                        },
                        *elem_ty,
                        span,
                    ));
                }
                Type::Map(k_ty, v_ty) => {
                    let checked_idx = self.check_expr_expect(index, &k_ty)?;
                    let (compound_op, checked_val) = if op == AssignOp::Assign {
                        (None, self.eval_assign_source(value, &v_ty, span)?)
                    } else {
                        let AssignSource::Raw(raw_val) = value else {
                            unreachable!();
                        };
                        let (cop, cval) = self.resolve_compound_op(&v_ty, op, raw_val, span)?;
                        (Some(cop), cval)
                    };
                    return Ok(TypedExpr::new(
                        TypedExprKind::BuiltinIndexSet {
                            object: Box::new(checked_obj),
                            index: Box::new(checked_idx),
                            value: Box::new(checked_val),
                            get_std: Some(crate::stdlib::collections::SYM_MAP_GET),
                            set_std: crate::stdlib::collections::SYM_MAP_SET,
                            compound_op,
                        },
                        *v_ty,
                        span,
                    ));
                }
                Type::Json => {
                    if op != AssignOp::Assign {
                        return Err(Diagnostic::new(
                            "type",
                            "compound assignment is not supported on JsonValue index",
                            span,
                        ));
                    }
                    let raw_idx = self.check_expr(index)?;
                    let (set_std, checked_idx) = if raw_idx.ty == Type::String {
                        (crate::stdlib::json::SYM_JSON_SET_KEY, raw_idx)
                    } else {
                        let int_idx = self.coerce_assignable(raw_idx, &Type::Int, index.span)?;
                        (crate::stdlib::json::SYM_JSON_SET_IDX, int_idx)
                    };
                    let checked_val = self.eval_assign_source(value, &Type::Json, span)?;
                    return Ok(TypedExpr::new(
                        TypedExprKind::BuiltinIndexSet {
                            object: Box::new(checked_obj),
                            index: Box::new(checked_idx),
                            value: Box::new(checked_val),
                            get_std: None,
                            set_std,
                            compound_op: None,
                        },
                        Type::Json,
                        span,
                    ));
                }
                Type::String => {
                    return Err(Diagnostic::new(
                        "type",
                        "strings are immutable; cannot assign to string index",
                        target.span,
                    ));
                }
                Type::Class(cid) => {
                    let cls_kind = self.env.classes[cid.0].kind;
                    let cls_name = self.env.classes[cid.0].name.clone();
                    let Some(idx_info) = self.env.classes[cid.0].indexer.clone() else {
                        return Err(Diagnostic::new(
                            "type",
                            format!("type '{}' does not define an indexer", cls_name),
                            target.span,
                        ));
                    };
                    let Some(set_fid) = idx_info.setter else {
                        return Err(Diagnostic::new(
                            "type",
                            format!("indexer on '{}' is read-only (missing 'set' accessor)", cls_name),
                            target.span,
                        ));
                    };
                    let set_sig = &self.env.functions[set_fid.0];
                    let set_owner = match set_sig.owner {
                        Some(MethodOwner::Class(ocid)) => ocid,
                        _ => cid,
                    };
                    if !self.can_access_class_member(set_owner, set_sig.visibility) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("indexer on '{}' is not accessible", cls_name),
                            target.span,
                        ));
                    }
                    let checked_idx = self.check_expr_expect(index, &idx_info.key_ty)?;
                    let (get_func_id, compound_op, checked_val) = if op == AssignOp::Assign {
                        (None, None, self.eval_assign_source(value, &idx_info.value_ty, span)?)
                    } else {
                        let Some(get_fid) = idx_info.getter else {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "compound assignment on '{}' indexer requires both 'get' and 'set' accessors",
                                    cls_name
                                ),
                                span,
                            ));
                        };
                        let get_sig = &self.env.functions[get_fid.0];
                        let get_owner = match get_sig.owner {
                            Some(MethodOwner::Class(ocid)) => ocid,
                            _ => cid,
                        };
                        if !self.can_access_class_member(get_owner, get_sig.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("indexer 'get' on '{}' is not accessible", cls_name),
                                span,
                            ));
                        }
                        let AssignSource::Raw(raw_val) = value else {
                            unreachable!();
                        };
                        let (cop, cval) =
                            self.resolve_compound_op(&idx_info.value_ty, op, raw_val, span)?;
                        (Some(get_fid.0 as u16), Some(cop), cval)
                    };
                    let result_ty = idx_info.value_ty;
                    if cls_kind == ClassKind::Class {
                        return Ok(TypedExpr::new(
                            TypedExprKind::IndexerSet {
                                receiver: Box::new(checked_obj),
                                set_func_id: set_fid.0 as u16,
                                get_func_id,
                                compound_op,
                                index: Box::new(checked_idx),
                                value: Box::new(checked_val),
                            },
                            result_ty,
                            span,
                        ));
                    } else {
                        let (owner_target, _, _) =
                            self.resolve_target(object, false).map_err(|e| {
                                if e.message.contains("const'/'readonly")
                                    || e.message.contains("cannot modify readonly 'in'")
                                    || e.message.contains("cannot mutate 'this'")
                                    || e.message.contains("cannot capture 'ref', 'in', or 'out'")
                                {
                                    e
                                } else {
                                    Diagnostic::new(
                                        "type",
                                        "cannot mutate temporary or immutable struct/record value via indexer",
                                        target.span,
                                    )
                                }
                            })?;
                        return Ok(TypedExpr::new(
                            TypedExprKind::StructIndexerSet {
                                owner: Box::new(owner_target),
                                set_func_id: set_fid.0 as u16,
                                get_func_id,
                                compound_op,
                                index: Box::new(checked_idx),
                                value: Box::new(checked_val),
                            },
                            result_ty,
                            span,
                        ));
                    }
                }
                Type::Nullable(_) => {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot index directly into nullable type '{}'; check '!= null' or use '??'",
                            self.fmt_ty(&checked_obj.ty)
                        ),
                        target.span,
                    ));
                }
                other => {
                    return Err(Diagnostic::new(
                        "type",
                        format!("cannot index into '{}'", self.fmt_ty(&other)),
                        target.span,
                    ));
                }
            }
        }

        match self.resolve_member_write_target(
            target,
            op == AssignOp::Assign,
            active_init_local.as_deref(),
        )? {
            ResolvedWriteTarget::Property {
                prop,
                cls_id,
                cls_kind,
                owner_expr,
                checked_recv,
                is_base,
                targeting_this,
                receiver_is_init_tmp,
            } => self.finish_property_assign(
                prop,
                cls_id,
                cls_kind,
                owner_expr,
                checked_recv,
                is_base,
                targeting_this,
                receiver_is_init_tmp,
                op,
                value,
                span,
            ),
            ResolvedWriteTarget::InterfaceProperty {
                iface_id,
                iface_name,
                prop,
                checked_recv,
            } => {
                let Some(sidx) = prop.setter_idx else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("property '{}.{}' is read-only and cannot be assigned", iface_name, prop.name),
                        target.span,
                    ));
                };
                let (get_method_idx, compound_op, checked_val) = if op == AssignOp::Assign {
                    (None, None, self.eval_assign_source(value, &prop.ty, span)?)
                } else {
                    let Some(gidx) = prop.getter_idx else {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "compound assignment on '{}.{}' requires both getter and setter",
                                iface_name, prop.name
                            ),
                            span,
                        ));
                    };
                    let AssignSource::Raw(raw_val) = value else {
                        unreachable!();
                    };
                    let (cop, cval) = self.resolve_compound_op(&prop.ty, op, raw_val, span)?;
                    (Some(gidx as u16), Some(cop), cval)
                };
                Ok(TypedExpr::new(
                    TypedExprKind::PropertySet {
                        dispatch: TypedPropertyDispatch::Interface {
                            iface_id: iface_id.0 as u16,
                            get_method_idx,
                            set_method_idx: sidx as u16,
                        },
                        receiver: Some(Box::new(checked_recv)),
                        value: Box::new(checked_val),
                        compound_op,
                    },
                    prop.ty,
                    span,
                ))
            }
            ResolvedWriteTarget::FieldTarget(typed_target, target_ty, is_weak_target) => {
                self.finish_assign(typed_target, target_ty, is_weak_target, op, value, span)
            }
        }
    }

    pub(super) fn check_update(
        &mut self,
        target: &Expr,
        op: UpdateOp,
        prefix: bool,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let active_init_local = self.init_target_local.take();
        match self.resolve_member_write_target(target, false, active_init_local.as_deref())? {
            ResolvedWriteTarget::Property {
                prop,
                cls_id,
                cls_kind,
                owner_expr,
                checked_recv,
                is_base,
                targeting_this,
                ..
            } => self.finish_property_update(
                prop,
                cls_id,
                cls_kind,
                owner_expr,
                checked_recv,
                is_base,
                targeting_this,
                op,
                prefix,
                span,
            ),
            ResolvedWriteTarget::InterfaceProperty {
                iface_id,
                iface_name,
                prop,
                checked_recv,
            } => {
                let (Some(gidx), Some(sidx)) = (prop.getter_idx, prop.setter_idx) else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'{}' on '{}.{}' requires both getter and setter",
                            if op == UpdateOp::Inc { "++" } else { "--" },
                            iface_name,
                            prop.name
                        ),
                        span,
                    ));
                };
                let Some(nk) = prop.ty.num_kind() else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'{}' requires numeric target, found '{}'",
                            if op == UpdateOp::Inc { "++" } else { "--" },
                            self.fmt_ty(&prop.ty)
                        ),
                        span,
                    ));
                };
                Ok(TypedExpr::new(
                    TypedExprKind::PropertyUpdate {
                        dispatch: TypedPropertyDispatch::Interface {
                            iface_id: iface_id.0 as u16,
                            get_method_idx: Some(gidx as u16),
                            set_method_idx: sidx as u16,
                        },
                        receiver: Some(Box::new(checked_recv)),
                        op,
                        prefix,
                        num_kind: nk,
                    },
                    prop.ty,
                    span,
                ))
            }
            ResolvedWriteTarget::FieldTarget(typed_target, target_ty, _) => {
                let Some(nk) = target_ty.num_kind() else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'{}' requires numeric target, found '{}'",
                            if op == UpdateOp::Inc { "++" } else { "--" },
                            self.fmt_ty(&target_ty)
                        ),
                        span,
                    ));
                };
                Ok(TypedExpr::new(
                    TypedExprKind::Update {
                        target: typed_target,
                        op,
                        prefix,
                        num_kind: nk,
                    },
                    target_ty,
                    span,
                ))
            }
        }
    }

    pub(super) fn resolve_member_field_target(
        &mut self,
        object: &Expr,
        checked_obj: TypedExpr,
        name: &str,
        is_this: bool,
        is_direct_assign: bool,
        span: Span,
    ) -> Result<(TypedTarget, Type, bool), Diagnostic> {
        if let Type::Nullable(_) = &checked_obj.ty {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "cannot assign member '{}' on nullable type '{}'",
                    name,
                    self.fmt_ty(&checked_obj.ty)
                ),
                span,
            ));
        }
        match checked_obj.ty {
            Type::Array(_) | Type::String if name == "Length" => Err(Diagnostic::new(
                "type",
                "'Length' is read-only and cannot be assigned",
                span,
            )),
            Type::String if name == "IsEmpty" => Err(Diagnostic::new(
                "type",
                "'IsEmpty' is read-only and cannot be assigned",
                span,
            )),
            Type::List(_) | Type::Map(_, _) | Type::Set(_)
                if name == "Count" || name == "IsEmpty" =>
            {
                Err(Diagnostic::new(
                    "type",
                    format!("'{}' is read-only and cannot be assigned", name),
                    span,
                ))
            }
            Type::Json
                if matches!(
                    name,
                    "Kind"
                        | "Count"
                        | "IsNull"
                        | "IsBool"
                        | "IsNumber"
                        | "IsString"
                        | "IsArray"
                        | "IsObject"
                ) =>
            {
                Err(Diagnostic::new(
                    "type",
                    format!("'{}' on 'JsonValue' is read-only and cannot be assigned", name),
                    span,
                ))
            }
            Type::Weak(_) if name == "Target" || name == "IsAlive" => Err(Diagnostic::new(
                "type",
                format!("'{}' on 'Weak<T>' is read-only and cannot be assigned", name),
                span,
            )),
            Type::Task(_) if matches!(name, "IsCompleted" | "IsFaulted" | "Result") => {
                Err(Diagnostic::new(
                    "type",
                    format!("'{}' on 'Task<T>' is read-only and cannot be assigned", name),
                    span,
                ))
            }
            Type::Channel(_) if matches!(name, "Count" | "Capacity" | "IsCompleted") => {
                Err(Diagnostic::new(
                    "type",
                    format!("'{}' on 'Channel<T>' is read-only and cannot be assigned", name),
                    span,
                ))
            }
            Type::Tuple(tt) => {
                let Some((fidx, elem_ty)) = self.resolve_tuple_member(&tt, name) else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "tuple '{}' has no element named '{}'",
                            self.fmt_ty(&Type::Tuple(tt)),
                            name
                        ),
                        span,
                    ));
                };
                let owner_target = self
                    .resolve_target(object, false)
                    .map_err(|e| {
                        if e.message.contains("const'/'readonly")
                            || e.message.contains("cannot modify readonly 'in'")
                            || e.message.contains("cannot mutate 'this'")
                            || e.message.contains("cannot capture 'ref', 'in', or 'out'")
                        {
                            e
                        } else {
                            Diagnostic::new(
                                "type",
                                "cannot mutate element of a temporary tuple value",
                                span,
                            )
                        }
                    })?
                    .0;
                Ok((
                    TypedTarget::StructField {
                        owner: Box::new(owner_target),
                        field_idx: fidx as u16,
                    },
                    elem_ty,
                    false,
                ))
            }
            Type::Class(cid) => {
                let cls = &self.env.classes[cid.0];
                let cls_kind = cls.kind;
                let cls_name = cls.name.clone();
                let Some(&fidx) = cls.field_map.get(name) else {
                    if cls.static_field_map.contains_key(name) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "static field '{}.{}' cannot be assigned on an instance; assign it on '{}'",
                                cls_name, name, cls_name
                            ),
                            span,
                        ));
                    }
                    return Err(Diagnostic::new(
                        "type",
                        format!("type '{}' has no field '{}'", cls_name, name),
                        span,
                    ));
                };
                let field = &cls.fields[fidx];
                if !self.can_access_class_member(field.owner_class, field.visibility) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("field '{}.{}' is not accessible", cls_name, name),
                        span,
                    ));
                }
                if cls_kind != ClassKind::Class {
                    if is_this && !self.cur().can_mutate_this_struct {
                        return Err(Diagnostic::new(
                            "type",
                            "cannot mutate 'this' field inside a struct/record method; structs are value types — return a new value or use 'with'",
                            span,
                        ));
                    }
                    if field.is_const
                        && !(self.cur().is_ctor
                            && is_direct_assign
                            && self.current_class_id() == Some(cid)
                            && is_this)
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot modify 'const'/'readonly' field '{}.{}'",
                                cls_name, name
                            ),
                            span,
                        ));
                    }
                    let fty = field.ty.clone();
                    let owner_target = self
                        .resolve_target(object, false)
                        .map_err(|e| {
                            if e.message.contains("const'/'readonly")
                                || e.message.contains("cannot modify readonly 'in'")
                                || e.message.contains("cannot mutate 'this'")
                                || e.message.contains("cannot capture 'ref', 'in', or 'out'")
                            {
                                e
                            } else {
                                Diagnostic::new(
                                    "type",
                                    "cannot mutate field of a temporary or immutable struct/record value",
                                    span,
                                )
                            }
                        })?
                        .0;
                    return Ok((
                        TypedTarget::StructField {
                            owner: Box::new(owner_target),
                            field_idx: fidx as u16,
                        },
                        fty,
                        false,
                    ));
                }

                if field.is_const
                    && !(self.cur().is_ctor
                        && is_direct_assign
                        && self.current_class_id() == Some(cid)
                        && field.owner_class == cid
                        && is_this)
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot modify 'const'/'readonly' field '{}.{}'",
                            cls_name, name
                        ),
                        span,
                    ));
                }
                let ty = field.ty.clone();
                let is_weak = field.is_weak;
                Ok((
                    TypedTarget::Field {
                        object: Box::new(checked_obj),
                        field_idx: fidx as u16,
                    },
                    ty,
                    is_weak,
                ))
            }
            other => Err(Diagnostic::new(
                "type",
                format!(
                    "type '{}' has no assignable member '{}'",
                    self.fmt_ty(&other),
                    name
                ),
                span,
            )),
        }
    }

    pub(super) fn resolve_member_write_target(
        &mut self,
        target: &Expr,
        is_direct_assign: bool,
        active_init_local: Option<&str>,
    ) -> Result<ResolvedWriteTarget, Diagnostic> {
        match &target.kind {
            ExprKind::Ident(name) => {
                match self.resolve_variable(name, false) {
                    ResolvedBinding::IllegalByRefCapture(n) => {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot capture 'ref', 'in', or 'out' parameter '{}' inside a lambda",
                                n
                            ),
                            target.span,
                        ));
                    }
                    ResolvedBinding::NotFound => {
                        if let Some(cid) = self.current_class_id() {
                            let cls = &self.env.classes[cid.0];
                            if !cls.field_map.contains_key(name)
                                && !cls.static_field_map.contains_key(name)
                            {
                                if let Some(prop) = cls.properties.get(name).cloned() {
                                    let cls_kind = cls.kind;
                                    if prop.is_static {
                                        return Ok(ResolvedWriteTarget::Property {
                                            prop,
                                            cls_id: cid,
                                            cls_kind,
                                            owner_expr: None,
                                            checked_recv: None,
                                            is_base: false,
                                            targeting_this: false,
                                            receiver_is_init_tmp: false,
                                        });
                                    }
                                    let (this_expr, _) = self.resolve_this_expr(target.span)?;
                                    return Ok(ResolvedWriteTarget::Property {
                                        prop,
                                        cls_id: cid,
                                        cls_kind,
                                        owner_expr: Some(Expr::new(ExprKind::This, target.span)),
                                        checked_recv: Some(this_expr),
                                        is_base: false,
                                        targeting_this: true,
                                        receiver_is_init_tmp: false,
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            ExprKind::Member { object, name } => {
                if matches!(object.kind, ExprKind::Base) {
                    let (this_expr, owner) = self.resolve_this_expr(target.span)?;
                    let MethodOwner::Class(cid) = owner else {
                        return Err(Diagnostic::new(
                            "type",
                            "'base' can only be used inside a class",
                            target.span,
                        ));
                    };
                    let Some(bcid) = self.env.classes[cid.0].base_class else {
                        return Err(Diagnostic::new(
                            "type",
                            "class has no base class",
                            target.span,
                        ));
                    };
                    let base_cls = &self.env.classes[bcid.0];
                    if !base_cls.field_map.contains_key(name) {
                        if let Some(prop) = base_cls.properties.get(name).cloned() {
                            if prop.is_static {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "static property '{}.{}' cannot be accessed with 'base'",
                                        base_cls.name, name
                                    ),
                                    target.span,
                                ));
                            }
                            if prop.modifier == MethodModifier::Abstract {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "cannot assign abstract base property '{}.{}'",
                                        base_cls.name, name
                                    ),
                                    target.span,
                                ));
                            }
                            let bkind = base_cls.kind;
                            return Ok(ResolvedWriteTarget::Property {
                                prop,
                                cls_id: bcid,
                                cls_kind: bkind,
                                owner_expr: Some(Expr::new(ExprKind::This, target.span)),
                                checked_recv: Some(this_expr),
                                is_base: true,
                                targeting_this: true,
                                receiver_is_init_tmp: false,
                            });
                        }
                    }
                } else if let Some(MethodOwner::Class(cid)) =
                    self.try_resolve_static_owner(object, target.span)?
                {
                    let cls = &self.env.classes[cid.0];
                    if let Some(prop) = cls.properties.get(name).cloned() {
                        if !prop.is_static {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "instance property '{}.{}' cannot be assigned on type '{}'",
                                    cls.name, name, cls.name
                                ),
                                target.span,
                            ));
                        }
                        let cls_kind = cls.kind;
                        return Ok(ResolvedWriteTarget::Property {
                            prop,
                            cls_id: cid,
                            cls_kind,
                            owner_expr: None,
                            checked_recv: None,
                            is_base: false,
                            targeting_this: false,
                            receiver_is_init_tmp: false,
                        });
                    }
                } else {
                    let receiver_is_init_tmp = matches!(
                        &object.kind,
                        ExprKind::Ident(n) if active_init_local == Some(n.as_str())
                    );
                    let is_this = matches!(object.kind, ExprKind::This);
                    let checked_obj = self.check_expr(object)?;
                    if let Type::Interface(iid) = checked_obj.ty {
                        let iface = &self.env.interfaces[iid.0];
                        let Some(ip) = iface.properties.get(name).cloned() else {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "interface '{}' has no property '{}'",
                                    iface.name, name
                                ),
                                target.span,
                            ));
                        };
                        return Ok(ResolvedWriteTarget::InterfaceProperty {
                            iface_id: iid,
                            iface_name: iface.name.clone(),
                            prop: ip,
                            checked_recv: checked_obj,
                        });
                    }
                    if let Type::Class(cid) = checked_obj.ty {
                        let cls = &self.env.classes[cid.0];
                        if !cls.field_map.contains_key(name) {
                            if let Some(prop) = cls.properties.get(name).cloned() {
                                if prop.is_static {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!(
                                            "static property '{}.{}' cannot be assigned on an instance; assign it on '{}'",
                                            cls.name, name, cls.name
                                        ),
                                        target.span,
                                    ));
                                }
                                let cls_kind = cls.kind;
                                return Ok(ResolvedWriteTarget::Property {
                                    prop,
                                    cls_id: cid,
                                    cls_kind,
                                    owner_expr: Some((**object).clone()),
                                    checked_recv: Some(checked_obj),
                                    is_base: false,
                                    targeting_this: is_this,
                                    receiver_is_init_tmp,
                                });
                            }
                        }
                    }
                    let (t, ty, wk) = self.resolve_member_field_target(
                        object,
                        checked_obj,
                        name,
                        is_this,
                        is_direct_assign,
                        target.span,
                    )?;
                    return Ok(ResolvedWriteTarget::FieldTarget(t, ty, wk));
                }
            }
            _ => {}
        }
        let (t, ty, wk) = self.resolve_target(target, is_direct_assign)?;
        Ok(ResolvedWriteTarget::FieldTarget(t, ty, wk))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_property_assign(
        &mut self,
        prop: PropertyInfo,
        cls_id: ClassId,
        cls_kind: ClassKind,
        owner_expr: Option<Expr>,
        checked_recv: Option<TypedExpr>,
        is_base: bool,
        targeting_this: bool,
        receiver_is_init_tmp: bool,
        op: AssignOp,
        value: AssignSource<'_>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let Some((sfid, svis)) = prop.setter else {
            // Readonly auto-property initialized inside its own declaring class/struct constructor
            if op == AssignOp::Assign
                && targeting_this
                && !prop.is_static
                && self.cur().is_ctor
                && self.current_class_id() == Some(prop.owner_class)
            {
                if let Some(ref bf_name) = prop.backing_field_name {
                    let bf_idx = self.env.classes[prop.owner_class.0].field_map[bf_name];
                    let checked_val = self.eval_assign_source(value, &prop.ty, span)?;
                    let typed_target = if kind_is_struct_or_record(cls_kind) {
                        TypedTarget::StructField {
                            owner: Box::new(TypedTarget::Local("this".to_string())),
                            field_idx: bf_idx as u16,
                        }
                    } else {
                        let (this_expr, _) = self.resolve_this_expr(span)?;
                        TypedTarget::Field {
                            object: Box::new(this_expr),
                            field_idx: bf_idx as u16,
                        }
                    };
                    return Ok(TypedExpr::new(
                        TypedExprKind::Assign {
                            target: typed_target,
                            op: AssignOp::Assign,
                            value: Box::new(checked_val),
                            compound_op: None,
                            is_weak_target: false,
                        },
                        prop.ty,
                        span,
                    ));
                }
            }
            return Err(Diagnostic::new(
                "type",
                format!("property '{}' is read-only and cannot be assigned", prop.name),
                span,
            ));
        };

        if !self.can_access_class_member(prop.owner_class, svis) {
            return Err(Diagnostic::new(
                "type",
                format!("setter of property '{}' is not accessible", prop.name),
                span,
            ));
        }

        if prop.setter_is_init {
            let ctor_ok = op == AssignOp::Assign
                && targeting_this
                && self.cur().is_ctor
                && self
                    .current_class_id()
                    .is_some_and(|c| self.env.is_subclass_of(c, prop.owner_class));
            let init_ok = op == AssignOp::Assign && receiver_is_init_tmp;
            if !ctor_ok && !init_ok {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "property '{}' is 'init'-only and can only be assigned in a constructor or object initializer",
                        prop.name
                    ),
                    span,
                ));
            }
        }

        let (get_fid_opt, compound_op, checked_val) = if op == AssignOp::Assign {
            (None, None, self.eval_assign_source(value, &prop.ty, span)?)
        } else {
            let Some((gfid, gvis)) = prop.getter else {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "compound assignment on '{}' requires both getter and setter",
                        prop.name
                    ),
                    span,
                ));
            };
            if !self.can_access_class_member(prop.owner_class, gvis) {
                return Err(Diagnostic::new(
                    "type",
                    format!("getter of property '{}' is not accessible", prop.name),
                    span,
                ));
            }
            let AssignSource::Raw(raw_val) = value else {
                unreachable!();
            };
            let (cop, cval) = self.resolve_compound_op(&prop.ty, op, raw_val, span)?;
            (Some(gfid), Some(cop), cval)
        };

        if !prop.is_static && kind_is_struct_or_record(cls_kind) {
            if targeting_this && !self.cur().can_mutate_this_struct {
                return Err(Diagnostic::new(
                    "type",
                    "cannot mutate 'this' property inside a struct/record method; structs are value types — return a new value or use 'with'",
                    span,
                ));
            }
            let owner_expr = owner_expr.expect("struct property owner expr");
            let owner_target = self
                .resolve_target(&owner_expr, false)
                .map_err(|e| {
                    if e.message.contains("const'/'readonly")
                        || e.message.contains("cannot mutate 'this'")
                    {
                        e
                    } else {
                        Diagnostic::new(
                            "type",
                            "cannot mutate temporary or immutable struct/record value via property",
                            span,
                        )
                    }
                })?
                .0;
            return Ok(TypedExpr::new(
                TypedExprKind::StructPropertySet {
                    owner: Box::new(owner_target),
                    set_func_id: sfid.0 as u16,
                    get_func_id: get_fid_opt.map(|f| f.0 as u16),
                    compound_op,
                    value: Box::new(checked_val),
                },
                prop.ty,
                span,
            ));
        }

        let dispatch = if prop.is_static {
            TypedPropertyDispatch::Static {
                get_func_id: get_fid_opt.map(|f| f.0 as u16),
                set_func_id: sfid.0 as u16,
            }
        } else if !is_base {
            let set_key =
                MethodSigKey::from_types(format!("set_{}", prop.name), vec![prop.ty.clone()]);
            if let Some(&sslot) = self.env.classes[cls_id.0].vtable_slots.get(&set_key) {
                let get_vtable_slot = if get_fid_opt.is_some() {
                    let get_key = MethodSigKey::from_types(format!("get_{}", prop.name), Vec::new());
                    self.env.classes[cls_id.0]
                        .vtable_slots
                        .get(&get_key)
                        .map(|&s| s as u16)
                } else {
                    None
                };
                TypedPropertyDispatch::Virtual {
                    get_vtable_slot,
                    set_vtable_slot: sslot as u16,
                    set_func_id: sfid.0 as u16,
                }
            } else {
                TypedPropertyDispatch::Direct {
                    get_func_id: get_fid_opt.map(|f| f.0 as u16),
                    set_func_id: sfid.0 as u16,
                }
            }
        } else {
            TypedPropertyDispatch::Direct {
                get_func_id: get_fid_opt.map(|f| f.0 as u16),
                set_func_id: sfid.0 as u16,
            }
        };

        Ok(TypedExpr::new(
            TypedExprKind::PropertySet {
                dispatch,
                receiver: checked_recv.map(Box::new),
                value: Box::new(checked_val),
                compound_op,
            },
            prop.ty,
            span,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_property_update(
        &mut self,
        prop: PropertyInfo,
        cls_id: ClassId,
        cls_kind: ClassKind,
        owner_expr: Option<Expr>,
        checked_recv: Option<TypedExpr>,
        is_base: bool,
        targeting_this: bool,
        op: UpdateOp,
        prefix: bool,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let sym = if op == UpdateOp::Inc { "++" } else { "--" };
        let Some((gfid, gvis)) = prop.getter else {
            return Err(Diagnostic::new(
                "type",
                format!("'{}' on '{}' requires both getter and setter", sym, prop.name),
                span,
            ));
        };
        let Some((sfid, svis)) = prop.setter else {
            return Err(Diagnostic::new(
                "type",
                format!("'{}' on '{}' requires both getter and setter", sym, prop.name),
                span,
            ));
        };
        if !self.can_access_class_member(prop.owner_class, gvis)
            || !self.can_access_class_member(prop.owner_class, svis)
        {
            return Err(Diagnostic::new(
                "type",
                format!("accessor of property '{}' is not accessible", prop.name),
                span,
            ));
        }
        if prop.setter_is_init {
            return Err(Diagnostic::new(
                "type",
                format!("cannot apply '{}' to 'init'-only property '{}'", sym, prop.name),
                span,
            ));
        }
        let Some(nk) = prop.ty.num_kind() else {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "'{}' requires numeric target, found '{}'",
                    sym,
                    self.fmt_ty(&prop.ty)
                ),
                span,
            ));
        };

        if !prop.is_static && kind_is_struct_or_record(cls_kind) {
            if targeting_this && !self.cur().can_mutate_this_struct {
                return Err(Diagnostic::new(
                    "type",
                    "cannot mutate 'this' property inside a struct/record method; structs are value types — return a new value or use 'with'",
                    span,
                ));
            }
            let owner_expr = owner_expr.expect("struct property owner expr");
            let owner_target = self
                .resolve_target(&owner_expr, false)
                .map_err(|e| {
                    if e.message.contains("const'/'readonly")
                        || e.message.contains("cannot mutate 'this'")
                    {
                        e
                    } else {
                        Diagnostic::new(
                            "type",
                            "cannot mutate temporary or immutable struct/record value via property",
                            span,
                        )
                    }
                })?
                .0;
            return Ok(TypedExpr::new(
                TypedExprKind::StructPropertyUpdate {
                    owner: Box::new(owner_target),
                    set_func_id: sfid.0 as u16,
                    get_func_id: gfid.0 as u16,
                    op,
                    prefix,
                    num_kind: nk,
                },
                prop.ty,
                span,
            ));
        }

        let dispatch = if prop.is_static {
            TypedPropertyDispatch::Static {
                get_func_id: Some(gfid.0 as u16),
                set_func_id: sfid.0 as u16,
            }
        } else if !is_base {
            let set_key =
                MethodSigKey::from_types(format!("set_{}", prop.name), vec![prop.ty.clone()]);
            if let Some(&sslot) = self.env.classes[cls_id.0].vtable_slots.get(&set_key) {
                let get_key = MethodSigKey::from_types(format!("get_{}", prop.name), Vec::new());
                let get_vtable_slot = self.env.classes[cls_id.0]
                    .vtable_slots
                    .get(&get_key)
                    .map(|&s| s as u16);
                TypedPropertyDispatch::Virtual {
                    get_vtable_slot,
                    set_vtable_slot: sslot as u16,
                    set_func_id: sfid.0 as u16,
                }
            } else {
                TypedPropertyDispatch::Direct {
                    get_func_id: Some(gfid.0 as u16),
                    set_func_id: sfid.0 as u16,
                }
            }
        } else {
            TypedPropertyDispatch::Direct {
                get_func_id: Some(gfid.0 as u16),
                set_func_id: sfid.0 as u16,
            }
        };

        Ok(TypedExpr::new(
            TypedExprKind::PropertyUpdate {
                dispatch,
                receiver: checked_recv.map(Box::new),
                op,
                prefix,
                num_kind: nk,
            },
            prop.ty,
            span,
        ))
    }

}
