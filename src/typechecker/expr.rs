use super::*;
use super::builtins::*;
use super::driver::*;
use super::fn_ctx::*;
use super::generics::*;
use super::resolve::*;

impl<'a> FnChecker<'a> {
    pub(super) fn check_bool_expr(&mut self, expr: &Expr) -> Result<TypedExpr, Diagnostic> {
        let checked = self.check_expr(expr)?;
        if checked.ty != Type::Bool && checked.ty != Type::Never {
            return Err(Diagnostic::new(
                "type",
                format!("expected 'bool', found '{}'", self.fmt_ty(&checked.ty)),
                expr.span,
            ));
        }
        Ok(checked)
    }

    pub(super) fn try_check_literal_for_num(
        &self,
        expr: &Expr,
        target: NumKind,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        let expected_ty = Type::from_num_kind(target);
        match &expr.kind {
            ExprKind::Int(v, IntSuffix::None) => {
                if target.fits_u64(*v) {
                    Ok(Some(TypedExpr::new(
                        TypedExprKind::Num(NumVal::from_i128(target, *v as i128)),
                        expected_ty,
                        expr.span,
                    )))
                } else {
                    Err(Diagnostic::new(
                        "type",
                        format!(
                            "constant value '{}' cannot be converted to '{}'",
                            v,
                            target.name()
                        ),
                        expr.span,
                    ))
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Neg,
                expr: inner,
            } => match &inner.kind {
                ExprKind::Int(v, IntSuffix::None) => {
                    let neg = -(*v as i128);
                    if target.fits_i128(neg) {
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::Num(NumVal::from_i128(target, neg)),
                            expected_ty,
                            expr.span,
                        )))
                    } else {
                        Err(Diagnostic::new(
                            "type",
                            format!(
                                "constant value '{}' cannot be converted to '{}'",
                                neg,
                                target.name()
                            ),
                            expr.span,
                        ))
                    }
                }
                ExprKind::Float(v, FloatSuffix::None) if target.is_float() => {
                    Ok(Some(TypedExpr::new(
                        TypedExprKind::Num(NumVal::from_f64(target, -*v)),
                        expected_ty,
                        expr.span,
                    )))
                }
                _ => Ok(None),
            },
            ExprKind::Unary {
                op: UnaryOp::Plus,
                expr: inner,
            } => self.try_check_literal_for_num(inner, target),
            ExprKind::Float(v, FloatSuffix::None) if target.is_float() => {
                Ok(Some(TypedExpr::new(
                    TypedExprKind::Num(NumVal::from_f64(target, *v)),
                    expected_ty,
                    expr.span,
                )))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn check_expr_expect(&mut self, expr: &Expr, expected: &Type) -> Result<TypedExpr, Diagnostic> {
        let literal_target = match expected {
            Type::Nullable(inner) => inner.num_kind(),
            other => other.num_kind(),
        };
        if let Some(target_nk) = literal_target {
            if let Some(lit) = self.try_check_literal_for_num(expr, target_nk)? {
                return Ok(lit);
            }
        }

        match (&expr.kind, expected) {
            (ExprKind::Default(None), _) => {
                return self.build_default_expr(expected, expr.span);
            }
            (ExprKind::TupleLit(elems), Type::Tuple(exp_tt)) => {
                return self.check_tuple_lit_expect(elems, exp_tt, expected.clone(), expr.span);
            }
            (ExprKind::TupleLit(elems), Type::Nullable(inner))
                if matches!(inner.as_ref(), Type::Tuple(_)) =>
            {
                if let Type::Tuple(exp_tt) = inner.as_ref() {
                    return self.check_tuple_lit_expect(elems, exp_tt, expected.clone(), expr.span);
                }
            }
            (ExprKind::Ident(_) | ExprKind::Member { .. }, Type::Func { .. }) => {
                if let Some(wrapped) =
                    self.try_wrap_overloaded_func_for_expected(expr, expected)?
                {
                    return Ok(wrapped);
                }
            }
            (ExprKind::Ident(_) | ExprKind::Member { .. }, Type::Nullable(inner)) => {
                if let Type::Func { .. } = inner.as_ref() {
                    if let Some(wrapped) =
                        self.try_wrap_overloaded_func_for_expected(expr, inner)?
                    {
                        return Ok(wrapped);
                    }
                }
            }
            (ExprKind::Lambda { params, body }, Type::Func { .. }) => {
                return self.check_lambda(params, body, Some(expected), None, expr.span);
            }
            (ExprKind::Lambda { params, body }, Type::Nullable(inner)) => {
                if let Type::Func { .. } = inner.as_ref() {
                    return self.check_lambda(params, body, Some(inner), None, expr.span);
                }
            }
            (ExprKind::ArrayLit(elements), Type::Array(elem_ty)) => {
                let mut checked_elems = Vec::with_capacity(elements.len());
                for el in elements {
                    checked_elems.push(self.check_expr_expect(el, elem_ty)?);
                }
                return Ok(TypedExpr::new(
                    TypedExprKind::ArrayLit {
                        elem_ty: (**elem_ty).clone(),
                        elements: checked_elems,
                    },
                    expected.clone(),
                    expr.span,
                ));
            }
            (ExprKind::ArrayLit(elements), Type::Nullable(inner)) => {
                if let Type::Array(elem_ty) = inner.as_ref() {
                    let mut checked_elems = Vec::with_capacity(elements.len());
                    for el in elements {
                        checked_elems.push(self.check_expr_expect(el, elem_ty)?);
                    }
                    return Ok(TypedExpr::new(
                        TypedExprKind::ArrayLit {
                            elem_ty: (**elem_ty).clone(),
                            elements: checked_elems,
                        },
                        expected.clone(),
                        expr.span,
                    ));
                }
            }
            (ExprKind::NewArrayInit { elem_ty, elements }, Type::Array(expected_elem)) => {
                let resolved_elem = self.resolve_value_type(elem_ty, expr.span)?;
                if &resolved_elem != expected_elem.as_ref() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "expected '{}', found '{}[]'",
                            self.fmt_ty(expected),
                            self.fmt_ty(&resolved_elem)
                        ),
                        expr.span,
                    ));
                }
                let mut checked_elems = Vec::with_capacity(elements.len());
                for el in elements {
                    checked_elems.push(self.check_expr_expect(el, &resolved_elem)?);
                }
                return Ok(TypedExpr::new(
                    TypedExprKind::ArrayLit {
                        elem_ty: resolved_elem,
                        elements: checked_elems,
                    },
                    expected.clone(),
                    expr.span,
                ));
            }
            (ExprKind::ArrayLit(elements), Type::SpanView { elem, .. }) => {
                return self.check_array_lit_for_span(elements, elem, expected.clone(), expr.span);
            }
            (ExprKind::NewArrayInit { elem_ty, elements }, Type::SpanView { elem, .. }) => {
                return self.check_new_array_init_for_span(
                    elem_ty,
                    elements,
                    elem,
                    expected.clone(),
                    expr.span,
                );
            }
            _ => {}
        }

        let checked = self.check_expr(expr)?;
        self.coerce_assignable(checked, expected, expr.span)
    }

    pub(super) fn check_tuple_lit_expect(
        &mut self,
        elems: &[(Option<String>, Expr)],
        exp_tt: &TupleType,
        result_ty: Type,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if elems.len() < 2 {
            return Err(Diagnostic::new(
                "type",
                "tuple literals must have at least 2 elements",
                span,
            ));
        }
        if elems.len() != exp_tt.elems.len() {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "type mismatch: expected tuple of length {}, found tuple literal of length {}",
                    exp_tt.elems.len(),
                    elems.len()
                ),
                span,
            ));
        }
        let mut seen_names = HashSet::new();
        let mut updates = Vec::with_capacity(elems.len());
        for (i, (lbl_opt, raw_e)) in elems.iter().enumerate() {
            if let Some(lbl) = lbl_opt {
                if !seen_names.insert(lbl.clone()) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("duplicate tuple element name '{}'", lbl),
                        raw_e.span,
                    ));
                }
                if let Some(rest) = lbl.strip_prefix("Item") {
                    if let Ok(n) = rest.parse::<usize>() {
                        if n >= 1 && n <= elems.len() && n != i + 1 {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "tuple element name '{}' is reserved for element {}",
                                    lbl, n
                                ),
                                raw_e.span,
                            ));
                        }
                    }
                }
            }
            let checked_e = self.check_expr_expect(raw_e, &exp_tt.elems[i].1)?;
            updates.push((i as u16, checked_e));
        }
        Ok(TypedExpr::new(
            TypedExprKind::WithStruct {
                base: Box::new(TypedExpr::new(
                    TypedExprKind::NewStruct {
                        class_id: exp_tt.class_id.0 as u16,
                        ctor_id: None,
                        args: Vec::new(),
                    },
                    Type::Class(exp_tt.class_id),
                    span,
                )),
                updates,
            },
            result_ty,
            span,
        ))
    }

    #[inline(never)]
    fn check_array_lit_for_span(
        &mut self,
        elements: &[Expr],
        elem: &Type,
        expected: Type,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let mut checked_elems = Vec::with_capacity(elements.len());
        for el in elements {
            checked_elems.push(self.check_expr_expect(el, elem)?);
        }
        let arr_expr = TypedExpr::new(
            TypedExprKind::ArrayLit {
                elem_ty: elem.clone(),
                elements: checked_elems,
            },
            Type::Array(Box::new(elem.clone())),
            span,
        );
        Ok(Self::wrap_array_as_span(arr_expr, expected, span))
    }

    #[inline(never)]
    fn check_new_array_init_for_span(
        &mut self,
        elem_ty: &TypeExpr,
        elements: &[Expr],
        elem: &Type,
        expected: Type,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let resolved_elem = self.resolve_value_type(elem_ty, span)?;
        if &resolved_elem != elem {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "expected '{}', found '{}[]'",
                    self.fmt_ty(&expected),
                    self.fmt_ty(&resolved_elem)
                ),
                span,
            ));
        }
        let mut checked_elems = Vec::with_capacity(elements.len());
        for el in elements {
            checked_elems.push(self.check_expr_expect(el, &resolved_elem)?);
        }
        let arr_expr = TypedExpr::new(
            TypedExprKind::ArrayLit {
                elem_ty: resolved_elem.clone(),
                elements: checked_elems,
            },
            Type::Array(Box::new(resolved_elem)),
            span,
        );
        Ok(Self::wrap_array_as_span(arr_expr, expected, span))
    }

    #[inline(never)]
    fn check_new_span_object(
        &mut self,
        elem: Box<Type>,
        readonly: bool,
        args: &[CallArg],
        initializer: &Option<Vec<InitializerEntry>>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if initializer.as_ref().is_some_and(|e| !e.is_empty()) {
            return Err(Diagnostic::new(
                "type",
                "object/collection initializers are not supported on Span/ReadOnlySpan",
                span,
            ));
        }
        let pos_args = self.extract_positional_args(args)?;
        let span_ty = Type::SpanView {
            elem: elem.clone(),
            readonly,
        };
        let arr_ty = Type::Array(elem);
        match pos_args.len() {
            0 => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::span::SYM_SPAN_EMPTY,
                    args: Vec::new(),
                },
                span_ty,
                span,
            )),
            1 => {
                let arr_expr = self.check_expr_expect(&pos_args[0], &arr_ty)?;
                Ok(Self::wrap_array_as_span(arr_expr, span_ty, span))
            }
            3 => {
                let arr_expr = self.check_expr_expect(&pos_args[0], &arr_ty)?;
                let start_expr = self.check_expr_expect(&pos_args[1], &Type::Int)?;
                let len_expr = self.check_expr_expect(&pos_args[2], &Type::Int)?;
                Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_SPAN_NEW,
                        args: vec![arr_expr, start_expr, len_expr],
                    },
                    span_ty,
                    span,
                ))
            }
            _ => Err(Diagnostic::new(
                "type",
                format!(
                    "{} constructor expects 0, 1 (array), or 3 (array, start, length) arguments",
                    if readonly { "ReadOnlySpan<T>" } else { "Span<T>" }
                ),
                span,
            )),
        }
    }

    #[inline(never)]
    fn check_stackalloc_expr(
        &mut self,
        elem_ty: &TypeExpr,
        size: &Expr,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let resolved_elem = self.resolve_value_type(elem_ty, span)?;
        if !resolved_elem.is_unmanaged(&self.env.classes, &self.env.enums) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "'stackalloc' requires an unmanaged element type, found '{}'",
                    self.fmt_ty(&resolved_elem)
                ),
                span,
            ));
        }
        let checked_size = self.check_expr_expect(size, &Type::Int)?;
        let span_ty = Type::SpanView {
            elem: Box::new(resolved_elem.clone()),
            readonly: false,
        };
        Ok(TypedExpr::new(
            TypedExprKind::StackAlloc {
                elem_ty: resolved_elem,
                size: Box::new(checked_size),
            },
            span_ty,
            span,
        ))
    }

    pub(super) fn wrap_array_as_span(arr_expr: TypedExpr, span_ty: Type, span: Span) -> TypedExpr {
        TypedExpr::new(
            TypedExprKind::CallStd {
                symbol: crate::stdlib::span::SYM_ARRAY_AS_SPAN,
                args: vec![
                    arr_expr,
                    TypedExpr::new(TypedExprKind::Num(NumVal::Int(0)), Type::Int, span),
                    TypedExpr::new(TypedExprKind::Num(NumVal::Int(-1)), Type::Int, span),
                ],
            },
            span_ty,
            span,
        )
    }

    pub(super) fn coerce_assignable(
        &self,
        expr: TypedExpr,
        expected: &Type,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if let (
            Type::SpanView {
                elem: from_e,
                readonly: false,
            },
            Type::SpanView {
                elem: to_e,
                readonly: true,
            },
        ) = (&expr.ty, expected)
        {
            if from_e == to_e {
                return Ok(TypedExpr::new(expr.kind, expected.clone(), span));
            }
        }
        if let (Type::Array(from_e), Type::SpanView { elem: to_e, .. }) = (&expr.ty, expected) {
            if from_e == to_e {
                return Ok(Self::wrap_array_as_span(expr, expected.clone(), span));
            }
        }
        if expr.ty == Type::Never || self.env.is_assignable_subtype(&expr.ty, expected) {
            return Ok(expr);
        }
        if let (Type::Tuple(from_tt), Type::Tuple(to_tt)) = (&expr.ty, expected) {
            if from_tt == to_tt {
                return Ok(TypedExpr::new(expr.kind, expected.clone(), span));
            }
            if from_tt.elems.len() == to_tt.elems.len() {
                let tmp_name = "$tup_conv".to_string();
                let from_ty = expr.ty.clone();
                let mut updates = Vec::with_capacity(to_tt.elems.len());
                let mut ok = true;
                for (i, ((_, from_et), (_, to_et))) in
                    from_tt.elems.iter().zip(to_tt.elems.iter()).enumerate()
                {
                    let fget = TypedExpr::new(
                        TypedExprKind::FieldGet {
                            object: Box::new(TypedExpr::new(
                                TypedExprKind::LocalGet {
                                    name: tmp_name.clone(),
                                    is_weak: false,
                                },
                                from_ty.clone(),
                                span,
                            )),
                            field_idx: i as u16,
                            is_weak: false,
                        },
                        from_et.clone(),
                        span,
                    );
                    if let Ok(c) = self.coerce_assignable(fget, to_et, span) {
                        updates.push((i as u16, c));
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let decl = TypedStmt::LocalDecl {
                        name: tmp_name,
                        ty: from_ty,
                        is_const: true,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(expr),
                    };
                    let new_tup = TypedExpr::new(
                        TypedExprKind::WithStruct {
                            base: Box::new(TypedExpr::new(
                                TypedExprKind::NewStruct {
                                    class_id: to_tt.class_id.0 as u16,
                                    ctor_id: None,
                                    args: Vec::new(),
                                },
                                Type::Class(to_tt.class_id),
                                span,
                            )),
                            updates,
                        },
                        expected.clone(),
                        span,
                    );
                    return Ok(TypedExpr::new(
                        TypedExprKind::BlockExpr {
                            stmts: vec![decl],
                            tail: Box::new(new_tup),
                        },
                        expected.clone(),
                        span,
                    ));
                }
            }
        }
        if let (Some(from_nk), Some(to_nk)) = (expr.ty.num_kind(), expected.num_kind()) {
            if from_nk.can_implicitly_widen_to(to_nk) {
                return Ok(TypedExpr::new(
                    TypedExprKind::CastNum {
                        expr: Box::new(expr),
                        from: from_nk,
                        to: to_nk,
                    },
                    expected.clone(),
                    span,
                ));
            }
        }
        if let Type::Nullable(inner) = expected {
            if expr.ty == Type::Null {
                return Ok(TypedExpr::new(
                    TypedExprKind::Null,
                    expected.clone(),
                    span,
                ));
            }
            if self.env.is_assignable_subtype(&expr.ty, inner.as_ref()) {
                return Ok(expr);
            }
            if let (Type::Tuple(_), Type::Tuple(_)) = (&expr.ty, inner.as_ref()) {
                if let Ok(converted) = self.coerce_assignable(expr.clone(), inner.as_ref(), span) {
                    return Ok(TypedExpr::new(converted.kind, expected.clone(), span));
                }
            }
            if let (Some(from_nk), Some(to_nk)) = (expr.ty.num_kind(), inner.num_kind()) {
                if from_nk.can_implicitly_widen_to(to_nk) {
                    return Ok(TypedExpr::new(
                        TypedExprKind::CastNum {
                            expr: Box::new(expr),
                            from: from_nk,
                            to: to_nk,
                        },
                        expected.clone(),
                        span,
                    ));
                }
            }
        }
        Err(Diagnostic::new(
            "type",
            format!(
                "type mismatch: expected '{}', found '{}'",
                self.fmt_ty(expected),
                self.fmt_ty(&expr.ty)
            ),
            span,
        ))
    }

    pub(super) fn resolve_runtime_type_test(
        &mut self,
        ty_expr: &TypeExpr,
        span: Span,
    ) -> Result<(Type, TypedTypeTest), Diagnostic> {
        if matches!(ty_expr, TypeExpr::Nullable(_)) {
            return Err(Diagnostic::new(
                "type",
                "cannot use nullable type in 'is'/'as' operator",
                span,
            ));
        }
        let target_ty = self.resolve_value_type(ty_expr, span)?;
        if let Some(nk) = target_ty.num_kind() {
            return Ok((target_ty, TypedTypeTest::Num(nk)));
        }
        let test = match &target_ty {
            Type::Class(cid) => TypedTypeTest::Class(cid.0 as u16),
            Type::Enum(eid) => TypedTypeTest::Enum(eid.0 as u16),
            Type::Interface(iid) => TypedTypeTest::Interface(iid.0 as u16),
            Type::Bool => TypedTypeTest::Bool,
            Type::String => TypedTypeTest::String,
            Type::Json => TypedTypeTest::Json,
            Type::Array(_)
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Func { .. }
            | Type::Weak(_)
            | Type::SpanView { .. } => {
                return Err(Diagnostic::new(
                    "type",
                    "runtime 'is'/'as' checks on Span, Weak, array, collection, or function types are not supported",
                    span,
                ));
            }
            _ => unreachable!(),
        };
        Ok((target_ty, test))
    }

    pub(super) fn try_wrap_overloaded_func_for_expected(
        &mut self,
        expr: &Expr,
        expected: &Type,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        let Type::Func {
            params: ep,
            return_ty: er,
        } = expected
        else {
            return Ok(None);
        };
        let scope = self.cur().scope.clone();
        let fids = match &expr.kind {
            ExprKind::Ident(name) => {
                if self.is_shadowed_by_value_binding(name) {
                    return Ok(None);
                }
                match resolve_func_target(self.env, std::slice::from_ref(name), &scope, expr.span)? {
                    Some(ResolvedFuncTarget::Concrete(v)) => v,
                    _ => return Ok(None),
                }
            }
            ExprKind::Member { .. } => {
                let Some((path, targs)) = extract_path_and_type_args(expr) else {
                    return Ok(None);
                };
                if !targs.is_empty() || self.is_shadowed(&path[0]) {
                    return Ok(None);
                }
                if path.len() >= 2
                    && self
                        .try_resolve_enum(&path[..path.len() - 1], &[], expr.span)?
                        .is_some()
                {
                    return Ok(None);
                }
                match resolve_func_target(self.env, &path, &scope, expr.span)? {
                    Some(ResolvedFuncTarget::Concrete(v)) => v,
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        if fids.len() <= 1 {
            return Ok(None);
        }
        let matching: Vec<FuncId> = fids
            .into_iter()
            .filter(|&fid| {
                let sig = &self.env.functions[fid.0];
                sig.return_ty == **er
                    && sig.params.len() == ep.len()
                    && sig.params.iter().zip(ep.iter()).all(|(p, t)| &p.ty == t)
            })
            .collect();
        if matching.len() == 1 {
            return Ok(Some(self.wrap_func_as_closure(matching[0], expr.span)?));
        }
        Err(Diagnostic::new(
            "type",
            format!(
                "no overload of function matches expected type '{}'",
                self.fmt_ty(expected)
            ),
            expr.span,
        ))
    }

    pub(super) fn wrap_func_as_closure(&mut self, fid: FuncId, span: Span) -> Result<TypedExpr, Diagnostic> {
        let sig = self.env.functions[fid.0].clone();
        if sig.extern_id.is_some() {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "cannot use extern function '{}' directly as a delegate value; wrap it in a lambda",
                    sig.name
                ),
                span,
            ));
        }
        if sig.params.iter().any(|p| p.pass_mode != ParamPassMode::Value) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "cannot convert function '{}' with 'ref', 'in', or 'out' parameters to a delegate value",
                    sig.name
                ),
                span,
            ));
        }
        let fn_ty = Type::Func {
            params: sig.params.iter().map(|p| p.ty.clone()).collect(),
            return_ty: Box::new(sig.return_ty.clone()),
        };

        let wrapper_fid = if let Some(&cached) = self.env.fn_value_wrappers.get(&fid) {
            cached
        } else {
            let wfid = FuncId(self.env.functions.len());
            let mut param_names = Vec::with_capacity(sig.params.len());
            let mut call_args = Vec::with_capacity(sig.params.len());
            for (i, pinfo) in sig.params.iter().enumerate() {
                let p = format!("_p{}_{}", i, pinfo.name);
                call_args.push(TypedExpr::new(
                    TypedExprKind::LocalGet {
                        name: p.clone(),
                        is_weak: false,
                    },
                    pinfo.ty.clone(),
                    span,
                ));
                param_names.push(p);
            }
            let call_expr = TypedExpr::new(
                TypedExprKind::CallFunc {
                    func_id: fid.0 as u16,
                    args: call_args,
                },
                sig.return_ty.clone(),
                span,
            );
            let body = if sig.return_ty == Type::Void {
                vec![TypedStmt::ExprStmt(call_expr)]
            } else {
                vec![TypedStmt::Return(Some(call_expr))]
            };

            self.env.functions.push(FuncSig {
                id: wfid,
                name: format!("$wrap::{}", sig.name),
                visibility: Visibility::Private,
                is_static: false,
                owner: None,
                params: sig.params.clone(),
                return_ty: sig.return_ty.clone(),
                extern_id: None,
                is_variadic: false,
            });
            self.typed_funcs_by_id.insert(
                wfid.0,
                TypedFunc {
                    id: wfid.0 as u16,
                    name: format!("$wrap::{}", sig.name),
                    param_names,
                    param_count: sig.params.len() as u8,
                    ref_param_indices: Vec::new(),
                    return_ty: sig.return_ty,
                    returns_this: false,
                    has_receiver: false,
                    is_closure: true,
                    captured_locals: Vec::new(),
                    body,
                },
            );
            self.env.fn_value_wrappers.insert(fid, wfid);
            wfid
        };

        Ok(TypedExpr::new(
            TypedExprKind::MakeClosure {
                func_id: wrapper_fid.0 as u16,
                captures: Vec::new(),
            },
            fn_ty,
            span,
        ))
    }

    pub(super) fn check_lambda(
        &mut self,
        params: &[LambdaParam],
        body: &LambdaBody,
        expected_fn: Option<&Type>,
        param_hints: Option<&[Option<Type>]>,
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let (exp_params, exp_ret): (Option<Vec<Type>>, Option<Type>) = match expected_fn {
            Some(Type::Func { params: ep, return_ty: er }) => {
                if params.len() != ep.len() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "lambda expects {} parameter(s), found {}",
                            ep.len(),
                            params.len()
                        ),
                        span,
                    ));
                }
                (Some(ep.clone()), Some((**er).clone()))
            }
            _ => (None, None),
        };

        let mut seen_params = HashSet::new();
        let mut resolved_params = Vec::with_capacity(params.len());
        for (i, lp) in params.iter().enumerate() {
            if !seen_params.insert(lp.name.clone()) {
                return Err(Diagnostic::new(
                    "type",
                    format!("duplicate lambda parameter '{}'", lp.name),
                    lp.span,
                ));
            }
            let pty = match (&lp.ty, &exp_params, param_hints) {
                (Some(te), Some(ep), _) => {
                    let t = self.resolve_value_type(te, lp.span)?;
                    if t != ep[i] {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "lambda parameter '{}' expected '{}', found '{}'",
                                lp.name,
                                self.fmt_ty(&ep[i]),
                                self.fmt_ty(&t)
                            ),
                            lp.span,
                        ));
                    }
                    t
                }
                (Some(te), None, Some(hints)) => {
                    let t = self.resolve_value_type(te, lp.span)?;
                    if let Some(ht) = &hints[i] {
                        if t != *ht {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "lambda parameter '{}' expected '{}', found '{}'",
                                    lp.name,
                                    self.fmt_ty(ht),
                                    self.fmt_ty(&t)
                                ),
                                lp.span,
                            ));
                        }
                    }
                    t
                }
                (Some(te), None, None) => self.resolve_value_type(te, lp.span)?,
                (None, Some(ep), _) => ep[i].clone(),
                (None, None, Some(hints)) => match hints.get(i).and_then(|h| h.clone()) {
                    Some(ht) => ht,
                    None => {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot infer type for lambda parameter '{}'; add an explicit type",
                                lp.name
                            ),
                            lp.span,
                        ));
                    }
                },
                (None, None, None) => {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot infer type for lambda parameter '{}'; add an explicit type",
                            lp.name
                        ),
                        lp.span,
                    ));
                }
            };
            resolved_params.push((lp.name.clone(), pty));
        }

        let parent_scope = self.cur().scope.clone();
        let parent_subst = self.cur().subst.clone();
        let parent_owner = self.cur().current_owner;
        self.frames.push(FnFrame::new(
            parent_scope,
            parent_subst,
            parent_owner,
            exp_ret.clone(),
            false,
            false,
        ));

        let check_res = (|| -> Result<(Vec<TypedStmt>, Type), Diagnostic> {
            for ((pname, pty), lp) in resolved_params.iter().zip(params.iter()) {
                self.declare_local(pname.clone(), pty.clone(), false, false, lp.span)?;
            }

            match body {
                LambdaBody::Expr(expr) => match exp_ret {
                    Some(Type::Void) => {
                        let ce = self.check_expr(expr)?;
                        let mut stmts = std::mem::take(&mut self.cur_mut().pending_out_decls);
                        stmts.push(TypedStmt::ExprStmt(ce));
                        Ok((stmts, Type::Void))
                    }
                    Some(ref ret_ty) => {
                        let ce = self.check_expr_expect(expr, ret_ty)?;
                        let mut stmts = std::mem::take(&mut self.cur_mut().pending_out_decls);
                        stmts.push(TypedStmt::Return(Some(ce)));
                        Ok((stmts, ret_ty.clone()))
                    }
                    None => {
                        let ce = self.check_expr(expr)?;
                        if ce.ty == Type::Null {
                            return Err(Diagnostic::new(
                                "type",
                                "cannot infer lambda return type from 'null'",
                                expr.span,
                            ));
                        }
                        let mut stmts = std::mem::take(&mut self.cur_mut().pending_out_decls);
                        if ce.ty == Type::Void {
                            stmts.push(TypedStmt::ExprStmt(ce));
                            Ok((stmts, Type::Void))
                        } else {
                            let rty = ce.ty.clone();
                            stmts.push(TypedStmt::Return(Some(ce)));
                            Ok((stmts, rty))
                        }
                    }
                },
                LambdaBody::Block(stmts) => {
                    let mut typed_body = self.check_stmt_sequence(stmts)?;
                    self.finalize_param_immutability(&mut typed_body);

                    let final_ret = match exp_ret {
                        Some(r) => {
                            if r != Type::Void && !stmts_diverge(&typed_body) {
                                return Err(Diagnostic::new(
                                    "type",
                                    "not all code paths return a value in lambda",
                                    span,
                                ));
                            }
                            r
                        }
                        None => {
                            let rets = self.cur().inferred_returns.clone();
                            if rets.is_empty() {
                                Type::Void
                            } else {
                                let has_void = rets.iter().any(|(t, _)| *t == Type::Void);
                                let has_non_void = rets.iter().any(|(t, _)| *t != Type::Void);
                                if has_void && has_non_void {
                                    return Err(Diagnostic::new(
                                        "type",
                                        "lambda mixes 'void' and value return statements",
                                        span,
                                    ));
                                }
                                if has_void {
                                    Type::Void
                                } else {
                                    let mut unified: Option<Type> = None;
                                    for (t, sp) in &rets {
                                        if *t == Type::Never {
                                            continue;
                                        }
                                        unified = Some(match unified {
                                            None => t.clone(),
                                            Some(u) => self.unify_branch_types(u, t.clone(), *sp)?,
                                        });
                                    }
                                    let ret_ty = unified.unwrap_or(Type::Void);
                                    if ret_ty != Type::Void && !stmts_diverge(&typed_body) {
                                        return Err(Diagnostic::new(
                                            "type",
                                            "not all code paths return a value in lambda",
                                            span,
                                        ));
                                    }
                                    // Coerce returns if needed (e.g. Int -> Float)
                                    coerce_block_returns(&mut typed_body, &ret_ty);
                                    ret_ty
                                }
                            }
                        }
                    };
                    Ok((typed_body, final_ret))
                }
            }
        })();

        let frame = self.frames.pop().unwrap();
        let (typed_body, ret_ty) = check_res?;

        let param_names: Vec<String> = resolved_params.iter().map(|(n, _)| n.clone()).collect();
        let param_types: Vec<Type> = resolved_params.iter().map(|(_, t)| t.clone()).collect();
        let captured_locals: Vec<String> = frame.captured_locals.into_iter().collect();
        let captures: Vec<TypedCapture> = frame.captures.into_iter().map(|(_, _, _, _, c)| c).collect();

        let lambda_param_infos: Vec<ParamInfo> = resolved_params
            .into_iter()
            .map(|(n, ty)| ParamInfo {
                name: n,
                ty,
                pass_mode: ParamPassMode::Value,
                has_default: false,
                is_params: false,
            })
            .collect();
        let fid = FuncId(self.env.functions.len());
        let cname = format!("$lambda#{}", fid.0);
        self.env.functions.push(FuncSig {
            id: fid,
            name: cname.clone(),
            visibility: Visibility::Private,
            is_static: false,
            owner: None,
            params: lambda_param_infos,
            return_ty: ret_ty.clone(),
            extern_id: None,
            is_variadic: false,
        });
        self.typed_funcs_by_id.insert(
            fid.0,
            TypedFunc {
                id: fid.0 as u16,
                name: cname,
                param_names,
                param_count: param_types.len() as u8,
                ref_param_indices: Vec::new(),
                return_ty: ret_ty.clone(),
                returns_this: false,
                has_receiver: false,
                is_closure: true,
                captured_locals,
                body: typed_body,
            },
        );

        Ok(TypedExpr::new(
            TypedExprKind::MakeClosure {
                func_id: fid.0 as u16,
                captures,
            },
            Type::Func {
                params: param_types,
                return_ty: Box::new(ret_ty),
            },
            span,
        ))
    }

    pub(super) fn resolve_tuple_member(&self, tt: &TupleType, name: &str) -> Option<(usize, Type)> {
        for (i, (lbl_opt, ty)) in tt.elems.iter().enumerate() {
            if lbl_opt.as_deref() == Some(name) {
                return Some((i, ty.clone()));
            }
        }
        if let Some(rest) = name.strip_prefix("Item") {
            if let Ok(n) = rest.parse::<usize>() {
                if n >= 1 && n <= tt.elems.len() {
                    return Some((n - 1, tt.elems[n - 1].1.clone()));
                }
            }
        }
        None
    }

    pub(super) fn check_expr(&mut self, expr: &Expr) -> Result<TypedExpr, Diagnostic> {
        match &expr.kind {
            ExprKind::Default(ty_opt) => {
                let Some(te) = ty_opt else {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot infer target type for 'default' literal; use 'default(T)'",
                        expr.span,
                    ));
                };
                let ty = self.resolve_value_type(te, expr.span)?;
                self.build_default_expr(&ty, expr.span)
            }
            ExprKind::Discard => Err(Diagnostic::new(
                "type",
                "'_' discard cannot be used as a value expression",
                expr.span,
            )),
            ExprKind::TupleLit(elems) => {
                if elems.len() < 2 {
                    return Err(Diagnostic::new(
                        "type",
                        "tuple literals must have at least 2 elements",
                        expr.span,
                    ));
                }
                let mut resolved_elems = Vec::with_capacity(elems.len());
                let mut updates = Vec::with_capacity(elems.len());
                let mut seen_names = HashSet::new();
                for (i, (lbl_opt, raw_e)) in elems.iter().enumerate() {
                    if let Some(lbl) = lbl_opt {
                        if !seen_names.insert(lbl.clone()) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("duplicate tuple element name '{}'", lbl),
                                raw_e.span,
                            ));
                        }
                        if let Some(rest) = lbl.strip_prefix("Item") {
                            if let Ok(n) = rest.parse::<usize>() {
                                if n >= 1 && n <= elems.len() && n != i + 1 {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!(
                                            "tuple element name '{}' is reserved for element {}",
                                            lbl, n
                                        ),
                                        raw_e.span,
                                    ));
                                }
                            }
                        }
                    }
                    let checked_e = self.check_expr(raw_e)?;
                    if matches!(checked_e.ty, Type::Void | Type::Null | Type::Never) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot use '{}' as tuple element without a target type",
                                self.fmt_ty(&checked_e.ty)
                            ),
                            raw_e.span,
                        ));
                    }
                    resolved_elems.push((lbl_opt.clone(), checked_e.ty.clone()));
                    updates.push((i as u16, checked_e));
                }
                let elem_types: Vec<Type> = resolved_elems.iter().map(|(_, t)| t.clone()).collect();
                let cid = self.env.intern_tuple_class(&elem_types);
                let tup_ty = Type::Tuple(Box::new(TupleType {
                    class_id: cid,
                    elems: resolved_elems,
                }));
                Ok(TypedExpr::new(
                    TypedExprKind::WithStruct {
                        base: Box::new(TypedExpr::new(
                            TypedExprKind::NewStruct {
                                class_id: cid.0 as u16,
                                ctor_id: None,
                                args: Vec::new(),
                            },
                            Type::Class(cid),
                            expr.span,
                        )),
                        updates,
                    },
                    tup_ty,
                    expr.span,
                ))
            }
            ExprKind::Int(v, suffix) => {
                let nv = match suffix {
                    IntSuffix::None => {
                        if *v <= i32::MAX as u64 {
                            NumVal::Int(*v as i32)
                        } else if *v <= i64::MAX as u64 {
                            NumVal::Long(*v as i64)
                        } else {
                            NumVal::ULong(*v)
                        }
                    }
                    IntSuffix::U => {
                        if *v <= u32::MAX as u64 {
                            NumVal::UInt(*v as u32)
                        } else {
                            NumVal::ULong(*v)
                        }
                    }
                    IntSuffix::L => {
                        if *v <= i64::MAX as u64 {
                            NumVal::Long(*v as i64)
                        } else {
                            NumVal::ULong(*v)
                        }
                    }
                    IntSuffix::UL => NumVal::ULong(*v),
                };
                let ty = Type::from_num_kind(nv.num_kind());
                Ok(TypedExpr::new(TypedExprKind::Num(nv), ty, expr.span))
            }
            ExprKind::Float(v, suffix) => {
                let nv = match suffix {
                    FloatSuffix::F => NumVal::Float(*v as f32),
                    FloatSuffix::None | FloatSuffix::D => NumVal::Double(*v),
                };
                let ty = Type::from_num_kind(nv.num_kind());
                Ok(TypedExpr::new(TypedExprKind::Num(nv), ty, expr.span))
            }
            ExprKind::SizeOf(ty_expr) => {
                let ty = self.resolve_value_type(ty_expr, expr.span)?;
                let (size, _) = validate_blittable_type(
                    &self.env.classes,
                    &self.env.enums,
                    &self.env.interfaces,
                    &ty,
                    expr.span,
                )?;
                Ok(TypedExpr::new(
                    TypedExprKind::Num(NumVal::Int(size as i32)),
                    Type::Int,
                    expr.span,
                ))
            }
            ExprKind::AlignOf(ty_expr) => {
                let ty = self.resolve_value_type(ty_expr, expr.span)?;
                let (_, align) = validate_blittable_type(
                    &self.env.classes,
                    &self.env.enums,
                    &self.env.interfaces,
                    &ty,
                    expr.span,
                )?;
                Ok(TypedExpr::new(
                    TypedExprKind::Num(NumVal::Int(align as i32)),
                    Type::Int,
                    expr.span,
                ))
            }
            ExprKind::OffsetOf { ty: ty_expr, field } => {
                let ty = self.resolve_value_type(ty_expr, expr.span)?;
                let Type::Class(cid) = ty else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'offsetof' requires a [Layout] struct or record, found '{}'",
                            self.fmt_ty(&ty)
                        ),
                        expr.span,
                    ));
                };
                let cls = &self.env.classes[cid.0];
                let Some(layout) = &cls.layout else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "struct/record '{}' must be marked with [Layout(C)] or [Layout(Packed)] for 'offsetof'",
                            cls.name
                        ),
                        expr.span,
                    ));
                };
                if layout.kind == StructLayoutKind::Auto {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "struct/record '{}' with [Layout(Auto)] does not expose fixed field offsets",
                            cls.name
                        ),
                        expr.span,
                    ));
                }
                let Some(&fidx) = cls.field_map.get(field) else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("type '{}' has no field '{}'", cls.name, field),
                        expr.span,
                    ));
                };
                let off = layout.field_offsets[fidx];
                Ok(TypedExpr::new(
                    TypedExprKind::Num(NumVal::Int(off as i32)),
                    Type::Int,
                    expr.span,
                ))
            }
            ExprKind::Bool(b) => Ok(TypedExpr::new(
                TypedExprKind::Bool(*b),
                Type::Bool,
                expr.span,
            )),
            ExprKind::String(s) => Ok(TypedExpr::new(
                TypedExprKind::String(s.clone()),
                Type::String,
                expr.span,
            )),
            ExprKind::InterpolatedString(parts) => {
                if parts.is_empty() {
                    return Ok(TypedExpr::new(
                        TypedExprKind::String(String::new()),
                        Type::String,
                        expr.span,
                    ));
                }
                let mut acc: Option<TypedExpr> = None;
                for part in parts {
                    let piece = match part {
                        InterpPart::Literal(s) => TypedExpr::new(
                            TypedExprKind::String(s.clone()),
                            Type::String,
                            expr.span,
                        ),
                        InterpPart::Expr(inner) => {
                            let checked = self.check_expr(inner)?;
                            if checked.ty == Type::Void {
                                return Err(Diagnostic::new(
                                    "type",
                                    "cannot interpolate a 'void' expression",
                                    inner.span,
                                ));
                            }
                            if checked.ty == Type::String {
                                checked
                            } else {
                                let sp = checked.span;
                                TypedExpr::new(
                                    TypedExprKind::ToString(Box::new(checked)),
                                    Type::String,
                                    sp,
                                )
                            }
                        }
                    };
                    acc = Some(match acc {
                        None => piece,
                        Some(prev) => TypedExpr::new(
                            TypedExprKind::Binary {
                                op: TypedBinOp::ConcatString,
                                left: Box::new(prev),
                                right: Box::new(piece),
                            },
                            Type::String,
                            expr.span,
                        ),
                    });
                }
                Ok(acc.unwrap())
            }
            ExprKind::Null => Ok(TypedExpr::new(TypedExprKind::Null, Type::Null, expr.span)),
            ExprKind::This => {
                let (this_expr, _) = self.resolve_this_expr(expr.span)?;
                Ok(this_expr)
            }
            ExprKind::Base => Err(Diagnostic::new(
                "type",
                "'base' can only be used for member/method access ('base.Member')",
                expr.span,
            )),
            ExprKind::Lambda { params, body } => {
                self.check_lambda(params, body, None, None, expr.span)
            }
            ExprKind::TypeApply { target, type_args } => {
                let Some((path, empty)) = extract_path_and_type_args(target) else {
                    return Err(Diagnostic::new(
                        "type",
                        "invalid target for generic type arguments",
                        expr.span,
                    ));
                };
                if !empty.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "duplicate type argument list",
                        expr.span,
                    ));
                }
                let scope = self.cur().scope.clone();
                match resolve_func_target(self.env, &path, &scope, expr.span)? {
                    Some(ResolvedFuncTarget::Generic(cname)) => {
                        let mut args = Vec::with_capacity(type_args.len());
                        for ta in type_args {
                            args.push(self.resolve_value_type(ta, expr.span)?);
                        }
                        let subst = self.cur().subst.clone();
                        let _ = subst;
                        let fid = instantiate_generic_func(
                            self.env,
                            &cname,
                            args,
                            self.worklist,
                            self.mono_stack,
                            expr.span,
                        )?;
                        self.wrap_func_as_closure(fid, expr.span)
                    }
                    _ => Err(Diagnostic::new(
                        "type",
                        format!("unknown generic function '{}'", path.join(".")),
                        expr.span,
                    )),
                }
            }
            ExprKind::Ident(name) => {
                match self.resolve_variable(name, false) {
                    ResolvedBinding::Local(ty, _, is_weak) => {
                        self.check_out_read(name, expr.span)?;
                        return Ok(TypedExpr::new(
                            TypedExprKind::LocalGet {
                                name: name.clone(),
                                is_weak,
                            },
                            ty,
                            expr.span,
                        ));
                    }
                    ResolvedBinding::Upvalue(idx, ty, _, is_weak) => {
                        return Ok(TypedExpr::new(
                            TypedExprKind::UpvalueGet { idx, is_weak },
                            ty,
                            expr.span,
                        ));
                    }
                    ResolvedBinding::IllegalByRefCapture(n) => {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot capture 'ref', 'in', or 'out' parameter '{}' inside a lambda",
                                n
                            ),
                            expr.span,
                        ));
                    }
                    ResolvedBinding::NotFound => {}
                }
                if let Some(cid) = self.current_class_id() {
                    if let Some(&fidx) = self.env.classes[cid.0].field_map.get(name) {
                        let field = &self.env.classes[cid.0].fields[fidx];
                        if !self.can_access_class_member(field.owner_class, field.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("field '{}' is private to base class", name),
                                expr.span,
                            ));
                        }
                        let fty = field.ty.clone();
                        let is_weak = field.is_weak;
                        let (this_expr, _) = self.resolve_this_expr(expr.span)?;
                        return Ok(TypedExpr::new(
                            TypedExprKind::FieldGet {
                                object: Box::new(this_expr),
                                field_idx: fidx as u16,
                                is_weak,
                            },
                            fty,
                            expr.span,
                        ));
                    }
                    if let Some(&sfidx) = self.env.classes[cid.0].static_field_map.get(name) {
                        let sf = self.env.classes[cid.0].static_fields[sfidx].clone();
                        if !self.can_access_class_member(sf.owner_class, sf.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("static field '{}' is not accessible", name),
                                expr.span,
                            ));
                        }
                        return Ok(TypedExpr::new(
                            TypedExprKind::GlobalGet {
                                slot: sf.global_id.0 as u16,
                                is_weak: sf.is_weak,
                            },
                            sf.ty,
                            expr.span,
                        ));
                    }
                    if let Some(prop) = self.env.classes[cid.0].properties.get(name).cloned() {
                        let Some((gfid, gvis)) = prop.getter else {
                            return Err(Diagnostic::new(
                                "type",
                                format!("property '{}' is write-only and has no getter", name),
                                expr.span,
                            ));
                        };
                        if !self.can_access_class_member(prop.owner_class, gvis) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("getter of property '{}' is not accessible", name),
                                expr.span,
                            ));
                        }
                        if prop.is_static {
                            return Ok(TypedExpr::new(
                                TypedExprKind::CallFunc {
                                    func_id: gfid.0 as u16,
                                    args: Vec::new(),
                                },
                                prop.ty,
                                expr.span,
                            ));
                        }
                        let (this_expr, _) = self.resolve_this_expr(expr.span)?;
                        let sig_key = MethodSigKey::from_types(format!("get_{}", name), Vec::new());
                        let vtable_slot = self.env.classes[cid.0]
                            .vtable_slots
                            .get(&sig_key)
                            .copied();
                        let kind = if let Some(slot) = vtable_slot {
                            TypedExprKind::CallVirtual {
                                receiver: Box::new(this_expr),
                                vtable_slot: slot as u16,
                                args: Vec::new(),
                            }
                        } else {
                            TypedExprKind::CallMethod {
                                receiver: Box::new(this_expr),
                                func_id: gfid.0 as u16,
                                args: Vec::new(),
                            }
                        };
                        return Ok(TypedExpr::new(kind, prop.ty, expr.span));
                    }
                }
                if let Some(gid) = resolve_global_target(self.env, name, &self.cur().scope) {
                    let g = &self.env.globals[gid.0];
                    let ty = self
                        .cur()
                        .narrowed
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| g.ty.clone());
                    let is_weak = g.is_weak;
                    return Ok(TypedExpr::new(
                        TypedExprKind::GlobalGet {
                            slot: gid.0 as u16,
                            is_weak,
                        },
                        ty,
                        expr.span,
                    ));
                }
                let scope = self.cur().scope.clone();
                if let Some(ResolvedFuncTarget::Concrete(fids)) =
                    resolve_func_target(self.env, std::slice::from_ref(name), &scope, expr.span)?
                {
                    if fids.len() == 1 {
                        return self.wrap_func_as_closure(fids[0], expr.span);
                    }
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "ambiguous reference to overloaded function '{}' (provide an explicit delegate type)",
                            name
                        ),
                        expr.span,
                    ));
                }
                Err(Diagnostic::new(
                    "type",
                    format!("undefined identifier '{}'", name),
                    expr.span,
                ))
            }
            ExprKind::Unary { op, expr: inner } => {
                if *op == UnaryOp::Neg {
                    if let ExprKind::Int(v, suf) = &inner.kind {
                        match suf {
                            IntSuffix::None if *v == (i32::MAX as u64) + 1 => {
                                return Ok(TypedExpr::new(
                                    TypedExprKind::Num(NumVal::Int(i32::MIN)),
                                    Type::Int,
                                    expr.span,
                                ));
                            }
                            IntSuffix::None | IntSuffix::L if *v == (i64::MAX as u64) + 1 => {
                                return Ok(TypedExpr::new(
                                    TypedExprKind::Num(NumVal::Long(i64::MIN)),
                                    Type::Long,
                                    expr.span,
                                ));
                            }
                            IntSuffix::U | IntSuffix::UL => {
                                return Err(Diagnostic::new(
                                    "type",
                                    "cannot apply unary '-' to unsigned integer literal",
                                    expr.span,
                                ));
                            }
                            _ => {}
                        }
                    }
                }

                let checked = self.check_expr(inner)?;
                if let Type::Class(cid) = checked.ty {
                    let overload_op = match op {
                        UnaryOp::Plus => OverloadOp::UnaryPos,
                        UnaryOp::Neg => OverloadOp::UnaryNeg,
                        UnaryOp::BitNot => OverloadOp::BitNot,
                        UnaryOp::Not => OverloadOp::Not,
                    };
                    if let Some(sig) = self.env.classes[cid.0]
                        .operators
                        .iter()
                        .find(|s| s.op == overload_op && s.params.len() == 1 && s.params[0] == Type::Class(cid))
                        .cloned()
                    {
                        return Ok(TypedExpr::new(
                            TypedExprKind::CallFunc {
                                func_id: sig.func_id.0 as u16,
                                args: vec![checked],
                            },
                            sig.return_ty,
                            expr.span,
                        ));
                    }
                }

                match op {
                    UnaryOp::Plus => {
                        if !checked.ty.is_numeric() {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "unary '+' requires numeric operand, found '{}'",
                                    self.fmt_ty(&checked.ty)
                                ),
                                expr.span,
                            ));
                        }
                        Ok(checked)
                    }
                    UnaryOp::Neg => match checked.ty.num_kind() {
                        Some(nk) if nk.is_signed_int() || nk.is_float() => {
                            let res_ty = checked.ty.clone();
                            Ok(TypedExpr::new(
                                TypedExprKind::Unary {
                                    op: TypedUnaryOp::NegNum(nk),
                                    expr: Box::new(checked),
                                },
                                res_ty,
                                expr.span,
                            ))
                        }
                        _ => Err(Diagnostic::new(
                            "type",
                            format!(
                                "unary '-' requires signed numeric type, found '{}'",
                                self.fmt_ty(&checked.ty)
                            ),
                            expr.span,
                        )),
                    },
                    UnaryOp::BitNot => {
                        if let Type::Enum(eid) = checked.ty {
                            if let Some(nk) = self.env.enums[eid.0].underlying {
                                let raw = TypedExpr::new(
                                    TypedExprKind::UnboxIntEnum(Box::new(checked)),
                                    Type::from_num_kind(nk),
                                    expr.span,
                                );
                                let inverted = TypedExpr::new(
                                    TypedExprKind::Unary {
                                        op: TypedUnaryOp::BitNot(nk),
                                        expr: Box::new(raw),
                                    },
                                    Type::from_num_kind(nk),
                                    expr.span,
                                );
                                return Ok(TypedExpr::new(
                                    TypedExprKind::MakeIntEnum {
                                        enum_id: eid.0 as u16,
                                        value: Box::new(inverted),
                                    },
                                    Type::Enum(eid),
                                    expr.span,
                                ));
                            }
                        }
                        match checked.ty.num_kind() {
                            Some(nk) if nk.is_int() => {
                                let res_ty = checked.ty.clone();
                                Ok(TypedExpr::new(
                                    TypedExprKind::Unary {
                                        op: TypedUnaryOp::BitNot(nk),
                                        expr: Box::new(checked),
                                    },
                                    res_ty,
                                    expr.span,
                                ))
                            }
                            _ => Err(Diagnostic::new(
                                "type",
                                format!(
                                    "bitwise '~' requires integer operand, found '{}'",
                                    self.fmt_ty(&checked.ty)
                                ),
                                expr.span,
                            )),
                        }
                    }
                    UnaryOp::Not => {
                        if checked.ty != Type::Bool {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "unary '!' requires 'bool', found '{}'",
                                    self.fmt_ty(&checked.ty)
                                ),
                                expr.span,
                            ));
                        }
                        Ok(TypedExpr::new(
                            TypedExprKind::Unary {
                                op: TypedUnaryOp::Not,
                                expr: Box::new(checked),
                            },
                            Type::Bool,
                            expr.span,
                        ))
                    }
                }
            }
            ExprKind::IsType {
                expr: inner,
                ty,
                binding,
            } => {
                let checked = self.check_expr(inner)?;
                if checked.ty == Type::Void || checked.ty == Type::Never {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot apply 'is' to 'void' expression",
                        expr.span,
                    ));
                }
                let (_, test) = self.resolve_runtime_type_test(ty, expr.span)?;
                Ok(TypedExpr::new(
                    TypedExprKind::IsType {
                        expr: Box::new(checked),
                        test,
                        binding: binding.clone(),
                    },
                    Type::Bool,
                    expr.span,
                ))
            }
            ExprKind::AsType { expr: inner, ty } => {
                let checked = self.check_expr(inner)?;
                if checked.ty == Type::Void || checked.ty == Type::Never {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot apply 'as' to 'void' expression",
                        expr.span,
                    ));
                }
                let (target_ty, test) = self.resolve_runtime_type_test(ty, expr.span)?;
                Ok(TypedExpr::new(
                    TypedExprKind::AsType {
                        expr: Box::new(checked),
                        test,
                    },
                    Type::nullable(target_ty),
                    expr.span,
                ))
            }
            ExprKind::Binary { op, left, right } => self.check_binary(*op, left, right, expr.span),
            ExprKind::Assign { target, op, value } => {
                self.check_assign(target, *op, value, expr.span)
            }
            ExprKind::Update { target, op, prefix } => {
                self.check_update(target, *op, *prefix, expr.span)
            }
            ExprKind::Cast { ty, expr: inner } => {
                let target_ty = self.resolve_value_type(ty, expr.span)?;
                let checked = self.check_expr(inner)?;
                if let (Some(to_nk), Some(from_nk)) = (target_ty.num_kind(), checked.ty.num_kind())
                {
                    if from_nk == to_nk {
                        return Ok(checked);
                    }
                    return Ok(TypedExpr::new(
                        TypedExprKind::CastNum {
                            expr: Box::new(checked),
                            from: from_nk,
                            to: to_nk,
                        },
                        target_ty,
                        expr.span,
                    ));
                }
                if let Type::Enum(from_eid) = checked.ty {
                    if let Some(from_nk) = self.env.enums[from_eid.0].underlying {
                        if let Some(to_nk) = target_ty.num_kind() {
                            let raw = TypedExpr::new(
                                TypedExprKind::UnboxIntEnum(Box::new(checked)),
                                Type::from_num_kind(from_nk),
                                expr.span,
                            );
                            if from_nk == to_nk {
                                return Ok(raw);
                            }
                            return Ok(TypedExpr::new(
                                TypedExprKind::CastNum {
                                    expr: Box::new(raw),
                                    from: from_nk,
                                    to: to_nk,
                                },
                                target_ty,
                                expr.span,
                            ));
                        }
                        if let Type::Enum(to_eid) = target_ty {
                            if let Some(to_nk) = self.env.enums[to_eid.0].underlying {
                                if from_eid == to_eid {
                                    return Ok(checked);
                                }
                                let raw = TypedExpr::new(
                                    TypedExprKind::UnboxIntEnum(Box::new(checked)),
                                    Type::from_num_kind(from_nk),
                                    expr.span,
                                );
                                let converted = if from_nk == to_nk {
                                    raw
                                } else {
                                    TypedExpr::new(
                                        TypedExprKind::CastNum {
                                            expr: Box::new(raw),
                                            from: from_nk,
                                            to: to_nk,
                                        },
                                        Type::from_num_kind(to_nk),
                                        expr.span,
                                    )
                                };
                                return Ok(TypedExpr::new(
                                    TypedExprKind::MakeIntEnum {
                                        enum_id: to_eid.0 as u16,
                                        value: Box::new(converted),
                                    },
                                    target_ty,
                                    expr.span,
                                ));
                            }
                        }
                    }
                }
                if let Type::Enum(to_eid) = target_ty {
                    if let Some(to_nk) = self.env.enums[to_eid.0].underlying {
                        if let Some(from_nk) = checked.ty.num_kind() {
                            let converted = if from_nk == to_nk {
                                checked
                            } else {
                                TypedExpr::new(
                                    TypedExprKind::CastNum {
                                        expr: Box::new(checked),
                                        from: from_nk,
                                        to: to_nk,
                                    },
                                    Type::from_num_kind(to_nk),
                                    expr.span,
                                )
                            };
                            return Ok(TypedExpr::new(
                                TypedExprKind::MakeIntEnum {
                                    enum_id: to_eid.0 as u16,
                                    value: Box::new(converted),
                                },
                                target_ty,
                                expr.span,
                            ));
                        }
                    }
                }
                match (&target_ty, &checked.ty) {
                    (a, b) if a == b => Ok(checked),
                    (Type::String, other) if *other != Type::Void => Ok(TypedExpr::new(
                        TypedExprKind::ToString(Box::new(checked)),
                        Type::String,
                        expr.span,
                    )),
                    (Type::SpanView { elem, .. }, Type::Array(ae)) if elem == ae => {
                        Ok(Self::wrap_array_as_span(checked, target_ty, expr.span))
                    }
                    _ if self.env.is_assignable_subtype(&checked.ty, &target_ty) => {
                        Ok(TypedExpr::new(checked.kind, target_ty, expr.span))
                    }
                    _ => Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot cast '{}' to '{}'",
                            self.fmt_ty(&checked.ty),
                            self.fmt_ty(&target_ty)
                        ),
                        expr.span,
                    )),
                }
            }
            ExprKind::Await(inner) => {
                let checked = self.check_expr(inner)?;
                match checked.ty.clone() {
                    Type::Task(ret_ty) => Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::concurrency::SYM_TASK_AWAIT,
                            args: vec![checked],
                        },
                        *ret_ty,
                        expr.span,
                    )),
                    other => Err(Diagnostic::new(
                        "type",
                        format!("'await' requires a 'Task<T>', found '{}'", self.fmt_ty(&other)),
                        expr.span,
                    )),
                }
            }
            ExprKind::Member { object, name } => self.check_member_expr(object, name, expr.span),
            ExprKind::NullConditionalMember { object, name } => self.check_null_cond_member_expr(object, name, expr.span),
            ExprKind::NullConditionalCall { object, method, args } => self.check_null_cond_call_expr(object, method, args, expr.span),
            ExprKind::NullCoalesce { left, right } => {
                let checked_left = self.check_expr(left)?;
                let Some(inner) = checked_left.ty.unwrap_nullable().cloned() else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'??' requires a nullable left operand, found '{}'",
                            self.fmt_ty(&checked_left.ty)
                        ),
                        left.span,
                    ));
                };
                let checked_right = self.check_expr_expect(right, &inner).or_else(|err| {
                    let cr = self.check_expr(right)?;
                    if cr.ty == Type::Never {
                        return Ok(cr);
                    }
                    if let Some(r_inner) = cr.ty.unwrap_nullable() {
                        if *r_inner == inner {
                            return Ok(cr);
                        }
                    }
                    Err(err)
                })?;
                let res_ty = if checked_right.ty == Type::Never {
                    inner
                } else if checked_right.ty.unwrap_nullable() == Some(&inner) {
                    checked_left.ty.clone()
                } else {
                    inner
                };
                Ok(TypedExpr::new(
                    TypedExprKind::NullCoalesce {
                        left: Box::new(checked_left),
                        right: Box::new(checked_right),
                    },
                    res_ty,
                    expr.span,
                ))
            }
            ExprKind::CatchExpr {
                expr: inner,
                catch_var,
                handler,
            } => self.check_catch_expr(inner, catch_var.as_deref(), handler, expr.span),
            ExprKind::WhenExpr { subject, arms } => {
                self.check_when_expr(subject.as_deref(), arms, expr.span)
            }
            ExprKind::WithExpr { base, updates } => {
                let checked_base = self.check_expr(base)?;
                let Type::Class(cid) = checked_base.ty else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'with' expression requires a struct or record value, found '{}'",
                            self.fmt_ty(&checked_base.ty)
                        ),
                        base.span,
                    ));
                };
                if self.env.classes[cid.0].kind == ClassKind::Class {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'with' cannot be used on heap class '{}'; only 'struct' and 'record' value types support 'with'",
                            self.env.classes[cid.0].name
                        ),
                        base.span,
                    ));
                }
                let mut seen_fields = HashSet::new();
                let mut typed_updates = Vec::with_capacity(updates.len());
                for (fname, val_expr, uspan) in updates {
                    if !seen_fields.insert(fname.clone()) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate field '{}' in 'with' expression", fname),
                            *uspan,
                        ));
                    }
                    let cls = &self.env.classes[cid.0];
                    let fidx = if let Some(&fi) = cls.field_map.get(fname) {
                        let field = &cls.fields[fi];
                        if !self.can_access_class_member(field.owner_class, field.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("field '{}.{}' is private", cls.name, fname),
                                *uspan,
                            ));
                        }
                        fi
                    } else if let Some(prop) = cls.properties.get(fname) {
                        if prop.is_static {
                            return Err(Diagnostic::new(
                                "type",
                                format!("cannot use static property '{}' in 'with'", fname),
                                *uspan,
                            ));
                        }
                        if let Some(ref bf_name) = prop.backing_field_name {
                            let fi = cls.field_map[bf_name];
                            let svis = prop.setter.map(|(_, v)| v).unwrap_or(prop.visibility);
                            if !self.can_access_class_member(prop.owner_class, svis) {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "setter of property '{}.{}' is not accessible",
                                        cls.name, fname
                                    ),
                                    *uspan,
                                ));
                            }
                            fi
                        } else {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "computed property '{}.{}' cannot be modified with 'with'",
                                    cls.name, fname
                                ),
                                *uspan,
                            ));
                        }
                    } else {
                        return Err(Diagnostic::new(
                            "type",
                            format!("type '{}' has no field '{}'", cls.name, fname),
                            *uspan,
                        ));
                    };
                    let fty = cls.fields[fidx].ty.clone();
                    let checked_val = self.check_expr_expect(val_expr, &fty)?;
                    typed_updates.push((fidx as u16, checked_val));
                }
                Ok(TypedExpr::new(
                    TypedExprKind::WithStruct {
                        base: Box::new(checked_base),
                        updates: typed_updates,
                    },
                    Type::Class(cid),
                    expr.span,
                ))
            }
            ExprKind::Index { object, index } => {
                let checked_obj = self.check_expr(object)?;
                match checked_obj.ty.clone() {
                    Type::Array(elem_ty) | Type::SpanView { elem: elem_ty, .. } => {
                        let checked_idx = self.check_expr_expect(index, &Type::Int)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::IndexGet {
                                object: Box::new(checked_obj),
                                index: Box::new(checked_idx),
                            },
                            *elem_ty,
                            expr.span,
                        ))
                    }
                    Type::List(elem_ty) => {
                        let checked_idx = self.check_expr_expect(index, &Type::Int)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_LIST_GET,
                                args: vec![checked_obj, checked_idx],
                            },
                            *elem_ty,
                            expr.span,
                        ))
                    }
                    Type::Map(k_ty, v_ty) => {
                        let checked_key = self.check_expr_expect(index, &k_ty)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_MAP_GET,
                                args: vec![checked_obj, checked_key],
                            },
                            *v_ty,
                            expr.span,
                        ))
                    }
                    Type::String => {
                        let checked_idx = self.check_expr_expect(index, &Type::Int)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::string::SYM_STR_CHAR_AT,
                                args: vec![checked_obj, checked_idx],
                            },
                            Type::String,
                            expr.span,
                        ))
                    }
                    Type::Json => {
                        let raw_idx = self.check_expr(index)?;
                        let (symbol, checked_idx) = if raw_idx.ty == Type::String {
                            (crate::stdlib::json::SYM_JSON_GET_KEY, raw_idx)
                        } else {
                            let int_idx =
                                self.coerce_assignable(raw_idx, &Type::Int, index.span)?;
                            (crate::stdlib::json::SYM_JSON_GET_IDX, int_idx)
                        };
                        Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol,
                                args: vec![checked_obj, checked_idx],
                            },
                            Type::Json,
                            expr.span,
                        ))
                    }
                    Type::Class(cid) => {
                        let cls_name = self.env.classes[cid.0].name.clone();
                        let Some(idx_info) = self.env.classes[cid.0].indexer.clone() else {
                            return Err(Diagnostic::new(
                                "type",
                                format!("type '{}' does not define an indexer", cls_name),
                                expr.span,
                            ));
                        };
                        let Some(get_fid) = idx_info.getter else {
                            return Err(Diagnostic::new(
                                "type",
                                format!("indexer on '{}' is write-only (missing 'get' accessor)", cls_name),
                                expr.span,
                            ));
                        };
                        let sig = &self.env.functions[get_fid.0];
                        let owner_cid = match sig.owner {
                            Some(MethodOwner::Class(ocid)) => ocid,
                            _ => cid,
                        };
                        if !self.can_access_class_member(owner_cid, sig.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("indexer on '{}' is not accessible", cls_name),
                                expr.span,
                            ));
                        }
                        let checked_idx = self.check_expr_expect(index, &idx_info.key_ty)?;
                        Ok(TypedExpr::new(
                            TypedExprKind::CallMethod {
                                receiver: Box::new(checked_obj),
                                func_id: get_fid.0 as u16,
                                args: vec![checked_idx],
                            },
                            idx_info.value_ty,
                            expr.span,
                        ))
                    }
                    Type::Nullable(_) => Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot index directly into nullable type '{}'; check '!= null' or use '??'",
                            self.fmt_ty(&checked_obj.ty)
                        ),
                        expr.span,
                    )),
                    other => Err(Diagnostic::new(
                        "type",
                        format!("cannot index into non-array type '{}'", self.fmt_ty(&other)),
                        expr.span,
                    )),
                }
            }
            ExprKind::Call { callee, args } => self.check_call(callee, args, expr.span),
            ExprKind::NewObject { class_ty, args, initializer } => self.check_new_object_expr(class_ty, args, initializer, expr.span),
            ExprKind::NewArray { elem_ty, size } => {
                let resolved_elem = self.resolve_value_type(elem_ty, expr.span)?;
                if resolved_elem.requires_explicit_init(&self.env.classes, &self.env.enums) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot allocate uninitialized array of '{}[]'; use '{}?[]' or an array literal",
                            self.fmt_ty(&resolved_elem),
                            self.fmt_ty(&resolved_elem)
                        ),
                        expr.span,
                    ));
                }
                let checked_size = self.check_expr_expect(size, &Type::Int)?;
                let arr_ty = Type::Array(Box::new(resolved_elem.clone()));
                let kind = if let Type::Enum(eid) = resolved_elem {
                    if self.env.enums[eid.0].underlying.is_some() {
                        TypedExprKind::NewIntEnumArray {
                            enum_id: eid.0 as u16,
                            size: Box::new(checked_size),
                        }
                    } else {
                        TypedExprKind::NewArray {
                            elem_ty: resolved_elem,
                            size: Box::new(checked_size),
                        }
                    }
                } else {
                    TypedExprKind::NewArray {
                        elem_ty: resolved_elem,
                        size: Box::new(checked_size),
                    }
                };
                Ok(TypedExpr::new(kind, arr_ty, expr.span))
            }
            ExprKind::StackAlloc { elem_ty, size } => {
                self.check_stackalloc_expr(elem_ty, size, expr.span)
            }
            ExprKind::NewArrayInit { elem_ty, elements } => {
                let resolved_elem = self.resolve_value_type(elem_ty, expr.span)?;
                let mut checked_elems = Vec::with_capacity(elements.len());
                for el in elements {
                    checked_elems.push(self.check_expr_expect(el, &resolved_elem)?);
                }
                let arr_ty = Type::Array(Box::new(resolved_elem.clone()));
                Ok(TypedExpr::new(
                    TypedExprKind::ArrayLit {
                        elem_ty: resolved_elem,
                        elements: checked_elems,
                    },
                    arr_ty,
                    expr.span,
                ))
            }
            ExprKind::ArrayLit(elements) => {
                if elements.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot infer element type of empty array literal (use `new T[0]` or `new T[] {}`)",
                        expr.span,
                    ));
                }
                let first = self.check_expr(&elements[0])?;
                if first.ty == Type::Void || first.ty == Type::Null || first.ty == Type::Never {
                    return Err(Diagnostic::new(
                        "type",
                        format!("invalid array element type '{}'", self.fmt_ty(&first.ty)),
                        elements[0].span,
                    ));
                }
                let mut elem_ty = first.ty.clone();
                let mut checked = vec![first];
                for (i, el) in elements.iter().enumerate().skip(1) {
                    let ce = self.check_expr(el)?;
                    elem_ty = self.unify_branch_types(elem_ty, ce.ty.clone(), elements[i].span)?;
                    checked.push(ce);
                }
                let mut final_elems = Vec::with_capacity(checked.len());
                for (i, ce) in checked.into_iter().enumerate() {
                    final_elems.push(self.coerce_assignable(ce, &elem_ty, elements[i].span)?);
                }
                let arr_ty = Type::Array(Box::new(elem_ty.clone()));
                Ok(TypedExpr::new(
                    TypedExprKind::ArrayLit {
                        elem_ty,
                        elements: final_elems,
                    },
                    arr_ty,
                    expr.span,
                ))
            }
        }
    }

    #[inline(never)]
    fn check_member_expr(&mut self, object: &Expr, name: &String, span: Span) -> Result<TypedExpr, Diagnostic> {
        if matches!(object.kind, ExprKind::Base) {
            let (this_expr, owner) = self.resolve_this_expr(span)?;
            let MethodOwner::Class(cid) = owner else {
                return Err(Diagnostic::new(
                    "type",
                    "'base' can only be used inside a class",
                    span,
                ));
            };
            let Some(bcid) = self.env.classes[cid.0].base_class else {
                return Err(Diagnostic::new(
                    "type",
                    format!("class '{}' has no base class", self.env.classes[cid.0].name),
                    span,
                ));
            };
            let base_cls = &self.env.classes[bcid.0];
            if let Some(&fidx) = base_cls.field_map.get(name) {
                let field = &base_cls.fields[fidx];
                if !self.can_access_class_member(field.owner_class, field.visibility) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("field '{}.{}' is not accessible", base_cls.name, name),
                        span,
                    ));
                }
                let ty = field.ty.clone();
                let is_weak = field.is_weak;
                return Ok(TypedExpr::new(
                    TypedExprKind::FieldGet {
                        object: Box::new(this_expr),
                        field_idx: fidx as u16,
                        is_weak,
                    },
                    ty,
                    span,
                ));
            }
            if let Some(prop) = base_cls.properties.get(name).cloned() {
                if prop.is_static {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "static property '{}.{}' cannot be accessed with 'base'",
                            base_cls.name, name
                        ),
                        span,
                    ));
                }
                if prop.modifier == MethodModifier::Abstract {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot access abstract base property '{}.{}'",
                            base_cls.name, name
                        ),
                        span,
                    ));
                }
                let Some((gfid, gvis)) = prop.getter else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "property '{}.{}' is write-only and has no getter",
                            base_cls.name, name
                        ),
                        span,
                    ));
                };
                if !self.can_access_class_member(prop.owner_class, gvis) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "getter of property '{}.{}' is not accessible",
                            base_cls.name, name
                        ),
                        span,
                    ));
                }
                return Ok(TypedExpr::new(
                    TypedExprKind::CallMethod {
                        receiver: Box::new(this_expr),
                        func_id: gfid.0 as u16,
                        args: Vec::new(),
                    },
                    prop.ty,
                    span,
                ));
            }
            return Err(Diagnostic::new(
                "type",
                format!("base class '{}' has no member '{}'", base_cls.name, name),
                span,
            ));
        }

        // Unit enum variant (concrete, namespaced, or generic), static fields/props, & namespaced func value
        if let Some((path, targs)) = extract_path_and_type_args(object) {
            if !self.is_shadowed(&path[0]) {
                if path.len() == 1 && (path[0] == "Span" || path[0] == "ReadOnlySpan") {
                    let readonly = path[0] == "ReadOnlySpan";
                    if targs.len() != 1 {
                        return Err(Diagnostic::new(
                            "type",
                            format!("'{}<T>' requires exactly 1 type argument", path[0]),
                            span,
                        ));
                    }
                    let elem = self.resolve_value_type(&targs[0], span)?;
                    let span_ty = Type::SpanView {
                        elem: Box::new(elem),
                        readonly,
                    };
                    if name == "Empty" {
                        return Ok(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::span::SYM_SPAN_EMPTY,
                                args: Vec::new(),
                            },
                            span_ty,
                            span,
                        ));
                    }
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "type '{}' has no static member '{}'",
                            self.fmt_ty(&span_ty),
                            name
                        ),
                        span,
                    ));
                }
                if let Some(eid) =
                    self.try_resolve_enum(&path, targs, span)?
                {
                    let en = &self.env.enums[eid.0];
                    let Some(&vidx) = en.variant_map.get(name) else {
                        return Err(Diagnostic::new(
                            "type",
                            format!("enum '{}' has no variant '{}'", en.name, name),
                            span,
                        ));
                    };
                    let var_info = &en.variants[vidx];
                    if !var_info.field_types.is_empty() {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "enum variant '{}.{}' requires {} argument(s)",
                                en.name,
                                name,
                                var_info.field_types.len()
                            ),
                            span,
                        ));
                    }
                    if let Some(nk) = en.underlying {
                        let val = en.variant_values[vidx];
                        return Ok(TypedExpr::new(
                            TypedExprKind::MakeIntEnum {
                                enum_id: eid.0 as u16,
                                value: Box::new(TypedExpr::new(
                                    TypedExprKind::Num(NumVal::from_i128(nk, val)),
                                    Type::from_num_kind(nk),
                                    span,
                                )),
                            },
                            Type::Enum(eid),
                            span,
                        ));
                    }
                    return Ok(TypedExpr::new(
                        TypedExprKind::MakeEnum {
                            enum_id: eid.0 as u16,
                            variant_idx: vidx as u16,
                            args: Vec::new(),
                        },
                        Type::Enum(eid),
                        span,
                    ));
                }
                if let Some(MethodOwner::Class(cid)) =
                    self.try_resolve_static_owner(object, span)?
                {
                    let cls_name = self.env.classes[cid.0].name.clone();
                    if let Some(&sfidx) = self.env.classes[cid.0].static_field_map.get(name)
                    {
                        let sf = self.env.classes[cid.0].static_fields[sfidx].clone();
                        if !self.can_access_class_member(sf.owner_class, sf.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "static field '{}.{}' is not accessible",
                                    cls_name, name
                                ),
                                span,
                            ));
                        }
                        return Ok(TypedExpr::new(
                            TypedExprKind::GlobalGet {
                                slot: sf.global_id.0 as u16,
                                is_weak: sf.is_weak,
                            },
                            sf.ty,
                            span,
                        ));
                    }
                    if let Some(prop) =
                        self.env.classes[cid.0].properties.get(name).cloned()
                    {
                        if prop.is_static {
                            let Some((gfid, gvis)) = prop.getter else {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "static property '{}.{}' is write-only and has no getter",
                                        cls_name, name
                                    ),
                                    span,
                                ));
                            };
                            if !self.can_access_class_member(prop.owner_class, gvis) {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "getter of static property '{}.{}' is not accessible",
                                        cls_name, name
                                    ),
                                    span,
                                ));
                            }
                            return Ok(TypedExpr::new(
                                TypedExprKind::CallFunc {
                                    func_id: gfid.0 as u16,
                                    args: Vec::new(),
                                },
                                prop.ty,
                                span,
                            ));
                        }
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "instance property '{}.{}' cannot be accessed on type '{}'",
                                cls_name, name, cls_name
                            ),
                            span,
                        ));
                    }
                    if self.env.classes[cid.0].field_map.contains_key(name) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "instance field '{}.{}' cannot be accessed on type '{}'",
                                cls_name, name, cls_name
                            ),
                            span,
                        ));
                    }
                    return Err(Diagnostic::new(
                        "type",
                        format!("type '{}' has no static member '{}'", cls_name, name),
                        span,
                    ));
                }
                if targs.is_empty() {
                    let mut full_path = path;
                    full_path.push(name.clone());
                    let scope = self.cur().scope.clone();
                    if let Some(ResolvedFuncTarget::Concrete(fids)) =
                        resolve_func_target(self.env, &full_path, &scope, span)?
                    {
                        if fids.len() == 1 {
                            return self.wrap_func_as_closure(fids[0], span);
                        }
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "ambiguous reference to overloaded function '{}' (provide an explicit delegate type)",
                                name
                            ),
                            span,
                        ));
                    }
                }
            }
        }

        let checked_obj = self.check_expr(object)?;
        if let Type::Nullable(_) = &checked_obj.ty {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "cannot access member '{}' directly on nullable type '{}'; use '?.{}', '??', or check '!= null'",
                    name,
                    self.fmt_ty(&checked_obj.ty),
                    name
                ),
                span,
            ));
        }
        match &checked_obj.ty {
            Type::Array(_) | Type::SpanView { .. } if name == "Length" => Ok(TypedExpr::new(
                TypedExprKind::ArrayLength(Box::new(checked_obj)),
                Type::Int,
                span,
            )),
            Type::SpanView { .. } if name == "IsEmpty" => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::span::SYM_SPAN_IS_EMPTY,
                    args: vec![checked_obj],
                },
                Type::Bool,
                span,
            )),
            Type::FfiCallback if name == "Pointer" => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::ffi::SYM_CALLBACK_POINTER,
                    args: vec![checked_obj],
                },
                Type::NInt,
                span,
            )),
            Type::FfiCallback if name == "IsDisposed" => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::ffi::SYM_CALLBACK_IS_DISPOSED,
                    args: vec![checked_obj],
                },
                Type::Bool,
                span,
            )),
            Type::String if name == "Length" => Ok(TypedExpr::new(
                TypedExprKind::StringLength(Box::new(checked_obj)),
                Type::Int,
                span,
            )),
            Type::String if name == "IsEmpty" => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::string::SYM_STR_IS_EMPTY,
                    args: vec![checked_obj],
                },
                Type::Bool,
                span,
            )),
            Type::List(_) if name == "Count" => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::collections::SYM_LIST_COUNT,
                    args: vec![checked_obj],
                },
                Type::Int,
                span,
            )),
            Type::List(_) if name == "IsEmpty" => Ok(TypedExpr::new(
                TypedExprKind::Binary {
                    op: TypedBinOp::Eq,
                    left: Box::new(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::collections::SYM_LIST_COUNT,
                            args: vec![checked_obj],
                        },
                        Type::Int,
                        span,
                    )),
                    right: Box::new(TypedExpr::new(
                        TypedExprKind::Num(NumVal::Int(0)),
                        Type::Int,
                        span,
                    )),
                },
                Type::Bool,
                span,
            )),
            Type::Map(_, _) if name == "Count" => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::collections::SYM_MAP_COUNT,
                    args: vec![checked_obj],
                },
                Type::Int,
                span,
            )),
            Type::Map(_, _) if name == "IsEmpty" => Ok(TypedExpr::new(
                TypedExprKind::Binary {
                    op: TypedBinOp::Eq,
                    left: Box::new(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::collections::SYM_MAP_COUNT,
                            args: vec![checked_obj],
                        },
                        Type::Int,
                        span,
                    )),
                    right: Box::new(TypedExpr::new(
                        TypedExprKind::Num(NumVal::Int(0)),
                        Type::Int,
                        span,
                    )),
                },
                Type::Bool,
                span,
            )),
            Type::Set(_) if name == "Count" => Ok(TypedExpr::new(
                TypedExprKind::CallStd {
                    symbol: crate::stdlib::collections::SYM_SET_COUNT,
                    args: vec![checked_obj],
                },
                Type::Int,
                span,
            )),
            Type::Set(_) if name == "IsEmpty" => Ok(TypedExpr::new(
                TypedExprKind::Binary {
                    op: TypedBinOp::Eq,
                    left: Box::new(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::collections::SYM_SET_COUNT,
                            args: vec![checked_obj],
                        },
                        Type::Int,
                        span,
                    )),
                    right: Box::new(TypedExpr::new(
                        TypedExprKind::Num(NumVal::Int(0)),
                        Type::Int,
                        span,
                    )),
                },
                Type::Bool,
                span,
            )),
            Type::Json => match name.as_str() {
                "Kind" => Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::json::SYM_JSON_KIND,
                        args: vec![checked_obj],
                    },
                    Type::String,
                    span,
                )),
                "Count" => Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::json::SYM_JSON_COUNT,
                        args: vec![checked_obj],
                    },
                    Type::Int,
                    span,
                )),
                "IsNull" | "IsBool" | "IsNumber" | "IsString" | "IsArray" | "IsObject" => {
                    let expected_kind = match name.as_str() {
                        "IsNull" => "null",
                        "IsBool" => "bool",
                        "IsNumber" => "number",
                        "IsString" => "string",
                        "IsArray" => "array",
                        "IsObject" => "object",
                        _ => unreachable!(),
                    };
                    Ok(TypedExpr::new(
                        TypedExprKind::Binary {
                            op: TypedBinOp::Eq,
                            left: Box::new(TypedExpr::new(
                                TypedExprKind::CallStd {
                                    symbol: crate::stdlib::json::SYM_JSON_KIND,
                                    args: vec![checked_obj],
                                },
                                Type::String,
                                span,
                            )),
                            right: Box::new(TypedExpr::new(
                                TypedExprKind::String(expected_kind.to_string()),
                                Type::String,
                                span,
                            )),
                        },
                        Type::Bool,
                        span,
                    ))
                }
                _ => Err(Diagnostic::new(
                    "type",
                    format!("type 'JsonValue' has no member '{}'", name),
                    span,
                )),
            },
            Type::Task(ret_ty) => match name.as_str() {
                "IsCompleted" => Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_TASK_IS_COMPLETED,
                        args: vec![checked_obj],
                    },
                    Type::Bool,
                    span,
                )),
                "IsFaulted" => Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_TASK_IS_FAULTED,
                        args: vec![checked_obj],
                    },
                    Type::Bool,
                    span,
                )),
                "Result" => {
                    if **ret_ty == Type::Void {
                        return Err(Diagnostic::new(
                            "type",
                            "cannot access '.Result' on 'Task<void>'; use 'await' or '.Wait()'",
                            span,
                        ));
                    }
                    let res_ty = (**ret_ty).clone();
                    Ok(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::concurrency::SYM_TASK_AWAIT,
                            args: vec![checked_obj],
                        },
                        res_ty,
                        span,
                    ))
                }
                _ => Err(Diagnostic::new(
                    "type",
                    format!(
                        "type '{}' has no member '{}'",
                        self.fmt_ty(&checked_obj.ty),
                        name
                    ),
                    span,
                )),
            },
            Type::Channel(_) => match name.as_str() {
                "Count" => Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_CHAN_COUNT,
                        args: vec![checked_obj],
                    },
                    Type::Int,
                    span,
                )),
                "Capacity" => Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_CHAN_CAPACITY,
                        args: vec![checked_obj],
                    },
                    Type::Int,
                    span,
                )),
                "IsCompleted" => Ok(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_CHAN_IS_COMPLETED,
                        args: vec![checked_obj],
                    },
                    Type::Bool,
                    span,
                )),
                _ => Err(Diagnostic::new(
                    "type",
                    format!(
                        "type '{}' has no member '{}'",
                        self.fmt_ty(&checked_obj.ty),
                        name
                    ),
                    span,
                )),
            },
            Type::Tuple(tt) => {
                let Some((idx, elem_ty)) = self.resolve_tuple_member(tt, name) else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "tuple '{}' has no element named '{}'",
                            self.fmt_ty(&checked_obj.ty),
                            name
                        ),
                        span,
                    ));
                };
                Ok(TypedExpr::new(
                    TypedExprKind::FieldGet {
                        object: Box::new(checked_obj),
                        field_idx: idx as u16,
                        is_weak: false,
                    },
                    elem_ty,
                    span,
                ))
            }
            Type::Class(cid) => {
                let cid = *cid;
                let cls = &self.env.classes[cid.0];
                if let Some(&fidx) = cls.field_map.get(name) {
                    let field = &cls.fields[fidx];
                    if !self.can_access_class_member(field.owner_class, field.visibility) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("field '{}.{}' is not accessible", cls.name, name),
                            span,
                        ));
                    }
                    let ty = field.ty.clone();
                    let is_weak = field.is_weak;
                    return Ok(TypedExpr::new(
                        TypedExprKind::FieldGet {
                            object: Box::new(checked_obj),
                            field_idx: fidx as u16,
                            is_weak,
                        },
                        ty,
                        span,
                    ));
                }
                if let Some(prop) = cls.properties.get(name).cloned() {
                    let cls_name = cls.name.clone();
                    if prop.is_static {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "static property '{}.{}' cannot be accessed on an instance; access it on '{}'",
                                cls_name, name, cls_name
                            ),
                            span,
                        ));
                    }
                    let Some((gfid, gvis)) = prop.getter else {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "property '{}.{}' is write-only and has no getter",
                                cls_name, name
                            ),
                            span,
                        ));
                    };
                    if !self.can_access_class_member(prop.owner_class, gvis) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "getter of property '{}.{}' is not accessible",
                                cls_name, name
                            ),
                            span,
                        ));
                    }
                    let sig_key =
                        MethodSigKey::from_types(format!("get_{}", name), Vec::new());
                    let vtable_slot = cls.vtable_slots.get(&sig_key).copied();
                    let kind = if let Some(slot) = vtable_slot {
                        TypedExprKind::CallVirtual {
                            receiver: Box::new(checked_obj),
                            vtable_slot: slot as u16,
                            args: Vec::new(),
                        }
                    } else {
                        TypedExprKind::CallMethod {
                            receiver: Box::new(checked_obj),
                            func_id: gfid.0 as u16,
                            args: Vec::new(),
                        }
                    };
                    return Ok(TypedExpr::new(kind, prop.ty, span));
                }
                if cls.static_field_map.contains_key(name) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "static field '{}.{}' cannot be accessed on an instance; access it on '{}'",
                            cls.name, name, cls.name
                        ),
                        span,
                    ));
                }
                Err(Diagnostic::new(
                    "type",
                    format!("type '{}' has no field '{}'", cls.name, name),
                    span,
                ))
            }
            Type::Interface(iid) => {
                let iid = *iid;
                let iface = &self.env.interfaces[iid.0];
                let Some(ip) = iface.properties.get(name).cloned() else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("interface '{}' has no property '{}'", iface.name, name),
                        span,
                    ));
                };
                let Some(gidx) = ip.getter_idx else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "property '{}.{}' has no getter",
                            iface.name, name
                        ),
                        span,
                    ));
                };
                Ok(TypedExpr::new(
                    TypedExprKind::CallInterface {
                        receiver: Box::new(checked_obj),
                        iface_id: iid.0 as u16,
                        method_idx: gidx as u16,
                        args: Vec::new(),
                    },
                    ip.ty,
                    span,
                ))
            }
            Type::Weak(inner) => match name.as_str() {
                "Target" => {
                    let target_ty = Type::nullable((**inner).clone());
                    Ok(TypedExpr::new(
                        TypedExprKind::WeakTarget(Box::new(checked_obj)),
                        target_ty,
                        span,
                    ))
                }
                "IsAlive" => Ok(TypedExpr::new(
                    TypedExprKind::WeakIsAlive(Box::new(checked_obj)),
                    Type::Bool,
                    span,
                )),
                _ => Err(Diagnostic::new(
                    "type",
                    format!(
                        "type '{}' has no member '{}'",
                        self.fmt_ty(&checked_obj.ty),
                        name
                    ),
                    span,
                )),
            },
            other => Err(Diagnostic::new(
                "type",
                format!("type '{}' has no member '{}'", self.fmt_ty(other), name),
                span,
            )),
        }
    }

    #[inline(never)]
    fn check_null_cond_member_expr(&mut self, object: &Expr, name: &String, span: Span) -> Result<TypedExpr, Diagnostic> {
        let checked_obj = self.check_expr(object)?;
        let inner_ty = match &checked_obj.ty {
            Type::Nullable(inner) => inner.as_ref().clone(),
            other
                if other.is_reference()
                    || *other == Type::String
                    || matches!(other, Type::Weak(_)) =>
            {
                other.clone()
            }
            other => {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "'?.' cannot be applied to non-nullable type '{}'",
                        self.fmt_ty(other)
                    ),
                    span,
                ));
            }
        };
        match inner_ty {
            Type::Array(_) if name == "Length" => Ok(TypedExpr::new(
                TypedExprKind::NullConditionalArrayLen(Box::new(checked_obj)),
                Type::nullable(Type::Int),
                span,
            )),
            Type::String if name == "Length" => Ok(TypedExpr::new(
                TypedExprKind::NullConditionalStringLen(Box::new(checked_obj)),
                Type::nullable(Type::Int),
                span,
            )),
            Type::String if name == "IsEmpty" => {
                let (bname, recv) = self.begin_null_conditional(Type::String, span);
                let built = TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::string::SYM_STR_IS_EMPTY,
                        args: vec![recv],
                    },
                    Type::Bool,
                    span,
                );
                Ok(Self::finish_null_conditional(checked_obj, bname, built, span))
            }
            Type::List(_)
            | Type::Map(_, _)
            | Type::Set(_)
            | Type::Json
            | Type::Task(_)
            | Type::Channel(_)
            | Type::FfiCallback => {
                let (bname, recv) = self.begin_null_conditional(inner_ty.clone(), span);
                let built = match (&inner_ty, name.as_str()) {
                    (Type::List(_), "Count") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::collections::SYM_LIST_COUNT,
                            args: vec![recv],
                        },
                        Type::Int,
                        span,
                    ),
                    (Type::Map(_, _), "Count") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::collections::SYM_MAP_COUNT,
                            args: vec![recv],
                        },
                        Type::Int,
                        span,
                    ),
                    (Type::Set(_), "Count") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::collections::SYM_SET_COUNT,
                            args: vec![recv],
                        },
                        Type::Int,
                        span,
                    ),
                    (Type::List(_), "IsEmpty") => TypedExpr::new(
                        TypedExprKind::Binary {
                            op: TypedBinOp::Eq,
                            left: Box::new(TypedExpr::new(
                                TypedExprKind::CallStd {
                                    symbol: crate::stdlib::collections::SYM_LIST_COUNT,
                                    args: vec![recv],
                                },
                                Type::Int,
                                span,
                            )),
                            right: Box::new(TypedExpr::new(
                                TypedExprKind::Num(NumVal::Int(0)),
                                Type::Int,
                                span,
                            )),
                        },
                        Type::Bool,
                        span,
                    ),
                    (Type::Map(_, _), "IsEmpty") => TypedExpr::new(
                        TypedExprKind::Binary {
                            op: TypedBinOp::Eq,
                            left: Box::new(TypedExpr::new(
                                TypedExprKind::CallStd {
                                    symbol: crate::stdlib::collections::SYM_MAP_COUNT,
                                    args: vec![recv],
                                },
                                Type::Int,
                                span,
                            )),
                            right: Box::new(TypedExpr::new(
                                TypedExprKind::Num(NumVal::Int(0)),
                                Type::Int,
                                span,
                            )),
                        },
                        Type::Bool,
                        span,
                    ),
                    (Type::Set(_), "IsEmpty") => TypedExpr::new(
                        TypedExprKind::Binary {
                            op: TypedBinOp::Eq,
                            left: Box::new(TypedExpr::new(
                                TypedExprKind::CallStd {
                                    symbol: crate::stdlib::collections::SYM_SET_COUNT,
                                    args: vec![recv],
                                },
                                Type::Int,
                                span,
                            )),
                            right: Box::new(TypedExpr::new(
                                TypedExprKind::Num(NumVal::Int(0)),
                                Type::Int,
                                span,
                            )),
                        },
                        Type::Bool,
                        span,
                    ),
                    (Type::Json, "Kind") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::json::SYM_JSON_KIND,
                            args: vec![recv],
                        },
                        Type::String,
                        span,
                    ),
                    (Type::Json, "Count") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::json::SYM_JSON_COUNT,
                            args: vec![recv],
                        },
                        Type::Int,
                        span,
                    ),
                    (
                        Type::Json,
                        "IsNull" | "IsBool" | "IsNumber" | "IsString" | "IsArray"
                        | "IsObject",
                    ) => {
                        let expected_kind = match name.as_str() {
                            "IsNull" => "null",
                            "IsBool" => "bool",
                            "IsNumber" => "number",
                            "IsString" => "string",
                            "IsArray" => "array",
                            "IsObject" => "object",
                            _ => unreachable!(),
                        };
                        TypedExpr::new(
                            TypedExprKind::Binary {
                                op: TypedBinOp::Eq,
                                left: Box::new(TypedExpr::new(
                                    TypedExprKind::CallStd {
                                        symbol: crate::stdlib::json::SYM_JSON_KIND,
                                        args: vec![recv],
                                    },
                                    Type::String,
                                    span,
                                )),
                                right: Box::new(TypedExpr::new(
                                    TypedExprKind::String(expected_kind.to_string()),
                                    Type::String,
                                    span,
                                )),
                            },
                            Type::Bool,
                            span,
                        )
                    }
                    (Type::Task(_), "IsCompleted") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::concurrency::SYM_TASK_IS_COMPLETED,
                            args: vec![recv],
                        },
                        Type::Bool,
                        span,
                    ),
                    (Type::Task(_), "IsFaulted") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::concurrency::SYM_TASK_IS_FAULTED,
                            args: vec![recv],
                        },
                        Type::Bool,
                        span,
                    ),
                    (Type::Task(ret_ty), "Result") => {
                        if **ret_ty == Type::Void {
                            return Err(Diagnostic::new(
                                "type",
                                "cannot access '.Result' on 'Task<void>'; use 'await' or '.Wait()'",
                                span,
                            ));
                        }
                        let res_ty = (**ret_ty).clone();
                        TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_TASK_AWAIT,
                                args: vec![recv],
                            },
                            res_ty,
                            span,
                        )
                    }
                    (Type::Channel(_), "Count") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::concurrency::SYM_CHAN_COUNT,
                            args: vec![recv],
                        },
                        Type::Int,
                        span,
                    ),
                    (Type::Channel(_), "Capacity") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::concurrency::SYM_CHAN_CAPACITY,
                            args: vec![recv],
                        },
                        Type::Int,
                        span,
                    ),
                    (Type::Channel(_), "IsCompleted") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::concurrency::SYM_CHAN_IS_COMPLETED,
                            args: vec![recv],
                        },
                        Type::Bool,
                        span,
                    ),
                    (Type::FfiCallback, "Pointer") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::ffi::SYM_CALLBACK_POINTER,
                            args: vec![recv],
                        },
                        Type::NInt,
                        span,
                    ),
                    (Type::FfiCallback, "IsDisposed") => TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::ffi::SYM_CALLBACK_IS_DISPOSED,
                            args: vec![recv],
                        },
                        Type::Bool,
                        span,
                    ),
                    (other_ty, _) => {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type '{}' has no member '{}'",
                                self.fmt_ty(other_ty),
                                name
                            ),
                            span,
                        ));
                    }
                };
                Ok(Self::finish_null_conditional(checked_obj, bname, built, span))
            }
            Type::Weak(inner) => match name.as_str() {
                "Target" => {
                    let res_ty = Type::nullable((*inner).clone());
                    Ok(TypedExpr::new(
                        TypedExprKind::NullConditionalWeakTarget(Box::new(checked_obj)),
                        res_ty,
                        span,
                    ))
                }
                "IsAlive" => Ok(TypedExpr::new(
                    TypedExprKind::NullConditionalWeakIsAlive(Box::new(checked_obj)),
                    Type::nullable(Type::Bool),
                    span,
                )),
                _ => Err(Diagnostic::new(
                    "type",
                    format!(
                        "type '{}' has no member '{}'",
                        self.fmt_ty(&Type::Weak(inner)),
                        name
                    ),
                    span,
                )),
            },
            Type::Tuple(tt) => {
                let Some((idx, elem_ty)) = self.resolve_tuple_member(&tt, name) else {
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
                Ok(TypedExpr::new(
                    TypedExprKind::NullConditionalField {
                        object: Box::new(checked_obj),
                        field_idx: idx as u16,
                        is_weak: false,
                    },
                    Type::nullable(elem_ty),
                    span,
                ))
            }
            Type::Class(cid) => {
                let cls = &self.env.classes[cid.0];
                if let Some(&fidx) = cls.field_map.get(name) {
                    let field = &cls.fields[fidx];
                    if !self.can_access_class_member(field.owner_class, field.visibility) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("field '{}.{}' is not accessible", cls.name, name),
                            span,
                        ));
                    }
                    let res_ty = Type::nullable(field.ty.clone());
                    let is_weak = field.is_weak;
                    return Ok(TypedExpr::new(
                        TypedExprKind::NullConditionalField {
                            object: Box::new(checked_obj),
                            field_idx: fidx as u16,
                            is_weak,
                        },
                        res_ty,
                        span,
                    ));
                }
                if let Some(prop) = cls.properties.get(name).cloned() {
                    let cls_name = cls.name.clone();
                    if prop.is_static {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "static property '{}.{}' cannot be accessed on an instance",
                                cls_name, name
                            ),
                            span,
                        ));
                    }
                    let Some((gfid, gvis)) = prop.getter else {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "property '{}.{}' is write-only and has no getter",
                                cls_name, name
                            ),
                            span,
                        ));
                    };
                    if !self.can_access_class_member(prop.owner_class, gvis) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "getter of property '{}.{}' is not accessible",
                                cls_name, name
                            ),
                            span,
                        ));
                    }
                    let sig_key =
                        MethodSigKey::from_types(format!("get_{}", name), Vec::new());
                    let vtable_slot = cls.vtable_slots.get(&sig_key).copied();
                    let res_ty = Type::nullable(prop.ty);
                    let kind = if let Some(slot) = vtable_slot {
                        TypedExprKind::NullConditionalVirtual {
                            receiver: Box::new(checked_obj),
                            vtable_slot: slot as u16,
                            args: Vec::new(),
                        }
                    } else {
                        TypedExprKind::NullConditionalMethod {
                            receiver: Box::new(checked_obj),
                            func_id: gfid.0 as u16,
                            args: Vec::new(),
                        }
                    };
                    return Ok(TypedExpr::new(kind, res_ty, span));
                }
                Err(Diagnostic::new(
                    "type",
                    format!("type '{}' has no field '{}'", cls.name, name),
                    span,
                ))
            }
            Type::Interface(iid) => {
                let iface = &self.env.interfaces[iid.0];
                let Some(ip) = iface.properties.get(name).cloned() else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("interface '{}' has no property '{}'", iface.name, name),
                        span,
                    ));
                };
                let Some(gidx) = ip.getter_idx else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("property '{}.{}' has no getter", iface.name, name),
                        span,
                    ));
                };
                let res_ty = Type::nullable(ip.ty);
                Ok(TypedExpr::new(
                    TypedExprKind::NullConditionalInterface {
                        receiver: Box::new(checked_obj),
                        iface_id: iid.0 as u16,
                        method_idx: gidx as u16,
                        args: Vec::new(),
                    },
                    res_ty,
                    span,
                ))
            }
            other => Err(Diagnostic::new(
                "type",
                format!("type '{}' has no member '{}'", self.fmt_ty(&other), name),
                span,
            )),
        }
    }

    #[inline(never)]
    fn check_null_cond_call_expr(&mut self, object: &Expr, method: &String, args: &[CallArg], span: Span) -> Result<TypedExpr, Diagnostic> {
        let checked_obj = self.check_expr(object)?;
        let inner_ty = match &checked_obj.ty {
            Type::Nullable(inner) => inner.as_ref().clone(),
            other
                if other.is_reference()
                    || *other == Type::String
                    || matches!(other, Type::Enum(_)) =>
            {
                other.clone()
            }
            other => {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "'?.' cannot be applied to type '{}'",
                        self.fmt_ty(other)
                    ),
                    span,
                ));
            }
        };
        match inner_ty {
            Type::Class(cid) => {
                let cls_name = self.env.classes[cid.0].name.clone();
                let cands = self.env.classes[cid.0]
                    .methods
                    .get(method)
                    .cloned()
                    .ok_or_else(|| {
                        Diagnostic::new(
                            "type",
                            format!("type '{}' has no method '{}'", cls_name, method),
                            span,
                        )
                    })?;
                let (fid, checked_args, vtable_slot, writebacks) = self
                    .resolve_class_method_overload(cid, method, &cands, args, span)?;
                let ret_ty = self.env.functions[fid.0].return_ty.clone();
                if !writebacks.is_empty() {
                    let (bname, recv) =
                        self.begin_null_conditional(Type::Class(cid), span);
                    let kind = if let Some(slot) = vtable_slot {
                        TypedExprKind::CallVirtual {
                            receiver: Box::new(recv),
                            vtable_slot: slot as u16,
                            args: checked_args,
                        }
                    } else {
                        TypedExprKind::CallMethod {
                            receiver: Box::new(recv),
                            func_id: fid.0 as u16,
                            args: checked_args,
                        }
                    };
                    let inner_call = TypedExpr::new(kind, ret_ty, span);
                    let wrapped = self.wrap_call_with_writebacks(inner_call, writebacks);
                    return Ok(Self::finish_null_conditional(
                        checked_obj,
                        bname,
                        wrapped,
                        span,
                    ));
                }
                let res_ty = if ret_ty == Type::Void {
                    Type::Void
                } else {
                    Type::nullable(ret_ty)
                };
                let kind = if let Some(slot) = vtable_slot {
                    TypedExprKind::NullConditionalVirtual {
                        receiver: Box::new(checked_obj),
                        vtable_slot: slot as u16,
                        args: checked_args,
                    }
                } else {
                    TypedExprKind::NullConditionalMethod {
                        receiver: Box::new(checked_obj),
                        func_id: fid.0 as u16,
                        args: checked_args,
                    }
                };
                Ok(TypedExpr::new(kind, res_ty, span))
            }
            Type::Interface(iid) => {
                let iface_name = self.env.interfaces[iid.0].name.clone();
                let Some(cands) =
                    self.env.interfaces[iid.0].method_map.get(method).cloned()
                else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("interface '{}' has no method '{}'", iface_name, method),
                        span,
                    ));
                };
                let full_name = format!("{}.{}", iface_name, method);
                let (midx, checked_args, writebacks) = self
                    .resolve_interface_overload_call(
                        iid,
                        &cands,
                        args,
                        &full_name,
                        span,
                    )?;
                let im = self.env.interfaces[iid.0].methods[midx].clone();
                if !writebacks.is_empty() {
                    let (bname, recv) =
                        self.begin_null_conditional(Type::Interface(iid), span);
                    let inner_call = TypedExpr::new(
                        TypedExprKind::CallInterface {
                            receiver: Box::new(recv),
                            iface_id: iid.0 as u16,
                            method_idx: midx as u16,
                            args: checked_args,
                        },
                        im.return_ty,
                        span,
                    );
                    let wrapped = self.wrap_call_with_writebacks(inner_call, writebacks);
                    return Ok(Self::finish_null_conditional(
                        checked_obj,
                        bname,
                        wrapped,
                        span,
                    ));
                }
                let res_ty = if im.return_ty == Type::Void {
                    Type::Void
                } else {
                    Type::nullable(im.return_ty)
                };
                Ok(TypedExpr::new(
                    TypedExprKind::NullConditionalInterface {
                        receiver: Box::new(checked_obj),
                        iface_id: iid.0 as u16,
                        method_idx: midx as u16,
                        args: checked_args,
                    },
                    res_ty,
                    span,
                ))
            }
            Type::Enum(eid) => {
                if let Some(cands) = self.env.enums[eid.0].methods.get(method).cloned() {
                    let en_name = self.env.enums[eid.0].name.clone();
                    let label = format!("{}.{}", en_name, method);
                    let (fid, checked_args, writebacks) =
                        self.resolve_overload_call(&cands, args, &label, span)?;
                    let sig = self.env.functions[fid.0].clone();
                    if sig.visibility == Visibility::Private
                        && self.cur().current_owner != sig.owner
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!("method '{}.{}' is private", en_name, method),
                            span,
                        ));
                    }
                    if !writebacks.is_empty() {
                        let (bname, recv) =
                            self.begin_null_conditional(Type::Enum(eid), span);
                        let inner_call = TypedExpr::new(
                            TypedExprKind::CallMethod {
                                receiver: Box::new(recv),
                                func_id: fid.0 as u16,
                                args: checked_args,
                            },
                            sig.return_ty,
                            span,
                        );
                        let wrapped =
                            self.wrap_call_with_writebacks(inner_call, writebacks);
                        return Ok(Self::finish_null_conditional(
                            checked_obj,
                            bname,
                            wrapped,
                            span,
                        ));
                    }
                    let res_ty = if sig.return_ty == Type::Void {
                        Type::Void
                    } else {
                        Type::nullable(sig.return_ty)
                    };
                    return Ok(TypedExpr::new(
                        TypedExprKind::NullConditionalMethod {
                            receiver: Box::new(checked_obj),
                            func_id: fid.0 as u16,
                            args: checked_args,
                        },
                        res_ty,
                        span,
                    ));
                }
                if (method == "HasFlag" && self.env.enums[eid.0].underlying.is_some())
                    || method == "ToString"
                {
                    let (bname, recv) =
                        self.begin_null_conditional(Type::Enum(eid), span);
                    let built =
                        self.call_method_on_receiver(recv, method, None, args, span)?;
                    return Ok(Self::finish_null_conditional(
                        checked_obj,
                        bname,
                        built,
                        span,
                    ));
                }
                Err(Diagnostic::new(
                    "type",
                    format!("enum '{}' has no method '{}'", self.env.enums[eid.0].name, method),
                    span,
                ))
            }
            other if matches!(
                other,
                Type::List(_)
                    | Type::Map(_, _)
                    | Type::Set(_)
                    | Type::String
                    | Type::Json
                    | Type::Task(_)
                    | Type::Channel(_)
                    | Type::FfiCallback
            ) =>
            {
                let (bname, recv) = self.begin_null_conditional(other, span);
                let recv_ty_fmt = self.fmt_ty(&recv.ty);
                let built = self
                    .call_builtin_receiver_method(recv, method, None, args, span)?
                    .ok_or_else(|| {
                        Diagnostic::new(
                            "type",
                            format!("type '{}' has no method '{}'", recv_ty_fmt, method),
                            span,
                        )
                    })?;
                Ok(Self::finish_null_conditional(checked_obj, bname, built, span))
            }
            other => Err(Diagnostic::new(
                "type",
                format!(
                    "cannot call method '{}' on '{}'",
                    method,
                    self.fmt_ty(&other)
                ),
                span,
            )),
        }
    }

    #[inline(never)]
    fn check_new_object_expr(&mut self, class_ty: &TypeExpr, args: &[CallArg], initializer: &Option<Vec<InitializerEntry>>, span: Span) -> Result<TypedExpr, Diagnostic> {
        if let TypeExpr::Named { path, type_args } = class_ty {
            if path.len() == 1 && type_args.is_empty() {
                if let Some(sub_ty) = self.cur().subst.get(&path[0]).cloned() {
                    if !args.is_empty()
                        || initializer.as_ref().is_some_and(|e| !e.is_empty())
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot pass arguments or initializer when instantiating type parameter '{}'",
                                path[0]
                            ),
                            span,
                        ));
                    }
                    if !self.cur().new_constrained_params.contains(&path[0]) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "cannot create an instance of type parameter '{}' because it does not have the 'new()' constraint",
                                path[0]
                            ),
                            span,
                        ));
                    }
                    if sub_ty.is_numeric()
                        || matches!(sub_ty, Type::Bool | Type::Tuple(_))
                        || matches!(
                            sub_ty,
                            Type::Enum(eid) if self.env.enums[eid.0].underlying.is_some()
                        )
                    {
                        return self.build_default_expr(&sub_ty, span);
                    }
                }
            }
        }
        let resolved_ty = self.resolve_type_expr(class_ty, span)?;
        flush_pending_defaults(
            self.env,
            self.worklist,
            self.typed_funcs_by_id,
            self.mono_stack,
        )?;
        let class_display = self.fmt_ty(&resolved_ty);
        let ctor_expr = match resolved_ty {
            Type::Interface(_) => {
                return Err(Diagnostic::new(
                    "type",
                    format!("cannot instantiate interface '{}'", class_display),
                    span,
                ));
            }
            Type::Weak(inner) => {
                let pos_args = self.extract_positional_args(args)?;
                if pos_args.len() > 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "Weak<T> constructor expects 0 or 1 argument",
                        span,
                    ));
                }
                let inner_val = if pos_args.is_empty() {
                    None
                } else {
                    let target_ty = Type::nullable((*inner).clone());
                    Some(Box::new(self.check_expr_expect(&pos_args[0], &target_ty)?))
                };
                TypedExpr::new(
                    TypedExprKind::MakeWeak(inner_val),
                    Type::Weak(inner),
                    span,
                )
            }
            Type::List(inner) => {
                let pos_args = self.extract_positional_args(args)?;
                if !pos_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "List<T> constructor expects 0 arguments",
                        span,
                    ));
                }
                TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::collections::SYM_LIST_NEW,
                        args: Vec::new(),
                    },
                    Type::List(inner),
                    span,
                )
            }
            Type::Map(k, v) => {
                let pos_args = self.extract_positional_args(args)?;
                if !pos_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "Dictionary<K, V> constructor expects 0 arguments",
                        span,
                    ));
                }
                TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::collections::SYM_MAP_NEW,
                        args: Vec::new(),
                    },
                    Type::Map(k, v),
                    span,
                )
            }
            Type::Set(inner) => {
                let pos_args = self.extract_positional_args(args)?;
                if !pos_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "HashSet<T> constructor expects 0 arguments",
                        span,
                    ));
                }
                TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::collections::SYM_SET_NEW,
                        args: Vec::new(),
                    },
                    Type::Set(inner),
                    span,
                )
            }
            Type::Json => {
                return Err(Diagnostic::new(
                    "type",
                    "cannot instantiate 'JsonValue' with 'new'; use Json.Object(), Json.Array(), or Json.Parse(...)",
                    span,
                ));
            }
            Type::Channel(inner) => {
                let pos_args = self.extract_positional_args(args)?;
                let cap_arg = if pos_args.is_empty() {
                    TypedExpr::new(TypedExprKind::Num(NumVal::Int(0)), Type::Int, span)
                } else if pos_args.len() == 1 {
                    self.check_expr_expect(&pos_args[0], &Type::Int)?
                } else {
                    return Err(Diagnostic::new(
                        "type",
                        "Channel<T> constructor expects 0 or 1 argument (capacity)",
                        span,
                    ));
                };
                TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::concurrency::SYM_CHAN_NEW,
                        args: vec![cap_arg],
                    },
                    Type::Channel(inner),
                    span,
                )
            }
            Type::Task(_) => {
                return Err(Diagnostic::new(
                    "type",
                    "cannot instantiate 'Task<T>' with 'new'; use 'Task.Run(...)' or 'Task.RunParallel(...)'",
                    span,
                ));
            }
            Type::SpanView { elem, readonly } => {
                self.check_new_span_object(elem, readonly, args, initializer, span)?
            }
            Type::Class(cid) => {
                if self.env.classes[cid.0].is_abstract {
                    return Err(Diagnostic::new(
                        "type",
                        format!("cannot instantiate abstract class '{}'", class_display),
                        span,
                    ));
                }
                let cls_kind = self.env.classes[cid.0].kind;
                let ctors = self.env.classes[cid.0].ctors.clone();
                let (ctor_id, checked_args, writebacks) = if ctors.is_empty() {
                    if !args.is_empty() {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "'{}' expects 0 argument(s), got {}",
                                class_display,
                                args.len()
                            ),
                            span,
                        ));
                    }
                    (None, Vec::new(), Vec::new())
                } else {
                    let accessible: Vec<FuncId> = ctors
                        .iter()
                        .copied()
                        .filter(|&fid| {
                            let vis = self.env.functions[fid.0].visibility;
                            self.can_access_class_member(cid, vis)
                        })
                        .collect();
                    let cand_list = if accessible.is_empty() {
                        &ctors
                    } else {
                        &accessible
                    };
                    let ctor_label = format!("{}::.ctor", class_display);
                    let (cfid, cargs, wbs) = match self
                        .resolve_overload_call(cand_list, args, &ctor_label, span)
                    {
                        Ok(res) => res,
                        Err(err)
                            if !accessible.is_empty() && accessible.len() < ctors.len() =>
                        {
                            if self
                                .resolve_overload_call(&ctors, args, &ctor_label, span)
                                .is_ok()
                            {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "constructor of '{}' is not accessible",
                                        class_display
                                    ),
                                    span,
                                ));
                            }
                            return Err(err);
                        }
                        Err(err) => return Err(err),
                    };
                    let vis = self.env.functions[cfid.0].visibility;
                    if !self.can_access_class_member(cid, vis) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "constructor of '{}' is not accessible",
                                class_display
                            ),
                            span,
                        ));
                    }
                    (Some(cfid.0 as u16), cargs, wbs)
                };
                let kind = if cls_kind == ClassKind::Class {
                    TypedExprKind::NewObject {
                        class_id: cid.0 as u16,
                        ctor_id,
                        args: checked_args,
                    }
                } else {
                    TypedExprKind::NewStruct {
                        class_id: cid.0 as u16,
                        ctor_id,
                        args: checked_args,
                    }
                };
                let obj_expr = TypedExpr::new(kind, Type::Class(cid), span);
                self.wrap_call_with_writebacks(obj_expr, writebacks)
            }
            other
                if args.is_empty()
                    && (other.is_numeric()
                        || other == Type::Bool
                        || matches!(other, Type::Tuple(_) | Type::SpanView { .. })
                        || matches!(other, Type::Enum(eid) if self.env.enums[eid.0].underlying.is_some())) =>
            {
                self.build_default_expr(&other, span)?
            }
            other => {
                return Err(Diagnostic::new(
                    "type",
                    format!("cannot instantiate '{}' with 'new'", self.fmt_ty(&other)),
                    span,
                ));
            }
        };

        let Some(entries) = initializer else {
            return Ok(ctor_expr);
        };
        if entries.is_empty() {
            return Ok(ctor_expr);
        }
        let has_add = entries
            .iter()
            .any(|e| matches!(e, InitializerEntry::Add { .. }));
        let has_mem_or_idx = entries.iter().any(|e| {
            matches!(
                e,
                InitializerEntry::Member { .. } | InitializerEntry::Index { .. }
            )
        });
        if has_add && has_mem_or_idx {
            return Err(Diagnostic::new(
                "type",
                "cannot mix object/index initializers with collection 'Add' initializers",
                span,
            ));
        }

        let id = self.foreach_counter;
        self.foreach_counter += 1;
        let tmp_name = format!("$init_{}", id);
        let obj_ty = ctor_expr.ty.clone();
        let tmp_ident = Expr::new(ExprKind::Ident(tmp_name.clone()), span);
        self.push_scope();
        let init_res = (|| {
            self.declare_local(tmp_name.clone(), obj_ty.clone(), false, false, span)?;
            let mut stmts = Vec::with_capacity(entries.len() + 1);
            stmts.push(TypedStmt::LocalDecl {
                name: tmp_name.clone(),
                ty: obj_ty.clone(),
                is_const: false,
                is_weak: false,
                effectively_immutable: false,
                init: Some(ctor_expr),
            });
            for entry in entries {
                match entry {
                    InitializerEntry::Member { name, value, span } => {
                        let assign_expr = Expr::new(
                            ExprKind::Assign {
                                target: Box::new(Expr::new(
                                    ExprKind::Member {
                                        object: Box::new(tmp_ident.clone()),
                                        name: name.clone(),
                                    },
                                    *span,
                                )),
                                op: AssignOp::Assign,
                                value: Box::new(value.clone()),
                            },
                            *span,
                        );
                        self.init_target_local = Some(tmp_name.clone());
                        let res = self.check_expr(&assign_expr);
                        self.init_target_local = None;
                        stmts.push(TypedStmt::ExprStmt(res?));
                    }
                    InitializerEntry::Index { index, value, span } => {
                        let assign_expr = Expr::new(
                            ExprKind::Assign {
                                target: Box::new(Expr::new(
                                    ExprKind::Index {
                                        object: Box::new(tmp_ident.clone()),
                                        index: Box::new(index.clone()),
                                    },
                                    *span,
                                )),
                                op: AssignOp::Assign,
                                value: Box::new(value.clone()),
                            },
                            *span,
                        );
                        stmts.push(TypedStmt::ExprStmt(self.check_expr(&assign_expr)?));
                    }
                    InitializerEntry::Add {
                        args: add_args,
                        span,
                    } => {
                        let call_args: Vec<CallArg> = add_args
                            .iter()
                            .map(|a| CallArg {
                                name: None,
                                pass_mode: ParamPassMode::Value,
                                out_decl: None,
                                value: a.clone(),
                                span: a.span,
                            })
                            .collect();
                        let call_expr = Expr::new(
                            ExprKind::Call {
                                callee: Box::new(Expr::new(
                                    ExprKind::Member {
                                        object: Box::new(tmp_ident.clone()),
                                        name: "Add".to_string(),
                                    },
                                    *span,
                                )),
                                args: call_args,
                            },
                            *span,
                        );
                        stmts.push(TypedStmt::ExprStmt(self.check_expr(&call_expr)?));
                    }
                }
            }
            Ok(stmts)
        })();
        let entries_scope = self.pop_scope();
        let mut stmts = init_res?;
        if let Some(entries_map) = entries_scope {
            self.apply_scope_immutability(&mut stmts, &entries_map);
        }
        Ok(TypedExpr::new(
            TypedExprKind::BlockExpr {
                stmts,
                tail: Box::new(TypedExpr::new(
                    TypedExprKind::LocalGet {
                        name: tmp_name,
                        is_weak: false,
                    },
                    obj_ty.clone(),
                    span,
                )),
            },
            obj_ty,
            span,
        ))
    }

}
