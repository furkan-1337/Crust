use std::collections::{HashMap, HashSet};

use crate::hir::*;
use crate::types::{NumVal, Type};
use crate::vm::numerics::{
    cast_num_val, num_add, num_bitand, num_bitnot, num_bitor, num_bitxor, num_cmp_ge, num_cmp_gt,
    num_cmp_le, num_cmp_lt, num_div, num_mul, num_neg, num_rem, num_shl, num_shr, num_sub,
};

#[derive(Debug, Clone)]
enum ConstVal {
    Num(NumVal),
    Bool(bool),
    String(String),
}

impl ConstVal {
    fn from_expr(expr: &TypedExpr) -> Option<Self> {
        match &expr.kind {
            TypedExprKind::Num(nv) => Some(ConstVal::Num(*nv)),
            TypedExprKind::Bool(b) => Some(ConstVal::Bool(*b)),
            TypedExprKind::String(s) => Some(ConstVal::String(s.clone())),
            _ => None,
        }
    }

    fn into_expr(self, ty: Type, span: crate::span::Span) -> TypedExpr {
        let kind = match self {
            ConstVal::Num(nv) => TypedExprKind::Num(nv),
            ConstVal::Bool(b) => TypedExprKind::Bool(b),
            ConstVal::String(s) => TypedExprKind::String(s),
        };
        TypedExpr::new(kind, ty, span)
    }

    fn is_zero_int(&self) -> bool {
        match self {
            ConstVal::Num(nv) if !nv.num_kind().is_float() => nv.to_bits_u64() == 0,
            _ => false,
        }
    }

    fn is_one_int(&self) -> bool {
        match self {
            ConstVal::Num(nv) if !nv.num_kind().is_float() => nv.to_i128() == 1,
            _ => false,
        }
    }
}

fn is_scalar_const_type(ty: &Type) -> bool {
    ty.num_kind().is_some() || matches!(ty, Type::Bool | Type::String)
}

fn static_class_id(ty: &Type) -> Option<u16> {
    match ty {
        Type::Class(cid) => Some(cid.0 as u16),
        Type::Nullable(inner) => static_class_id(inner),
        _ => None,
    }
}

struct DevirtTables {
    virtual_targets: HashMap<(u16, u16), u16>,
    iface_targets: HashMap<(u16, u16), u16>,
}

impl DevirtTables {
    fn empty() -> Self {
        Self {
            virtual_targets: HashMap::new(),
            iface_targets: HashMap::new(),
        }
    }

    fn build(program: &TypedProgram) -> Self {
        let mut virtual_targets = HashMap::new();
        for base in &program.classes {
            for slot in 0..base.vtable.len() {
                let mut candidates: HashSet<u16> = HashSet::new();
                for sub in &program.classes {
                    if sub.ancestors.contains(&base.id) {
                        if let Some(&fid) = sub.vtable.get(slot) {
                            if fid != u16::MAX {
                                candidates.insert(fid);
                            }
                        }
                    }
                }
                if candidates.len() == 1 {
                    let only = *candidates.iter().next().unwrap();
                    virtual_targets.insert((base.id, slot as u16), only);
                }
            }
        }

        let mut iface_candidates: HashMap<(u16, u16), HashSet<u16>> = HashMap::new();
        for cls in &program.classes {
            for (iface_id, slots) in &cls.iface_tables {
                // Skip IDisposable (iface_id == 0) because FfiCallback handles Dispose natively in VM.
                if *iface_id == 0 {
                    continue;
                }
                for (method_idx, &fid) in slots.iter().enumerate() {
                    if fid != u16::MAX {
                        iface_candidates
                            .entry((*iface_id, method_idx as u16))
                            .or_default()
                            .insert(fid);
                    }
                }
            }
        }
        for en in &program.enums {
            for (iface_id, slots) in &en.iface_tables {
                if *iface_id == 0 {
                    continue;
                }
                for (method_idx, &fid) in slots.iter().enumerate() {
                    if fid != u16::MAX {
                        iface_candidates
                            .entry((*iface_id, method_idx as u16))
                            .or_default()
                            .insert(fid);
                    }
                }
            }
        }

        let mut iface_targets = HashMap::new();
        for (key, set) in iface_candidates {
            if set.len() == 1 {
                let only = *set.iter().next().unwrap();
                iface_targets.insert(key, only);
            }
        }

        Self {
            virtual_targets,
            iface_targets,
        }
    }

    fn resolve_virtual(&self, recv_ty: &Type, vtable_slot: u16) -> Option<u16> {
        let cid = static_class_id(recv_ty)?;
        self.virtual_targets.get(&(cid, vtable_slot)).copied()
    }

    fn resolve_iface(&self, iface_id: u16, method_idx: u16) -> Option<u16> {
        self.iface_targets.get(&(iface_id, method_idx)).copied()
    }

    fn resolve_property_dispatch(
        &self,
        dispatch: TypedPropertyDispatch,
        recv_ty: Option<&Type>,
    ) -> TypedPropertyDispatch {
        match dispatch {
            TypedPropertyDispatch::Virtual {
                get_vtable_slot,
                set_vtable_slot,
                ..
            } => {
                let Some(rty) = recv_ty else {
                    return dispatch;
                };
                let Some(set_fid) = self.resolve_virtual(rty, set_vtable_slot) else {
                    return dispatch;
                };
                let get_fid = match get_vtable_slot {
                    Some(gs) => match self.resolve_virtual(rty, gs) {
                        Some(gf) => Some(gf),
                        None => return dispatch,
                    },
                    None => None,
                };
                TypedPropertyDispatch::Direct {
                    get_func_id: get_fid,
                    set_func_id: set_fid,
                }
            }
            TypedPropertyDispatch::Interface {
                iface_id,
                get_method_idx,
                set_method_idx,
            } => {
                let Some(set_fid) = self.resolve_iface(iface_id, set_method_idx) else {
                    return dispatch;
                };
                let get_fid = match get_method_idx {
                    Some(gm) => match self.resolve_iface(iface_id, gm) {
                        Some(gf) => Some(gf),
                        None => return dispatch,
                    },
                    None => None,
                };
                TypedPropertyDispatch::Direct {
                    get_func_id: get_fid,
                    set_func_id: set_fid,
                }
            }
            other => other,
        }
    }
}

struct ConstEnv {
    scopes: Vec<HashMap<String, Option<ConstVal>>>,
}

impl ConstEnv {
    fn new() -> Self {
        Self {
            scopes: vec![HashMap::new()],
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn set_const(&mut self, name: String, val: ConstVal) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, Some(val));
        }
    }

    fn set_non_const(&mut self, name: String) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, None);
        }
    }

    fn get(&self, name: &str) -> Option<&ConstVal> {
        for scope in self.scopes.iter().rev() {
            if let Some(entry) = scope.get(name) {
                return entry.as_ref();
            }
        }
        None
    }
}

#[derive(Default)]
struct UnsafeScan {
    unsafe_locals: HashSet<String>,
    unsafe_globals: HashSet<u16>,
}

impl UnsafeScan {
    fn scan_stmts(&mut self, stmts: &[TypedStmt]) {
        for s in stmts {
            self.scan_stmt(s);
        }
    }

    fn scan_stmt(&mut self, stmt: &TypedStmt) {
        match stmt {
            TypedStmt::LocalDecl { init, .. } => {
                if let Some(e) = init {
                    self.scan_expr(e);
                }
            }
            TypedStmt::GlobalDecl {
                slot,
                is_const,
                is_weak,
                init,
                ..
            } => {
                if !is_const || *is_weak || init.is_none() {
                    self.unsafe_globals.insert(*slot);
                }
                if let Some(e) = init {
                    self.scan_expr(e);
                }
            }
            TypedStmt::Block(stmts) => self.scan_stmts(stmts),
            TypedStmt::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.scan_expr(cond);
                self.scan_stmt(then_branch);
                if let Some(eb) = else_branch {
                    self.scan_stmt(eb);
                }
            }
            TypedStmt::While { cond, body } => {
                self.scan_expr(cond);
                self.scan_stmt(body);
            }
            TypedStmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    self.scan_stmt(i);
                }
                if let Some(c) = cond {
                    self.scan_expr(c);
                }
                if let Some(s) = step {
                    self.scan_expr(s);
                }
                self.scan_stmt(body);
            }
            TypedStmt::Break | TypedStmt::Continue => {}
            TypedStmt::Return(opt) => {
                if let Some(e) = opt {
                    self.scan_expr(e);
                }
            }
            TypedStmt::Try {
                try_block,
                catch_block,
                finally_block,
                ..
            } => {
                self.scan_stmts(try_block);
                if let Some(cb) = catch_block {
                    self.scan_stmts(cb);
                }
                if let Some(fb) = finally_block {
                    self.scan_stmts(fb);
                }
            }
            TypedStmt::Throw(e) | TypedStmt::ExprStmt(e) => self.scan_expr(e),
        }
    }

    fn scan_target(&mut self, target: &TypedTarget) {
        match target {
            TypedTarget::Local(name) => {
                self.unsafe_locals.insert(name.clone());
            }
            TypedTarget::Global(slot) => {
                self.unsafe_globals.insert(*slot);
            }
            TypedTarget::Upvalue(_) => {}
            TypedTarget::Field { object, .. } => self.scan_expr(object),
            TypedTarget::StructField { owner, .. } => self.scan_target(owner),
            TypedTarget::Index { object, index } => {
                self.scan_expr(object);
                self.scan_expr(index);
            }
        }
    }

    fn scan_expr(&mut self, expr: &TypedExpr) {
        match &expr.kind {
            TypedExprKind::Num(_)
            | TypedExprKind::Bool(_)
            | TypedExprKind::String(_)
            | TypedExprKind::Null
            | TypedExprKind::This
            | TypedExprKind::LocalGet { .. }
            | TypedExprKind::UpvalueGet { .. }
            | TypedExprKind::UpvalueCell(_) => {}
            TypedExprKind::GlobalGet { slot, is_weak } => {
                if *is_weak {
                    self.unsafe_globals.insert(*slot);
                }
            }
            TypedExprKind::LocalCell(name) => {
                self.unsafe_locals.insert(name.clone());
            }
            TypedExprKind::MakeClosure { captures, .. } => {
                for cap in captures {
                    if let TypedCapture::Local(name) = cap {
                        self.unsafe_locals.insert(name.clone());
                    }
                }
            }
            TypedExprKind::CallClosure { callee, args } => {
                self.scan_expr(callee);
                for a in args {
                    self.scan_expr(a);
                }
            }
            TypedExprKind::CastNum { expr: e, .. }
            | TypedExprKind::ToString(e)
            | TypedExprKind::Unary { expr: e, .. }
            | TypedExprKind::FieldGet { object: e, .. }
            | TypedExprKind::ArrayLength(e)
            | TypedExprKind::StringLength(e)
            | TypedExprKind::WeakTarget(e)
            | TypedExprKind::WeakIsAlive(e)
            | TypedExprKind::NullConditionalField { object: e, .. }
            | TypedExprKind::NullConditionalArrayLen(e)
            | TypedExprKind::NullConditionalStringLen(e)
            | TypedExprKind::NullConditionalWeakTarget(e)
            | TypedExprKind::NullConditionalWeakIsAlive(e)
            | TypedExprKind::IsType { expr: e, .. }
            | TypedExprKind::AsType { expr: e, .. }
            | TypedExprKind::MakeIntEnum { value: e, .. }
            | TypedExprKind::UnboxIntEnum(e)
            | TypedExprKind::MakeCell(e)
            | TypedExprKind::DerefCell(e)
            | TypedExprKind::NewArray { size: e, .. }
            | TypedExprKind::NewIntEnumArray { size: e, .. }
            | TypedExprKind::StackAlloc { size: e, .. }
            | TypedExprKind::MemoryToBytes(e)
            | TypedExprKind::PinCallback { func: e, .. } => self.scan_expr(e),
            TypedExprKind::MakeWeak(opt) => {
                if let Some(e) = opt {
                    self.scan_expr(e);
                }
            }
            TypedExprKind::Binary { left, right, .. }
            | TypedExprKind::NullCoalesce { left, right }
            | TypedExprKind::IndexGet {
                object: left,
                index: right,
            }
            | TypedExprKind::MemoryFromBytes {
                bytes: left,
                offset: right,
                ..
            } => {
                self.scan_expr(left);
                self.scan_expr(right);
            }
            TypedExprKind::Assign { target, value, .. } => {
                self.scan_target(target);
                self.scan_expr(value);
            }
            TypedExprKind::Update { target, .. } => self.scan_target(target),
            TypedExprKind::NullConditionalMethod { receiver, args, .. }
            | TypedExprKind::NullConditionalVirtual { receiver, args, .. }
            | TypedExprKind::NullConditionalInterface { receiver, args, .. }
            | TypedExprKind::CallMethod { receiver, args, .. }
            | TypedExprKind::CallVirtual { receiver, args, .. }
            | TypedExprKind::CallInterface { receiver, args, .. } => {
                self.scan_expr(receiver);
                for a in args {
                    self.scan_expr(a);
                }
            }
            TypedExprKind::CatchExpr {
                expr: inner,
                handler_stmts,
                handler_tail,
                ..
            } => {
                self.scan_expr(inner);
                self.scan_stmts(handler_stmts);
                if let Some(t) = handler_tail {
                    self.scan_expr(t);
                }
            }
            TypedExprKind::WhenExpr { subject, arms, .. } => {
                if let Some(s) = subject {
                    self.scan_expr(s);
                }
                for arm in arms {
                    for p in &arm.patterns {
                        match p {
                            TypedWhenPattern::Equals(e) | TypedWhenPattern::Cond(e) => {
                                self.scan_expr(e)
                            }
                            TypedWhenPattern::Wildcard
                            | TypedWhenPattern::Binding
                            | TypedWhenPattern::EnumVariant { .. } => {}
                        }
                    }
                    if let Some(g) = &arm.guard {
                        self.scan_expr(g);
                    }
                    self.scan_stmts(&arm.stmts);
                    if let Some(t) = &arm.tail {
                        self.scan_expr(t);
                    }
                }
            }
            TypedExprKind::BuiltinIndexSet {
                object,
                index,
                value,
                ..
            } => {
                self.scan_expr(object);
                self.scan_expr(index);
                self.scan_expr(value);
            }
            TypedExprKind::IndexerSet {
                receiver,
                index,
                value,
                ..
            } => {
                self.scan_expr(receiver);
                self.scan_expr(index);
                self.scan_expr(value);
            }
            TypedExprKind::StructIndexerSet {
                owner,
                index,
                value,
                ..
            } => {
                self.scan_target(owner);
                self.scan_expr(index);
                self.scan_expr(value);
            }
            TypedExprKind::BlockExpr { stmts, tail } => {
                self.scan_stmts(stmts);
                self.scan_expr(tail);
            }
            TypedExprKind::PropertySet {
                receiver, value, ..
            } => {
                if let Some(r) = receiver {
                    self.scan_expr(r);
                }
                self.scan_expr(value);
            }
            TypedExprKind::StructPropertySet { owner, value, .. } => {
                self.scan_target(owner);
                self.scan_expr(value);
            }
            TypedExprKind::PropertyUpdate { receiver, .. } => {
                if let Some(r) = receiver {
                    self.scan_expr(r);
                }
            }
            TypedExprKind::StructPropertyUpdate { owner, .. } => {
                self.scan_target(owner);
            }
            TypedExprKind::CallFunc { args, .. }
            | TypedExprKind::CallStd { args, .. }
            | TypedExprKind::NewObject { args, .. }
            | TypedExprKind::NewStruct { args, .. }
            | TypedExprKind::MakeEnum { args, .. }
            | TypedExprKind::CallExtern { args, .. } => {
                for a in args {
                    self.scan_expr(a);
                }
            }
            TypedExprKind::WithStruct { base, updates } => {
                self.scan_expr(base);
                for (_, val) in updates {
                    self.scan_expr(val);
                }
            }
            TypedExprKind::ArrayLit { elements, .. } => {
                for e in elements {
                    self.scan_expr(e);
                }
            }
        }
    }
}

fn count_global_decls_stmts(stmts: &[TypedStmt], counts: &mut HashMap<u16, usize>, nested: bool, nested_slots: &mut HashSet<u16>) {
    for s in stmts {
        match s {
            TypedStmt::GlobalDecl { slot, .. } => {
                *counts.entry(*slot).or_insert(0) += 1;
                if nested {
                    nested_slots.insert(*slot);
                }
            }
            TypedStmt::Block(inner) => count_global_decls_stmts(inner, counts, true, nested_slots),
            TypedStmt::If {
                then_branch,
                else_branch,
                ..
            } => {
                count_global_decls_stmts(std::slice::from_ref(then_branch), counts, true, nested_slots);
                if let Some(eb) = else_branch {
                    count_global_decls_stmts(std::slice::from_ref(eb), counts, true, nested_slots);
                }
            }
            TypedStmt::While { body, .. } => {
                count_global_decls_stmts(std::slice::from_ref(body), counts, true, nested_slots);
            }
            TypedStmt::For { init, body, .. } => {
                if let Some(i) = init {
                    count_global_decls_stmts(std::slice::from_ref(i), counts, true, nested_slots);
                }
                count_global_decls_stmts(std::slice::from_ref(body), counts, true, nested_slots);
            }
            TypedStmt::Try {
                try_block,
                catch_block,
                finally_block,
                ..
            } => {
                count_global_decls_stmts(try_block, counts, true, nested_slots);
                if let Some(cb) = catch_block {
                    count_global_decls_stmts(cb, counts, true, nested_slots);
                }
                if let Some(fb) = finally_block {
                    count_global_decls_stmts(fb, counts, true, nested_slots);
                }
            }
            _ => {}
        }
    }
}

struct HirOptimizer<'a> {
    devirt: &'a DevirtTables,
    is_repl: bool,
    unsafe_locals: HashSet<String>,
    unsafe_globals: &'a HashSet<u16>,
    global_consts: HashMap<u16, ConstVal>,
    env: ConstEnv,
}

impl<'a> HirOptimizer<'a> {
    fn opt_stmts(&mut self, stmts: Vec<TypedStmt>, is_top_level: bool) -> Vec<TypedStmt> {
        let mut out = Vec::with_capacity(stmts.len());
        let mut seen_non_global_decl = false;
        for stmt in stmts {
            if is_top_level && !matches!(stmt, TypedStmt::GlobalDecl { .. }) {
                seen_non_global_decl = true;
            }
            let opt = self.opt_stmt(stmt, is_top_level && !seen_non_global_decl);
            if matches!(&opt, TypedStmt::Block(inner) if inner.is_empty()) {
                continue;
            }
            let terminates = stmt_always_terminates(&opt);
            out.push(opt);
            if terminates {
                break;
            }
        }
        out
    }

    fn opt_stmt(&mut self, stmt: TypedStmt, allow_global_const_record: bool) -> TypedStmt {
        match stmt {
            TypedStmt::LocalDecl {
                name,
                ty,
                is_const,
                is_weak,
                effectively_immutable,
                init,
            } => {
                let opt_init = init.map(|e| self.opt_expr(e));
                let can_prop = (is_const || effectively_immutable)
                    && !is_weak
                    && !self.unsafe_locals.contains(&name)
                    && is_scalar_const_type(&ty);
                if can_prop {
                    if let Some(val) = opt_init.as_ref().and_then(ConstVal::from_expr) {
                        self.env.set_const(name.clone(), val);
                    } else {
                        self.env.set_non_const(name.clone());
                    }
                } else {
                    self.env.set_non_const(name.clone());
                }
                TypedStmt::LocalDecl {
                    name,
                    ty,
                    is_const,
                    is_weak,
                    effectively_immutable,
                    init: opt_init,
                }
            }
            TypedStmt::GlobalDecl {
                slot,
                ty,
                is_const,
                is_weak,
                effectively_immutable,
                init,
            } => {
                let opt_init = init.map(|e| self.opt_expr(e));
                if !self.is_repl
                    && allow_global_const_record
                    && is_const
                    && !is_weak
                    && !self.unsafe_globals.contains(&slot)
                    && is_scalar_const_type(&ty)
                {
                    if let Some(val) = opt_init.as_ref().and_then(ConstVal::from_expr) {
                        self.global_consts.insert(slot, val);
                    }
                }
                TypedStmt::GlobalDecl {
                    slot,
                    ty,
                    is_const,
                    is_weak,
                    effectively_immutable,
                    init: opt_init,
                }
            }
            TypedStmt::Block(stmts) => {
                self.env.push_scope();
                let opt = self.opt_stmts(stmts, false);
                self.env.pop_scope();
                TypedStmt::Block(opt)
            }
            TypedStmt::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.env.push_scope();
                let opt_cond = self.opt_expr(cond);
                let opt_then = self.opt_stmt(*then_branch, false);
                self.env.pop_scope();

                let opt_else = else_branch.map(|eb| {
                    self.env.push_scope();
                    let opt = self.opt_stmt(*eb, false);
                    self.env.pop_scope();
                    Box::new(opt)
                });

                match opt_cond.kind {
                    TypedExprKind::Bool(true) => wrap_in_block_if_needed(opt_then),
                    TypedExprKind::Bool(false) => match opt_else {
                        Some(eb) => wrap_in_block_if_needed(*eb),
                        None => TypedStmt::Block(Vec::new()),
                    },
                    _ => TypedStmt::If {
                        cond: opt_cond,
                        then_branch: Box::new(opt_then),
                        else_branch: opt_else,
                    },
                }
            }
            TypedStmt::While { cond, body } => {
                self.env.push_scope();
                let opt_cond = self.opt_expr(cond);
                let opt_body = self.opt_stmt(*body, false);
                self.env.pop_scope();

                if matches!(opt_cond.kind, TypedExprKind::Bool(false)) {
                    TypedStmt::Block(Vec::new())
                } else {
                    TypedStmt::While {
                        cond: opt_cond,
                        body: Box::new(opt_body),
                    }
                }
            }
            TypedStmt::For {
                init,
                cond,
                step,
                body,
            } => {
                self.env.push_scope();
                let opt_init = init.map(|s| Box::new(self.opt_stmt(*s, false)));
                let opt_cond = cond.map(|c| self.opt_expr(c));
                let opt_step = step.map(|s| self.opt_expr(s));
                let opt_body = Box::new(self.opt_stmt(*body, false));
                self.env.pop_scope();

                if opt_cond
                    .as_ref()
                    .is_some_and(|c| matches!(c.kind, TypedExprKind::Bool(false)))
                {
                    match opt_init {
                        Some(init_stmt) => wrap_in_block_if_needed(*init_stmt),
                        None => TypedStmt::Block(Vec::new()),
                    }
                } else {
                    TypedStmt::For {
                        init: opt_init,
                        cond: opt_cond,
                        step: opt_step,
                        body: opt_body,
                    }
                }
            }
            TypedStmt::Break => TypedStmt::Break,
            TypedStmt::Continue => TypedStmt::Continue,
            TypedStmt::Return(opt) => TypedStmt::Return(opt.map(|e| self.opt_expr(e))),
            TypedStmt::Try {
                try_block,
                catch_var,
                catch_class_id,
                catch_block,
                finally_block,
            } => {
                self.env.push_scope();
                let opt_try = self.opt_stmts(try_block, false);
                self.env.pop_scope();

                let opt_catch = catch_block.map(|cb| {
                    self.env.push_scope();
                    if let Some(cv) = &catch_var {
                        self.env.set_non_const(cv.clone());
                    }
                    let opt = self.opt_stmts(cb, false);
                    self.env.pop_scope();
                    opt
                });

                let opt_finally = finally_block.map(|fb| {
                    self.env.push_scope();
                    let opt = self.opt_stmts(fb, false);
                    self.env.pop_scope();
                    opt
                });

                TypedStmt::Try {
                    try_block: opt_try,
                    catch_var,
                    catch_class_id,
                    catch_block: opt_catch,
                    finally_block: opt_finally,
                }
            }
            TypedStmt::Throw(e) => TypedStmt::Throw(self.opt_expr(e)),
            TypedStmt::ExprStmt(e) => TypedStmt::ExprStmt(self.opt_expr(e)),
        }
    }

    fn opt_target(&mut self, target: TypedTarget) -> TypedTarget {
        match target {
            TypedTarget::Local(n) => TypedTarget::Local(n),
            TypedTarget::Global(s) => TypedTarget::Global(s),
            TypedTarget::Upvalue(u) => TypedTarget::Upvalue(u),
            TypedTarget::Field { object, field_idx } => TypedTarget::Field {
                object: Box::new(self.opt_expr(*object)),
                field_idx,
            },
            TypedTarget::StructField { owner, field_idx } => TypedTarget::StructField {
                owner: Box::new(self.opt_target(*owner)),
                field_idx,
            },
            TypedTarget::Index { object, index } => TypedTarget::Index {
                object: Box::new(self.opt_expr(*object)),
                index: Box::new(self.opt_expr(*index)),
            },
        }
    }

    fn opt_expr(&mut self, expr: TypedExpr) -> TypedExpr {
        let ty = expr.ty;
        let span = expr.span;
        let kind = match expr.kind {
            TypedExprKind::Num(nv) => TypedExprKind::Num(nv),
            TypedExprKind::Bool(b) => TypedExprKind::Bool(b),
            TypedExprKind::String(s) => TypedExprKind::String(s),
            TypedExprKind::Null => TypedExprKind::Null,
            TypedExprKind::This => TypedExprKind::This,
            TypedExprKind::LocalCell(n) => TypedExprKind::LocalCell(n),
            TypedExprKind::UpvalueCell(u) => TypedExprKind::UpvalueCell(u),
            TypedExprKind::UpvalueGet { idx, is_weak } => TypedExprKind::UpvalueGet { idx, is_weak },
            TypedExprKind::MakeClosure { func_id, captures } => {
                TypedExprKind::MakeClosure { func_id, captures }
            }
            TypedExprKind::LocalGet { name, is_weak } => {
                if !is_weak && !self.unsafe_locals.contains(&name) {
                    if let Some(cv) = self.env.get(&name).cloned() {
                        return cv.into_expr(ty, span);
                    }
                }
                TypedExprKind::LocalGet { name, is_weak }
            }
            TypedExprKind::GlobalGet { slot, is_weak } => {
                if !self.is_repl && !is_weak && !self.unsafe_globals.contains(&slot) {
                    if let Some(cv) = self.global_consts.get(&slot).cloned() {
                        return cv.into_expr(ty, span);
                    }
                }
                TypedExprKind::GlobalGet { slot, is_weak }
            }
            TypedExprKind::CallClosure { callee, args } => TypedExprKind::CallClosure {
                callee: Box::new(self.opt_expr(*callee)),
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::CastNum {
                expr: inner,
                from,
                to,
            } => {
                let inner = self.opt_expr(*inner);
                if from == to {
                    return TypedExpr::new(inner.kind, ty, span);
                }
                if let TypedExprKind::Num(nv) = inner.kind {
                    return TypedExpr::new(TypedExprKind::Num(cast_num_val(nv, to)), ty, span);
                }
                TypedExprKind::CastNum {
                    expr: Box::new(inner),
                    from,
                    to,
                }
            }
            TypedExprKind::ToString(inner) => {
                let inner = self.opt_expr(*inner);
                match inner.kind {
                    TypedExprKind::Num(nv) => TypedExprKind::String(nv.to_string()),
                    TypedExprKind::Bool(b) => TypedExprKind::String(b.to_string()),
                    TypedExprKind::String(s) => TypedExprKind::String(s),
                    TypedExprKind::Null => TypedExprKind::String("null".to_string()),
                    other => TypedExprKind::ToString(Box::new(TypedExpr::new(
                        other,
                        inner.ty,
                        inner.span,
                    ))),
                }
            }
            TypedExprKind::Unary { op, expr: inner } => {
                let inner = self.opt_expr(*inner);
                match (op, inner.kind) {
                    (TypedUnaryOp::NegNum(_), TypedExprKind::Num(nv)) => {
                        TypedExprKind::Num(num_neg(nv))
                    }
                    (TypedUnaryOp::BitNot(_), TypedExprKind::Num(nv)) => {
                        TypedExprKind::Num(num_bitnot(nv))
                    }
                    (TypedUnaryOp::Not, TypedExprKind::Bool(b)) => TypedExprKind::Bool(!b),
                    (
                        TypedUnaryOp::Not,
                        TypedExprKind::Unary {
                            op: TypedUnaryOp::Not,
                            expr: double_inner,
                        },
                    ) => {
                        return TypedExpr::new(double_inner.kind, ty, span);
                    }
                    (_, other) => TypedExprKind::Unary {
                        op,
                        expr: Box::new(TypedExpr::new(other, inner.ty, inner.span)),
                    },
                }
            }
            TypedExprKind::Binary { op, left, right } => {
                let left = self.opt_expr(*left);
                // Short-circuit fold before evaluating/keeping `right` if `left` decides result.
                match op {
                    TypedBinOp::And => match left.kind {
                        TypedExprKind::Bool(false) => {
                            return TypedExpr::new(TypedExprKind::Bool(false), ty, span);
                        }
                        TypedExprKind::Bool(true) => {
                            let right = self.opt_expr(*right);
                            return TypedExpr::new(right.kind, ty, span);
                        }
                        _ => {
                            let right = self.opt_expr(*right);
                            return TypedExpr::new(
                                TypedExprKind::Binary {
                                    op,
                                    left: Box::new(left),
                                    right: Box::new(right),
                                },
                                ty,
                                span,
                            );
                        }
                    },
                    TypedBinOp::Or => match left.kind {
                        TypedExprKind::Bool(true) => {
                            return TypedExpr::new(TypedExprKind::Bool(true), ty, span);
                        }
                        TypedExprKind::Bool(false) => {
                            let right = self.opt_expr(*right);
                            return TypedExpr::new(right.kind, ty, span);
                        }
                        _ => {
                            let right = self.opt_expr(*right);
                            return TypedExpr::new(
                                TypedExprKind::Binary {
                                    op,
                                    left: Box::new(left),
                                    right: Box::new(right),
                                },
                                ty,
                                span,
                            );
                        }
                    },
                    _ => {}
                }
                let right = self.opt_expr(*right);
                if let Some(folded) = fold_binary(op, &left, &right) {
                    return TypedExpr::new(folded, ty, span);
                }
                if let Some(simplified) = simplify_binary_algebraic(op, left, right, &ty, span) {
                    return simplified;
                } else {
                    unreachable!("simplify_binary_algebraic always returns Some");
                }
            }
            TypedExprKind::Assign {
                target,
                op,
                value,
                compound_op,
                is_weak_target,
            } => TypedExprKind::Assign {
                target: self.opt_target(target),
                op,
                value: Box::new(self.opt_expr(*value)),
                compound_op,
                is_weak_target,
            },
            TypedExprKind::Update {
                target,
                op,
                prefix,
                num_kind,
            } => TypedExprKind::Update {
                target: self.opt_target(target),
                op,
                prefix,
                num_kind,
            },
            TypedExprKind::FieldGet {
                object,
                field_idx,
                is_weak,
            } => TypedExprKind::FieldGet {
                object: Box::new(self.opt_expr(*object)),
                field_idx,
                is_weak,
            },
            TypedExprKind::ArrayLength(inner) => {
                TypedExprKind::ArrayLength(Box::new(self.opt_expr(*inner)))
            }
            TypedExprKind::StringLength(inner) => {
                let inner = self.opt_expr(*inner);
                if let TypedExprKind::String(s) = inner.kind {
                    TypedExprKind::Num(NumVal::Int(s.chars().count() as i32))
                } else {
                    TypedExprKind::StringLength(Box::new(inner))
                }
            }
            TypedExprKind::WeakTarget(inner) => {
                TypedExprKind::WeakTarget(Box::new(self.opt_expr(*inner)))
            }
            TypedExprKind::WeakIsAlive(inner) => {
                TypedExprKind::WeakIsAlive(Box::new(self.opt_expr(*inner)))
            }
            TypedExprKind::NullConditionalField {
                object,
                field_idx,
                is_weak,
            } => {
                let object = self.opt_expr(*object);
                if matches!(object.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    TypedExprKind::NullConditionalField {
                        object: Box::new(object),
                        field_idx,
                        is_weak,
                    }
                }
            }
            TypedExprKind::NullConditionalArrayLen(inner) => {
                let inner = self.opt_expr(*inner);
                if matches!(inner.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    TypedExprKind::NullConditionalArrayLen(Box::new(inner))
                }
            }
            TypedExprKind::NullConditionalStringLen(inner) => {
                let inner = self.opt_expr(*inner);
                if matches!(inner.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    TypedExprKind::NullConditionalStringLen(Box::new(inner))
                }
            }
            TypedExprKind::NullConditionalWeakTarget(inner) => {
                let inner = self.opt_expr(*inner);
                if matches!(inner.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    TypedExprKind::NullConditionalWeakTarget(Box::new(inner))
                }
            }
            TypedExprKind::NullConditionalWeakIsAlive(inner) => {
                let inner = self.opt_expr(*inner);
                if matches!(inner.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    TypedExprKind::NullConditionalWeakIsAlive(Box::new(inner))
                }
            }
            TypedExprKind::NullConditionalMethod {
                receiver,
                func_id,
                args,
            } => {
                let receiver = self.opt_expr(*receiver);
                if matches!(receiver.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    TypedExprKind::NullConditionalMethod {
                        receiver: Box::new(receiver),
                        func_id,
                        args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
                    }
                }
            }
            TypedExprKind::NullConditionalVirtual {
                receiver,
                vtable_slot,
                args,
            } => {
                let receiver = self.opt_expr(*receiver);
                if matches!(receiver.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    let args: Vec<TypedExpr> =
                        args.into_iter().map(|a| self.opt_expr(a)).collect();
                    if !self.is_repl {
                        if let Some(func_id) = self.devirt.resolve_virtual(&receiver.ty, vtable_slot)
                        {
                            return TypedExpr::new(
                                TypedExprKind::NullConditionalMethod {
                                    receiver: Box::new(receiver),
                                    func_id,
                                    args,
                                },
                                ty,
                                span,
                            );
                        }
                    }
                    TypedExprKind::NullConditionalVirtual {
                        receiver: Box::new(receiver),
                        vtable_slot,
                        args,
                    }
                }
            }
            TypedExprKind::NullConditionalInterface {
                receiver,
                iface_id,
                method_idx,
                args,
            } => {
                let receiver = self.opt_expr(*receiver);
                if matches!(receiver.kind, TypedExprKind::Null) {
                    TypedExprKind::Null
                } else {
                    let args: Vec<TypedExpr> =
                        args.into_iter().map(|a| self.opt_expr(a)).collect();
                    if !self.is_repl {
                        if let Some(func_id) = self.devirt.resolve_iface(iface_id, method_idx) {
                            return TypedExpr::new(
                                TypedExprKind::NullConditionalMethod {
                                    receiver: Box::new(receiver),
                                    func_id,
                                    args,
                                },
                                ty,
                                span,
                            );
                        }
                    }
                    TypedExprKind::NullConditionalInterface {
                        receiver: Box::new(receiver),
                        iface_id,
                        method_idx,
                        args,
                    }
                }
            }
            TypedExprKind::NullCoalesce { left, right } => {
                let left = self.opt_expr(*left);
                match left.kind {
                    TypedExprKind::Null => {
                        let right = self.opt_expr(*right);
                        return TypedExpr::new(right.kind, ty, span);
                    }
                    TypedExprKind::Num(_) | TypedExprKind::Bool(_) | TypedExprKind::String(_) => {
                        return TypedExpr::new(left.kind, ty, span);
                    }
                    _ => {
                        let right = self.opt_expr(*right);
                        TypedExprKind::NullCoalesce {
                            left: Box::new(left),
                            right: Box::new(right),
                        }
                    }
                }
            }
            TypedExprKind::CatchExpr {
                expr: inner,
                catch_var,
                handler_stmts,
                handler_tail,
            } => {
                self.env.push_scope();
                let inner = Box::new(self.opt_expr(*inner));
                self.env.pop_scope();

                self.env.push_scope();
                if let Some(cv) = &catch_var {
                    self.env.set_non_const(cv.clone());
                }
                let handler_stmts = self.opt_stmts(handler_stmts, false);
                let handler_tail = handler_tail.map(|t| Box::new(self.opt_expr(*t)));
                self.env.pop_scope();

                TypedExprKind::CatchExpr {
                    expr: inner,
                    catch_var,
                    handler_stmts,
                    handler_tail,
                }
            }
            TypedExprKind::WhenExpr {
                subject,
                arms,
                result_is_void,
            } => {
                let subject = subject.map(|s| Box::new(self.opt_expr(*s)));
                let arms = arms
                    .into_iter()
                    .map(|arm| {
                        self.env.push_scope();
                        if let Some(b) = &arm.binding {
                            self.env.set_non_const(b.clone());
                        }
                        let patterns = arm
                            .patterns
                            .into_iter()
                            .map(|p| match p {
                                TypedWhenPattern::EnumVariant {
                                    variant_idx,
                                    bindings,
                                } => {
                                    for b in bindings.iter().flatten() {
                                        self.env.set_non_const(b.clone());
                                    }
                                    TypedWhenPattern::EnumVariant {
                                        variant_idx,
                                        bindings,
                                    }
                                }
                                TypedWhenPattern::Equals(e) => {
                                    TypedWhenPattern::Equals(self.opt_expr(e))
                                }
                                TypedWhenPattern::Cond(e) => {
                                    TypedWhenPattern::Cond(self.opt_expr(e))
                                }
                                TypedWhenPattern::Wildcard => TypedWhenPattern::Wildcard,
                                TypedWhenPattern::Binding => TypedWhenPattern::Binding,
                            })
                            .collect();
                        let guard = arm.guard.map(|g| self.opt_expr(g));
                        let stmts = self.opt_stmts(arm.stmts, false);
                        let tail = arm.tail.map(|t| Box::new(self.opt_expr(*t)));
                        self.env.pop_scope();
                        TypedWhenArm {
                            patterns,
                            binding: arm.binding,
                            guard,
                            stmts,
                            tail,
                        }
                    })
                    .collect();
                TypedExprKind::WhenExpr {
                    subject,
                    arms,
                    result_is_void,
                }
            }
            TypedExprKind::IsType {
                expr: inner,
                test,
                binding,
            } => {
                let inner = Box::new(self.opt_expr(*inner));
                if let Some(b) = &binding {
                    self.env.set_non_const(b.clone());
                }
                TypedExprKind::IsType {
                    expr: inner,
                    test,
                    binding,
                }
            }
            TypedExprKind::AsType { expr: inner, test } => TypedExprKind::AsType {
                expr: Box::new(self.opt_expr(*inner)),
                test,
            },
            TypedExprKind::IndexGet { object, index } => TypedExprKind::IndexGet {
                object: Box::new(self.opt_expr(*object)),
                index: Box::new(self.opt_expr(*index)),
            },
            TypedExprKind::BuiltinIndexSet {
                object,
                index,
                value,
                get_std,
                set_std,
                compound_op,
            } => TypedExprKind::BuiltinIndexSet {
                object: Box::new(self.opt_expr(*object)),
                index: Box::new(self.opt_expr(*index)),
                value: Box::new(self.opt_expr(*value)),
                get_std,
                set_std,
                compound_op,
            },
            TypedExprKind::IndexerSet {
                receiver,
                set_func_id,
                get_func_id,
                compound_op,
                index,
                value,
            } => TypedExprKind::IndexerSet {
                receiver: Box::new(self.opt_expr(*receiver)),
                set_func_id,
                get_func_id,
                compound_op,
                index: Box::new(self.opt_expr(*index)),
                value: Box::new(self.opt_expr(*value)),
            },
            TypedExprKind::StructIndexerSet {
                owner,
                set_func_id,
                get_func_id,
                compound_op,
                index,
                value,
            } => TypedExprKind::StructIndexerSet {
                owner: Box::new(self.opt_target(*owner)),
                set_func_id,
                get_func_id,
                compound_op,
                index: Box::new(self.opt_expr(*index)),
                value: Box::new(self.opt_expr(*value)),
            },
            TypedExprKind::BlockExpr { stmts, tail } => {
                self.env.push_scope();
                let stmts = self.opt_stmts(stmts, false);
                let tail = Box::new(self.opt_expr(*tail));
                self.env.pop_scope();
                TypedExprKind::BlockExpr { stmts, tail }
            }
            TypedExprKind::PropertySet {
                dispatch,
                receiver,
                value,
                compound_op,
            } => {
                let receiver = receiver.map(|r| Box::new(self.opt_expr(*r)));
                let dispatch = if !self.is_repl {
                    self.devirt
                        .resolve_property_dispatch(dispatch, receiver.as_ref().map(|r| &r.ty))
                } else {
                    dispatch
                };
                TypedExprKind::PropertySet {
                    dispatch,
                    receiver,
                    value: Box::new(self.opt_expr(*value)),
                    compound_op,
                }
            }
            TypedExprKind::StructPropertySet {
                owner,
                set_func_id,
                get_func_id,
                compound_op,
                value,
            } => TypedExprKind::StructPropertySet {
                owner: Box::new(self.opt_target(*owner)),
                set_func_id,
                get_func_id,
                compound_op,
                value: Box::new(self.opt_expr(*value)),
            },
            TypedExprKind::PropertyUpdate {
                dispatch,
                receiver,
                op,
                prefix,
                num_kind,
            } => {
                let receiver = receiver.map(|r| Box::new(self.opt_expr(*r)));
                let dispatch = if !self.is_repl {
                    self.devirt
                        .resolve_property_dispatch(dispatch, receiver.as_ref().map(|r| &r.ty))
                } else {
                    dispatch
                };
                TypedExprKind::PropertyUpdate {
                    dispatch,
                    receiver,
                    op,
                    prefix,
                    num_kind,
                }
            }
            TypedExprKind::StructPropertyUpdate {
                owner,
                set_func_id,
                get_func_id,
                op,
                prefix,
                num_kind,
            } => TypedExprKind::StructPropertyUpdate {
                owner: Box::new(self.opt_target(*owner)),
                set_func_id,
                get_func_id,
                op,
                prefix,
                num_kind,
            },
            TypedExprKind::CallFunc { func_id, args } => TypedExprKind::CallFunc {
                func_id,
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::CallMethod {
                receiver,
                func_id,
                args,
            } => TypedExprKind::CallMethod {
                receiver: Box::new(self.opt_expr(*receiver)),
                func_id,
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::CallVirtual {
                receiver,
                vtable_slot,
                args,
            } => {
                let receiver = self.opt_expr(*receiver);
                let args: Vec<TypedExpr> = args.into_iter().map(|a| self.opt_expr(a)).collect();
                if !self.is_repl {
                    if let Some(func_id) = self.devirt.resolve_virtual(&receiver.ty, vtable_slot) {
                        return TypedExpr::new(
                            TypedExprKind::CallMethod {
                                receiver: Box::new(receiver),
                                func_id,
                                args,
                            },
                            ty,
                            span,
                        );
                    }
                }
                TypedExprKind::CallVirtual {
                    receiver: Box::new(receiver),
                    vtable_slot,
                    args,
                }
            }
            TypedExprKind::CallInterface {
                receiver,
                iface_id,
                method_idx,
                args,
            } => {
                let receiver = self.opt_expr(*receiver);
                let args: Vec<TypedExpr> = args.into_iter().map(|a| self.opt_expr(a)).collect();
                if !self.is_repl {
                    if let Some(func_id) = self.devirt.resolve_iface(iface_id, method_idx) {
                        return TypedExpr::new(
                            TypedExprKind::CallMethod {
                                receiver: Box::new(receiver),
                                func_id,
                                args,
                            },
                            ty,
                            span,
                        );
                    }
                }
                TypedExprKind::CallInterface {
                    receiver: Box::new(receiver),
                    iface_id,
                    method_idx,
                    args,
                }
            }
            TypedExprKind::CallStd { symbol, args } => TypedExprKind::CallStd {
                symbol,
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::NewObject {
                class_id,
                ctor_id,
                args,
            } => TypedExprKind::NewObject {
                class_id,
                ctor_id,
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::MakeWeak(opt) => {
                TypedExprKind::MakeWeak(opt.map(|e| Box::new(self.opt_expr(*e))))
            }
            TypedExprKind::NewStruct {
                class_id,
                ctor_id,
                args,
            } => TypedExprKind::NewStruct {
                class_id,
                ctor_id,
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::WithStruct { base, updates } => TypedExprKind::WithStruct {
                base: Box::new(self.opt_expr(*base)),
                updates: updates
                    .into_iter()
                    .map(|(idx, val)| (idx, self.opt_expr(val)))
                    .collect(),
            },
            TypedExprKind::MakeEnum {
                enum_id,
                variant_idx,
                args,
            } => TypedExprKind::MakeEnum {
                enum_id,
                variant_idx,
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::MakeIntEnum { enum_id, value } => TypedExprKind::MakeIntEnum {
                enum_id,
                value: Box::new(self.opt_expr(*value)),
            },
            TypedExprKind::UnboxIntEnum(inner) => {
                TypedExprKind::UnboxIntEnum(Box::new(self.opt_expr(*inner)))
            }
            TypedExprKind::MakeCell(inner) => {
                TypedExprKind::MakeCell(Box::new(self.opt_expr(*inner)))
            }
            TypedExprKind::DerefCell(inner) => {
                TypedExprKind::DerefCell(Box::new(self.opt_expr(*inner)))
            }
            TypedExprKind::NewArray { elem_ty, size } => TypedExprKind::NewArray {
                elem_ty,
                size: Box::new(self.opt_expr(*size)),
            },
            TypedExprKind::NewIntEnumArray { enum_id, size } => TypedExprKind::NewIntEnumArray {
                enum_id,
                size: Box::new(self.opt_expr(*size)),
            },
            TypedExprKind::StackAlloc { elem_ty, size } => TypedExprKind::StackAlloc {
                elem_ty,
                size: Box::new(self.opt_expr(*size)),
            },
            TypedExprKind::ArrayLit { elem_ty, elements } => TypedExprKind::ArrayLit {
                elem_ty,
                elements: elements.into_iter().map(|e| self.opt_expr(e)).collect(),
            },
            TypedExprKind::MemoryToBytes(inner) => {
                TypedExprKind::MemoryToBytes(Box::new(self.opt_expr(*inner)))
            }
            TypedExprKind::MemoryFromBytes {
                target_ty,
                bytes,
                offset,
            } => TypedExprKind::MemoryFromBytes {
                target_ty,
                bytes: Box::new(self.opt_expr(*bytes)),
                offset: Box::new(self.opt_expr(*offset)),
            },
            TypedExprKind::CallExtern {
                extern_id,
                variadic_sig_id,
                args,
            } => TypedExprKind::CallExtern {
                extern_id,
                variadic_sig_id,
                args: args.into_iter().map(|a| self.opt_expr(a)).collect(),
            },
            TypedExprKind::PinCallback { sig_id, func } => TypedExprKind::PinCallback {
                sig_id,
                func: Box::new(self.opt_expr(*func)),
            },
        };
        TypedExpr::new(kind, ty, span)
    }
}

fn wrap_in_block_if_needed(stmt: TypedStmt) -> TypedStmt {
    match stmt {
        TypedStmt::Block(_) => stmt,
        other => TypedStmt::Block(vec![other]),
    }
}

fn stmt_always_terminates(stmt: &TypedStmt) -> bool {
    match stmt {
        TypedStmt::Return(_) | TypedStmt::Throw(_) | TypedStmt::Break | TypedStmt::Continue => {
            true
        }
        TypedStmt::Block(stmts) => stmts.iter().any(stmt_always_terminates),
        TypedStmt::If {
            then_branch,
            else_branch: Some(eb),
            ..
        } => stmt_always_terminates(then_branch) && stmt_always_terminates(eb),
        TypedStmt::Try {
            try_block,
            catch_block,
            finally_block,
            ..
        } => {
            let fin_terminates = finally_block
                .as_ref()
                .is_some_and(|fb| fb.iter().any(stmt_always_terminates));
            let body_terminates = match catch_block {
                Some(cb) => {
                    try_block.iter().any(stmt_always_terminates)
                        && cb.iter().any(stmt_always_terminates)
                }
                None => try_block.iter().any(stmt_always_terminates),
            };
            fin_terminates || body_terminates
        }
        _ => false,
    }
}

fn fold_binary(op: TypedBinOp, left: &TypedExpr, right: &TypedExpr) -> Option<TypedExprKind> {
    match (op, &left.kind, &right.kind) {
        (TypedBinOp::AddNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            Some(TypedExprKind::Num(num_add(*a, *b)))
        }
        (TypedBinOp::SubNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            Some(TypedExprKind::Num(num_sub(*a, *b)))
        }
        (TypedBinOp::MulNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            Some(TypedExprKind::Num(num_mul(*a, *b)))
        }
        (TypedBinOp::DivNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            num_div(*a, *b).ok().map(TypedExprKind::Num)
        }
        (TypedBinOp::ModNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            num_rem(*a, *b).ok().map(TypedExprKind::Num)
        }
        (TypedBinOp::BitAnd(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk && !nk.is_float() =>
        {
            Some(TypedExprKind::Num(num_bitand(*a, *b)))
        }
        (TypedBinOp::BitOr(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk && !nk.is_float() =>
        {
            Some(TypedExprKind::Num(num_bitor(*a, *b)))
        }
        (TypedBinOp::BitXor(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk && !nk.is_float() =>
        {
            Some(TypedExprKind::Num(num_bitxor(*a, *b)))
        }
        (TypedBinOp::Shl(nk), TypedExprKind::Num(a), TypedExprKind::Num(NumVal::Int(cnt)))
            if a.num_kind() == nk && !nk.is_float() =>
        {
            Some(TypedExprKind::Num(num_shl(*a, *cnt)))
        }
        (TypedBinOp::Shr(nk), TypedExprKind::Num(a), TypedExprKind::Num(NumVal::Int(cnt)))
            if a.num_kind() == nk && !nk.is_float() =>
        {
            Some(TypedExprKind::Num(num_shr(*a, *cnt)))
        }
        (TypedBinOp::LtNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            Some(TypedExprKind::Bool(num_cmp_lt(*a, *b)))
        }
        (TypedBinOp::LeNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            Some(TypedExprKind::Bool(num_cmp_le(*a, *b)))
        }
        (TypedBinOp::GtNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            Some(TypedExprKind::Bool(num_cmp_gt(*a, *b)))
        }
        (TypedBinOp::GeNum(nk), TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == nk && b.num_kind() == nk =>
        {
            Some(TypedExprKind::Bool(num_cmp_ge(*a, *b)))
        }
        (TypedBinOp::ConcatString, TypedExprKind::String(a), TypedExprKind::String(b)) => {
            let mut s = String::with_capacity(a.len() + b.len());
            s.push_str(a);
            s.push_str(b);
            Some(TypedExprKind::String(s))
        }
        (TypedBinOp::Eq, TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == b.num_kind() =>
        {
            Some(TypedExprKind::Bool(a == b))
        }
        (TypedBinOp::Ne, TypedExprKind::Num(a), TypedExprKind::Num(b))
            if a.num_kind() == b.num_kind() =>
        {
            Some(TypedExprKind::Bool(a != b))
        }
        (TypedBinOp::Eq, TypedExprKind::Bool(a), TypedExprKind::Bool(b)) => {
            Some(TypedExprKind::Bool(a == b))
        }
        (TypedBinOp::Ne, TypedExprKind::Bool(a), TypedExprKind::Bool(b)) => {
            Some(TypedExprKind::Bool(a != b))
        }
        (TypedBinOp::Eq, TypedExprKind::String(a), TypedExprKind::String(b)) => {
            Some(TypedExprKind::Bool(a == b))
        }
        (TypedBinOp::Ne, TypedExprKind::String(a), TypedExprKind::String(b)) => {
            Some(TypedExprKind::Bool(a != b))
        }
        (TypedBinOp::Eq, TypedExprKind::Null, TypedExprKind::Null) => {
            Some(TypedExprKind::Bool(true))
        }
        (TypedBinOp::Ne, TypedExprKind::Null, TypedExprKind::Null) => {
            Some(TypedExprKind::Bool(false))
        }
        (
            TypedBinOp::Eq,
            TypedExprKind::Null,
            TypedExprKind::Num(_) | TypedExprKind::Bool(_) | TypedExprKind::String(_),
        )
        | (
            TypedBinOp::Eq,
            TypedExprKind::Num(_) | TypedExprKind::Bool(_) | TypedExprKind::String(_),
            TypedExprKind::Null,
        ) => Some(TypedExprKind::Bool(false)),
        (
            TypedBinOp::Ne,
            TypedExprKind::Null,
            TypedExprKind::Num(_) | TypedExprKind::Bool(_) | TypedExprKind::String(_),
        )
        | (
            TypedBinOp::Ne,
            TypedExprKind::Num(_) | TypedExprKind::Bool(_) | TypedExprKind::String(_),
            TypedExprKind::Null,
        ) => Some(TypedExprKind::Bool(true)),
        _ => None,
    }
}

fn simplify_binary_algebraic(
    op: TypedBinOp,
    left: TypedExpr,
    right: TypedExpr,
    ty: &Type,
    span: crate::span::Span,
) -> Option<TypedExpr> {
    let lc = ConstVal::from_expr(&left);
    let rc = ConstVal::from_expr(&right);
    match op {
        TypedBinOp::AddNum(nk) if !nk.is_float() => {
            if rc.as_ref().is_some_and(ConstVal::is_zero_int) {
                return Some(TypedExpr::new(left.kind, ty.clone(), span));
            }
            if lc.as_ref().is_some_and(ConstVal::is_zero_int) {
                return Some(TypedExpr::new(right.kind, ty.clone(), span));
            }
        }
        TypedBinOp::SubNum(nk) if !nk.is_float() => {
            if rc.as_ref().is_some_and(ConstVal::is_zero_int) {
                return Some(TypedExpr::new(left.kind, ty.clone(), span));
            }
        }
        TypedBinOp::MulNum(nk) if !nk.is_float() => {
            if rc.as_ref().is_some_and(ConstVal::is_one_int) {
                return Some(TypedExpr::new(left.kind, ty.clone(), span));
            }
            if lc.as_ref().is_some_and(ConstVal::is_one_int) {
                return Some(TypedExpr::new(right.kind, ty.clone(), span));
            }
        }
        TypedBinOp::DivNum(nk) if !nk.is_float() => {
            if rc.as_ref().is_some_and(ConstVal::is_one_int) {
                return Some(TypedExpr::new(left.kind, ty.clone(), span));
            }
        }
        TypedBinOp::BitOr(nk) | TypedBinOp::BitXor(nk) if !nk.is_float() => {
            if rc.as_ref().is_some_and(ConstVal::is_zero_int) {
                return Some(TypedExpr::new(left.kind, ty.clone(), span));
            }
            if lc.as_ref().is_some_and(ConstVal::is_zero_int) {
                return Some(TypedExpr::new(right.kind, ty.clone(), span));
            }
        }
        TypedBinOp::Shl(nk) | TypedBinOp::Shr(nk) if !nk.is_float() => {
            if matches!(right.kind, TypedExprKind::Num(NumVal::Int(0))) {
                return Some(TypedExpr::new(left.kind, ty.clone(), span));
            }
        }
        TypedBinOp::ConcatString => {
            if matches!(&right.kind, TypedExprKind::String(s) if s.is_empty()) {
                return Some(TypedExpr::new(left.kind, ty.clone(), span));
            }
            if matches!(&left.kind, TypedExprKind::String(s) if s.is_empty()) {
                return Some(TypedExpr::new(right.kind, ty.clone(), span));
            }
        }
        _ => {}
    }
    Some(TypedExpr::new(
        TypedExprKind::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        },
        ty.clone(),
        span,
    ))
}

fn scan_unsafe_globals(program: &TypedProgram) -> HashSet<u16> {
    let mut scan = UnsafeScan::default();
    scan.scan_stmts(&program.top_level);
    for f in &program.functions {
        scan.scan_stmts(&f.body);
    }

    let mut decl_counts: HashMap<u16, usize> = HashMap::new();
    let mut nested_slots: HashSet<u16> = HashSet::new();
    count_global_decls_stmts(
        &program.top_level,
        &mut decl_counts,
        false,
        &mut nested_slots,
    );
    for f in &program.functions {
        count_global_decls_stmts(&f.body, &mut decl_counts, true, &mut nested_slots);
    }

    let mut unsafe_globals = scan.unsafe_globals;
    for (slot, count) in decl_counts {
        if count != 1 || nested_slots.contains(&slot) {
            unsafe_globals.insert(slot);
        }
    }
    unsafe_globals
}

pub fn optimize_program(program: &TypedProgram, is_repl: bool) -> TypedProgram {
    let devirt = if is_repl {
        DevirtTables::empty()
    } else {
        DevirtTables::build(program)
    };
    let unsafe_globals = if is_repl {
        HashSet::new()
    } else {
        scan_unsafe_globals(program)
    };

    // Optimize top_level first so safe top-level `const` GlobalDecls (preceding any non-GlobalDecl)
    // become available for function optimization.
    let mut top_scan = UnsafeScan::default();
    for name in &program.top_level_captured_locals {
        top_scan.unsafe_locals.insert(name.clone());
    }
    top_scan.scan_stmts(&program.top_level);

    let mut top_opt = HirOptimizer {
        devirt: &devirt,
        is_repl,
        unsafe_locals: top_scan.unsafe_locals,
        unsafe_globals: &unsafe_globals,
        global_consts: HashMap::new(),
        env: ConstEnv::new(),
    };
    let opt_top_level = top_opt.opt_stmts(program.top_level.clone(), true);
    let fn_global_consts = if is_repl {
        HashMap::new()
    } else {
        top_opt.global_consts
    };

    let opt_functions = program
        .functions
        .iter()
        .map(|f| {
            let mut fn_scan = UnsafeScan::default();
            for name in &f.captured_locals {
                fn_scan.unsafe_locals.insert(name.clone());
            }
            fn_scan.scan_stmts(&f.body);

            let mut fn_opt = HirOptimizer {
                devirt: &devirt,
                is_repl,
                unsafe_locals: fn_scan.unsafe_locals,
                unsafe_globals: &unsafe_globals,
                global_consts: fn_global_consts.clone(),
                env: ConstEnv::new(),
            };
            let body = fn_opt.opt_stmts(f.body.clone(), false);
            TypedFunc {
                id: f.id,
                name: f.name.clone(),
                param_names: f.param_names.clone(),
                param_count: f.param_count,
                ref_param_indices: f.ref_param_indices.clone(),
                return_ty: f.return_ty.clone(),
                returns_this: f.returns_this,
                has_receiver: f.has_receiver,
                is_closure: f.is_closure,
                captured_locals: f.captured_locals.clone(),
                body,
            }
        })
        .collect();

    TypedProgram {
        classes: program.classes.clone(),
        enums: program.enums.clone(),
        all_struct_class_ids: program.all_struct_class_ids.clone(),
        functions: opt_functions,
        total_globals: program.total_globals,
        global_names: program.global_names.clone(),
        top_level: opt_top_level,
        top_level_captured_locals: program.top_level_captured_locals.clone(),
        entry_func: program.entry_func,
        exception_class_id: program.exception_class_id,
        permission_denied_class_id: program.permission_denied_class_id,
        ffi_exception_class_id: program.ffi_exception_class_id,
        externs: program.externs.clone(),
        variadic_sigs: program.variadic_sigs.clone(),
        callback_sigs: program.callback_sigs.clone(),
    }
}
