use super::*;
use super::resolve::*;

#[derive(Debug, Clone)]
pub(super) struct LocalEntry {
    pub(super) ty: Type,
    pub(super) is_const: bool,
    pub(super) is_weak: bool,
    pub(super) mutated: bool,
    pub(super) pass_mode: ParamPassMode,
}

#[derive(Default)]
pub(super) struct CondEffects {
    pub(super) null_then_nn: Vec<String>,
    pub(super) null_else_nn: Vec<String>,
    pub(super) type_narrowings: Vec<(String, Type)>,
    pub(super) is_bindings: Vec<(String, Type, Span)>,
}

pub(super) struct RefWriteback {
    pub(super) setup_stmts: Vec<TypedStmt>,
    pub(super) finally_stmts: Vec<TypedStmt>,
    pub(super) span: Span,
}

pub(super) struct FnFrame {
    pub(super) scope: NameScope,
    pub(super) subst: HashMap<String, Type>,
    pub(super) current_owner: Option<MethodOwner>,
    pub(super) return_ty: Option<Type>,
    pub(super) is_ctor: bool,
    pub(super) can_mutate_this_struct: bool,
    pub(super) is_top_level: bool,
    pub(super) top_using_depth: usize,
    pub(super) scopes: Vec<HashMap<String, LocalEntry>>,
    pub(super) narrowed: HashMap<String, Type>,
    pub(super) loop_depth: usize,
    pub(super) captured_locals: HashSet<String>,
    pub(super) captures: Vec<(String, Type, bool, bool, TypedCapture)>,
    pub(super) capture_map: HashMap<String, u16>,
    pub(super) inferred_returns: Vec<(Type, Span)>,
    pub(super) has_explicit_return: bool,
    pub(super) new_constrained_params: HashSet<String>,
    pub(super) out_params: HashSet<String>,
    pub(super) assigned_outs: HashSet<String>,
    pub(super) pending_out_decls: Vec<TypedStmt>,
}

impl FnFrame {
    pub(super) fn new(
        scope: NameScope,
        subst: HashMap<String, Type>,
        current_owner: Option<MethodOwner>,
        return_ty: Option<Type>,
        is_ctor: bool,
        is_top_level: bool,
    ) -> Self {
        let scopes = if is_top_level {
            Vec::new()
        } else {
            vec![HashMap::new()]
        };
        Self {
            scope,
            subst,
            current_owner,
            return_ty,
            is_ctor,
            can_mutate_this_struct: is_ctor,
            is_top_level,
            top_using_depth: 0,
            scopes,
            narrowed: HashMap::new(),
            loop_depth: 0,
            captured_locals: HashSet::new(),
            captures: Vec::new(),
            capture_map: HashMap::new(),
            inferred_returns: Vec::new(),
            has_explicit_return: false,
            new_constrained_params: HashSet::new(),
            out_params: HashSet::new(),
            assigned_outs: HashSet::new(),
            pending_out_decls: Vec::new(),
        }
    }
}

pub(super) enum ResolvedWriteTarget {
    Property {
        prop: PropertyInfo,
        cls_id: ClassId,
        cls_kind: ClassKind,
        owner_expr: Option<Expr>,
        checked_recv: Option<TypedExpr>,
        is_base: bool,
        targeting_this: bool,
        receiver_is_init_tmp: bool,
    },
    InterfaceProperty {
        iface_id: InterfaceId,
        iface_name: String,
        prop: InterfacePropertyInfo,
        checked_recv: TypedExpr,
    },
    FieldTarget(TypedTarget, Type, bool),
}

pub(super) enum ResolvedBinding {
    Local(Type, bool, bool),
    Upvalue(u16, Type, bool, bool),
    IllegalByRefCapture(String),
    NotFound,
}

pub(super) enum AssignSource<'a> {
    Raw(&'a Expr),
    Checked(TypedExpr),
}

pub(super) struct FnChecker<'a> {
    pub(super) env: &'a mut TypeEnv,
    pub(super) worklist: &'a mut MonoWorklist,
    pub(super) typed_funcs_by_id: &'a mut HashMap<usize, TypedFunc>,
    pub(super) mono_stack: &'a mut Vec<(String, Vec<Type>)>,
    pub(super) frames: Vec<FnFrame>,
    pub(super) foreach_counter: usize,
    pub(super) init_target_local: Option<String>,
}

impl<'a> FnChecker<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        env: &'a mut TypeEnv,
        worklist: &'a mut MonoWorklist,
        typed_funcs_by_id: &'a mut HashMap<usize, TypedFunc>,
        mono_stack: &'a mut Vec<(String, Vec<Type>)>,
        scope: NameScope,
        subst: HashMap<String, Type>,
        current_owner: Option<MethodOwner>,
        return_ty: Option<Type>,
        is_ctor: bool,
        is_top_level: bool,
    ) -> Self {
        Self {
            env,
            worklist,
            typed_funcs_by_id,
            mono_stack,
            frames: vec![FnFrame::new(
                scope,
                subst,
                current_owner,
                return_ty,
                is_ctor,
                is_top_level,
            )],
            foreach_counter: 0,
            init_target_local: None,
        }
    }

    pub(super) fn cur(&self) -> &FnFrame {
        self.frames.last().expect("active frame")
    }

    pub(super) fn cur_mut(&mut self) -> &mut FnFrame {
        self.frames.last_mut().expect("active frame")
    }

    pub(super) fn current_class_id(&self) -> Option<ClassId> {
        match self.cur().current_owner {
            Some(MethodOwner::Class(cid)) => Some(cid),
            _ => None,
        }
    }

    pub(super) fn can_access_class_member(&self, owner: ClassId, vis: Visibility) -> bool {
        match vis {
            Visibility::Public => true,
            Visibility::Private => self.current_class_id() == Some(owner),
            Visibility::Protected => self
                .current_class_id()
                .is_some_and(|c| self.env.is_subclass_of(c, owner)),
        }
    }

    pub(super) fn push_scope(&mut self) {
        self.cur_mut().scopes.push(HashMap::new());
    }

    pub(super) fn pop_scope(&mut self) -> Option<HashMap<String, LocalEntry>> {
        let frame = self.cur_mut();
        let popped = frame.scopes.pop();
        if let Some(ref map) = popped {
            for k in map.keys() {
                frame.narrowed.remove(k);
            }
        }
        popped
    }

    pub(super) fn next_temp_id(&mut self) -> usize {
        let id = self.foreach_counter;
        self.foreach_counter += 1;
        id
    }

    pub(super) fn init_func_context(&mut self, fid: FuncId) {
        let new_params = if let Some(s) = self.env.func_new_params.get(&fid) {
            s.clone()
        } else if let Some(owner) = self.env.functions[fid.0].owner {
            self.env
                .owner_new_params
                .get(&owner)
                .cloned()
                .unwrap_or_default()
        } else {
            HashSet::new()
        };
        self.cur_mut().new_constrained_params = new_params;
    }

    pub(super) fn bind_sig_params(
        &mut self,
        sig: &FuncSig,
        has_receiver: bool,
        param_names: &mut Vec<String>,
        span: Span,
    ) -> Result<Vec<usize>, Diagnostic> {
        let offset = if has_receiver { 1 } else { 0 };
        let mut ref_indices = Vec::new();
        for (i, p) in sig.params.iter().enumerate() {
            param_names.push(p.name.clone());
            let is_const = p.pass_mode == ParamPassMode::In;
            self.declare_local_with_mode(
                p.name.clone(),
                p.ty.clone(),
                is_const,
                false,
                p.pass_mode,
                span,
            )?;
            if matches!(p.pass_mode, ParamPassMode::Ref | ParamPassMode::Out) {
                self.cur_mut().captured_locals.insert(p.name.clone());
                ref_indices.push(i + offset);
            }
            if p.pass_mode == ParamPassMode::Out {
                self.cur_mut().out_params.insert(p.name.clone());
            }
        }
        Ok(ref_indices)
    }

    pub(super) fn verify_all_out_assigned(&self, span: Span) -> Result<(), Diagnostic> {
        let frame = self.cur();
        for name in &frame.out_params {
            if !frame.assigned_outs.contains(name) {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "the 'out' parameter '{}' must be assigned before control leaves the current method",
                        name
                    ),
                    span,
                ));
            }
        }
        Ok(())
    }

    pub(super) fn check_out_read(&self, name: &str, span: Span) -> Result<(), Diagnostic> {
        let frame = self.cur();
        if frame.out_params.contains(name) && !frame.assigned_outs.contains(name) {
            return Err(Diagnostic::new(
                "type",
                format!("use of unassigned 'out' parameter '{}'", name),
                span,
            ));
        }
        Ok(())
    }

    pub(super) fn mark_out_assigned(&mut self, name: &str) {
        if self.cur().out_params.contains(name) {
            self.cur_mut().assigned_outs.insert(name.to_string());
        }
    }

    pub(super) fn build_default_expr(&self, ty: &Type, span: Span) -> Result<TypedExpr, Diagnostic> {
        if ty.requires_explicit_init(&self.env.classes, &self.env.enums) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "type '{}' does not have a default value; use '{}?' for a nullable default",
                    self.fmt_ty(ty),
                    self.fmt_ty(ty)
                ),
                span,
            ));
        }
        let kind = if let Some(nk) = ty.num_kind() {
            TypedExprKind::Num(NumVal::from_i128(nk, 0))
        } else {
            match ty {
                Type::Bool => TypedExprKind::Bool(false),
                Type::String => TypedExprKind::String(String::new()),
                Type::Nullable(_) => TypedExprKind::Null,
                Type::Weak(_) => TypedExprKind::MakeWeak(None),
                Type::SpanView { .. } => TypedExprKind::CallStd {
                    symbol: crate::stdlib::span::SYM_SPAN_EMPTY,
                    args: Vec::new(),
                },
                Type::Enum(eid) => {
                    let nk = self.env.enums[eid.0]
                        .underlying
                        .expect("numeric enum checked");
                    TypedExprKind::MakeIntEnum {
                        enum_id: eid.0 as u16,
                        value: Box::new(TypedExpr::new(
                            TypedExprKind::Num(NumVal::from_i128(nk, 0)),
                            Type::from_num_kind(nk),
                            span,
                        )),
                    }
                }
                Type::Class(cid) => TypedExprKind::NewStruct {
                    class_id: cid.0 as u16,
                    ctor_id: None,
                    args: Vec::new(),
                },
                Type::Tuple(tt) => TypedExprKind::NewStruct {
                    class_id: tt.class_id.0 as u16,
                    ctor_id: None,
                    args: Vec::new(),
                },
                other => {
                    return Err(Diagnostic::new(
                        "type",
                        format!("cannot construct default value of type '{}'", self.fmt_ty(other)),
                        span,
                    ));
                }
            }
        };
        Ok(TypedExpr::new(kind, ty.clone(), span))
    }

    pub(super) fn declare_local(
        &mut self,
        name: String,
        ty: Type,
        is_const: bool,
        is_weak: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.declare_local_with_mode(name, ty, is_const, is_weak, ParamPassMode::Value, span)
    }

    pub(super) fn declare_local_with_mode(
        &mut self,
        name: String,
        ty: Type,
        is_const: bool,
        is_weak: bool,
        pass_mode: ParamPassMode,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let frame = self.cur_mut();
        if let Some(scope) = frame.scopes.last_mut() {
            if scope.contains_key(&name) {
                return Err(Diagnostic::new(
                    "type",
                    format!("variable '{}' is already declared in this scope", name),
                    span,
                ));
            }
            scope.insert(
                name.clone(),
                LocalEntry {
                    ty,
                    is_const,
                    is_weak,
                    mutated: false,
                    pass_mode,
                },
            );
            frame.narrowed.remove(&name);
        }
        Ok(())
    }

    pub(super) fn lookup_local_in_frame<'f>(frame: &'f FnFrame, name: &str) -> Option<&'f LocalEntry> {
        for scope in frame.scopes.iter().rev() {
            if let Some(entry) = scope.get(name) {
                return Some(entry);
            }
        }
        None
    }

    pub(super) fn lookup_local_declared(&self, name: &str) -> Option<&LocalEntry> {
        Self::lookup_local_in_frame(self.cur(), name)
    }

    pub(super) fn lookup_local_effective(&self, name: &str) -> Option<Type> {
        let cur = self.cur();
        if Self::lookup_local_in_frame(cur, name).is_some() {
            if let Some(nt) = cur.narrowed.get(name) {
                return Some(nt.clone());
            }
            return Self::lookup_local_in_frame(cur, name).map(|e| e.ty.clone());
        }
        None
    }

    pub(super) fn resolve_variable(&mut self, name: &str, for_mutation: bool) -> ResolvedBinding {
        let cur_idx = self.frames.len() - 1;
        if let Some(entry) = Self::lookup_local_in_frame(&self.frames[cur_idx], name).cloned() {
            let eff_ty = self.frames[cur_idx]
                .narrowed
                .get(name)
                .cloned()
                .unwrap_or(entry.ty);
            if for_mutation && !entry.is_const {
                Self::mark_mutated_in_frame(&mut self.frames[cur_idx], name);
            }
            return ResolvedBinding::Local(eff_ty, entry.is_const, entry.is_weak);
        }

        // Check if already captured in current frame.
        if let Some(&upval_idx) = self.frames[cur_idx].capture_map.get(name) {
            let cap_ty = self.frames[cur_idx].captures[upval_idx as usize].1.clone();
            let is_const = self.frames[cur_idx].captures[upval_idx as usize].2;
            let is_weak = self.frames[cur_idx].captures[upval_idx as usize].3;
            let eff_ty = self.frames[cur_idx]
                .narrowed
                .get(name)
                .cloned()
                .unwrap_or(cap_ty);
            if for_mutation && !is_const {
                for j in (0..cur_idx).rev() {
                    if Self::lookup_local_in_frame(&self.frames[j], name).is_some() {
                        Self::mark_mutated_in_frame(&mut self.frames[j], name);
                        break;
                    }
                }
            }
            return ResolvedBinding::Upvalue(upval_idx, eff_ty, is_const, is_weak);
        }

        // Search enclosing frames from inner to outer.
        let mut found_frame = None;
        let mut found_entry = None;
        for i in (0..cur_idx).rev() {
            if let Some(entry) = Self::lookup_local_in_frame(&self.frames[i], name) {
                found_frame = Some(i);
                found_entry = Some(entry.clone());
                break;
            }
        }
        let (Some(src_idx), Some(entry)) = (found_frame, found_entry) else {
            return ResolvedBinding::NotFound;
        };
        if entry.pass_mode != ParamPassMode::Value {
            return ResolvedBinding::IllegalByRefCapture(name.to_string());
        }

        let capture_ty = if entry.is_const && !entry.mutated {
            self.frames[src_idx]
                .narrowed
                .get(name)
                .cloned()
                .unwrap_or_else(|| entry.ty.clone())
        } else {
            entry.ty.clone()
        };

        self.frames[src_idx]
            .captured_locals
            .insert(name.to_string());
        if for_mutation && !entry.is_const {
            Self::mark_mutated_in_frame(&mut self.frames[src_idx], name);
        }

        // Thread capture down from src_idx + 1 ..= cur_idx.
        let mut prev_slot = 0u16;
        for j in (src_idx + 1)..=cur_idx {
            if let Some(&existing) = self.frames[j].capture_map.get(name) {
                prev_slot = existing;
            } else {
                let kind = if j == src_idx + 1 {
                    TypedCapture::Local(name.to_string())
                } else {
                    TypedCapture::Upvalue(prev_slot)
                };
                let new_slot = self.frames[j].captures.len() as u16;
                self.frames[j].captures.push((
                    name.to_string(),
                    capture_ty.clone(),
                    entry.is_const,
                    entry.is_weak,
                    kind,
                ));
                self.frames[j].capture_map.insert(name.to_string(), new_slot);
                prev_slot = new_slot;
            }
        }

        let eff_ty = self.frames[cur_idx]
            .narrowed
            .get(name)
            .cloned()
            .unwrap_or(capture_ty);
        ResolvedBinding::Upvalue(prev_slot, eff_ty, entry.is_const, entry.is_weak)
    }

    pub(super) fn resolve_this_expr(&mut self, span: Span) -> Result<(TypedExpr, MethodOwner), Diagnostic> {
        let Some(owner) = self.cur().current_owner else {
            return Err(Diagnostic::new(
                "type",
                "'this' can only be used inside a class, struct, record, or enum method",
                span,
            ));
        };
        let ty = match owner {
            MethodOwner::Class(cid) => Type::Class(cid),
            MethodOwner::Enum(eid) => Type::Enum(eid),
        };
        match self.resolve_variable("this", false) {
            ResolvedBinding::Local(_, _, _) => {
                Ok((TypedExpr::new(TypedExprKind::This, ty, span), owner))
            }
            ResolvedBinding::Upvalue(idx, _, _, is_weak) => Ok((
                TypedExpr::new(TypedExprKind::UpvalueGet { idx, is_weak }, ty, span),
                owner,
            )),
            ResolvedBinding::IllegalByRefCapture(n) => Err(Diagnostic::new(
                "type",
                format!("cannot capture 'ref', 'in', or 'out' parameter '{}' inside a lambda", n),
                span,
            )),
            ResolvedBinding::NotFound => Err(Diagnostic::new(
                "type",
                "'this' cannot be used in a static method or operator",
                span,
            )),
        }
    }

    pub(super) fn mark_mutated_in_frame(frame: &mut FnFrame, name: &str) {
        for scope in frame.scopes.iter_mut().rev() {
            if let Some(entry) = scope.get_mut(name) {
                entry.mutated = true;
                return;
            }
        }
    }

    pub(super) fn mark_local_mutated(&mut self, name: &str) {
        Self::mark_mutated_in_frame(self.cur_mut(), name);
    }

    pub(super) fn apply_scope_immutability(
        &self,
        stmts: &mut [TypedStmt],
        entries: &HashMap<String, LocalEntry>,
    ) {
        for stmt in stmts {
            if let TypedStmt::LocalDecl {
                name,
                is_const,
                effectively_immutable,
                ..
            } = stmt
            {
                if let Some(entry) = entries.get(name) {
                    *effectively_immutable = *is_const || !entry.mutated;
                }
            }
        }
    }

    pub(super) fn finalize_param_immutability(&self, stmts: &mut [TypedStmt]) {
        if let Some(root) = self.cur().scopes.first() {
            self.apply_scope_immutability(stmts, root);
        }
    }

    pub(super) fn resolve_type_expr(&mut self, expr: &TypeExpr, span: Span) -> Result<Type, Diagnostic> {
        let scope = self.cur().scope.clone();
        let subst = self.cur().subst.clone();
        resolve_type_expr_with(
            self.env,
            expr,
            &scope,
            &subst,
            self.worklist,
            self.mono_stack,
            span,
        )
    }

    pub(super) fn resolve_value_type(&mut self, expr: &TypeExpr, span: Span) -> Result<Type, Diagnostic> {
        let ty = self.resolve_type_expr(expr, span)?;
        if ty == Type::Void {
            return Err(Diagnostic::new(
                "type",
                "'void' cannot be used as a value type",
                span,
            ));
        }
        Ok(ty)
    }

    pub(super) fn fmt_ty(&self, ty: &Type) -> String {
        ty.format(&self.env.classes, &self.env.enums, &self.env.interfaces)
    }

    pub(super) fn extract_cond_effects(&mut self, cond: &Expr) -> Result<CondEffects, Diagnostic> {
        let mut eff = CondEffects::default();
        self.collect_cond_effects(cond, &mut eff)?;
        Ok(eff)
    }

    pub(super) fn collect_cond_effects(
        &mut self,
        cond: &Expr,
        eff: &mut CondEffects,
    ) -> Result<(), Diagnostic> {
        match &cond.kind {
            ExprKind::Binary {
                op: BinOp::Ne,
                left,
                right,
            } => {
                if let (ExprKind::Ident(n), ExprKind::Null)
                | (ExprKind::Null, ExprKind::Ident(n)) = (&left.kind, &right.kind)
                {
                    eff.null_then_nn.push(n.clone());
                }
            }
            ExprKind::Binary {
                op: BinOp::Eq,
                left,
                right,
            } => {
                if let (ExprKind::Ident(n), ExprKind::Null)
                | (ExprKind::Null, ExprKind::Ident(n)) = (&left.kind, &right.kind)
                {
                    eff.null_else_nn.push(n.clone());
                }
            }
            ExprKind::IsType { expr, ty, binding } => {
                if matches!(ty, TypeExpr::Nullable(_)) {
                    return Ok(());
                }
                let target_ty = self.resolve_value_type(ty, cond.span)?;
                if let Some(bname) = binding {
                    eff.is_bindings
                        .push((bname.clone(), target_ty.clone(), cond.span));
                }
                if let ExprKind::Ident(vname) = &expr.kind {
                    eff.type_narrowings.push((vname.clone(), target_ty));
                }
            }
            ExprKind::Binary {
                op: BinOp::And,
                left,
                right,
            } => {
                self.collect_cond_effects(left, eff)?;
                self.collect_cond_effects(right, eff)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn apply_cond_effects(&mut self, eff: &CondEffects) -> Result<(), Diagnostic> {
        self.apply_narrowings(&eff.null_then_nn);
        for (vname, tty) in &eff.type_narrowings {
            if self.lookup_local_declared(vname).is_some()
                || self.env.global_map.contains_key(vname)
                || self.has_outer_local(vname)
            {
                self.cur_mut().narrowed.insert(vname.clone(), tty.clone());
            }
        }
        for (bname, bty, bspan) in &eff.is_bindings {
            self.declare_local(bname.clone(), bty.clone(), true, false, *bspan)?;
        }
        Ok(())
    }

    pub(super) fn has_outer_local(&self, name: &str) -> bool {
        let cur_idx = self.frames.len() - 1;
        for i in (0..cur_idx).rev() {
            if Self::lookup_local_in_frame(&self.frames[i], name).is_some() {
                return true;
            }
        }
        false
    }

    pub(super) fn apply_narrowings(&mut self, names: &[String]) {
        for name in names {
            let cur_ty = if let Some(t) = self.lookup_local_effective(name) {
                Some(t)
            } else if let Some(&gid) = self.env.global_map.get(name) {
                Some(
                    self.cur()
                        .narrowed
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| self.env.globals[gid.0].ty.clone()),
                )
            } else {
                let mut outer = None;
                if let Some(nt) = self.cur().narrowed.get(name).cloned() {
                    outer = Some(nt);
                } else {
                    let cur_idx = self.frames.len() - 1;
                    for i in (0..cur_idx).rev() {
                        if let Some(e) = Self::lookup_local_in_frame(&self.frames[i], name) {
                            outer = Some(e.ty.clone());
                            break;
                        }
                    }
                }
                outer
            };
            if let Some(Type::Nullable(inner)) = cur_ty {
                self.cur_mut().narrowed.insert(name.clone(), *inner);
            }
        }
    }

}
