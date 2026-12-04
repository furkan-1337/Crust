use super::*;
use super::builtins::*;
use super::fn_ctx::*;
use super::generics::*;
use super::resolve::*;

impl<'a> FnChecker<'a> {
    pub(super) fn is_shadowed(&self, name: &str) -> bool {
        if self.lookup_local_declared(name).is_some()
            || self.cur().capture_map.contains_key(name)
            || self.has_outer_local(name)
        {
            return true;
        }
        if let Some(cid) = self.current_class_id() {
            let cls = &self.env.classes[cid.0];
            if cls.field_map.contains_key(name)
                || cls.static_field_map.contains_key(name)
                || cls.properties.contains_key(name)
            {
                return true;
            }
        }
        self.env.global_map.contains_key(name)
    }

    pub(super) fn infer_generic_call_args(
        &mut self,
        type_params: &[TypeParam],
        params: &[Param],
        tpl_scope: &NameScope,
        initial_subst: &HashMap<String, Type>,
        args: &[CallArg],
        callee_name: &str,
        span: Span,
    ) -> Result<Vec<Type>, Diagnostic> {
        self.validate_call_arg_syntax(args)?;
        let n = params.len();
        let has_params = params.last().is_some_and(|p| p.is_params);
        let expand_params = has_params
            && !args
                .iter()
                .any(|a| a.name.as_deref() == Some(params[n - 1].name.as_str()))
            && args
                .iter()
                .filter(|a| a.name.is_none())
                .count()
                >= n.saturating_sub(1);
        let fixed_count = if expand_params { n - 1 } else { n };
        let mut assigned: Vec<Option<usize>> = vec![None; n];
        let mut expanded_indices: Vec<usize> = Vec::new();

        for (aidx, arg) in args.iter().enumerate() {
            if let Some(ref aname) = arg.name {
                let mut found = None;
                for (i, p) in params.iter().take(fixed_count).enumerate() {
                    if &p.name == aname {
                        found = Some(i);
                        break;
                    }
                }
                let Some(slot) = found else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("parameter '{}' not found in '{}'", aname, callee_name),
                        arg.span,
                    ));
                };
                if assigned[slot].is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("parameter '{}' specified more than once", aname),
                        arg.span,
                    ));
                }
                assigned[slot] = Some(aidx);
            } else if aidx < fixed_count {
                if assigned[aidx].is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("parameter '{}' specified more than once", params[aidx].name),
                        arg.span,
                    ));
                }
                assigned[aidx] = Some(aidx);
            } else if expand_params {
                expanded_indices.push(aidx);
            } else {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "'{}' expects {} argument(s), got {}",
                        callee_name,
                        params.len(),
                        args.len()
                    ),
                    span,
                ));
            }
        }
        for (i, slot) in assigned.iter().take(fixed_count).enumerate() {
            if slot.is_none() && params[i].default.is_none() {
                if !has_params
                    && params.iter().all(|p| p.default.is_none())
                    && args.iter().all(|a| a.name.is_none())
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'{}' expects {} argument(s), got {}",
                            callee_name,
                            params.len(),
                            args.len()
                        ),
                        span,
                    ));
                }
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "missing argument for required parameter '{}' of '{}'",
                        params[i].name, callee_name
                    ),
                    span,
                ));
            }
        }

        let tp_set: HashSet<String> = type_params.iter().map(|p| p.name.clone()).collect();
        let mut bindings = initial_subst.clone();
        let mut pairs: Vec<(&TypeExpr, &CallArg)> = Vec::with_capacity(args.len());
        for (slot, aidx_opt) in assigned.iter().take(fixed_count).enumerate() {
            if let Some(aidx) = *aidx_opt {
                pairs.push((&params[slot].ty, &args[aidx]));
            }
        }
        if expand_params {
            let TypeExpr::Array(ref elem_pat) = params[n - 1].ty else {
                return Err(Diagnostic::new(
                    "type",
                    "params parameter must have array type",
                    params[n - 1].span,
                ));
            };
            for &aidx in &expanded_indices {
                pairs.push((elem_pat.as_ref(), &args[aidx]));
            }
        }

        let mut is_lambda = vec![false; pairs.len()];
        // Pass 1: Non-lambda arguments
        for (i, (pat, call_arg)) in pairs.iter().enumerate() {
            if matches!(call_arg.pass_mode, ParamPassMode::Ref | ParamPassMode::Out)
                || call_arg.out_decl.is_some()
            {
                if let Some(ty) = self.probe_byref_arg_type(call_arg)? {
                    self.unify_type_expr(
                        pat,
                        &ty,
                        &tp_set,
                        &mut bindings,
                        tpl_scope,
                        call_arg.span,
                    )?;
                }
            } else if matches!(call_arg.value.kind, ExprKind::Lambda { .. }) {
                is_lambda[i] = true;
            } else {
                let checked = self.check_expr(&call_arg.value)?;
                self.unify_type_expr(
                    pat,
                    &checked.ty,
                    &tp_set,
                    &mut bindings,
                    tpl_scope,
                    call_arg.value.span,
                )?;
            }
        }

        // Pass 2: Lambda arguments using partially bound parameter types
        for (i, (pat, call_arg)) in pairs.iter().enumerate() {
            if is_lambda[i] {
                let arg_expr = &call_arg.value;
                if let ExprKind::Lambda { params: lps, body } = &arg_expr.kind {
                    let (hints, full_exp) = self.partial_lambda_hints(pat, &bindings, tpl_scope);
                    let checked = self.check_lambda(
                        lps,
                        body,
                        full_exp.as_ref(),
                        hints.as_deref(),
                        arg_expr.span,
                    )?;
                    self.unify_type_expr(pat, &checked.ty, &tp_set, &mut bindings, tpl_scope, arg_expr.span)?;
                }
            }
        }

        let mut out = Vec::with_capacity(type_params.len());
        for tp in type_params {
            let Some(ty) = bindings.get(&tp.name) else {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "cannot infer type argument '{}' in call to '{}'; specify type arguments explicitly",
                        tp.name, callee_name
                    ),
                    span,
                ));
            };
            out.push(ty.clone());
        }
        Ok(out)
    }

    pub(super) fn partial_lambda_hints(
        &mut self,
        ty_expr: &TypeExpr,
        bindings: &HashMap<String, Type>,
        scope: &NameScope,
    ) -> (Option<Vec<Option<Type>>>, Option<Type>) {
        let TypeExpr::Named { path, type_args } = ty_expr else {
            return (None, None);
        };
        if path.len() == 1 && path[0] == "Action" {
            let mut hints = Vec::with_capacity(type_args.len());
            let mut all_resolved = true;
            let mut full_params = Vec::with_capacity(type_args.len());
            for ta in type_args {
                if let Ok(t) = resolve_value_type_with(
                    self.env,
                    ta,
                    scope,
                    bindings,
                    self.worklist,
                    self.mono_stack,
                    Span::default(),
                ) {
                    hints.push(Some(t.clone()));
                    full_params.push(t);
                } else {
                    hints.push(None);
                    all_resolved = false;
                }
            }
            let full = if all_resolved {
                Some(Type::Func {
                    params: full_params,
                    return_ty: Box::new(Type::Void),
                })
            } else {
                None
            };
            return (Some(hints), full);
        }
        if path.len() == 1 && path[0] == "Func" && !type_args.is_empty() {
            let mut hints = Vec::with_capacity(type_args.len() - 1);
            let mut all_params = true;
            let mut full_params = Vec::with_capacity(type_args.len() - 1);
            for ta in &type_args[..type_args.len() - 1] {
                if let Ok(t) = resolve_value_type_with(
                    self.env,
                    ta,
                    scope,
                    bindings,
                    self.worklist,
                    self.mono_stack,
                    Span::default(),
                ) {
                    hints.push(Some(t.clone()));
                    full_params.push(t);
                } else {
                    hints.push(None);
                    all_params = false;
                }
            }
            let full = if all_params {
                resolve_value_type_with(
                    self.env,
                    type_args.last().unwrap(),
                    scope,
                    bindings,
                    self.worklist,
                    self.mono_stack,
                    Span::default(),
                )
                .ok()
                .map(|ret| Type::Func {
                    params: full_params,
                    return_ty: Box::new(ret),
                })
            } else {
                None
            };
            return (Some(hints), full);
        }
        (None, None)
    }

    pub(super) fn unify_type_expr(
        &mut self,
        pat: &TypeExpr,
        actual: &Type,
        tp_names: &HashSet<String>,
        bindings: &mut HashMap<String, Type>,
        tpl_scope: &NameScope,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if *actual == Type::Never {
            return Ok(());
        }
        match pat {
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && type_args.is_empty() && tp_names.contains(&path[0]) =>
            {
                if *actual == Type::Null || *actual == Type::Void {
                    return Ok(());
                }
                if let Some(existing) = bindings.get(&path[0]).cloned() {
                    let unified = self.unify_branch_types(existing, actual.clone(), span)?;
                    bindings.insert(path[0].clone(), unified);
                } else {
                    bindings.insert(path[0].clone(), actual.clone());
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "Action" =>
            {
                if let Type::Func { params, return_ty } = actual {
                    if **return_ty == Type::Void && params.len() == type_args.len() {
                        for (ta, pt) in type_args.iter().zip(params.iter()) {
                            self.unify_type_expr(ta, pt, tp_names, bindings, tpl_scope, span)?;
                        }
                    }
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "Func" && !type_args.is_empty() =>
            {
                if let Type::Func { params, return_ty } = actual {
                    if type_args.len() == params.len() + 1 {
                        for (ta, pt) in type_args[..params.len()].iter().zip(params.iter()) {
                            self.unify_type_expr(ta, pt, tp_names, bindings, tpl_scope, span)?;
                        }
                        self.unify_type_expr(
                            type_args.last().unwrap(),
                            return_ty,
                            tp_names,
                            bindings,
                            tpl_scope,
                            span,
                        )?;
                    }
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "Weak" && type_args.len() == 1 =>
            {
                if let Type::Weak(a_inner) = actual {
                    self.unify_type_expr(&type_args[0], a_inner, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "List" && type_args.len() == 1 =>
            {
                if let Type::List(a_inner) = actual {
                    self.unify_type_expr(&type_args[0], a_inner, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "Dictionary" && type_args.len() == 2 =>
            {
                if let Type::Map(ak, av) = actual {
                    self.unify_type_expr(&type_args[0], ak, tp_names, bindings, tpl_scope, span)?;
                    self.unify_type_expr(&type_args[1], av, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "HashSet" && type_args.len() == 1 =>
            {
                if let Type::Set(a_inner) = actual {
                    self.unify_type_expr(&type_args[0], a_inner, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "Channel" && type_args.len() == 1 =>
            {
                if let Type::Channel(a_inner) = actual {
                    self.unify_type_expr(&type_args[0], a_inner, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1 && path[0] == "Task" && type_args.len() == 1 =>
            {
                if let Type::Task(a_inner) = actual {
                    self.unify_type_expr(&type_args[0], a_inner, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args }
                if path.len() == 1
                    && (path[0] == "Span" || path[0] == "ReadOnlySpan")
                    && type_args.len() == 1 =>
            {
                match actual {
                    Type::SpanView { elem: a_inner, .. } | Type::Array(a_inner) => {
                        self.unify_type_expr(&type_args[0], a_inner, tp_names, bindings, tpl_scope, span)?;
                    }
                    _ => {}
                }
                Ok(())
            }
            TypeExpr::Named { path, type_args } if !type_args.is_empty() => {
                let target = resolve_type_target(self.env, path, tpl_scope, span)?;
                match (target, actual) {
                    (
                        Some(ResolvedTypeTarget::GenericClass(cname))
                        | Some(ResolvedTypeTarget::GenericStruct(cname)),
                        Type::Class(cid),
                    ) => {
                        if let Some((orig, orig_args)) = self.env.class_origin.get(cid).cloned() {
                            if orig == cname && orig_args.len() == type_args.len() {
                                for (ta, oa) in type_args.iter().zip(orig_args.iter()) {
                                    self.unify_type_expr(ta, oa, tp_names, bindings, tpl_scope, span)?;
                                }
                            }
                        }
                    }
                    (Some(ResolvedTypeTarget::GenericEnum(cname)), Type::Enum(eid)) => {
                        if let Some((orig, orig_args)) = self.env.enum_origin.get(eid).cloned() {
                            if orig == cname && orig_args.len() == type_args.len() {
                                for (ta, oa) in type_args.iter().zip(orig_args.iter()) {
                                    self.unify_type_expr(ta, oa, tp_names, bindings, tpl_scope, span)?;
                                }
                            }
                        }
                    }
                    (Some(ResolvedTypeTarget::GenericInterface(cname)), Type::Interface(iid)) => {
                        if let Some((orig, orig_args)) = self.env.iface_origin.get(iid).cloned() {
                            if orig == cname && orig_args.len() == type_args.len() {
                                for (ta, oa) in type_args.iter().zip(orig_args.iter()) {
                                    self.unify_type_expr(ta, oa, tp_names, bindings, tpl_scope, span)?;
                                }
                            }
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            TypeExpr::Array(inner) => {
                if let Type::Array(a_inner) = actual {
                    self.unify_type_expr(inner, a_inner, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            TypeExpr::Nullable(inner) => {
                if let Type::Nullable(a_inner) = actual {
                    self.unify_type_expr(inner, a_inner, tp_names, bindings, tpl_scope, span)?;
                } else if *actual != Type::Null {
                    self.unify_type_expr(inner, actual, tp_names, bindings, tpl_scope, span)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) fn call_generic_func(
        &mut self,
        cname: &str,
        explicit_targs: Option<&[TypeExpr]>,
        args: &[CallArg],
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        let tpl = self.env.generic_funcs[cname].clone();
        let targs = if let Some(explicit) = explicit_targs {
            let mut out = Vec::with_capacity(explicit.len());
            for ta in explicit {
                out.push(self.resolve_value_type(ta, span)?);
            }
            out
        } else {
            self.infer_generic_call_args(
                &tpl.decl.type_params,
                &tpl.decl.params,
                &tpl.scope,
                &HashMap::new(),
                args,
                cname,
                span,
            )?
        };
        let fid =
            instantiate_generic_func(self.env, cname, targs, self.worklist, self.mono_stack, span)?;
        flush_pending_defaults(
            self.env,
            self.worklist,
            self.typed_funcs_by_id,
            self.mono_stack,
        )?;
        let sig = self.env.functions[fid.0].clone();
        let (_, checked_args, writebacks) =
            self.resolve_overload_call(&[fid], args, &sig.name, span)?;
        let call_expr = TypedExpr::new(
            TypedExprKind::CallFunc {
                func_id: fid.0 as u16,
                args: checked_args,
            },
            sig.return_ty,
            span,
        );
        Ok(self.wrap_call_with_writebacks(call_expr, writebacks))
    }

    pub(super) fn call_generic_method(
        &mut self,
        receiver: TypedExpr,
        owner: MethodOwner,
        mname: &str,
        tpl: GenericMethodTemplate,
        explicit_targs: Option<&[TypeExpr]>,
        args: &[CallArg],
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if let MethodOwner::Class(cid) = owner {
            if !self.can_access_class_member(cid, tpl.decl.visibility) {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "method '{}.{}' is not accessible",
                        self.env.classes[cid.0].name, mname
                    ),
                    span,
                ));
            }
        } else if let MethodOwner::Enum(eid) = owner {
            if tpl.decl.visibility == Visibility::Private
                && self.cur().current_owner != Some(owner)
            {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "method '{}.{}' is private",
                        self.env.enums[eid.0].name, mname
                    ),
                    span,
                ));
            }
        }

        let targs = if let Some(explicit) = explicit_targs {
            let mut out = Vec::with_capacity(explicit.len());
            for ta in explicit {
                out.push(self.resolve_value_type(ta, span)?);
            }
            out
        } else {
            self.infer_generic_call_args(
                &tpl.decl.type_params,
                &tpl.decl.params,
                &tpl.owner_scope,
                &tpl.owner_subst,
                args,
                mname,
                span,
            )?
        };
        let fid = instantiate_generic_method(
            self.env,
            owner,
            mname,
            tpl,
            targs,
            self.worklist,
            self.mono_stack,
            span,
        )?;
        flush_pending_defaults(
            self.env,
            self.worklist,
            self.typed_funcs_by_id,
            self.mono_stack,
        )?;
        let sig = self.env.functions[fid.0].clone();
        let (_, checked_args, writebacks) =
            self.resolve_overload_call(&[fid], args, &sig.name, span)?;
        let call_expr = TypedExpr::new(
            TypedExprKind::CallMethod {
                receiver: Box::new(receiver),
                func_id: fid.0 as u16,
                args: checked_args,
            },
            sig.return_ty,
            span,
        );
        Ok(self.wrap_call_with_writebacks(call_expr, writebacks))
    }

    pub(super) fn resolve_class_method_overload(
        &mut self,
        cid: ClassId,
        method: &str,
        cands: &[FuncId],
        args: &[CallArg],
        span: Span,
    ) -> Result<(FuncId, Vec<TypedExpr>, Option<usize>, Vec<RefWriteback>), Diagnostic> {
        let cls_name = self.env.classes[cid.0].name.clone();
        let accessible: Vec<FuncId> = cands
            .iter()
            .copied()
            .filter(|&fid| {
                let sig = &self.env.functions[fid.0];
                let sig_key = MethodSigKey::from_params(method, &sig.params);
                let owner_cid = self.env.classes[cid.0].method_owners[&sig_key];
                self.can_access_class_member(owner_cid, sig.visibility)
            })
            .collect();
        let label = format!("{}.{}", cls_name, method);
        let fid_list = if accessible.is_empty() {
            cands
        } else {
            &accessible
        };
        let (fid, checked_args, writebacks) =
            match self.resolve_overload_call(fid_list, args, &label, span) {
                Ok(res) => res,
                Err(err) if !accessible.is_empty() && accessible.len() < cands.len() => {
                    if self.resolve_overload_call(cands, args, &label, span).is_ok() {
                        return Err(Diagnostic::new(
                            "type",
                            format!("method '{}.{}' is not accessible", cls_name, method),
                            span,
                        ));
                    }
                    return Err(err);
                }
                Err(err) => return Err(err),
            };
        let sig = self.env.functions[fid.0].clone();
        let sig_key = MethodSigKey::from_params(method, &sig.params);
        let owner_cid = self.env.classes[cid.0].method_owners[&sig_key];
        if !self.can_access_class_member(owner_cid, sig.visibility) {
            return Err(Diagnostic::new(
                "type",
                format!("method '{}.{}' is not accessible", cls_name, method),
                span,
            ));
        }
        let vtable_slot = self.env.classes[cid.0].vtable_slots.get(&sig_key).copied();
        Ok((fid, checked_args, vtable_slot, writebacks))
    }

    pub(super) fn call_method_on_receiver(
        &mut self,
        checked_recv: TypedExpr,
        name: &str,
        explicit_targs: Option<&[TypeExpr]>,
        args: &[CallArg],
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        if let Type::Nullable(_) = &checked_recv.ty {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "cannot call method '{}' directly on nullable type '{}'; use '?.{}()' or check '!= null'",
                    name,
                    self.fmt_ty(&checked_recv.ty),
                    name
                ),
                span,
            ));
        }

        match checked_recv.ty {
            Type::Class(cid) => {
                if let Some(cands) = self.env.classes[cid.0].methods.get(name).cloned() {
                    if explicit_targs.is_some() {
                        return Err(Diagnostic::new(
                            "type",
                            format!("method '{}' is not generic", name),
                            span,
                        ));
                    }
                    let (fid, checked_args, vtable_slot, writebacks) =
                        self.resolve_class_method_overload(cid, name, &cands, args, span)?;
                    let ret_ty = self.env.functions[fid.0].return_ty.clone();
                    let kind = if let Some(slot) = vtable_slot {
                        TypedExprKind::CallVirtual {
                            receiver: Box::new(checked_recv),
                            vtable_slot: slot as u16,
                            args: checked_args,
                        }
                    } else {
                        TypedExprKind::CallMethod {
                            receiver: Box::new(checked_recv),
                            func_id: fid.0 as u16,
                            args: checked_args,
                        }
                    };
                    return Ok(self.wrap_call_with_writebacks(
                        TypedExpr::new(kind, ret_ty, span),
                        writebacks,
                    ));
                }
                if let Some(gtpl) = self.env.classes[cid.0].generic_methods.get(name).cloned() {
                    return self.call_generic_method(
                        checked_recv,
                        MethodOwner::Class(cid),
                        name,
                        gtpl,
                        explicit_targs,
                        args,
                        span,
                    );
                }
                if explicit_targs.is_none() {
                    if let Some(&fidx) = self.env.classes[cid.0].field_map.get(name) {
                        let field = self.env.classes[cid.0].fields[fidx].clone();
                        if !self.can_access_class_member(field.owner_class, field.visibility) {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "field '{}.{}' is not accessible",
                                    self.env.classes[cid.0].name, name
                                ),
                                span,
                            ));
                        }
                        if matches!(field.ty, Type::Func { .. }) {
                            let recv_span = checked_recv.span;
                            let is_weak = field.is_weak;
                            let field_expr = TypedExpr::new(
                                TypedExprKind::FieldGet {
                                    object: Box::new(checked_recv),
                                    field_idx: fidx as u16,
                                    is_weak,
                                },
                                field.ty,
                                recv_span,
                            );
                            return self.call_closure_value(field_expr, args, span, Some(name));
                        }
                    }
                    if let Some(prop) = self.env.classes[cid.0].properties.get(name).cloned() {
                        if !prop.is_static && matches!(prop.ty, Type::Func { .. }) {
                            if let Some((gfid, gvis)) = prop.getter {
                                if !self.can_access_class_member(prop.owner_class, gvis) {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!(
                                            "getter of property '{}.{}' is not accessible",
                                            self.env.classes[cid.0].name, name
                                        ),
                                        span,
                                    ));
                                }
                                let recv_span = checked_recv.span;
                                let sig_key =
                                    MethodSigKey::from_types(format!("get_{}", name), Vec::new());
                                let vslot = self.env.classes[cid.0].vtable_slots.get(&sig_key).copied();
                                let kind = if let Some(slot) = vslot {
                                    TypedExprKind::CallVirtual {
                                        receiver: Box::new(checked_recv),
                                        vtable_slot: slot as u16,
                                        args: Vec::new(),
                                    }
                                } else {
                                    TypedExprKind::CallMethod {
                                        receiver: Box::new(checked_recv),
                                        func_id: gfid.0 as u16,
                                        args: Vec::new(),
                                    }
                                };
                                let prop_expr = TypedExpr::new(kind, prop.ty, recv_span);
                                return self.call_closure_value(prop_expr, args, span, Some(name));
                            }
                        }
                    }
                }
                if self.env.classes[cid.0].static_methods.contains_key(name)
                    || self.env.classes[cid.0]
                        .generic_static_methods
                        .contains_key(name)
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "static method '{}.{}' cannot be called on an instance; call it on type '{}'",
                            self.env.classes[cid.0].name, name, self.env.classes[cid.0].name
                        ),
                        span,
                    ));
                }
                Err(Diagnostic::new(
                    "type",
                    format!("type '{}' has no method '{}'", self.env.classes[cid.0].name, name),
                    span,
                ))
            }
            Type::Interface(iid) => {
                if explicit_targs.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("interface method '{}' cannot be generic", name),
                        span,
                    ));
                }
                let iface_name = self.env.interfaces[iid.0].name.clone();
                let Some(cands) = self.env.interfaces[iid.0].method_map.get(name).cloned() else {
                    return Err(Diagnostic::new(
                        "type",
                        format!("interface '{}' has no method '{}'", iface_name, name),
                        span,
                    ));
                };
                let full_name = format!("{}.{}", iface_name, name);
                let (midx, checked_args, writebacks) =
                    self.resolve_interface_overload_call(iid, &cands, args, &full_name, span)?;
                let ret_ty = self.env.interfaces[iid.0].methods[midx].return_ty.clone();
                let call_expr = TypedExpr::new(
                    TypedExprKind::CallInterface {
                        receiver: Box::new(checked_recv),
                        iface_id: iid.0 as u16,
                        method_idx: midx as u16,
                        args: checked_args,
                    },
                    ret_ty,
                    span,
                );
                Ok(self.wrap_call_with_writebacks(call_expr, writebacks))
            }
            Type::Enum(eid) => {
                if let Some(cands) = self.env.enums[eid.0].methods.get(name).cloned() {
                    if explicit_targs.is_some() {
                        return Err(Diagnostic::new(
                            "type",
                            format!("method '{}' is not generic", name),
                            span,
                        ));
                    }
                    let en_name = self.env.enums[eid.0].name.clone();
                    let label = format!("{}.{}", en_name, name);
                    let (fid, checked_args, writebacks) =
                        self.resolve_overload_call(&cands, args, &label, span)?;
                    let sig = self.env.functions[fid.0].clone();
                    if sig.visibility == Visibility::Private && self.cur().current_owner != sig.owner
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!("method '{}.{}' is private", en_name, name),
                            span,
                        ));
                    }
                    let call_expr = TypedExpr::new(
                        TypedExprKind::CallMethod {
                            receiver: Box::new(checked_recv),
                            func_id: fid.0 as u16,
                            args: checked_args,
                        },
                        sig.return_ty,
                        span,
                    );
                    return Ok(self.wrap_call_with_writebacks(call_expr, writebacks));
                }
                if let Some(gtpl) = self.env.enums[eid.0].generic_methods.get(name).cloned() {
                    return self.call_generic_method(
                        checked_recv,
                        MethodOwner::Enum(eid),
                        name,
                        gtpl,
                        explicit_targs,
                        args,
                        span,
                    );
                }
                if name == "HasFlag" {
                    if let Some(nk) = self.env.enums[eid.0].underlying {
                        if explicit_targs.is_some() {
                            return Err(Diagnostic::new(
                                "type",
                                "method 'HasFlag' is not generic",
                                span,
                            ));
                        }
                        let pos_args = self.extract_positional_args(args)?;
                        if pos_args.len() != 1 {
                            return Err(Diagnostic::new(
                                "type",
                                format!("'HasFlag' expects 1 argument, got {}", pos_args.len()),
                                span,
                            ));
                        }
                        let checked_flag =
                            self.check_expr_expect(&pos_args[0], &Type::Enum(eid))?;
                        let uid = self.next_temp_id();
                        let a_name = format!("$hf_a_{}", uid);
                        let b_name = format!("$hf_b_{}", uid);
                        let nk_ty = Type::from_num_kind(nk);
                        let a_decl = TypedStmt::LocalDecl {
                            name: a_name.clone(),
                            ty: nk_ty.clone(),
                            is_const: true,
                            is_weak: false,
                            effectively_immutable: true,
                            init: Some(TypedExpr::new(
                                TypedExprKind::UnboxIntEnum(Box::new(checked_recv)),
                                nk_ty.clone(),
                                span,
                            )),
                        };
                        let b_decl = TypedStmt::LocalDecl {
                            name: b_name.clone(),
                            ty: nk_ty.clone(),
                            is_const: true,
                            is_weak: false,
                            effectively_immutable: true,
                            init: Some(TypedExpr::new(
                                TypedExprKind::UnboxIntEnum(Box::new(checked_flag)),
                                nk_ty.clone(),
                                span,
                            )),
                        };
                        let a_get = TypedExpr::new(
                            TypedExprKind::LocalGet {
                                name: a_name,
                                is_weak: false,
                            },
                            nk_ty.clone(),
                            span,
                        );
                        let b_get = TypedExpr::new(
                            TypedExprKind::LocalGet {
                                name: b_name,
                                is_weak: false,
                            },
                            nk_ty.clone(),
                            span,
                        );
                        let and_expr = TypedExpr::new(
                            TypedExprKind::Binary {
                                op: TypedBinOp::BitAnd(nk),
                                left: Box::new(a_get),
                                right: Box::new(b_get.clone()),
                            },
                            nk_ty,
                            span,
                        );
                        let eq_expr = TypedExpr::new(
                            TypedExprKind::Binary {
                                op: TypedBinOp::Eq,
                                left: Box::new(and_expr),
                                right: Box::new(b_get),
                            },
                            Type::Bool,
                            span,
                        );
                        return Ok(TypedExpr::new(
                            TypedExprKind::BlockExpr {
                                stmts: vec![a_decl, b_decl],
                                tail: Box::new(eq_expr),
                            },
                            Type::Bool,
                            span,
                        ));
                    }
                }
                if name == "ToString" {
                    if explicit_targs.is_some() {
                        return Err(Diagnostic::new(
                            "type",
                            "method 'ToString' is not generic",
                            span,
                        ));
                    }
                    if !args.is_empty() {
                        return Err(Diagnostic::new(
                            "type",
                            format!("'ToString' expects 0 arguments, got {}", args.len()),
                            span,
                        ));
                    }
                    return Ok(TypedExpr::new(
                        TypedExprKind::ToString(Box::new(checked_recv)),
                        Type::String,
                        span,
                    ));
                }
                if self.env.enums[eid.0].static_methods.contains_key(name)
                    || self.env.enums[eid.0]
                        .generic_static_methods
                        .contains_key(name)
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "static method '{}.{}' cannot be called on an enum value; call it on '{}'",
                            self.env.enums[eid.0].name, name, self.env.enums[eid.0].name
                        ),
                        span,
                    ));
                }
                Err(Diagnostic::new(
                    "type",
                    format!("enum '{}' has no method '{}'", self.env.enums[eid.0].name, name),
                    span,
                ))
            }
            other => {
                let recv_ty_fmt = self.fmt_ty(&other);
                let recv_full = TypedExpr::new(checked_recv.kind, other, checked_recv.span);
                if let Some(res) = self.call_builtin_receiver_method(
                    recv_full,
                    name,
                    explicit_targs,
                    args,
                    span,
                )? {
                    return Ok(res);
                }
                Err(Diagnostic::new(
                    "type",
                    format!("cannot call method '{}' on type '{}'", name, recv_ty_fmt),
                    span,
                ))
            }
        }
    }

    pub(super) fn begin_null_conditional(&mut self, inner_ty: Type, span: Span) -> (String, TypedExpr) {
        let uid = self.foreach_counter;
        self.foreach_counter += 1;
        let bname = format!("$nc_{}", uid);
        let dummy_recv = TypedExpr::new(
            TypedExprKind::LocalGet {
                name: bname.clone(),
                is_weak: false,
            },
            inner_ty,
            span,
        );
        (bname, dummy_recv)
    }

    pub(super) fn finish_null_conditional(
        checked_obj: TypedExpr,
        bname: String,
        built: TypedExpr,
        span: Span,
    ) -> TypedExpr {
        let result_is_void = built.ty == Type::Void;
        let out_ty = if result_is_void {
            Type::Void
        } else {
            Type::nullable(built.ty.clone())
        };
        let null_arm = TypedWhenArm {
            patterns: vec![TypedWhenPattern::Equals(TypedExpr::new(
                TypedExprKind::Null,
                Type::Null,
                span,
            ))],
            binding: None,
            guard: None,
            stmts: Vec::new(),
            tail: if result_is_void {
                None
            } else {
                Some(Box::new(TypedExpr::new(TypedExprKind::Null, out_ty.clone(), span)))
            },
        };
        let (arm_stmts, arm_tail) = if result_is_void {
            (vec![TypedStmt::ExprStmt(built)], None)
        } else {
            (Vec::new(), Some(Box::new(built)))
        };
        let value_arm = TypedWhenArm {
            patterns: vec![TypedWhenPattern::Wildcard],
            binding: Some(bname),
            guard: None,
            stmts: arm_stmts,
            tail: arm_tail,
        };
        TypedExpr::new(
            TypedExprKind::WhenExpr {
                subject: Some(Box::new(checked_obj)),
                arms: vec![null_arm, value_arm],
                result_is_void,
            },
            out_ty,
            span,
        )
    }

    pub(super) fn call_builtin_receiver_method(
        &mut self,
        checked_recv: TypedExpr,
        name: &str,
        explicit_targs: Option<&[TypeExpr]>,
        raw_args: &[CallArg],
        span: Span,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        if let Type::Map(k_ty, v_ty) = checked_recv.ty.clone() {
            if name == "TryGetValue" {
                if explicit_targs.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        "method 'TryGetValue' is not generic",
                        span,
                    ));
                }
                if raw_args.len() != 2 {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'Dictionary.TryGetValue' expects 2 argument(s), got {}",
                            raw_args.len()
                        ),
                        span,
                    ));
                }
                for a in raw_args {
                    if let Some(ref aname) = a.name {
                        return Err(Diagnostic::new(
                            "type",
                            format!("named argument '{}:' is not supported on this call", aname),
                            a.span,
                        ));
                    }
                }
                if raw_args[0].pass_mode != ParamPassMode::Value || raw_args[0].out_decl.is_some()
                {
                    return Err(Diagnostic::new(
                        "type",
                        "key argument of 'Dictionary.TryGetValue' cannot use 'ref', 'in', or 'out'",
                        raw_args[0].span,
                    ));
                }
                let key_expr = self.check_expr_expect(&raw_args[0].value, &k_ty)?;
                let (cell_expr, wb_opt) =
                    self.prepare_byref_arg(&raw_args[1], ParamPassMode::Out, &v_ty)?;
                let def_val = self.default_or_null_cell_init(&v_ty, span)?;
                let mut call_args = Vec::with_capacity(4);
                let mut writebacks = Vec::new();
                if let Some(mut wb) = wb_opt {
                    let uid = self.next_temp_id();
                    let recv_name = format!("$tgv_d_{}", uid);
                    let key_name = format!("$tgv_k_{}", uid);
                    let recv_decl = TypedStmt::LocalDecl {
                        name: recv_name.clone(),
                        ty: checked_recv.ty.clone(),
                        is_const: true,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(checked_recv.clone()),
                    };
                    let key_decl = TypedStmt::LocalDecl {
                        name: key_name.clone(),
                        ty: (*k_ty).clone(),
                        is_const: true,
                        is_weak: false,
                        effectively_immutable: true,
                        init: Some(key_expr),
                    };
                    let mut new_setup = vec![recv_decl, key_decl];
                    new_setup.append(&mut wb.setup_stmts);
                    wb.setup_stmts = new_setup;
                    call_args.push(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: recv_name,
                            is_weak: false,
                        },
                        checked_recv.ty,
                        span,
                    ));
                    call_args.push(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: key_name,
                            is_weak: false,
                        },
                        *k_ty,
                        span,
                    ));
                    call_args.push(cell_expr);
                    call_args.push(def_val);
                    writebacks.push(wb);
                } else {
                    call_args.push(checked_recv);
                    call_args.push(key_expr);
                    call_args.push(cell_expr);
                    call_args.push(def_val);
                }
                let call_expr = TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::collections::SYM_MAP_TRY_GET_VALUE,
                        args: call_args,
                    },
                    Type::Bool,
                    span,
                );
                return Ok(Some(self.wrap_call_with_writebacks(call_expr, writebacks)));
            }
        }
        let pos_args = self.extract_positional_args(raw_args)?;
        let args = pos_args.as_slice();
        let ensure_non_generic = |targs: Option<&[TypeExpr]>| -> Result<(), Diagnostic> {
            if targs.is_some() {
                Err(Diagnostic::new(
                    "type",
                    format!("method '{}' is not generic", name),
                    span,
                ))
            } else {
                Ok(())
            }
        };

        match checked_recv.ty.clone() {
            Type::List(elem_ty) => {
                ensure_non_generic(explicit_targs)?;
                match name {
                    "Add" => {
                        let cargs =
                            self.check_call_args(&[("item".to_string(), *elem_ty)], args, "List.Add", span)?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_LIST_ADD, args: full },
                            Type::Void,
                            span,
                        )))
                    }
                    "Insert" => {
                        let cargs = self.check_call_args(
                            &[("index".to_string(), Type::Int), ("item".to_string(), *elem_ty)],
                            args,
                            "List.Insert",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_LIST_INSERT, args: full },
                            Type::Void,
                            span,
                        )))
                    }
                    "RemoveAt" => {
                        let cargs = self.check_call_args(
                            &[("index".to_string(), Type::Int)],
                            args,
                            "List.RemoveAt",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_LIST_REMOVE_AT, args: full },
                            *elem_ty,
                            span,
                        )))
                    }
                    "Pop" => {
                        self.check_call_args(&[], args, "List.Pop", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_LIST_POP,
                                args: vec![checked_recv],
                            },
                            *elem_ty,
                            span,
                        )))
                    }
                    "Clear" | "Reverse" => {
                        let (symbol, label) = if name == "Clear" {
                            (crate::stdlib::collections::SYM_LIST_CLEAR, "List.Clear")
                        } else {
                            (crate::stdlib::collections::SYM_LIST_REVERSE, "List.Reverse")
                        };
                        self.check_call_args(&[], args, label, span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol, args: vec![checked_recv] },
                            Type::Void,
                            span,
                        )))
                    }
                    "Contains" => {
                        let cargs = self.check_call_args(
                            &[("item".to_string(), *elem_ty)],
                            args,
                            "List.Contains",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_LIST_CONTAINS, args: full },
                            Type::Bool,
                            span,
                        )))
                    }
                    "IndexOf" => {
                        let cargs = self.check_call_args(
                            &[("item".to_string(), *elem_ty)],
                            args,
                            "List.IndexOf",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_LIST_INDEX_OF, args: full },
                            Type::Int,
                            span,
                        )))
                    }
                    "Slice" => {
                        let cargs = self.check_call_args(
                            &[("start".to_string(), Type::Int), ("len".to_string(), Type::Int)],
                            args,
                            "List.Slice",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_LIST_SLICE, args: full },
                            Type::List(elem_ty),
                            span,
                        )))
                    }
                    "ToArray" => {
                        self.check_call_args(&[], args, "List.ToArray", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_LIST_TO_ARRAY,
                                args: vec![checked_recv],
                            },
                            Type::Array(elem_ty),
                            span,
                        )))
                    }
                    "Clone" => {
                        self.check_call_args(&[], args, "List.Clone", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_LIST_CLONE,
                                args: vec![checked_recv],
                            },
                            Type::List(elem_ty),
                            span,
                        )))
                    }
                    "Sort" => {
                        self.check_call_args(&[], args, "List.Sort", span)?;
                        if !elem_ty.is_numeric() && *elem_ty != Type::String {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "List<{}>.Sort only supports numeric types or 'string'",
                                    self.fmt_ty(&elem_ty)
                                ),
                                span,
                            ));
                        }
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_LIST_SORT,
                                args: vec![checked_recv],
                            },
                            Type::Void,
                            span,
                        )))
                    }
                    "AddRange" => {
                        let other_ty = Type::List(elem_ty);
                        let cargs = self.check_call_args(
                            &[("other".to_string(), other_ty)],
                            args,
                            "List.AddRange",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_LIST_ADD_RANGE, args: full },
                            Type::Void,
                            span,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            Type::Map(k_ty, v_ty) => {
                ensure_non_generic(explicit_targs)?;
                match name {
                    "Set" | "Add" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), *k_ty), ("val".to_string(), *v_ty)],
                            args,
                            if name == "Add" {
                                "Dictionary.Add"
                            } else {
                                "Dictionary.Set"
                            },
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_MAP_SET, args: full },
                            Type::Void,
                            span,
                        )))
                    }
                    "Get" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), *k_ty)],
                            args,
                            "Dictionary.Get",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_MAP_GET, args: full },
                            *v_ty,
                            span,
                        )))
                    }
                    "TryGet" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), *k_ty)],
                            args,
                            "Dictionary.TryGet",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_MAP_TRY_GET, args: full },
                            Type::nullable(*v_ty),
                            span,
                        )))
                    }
                    "GetOrDefault" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), *k_ty), ("defaultVal".to_string(), (*v_ty).clone())],
                            args,
                            "Dictionary.GetOrDefault",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_MAP_GET_OR_DEFAULT,
                                args: full,
                            },
                            *v_ty,
                            span,
                        )))
                    }
                    "ContainsKey" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), *k_ty)],
                            args,
                            "Dictionary.ContainsKey",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_MAP_CONTAINS_KEY,
                                args: full,
                            },
                            Type::Bool,
                            span,
                        )))
                    }
                    "Remove" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), *k_ty)],
                            args,
                            "Dictionary.Remove",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::collections::SYM_MAP_REMOVE, args: full },
                            Type::Bool,
                            span,
                        )))
                    }
                    "Clear" => {
                        self.check_call_args(&[], args, "Dictionary.Clear", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_MAP_CLEAR,
                                args: vec![checked_recv],
                            },
                            Type::Void,
                            span,
                        )))
                    }
                    "Keys" => {
                        self.check_call_args(&[], args, "Dictionary.Keys", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_MAP_KEYS,
                                args: vec![checked_recv],
                            },
                            Type::Array(k_ty),
                            span,
                        )))
                    }
                    "Values" => {
                        self.check_call_args(&[], args, "Dictionary.Values", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_MAP_VALUES,
                                args: vec![checked_recv],
                            },
                            Type::Array(v_ty),
                            span,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            Type::Set(elem_ty) => {
                ensure_non_generic(explicit_targs)?;
                match name {
                    "Add" | "Remove" | "Contains" => {
                        let (symbol, label) = match name {
                            "Add" => (crate::stdlib::collections::SYM_SET_ADD, "HashSet.Add"),
                            "Remove" => (crate::stdlib::collections::SYM_SET_REMOVE, "HashSet.Remove"),
                            _ => (crate::stdlib::collections::SYM_SET_CONTAINS, "HashSet.Contains"),
                        };
                        let cargs =
                            self.check_call_args(&[("item".to_string(), *elem_ty)], args, label, span)?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol, args: full },
                            Type::Bool,
                            span,
                        )))
                    }
                    "Clear" => {
                        self.check_call_args(&[], args, "HashSet.Clear", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_SET_CLEAR,
                                args: vec![checked_recv],
                            },
                            Type::Void,
                            span,
                        )))
                    }
                    "ToArray" => {
                        self.check_call_args(&[], args, "HashSet.ToArray", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::collections::SYM_SET_TO_ARRAY,
                                args: vec![checked_recv],
                            },
                            Type::Array(elem_ty),
                            span,
                        )))
                    }
                    "Union" | "Intersect" | "Except" => {
                        let (symbol, label) = match name {
                            "Union" => (crate::stdlib::collections::SYM_SET_UNION, "HashSet.Union"),
                            "Intersect" => (crate::stdlib::collections::SYM_SET_INTERSECT, "HashSet.Intersect"),
                            _ => (crate::stdlib::collections::SYM_SET_EXCEPT, "HashSet.Except"),
                        };
                        let set_ty = Type::Set(elem_ty);
                        let cargs = self.check_call_args(
                            &[("other".to_string(), set_ty.clone())],
                            args,
                            label,
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol, args: full },
                            set_ty,
                            span,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            Type::String => {
                ensure_non_generic(explicit_targs)?;
                match name {
                    "Trim" | "TrimStart" | "TrimEnd" | "ToUpper" | "ToLower" => {
                        let (symbol, label) = match name {
                            "Trim" => (crate::stdlib::string::SYM_STR_TRIM, "string.Trim"),
                            "TrimStart" => (crate::stdlib::string::SYM_STR_TRIM_START, "string.TrimStart"),
                            "TrimEnd" => (crate::stdlib::string::SYM_STR_TRIM_END, "string.TrimEnd"),
                            "ToUpper" => (crate::stdlib::string::SYM_STR_TO_UPPER, "string.ToUpper"),
                            _ => (crate::stdlib::string::SYM_STR_TO_LOWER, "string.ToLower"),
                        };
                        self.check_call_args(&[], args, label, span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol,
                                args: vec![checked_recv],
                            },
                            Type::String,
                            span,
                        )))
                    }
                    "Contains" | "StartsWith" | "EndsWith" => {
                        let (symbol, label) = match name {
                            "Contains" => (crate::stdlib::string::SYM_STR_CONTAINS, "string.Contains"),
                            "StartsWith" => (crate::stdlib::string::SYM_STR_STARTS_WITH, "string.StartsWith"),
                            _ => (crate::stdlib::string::SYM_STR_ENDS_WITH, "string.EndsWith"),
                        };
                        let cargs = self.check_call_args(
                            &[("sub".to_string(), Type::String)],
                            args,
                            label,
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol, args: full },
                            Type::Bool,
                            span,
                        )))
                    }
                    "IndexOf" => {
                        let cargs = self.check_call_args(
                            &[("sub".to_string(), Type::String)],
                            args,
                            "string.IndexOf",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::string::SYM_STR_INDEX_OF, args: full },
                            Type::Int,
                            span,
                        )))
                    }
                    "Replace" => {
                        let cargs = self.check_call_args(
                            &[("from".to_string(), Type::String), ("to".to_string(), Type::String)],
                            args,
                            "string.Replace",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::string::SYM_STR_REPLACE, args: full },
                            Type::String,
                            span,
                        )))
                    }
                    "Substring" => {
                        if args.len() != 1 && args.len() != 2 {
                            return Err(Diagnostic::new(
                                "type",
                                "string.Substring expects 1 or 2 arguments (start [, length])",
                                span,
                            ));
                        }
                        let start = self.check_expr_expect(&args[0], &Type::Int)?;
                        let len = if args.len() == 2 {
                            self.check_expr_expect(&args[1], &Type::Int)?
                        } else {
                            TypedExpr::new(TypedExprKind::Num(NumVal::Int(-1)), Type::Int, span)
                        };
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::string::SYM_STR_SUBSTRING,
                                args: vec![checked_recv, start, len],
                            },
                            Type::String,
                            span,
                        )))
                    }
                    "Split" => {
                        let cargs = self.check_call_args(
                            &[("sep".to_string(), Type::String)],
                            args,
                            "string.Split",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::string::SYM_STR_SPLIT, args: full },
                            Type::Array(Box::new(Type::String)),
                            span,
                        )))
                    }
                    "Chars" => {
                        self.check_call_args(&[], args, "string.Chars", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::string::SYM_STR_CHARS,
                                args: vec![checked_recv],
                            },
                            Type::Array(Box::new(Type::String)),
                            span,
                        )))
                    }
                    "ToBytes" => {
                        self.check_call_args(&[], args, "string.ToBytes", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::string::SYM_STR_TO_BYTES,
                                args: vec![checked_recv],
                            },
                            Type::Array(Box::new(Type::Byte)),
                            span,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            Type::Json => {
                ensure_non_generic(explicit_targs)?;
                match name {
                    "AsBool" => {
                        self.check_call_args(&[], args, "JsonValue.AsBool", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::json::SYM_JSON_AS_BOOL,
                                args: vec![checked_recv],
                            },
                            Type::Bool,
                            span,
                        )))
                    }
                    "AsInt" => {
                        self.check_call_args(&[], args, "JsonValue.AsInt", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::json::SYM_JSON_AS_INT,
                                args: vec![checked_recv],
                            },
                            Type::Int,
                            span,
                        )))
                    }
                    "AsLong" => {
                        self.check_call_args(&[], args, "JsonValue.AsLong", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::json::SYM_JSON_AS_LONG,
                                args: vec![checked_recv],
                            },
                            Type::Long,
                            span,
                        )))
                    }
                    "AsDouble" => {
                        self.check_call_args(&[], args, "JsonValue.AsDouble", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::json::SYM_JSON_AS_DOUBLE,
                                args: vec![checked_recv],
                            },
                            Type::Double,
                            span,
                        )))
                    }
                    "AsString" => {
                        self.check_call_args(&[], args, "JsonValue.AsString", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::json::SYM_JSON_AS_STRING,
                                args: vec![checked_recv],
                            },
                            Type::String,
                            span,
                        )))
                    }
                    "Has" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), Type::String)],
                            args,
                            "JsonValue.Has",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::json::SYM_JSON_HAS, args: full },
                            Type::Bool,
                            span,
                        )))
                    }
                    "Keys" => {
                        self.check_call_args(&[], args, "JsonValue.Keys", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::json::SYM_JSON_KEYS,
                                args: vec![checked_recv],
                            },
                            Type::Array(Box::new(Type::String)),
                            span,
                        )))
                    }
                    "Push" => {
                        let cargs = self.check_call_args(
                            &[("item".to_string(), Type::Json)],
                            args,
                            "JsonValue.Push",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::json::SYM_JSON_PUSH, args: full },
                            Type::Void,
                            span,
                        )))
                    }
                    "Set" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), Type::String), ("val".to_string(), Type::Json)],
                            args,
                            "JsonValue.Set",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::json::SYM_JSON_SET_KEY, args: full },
                            Type::Void,
                            span,
                        )))
                    }
                    "Remove" => {
                        let cargs = self.check_call_args(
                            &[("key".to_string(), Type::String)],
                            args,
                            "JsonValue.Remove",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd { symbol: crate::stdlib::json::SYM_JSON_REMOVE_KEY, args: full },
                            Type::Bool,
                            span,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            Type::Task(ret_ty) => {
                ensure_non_generic(explicit_targs)?;
                match name {
                    "Wait" => {
                        self.check_call_args(&[], args, "Task.Wait", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_TASK_AWAIT,
                                args: vec![checked_recv],
                            },
                            *ret_ty,
                            span,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            Type::Channel(elem_ty) => {
                ensure_non_generic(explicit_targs)?;
                match name {
                    "Write" => {
                        let cargs = self.check_call_args(
                            &[("value".to_string(), *elem_ty)],
                            args,
                            "Channel.Write",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_CHAN_WRITE,
                                args: full,
                            },
                            Type::Void,
                            span,
                        )))
                    }
                    "TryWrite" => {
                        let cargs = self.check_call_args(
                            &[("value".to_string(), *elem_ty)],
                            args,
                            "Channel.TryWrite",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_CHAN_TRY_WRITE,
                                args: full,
                            },
                            Type::Bool,
                            span,
                        )))
                    }
                    "Read" => {
                        self.check_call_args(&[], args, "Channel.Read", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_CHAN_READ,
                                args: vec![checked_recv],
                            },
                            Type::nullable(*elem_ty),
                            span,
                        )))
                    }
                    "TryRead" => {
                        self.check_call_args(&[], args, "Channel.TryRead", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_CHAN_TRY_READ,
                                args: vec![checked_recv],
                            },
                            Type::nullable(*elem_ty),
                            span,
                        )))
                    }
                    "ReadTimeout" => {
                        let cargs = self.check_call_args(
                            &[("ms".to_string(), Type::Int)],
                            args,
                            "Channel.ReadTimeout",
                            span,
                        )?;
                        let mut full = vec![checked_recv];
                        full.extend(cargs);
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_CHAN_READ_TIMEOUT,
                                args: full,
                            },
                            Type::nullable(*elem_ty),
                            span,
                        )))
                    }
                    "Complete" => {
                        self.check_call_args(&[], args, "Channel.Complete", span)?;
                        Ok(Some(TypedExpr::new(
                            TypedExprKind::CallStd {
                                symbol: crate::stdlib::concurrency::SYM_CHAN_COMPLETE,
                                args: vec![checked_recv],
                            },
                            Type::Void,
                            span,
                        )))
                    }
                    _ => Ok(None),
                }
            }
            Type::Array(elem_ty) => {
                ensure_non_generic(explicit_targs)?;
                self.call_array_builtin_method(checked_recv, elem_ty, name, args, span)
            }
            Type::SpanView { elem, readonly } => {
                ensure_non_generic(explicit_targs)?;
                self.call_span_builtin_method(checked_recv, elem, readonly, name, args, span)
            }
            Type::FfiCallback => {
                ensure_non_generic(explicit_targs)?;
                if name == "Dispose" {
                    self.check_call_args(&[], args, "FfiCallback.Dispose", span)?;
                    Ok(Some(TypedExpr::new(
                        TypedExprKind::CallStd {
                            symbol: crate::stdlib::ffi::SYM_CALLBACK_DISPOSE,
                            args: vec![checked_recv],
                        },
                        Type::Void,
                        span,
                    )))
                } else {
                    Ok(None)
                }
            }
            _ => Ok(None),
        }
    }

    #[inline(never)]
    fn call_array_builtin_method(
        &mut self,
        checked_recv: TypedExpr,
        elem_ty: Box<Type>,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        match name {
            "AsSpan" => {
                let (start_expr, len_expr) = match args.len() {
                    0 => (
                        TypedExpr::new(TypedExprKind::Num(NumVal::Int(0)), Type::Int, span),
                        TypedExpr::new(TypedExprKind::Num(NumVal::Int(-1)), Type::Int, span),
                    ),
                    1 => (
                        self.check_expr_expect(&args[0], &Type::Int)?,
                        TypedExpr::new(TypedExprKind::Num(NumVal::Int(-1)), Type::Int, span),
                    ),
                    2 => (
                        self.check_expr_expect(&args[0], &Type::Int)?,
                        self.check_expr_expect(&args[1], &Type::Int)?,
                    ),
                    _ => {
                        return Err(Diagnostic::new(
                            "type",
                            "Array.AsSpan expects 0, 1 (start), or 2 (start, length) arguments",
                            span,
                        ));
                    }
                };
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_ARRAY_AS_SPAN,
                        args: vec![checked_recv, start_expr, len_expr],
                    },
                    Type::SpanView {
                        elem: elem_ty,
                        readonly: false,
                    },
                    span,
                )))
            }
            _ => Ok(None),
        }
    }

    #[inline(never)]
    fn call_span_builtin_method(
        &mut self,
        checked_recv: TypedExpr,
        elem: Box<Type>,
        readonly: bool,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        let kind_label = if readonly { "ReadOnlySpan" } else { "Span" };
        match name {
            "Slice" => {
                let (start_expr, len_expr) = match args.len() {
                    1 => (
                        self.check_expr_expect(&args[0], &Type::Int)?,
                        TypedExpr::new(TypedExprKind::Num(NumVal::Int(-1)), Type::Int, span),
                    ),
                    2 => (
                        self.check_expr_expect(&args[0], &Type::Int)?,
                        self.check_expr_expect(&args[1], &Type::Int)?,
                    ),
                    _ => {
                        return Err(Diagnostic::new(
                            "type",
                            format!("{}.Slice expects 1 (start) or 2 (start, length) arguments", kind_label),
                            span,
                        ));
                    }
                };
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_SPAN_SLICE,
                        args: vec![checked_recv, start_expr, len_expr],
                    },
                    Type::SpanView { elem, readonly },
                    span,
                )))
            }
            "ToArray" => {
                self.check_call_args(&[], args, &format!("{}.ToArray", kind_label), span)?;
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_SPAN_TO_ARRAY,
                        args: vec![checked_recv],
                    },
                    Type::Array(elem),
                    span,
                )))
            }
            "Fill" => {
                if readonly {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot call mutating method 'Fill' on 'ReadOnlySpan'",
                        span,
                    ));
                }
                let cargs = self.check_call_args(
                    &[("value".to_string(), *elem)],
                    args,
                    "Span.Fill",
                    span,
                )?;
                let mut full = vec![checked_recv];
                full.extend(cargs);
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_SPAN_FILL,
                        args: full,
                    },
                    Type::Void,
                    span,
                )))
            }
            "Clear" => {
                if readonly {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot call mutating method 'Clear' on 'ReadOnlySpan'",
                        span,
                    ));
                }
                self.check_call_args(&[], args, "Span.Clear", span)?;
                let def = self.build_default_expr(&elem, span)?;
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_SPAN_FILL,
                        args: vec![checked_recv, def],
                    },
                    Type::Void,
                    span,
                )))
            }
            "Reverse" => {
                if readonly {
                    return Err(Diagnostic::new(
                        "type",
                        "cannot call mutating method 'Reverse' on 'ReadOnlySpan'",
                        span,
                    ));
                }
                self.check_call_args(&[], args, "Span.Reverse", span)?;
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_SPAN_REVERSE,
                        args: vec![checked_recv],
                    },
                    Type::Void,
                    span,
                )))
            }
            "CopyTo" | "TryCopyTo" => {
                let dest_ty = Type::SpanView {
                    elem,
                    readonly: false,
                };
                let label = format!("{}.{}", kind_label, name);
                let cargs = self.check_call_args(
                    &[("destination".to_string(), dest_ty)],
                    args,
                    &label,
                    span,
                )?;
                let mut full = vec![checked_recv];
                full.extend(cargs);
                let (symbol, ret_ty) = if name == "CopyTo" {
                    (crate::stdlib::span::SYM_SPAN_COPY_TO, Type::Void)
                } else {
                    (crate::stdlib::span::SYM_SPAN_TRY_COPY_TO, Type::Bool)
                };
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol,
                        args: full,
                    },
                    ret_ty,
                    span,
                )))
            }
            "SequenceEqual" => {
                let other_ty = Type::SpanView {
                    elem,
                    readonly: true,
                };
                let label = format!("{}.SequenceEqual", kind_label);
                let cargs = self.check_call_args(
                    &[("other".to_string(), other_ty)],
                    args,
                    &label,
                    span,
                )?;
                let mut full = vec![checked_recv];
                full.extend(cargs);
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol: crate::stdlib::span::SYM_SPAN_SEQUENCE_EQUAL,
                        args: full,
                    },
                    Type::Bool,
                    span,
                )))
            }
            "IndexOf" | "Contains" => {
                let label = format!("{}.{}", kind_label, name);
                let cargs = self.check_call_args(
                    &[("value".to_string(), *elem)],
                    args,
                    &label,
                    span,
                )?;
                let mut full = vec![checked_recv];
                full.extend(cargs);
                let (symbol, ret_ty) = if name == "IndexOf" {
                    (crate::stdlib::span::SYM_SPAN_INDEX_OF, Type::Int)
                } else {
                    (crate::stdlib::span::SYM_SPAN_CONTAINS, Type::Bool)
                };
                Ok(Some(TypedExpr::new(
                    TypedExprKind::CallStd {
                        symbol,
                        args: full,
                    },
                    ret_ty,
                    span,
                )))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn try_resolve_static_owner(
        &mut self,
        expr: &Expr,
        span: Span,
    ) -> Result<Option<MethodOwner>, Diagnostic> {
        let Some((path, type_args)) = extract_path_and_type_args(expr) else {
            return Ok(None);
        };
        if self.is_shadowed(&path[0]) {
            return Ok(None);
        }
        if path.len() == 1 && type_args.is_empty() && is_reserved_namespace(&path[0]) {
            return Ok(None);
        }
        let scope = self.cur().scope.clone();
        match resolve_type_target(self.env, &path, &scope, span)? {
            Some(ResolvedTypeTarget::Concrete(Type::Class(cid))) => {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("type '{}' is not generic", path.join(".")),
                        span,
                    ));
                }
                Ok(Some(MethodOwner::Class(cid)))
            }
            Some(ResolvedTypeTarget::Concrete(Type::Enum(eid))) => {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("enum '{}' is not generic", path.join(".")),
                        span,
                    ));
                }
                Ok(Some(MethodOwner::Enum(eid)))
            }
            Some(ResolvedTypeTarget::GenericClass(cname)) => {
                if type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("generic class '{}' requires type arguments", path.join(".")),
                        span,
                    ));
                }
                let mut targs = Vec::with_capacity(type_args.len());
                for ta in type_args {
                    targs.push(self.resolve_value_type(ta, span)?);
                }
                let cid = instantiate_generic_class(
                    self.env,
                    &cname,
                    targs,
                    self.worklist,
                    self.mono_stack,
                    span,
                )?;
                Ok(Some(MethodOwner::Class(cid)))
            }
            Some(ResolvedTypeTarget::GenericStruct(cname)) => {
                if type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "generic struct/record '{}' requires type arguments",
                            path.join(".")
                        ),
                        span,
                    ));
                }
                let mut targs = Vec::with_capacity(type_args.len());
                for ta in type_args {
                    targs.push(self.resolve_value_type(ta, span)?);
                }
                let cid = instantiate_generic_class(
                    self.env,
                    &cname,
                    targs,
                    self.worklist,
                    self.mono_stack,
                    span,
                )?;
                Ok(Some(MethodOwner::Class(cid)))
            }
            Some(ResolvedTypeTarget::GenericEnum(cname)) => {
                if type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("generic enum '{}' requires type arguments", path.join(".")),
                        span,
                    ));
                }
                let mut targs = Vec::with_capacity(type_args.len());
                for ta in type_args {
                    targs.push(self.resolve_value_type(ta, span)?);
                }
                let eid = instantiate_generic_enum(
                    self.env,
                    &cname,
                    targs,
                    self.worklist,
                    self.mono_stack,
                    span,
                )?;
                Ok(Some(MethodOwner::Enum(eid)))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn call_static_method(
        &mut self,
        owner: MethodOwner,
        name: &str,
        explicit_targs: Option<&[TypeExpr]>,
        args: &[CallArg],
        span: Span,
    ) -> Result<Option<TypedExpr>, Diagnostic> {
        match owner {
            MethodOwner::Class(cid) => {
                if let Some(cands) = self.env.classes[cid.0].static_methods.get(name).cloned() {
                    if explicit_targs.is_some() {
                        return Err(Diagnostic::new(
                            "type",
                            format!("static method '{}' is not generic", name),
                            span,
                        ));
                    }
                    let cls_name = self.env.classes[cid.0].name.clone();
                    let accessible: Vec<FuncId> = cands
                        .iter()
                        .copied()
                        .filter(|&fid| {
                            let sig = &self.env.functions[fid.0];
                            let owner_cid = match sig.owner {
                                Some(MethodOwner::Class(ocid)) => ocid,
                                _ => cid,
                            };
                            self.can_access_class_member(owner_cid, sig.visibility)
                        })
                        .collect();
                    let label = format!("{}.{}", cls_name, name);
                    let fid_list = if accessible.is_empty() {
                        &cands
                    } else {
                        &accessible
                    };
                    let (fid, checked_args, writebacks, variadic_sig_id) =
                        match self.resolve_overload_or_variadic_call(fid_list, args, &label, span) {
                            Ok(res) => res,
                            Err(err)
                                if !accessible.is_empty() && accessible.len() < cands.len() =>
                            {
                                if self
                                    .resolve_overload_or_variadic_call(&cands, args, &label, span)
                                    .is_ok()
                                {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!(
                                            "static method '{}.{}' is not accessible",
                                            cls_name, name
                                        ),
                                        span,
                                    ));
                                }
                                return Err(err);
                            }
                            Err(err) => return Err(err),
                        };
                    let sig = self.env.functions[fid.0].clone();
                    let owner_cid = match sig.owner {
                        Some(MethodOwner::Class(ocid)) => ocid,
                        _ => cid,
                    };
                    if !self.can_access_class_member(owner_cid, sig.visibility) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("static method '{}.{}' is not accessible", cls_name, name),
                            span,
                        ));
                    }
                    let call_expr = self.build_call_or_extern_expr(
                        fid,
                        variadic_sig_id,
                        checked_args,
                        sig.return_ty,
                        span,
                    );
                    return Ok(Some(self.wrap_call_with_writebacks(call_expr, writebacks)));
                }
                if let Some(gtpl) = self.env.classes[cid.0]
                    .generic_static_methods
                    .get(name)
                    .cloned()
                {
                    if !self.can_access_class_member(cid, gtpl.decl.visibility) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "static method '{}.{}' is not accessible",
                                self.env.classes[cid.0].name, name
                            ),
                            span,
                        ));
                    }
                    let targs = if let Some(explicit) = explicit_targs {
                        let mut out = Vec::with_capacity(explicit.len());
                        for ta in explicit {
                            out.push(self.resolve_value_type(ta, span)?);
                        }
                        out
                    } else {
                        self.infer_generic_call_args(
                            &gtpl.decl.type_params,
                            &gtpl.decl.params,
                            &gtpl.owner_scope,
                            &gtpl.owner_subst,
                            args,
                            name,
                            span,
                        )?
                    };
                    let fid = instantiate_generic_method(
                        self.env,
                        MethodOwner::Class(cid),
                        name,
                        gtpl,
                        targs,
                        self.worklist,
                        self.mono_stack,
                        span,
                    )?;
                    flush_pending_defaults(
                        self.env,
                        self.worklist,
                        self.typed_funcs_by_id,
                        self.mono_stack,
                    )?;
                    let sig = self.env.functions[fid.0].clone();
                    let (_, checked_args, writebacks) =
                        self.resolve_overload_call(&[fid], args, &sig.name, span)?;
                    let call_expr = TypedExpr::new(
                        TypedExprKind::CallFunc {
                            func_id: fid.0 as u16,
                            args: checked_args,
                        },
                        sig.return_ty,
                        span,
                    );
                    return Ok(Some(self.wrap_call_with_writebacks(call_expr, writebacks)));
                }
                Ok(None)
            }
            MethodOwner::Enum(eid) => {
                if let Some(cands) = self.env.enums[eid.0].static_methods.get(name).cloned() {
                    if explicit_targs.is_some() {
                        return Err(Diagnostic::new(
                            "type",
                            format!("static method '{}' is not generic", name),
                            span,
                        ));
                    }
                    let en_name = self.env.enums[eid.0].name.clone();
                    let label = format!("{}.{}", en_name, name);
                    let (fid, checked_args, writebacks) =
                        self.resolve_overload_call(&cands, args, &label, span)?;
                    let sig = self.env.functions[fid.0].clone();
                    if sig.visibility == Visibility::Private
                        && self.cur().current_owner != sig.owner
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!("static method '{}.{}' is private", en_name, name),
                            span,
                        ));
                    }
                    let call_expr = TypedExpr::new(
                        TypedExprKind::CallFunc {
                            func_id: fid.0 as u16,
                            args: checked_args,
                        },
                        sig.return_ty,
                        span,
                    );
                    return Ok(Some(self.wrap_call_with_writebacks(call_expr, writebacks)));
                }
                if let Some(gtpl) = self.env.enums[eid.0]
                    .generic_static_methods
                    .get(name)
                    .cloned()
                {
                    if gtpl.decl.visibility == Visibility::Private
                        && self.cur().current_owner != Some(MethodOwner::Enum(eid))
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "static method '{}.{}' is private",
                                self.env.enums[eid.0].name, name
                            ),
                            span,
                        ));
                    }
                    let targs = if let Some(explicit) = explicit_targs {
                        let mut out = Vec::with_capacity(explicit.len());
                        for ta in explicit {
                            out.push(self.resolve_value_type(ta, span)?);
                        }
                        out
                    } else {
                        self.infer_generic_call_args(
                            &gtpl.decl.type_params,
                            &gtpl.decl.params,
                            &gtpl.owner_scope,
                            &gtpl.owner_subst,
                            args,
                            name,
                            span,
                        )?
                    };
                    let fid = instantiate_generic_method(
                        self.env,
                        MethodOwner::Enum(eid),
                        name,
                        gtpl,
                        targs,
                        self.worklist,
                        self.mono_stack,
                        span,
                    )?;
                    flush_pending_defaults(
                        self.env,
                        self.worklist,
                        self.typed_funcs_by_id,
                        self.mono_stack,
                    )?;
                    let sig = self.env.functions[fid.0].clone();
                    let (_, checked_args, writebacks) =
                        self.resolve_overload_call(&[fid], args, &sig.name, span)?;
                    let call_expr = TypedExpr::new(
                        TypedExprKind::CallFunc {
                            func_id: fid.0 as u16,
                            args: checked_args,
                        },
                        sig.return_ty,
                        span,
                    );
                    return Ok(Some(self.wrap_call_with_writebacks(call_expr, writebacks)));
                }
                Ok(None)
            }
        }
    }

    pub(super) fn owner_type_name(&self, owner: MethodOwner) -> &str {
        match owner {
            MethodOwner::Class(cid) => &self.env.classes[cid.0].name,
            MethodOwner::Enum(eid) => &self.env.enums[eid.0].name,
        }
    }

    pub(super) fn is_blittable_or_primitive(&self, ty: &Type) -> bool {
        if ty.is_numeric() || *ty == Type::Bool {
            return true;
        }
        if let Type::Enum(eid) = ty {
            return self.env.enums[eid.0].underlying.is_some();
        }
        if let Type::Class(cid) = ty {
            let cls = &self.env.classes[cid.0];
            if cls.kind != ClassKind::Class {
                return cls.layout.as_ref().is_some_and(|l| {
                    matches!(l.kind, StructLayoutKind::C | StructLayoutKind::Packed)
                });
            }
        }
        false
    }

    pub(super) fn check_call(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        span: Span,
    ) -> Result<TypedExpr, Diagnostic> {
        match &callee.kind {
            // Explicit generic call: `Foo<int>(x)`, `App.Math.Identity<int>(x)`, `Type.Stat<T>(x)`, `obj.Map<string>(f)`
            ExprKind::TypeApply { target, type_args } => {
                match &target.kind {
                    ExprKind::Ident(name) => {
                        let scope = self.cur().scope.clone();
                        match resolve_func_target(
                            self.env,
                            std::slice::from_ref(name),
                            &scope,
                            span,
                        )? {
                            Some(ResolvedFuncTarget::Generic(cname)) if !self.is_shadowed(name) => {
                                return self.call_generic_func(&cname, Some(type_args), args, span);
                            }
                            Some(ResolvedFuncTarget::Concrete(_)) if !self.is_shadowed(name) => {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!("function '{}' is not generic", name),
                                    span,
                                ));
                            }
                            _ => {}
                        }
                        if !self.is_shadowed(name) {
                            if let Some(owner) = self.cur().current_owner {
                                if let Some(res) = self.call_static_method(
                                    owner,
                                    name,
                                    Some(type_args),
                                    args,
                                    span,
                                )? {
                                    return Ok(res);
                                }
                                let (this_expr, _) = self.resolve_this_expr(callee.span)?;
                                return self.call_method_on_receiver(
                                    this_expr,
                                    name,
                                    Some(type_args),
                                    args,
                                    span,
                                );
                            }
                        }
                        Err(Diagnostic::new(
                            "type",
                            format!("undefined generic function '{}'", name),
                            callee.span,
                        ))
                    }
                    ExprKind::Member { object, name } => {
                        if let ExprKind::Ident(ns) = &object.kind {
                            if ns == "Memory" && name == "FromBytes" && !self.is_shadowed("Memory")
                            {
                                let pos_args = self.extract_positional_args(args)?;
                                if type_args.len() != 1 {
                                    return Err(Diagnostic::new(
                                        "type",
                                        "Memory.FromBytes expects 1 type argument",
                                        span,
                                    ));
                                }
                                if pos_args.is_empty() || pos_args.len() > 2 {
                                    return Err(Diagnostic::new(
                                        "type",
                                        "Memory.FromBytes expects 1 or 2 arguments (bytes [, offset])",
                                        span,
                                    ));
                                }
                                let target_ty = self.resolve_value_type(&type_args[0], span)?;
                                if !self.is_blittable_or_primitive(&target_ty) {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!(
                                            "Memory.FromBytes<{}> only supports numeric primitives, 'bool', or [Layout(C)]/[Layout(Packed)] structs",
                                            self.fmt_ty(&target_ty)
                                        ),
                                        span,
                                    ));
                                }
                                let bytes_expr = self.check_expr_expect(
                                    &pos_args[0],
                                    &Type::SpanView {
                                        elem: Box::new(Type::Byte),
                                        readonly: true,
                                    },
                                )?;
                                let offset_expr = if pos_args.len() == 2 {
                                    self.check_expr_expect(&pos_args[1], &Type::Int)?
                                } else {
                                    TypedExpr::new(
                                        TypedExprKind::Num(NumVal::Int(0)),
                                        Type::Int,
                                        span,
                                    )
                                };
                                return Ok(TypedExpr::new(
                                    TypedExprKind::MemoryFromBytes {
                                        target_ty: target_ty.clone(),
                                        bytes: Box::new(bytes_expr),
                                        offset: Box::new(offset_expr),
                                    },
                                    target_ty,
                                    span,
                                ));
                            }
                        }
                        if let Some((prefix, ptargs)) = extract_path_and_type_args(object) {
                            if ptargs.is_empty() && !self.is_shadowed(&prefix[0]) {
                                let mut full_path = prefix;
                                full_path.push(name.clone());
                                let scope = self.cur().scope.clone();
                                match resolve_func_target(self.env, &full_path, &scope, span)? {
                                    Some(ResolvedFuncTarget::Generic(cname)) => {
                                        return self.call_generic_func(
                                            &cname,
                                            Some(type_args),
                                            args,
                                            span,
                                        );
                                    }
                                    Some(ResolvedFuncTarget::Concrete(_)) => {
                                        return Err(Diagnostic::new(
                                            "type",
                                            format!("function '{}' is not generic", name),
                                            span,
                                        ));
                                    }
                                    None => {}
                                }
                            }
                        }
                        if let Some(owner) = self.try_resolve_static_owner(object, callee.span)? {
                            flush_pending_defaults(
                                self.env,
                                self.worklist,
                                self.typed_funcs_by_id,
                                self.mono_stack,
                            )?;
                            if let Some(res) = self.call_static_method(
                                owner,
                                name,
                                Some(type_args),
                                args,
                                span,
                            )? {
                                return Ok(res);
                            }
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "type '{}' has no generic static method '{}'",
                                    self.owner_type_name(owner),
                                    name
                                ),
                                span,
                            ));
                        }
                        let recv = self.check_expr(object)?;
                        self.call_method_on_receiver(recv, name, Some(type_args), args, span)
                    }
                    _ => Err(Diagnostic::new(
                        "type",
                        "invalid generic call target",
                        callee.span,
                    )),
                }
            }
            ExprKind::Member { object, name } => {
                // `base.Method(args)`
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
                    let cands = self.env.classes[bcid.0]
                        .methods
                        .get(name)
                        .cloned()
                        .ok_or_else(|| {
                            Diagnostic::new(
                                "type",
                                format!(
                                    "base class '{}' has no method '{}'",
                                    self.env.classes[bcid.0].name, name
                                ),
                                span,
                            )
                        })?;
                    let (fid, checked_args, _, writebacks) =
                        self.resolve_class_method_overload(bcid, name, &cands, args, span)?;
                    let sig = self.env.functions[fid.0].clone();
                    let sig_key = MethodSigKey::from_params(name, &sig.params);
                    let base_cls = &self.env.classes[bcid.0];
                    let mmod = base_cls
                        .method_modifiers
                        .get(&sig_key)
                        .copied()
                        .unwrap_or(MethodModifier::Normal);
                    if mmod == MethodModifier::Abstract {
                        return Err(Diagnostic::new(
                            "type",
                            format!("cannot call abstract base method '{}.{}'", base_cls.name, name),
                            span,
                        ));
                    }
                    let call_expr = TypedExpr::new(
                        TypedExprKind::CallMethod {
                            receiver: Box::new(this_expr),
                            func_id: fid.0 as u16,
                            args: checked_args,
                        },
                        sig.return_ty,
                        span,
                    );
                    return Ok(self.wrap_call_with_writebacks(call_expr, writebacks));
                }

                // Reserved builtins, Enum constructors/statics, Static type methods, and namespaced function calls
                if let Some((path, targs)) = extract_path_and_type_args(object) {
                    if !self.is_shadowed(&path[0]) {
                        if path.len() == 1 && targs.is_empty() && is_reserved_namespace(&path[0]) {
                            return self.check_builtin_call(&path[0], name, args, span);
                        }
                        if let Some(eid) = self.try_resolve_enum(&path, targs, span)? {
                            let en = &self.env.enums[eid.0];
                            if let Some(&vidx) = en.variant_map.get(name) {
                                if en.underlying.is_some() {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!(
                                            "numeric enum member '{}.{}' cannot be invoked",
                                            en.name, name
                                        ),
                                        span,
                                    ));
                                }
                                let pos_args = self.extract_positional_args(args)?;
                                let field_types = en.variants[vidx].field_types.clone();
                                let ename = en.name.clone();
                                if field_types.len() != pos_args.len() {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!(
                                            "variant '{}.{}' expects {} argument(s), got {}",
                                            ename,
                                            name,
                                            field_types.len(),
                                            pos_args.len()
                                        ),
                                        span,
                                    ));
                                }
                                let mut checked_args = Vec::with_capacity(pos_args.len());
                                for (expected_ty, arg) in field_types.iter().zip(pos_args.iter()) {
                                    checked_args.push(self.check_expr_expect(arg, expected_ty)?);
                                }
                                return Ok(TypedExpr::new(
                                    TypedExprKind::MakeEnum {
                                        enum_id: eid.0 as u16,
                                        variant_idx: vidx as u16,
                                        args: checked_args,
                                    },
                                    Type::Enum(eid),
                                    span,
                                ));
                            }
                            if let Some(res) =
                                self.call_static_method(MethodOwner::Enum(eid), name, None, args, span)?
                            {
                                return Ok(res);
                            }
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "enum '{}' has no variant or static method '{}'",
                                    self.env.enums[eid.0].name, name
                                ),
                                span,
                            ));
                        }
                        if let Some(owner) = self.try_resolve_static_owner(object, callee.span)? {
                            flush_pending_defaults(
                                self.env,
                                self.worklist,
                                self.typed_funcs_by_id,
                                self.mono_stack,
                            )?;
                            if let Some(res) = self.call_static_method(owner, name, None, args, span)?
                            {
                                return Ok(res);
                            }
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "type '{}' has no static method '{}'",
                                    self.owner_type_name(owner),
                                    name
                                ),
                                span,
                            ));
                        }
                        if targs.is_empty() {
                            let mut full_path = path;
                            full_path.push(name.clone());
                            let scope = self.cur().scope.clone();
                            match resolve_func_target(self.env, &full_path, &scope, span)? {
                                Some(ResolvedFuncTarget::Concrete(fids)) => {
                                    let (fid, checked_args, writebacks, variadic_sig_id) =
                                        self.resolve_overload_or_variadic_call(&fids, args, name, span)?;
                                    let return_ty = self.env.functions[fid.0].return_ty.clone();
                                    let call_expr = self.build_call_or_extern_expr(
                                        fid,
                                        variadic_sig_id,
                                        checked_args,
                                        return_ty,
                                        span,
                                    );
                                    return Ok(self.wrap_call_with_writebacks(call_expr, writebacks));
                                }
                                Some(ResolvedFuncTarget::Generic(cname)) => {
                                    return self.call_generic_func(&cname, None, args, span);
                                }
                                None => {}
                            }
                        }
                    }
                }

                let checked_recv = self.check_expr(object)?;
                self.call_method_on_receiver(checked_recv, name, None, args, span)
            }
            ExprKind::Ident(name) => {
                // If variable/field/upvalue/global is of Type::Func, invoke as closure!
                if self.is_shadowed(name) {
                    let checked_callee = self.check_expr(callee)?;
                    return self.call_closure_value(checked_callee, args, span, Some(name));
                }

                // Implicit same-type static and/or instance method call
                match self.cur().current_owner {
                    Some(MethodOwner::Class(cid)) => {
                        let static_cands = self.env.classes[cid.0]
                            .static_methods
                            .get(name)
                            .cloned()
                            .unwrap_or_default();
                        let inst_cands = self.env.classes[cid.0]
                            .methods
                            .get(name)
                            .cloned()
                            .unwrap_or_default();
                        if !static_cands.is_empty() || !inst_cands.is_empty() {
                            let cls_name = self.env.classes[cid.0].name.clone();
                            let mut combined: Vec<FuncId> = Vec::new();
                            let mut accessible: Vec<FuncId> = Vec::new();
                            for fid in &static_cands {
                                let sig = &self.env.functions[fid.0];
                                let ocid = match sig.owner {
                                    Some(MethodOwner::Class(o)) => o,
                                    _ => cid,
                                };
                                combined.push(*fid);
                                if self.can_access_class_member(ocid, sig.visibility) {
                                    accessible.push(*fid);
                                }
                            }
                            for fid in &inst_cands {
                                let sig = &self.env.functions[fid.0];
                                let sig_key = MethodSigKey::from_params(name, &sig.params);
                                let ocid = self.env.classes[cid.0].method_owners[&sig_key];
                                combined.push(*fid);
                                if self.can_access_class_member(ocid, sig.visibility) {
                                    accessible.push(*fid);
                                }
                            }
                            let label = format!("{}.{}", cls_name, name);
                            let cands = if accessible.is_empty() {
                                &combined
                            } else {
                                &accessible
                            };
                            let (fid, checked_args, writebacks, variadic_sig_id) =
                                match self.resolve_overload_or_variadic_call(cands, args, &label, span) {
                                    Ok(res) => res,
                                    Err(err)
                                        if !accessible.is_empty()
                                            && accessible.len() < combined.len() =>
                                    {
                                        if self
                                            .resolve_overload_or_variadic_call(
                                                &combined, args, &label, span,
                                            )
                                            .is_ok()
                                        {
                                            return Err(Diagnostic::new(
                                                "type",
                                                format!("method '{}' is not accessible", name),
                                                callee.span,
                                            ));
                                        }
                                        return Err(err);
                                    }
                                    Err(err) => return Err(err),
                                };
                            let sig = self.env.functions[fid.0].clone();
                            if sig.is_static {
                                let ocid = match sig.owner {
                                    Some(MethodOwner::Class(o)) => o,
                                    _ => cid,
                                };
                                if !self.can_access_class_member(ocid, sig.visibility) {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!("method '{}' is not accessible", name),
                                        callee.span,
                                    ));
                                }
                                let call_expr = self.build_call_or_extern_expr(
                                    fid,
                                    variadic_sig_id,
                                    checked_args,
                                    sig.return_ty,
                                    span,
                                );
                                return Ok(self.wrap_call_with_writebacks(call_expr, writebacks));
                            } else {
                                let sig_key = MethodSigKey::from_params(name, &sig.params);
                                let ocid = self.env.classes[cid.0].method_owners[&sig_key];
                                if !self.can_access_class_member(ocid, sig.visibility) {
                                    return Err(Diagnostic::new(
                                        "type",
                                        format!("method '{}' is not accessible", name),
                                        callee.span,
                                    ));
                                }
                                let (this_expr, _) = self.resolve_this_expr(callee.span)?;
                                let vtable_slot =
                                    self.env.classes[cid.0].vtable_slots.get(&sig_key).copied();
                                let kind = if let Some(slot) = vtable_slot {
                                    TypedExprKind::CallVirtual {
                                        receiver: Box::new(this_expr),
                                        vtable_slot: slot as u16,
                                        args: checked_args,
                                    }
                                } else {
                                    TypedExprKind::CallMethod {
                                        receiver: Box::new(this_expr),
                                        func_id: fid.0 as u16,
                                        args: checked_args,
                                    }
                                };
                                return Ok(self.wrap_call_with_writebacks(
                                    TypedExpr::new(kind, sig.return_ty, span),
                                    writebacks,
                                ));
                            }
                        }
                        if self.env.classes[cid.0]
                            .generic_static_methods
                            .contains_key(name)
                        {
                            return self
                                .call_static_method(
                                    MethodOwner::Class(cid),
                                    name,
                                    None,
                                    args,
                                    span,
                                )
                                .map(|o| o.expect("generic static method"));
                        }
                        if let Some(gtpl) =
                            self.env.classes[cid.0].generic_methods.get(name).cloned()
                        {
                            let (this_expr, _) = self.resolve_this_expr(callee.span)?;
                            return self.call_generic_method(
                                this_expr,
                                MethodOwner::Class(cid),
                                name,
                                gtpl,
                                None,
                                args,
                                span,
                            );
                        }
                    }
                    Some(MethodOwner::Enum(eid)) => {
                        let static_cands = self.env.enums[eid.0]
                            .static_methods
                            .get(name)
                            .cloned()
                            .unwrap_or_default();
                        let inst_cands = self.env.enums[eid.0]
                            .methods
                            .get(name)
                            .cloned()
                            .unwrap_or_default();
                        if !static_cands.is_empty() || !inst_cands.is_empty() {
                            let en_name = self.env.enums[eid.0].name.clone();
                            let mut combined = static_cands;
                            combined.extend(inst_cands);
                            let label = format!("{}.{}", en_name, name);
                            let (fid, checked_args, writebacks) =
                                self.resolve_overload_call(&combined, args, &label, span)?;
                            let sig = self.env.functions[fid.0].clone();
                            if sig.is_static {
                                let call_expr = TypedExpr::new(
                                    TypedExprKind::CallFunc {
                                        func_id: fid.0 as u16,
                                        args: checked_args,
                                    },
                                    sig.return_ty,
                                    span,
                                );
                                return Ok(self.wrap_call_with_writebacks(call_expr, writebacks));
                            } else {
                                let (this_expr, _) = self.resolve_this_expr(callee.span)?;
                                let call_expr = TypedExpr::new(
                                    TypedExprKind::CallMethod {
                                        receiver: Box::new(this_expr),
                                        func_id: fid.0 as u16,
                                        args: checked_args,
                                    },
                                    sig.return_ty,
                                    span,
                                );
                                return Ok(self.wrap_call_with_writebacks(call_expr, writebacks));
                            }
                        }
                        if self.env.enums[eid.0]
                            .generic_static_methods
                            .contains_key(name)
                        {
                            return self
                                .call_static_method(
                                    MethodOwner::Enum(eid),
                                    name,
                                    None,
                                    args,
                                    span,
                                )
                                .map(|o| o.expect("generic static method"));
                        }
                        if let Some(gtpl) =
                            self.env.enums[eid.0].generic_methods.get(name).cloned()
                        {
                            let (this_expr, _) = self.resolve_this_expr(callee.span)?;
                            return self.call_generic_method(
                                this_expr,
                                MethodOwner::Enum(eid),
                                name,
                                gtpl,
                                None,
                                args,
                                span,
                            );
                        }
                    }
                    None => {}
                }

                let scope = self.cur().scope.clone();
                match resolve_func_target(self.env, std::slice::from_ref(name), &scope, span)? {
                    Some(ResolvedFuncTarget::Concrete(fids)) => {
                        let (fid, checked_args, writebacks, variadic_sig_id) =
                            self.resolve_overload_or_variadic_call(&fids, args, name, span)?;
                        let return_ty = self.env.functions[fid.0].return_ty.clone();
                        let call_expr = self.build_call_or_extern_expr(
                            fid,
                            variadic_sig_id,
                            checked_args,
                            return_ty,
                            span,
                        );
                        Ok(self.wrap_call_with_writebacks(call_expr, writebacks))
                    }
                    Some(ResolvedFuncTarget::Generic(cname)) => {
                        self.call_generic_func(&cname, None, args, span)
                    }
                    None => Err(Diagnostic::new(
                        "type",
                        format!("undefined function '{}'", name),
                        callee.span,
                    )),
                }
            }
            _ => {
                let checked_callee = self.check_expr(callee)?;
                self.call_closure_value(checked_callee, args, span, None)
            }
        }
    }

    pub(super) fn call_closure_value(
        &mut self,
        checked_callee: TypedExpr,
        raw_args: &[CallArg],
        span: Span,
        var_name: Option<&str>,
    ) -> Result<TypedExpr, Diagnostic> {
        let pos_args = self.extract_positional_args(raw_args)?;
        let args = pos_args.as_slice();
        let Type::Func { params, return_ty } = &checked_callee.ty else {
            let msg = if let Some(n) = var_name {
                format!(
                    "'{}' is a variable of type '{}', not a callable function",
                    n,
                    self.fmt_ty(&checked_callee.ty)
                )
            } else {
                format!("expression of type '{}' is not callable", self.fmt_ty(&checked_callee.ty))
            };
            return Err(Diagnostic::new("type", msg, checked_callee.span));
        };
        let named_params: Vec<(String, Type)> = params
            .iter()
            .enumerate()
            .map(|(i, t)| (format!("arg{}", i), t.clone()))
            .collect();
        let ret = (**return_ty).clone();
        let label = var_name.unwrap_or("closure");
        let checked_args = self.check_call_args(&named_params, args, label, span)?;
        Ok(TypedExpr::new(
            TypedExprKind::CallClosure {
                callee: Box::new(checked_callee),
                args: checked_args,
            },
            ret,
            span,
        ))
    }

    pub(super) fn check_call_args(
        &mut self,
        params: &[(String, Type)],
        args: &[Expr],
        callee_name: &str,
        span: Span,
    ) -> Result<Vec<TypedExpr>, Diagnostic> {
        if params.len() != args.len() {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "'{}' expects {} argument(s), got {}",
                    callee_name,
                    params.len(),
                    args.len()
                ),
                span,
            ));
        }
        let mut out = Vec::with_capacity(args.len());
        for ((_, expected_ty), arg) in params.iter().zip(args.iter()) {
            out.push(self.check_expr_expect(arg, expected_ty)?);
        }
        Ok(out)
    }

    pub(super) fn extract_positional_args(&self, args: &[CallArg]) -> Result<Vec<Expr>, Diagnostic> {
        let mut out = Vec::with_capacity(args.len());
        for arg in args {
            if arg.pass_mode != ParamPassMode::Value || arg.out_decl.is_some() {
                return Err(Diagnostic::new(
                    "type",
                    "cannot pass argument with 'ref', 'in', or 'out' modifier to this method",
                    arg.span,
                ));
            }
            if let Some(ref name) = arg.name {
                return Err(Diagnostic::new(
                    "type",
                    format!("named argument '{}:' is not supported on this call", name),
                    arg.span,
                ));
            }
            out.push(arg.value.clone());
        }
        Ok(out)
    }

    pub(super) fn validate_call_arg_syntax(&self, args: &[CallArg]) -> Result<(), Diagnostic> {
        let mut seen_named = false;
        let mut used_names = HashSet::new();
        for arg in args {
            if let Some(ref name) = arg.name {
                seen_named = true;
                if !used_names.insert(name.as_str()) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("duplicate named argument '{}'", name),
                        arg.span,
                    ));
                }
            } else if seen_named {
                return Err(Diagnostic::new(
                    "type",
                    "positional argument cannot follow a named argument",
                    arg.span,
                ));
            }
        }
        Ok(())
    }

    pub(super) fn default_or_null_cell_init(&self, ty: &Type, span: Span) -> Result<TypedExpr, Diagnostic> {
        if ty.requires_explicit_init(&self.env.classes, &self.env.enums) {
            Ok(TypedExpr::new(TypedExprKind::Null, ty.clone(), span))
        } else {
            self.build_default_expr(ty, span)
        }
    }

    pub(super) fn probe_byref_arg_type(&mut self, arg: &CallArg) -> Result<Option<Type>, Diagnostic> {
        if let Some(ref od) = arg.out_decl {
            return match &od.ty {
                Some(te) => Ok(Some(self.resolve_value_type(te, od.span)?)),
                None => Ok(None),
            };
        }
        let is_out = arg.pass_mode == ParamPassMode::Out;
        let (_, target_ty, is_weak) = self.resolve_target(&arg.value, is_out).map_err(|e| {
            if e.message.contains("const'/'readonly")
                || e.message.contains("cannot modify readonly 'in'")
                || e.message.contains("cannot mutate 'this'")
                || e.message.contains("cannot capture 'ref', 'in', or 'out'")
                || e.message.contains("use of unassigned 'out' parameter")
                || e.message.contains("ReadOnlySpan")
            {
                e
            } else {
                Diagnostic::new(
                    "type",
                    "a property, indexer, read-only variable, or non-lvalue expression cannot be passed as a 'ref' or 'out' argument",
                    arg.span,
                )
            }
        })?;
        if is_weak {
            return Err(Diagnostic::new(
                "type",
                "cannot pass a 'weak' variable or field as 'ref' or 'out'",
                arg.span,
            ));
        }
        Ok(Some(target_ty))
    }

    pub(super) fn prepare_byref_arg(
        &mut self,
        arg: &CallArg,
        mode: ParamPassMode,
        expected_ty: &Type,
    ) -> Result<(TypedExpr, Option<RefWriteback>), Diagnostic> {
        match mode {
            ParamPassMode::Ref => {
                if arg.pass_mode != ParamPassMode::Ref || arg.out_decl.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        "argument must be passed with 'ref'",
                        arg.span,
                    ));
                }
            }
            ParamPassMode::Out => {
                if arg.pass_mode != ParamPassMode::Out {
                    return Err(Diagnostic::new(
                        "type",
                        "argument must be passed with 'out'",
                        arg.span,
                    ));
                }
            }
            _ => unreachable!("prepare_byref_arg only handles Ref and Out"),
        }

        if let Some(ref od) = arg.out_decl {
            let Some(ref vname) = od.name else {
                let init_val = self.default_or_null_cell_init(expected_ty, arg.span)?;
                return Ok((
                    TypedExpr::new(
                        TypedExprKind::MakeCell(Box::new(init_val)),
                        expected_ty.clone(),
                        arg.span,
                    ),
                    None,
                ));
            };
            if let Some(ref te) = od.ty {
                let decl_ty = self.resolve_value_type(te, od.span)?;
                if decl_ty != *expected_ty {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "cannot pass 'out {}' for parameter of type 'out {}'",
                            self.fmt_ty(&decl_ty),
                            self.fmt_ty(expected_ty)
                        ),
                        od.span,
                    ));
                }
            }
            let is_weak = matches!(expected_ty, Type::Weak(_));
            if self.cur().is_top_level && self.cur().scopes.len() == self.cur().top_using_depth {
                if self.env.global_map.contains_key(vname)
                    || self.env.func_map.contains_key(vname)
                    || self.env.class_map.contains_key(vname)
                    || self.env.enum_map.contains_key(vname)
                    || self.env.interface_map.contains_key(vname)
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!("global '{}' is already defined", vname),
                        od.span,
                    ));
                }
                let gid = GlobalId(self.env.globals.len());
                self.env.globals.push(GlobalInfo {
                    id: gid,
                    name: vname.clone(),
                    ty: expected_ty.clone(),
                    is_const: false,
                    is_weak,
                    mutated: true,
                });
                self.env.global_map.insert(vname.clone(), gid);
                let init_val = self.default_or_null_cell_init(expected_ty, arg.span)?;
                self.cur_mut().pending_out_decls.push(TypedStmt::GlobalDecl {
                    slot: gid.0 as u16,
                    ty: expected_ty.clone(),
                    is_const: false,
                    is_weak,
                    effectively_immutable: false,
                    init: None,
                });
                let cell_name = format!("$out_cell_{}", self.next_temp_id());
                let setup_stmts = vec![TypedStmt::LocalDecl {
                    name: cell_name.clone(),
                    ty: expected_ty.clone(),
                    is_const: false,
                    is_weak: false,
                    effectively_immutable: false,
                    init: Some(TypedExpr::new(
                        TypedExprKind::MakeCell(Box::new(init_val)),
                        expected_ty.clone(),
                        arg.span,
                    )),
                }];
                let deref = TypedExpr::new(
                    TypedExprKind::DerefCell(Box::new(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: cell_name.clone(),
                            is_weak: false,
                        },
                        expected_ty.clone(),
                        arg.span,
                    ))),
                    expected_ty.clone(),
                    arg.span,
                );
                let finally_stmts = vec![TypedStmt::ExprStmt(TypedExpr::new(
                    TypedExprKind::Assign {
                        target: TypedTarget::Global(gid.0 as u16),
                        op: AssignOp::Assign,
                        value: Box::new(deref),
                        compound_op: None,
                        is_weak_target: is_weak,
                    },
                    expected_ty.clone(),
                    arg.span,
                ))];
                return Ok((
                    TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: cell_name,
                            is_weak: false,
                        },
                        expected_ty.clone(),
                        arg.span,
                    ),
                    Some(RefWriteback {
                        setup_stmts,
                        finally_stmts,
                        span: arg.span,
                    }),
                ));
            } else {
                self.declare_local(vname.clone(), expected_ty.clone(), false, is_weak, od.span)?;
                self.mark_local_mutated(vname);
                self.cur_mut().captured_locals.insert(vname.clone());
                self.cur_mut().pending_out_decls.push(TypedStmt::LocalDecl {
                    name: vname.clone(),
                    ty: expected_ty.clone(),
                    is_const: false,
                    is_weak,
                    effectively_immutable: false,
                    init: None,
                });
                return Ok((
                    TypedExpr::new(
                        TypedExprKind::LocalCell(vname.clone()),
                        expected_ty.clone(),
                        arg.span,
                    ),
                    None,
                ));
            }
        }

        let is_out = mode == ParamPassMode::Out;
        let (typed_target, target_ty, is_weak) =
            self.resolve_target(&arg.value, is_out).map_err(|e| {
                if e.message.contains("const'/'readonly")
                    || e.message.contains("cannot modify readonly 'in'")
                    || e.message.contains("cannot mutate 'this'")
                    || e.message.contains("cannot capture 'ref', 'in', or 'out'")
                    || e.message.contains("use of unassigned 'out' parameter")
                    || e.message.contains("ReadOnlySpan")
                {
                    e
                } else {
                    Diagnostic::new(
                        "type",
                        "a property, indexer, read-only variable, or non-lvalue expression cannot be passed as a 'ref' or 'out' argument",
                        arg.span,
                    )
                }
            })?;
        if is_weak {
            return Err(Diagnostic::new(
                "type",
                "cannot pass a 'weak' variable or field as 'ref' or 'out'",
                arg.span,
            ));
        }
        if target_ty != *expected_ty {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "argument type '{}' does not match '{} {}' parameter",
                    self.fmt_ty(&target_ty),
                    if is_out { "out" } else { "ref" },
                    self.fmt_ty(expected_ty)
                ),
                arg.span,
            ));
        }

        match typed_target {
            TypedTarget::Local(name) => {
                self.cur_mut().captured_locals.insert(name.clone());
                if is_out {
                    self.mark_out_assigned(&name);
                }
                Ok((
                    TypedExpr::new(
                        TypedExprKind::LocalCell(name),
                        expected_ty.clone(),
                        arg.span,
                    ),
                    None,
                ))
            }
            TypedTarget::Upvalue(idx) => Ok((
                TypedExpr::new(
                    TypedExprKind::UpvalueCell(idx),
                    expected_ty.clone(),
                    arg.span,
                ),
                None,
            )),
            other_target => {
                let (mut setup_stmts, clean_target) =
                    self.hoist_target_subexprs(other_target, arg.span);
                let init_val = if is_out {
                    self.default_or_null_cell_init(expected_ty, arg.span)?
                } else {
                    self.build_target_read_expr(&clean_target, expected_ty, arg.span)
                };
                let cell_name = format!("$ref_cell_{}", self.next_temp_id());
                setup_stmts.push(TypedStmt::LocalDecl {
                    name: cell_name.clone(),
                    ty: expected_ty.clone(),
                    is_const: false,
                    is_weak: false,
                    effectively_immutable: false,
                    init: Some(TypedExpr::new(
                        TypedExprKind::MakeCell(Box::new(init_val)),
                        expected_ty.clone(),
                        arg.span,
                    )),
                });
                let deref = TypedExpr::new(
                    TypedExprKind::DerefCell(Box::new(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: cell_name.clone(),
                            is_weak: false,
                        },
                        expected_ty.clone(),
                        arg.span,
                    ))),
                    expected_ty.clone(),
                    arg.span,
                );
                let finally_stmts = vec![TypedStmt::ExprStmt(TypedExpr::new(
                    TypedExprKind::Assign {
                        target: clean_target,
                        op: AssignOp::Assign,
                        value: Box::new(deref),
                        compound_op: None,
                        is_weak_target: false,
                    },
                    expected_ty.clone(),
                    arg.span,
                ))];
                Ok((
                    TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: cell_name,
                            is_weak: false,
                        },
                        expected_ty.clone(),
                        arg.span,
                    ),
                    Some(RefWriteback {
                        setup_stmts,
                        finally_stmts,
                        span: arg.span,
                    }),
                ))
            }
        }
    }

    pub(super) fn wrap_call_with_writebacks(
        &mut self,
        call_expr: TypedExpr,
        writebacks: Vec<RefWriteback>,
    ) -> TypedExpr {
        if writebacks.is_empty() {
            return call_expr;
        }
        let span = call_expr.span;
        let ret_ty = call_expr.ty.clone();
        let mut setup_stmts = Vec::new();
        let mut finally_stmts = Vec::new();
        for wb in writebacks {
            let _ = wb.span;
            setup_stmts.extend(wb.setup_stmts);
            finally_stmts.extend(wb.finally_stmts);
        }
        if ret_ty == Type::Void {
            setup_stmts.push(TypedStmt::Try {
                try_block: vec![TypedStmt::ExprStmt(call_expr)],
                catch_var: None,
                catch_class_id: None,
                catch_block: None,
                finally_block: Some(finally_stmts),
            });
            TypedExpr::new(
                TypedExprKind::BlockExpr {
                    stmts: setup_stmts,
                    tail: Box::new(TypedExpr::new(TypedExprKind::Null, Type::Void, span)),
                },
                Type::Void,
                span,
            )
        } else {
            let res_name = format!("$ref_res_{}", self.next_temp_id());
            setup_stmts.push(TypedStmt::LocalDecl {
                name: res_name.clone(),
                ty: ret_ty.clone(),
                is_const: false,
                is_weak: false,
                effectively_immutable: false,
                init: None,
            });
            setup_stmts.push(TypedStmt::Try {
                try_block: vec![TypedStmt::ExprStmt(TypedExpr::new(
                    TypedExprKind::Assign {
                        target: TypedTarget::Local(res_name.clone()),
                        op: AssignOp::Assign,
                        value: Box::new(call_expr),
                        compound_op: None,
                        is_weak_target: false,
                    },
                    ret_ty.clone(),
                    span,
                ))],
                catch_var: None,
                catch_class_id: None,
                catch_block: None,
                finally_block: Some(finally_stmts),
            });
            TypedExpr::new(
                TypedExprKind::BlockExpr {
                    stmts: setup_stmts,
                    tail: Box::new(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: res_name,
                            is_weak: false,
                        },
                        ret_ty.clone(),
                        span,
                    )),
                },
                ret_ty,
                span,
            )
        }
    }

    pub(super) fn is_shadowed_by_value_binding(&self, name: &str) -> bool {
        if self.lookup_local_declared(name).is_some()
            || self.cur().capture_map.contains_key(name)
            || self.has_outer_local(name)
        {
            return true;
        }
        if let Some(cid) = self.current_class_id() {
            let cls = &self.env.classes[cid.0];
            if cls.field_map.contains_key(name)
                || cls.static_field_map.contains_key(name)
                || cls.properties.contains_key(name)
            {
                return true;
            }
        }
        resolve_global_target(self.env, name, &self.cur().scope).is_some()
    }

    pub(super) fn try_resolve_method_group_arg(&mut self, expr: &Expr) -> Result<Option<Vec<FuncId>>, Diagnostic> {
        match &expr.kind {
            ExprKind::Ident(fname) => {
                if self.is_shadowed_by_value_binding(fname) {
                    return Ok(None);
                }
                let scope = self.cur().scope.clone();
                if let Some(ResolvedFuncTarget::Concrete(fids)) =
                    resolve_func_target(self.env, std::slice::from_ref(fname), &scope, expr.span)?
                {
                    if fids.len() > 1 {
                        return Ok(Some(fids));
                    }
                }
                Ok(None)
            }
            ExprKind::Member { .. } => {
                if let Some((path, targs)) = extract_path_and_type_args(expr) {
                    if targs.is_empty() && !self.is_shadowed(&path[0]) {
                        if path.len() >= 2 {
                            let prefix = &path[..path.len() - 1];
                            if self.try_resolve_enum(prefix, &[], expr.span)?.is_some() {
                                return Ok(None);
                            }
                        }
                        let scope = self.cur().scope.clone();
                        if let Some(ResolvedFuncTarget::Concrete(fids)) =
                            resolve_func_target(self.env, &path, &scope, expr.span)?
                        {
                            if fids.len() > 1 {
                                return Ok(Some(fids));
                            }
                        }
                    }
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn inheritance_distance(&self, from: &Type, to: &Type) -> Option<u32> {
        if from == to || *from == Type::Never {
            return Some(0);
        }
        match (from, to) {
            (Type::Nullable(a), Type::Nullable(b)) => self.inheritance_distance(a, b),
            (inner, Type::Nullable(b)) => {
                if *inner == Type::Null {
                    Some(0)
                } else {
                    self.inheritance_distance(inner, b).map(|d| d + 2)
                }
            }
            (Type::Class(sub), Type::Class(base)) => {
                if !self.env.is_subclass_of(*sub, *base) {
                    return None;
                }
                let mut steps = 0u32;
                let mut cur = Some(*sub);
                while let Some(c) = cur {
                    if c == *base {
                        return Some(steps * 4);
                    }
                    steps += 1;
                    cur = self.env.classes[c.0].base_class;
                }
                None
            }
            (Type::Weak(a), Type::Weak(b)) => self.inheritance_distance(a, b),
            (
                Type::SpanView {
                    elem: a,
                    readonly: false,
                },
                Type::SpanView {
                    elem: b,
                    readonly: true,
                },
            ) if a == b => Some(10),
            (from_ty, Type::Interface(_)) if self.env.is_assignable_subtype(from_ty, to) => {
                Some(200)
            }
            (from_ty, _) if self.env.is_assignable_subtype(from_ty, to) => Some(200),
            _ => None,
        }
    }

    pub(super) fn array_lit_can_convert(&self, els: &[Expr], expected_elem: &Type) -> Option<u32> {
        let mut worst = 0u32;
        for el in els {
            if let Some(nk) = expected_elem.unwrap_nullable().unwrap_or(expected_elem).num_kind() {
                if Self::is_unsuffixed_int_literal(el) || matches!(el.kind, ExprKind::Float(_, FloatSuffix::None)) {
                    if self.try_check_literal_for_num(el, nk).ok().flatten().is_some() {
                        worst = worst.max(1);
                        continue;
                    }
                }
            }
            if let ExprKind::ArrayLit(nested) = &el.kind {
                if let Type::Array(nested_exp) = expected_elem.unwrap_nullable().unwrap_or(expected_elem) {
                    let sub = self.array_lit_can_convert(nested, nested_exp)?;
                    worst = worst.max(sub);
                    continue;
                }
            }
            return None;
        }
        Some(worst)
    }

    pub(super) fn score_prechecked_arg(
        &self,
        raw: &Expr,
        typed_opt: Option<&TypedExpr>,
        lambda_info: Option<(usize, &[Option<Type>])>,
        is_empty_array: bool,
        method_group: Option<&[FuncId]>,
        expected: &Type,
    ) -> Option<u32> {
        let unwrapped = expected.unwrap_nullable().unwrap_or(expected);
        if let Some((arity, exp_param_tys)) = lambda_info {
            let Type::Func { params: ep, .. } = unwrapped else {
                return None;
            };
            if ep.len() != arity {
                return None;
            }
            for (opt_t, e_t) in exp_param_tys.iter().zip(ep.iter()) {
                if let Some(t) = opt_t {
                    if t != e_t {
                        return None;
                    }
                }
            }
            return Some(if matches!(expected, Type::Nullable(_)) { 2 } else { 0 });
        }
        if is_empty_array {
            return match unwrapped {
                Type::Array(_) => Some(if matches!(expected, Type::Nullable(_)) { 2 } else { 0 }),
                Type::SpanView { readonly, .. } => Some(if *readonly { 25 } else { 20 }),
                _ => None,
            };
        }
        if let Some(fids) = method_group {
            let Type::Func { params: ep, return_ty: er } = unwrapped else {
                return None;
            };
            let matching = fids
                .iter()
                .filter(|&&fid| {
                    let s = &self.env.functions[fid.0];
                    s.return_ty == **er
                        && s.params.len() == ep.len()
                        && s.params.iter().zip(ep.iter()).all(|(p, t)| &p.ty == t)
                })
                .count();
            return if matching == 1 {
                Some(if matches!(expected, Type::Nullable(_)) { 2 } else { 0 })
            } else {
                None
            };
        }

        let typed = typed_opt?;
        if typed.ty == *expected || typed.ty == Type::Never {
            return Some(0);
        }
        if let Some(target_nk) = unwrapped.num_kind() {
            let is_unsuffixed_num = Self::is_unsuffixed_int_literal(raw)
                || matches!(raw.kind, ExprKind::Float(_, FloatSuffix::None))
                || matches!(
                    &raw.kind,
                    ExprKind::Unary { op: UnaryOp::Neg | UnaryOp::Plus, expr }
                        if matches!(expr.kind, ExprKind::Float(_, FloatSuffix::None))
                );
            if is_unsuffixed_num {
                if self.try_check_literal_for_num(raw, target_nk).ok().flatten().is_some() {
                    let base = if matches!(expected, Type::Nullable(_)) { 2 } else { 1 };
                    return Some(base);
                }
            }
        }
        if let Some(dist) = self.inheritance_distance(&typed.ty, expected) {
            return Some(if dist == 0 { 0 } else { 10 + dist });
        }
        if let (Some(from_nk), Some(to_nk)) = (typed.ty.num_kind(), unwrapped.num_kind()) {
            if from_nk.can_implicitly_widen_to(to_nk) {
                return Some(if matches!(expected, Type::Nullable(_)) { 104 } else { 100 });
            }
        }
        if let (Type::Array(from_e), Type::SpanView { elem: to_e, readonly }) =
            (&typed.ty, unwrapped)
        {
            if from_e == to_e {
                return Some(if *readonly { 25 } else { 20 });
            }
        }
        if let (ExprKind::ArrayLit(els), Type::Array(exp_elem)) = (&raw.kind, unwrapped) {
            if let Some(r) = self.array_lit_can_convert(els, exp_elem) {
                return Some(50 + r);
            }
        }
        if let (ExprKind::ArrayLit(els), Type::SpanView { elem: exp_elem, readonly }) =
            (&raw.kind, unwrapped)
        {
            if let Some(r) = self.array_lit_can_convert(els, exp_elem) {
                return Some(60 + if *readonly { 5 } else { 0 } + r);
            }
        }
        None
    }

    pub(super) fn try_bind_overload_params(
        params: &[ParamInfo],
        defaults: Option<&[Option<TypedExpr>]>,
        args: &[CallArg],
        expand_params: bool,
    ) -> Result<(Vec<Option<usize>>, Vec<usize>, usize), String> {
        let n = params.len();
        if expand_params {
            if n == 0 || !params[n - 1].is_params {
                return Err("not a params candidate".to_string());
            }
            if args
                .iter()
                .any(|a| a.name.as_deref() == Some(params[n - 1].name.as_str()))
            {
                return Err("cannot expand named params argument".to_string());
            }
        }
        let fixed_count = if expand_params { n - 1 } else { n };
        let mut assigned: Vec<Option<usize>> = vec![None; n];
        let mut expanded_indices: Vec<usize> = Vec::new();
        for (aidx, arg) in args.iter().enumerate() {
            if let Some(ref aname) = arg.name {
                let mut found = None;
                for (i, p) in params.iter().take(fixed_count).enumerate() {
                    if &p.name == aname {
                        found = Some(i);
                        break;
                    }
                }
                let Some(slot) = found else {
                    return Err(format!("parameter '{}' does not exist", aname));
                };
                if assigned[slot].is_some() {
                    return Err(format!("parameter '{}' specified more than once", aname));
                }
                assigned[slot] = Some(aidx);
            } else if aidx < fixed_count {
                if assigned[aidx].is_some() {
                    return Err(format!(
                        "parameter '{}' specified more than once",
                        params[aidx].name
                    ));
                }
                assigned[aidx] = Some(aidx);
            } else if expand_params {
                expanded_indices.push(aidx);
            } else {
                return Err("too many arguments".to_string());
            }
        }
        let mut omitted_defaults = 0usize;
        for (i, slot) in assigned.iter().take(fixed_count).enumerate() {
            if slot.is_none() {
                let has_def = params[i].has_default
                    && defaults
                        .and_then(|d| d.get(i))
                        .and_then(|o| o.as_ref())
                        .is_some();
                if !has_def {
                    return Err(format!("missing argument for parameter '{}'", params[i].name));
                }
                omitted_defaults += 1;
            }
        }
        Ok((assigned, expanded_indices, omitted_defaults))
    }

    pub(super) fn resolve_candidate_list(
        &mut self,
        candidate_params: &[Vec<ParamInfo>],
        candidate_defaults: &[Option<&[Option<TypedExpr>]>],
        args: &[CallArg],
        callee_name: &str,
        span: Span,
    ) -> Result<(usize, Vec<TypedExpr>, Vec<RefWriteback>), Diagnostic> {
        self.validate_call_arg_syntax(args)?;
        if candidate_params.is_empty() {
            return Err(Diagnostic::new(
                "type",
                format!("no overload of '{}' exists", callee_name),
                span,
            ));
        }

        // Fast-path single candidate error diagnostics so existing callers keep clear messages
        enum PreArg<'x> {
            Lambda(&'x Expr, usize, Vec<Option<Type>>),
            EmptyArray(&'x Expr),
            MethodGroup(&'x Expr, Vec<FuncId>),
            ByRef(Option<Type>),
            Expr(&'x Expr, TypedExpr),
        }
        let mut pre_args: Vec<PreArg<'_>> = Vec::with_capacity(args.len());
        for arg in args {
            if matches!(arg.pass_mode, ParamPassMode::Ref | ParamPassMode::Out)
                || arg.out_decl.is_some()
            {
                let ty_opt = self.probe_byref_arg_type(arg)?;
                pre_args.push(PreArg::ByRef(ty_opt));
            } else {
                match &arg.value.kind {
                    ExprKind::Lambda { params, .. } => {
                        let mut expl = Vec::with_capacity(params.len());
                        for lp in params {
                            expl.push(match &lp.ty {
                                Some(te) => Some(self.resolve_value_type(te, lp.span)?),
                                None => None,
                            });
                        }
                        pre_args.push(PreArg::Lambda(&arg.value, params.len(), expl));
                    }
                    ExprKind::ArrayLit(els) if els.is_empty() => {
                        pre_args.push(PreArg::EmptyArray(&arg.value));
                    }
                    _ => {
                        if let Some(mg) = self.try_resolve_method_group_arg(&arg.value)? {
                            pre_args.push(PreArg::MethodGroup(&arg.value, mg));
                        } else {
                            let checked = self.check_expr(&arg.value)?;
                            pre_args.push(PreArg::Expr(&arg.value, checked));
                        }
                    }
                }
            }
        }

        #[derive(Clone)]
        struct CandidateMatch {
            cand_idx: usize,
            is_expanded: bool,
            omitted_defaults: usize,
            has_params: bool,
            ranks: Vec<u32>,
            assigned: Vec<Option<usize>>,
            expanded_indices: Vec<usize>,
        }

        let mut matches: Vec<CandidateMatch> = Vec::new();
        for (cidx, params) in candidate_params.iter().enumerate() {
            let defaults = candidate_defaults[cidx];
            let has_params = params.last().is_some_and(|p| p.is_params);
            let forms: &[bool] = if has_params { &[false, true] } else { &[false] };
            for &is_expanded in forms {
                let Ok((assigned, expanded_indices, omitted_defaults)) =
                    Self::try_bind_overload_params(params, defaults, args, is_expanded)
                else {
                    continue;
                };
                let mut ranks = vec![0u32; args.len()];
                let mut ok = true;
                let fixed_count = if is_expanded { params.len() - 1 } else { params.len() };
                for (slot, aidx_opt) in assigned.iter().take(fixed_count).enumerate() {
                    if let Some(aidx) = *aidx_opt {
                        let mode_ok = match (params[slot].pass_mode, args[aidx].pass_mode) {
                            (ParamPassMode::Value, ParamPassMode::Value) => {
                                args[aidx].out_decl.is_none()
                            }
                            (ParamPassMode::Ref, ParamPassMode::Ref) => {
                                args[aidx].out_decl.is_none()
                            }
                            (ParamPassMode::Out, ParamPassMode::Out) => true,
                            (ParamPassMode::In, ParamPassMode::In) => {
                                args[aidx].out_decl.is_none()
                            }
                            (ParamPassMode::In, ParamPassMode::Value) => {
                                args[aidx].out_decl.is_none()
                            }
                            _ => false,
                        };
                        if !mode_ok {
                            ok = false;
                            break;
                        }
                        let expected = &params[slot].ty;
                        let rank_opt = match &pre_args[aidx] {
                            PreArg::Lambda(raw, ar, expl) => self.score_prechecked_arg(
                                raw,
                                None,
                                Some((*ar, expl)),
                                false,
                                None,
                                expected,
                            ),
                            PreArg::EmptyArray(raw) => {
                                self.score_prechecked_arg(raw, None, None, true, None, expected)
                            }
                            PreArg::MethodGroup(raw, mg) => {
                                self.score_prechecked_arg(raw, None, None, false, Some(mg), expected)
                            }
                            PreArg::ByRef(ty_opt) => match ty_opt {
                                Some(t) if t == expected => Some(0),
                                Some(_) => None,
                                None => Some(0),
                            },
                            PreArg::Expr(raw, typed) => self.score_prechecked_arg(
                                raw,
                                Some(typed),
                                None,
                                false,
                                None,
                                expected,
                            ),
                        };
                        if let Some(r) = rank_opt {
                            ranks[aidx] = r;
                        } else {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && is_expanded {
                    let Type::Array(elem_ty) = &params[params.len() - 1].ty else {
                        continue;
                    };
                    for &aidx in &expanded_indices {
                        if args[aidx].pass_mode != ParamPassMode::Value
                            || args[aidx].out_decl.is_some()
                        {
                            ok = false;
                            break;
                        }
                        let rank_opt = match &pre_args[aidx] {
                            PreArg::Lambda(raw, ar, expl) => self.score_prechecked_arg(
                                raw,
                                None,
                                Some((*ar, expl)),
                                false,
                                None,
                                elem_ty,
                            ),
                            PreArg::EmptyArray(raw) => {
                                self.score_prechecked_arg(raw, None, None, true, None, elem_ty)
                            }
                            PreArg::MethodGroup(raw, mg) => {
                                self.score_prechecked_arg(raw, None, None, false, Some(mg), elem_ty)
                            }
                            PreArg::ByRef(_) => None,
                            PreArg::Expr(raw, typed) => self.score_prechecked_arg(
                                raw,
                                Some(typed),
                                None,
                                false,
                                None,
                                elem_ty,
                            ),
                        };
                        if let Some(r) = rank_opt {
                            ranks[aidx] = r;
                        } else {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    matches.push(CandidateMatch {
                        cand_idx: cidx,
                        is_expanded,
                        omitted_defaults,
                        has_params,
                        ranks,
                        assigned,
                        expanded_indices,
                    });
                }
            }
        }

        if matches.is_empty() {
            if candidate_params.len() == 1 {
                let params = &candidate_params[0];
                let defaults = candidate_defaults[0];
                let has_params = params.last().is_some_and(|p| p.is_params);
                let try_forms: &[bool] = if has_params { &[false, true] } else { &[false] };
                let mut bound_for_diag = None;
                let mut bind_err = None;
                for &exp in try_forms {
                    match Self::try_bind_overload_params(params, defaults, args, exp) {
                        Ok(b) => {
                            bound_for_diag = Some((b.0, b.1, exp));
                            break;
                        }
                        Err(e) => {
                            bind_err = Some(e);
                        }
                    }
                }
                if let Some((assigned, expanded_indices, is_expanded)) = bound_for_diag {
                    let fixed_count = if is_expanded { params.len() - 1 } else { params.len() };
                    for (slot, aidx_opt) in assigned.iter().take(fixed_count).enumerate() {
                        if let Some(aidx) = *aidx_opt {
                            match params[slot].pass_mode {
                                ParamPassMode::Ref | ParamPassMode::Out => {
                                    let _ = self.prepare_byref_arg(
                                        &args[aidx],
                                        params[slot].pass_mode,
                                        &params[slot].ty,
                                    )?;
                                }
                                ParamPassMode::Value => {
                                    if args[aidx].pass_mode != ParamPassMode::Value
                                        || args[aidx].out_decl.is_some()
                                    {
                                        return Err(Diagnostic::new(
                                            "type",
                                            format!(
                                                "cannot pass argument with 'ref', 'in', or 'out' modifier to parameter '{}'",
                                                params[slot].name
                                            ),
                                            args[aidx].span,
                                        ));
                                    }
                                    let _ = self
                                        .check_expr_expect(&args[aidx].value, &params[slot].ty)?;
                                }
                                ParamPassMode::In => {
                                    if matches!(
                                        args[aidx].pass_mode,
                                        ParamPassMode::Ref | ParamPassMode::Out
                                    ) || args[aidx].out_decl.is_some()
                                    {
                                        return Err(Diagnostic::new(
                                            "type",
                                            format!(
                                                "cannot pass 'ref' or 'out' argument to 'in' parameter '{}'",
                                                params[slot].name
                                            ),
                                            args[aidx].span,
                                        ));
                                    }
                                    let _ = self
                                        .check_expr_expect(&args[aidx].value, &params[slot].ty)?;
                                }
                            }
                        }
                    }
                    if is_expanded {
                        if let Type::Array(elem_ty) = &params[params.len() - 1].ty {
                            for &aidx in &expanded_indices {
                                if args[aidx].pass_mode != ParamPassMode::Value
                                    || args[aidx].out_decl.is_some()
                                {
                                    return Err(Diagnostic::new(
                                        "type",
                                        "cannot pass 'ref', 'in', or 'out' argument to 'params' parameter",
                                        args[aidx].span,
                                    ));
                                }
                                let _ = self.check_expr_expect(&args[aidx].value, elem_ty)?;
                            }
                        }
                    }
                } else {
                    let no_defaults_or_params = !has_params
                        && params.iter().all(|p| !p.has_default)
                        && args.iter().all(|a| a.name.is_none());
                    if no_defaults_or_params && params.len() != args.len() {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "'{}' expects {} argument(s), got {}",
                                callee_name,
                                params.len(),
                                args.len()
                            ),
                            span,
                        ));
                    }
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "invalid arguments for '{}': {}",
                            callee_name,
                            bind_err.unwrap_or_else(|| "argument mismatch".to_string())
                        ),
                        span,
                    ));
                }
            }
            return Err(Diagnostic::new(
                "type",
                format!(
                    "no overload of '{}' matches the given argument(s)",
                    callee_name
                ),
                span,
            ));
        }

        let is_strictly_better = |a: &CandidateMatch, b: &CandidateMatch| -> bool {
            if a.is_expanded != b.is_expanded {
                return !a.is_expanded && b.is_expanded;
            }
            let any_better = a.ranks.iter().zip(b.ranks.iter()).any(|(x, y)| x < y);
            let none_worse = a.ranks.iter().zip(b.ranks.iter()).all(|(x, y)| x <= y);
            if any_better && none_worse {
                return true;
            }
            if a.ranks == b.ranks {
                if a.omitted_defaults != b.omitted_defaults {
                    return a.omitted_defaults < b.omitted_defaults;
                }
                if a.has_params != b.has_params {
                    return !a.has_params && b.has_params;
                }
            }
            false
        };

        let mut best_indices: Vec<usize> = Vec::new();
        for (i, cand) in matches.iter().enumerate() {
            let dominated = matches
                .iter()
                .enumerate()
                .any(|(j, other)| i != j && is_strictly_better(other, cand));
            if !dominated {
                best_indices.push(i);
            }
        }
        if best_indices.len() != 1 {
            return Err(Diagnostic::new(
                "type",
                format!("ambiguous call to overloaded '{}'", callee_name),
                span,
            ));
        }

        let winner = &matches[best_indices[0]];
        let wparams = &candidate_params[winner.cand_idx];
        let wdefaults = candidate_defaults[winner.cand_idx];
        let fixed_count = if winner.is_expanded {
            wparams.len() - 1
        } else {
            wparams.len()
        };

        let mut materialized = Vec::with_capacity(wparams.len());
        let mut writebacks: Vec<RefWriteback> = Vec::new();
        for (slot, aidx_opt) in winner.assigned.iter().take(fixed_count).enumerate() {
            if let Some(aidx) = *aidx_opt {
                if matches!(
                    wparams[slot].pass_mode,
                    ParamPassMode::Ref | ParamPassMode::Out
                ) {
                    let (checked_arg, wb_opt) = self.prepare_byref_arg(
                        &args[aidx],
                        wparams[slot].pass_mode,
                        &wparams[slot].ty,
                    )?;
                    materialized.push(checked_arg);
                    if let Some(wb) = wb_opt {
                        writebacks.push(wb);
                    }
                } else {
                    materialized
                        .push(self.check_expr_expect(&args[aidx].value, &wparams[slot].ty)?);
                }
            } else {
                let def_expr = wdefaults
                    .and_then(|d| d.get(slot))
                    .and_then(|o| o.as_ref())
                    .expect("validated default expr")
                    .clone();
                materialized.push(def_expr);
            }
        }
        if winner.is_expanded {
            let Type::Array(elem_ty) = &wparams[wparams.len() - 1].ty else {
                unreachable!()
            };
            let mut elements = Vec::with_capacity(winner.expanded_indices.len());
            for &aidx in &winner.expanded_indices {
                elements.push(self.check_expr_expect(&args[aidx].value, elem_ty)?);
            }
            materialized.push(TypedExpr::new(
                TypedExprKind::ArrayLit {
                    elem_ty: (**elem_ty).clone(),
                    elements,
                },
                wparams[wparams.len() - 1].ty.clone(),
                span,
            ));
        }

        Ok((winner.cand_idx, materialized, writebacks))
    }

    pub(super) fn resolve_overload_call(
        &mut self,
        candidates: &[FuncId],
        args: &[CallArg],
        callee_name: &str,
        span: Span,
    ) -> Result<(FuncId, Vec<TypedExpr>, Vec<RefWriteback>), Diagnostic> {
        let param_lists: Vec<Vec<ParamInfo>> = candidates
            .iter()
            .map(|fid| self.env.functions[fid.0].params.clone())
            .collect();
        let default_lists: Vec<Vec<Option<TypedExpr>>> = candidates
            .iter()
            .map(|fid| {
                self.env
                    .func_defaults
                    .get(fid)
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        let def_refs: Vec<Option<&[Option<TypedExpr>]>> = default_lists
            .iter()
            .map(|v| if v.is_empty() { None } else { Some(v.as_slice()) })
            .collect();
        let (idx, materialized, writebacks) =
            self.resolve_candidate_list(&param_lists, &def_refs, args, callee_name, span)?;
        Ok((candidates[idx], materialized, writebacks))
    }

    pub(super) fn resolve_overload_or_variadic_call(
        &mut self,
        candidates: &[FuncId],
        args: &[CallArg],
        callee_name: &str,
        span: Span,
    ) -> Result<(FuncId, Vec<TypedExpr>, Vec<RefWriteback>, Option<u16>), Diagnostic> {
        if !candidates
            .iter()
            .any(|fid| self.env.functions[fid.0].is_variadic)
        {
            let (fid, cargs, wbs) =
                self.resolve_overload_call(candidates, args, callee_name, span)?;
            return Ok((fid, cargs, wbs, None));
        }
        self.resolve_variadic_overload_call(candidates, args, callee_name, span)
    }

    #[inline(never)]
    fn resolve_variadic_overload_call(
        &mut self,
        candidates: &[FuncId],
        args: &[CallArg],
        callee_name: &str,
        span: Span,
    ) -> Result<(FuncId, Vec<TypedExpr>, Vec<RefWriteback>, Option<u16>), Diagnostic> {
        let fixed_cands: Vec<FuncId> = candidates
            .iter()
            .copied()
            .filter(|fid| !self.env.functions[fid.0].is_variadic)
            .collect();
        if !fixed_cands.is_empty() {
            if let Ok((fid, cargs, wbs)) =
                self.resolve_overload_call(&fixed_cands, args, callee_name, span)
            {
                return Ok((fid, cargs, wbs, None));
            }
        }

        let var_cands: Vec<FuncId> = candidates
            .iter()
            .copied()
            .filter(|fid| self.env.functions[fid.0].is_variadic)
            .collect();
        if var_cands.len() != 1 {
            return Err(Diagnostic::new(
                "type",
                format!("ambiguous variadic call to '{}'", callee_name),
                span,
            ));
        }
        let fid = var_cands[0];
        let sig = self.env.functions[fid.0].clone();
        let extern_id = sig.extern_id.ok_or_else(|| {
            Diagnostic::new(
                "type",
                format!(
                    "internal error: missing extern_id on variadic '{}'",
                    callee_name
                ),
                span,
            )
        })?;
        let fixed_len = sig.params.len();
        if args.len() < fixed_len {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "variadic extern '{}' requires at least {} fixed argument(s), got {}",
                    callee_name,
                    fixed_len,
                    args.len()
                ),
                span,
            ));
        }
        let (_, mut checked_args, writebacks) = self.resolve_candidate_list(
            &[sig.params.clone()],
            &[None],
            &args[..fixed_len],
            callee_name,
            span,
        )?;
        let charset = self.env.externs[extern_id as usize].charset;
        let mut vararg_types = Vec::with_capacity(args.len() - fixed_len);
        for extra in &args[fixed_len..] {
            if let Some(ref aname) = extra.name {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "named argument '{}' cannot be passed as a variadic C argument",
                        aname
                    ),
                    extra.span,
                ));
            }
            if extra.pass_mode != ParamPassMode::Value || extra.out_decl.is_some() {
                return Err(Diagnostic::new(
                    "type",
                    "variadic C arguments cannot use 'ref', 'in', or 'out'",
                    extra.span,
                ));
            }
            let cexpr = self.check_expr(&extra.value)?;
            let ffi_ty =
                super::ffi::check_extern_vararg_type(self.env, &cexpr.ty, charset, extra.span)?;
            vararg_types.push(ffi_ty);
            checked_args.push(cexpr);
        }
        let vsig_id = super::ffi::intern_variadic_sig(self.env, extern_id, vararg_types);
        Ok((fid, checked_args, writebacks, Some(vsig_id)))
    }

    pub(super) fn build_call_or_extern_expr(
        &self,
        fid: FuncId,
        variadic_sig_id: Option<u16>,
        args: Vec<TypedExpr>,
        return_ty: Type,
        span: Span,
    ) -> TypedExpr {
        if let Some(extern_id) = self.env.functions[fid.0].extern_id {
            TypedExpr::new(
                TypedExprKind::CallExtern {
                    extern_id,
                    variadic_sig_id,
                    args,
                },
                return_ty,
                span,
            )
        } else {
            TypedExpr::new(
                TypedExprKind::CallFunc {
                    func_id: fid.0 as u16,
                    args,
                },
                return_ty,
                span,
            )
        }
    }

    pub(super) fn resolve_interface_overload_call(
        &mut self,
        iid: InterfaceId,
        cand_indices: &[usize],
        args: &[CallArg],
        callee_name: &str,
        span: Span,
    ) -> Result<(usize, Vec<TypedExpr>, Vec<RefWriteback>), Diagnostic> {
        let param_lists: Vec<Vec<ParamInfo>> = cand_indices
            .iter()
            .map(|&midx| self.env.interfaces[iid.0].methods[midx].params.clone())
            .collect();
        let default_lists: Vec<Vec<Option<TypedExpr>>> = cand_indices
            .iter()
            .map(|&midx| {
                self.env
                    .iface_defaults
                    .get(&(iid, midx))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        let def_refs: Vec<Option<&[Option<TypedExpr>]>> = default_lists
            .iter()
            .map(|v| if v.is_empty() { None } else { Some(v.as_slice()) })
            .collect();
        let (idx, materialized, writebacks) =
            self.resolve_candidate_list(&param_lists, &def_refs, args, callee_name, span)?;
        Ok((cand_indices[idx], materialized, writebacks))
    }

}
