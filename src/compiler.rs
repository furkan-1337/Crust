use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::ast::{AssignOp, UpdateOp};
use crate::bytecode::*;
use crate::hir::*;
use crate::optimizer::{optimize_chunk, optimize_hir, OptLevel};
use crate::permissions::PermissionManifest;
use crate::types::{NumKind, NumVal, Type};
use crate::value::DefaultTag;

#[derive(Default)]
struct StdImportTable {
    imports: Vec<String>,
    map: HashMap<&'static str, u16>,
}

impl StdImportTable {
    fn intern(&mut self, symbol: &'static str) -> u16 {
        if let Some(&idx) = self.map.get(symbol) {
            return idx;
        }
        let idx = self.imports.len() as u16;
        self.imports.push(symbol.to_string());
        self.map.insert(symbol, idx);
        idx
    }
}

pub fn compile_program(typed: &TypedProgram) -> CompiledProgram {
    compile_program_with_opt(typed, OptLevel::O1)
}

pub fn compile_program_with_opt(typed: &TypedProgram, opt: OptLevel) -> CompiledProgram {
    let optimized = optimize_hir(typed, opt, false);
    compile_program_with_mode(&optimized, false, opt)
}

pub fn compile_repl_program(typed: &TypedProgram, return_last_expr: bool) -> CompiledProgram {
    compile_repl_program_with_opt(typed, return_last_expr, OptLevel::O1)
}

pub fn compile_repl_program_with_opt(
    typed: &TypedProgram,
    return_last_expr: bool,
    opt: OptLevel,
) -> CompiledProgram {
    let optimized = optimize_hir(typed, opt, true);
    compile_program_with_mode(&optimized, return_last_expr, opt)
}

fn compile_program_with_mode(
    typed: &TypedProgram,
    return_last_expr: bool,
    opt: OptLevel,
) -> CompiledProgram {
    let classes: Vec<ClassMeta> = typed
        .classes
        .iter()
        .map(|c| ClassMeta {
            name: c.name.clone(),
            kind: c.kind,
            layout: c.layout.clone(),
            field_names: c.field_names.clone(),
            field_defaults: c
                .field_types
                .iter()
                .enumerate()
                .map(|(idx, t)| {
                    if c.field_is_weak.get(idx).copied().unwrap_or(false) {
                        DefaultTag::Weak
                    } else {
                        DefaultTag::from_hir_type(t, &typed.classes, &typed.enums)
                    }
                })
                .collect(),
            dtor_chain: c.dtor_chain.clone(),
            ancestors: c.ancestors.clone(),
            vtable: c.vtable.clone(),
            iface_tables: c.iface_tables.clone(),
        })
        .collect();

    let enums = typed
        .enums
        .iter()
        .map(|e| EnumMeta {
            name: e.name.clone(),
            underlying: e.underlying,
            is_flags: e.is_flags,
            variant_values: e.variant_values.clone(),
            variant_names: e.variant_names.clone(),
            iface_tables: e.iface_tables.clone(),
        })
        .collect();

    let struct_class_ids = &typed.all_struct_class_ids;
    let mut std_table = StdImportTable::default();

    let mut functions: Vec<FunctionChunk> = typed
        .functions
        .iter()
        .map(|f| compile_function(f, struct_class_ids, &typed.enums, &mut std_table))
        .collect();

    let mut script = if !typed.top_level.is_empty() || typed.entry_func.is_none() {
        Some(compile_script(
            &typed.top_level,
            &typed.top_level_captured_locals,
            return_last_expr,
            struct_class_ids,
            &typed.enums,
            &mut std_table,
        ))
    } else {
        None
    };

    for chunk in &mut functions {
        optimize_chunk(chunk, &std_table.imports, opt);
    }
    if let Some(ref mut sc) = script {
        optimize_chunk(sc, &std_table.imports, opt);
    }

    let mut program = CompiledProgram {
        classes,
        enums,
        functions,
        global_count: typed.total_globals,
        global_names: typed.global_names.clone(),
        script,
        entry_func: typed.entry_func,
        exception_class_id: typed.exception_class_id,
        permission_denied_class_id: typed.permission_denied_class_id,
        ffi_exception_class_id: typed.ffi_exception_class_id,
        externs: typed.externs.clone(),
        variadic_sigs: typed.variadic_sigs.clone(),
        callback_sigs: typed.callback_sigs.clone(),
        std_imports: std_table.imports,
        manifest: PermissionManifest::empty(),
        optimized: opt.is_optimized(),
    };
    program.manifest = PermissionManifest::extract_from_program(&program);
    program
}

fn compile_function(
    func: &TypedFunc,
    struct_class_ids: &[u16],
    enums: &[TypedEnum],
    std_table: &mut StdImportTable,
) -> FunctionChunk {
    let captured: HashSet<String> = func.captured_locals.iter().cloned().collect();
    let chunk_arity = if func.is_closure {
        func.param_count + 1
    } else {
        func.param_count
    };
    let mut compiler = ChunkCompiler::new(
        func.name.clone(),
        chunk_arity,
        func.has_receiver,
        func.returns_this,
        struct_class_ids,
        enums,
        captured,
        std_table,
    );
    if func.is_closure {
        compiler.alloc_named_local("$closure".to_string());
    }
    for (idx, pname) in func.param_names.iter().enumerate() {
        let slot = compiler.alloc_named_local(pname.clone());
        if compiler.is_captured(pname) && !func.ref_param_indices.contains(&idx) {
            compiler.emit(OpCode::GetLocal(slot), 0);
            compiler.emit(OpCode::NewCell, 0);
            compiler.emit(OpCode::SetLocal(slot), 0);
            compiler.emit(OpCode::Pop, 0);
        }
    }
    for stmt in &func.body {
        compiler.compile_stmt(stmt);
    }
    if func.returns_this {
        compiler.emit(OpCode::GetLocal(0), 0);
        if compiler.is_captured("this") {
            compiler.emit(OpCode::LoadCell, 0);
        }
        compiler.emit(OpCode::Return, 0);
    } else {
        compiler.emit(OpCode::ReturnVoid, 0);
    }
    compiler.finish()
}

fn compile_script(
    stmts: &[TypedStmt],
    captured_locals: &[String],
    return_last_expr: bool,
    struct_class_ids: &[u16],
    enums: &[TypedEnum],
    std_table: &mut StdImportTable,
) -> FunctionChunk {
    let captured: HashSet<String> = captured_locals.iter().cloned().collect();
    let mut compiler = ChunkCompiler::new(
        "$script".to_string(),
        0,
        false,
        false,
        struct_class_ids,
        enums,
        captured,
        std_table,
    );
    let len = stmts.len();
    for (idx, stmt) in stmts.iter().enumerate() {
        let is_last = idx + 1 == len;
        if is_last && return_last_expr {
            if let TypedStmt::ExprStmt(expr) = stmt {
                if expr.ty != Type::Void && expr.ty != Type::Never {
                    let line = expr.span.line;
                    compiler.compile_expr(expr);
                    compiler.emit(OpCode::Return, line);
                    return compiler.finish();
                }
            }
        }
        compiler.compile_stmt(stmt);
    }
    compiler.emit(OpCode::ReturnVoid, 0);
    compiler.finish()
}

struct LoopContext {
    break_jumps: Vec<usize>,
    continue_jumps: Vec<usize>,
    continue_slot_mark: u16,
}

#[derive(Clone)]
enum ProtectedRegion {
    Handler { loop_depth: usize },
    Finally { block: Vec<TypedStmt>, loop_depth: usize },
}

impl ProtectedRegion {
    fn loop_depth(&self) -> usize {
        match self {
            ProtectedRegion::Handler { loop_depth } => *loop_depth,
            ProtectedRegion::Finally { loop_depth, .. } => *loop_depth,
        }
    }
}

enum PreparedTarget {
    Local(u16),
    CapturedLocal(u16),
    Upvalue(u16),
    Global(u16),
    Field { obj_slot: u16, field_idx: u16 },
    Index { arr_slot: u16, idx_slot: u16 },
    StructField { owner: Box<PreparedTarget>, field_idx: u16 },
}

struct ChunkCompiler<'a> {
    name: String,
    arity: u8,
    has_receiver: bool,
    returns_this: bool,
    struct_class_ids: &'a [u16],
    enums: &'a [TypedEnum],
    captured_locals: HashSet<String>,
    std_table: &'a mut StdImportTable,
    code: Vec<OpCode>,
    lines: Vec<usize>,
    constants: Vec<Constant>,
    locals: Vec<(String, u16, usize)>,
    slot_needs_clear: Vec<bool>,
    next_slot: u16,
    max_locals: u16,
    scope_depth: usize,
    loops: Vec<LoopContext>,
    protected: Vec<ProtectedRegion>,
}

impl<'a> ChunkCompiler<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        name: String,
        arity: u8,
        has_receiver: bool,
        returns_this: bool,
        struct_class_ids: &'a [u16],
        enums: &'a [TypedEnum],
        captured_locals: HashSet<String>,
        std_table: &'a mut StdImportTable,
    ) -> Self {
        Self {
            name,
            arity,
            has_receiver,
            returns_this,
            struct_class_ids,
            enums,
            captured_locals,
            std_table,
            code: Vec::new(),
            lines: Vec::new(),
            constants: Vec::new(),
            locals: Vec::new(),
            slot_needs_clear: Vec::new(),
            next_slot: 0,
            max_locals: 0,
            scope_depth: 0,
            loops: Vec::new(),
            protected: Vec::new(),
        }
    }

    fn intern_std(&mut self, symbol: &'static str) -> u16 {
        self.std_table.intern(symbol)
    }

    fn is_captured(&self, name: &str) -> bool {
        self.captured_locals.contains(name)
    }

    fn finish(self) -> FunctionChunk {
        FunctionChunk {
            name: self.name,
            arity: self.arity,
            local_count: self.max_locals,
            has_receiver: self.has_receiver,
            code: self.code,
            lines: self.lines,
            constants: self.constants,
        }
    }

    fn emit(&mut self, op: OpCode, line: usize) -> usize {
        let idx = self.code.len();
        self.code.push(op);
        self.lines.push(line);
        idx
    }

    fn emit_jump(&mut self, placeholder: OpCode, line: usize) -> usize {
        self.emit(placeholder, line)
    }

    fn patch_jump(&mut self, jump_idx: usize, target: usize) {
        let target_u32 = target as u32;
        match &mut self.code[jump_idx] {
            OpCode::Jump(t)
            | OpCode::JumpIfFalse(t)
            | OpCode::JumpIfTrue(t)
            | OpCode::JumpIfFalseKeep(t)
            | OpCode::JumpIfTrueKeep(t)
            | OpCode::JumpIfNullKeep(t)
            | OpCode::JumpIfNotNullKeep(t)
            | OpCode::PushHandler(t)
            | OpCode::LtIntJumpIfFalse(t)
            | OpCode::LeIntJumpIfFalse(t) => *t = target_u32,
            _ => panic!("attempt to patch non-jump opcode"),
        }
    }

    fn add_const(&mut self, c: Constant) -> u16 {
        for (i, existing) in self.constants.iter().enumerate() {
            match (existing, &c) {
                (Constant::Num(a), Constant::Num(b))
                    if a.num_kind() == b.num_kind() && a.to_bits_u64() == b.to_bits_u64() =>
                {
                    return i as u16
                }
                (Constant::String(a), Constant::String(b)) if a == b => return i as u16,
                _ => {}
            }
        }
        let idx = self.constants.len();
        self.constants.push(c);
        idx as u16
    }

    fn emit_const(&mut self, c: Constant, line: usize) {
        let idx = self.add_const(c);
        self.emit(OpCode::Const(idx), line);
    }

    fn emit_default(&mut self, ty: &Type, line: usize) {
        if let Type::Class(cid) = ty {
            if self.struct_class_ids.contains(&(cid.0 as u16)) {
                self.emit(OpCode::NewStruct(cid.0 as u16), line);
                return;
            }
        }
        if let Type::Tuple(tt) = ty {
            self.emit(OpCode::NewStruct(tt.class_id.0 as u16), line);
            return;
        }
        match DefaultTag::from_hir_type(ty, &[], self.enums) {
            DefaultTag::Num(nk) => self.emit_const(Constant::Num(NumVal::from_i128(nk, 0)), line),
            DefaultTag::IntEnum(eid, nk) => {
                self.emit_const(Constant::Num(NumVal::from_i128(nk, 0)), line);
                self.emit(OpCode::MakeIntEnum(eid), line);
            }
            DefaultTag::Bool => {
                self.emit(OpCode::False, line);
            }
            DefaultTag::String => self.emit_const(Constant::String(Arc::new(String::new())), line),
            DefaultTag::Weak => {
                self.emit(OpCode::Null, line);
                self.emit(OpCode::MakeWeak, line);
            }
            DefaultTag::Null | DefaultTag::Struct(_) => {
                self.emit(OpCode::Null, line);
            }
            DefaultTag::EmptySpan => {
                let idx = self.intern_std(crate::stdlib::span::SYM_SPAN_EMPTY);
                self.emit(OpCode::CallStd(idx, 0), line);
            }
        }
    }

    fn set_slot_needs_clear(&mut self, slot: u16, needs: bool) {
        let idx = slot as usize;
        if self.slot_needs_clear.len() <= idx {
            self.slot_needs_clear.resize(idx + 1, true);
        }
        self.slot_needs_clear[idx] = needs;
    }

    fn ty_needs_clear(&self, ty: &Type) -> bool {
        if ty.num_kind().is_some() || *ty == Type::Bool {
            return false;
        }
        if let Type::Enum(eid) = ty {
            if self.enums.get(eid.0).is_some_and(|e| e.underlying.is_some()) {
                return false;
            }
        }
        true
    }

    fn clear_slots_range(&mut self, start: u16, end: u16, line: usize) {
        if end <= start {
            return;
        }
        let s = start as usize;
        let e = end as usize;
        let mut first: Option<usize> = None;
        let mut last: usize = 0;
        for idx in s..e {
            if self.slot_needs_clear.get(idx).copied().unwrap_or(true) {
                if first.is_none() {
                    first = Some(idx);
                }
                last = idx;
            }
        }
        if let Some(f) = first {
            self.emit(OpCode::ClearLocals(f as u16, (last + 1) as u16), line);
        }
    }

    fn clear_slots_from(&mut self, mark: u16, line: usize) {
        self.clear_slots_range(mark, self.next_slot, line);
    }

    fn push_scope(&mut self) -> u16 {
        self.scope_depth += 1;
        self.next_slot
    }

    fn pop_scope(&mut self, mark: u16) {
        while let Some((_, _, depth)) = self.locals.last() {
            if *depth == self.scope_depth {
                self.locals.pop();
            } else {
                break;
            }
        }
        self.clear_slots_from(mark, 0);
        self.next_slot = mark;
        self.scope_depth -= 1;
    }

    fn alloc_named_local_with_clear(&mut self, name: String, needs_clear: bool) -> u16 {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.max_locals = self.max_locals.max(self.next_slot);
        self.set_slot_needs_clear(slot, needs_clear);
        self.locals.push((name, slot, self.scope_depth));
        slot
    }

    fn alloc_named_local(&mut self, name: String) -> u16 {
        self.alloc_named_local_with_clear(name, true)
    }

    fn alloc_temp(&mut self) -> u16 {
        let slot = self.next_slot;
        self.next_slot += 1;
        self.max_locals = self.max_locals.max(self.next_slot);
        self.set_slot_needs_clear(slot, true);
        slot
    }

    fn lookup_local(&self, name: &str) -> u16 {
        for (n, slot, _) in self.locals.iter().rev() {
            if n == name {
                return *slot;
            }
        }
        panic!("unknown local '{}' in compiler", name);
    }

    fn bind_stack_top_to_named_local_with_clear(
        &mut self,
        name: String,
        needs_clear: bool,
        line: usize,
    ) {
        let captured = self.is_captured(&name);
        let slot = self.alloc_named_local_with_clear(name, needs_clear || captured);
        if captured {
            self.emit(OpCode::NewCell, line);
        }
        self.emit(OpCode::SetLocal(slot), line);
        self.emit(OpCode::Pop, line);
    }

    fn bind_stack_top_to_named_local(&mut self, name: String, line: usize) {
        self.bind_stack_top_to_named_local_with_clear(name, true, line);
    }

    fn unwind_regions_for_control_flow(&mut self, min_loop_depth: usize, line: usize) {
        let saved_protected = self.protected.clone();
        let mut idx = saved_protected.len();
        while idx > 0 {
            idx -= 1;
            let reg = &saved_protected[idx];
            if reg.loop_depth() < min_loop_depth {
                break;
            }
            match reg {
                ProtectedRegion::Handler { .. } => {
                    self.emit(OpCode::PopHandler, line);
                }
                ProtectedRegion::Finally { block, .. } => {
                    let cur_saved =
                        std::mem::replace(&mut self.protected, saved_protected[..idx].to_vec());
                    self.compile_stmt_slice(block);
                    self.protected = cur_saved;
                }
            }
        }
    }

    fn compile_stmt_slice(&mut self, stmts: &[TypedStmt]) {
        let mark = self.push_scope();
        for s in stmts {
            self.compile_stmt(s);
        }
        self.pop_scope(mark);
    }

    fn compile_stmt(&mut self, stmt: &TypedStmt) {
        match stmt {
            TypedStmt::LocalDecl {
                name,
                ty,
                is_weak,
                init,
                ..
            } => {
                let needs_clear = self.ty_needs_clear(ty);
                if let Some(expr) = init {
                    let line = expr.span.line;
                    self.compile_expr(expr);
                    if *is_weak {
                        self.emit(OpCode::MakeWeak, line);
                    }
                    self.bind_stack_top_to_named_local_with_clear(
                        name.clone(),
                        *is_weak || needs_clear,
                        line,
                    );
                } else if *is_weak {
                    self.emit(OpCode::Null, 0);
                    self.emit(OpCode::MakeWeak, 0);
                    self.bind_stack_top_to_named_local(name.clone(), 0);
                } else {
                    self.emit_default(ty, 0);
                    self.bind_stack_top_to_named_local_with_clear(name.clone(), needs_clear, 0);
                }
            }
            TypedStmt::GlobalDecl {
                slot,
                ty,
                is_weak,
                init,
                ..
            } => {
                if let Some(expr) = init {
                    let line = expr.span.line;
                    self.compile_expr(expr);
                    if *is_weak {
                        self.emit(OpCode::MakeWeak, line);
                    }
                    self.emit(OpCode::SetGlobal(*slot), line);
                    self.emit(OpCode::Pop, line);
                } else if *is_weak {
                    self.emit(OpCode::Null, 0);
                    self.emit(OpCode::MakeWeak, 0);
                    self.emit(OpCode::SetGlobal(*slot), 0);
                    self.emit(OpCode::Pop, 0);
                } else {
                    self.emit_default(ty, 0);
                    self.emit(OpCode::SetGlobal(*slot), 0);
                    self.emit(OpCode::Pop, 0);
                }
            }
            TypedStmt::Block(stmts) => {
                self.compile_stmt_slice(stmts);
            }
            TypedStmt::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let line = cond.span.line;
                let mark = self.push_scope();
                self.compile_expr(cond);
                let after_cond_slot = self.next_slot;
                let else_jmp = self.emit_jump(OpCode::JumpIfFalse(0), line);
                self.compile_stmt(then_branch);
                self.pop_scope(mark);
                if let Some(eb) = else_branch {
                    let end_jmp = self.emit_jump(OpCode::Jump(0), line);
                    self.patch_jump(else_jmp, self.code.len());
                    self.clear_slots_range(mark, after_cond_slot, line);
                    self.compile_stmt(eb);
                    self.patch_jump(end_jmp, self.code.len());
                } else {
                    self.patch_jump(else_jmp, self.code.len());
                    self.clear_slots_range(mark, after_cond_slot, line);
                }
            }
            TypedStmt::While { cond, body } => {
                let mark = self.push_scope();
                let loop_start = self.code.len();
                let line = cond.span.line;
                self.compile_expr(cond);
                let body_slot_mark = self.next_slot;
                let exit_jmp = self.emit_jump(OpCode::JumpIfFalse(0), line);

                self.loops.push(LoopContext {
                    break_jumps: Vec::new(),
                    continue_jumps: Vec::new(),
                    continue_slot_mark: body_slot_mark,
                });
                self.compile_stmt(body);
                let ctx = self.loops.pop().unwrap();

                self.clear_slots_from(mark, line);
                self.emit(OpCode::Jump(loop_start as u32), line);
                let loop_end = self.code.len();
                self.patch_jump(exit_jmp, loop_end);
                for bj in ctx.break_jumps {
                    self.patch_jump(bj, loop_end);
                }
                for cj in ctx.continue_jumps {
                    self.patch_jump(cj, loop_start);
                }
                self.pop_scope(mark);
            }
            TypedStmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mark = self.push_scope();
                if let Some(init_stmt) = init {
                    self.compile_stmt(init_stmt);
                }

                let cond_start = self.code.len();
                let mut exit_jmp = None;
                if let Some(cond_expr) = cond {
                    let line = cond_expr.span.line;
                    self.compile_expr(cond_expr);
                    exit_jmp = Some(self.emit_jump(OpCode::JumpIfFalse(0), line));
                }
                let body_slot_mark = self.next_slot;

                self.loops.push(LoopContext {
                    break_jumps: Vec::new(),
                    continue_jumps: Vec::new(),
                    continue_slot_mark: body_slot_mark,
                });
                self.compile_stmt(body);
                let ctx = self.loops.pop().unwrap();

                let step_start = self.code.len();
                if let Some(step_expr) = step {
                    let line = step_expr.span.line;
                    self.compile_expr(step_expr);
                    self.emit(OpCode::Pop, line);
                }
                self.clear_slots_from(body_slot_mark, 0);
                self.emit(OpCode::Jump(cond_start as u32), 0);

                let loop_end = self.code.len();
                if let Some(ej) = exit_jmp {
                    self.patch_jump(ej, loop_end);
                }
                for bj in ctx.break_jumps {
                    self.patch_jump(bj, loop_end);
                }
                for cj in ctx.continue_jumps {
                    self.patch_jump(cj, step_start);
                }
                self.pop_scope(mark);
            }
            TypedStmt::Break => {
                let depth = self.loops.len();
                let clear_mark = self.loops.last().unwrap().continue_slot_mark;
                self.unwind_regions_for_control_flow(depth, 0);
                self.clear_slots_from(clear_mark, 0);
                let jmp = self.emit_jump(OpCode::Jump(0), 0);
                self.loops.last_mut().unwrap().break_jumps.push(jmp);
            }
            TypedStmt::Continue => {
                let depth = self.loops.len();
                let clear_mark = self.loops.last().unwrap().continue_slot_mark;
                self.unwind_regions_for_control_flow(depth, 0);
                self.clear_slots_from(clear_mark, 0);
                let jmp = self.emit_jump(OpCode::Jump(0), 0);
                self.loops.last_mut().unwrap().continue_jumps.push(jmp);
            }
            TypedStmt::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    let line = expr.span.line;
                    if self.protected.is_empty() {
                        self.compile_expr(expr);
                        self.emit(OpCode::Return, line);
                    } else {
                        let saved = self.next_slot;
                        let tmp_ret = self.alloc_temp();
                        self.compile_expr(expr);
                        self.emit(OpCode::SetLocal(tmp_ret), line);
                        self.emit(OpCode::Pop, line);
                        self.unwind_regions_for_control_flow(0, line);
                        self.emit(OpCode::GetLocal(tmp_ret), line);
                        self.clear_slots_from(saved, line);
                        self.emit(OpCode::Return, line);
                        self.next_slot = saved;
                    }
                } else {
                    self.unwind_regions_for_control_flow(0, 0);
                    if self.returns_this {
                        self.emit(OpCode::GetLocal(0), 0);
                        if self.is_captured("this") {
                            self.emit(OpCode::LoadCell, 0);
                        }
                        self.emit(OpCode::Return, 0);
                    } else {
                        self.emit(OpCode::ReturnVoid, 0);
                    }
                }
            }
            TypedStmt::Try {
                try_block,
                catch_var,
                catch_class_id,
                catch_block,
                finally_block,
            } => {
                self.compile_try(
                    try_block,
                    catch_var.as_deref(),
                    *catch_class_id,
                    catch_block.as_deref(),
                    finally_block.as_deref(),
                );
            }
            TypedStmt::Throw(expr) => {
                let line = expr.span.line;
                self.compile_expr(expr);
                self.emit(OpCode::Throw, line);
            }
            TypedStmt::ExprStmt(expr) => {
                let line = expr.span.line;
                self.compile_expr(expr);
                self.emit(OpCode::Pop, line);
            }
        }
    }

    fn compile_try(
        &mut self,
        try_block: &[TypedStmt],
        catch_var: Option<&str>,
        catch_class_id: Option<u16>,
        catch_block: Option<&[TypedStmt]>,
        finally_block: Option<&[TypedStmt]>,
    ) {
        let loop_depth = self.loops.len();
        let outer_max = self.max_locals;
        let fin_slot_start = self.next_slot;
        if finally_block.is_some() {
            self.max_locals = fin_slot_start;
        }

        let fin_handler_jmp = if let Some(fb) = finally_block {
            self.protected.push(ProtectedRegion::Finally {
                block: fb.to_vec(),
                loop_depth,
            });
            let jmp = self.emit_jump(OpCode::PushHandler(0), 0);
            self.protected.push(ProtectedRegion::Handler { loop_depth });
            Some(jmp)
        } else {
            None
        };

        if let Some(cb) = catch_block {
            let catch_jmp = self.emit_jump(OpCode::PushHandler(0), 0);
            self.protected.push(ProtectedRegion::Handler { loop_depth });

            let try_saved_max = self.max_locals;
            let try_slot_start = self.next_slot;
            self.max_locals = try_slot_start;
            self.compile_stmt_slice(try_block);
            let try_peak = self.max_locals;
            self.max_locals = try_saved_max.max(try_peak);

            self.protected.pop();
            self.emit(OpCode::PopHandler, 0);
            let after_catch_jmp = self.emit_jump(OpCode::Jump(0), 0);

            self.patch_jump(catch_jmp, self.code.len());
            if try_peak > try_slot_start {
                self.emit(OpCode::ClearLocals(try_slot_start, try_peak), 0);
            }
            if let Some(cid) = catch_class_id {
                self.emit(OpCode::Dup, 0);
                self.emit(OpCode::IsClass(cid), 0);
                let mismatch_jmp = self.emit_jump(OpCode::JumpIfFalse(0), 0);
                let matched_jmp = self.emit_jump(OpCode::Jump(0), 0);
                self.patch_jump(mismatch_jmp, self.code.len());
                self.emit(OpCode::Throw, 0);
                self.patch_jump(matched_jmp, self.code.len());
            }

            let mark = self.push_scope();
            if let Some(cv) = catch_var {
                self.bind_stack_top_to_named_local(cv.to_string(), 0);
            } else {
                self.emit(OpCode::Pop, 0);
            }
            for s in cb {
                self.compile_stmt(s);
            }
            self.pop_scope(mark);

            self.patch_jump(after_catch_jmp, self.code.len());
        } else {
            self.compile_stmt_slice(try_block);
        }

        let fin_peak = self.max_locals;
        self.max_locals = outer_max.max(fin_peak);

        if let (Some(fin_jmp), Some(fb)) = (fin_handler_jmp, finally_block) {
            self.protected.pop();
            self.emit(OpCode::PopHandler, 0);
            self.protected.pop();

            self.compile_stmt_slice(fb);
            let end_jmp = self.emit_jump(OpCode::Jump(0), 0);

            self.patch_jump(fin_jmp, self.code.len());
            if fin_peak > fin_slot_start {
                self.emit(OpCode::ClearLocals(fin_slot_start, fin_peak), 0);
            }
            let saved = self.next_slot;
            let tmp_exc = self.alloc_temp();
            self.emit(OpCode::SetLocal(tmp_exc), 0);
            self.emit(OpCode::Pop, 0);
            self.compile_stmt_slice(fb);
            self.emit(OpCode::GetLocal(tmp_exc), 0);
            self.clear_slots_from(saved, 0);
            self.emit(OpCode::Throw, 0);
            self.next_slot = saved;

            self.patch_jump(end_jmp, self.code.len());
        }
    }

    fn emit_type_test(&mut self, test: TypedTypeTest, line: usize) {
        let op = match test {
            TypedTypeTest::Class(cid) => OpCode::IsClass(cid),
            TypedTypeTest::Enum(eid) => OpCode::IsEnum(eid),
            TypedTypeTest::Interface(iid) => OpCode::IsInterface(iid),
            TypedTypeTest::Num(nk) => OpCode::IsPrimitive(nk.to_u8()),
            TypedTypeTest::Bool => OpCode::IsPrimitive(12),
            TypedTypeTest::String => OpCode::IsPrimitive(13),
            TypedTypeTest::Json => OpCode::IsPrimitive(14),
        };
        self.emit(op, line);
    }

    fn emit_prop_get(
        &mut self,
        dispatch: &TypedPropertyDispatch,
        recv_slot: Option<u16>,
        line: usize,
    ) {
        if let Some(rs) = recv_slot {
            self.emit(OpCode::GetLocal(rs), line);
        }
        match *dispatch {
            TypedPropertyDispatch::Static { get_func_id, .. } => {
                self.emit(OpCode::Call(get_func_id.expect("getter"), 0), line);
            }
            TypedPropertyDispatch::Direct { get_func_id, .. } => {
                self.emit(OpCode::Call(get_func_id.expect("getter"), 1), line);
            }
            TypedPropertyDispatch::Virtual { get_vtable_slot, .. } => {
                self.emit(
                    OpCode::CallVirtual(get_vtable_slot.expect("vtable getter"), 1),
                    line,
                );
            }
            TypedPropertyDispatch::Interface {
                iface_id,
                get_method_idx,
                ..
            } => {
                self.emit(
                    OpCode::CallInterface(iface_id, get_method_idx.expect("iface getter"), 1),
                    line,
                );
            }
        }
    }

    fn emit_prop_set(
        &mut self,
        dispatch: &TypedPropertyDispatch,
        recv_slot: Option<u16>,
        val_slot: u16,
        line: usize,
    ) {
        if let Some(rs) = recv_slot {
            self.emit(OpCode::GetLocal(rs), line);
        }
        self.emit(OpCode::GetLocal(val_slot), line);
        match *dispatch {
            TypedPropertyDispatch::Static { set_func_id, .. } => {
                self.emit(OpCode::Call(set_func_id, 1), line);
            }
            TypedPropertyDispatch::Direct { set_func_id, .. } => {
                self.emit(OpCode::Call(set_func_id, 2), line);
            }
            TypedPropertyDispatch::Virtual {
                set_vtable_slot, ..
            } => {
                self.emit(OpCode::CallVirtual(set_vtable_slot, 2), line);
            }
            TypedPropertyDispatch::Interface {
                iface_id,
                set_method_idx,
                ..
            } => {
                self.emit(OpCode::CallInterface(iface_id, set_method_idx, 2), line);
            }
        }
        self.emit(OpCode::Pop, line);
    }

    fn binop_opcode(op: TypedBinOp) -> OpCode {
        match op {
            TypedBinOp::AddNum(nk) => OpCode::AddNum(nk.to_u8()),
            TypedBinOp::SubNum(nk) => OpCode::SubNum(nk.to_u8()),
            TypedBinOp::MulNum(nk) => OpCode::MulNum(nk.to_u8()),
            TypedBinOp::DivNum(nk) => OpCode::DivNum(nk.to_u8()),
            TypedBinOp::ModNum(nk) => OpCode::ModNum(nk.to_u8()),
            TypedBinOp::BitAnd(nk) => OpCode::BitAnd(nk.to_u8()),
            TypedBinOp::BitOr(nk) => OpCode::BitOr(nk.to_u8()),
            TypedBinOp::BitXor(nk) => OpCode::BitXor(nk.to_u8()),
            TypedBinOp::Shl(nk) => OpCode::Shl(nk.to_u8()),
            TypedBinOp::Shr(nk) => OpCode::Shr(nk.to_u8()),
            TypedBinOp::LtNum(nk) => OpCode::LtNum(nk.to_u8()),
            TypedBinOp::LeNum(nk) => OpCode::LeNum(nk.to_u8()),
            TypedBinOp::GtNum(nk) => OpCode::GtNum(nk.to_u8()),
            TypedBinOp::GeNum(nk) => OpCode::GeNum(nk.to_u8()),
            TypedBinOp::ConcatString => OpCode::Concat,
            TypedBinOp::Eq => OpCode::Eq,
            TypedBinOp::Ne => OpCode::Ne,
            TypedBinOp::And | TypedBinOp::Or => unreachable!(),
        }
    }

    fn compile_expr(&mut self, expr: &TypedExpr) {
        let line = expr.span.line;
        match &expr.kind {
            TypedExprKind::Num(v) => self.emit_const(Constant::Num(*v), line),
            TypedExprKind::Bool(true) => {
                self.emit(OpCode::True, line);
            }
            TypedExprKind::Bool(false) => {
                self.emit(OpCode::False, line);
            }
            TypedExprKind::String(s) => self.emit_const(Constant::String(Arc::new(s.clone())), line),
            TypedExprKind::Null => {
                self.emit(OpCode::Null, line);
            }
            TypedExprKind::This => {
                self.emit(OpCode::GetLocal(0), line);
                if self.is_captured("this") {
                    self.emit(OpCode::LoadCell, line);
                }
            }
            TypedExprKind::LocalGet { name, is_weak } => {
                let slot = self.lookup_local(name);
                self.emit(OpCode::GetLocal(slot), line);
                if self.is_captured(name) {
                    self.emit(OpCode::LoadCell, line);
                }
                if *is_weak {
                    self.emit(OpCode::UpgradeWeak, line);
                }
            }
            TypedExprKind::GlobalGet { slot, is_weak } => {
                self.emit(OpCode::GetGlobal(*slot), line);
                if *is_weak {
                    self.emit(OpCode::UpgradeWeak, line);
                }
            }
            TypedExprKind::UpvalueGet { idx, is_weak } => {
                self.emit(OpCode::GetUpvalue(*idx), line);
                if *is_weak {
                    self.emit(OpCode::UpgradeWeak, line);
                }
            }
            TypedExprKind::MakeClosure { func_id, captures } => {
                for cap in captures {
                    match cap {
                        TypedCapture::Local(name) => {
                            let slot = self.lookup_local(name);
                            self.emit(OpCode::GetLocal(slot), line);
                        }
                        TypedCapture::Upvalue(idx) => {
                            self.emit(OpCode::GetUpvalueCell(*idx), line);
                        }
                    }
                }
                self.emit(OpCode::MakeClosure(*func_id, captures.len() as u16), line);
            }
            TypedExprKind::CallClosure { callee, args } => {
                self.compile_expr(callee);
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(OpCode::CallClosure(args.len() as u8), line);
            }
            TypedExprKind::CastNum { expr: inner, from, to } => {
                self.compile_expr(inner);
                if from != to {
                    self.emit(OpCode::CastNum(from.to_u8(), to.to_u8()), line);
                }
            }
            TypedExprKind::ToString(inner) => {
                self.compile_expr(inner);
                self.emit(OpCode::ToString, line);
            }
            TypedExprKind::Unary { op, expr: inner } => {
                self.compile_expr(inner);
                let code = match op {
                    TypedUnaryOp::NegNum(nk) => OpCode::NegNum(nk.to_u8()),
                    TypedUnaryOp::BitNot(nk) => OpCode::BitNot(nk.to_u8()),
                    TypedUnaryOp::Not => OpCode::Not,
                };
                self.emit(code, line);
            }
            TypedExprKind::IsType {
                expr: inner,
                test,
                binding,
            } => {
                if let Some(bname) = binding {
                    let slot = self.alloc_named_local(bname.clone());
                    self.compile_expr(inner);
                    if self.is_captured(bname) {
                        self.emit(OpCode::Dup, line);
                        self.emit(OpCode::NewCell, line);
                        self.emit(OpCode::SetLocal(slot), line);
                        self.emit(OpCode::Pop, line);
                    } else {
                        self.emit(OpCode::SetLocal(slot), line);
                    }
                    self.emit_type_test(*test, line);
                } else {
                    self.compile_expr(inner);
                    self.emit_type_test(*test, line);
                }
            }
            TypedExprKind::AsType { expr: inner, test } => {
                self.compile_expr(inner);
                self.emit(OpCode::Dup, line);
                self.emit_type_test(*test, line);
                let fail_jmp = self.emit_jump(OpCode::JumpIfFalse(0), line);
                let end_jmp = self.emit_jump(OpCode::Jump(0), line);
                self.patch_jump(fail_jmp, self.code.len());
                self.emit(OpCode::Pop, line);
                self.emit(OpCode::Null, line);
                self.patch_jump(end_jmp, self.code.len());
            }
            TypedExprKind::Binary { op, left, right } => match op {
                TypedBinOp::And => {
                    self.compile_expr(left);
                    let end_jmp = self.emit_jump(OpCode::JumpIfFalseKeep(0), line);
                    self.emit(OpCode::Pop, line);
                    self.compile_expr(right);
                    self.patch_jump(end_jmp, self.code.len());
                }
                TypedBinOp::Or => {
                    self.compile_expr(left);
                    let end_jmp = self.emit_jump(OpCode::JumpIfTrueKeep(0), line);
                    self.emit(OpCode::Pop, line);
                    self.compile_expr(right);
                    self.patch_jump(end_jmp, self.code.len());
                }
                other => {
                    self.compile_expr(left);
                    self.compile_expr(right);
                    let code = Self::binop_opcode(*other);
                    self.emit(code, line);
                }
            },
            TypedExprKind::Assign {
                target,
                op,
                value,
                compound_op,
                is_weak_target,
            } => {
                self.compile_assign(target, *op, value, *compound_op, *is_weak_target, line);
            }
            TypedExprKind::Update {
                target,
                op,
                prefix,
                num_kind,
            } => {
                self.compile_update(target, *op, *prefix, *num_kind, line);
            }
            TypedExprKind::FieldGet {
                object,
                field_idx,
                is_weak,
            } => {
                self.compile_expr(object);
                self.emit(OpCode::GetField(*field_idx), line);
                if *is_weak {
                    self.emit(OpCode::UpgradeWeak, line);
                }
            }
            TypedExprKind::ArrayLength(object) => {
                self.compile_expr(object);
                self.emit(OpCode::ArrayLen, line);
            }
            TypedExprKind::StringLength(object) => {
                self.compile_expr(object);
                self.emit(OpCode::StringLen, line);
            }
            TypedExprKind::WeakTarget(object) => {
                self.compile_expr(object);
                self.emit(OpCode::UpgradeWeak, line);
            }
            TypedExprKind::WeakIsAlive(object) => {
                self.compile_expr(object);
                self.emit(OpCode::WeakIsAlive, line);
            }
            TypedExprKind::NullConditionalField {
                object,
                field_idx,
                is_weak,
            } => {
                self.compile_expr(object);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                self.emit(OpCode::GetField(*field_idx), line);
                if *is_weak {
                    self.emit(OpCode::UpgradeWeak, line);
                }
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullConditionalArrayLen(object) => {
                self.compile_expr(object);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                self.emit(OpCode::ArrayLen, line);
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullConditionalStringLen(object) => {
                self.compile_expr(object);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                self.emit(OpCode::StringLen, line);
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullConditionalWeakTarget(object) => {
                self.compile_expr(object);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                self.emit(OpCode::UpgradeWeak, line);
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullConditionalWeakIsAlive(object) => {
                self.compile_expr(object);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                self.emit(OpCode::WeakIsAlive, line);
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullConditionalMethod {
                receiver,
                func_id,
                args,
            } => {
                self.compile_expr(receiver);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(OpCode::Call(*func_id, (args.len() + 1) as u8), line);
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullConditionalVirtual {
                receiver,
                vtable_slot,
                args,
            } => {
                self.compile_expr(receiver);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(
                    OpCode::CallVirtual(*vtable_slot, (args.len() + 1) as u8),
                    line,
                );
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullConditionalInterface {
                receiver,
                iface_id,
                method_idx,
                args,
            } => {
                self.compile_expr(receiver);
                let is_null = self.emit_jump(OpCode::JumpIfNullKeep(0), line);
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(
                    OpCode::CallInterface(*iface_id, *method_idx, (args.len() + 1) as u8),
                    line,
                );
                self.patch_jump(is_null, self.code.len());
            }
            TypedExprKind::NullCoalesce { left, right } => {
                self.compile_expr(left);
                let not_null = self.emit_jump(OpCode::JumpIfNotNullKeep(0), line);
                self.emit(OpCode::Pop, line);
                self.compile_expr(right);
                self.patch_jump(not_null, self.code.len());
            }
            TypedExprKind::CatchExpr {
                expr: inner,
                catch_var,
                handler_stmts,
                handler_tail,
            } => {
                let loop_depth = self.loops.len();
                let catch_jmp = self.emit_jump(OpCode::PushHandler(0), line);
                self.protected.push(ProtectedRegion::Handler { loop_depth });

                let try_saved_max = self.max_locals;
                let try_slot_start = self.next_slot;
                self.max_locals = try_slot_start;
                self.compile_expr(inner);
                let try_peak = self.max_locals;
                self.max_locals = try_saved_max.max(try_peak);

                self.protected.pop();
                self.emit(OpCode::PopHandler, line);
                let end_jmp = self.emit_jump(OpCode::Jump(0), line);

                self.patch_jump(catch_jmp, self.code.len());
                if try_peak > try_slot_start {
                    self.emit(OpCode::ClearLocals(try_slot_start, try_peak), line);
                }
                let mark = self.push_scope();
                if let Some(cv) = catch_var {
                    self.bind_stack_top_to_named_local(cv.clone(), line);
                } else {
                    self.emit(OpCode::Pop, line);
                }
                for s in handler_stmts {
                    self.compile_stmt(s);
                }
                if let Some(tail) = handler_tail {
                    self.compile_expr(tail);
                } else {
                    self.emit(OpCode::Null, line);
                }
                self.pop_scope(mark);

                self.patch_jump(end_jmp, self.code.len());
            }
            TypedExprKind::WhenExpr {
                subject,
                arms,
                result_is_void: _,
            } => {
                self.compile_when(subject.as_deref(), arms, line);
            }
            TypedExprKind::IndexGet { object, index } => {
                self.compile_expr(object);
                self.compile_expr(index);
                self.emit(OpCode::GetIndex, line);
            }
            TypedExprKind::BuiltinIndexSet {
                object,
                index,
                value,
                get_std,
                set_std,
                compound_op,
            } => {
                let saved = self.next_slot;
                let tmp_obj = self.alloc_temp();
                let tmp_idx = self.alloc_temp();
                let tmp_val = self.alloc_temp();
                self.compile_expr(object);
                self.emit(OpCode::SetLocal(tmp_obj), line);
                self.emit(OpCode::Pop, line);
                self.compile_expr(index);
                self.emit(OpCode::SetLocal(tmp_idx), line);
                self.emit(OpCode::Pop, line);
                if let (Some(gsym), Some(cop)) = (get_std, compound_op) {
                    self.emit(OpCode::GetLocal(tmp_obj), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    let gidx = self.intern_std(gsym);
                    self.emit(OpCode::CallStd(gidx, 2), line);
                    self.compile_expr(value);
                    self.emit_compound_op(*cop, line);
                } else {
                    self.compile_expr(value);
                }
                self.emit(OpCode::SetLocal(tmp_val), line);
                self.emit(OpCode::Pop, line);

                self.emit(OpCode::GetLocal(tmp_obj), line);
                self.emit(OpCode::GetLocal(tmp_idx), line);
                self.emit(OpCode::GetLocal(tmp_val), line);
                let sidx = self.intern_std(set_std);
                self.emit(OpCode::CallStd(sidx, 3), line);
                self.emit(OpCode::Pop, line);
                self.emit(OpCode::GetLocal(tmp_val), line);
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedExprKind::IndexerSet {
                receiver,
                set_func_id,
                get_func_id,
                compound_op,
                index,
                value,
            } => {
                let saved = self.next_slot;
                let tmp_recv = self.alloc_temp();
                let tmp_idx = self.alloc_temp();
                let tmp_val = self.alloc_temp();
                self.compile_expr(receiver);
                self.emit(OpCode::SetLocal(tmp_recv), line);
                self.emit(OpCode::Pop, line);
                self.compile_expr(index);
                self.emit(OpCode::SetLocal(tmp_idx), line);
                self.emit(OpCode::Pop, line);
                if let (Some(gfid), Some(cop)) = (get_func_id, compound_op) {
                    self.emit(OpCode::GetLocal(tmp_recv), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::Call(*gfid, 2), line);
                    self.compile_expr(value);
                    self.emit_compound_op(*cop, line);
                } else {
                    self.compile_expr(value);
                }
                self.emit(OpCode::SetLocal(tmp_val), line);
                self.emit(OpCode::Pop, line);

                self.emit(OpCode::GetLocal(tmp_recv), line);
                self.emit(OpCode::GetLocal(tmp_idx), line);
                self.emit(OpCode::GetLocal(tmp_val), line);
                self.emit(OpCode::Call(*set_func_id, 3), line);
                self.emit(OpCode::Pop, line);
                self.emit(OpCode::GetLocal(tmp_val), line);
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedExprKind::StructIndexerSet {
                owner,
                set_func_id,
                get_func_id,
                compound_op,
                index,
                value,
            } => {
                let saved = self.next_slot;
                let pt = self.prepare_target(owner, line);
                let tmp_idx = self.alloc_temp();
                let tmp_val = self.alloc_temp();
                let tmp_mut_owner = self.alloc_temp();
                self.compile_expr(index);
                self.emit(OpCode::SetLocal(tmp_idx), line);
                self.emit(OpCode::Pop, line);
                if let (Some(gfid), Some(cop)) = (get_func_id, compound_op) {
                    self.emit_read_prepared(&pt, line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::Call(*gfid, 2), line);
                    self.compile_expr(value);
                    self.emit_compound_op(*cop, line);
                } else {
                    self.compile_expr(value);
                }
                self.emit(OpCode::SetLocal(tmp_val), line);
                self.emit(OpCode::Pop, line);

                self.emit_read_prepared(&pt, line);
                self.emit(OpCode::GetLocal(tmp_idx), line);
                self.emit(OpCode::GetLocal(tmp_val), line);
                self.emit(OpCode::Call(*set_func_id, 3), line);
                self.emit(OpCode::SetLocal(tmp_mut_owner), line);
                self.emit(OpCode::Pop, line);
                self.emit_write_prepared(&pt, tmp_mut_owner, line);

                self.emit(OpCode::GetLocal(tmp_val), line);
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedExprKind::BlockExpr { stmts, tail } => {
                let mark = self.push_scope();
                for s in stmts {
                    self.compile_stmt(s);
                }
                self.compile_expr(tail);
                self.pop_scope(mark);
            }
            TypedExprKind::PropertySet {
                dispatch,
                receiver,
                value,
                compound_op,
            } => {
                let saved = self.next_slot;
                let recv_slot = receiver.as_ref().map(|recv| {
                    let s = self.alloc_temp();
                    self.compile_expr(recv);
                    self.emit(OpCode::SetLocal(s), line);
                    self.emit(OpCode::Pop, line);
                    s
                });
                let val_slot = self.alloc_temp();
                if let Some(cop) = compound_op {
                    self.emit_prop_get(dispatch, recv_slot, line);
                    self.compile_expr(value);
                    self.emit_compound_op(*cop, line);
                } else {
                    self.compile_expr(value);
                }
                self.emit(OpCode::SetLocal(val_slot), line);
                self.emit(OpCode::Pop, line);
                self.emit_prop_set(dispatch, recv_slot, val_slot, line);
                self.emit(OpCode::GetLocal(val_slot), line);
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedExprKind::StructPropertySet {
                owner,
                set_func_id,
                get_func_id,
                compound_op,
                value,
            } => {
                let saved = self.next_slot;
                let pt = self.prepare_target(owner, line);
                let tmp_val = self.alloc_temp();
                let tmp_mut_owner = self.alloc_temp();
                if let (Some(gfid), Some(cop)) = (get_func_id, compound_op) {
                    self.emit_read_prepared(&pt, line);
                    self.emit(OpCode::Call(*gfid, 1), line);
                    self.compile_expr(value);
                    self.emit_compound_op(*cop, line);
                } else {
                    self.compile_expr(value);
                }
                self.emit(OpCode::SetLocal(tmp_val), line);
                self.emit(OpCode::Pop, line);

                self.emit_read_prepared(&pt, line);
                self.emit(OpCode::GetLocal(tmp_val), line);
                self.emit(OpCode::Call(*set_func_id, 2), line);
                self.emit(OpCode::SetLocal(tmp_mut_owner), line);
                self.emit(OpCode::Pop, line);
                self.emit_write_prepared(&pt, tmp_mut_owner, line);

                self.emit(OpCode::GetLocal(tmp_val), line);
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedExprKind::PropertyUpdate {
                dispatch,
                receiver,
                op,
                prefix,
                num_kind,
            } => {
                let saved = self.next_slot;
                let recv_slot = receiver.as_ref().map(|recv| {
                    let s = self.alloc_temp();
                    self.compile_expr(recv);
                    self.emit(OpCode::SetLocal(s), line);
                    self.emit(OpCode::Pop, line);
                    s
                });
                let old_slot = self.alloc_temp();
                let new_slot = self.alloc_temp();
                self.emit_prop_get(dispatch, recv_slot, line);
                self.emit(OpCode::SetLocal(old_slot), line);
                self.emit(OpCode::Pop, line);

                self.emit(OpCode::GetLocal(old_slot), line);
                self.emit_step_one(*op, *num_kind, line);
                self.emit(OpCode::SetLocal(new_slot), line);
                self.emit(OpCode::Pop, line);

                self.emit_prop_set(dispatch, recv_slot, new_slot, line);
                self.emit(
                    OpCode::GetLocal(if *prefix { new_slot } else { old_slot }),
                    line,
                );
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedExprKind::StructPropertyUpdate {
                owner,
                set_func_id,
                get_func_id,
                op,
                prefix,
                num_kind,
            } => {
                let saved = self.next_slot;
                let pt = self.prepare_target(owner, line);
                let old_slot = self.alloc_temp();
                let new_slot = self.alloc_temp();
                let tmp_mut_owner = self.alloc_temp();

                self.emit_read_prepared(&pt, line);
                self.emit(OpCode::Call(*get_func_id, 1), line);
                self.emit(OpCode::SetLocal(old_slot), line);
                self.emit(OpCode::Pop, line);

                self.emit(OpCode::GetLocal(old_slot), line);
                self.emit_step_one(*op, *num_kind, line);
                self.emit(OpCode::SetLocal(new_slot), line);
                self.emit(OpCode::Pop, line);

                self.emit_read_prepared(&pt, line);
                self.emit(OpCode::GetLocal(new_slot), line);
                self.emit(OpCode::Call(*set_func_id, 2), line);
                self.emit(OpCode::SetLocal(tmp_mut_owner), line);
                self.emit(OpCode::Pop, line);
                self.emit_write_prepared(&pt, tmp_mut_owner, line);

                self.emit(
                    OpCode::GetLocal(if *prefix { new_slot } else { old_slot }),
                    line,
                );
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedExprKind::CallFunc { func_id, args } => {
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(OpCode::Call(*func_id, args.len() as u8), line);
            }
            TypedExprKind::CallMethod {
                receiver,
                func_id,
                args,
            } => {
                self.compile_expr(receiver);
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(OpCode::Call(*func_id, (args.len() + 1) as u8), line);
            }
            TypedExprKind::CallVirtual {
                receiver,
                vtable_slot,
                args,
            } => {
                self.compile_expr(receiver);
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(
                    OpCode::CallVirtual(*vtable_slot, (args.len() + 1) as u8),
                    line,
                );
            }
            TypedExprKind::CallInterface {
                receiver,
                iface_id,
                method_idx,
                args,
            } => {
                self.compile_expr(receiver);
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(
                    OpCode::CallInterface(*iface_id, *method_idx, (args.len() + 1) as u8),
                    line,
                );
            }
            TypedExprKind::CallStd { symbol, args } => {
                for arg in args {
                    self.compile_expr(arg);
                }
                let idx = self.intern_std(symbol);
                self.emit(OpCode::CallStd(idx, args.len() as u8), line);
            }
            TypedExprKind::CallExtern {
                extern_id,
                variadic_sig_id,
                args,
            } => {
                for arg in args {
                    self.compile_expr(arg);
                }
                if let Some(vsig_id) = variadic_sig_id {
                    self.emit(OpCode::CallExternVar(*vsig_id, args.len() as u8), line);
                } else {
                    self.emit(OpCode::CallExtern(*extern_id, args.len() as u8), line);
                }
            }
            TypedExprKind::PinCallback { sig_id, func } => {
                self.compile_expr(func);
                self.emit(OpCode::PinCallback(*sig_id), line);
            }
            TypedExprKind::NewObject {
                class_id,
                ctor_id,
                args,
            } => {
                self.emit(OpCode::NewInstance(*class_id), line);
                if let Some(cid) = ctor_id {
                    self.emit(OpCode::Dup, line);
                    for arg in args {
                        self.compile_expr(arg);
                    }
                    self.emit(OpCode::Call(*cid, (args.len() + 1) as u8), line);
                    self.emit(OpCode::Pop, line);
                }
            }
            TypedExprKind::MakeWeak(inner_opt) => {
                if let Some(inner) = inner_opt {
                    self.compile_expr(inner);
                } else {
                    self.emit(OpCode::Null, line);
                }
                self.emit(OpCode::MakeWeak, line);
            }
            TypedExprKind::NewStruct {
                class_id,
                ctor_id,
                args,
            } => {
                self.emit(OpCode::NewStruct(*class_id), line);
                if let Some(cid) = ctor_id {
                    for arg in args {
                        self.compile_expr(arg);
                    }
                    self.emit(OpCode::Call(*cid, (args.len() + 1) as u8), line);
                }
            }
            TypedExprKind::WithStruct { base, updates } => {
                self.compile_expr(base);
                for (field_idx, val_expr) in updates {
                    self.compile_expr(val_expr);
                    self.emit(OpCode::SetStructFieldCopy(*field_idx), val_expr.span.line);
                }
            }
            TypedExprKind::MakeEnum {
                enum_id,
                variant_idx,
                args,
            } => {
                for arg in args {
                    self.compile_expr(arg);
                }
                self.emit(
                    OpCode::MakeEnum(*enum_id, *variant_idx, args.len() as u8),
                    line,
                );
            }
            TypedExprKind::MakeIntEnum { enum_id, value } => {
                self.compile_expr(value);
                self.emit(OpCode::MakeIntEnum(*enum_id), line);
            }
            TypedExprKind::UnboxIntEnum(inner) => {
                self.compile_expr(inner);
                self.emit(OpCode::UnboxIntEnum, line);
            }
            TypedExprKind::LocalCell(name) => {
                let slot = self.lookup_local(name);
                self.emit(OpCode::GetLocal(slot), line);
            }
            TypedExprKind::UpvalueCell(idx) => {
                self.emit(OpCode::GetUpvalueCell(*idx), line);
            }
            TypedExprKind::MakeCell(inner) => {
                self.compile_expr(inner);
                self.emit(OpCode::NewCell, line);
            }
            TypedExprKind::DerefCell(inner) => {
                self.compile_expr(inner);
                self.emit(OpCode::LoadCell, line);
            }
            TypedExprKind::NewArray { elem_ty, size } => {
                self.compile_expr(size);
                if let Type::Class(cid) = elem_ty {
                    if self.struct_class_ids.contains(&(cid.0 as u16)) {
                        self.emit(OpCode::NewStructArray(cid.0 as u16), line);
                        return;
                    }
                }
                if let Type::Tuple(tt) = elem_ty {
                    self.emit(OpCode::NewStructArray(tt.class_id.0 as u16), line);
                    return;
                }
                if let Type::Enum(eid) = elem_ty {
                    if self.enums[eid.0].underlying.is_some() {
                        self.emit(OpCode::NewIntEnumArray(eid.0 as u16), line);
                        return;
                    }
                }
                let tag = DefaultTag::from_hir_type(elem_ty, &[], self.enums).to_u8();
                self.emit(OpCode::NewArray(tag), line);
            }
            TypedExprKind::NewIntEnumArray { enum_id, size } => {
                self.compile_expr(size);
                self.emit(OpCode::NewIntEnumArray(*enum_id), line);
            }
            TypedExprKind::StackAlloc { elem_ty, size } => {
                self.compile_expr(size);
                if let Type::Class(cid) = elem_ty {
                    if self.struct_class_ids.contains(&(cid.0 as u16)) {
                        self.emit(OpCode::NewStructArray(cid.0 as u16), line);
                    } else {
                        let tag = DefaultTag::from_hir_type(elem_ty, &[], self.enums).to_u8();
                        self.emit(OpCode::NewArray(tag), line);
                    }
                } else if let Type::Tuple(tt) = elem_ty {
                    self.emit(OpCode::NewStructArray(tt.class_id.0 as u16), line);
                } else if let Type::Enum(eid) = elem_ty {
                    if self.enums[eid.0].underlying.is_some() {
                        self.emit(OpCode::NewIntEnumArray(eid.0 as u16), line);
                    } else {
                        let tag = DefaultTag::from_hir_type(elem_ty, &[], self.enums).to_u8();
                        self.emit(OpCode::NewArray(tag), line);
                    }
                } else {
                    let tag = DefaultTag::from_hir_type(elem_ty, &[], self.enums).to_u8();
                    self.emit(OpCode::NewArray(tag), line);
                }
                let c0 = self.add_const(Constant::Num(NumVal::Int(0)));
                let cm1 = self.add_const(Constant::Num(NumVal::Int(-1)));
                self.emit(OpCode::Const(c0), line);
                self.emit(OpCode::Const(cm1), line);
                let idx = self.intern_std(crate::stdlib::span::SYM_ARRAY_AS_SPAN);
                self.emit(OpCode::CallStd(idx, 3), line);
            }
            TypedExprKind::ArrayLit { elements, .. } => {
                for el in elements {
                    self.compile_expr(el);
                }
                self.emit(OpCode::MakeArray(elements.len() as u16), line);
            }
            TypedExprKind::MemoryToBytes(inner) => {
                self.compile_expr(inner);
                self.emit(OpCode::ToBytes, line);
            }
            TypedExprKind::MemoryFromBytes {
                target_ty,
                bytes,
                offset,
            } => {
                self.compile_expr(bytes);
                self.compile_expr(offset);
                if let Some(nk) = target_ty.num_kind() {
                    self.emit(OpCode::FromBytesPrim(nk.to_u8()), line);
                } else if *target_ty == Type::Bool {
                    self.emit(OpCode::FromBytesPrim(12), line);
                } else if let Type::Enum(eid) = target_ty {
                    let nk = self.enums[eid.0]
                        .underlying
                        .expect("numeric enum in MemoryFromBytes");
                    self.emit(OpCode::FromBytesPrim(nk.to_u8()), line);
                    self.emit(OpCode::MakeIntEnum(eid.0 as u16), line);
                } else if let Type::Class(cid) = target_ty {
                    self.emit(OpCode::FromBytesStruct(cid.0 as u16), line);
                } else if let Type::Tuple(tt) = target_ty {
                    self.emit(OpCode::FromBytesStruct(tt.class_id.0 as u16), line);
                } else {
                    unreachable!("invalid target_ty in MemoryFromBytes");
                }
            }
        }
    }

    fn compile_when(&mut self, subject: Option<&TypedExpr>, arms: &[TypedWhenArm], line: usize) {
        let mut end_jumps = Vec::new();
        let saved = self.next_slot;

        if let Some(subj_expr) = subject {
            let tmp_subj = self.alloc_temp();
            self.compile_expr(subj_expr);
            self.emit(OpCode::SetLocal(tmp_subj), line);
            self.emit(OpCode::Pop, line);

            for arm in arms {
                let mut next_arm_jumps = Vec::new();
                let is_catch_all = arm
                    .patterns
                    .iter()
                    .any(|p| matches!(p, TypedWhenPattern::Wildcard | TypedWhenPattern::Binding));

                let mut matched_enum_bindings: Option<&Vec<Option<String>>> = None;

                if !is_catch_all {
                    let mut hit_jumps = Vec::new();
                    for pat in &arm.patterns {
                        match pat {
                            TypedWhenPattern::Equals(pe) => {
                                self.emit(OpCode::GetLocal(tmp_subj), pe.span.line);
                                self.compile_expr(pe);
                                self.emit(OpCode::Eq, pe.span.line);
                                let skip_pat = self.emit_jump(OpCode::JumpIfFalse(0), pe.span.line);
                                hit_jumps.push(self.emit_jump(OpCode::Jump(0), pe.span.line));
                                self.patch_jump(skip_pat, self.code.len());
                            }
                            TypedWhenPattern::EnumVariant {
                                variant_idx,
                                bindings,
                            } => {
                                self.emit(OpCode::GetLocal(tmp_subj), line);
                                self.emit(OpCode::CheckEnumTag(*variant_idx), line);
                                let skip_pat = self.emit_jump(OpCode::JumpIfFalse(0), line);
                                hit_jumps.push(self.emit_jump(OpCode::Jump(0), line));
                                self.patch_jump(skip_pat, self.code.len());
                                if bindings.iter().any(|b| b.is_some()) {
                                    matched_enum_bindings = Some(bindings);
                                }
                            }
                            _ => {}
                        }
                    }
                    next_arm_jumps.push(self.emit_jump(OpCode::Jump(0), line));
                    let body_start = self.code.len();
                    for hj in hit_jumps {
                        self.patch_jump(hj, body_start);
                    }
                }

                let mark = self.push_scope();
                if let Some(bname) = &arm.binding {
                    self.emit(OpCode::GetLocal(tmp_subj), line);
                    self.bind_stack_top_to_named_local(bname.clone(), line);
                }
                if let Some(ebinds) = matched_enum_bindings {
                    for (idx, bopt) in ebinds.iter().enumerate() {
                        if let Some(bname) = bopt {
                            self.emit(OpCode::GetLocal(tmp_subj), line);
                            self.emit(OpCode::GetEnumField(idx as u16), line);
                            self.bind_stack_top_to_named_local(bname.clone(), line);
                        }
                    }
                }

                if let Some(guard) = &arm.guard {
                    self.compile_expr(guard);
                    next_arm_jumps.push(self.emit_jump(OpCode::JumpIfFalse(0), guard.span.line));
                }

                for s in &arm.stmts {
                    self.compile_stmt(s);
                }
                if let Some(tail) = &arm.tail {
                    self.compile_expr(tail);
                } else {
                    self.emit(OpCode::Null, line);
                }
                self.pop_scope(mark);
                end_jumps.push(self.emit_jump(OpCode::Jump(0), line));

                let next_arm = self.code.len();
                for nj in next_arm_jumps {
                    self.patch_jump(nj, next_arm);
                }
            }
        } else {
            for arm in arms {
                let mark = self.push_scope();
                let mut next_arm_jmp = None;
                match arm.patterns.first() {
                    Some(TypedWhenPattern::Wildcard) => {}
                    Some(TypedWhenPattern::Cond(cond)) => {
                        self.compile_expr(cond);
                        next_arm_jmp =
                            Some(self.emit_jump(OpCode::JumpIfFalse(0), cond.span.line));
                    }
                    _ => {}
                }
                for s in &arm.stmts {
                    self.compile_stmt(s);
                }
                if let Some(tail) = &arm.tail {
                    self.compile_expr(tail);
                } else {
                    self.emit(OpCode::Null, line);
                }
                self.pop_scope(mark);
                end_jumps.push(self.emit_jump(OpCode::Jump(0), line));

                if let Some(nj) = next_arm_jmp {
                    self.patch_jump(nj, self.code.len());
                }
            }
        }

        self.emit(OpCode::Null, line);
        let end_pc = self.code.len();
        for ej in end_jumps {
            self.patch_jump(ej, end_pc);
        }
        self.clear_slots_from(saved, line);
        self.next_slot = saved;
    }

    fn emit_compound_op(&mut self, cop: TypedCompoundOp, line: usize) {
        match cop {
            TypedCompoundOp::ConcatString => {
                self.emit(OpCode::Concat, line);
            }
            TypedCompoundOp::BinOp(tb) => {
                self.emit(Self::binop_opcode(tb), line);
            }
            TypedCompoundOp::OverloadFunc(fid) => {
                self.emit(OpCode::Call(fid, 2), line);
            }
        }
    }

    fn prepare_target(&mut self, target: &TypedTarget, line: usize) -> PreparedTarget {
        match target {
            TypedTarget::Local(name) => {
                let slot = self.lookup_local(name);
                if self.is_captured(name) {
                    PreparedTarget::CapturedLocal(slot)
                } else {
                    PreparedTarget::Local(slot)
                }
            }
            TypedTarget::Upvalue(idx) => PreparedTarget::Upvalue(*idx),
            TypedTarget::Global(slot) => PreparedTarget::Global(*slot),
            TypedTarget::Field { object, field_idx } => {
                let obj_slot = self.alloc_temp();
                self.compile_expr(object);
                self.emit(OpCode::SetLocal(obj_slot), line);
                self.emit(OpCode::Pop, line);
                PreparedTarget::Field {
                    obj_slot,
                    field_idx: *field_idx,
                }
            }
            TypedTarget::Index { object, index } => {
                let arr_slot = self.alloc_temp();
                let idx_slot = self.alloc_temp();
                self.compile_expr(object);
                self.emit(OpCode::SetLocal(arr_slot), line);
                self.emit(OpCode::Pop, line);
                self.compile_expr(index);
                self.emit(OpCode::SetLocal(idx_slot), line);
                self.emit(OpCode::Pop, line);
                PreparedTarget::Index { arr_slot, idx_slot }
            }
            TypedTarget::StructField { owner, field_idx } => PreparedTarget::StructField {
                owner: Box::new(self.prepare_target(owner, line)),
                field_idx: *field_idx,
            },
        }
    }

    fn emit_read_prepared(&mut self, pt: &PreparedTarget, line: usize) {
        match pt {
            PreparedTarget::Local(s) => {
                self.emit(OpCode::GetLocal(*s), line);
            }
            PreparedTarget::CapturedLocal(s) => {
                self.emit(OpCode::GetLocal(*s), line);
                self.emit(OpCode::LoadCell, line);
            }
            PreparedTarget::Upvalue(u) => {
                self.emit(OpCode::GetUpvalue(*u), line);
            }
            PreparedTarget::Global(s) => {
                self.emit(OpCode::GetGlobal(*s), line);
            }
            PreparedTarget::Field {
                obj_slot,
                field_idx,
            } => {
                self.emit(OpCode::GetLocal(*obj_slot), line);
                self.emit(OpCode::GetField(*field_idx), line);
            }
            PreparedTarget::Index { arr_slot, idx_slot } => {
                self.emit(OpCode::GetLocal(*arr_slot), line);
                self.emit(OpCode::GetLocal(*idx_slot), line);
                self.emit(OpCode::GetIndex, line);
            }
            PreparedTarget::StructField { owner, field_idx } => {
                self.emit_read_prepared(owner, line);
                self.emit(OpCode::GetField(*field_idx), line);
            }
        }
    }

    fn emit_write_prepared(&mut self, pt: &PreparedTarget, val_slot: u16, line: usize) {
        match pt {
            PreparedTarget::Local(s) => {
                self.emit(OpCode::GetLocal(val_slot), line);
                self.emit(OpCode::SetLocal(*s), line);
                self.emit(OpCode::Pop, line);
            }
            PreparedTarget::CapturedLocal(s) => {
                self.emit(OpCode::GetLocal(*s), line);
                self.emit(OpCode::GetLocal(val_slot), line);
                self.emit(OpCode::StoreCell, line);
                self.emit(OpCode::Pop, line);
            }
            PreparedTarget::Upvalue(u) => {
                self.emit(OpCode::GetLocal(val_slot), line);
                self.emit(OpCode::SetUpvalue(*u), line);
                self.emit(OpCode::Pop, line);
            }
            PreparedTarget::Global(s) => {
                self.emit(OpCode::GetLocal(val_slot), line);
                self.emit(OpCode::SetGlobal(*s), line);
                self.emit(OpCode::Pop, line);
            }
            PreparedTarget::Field {
                obj_slot,
                field_idx,
            } => {
                self.emit(OpCode::GetLocal(*obj_slot), line);
                self.emit(OpCode::GetLocal(val_slot), line);
                self.emit(OpCode::SetField(*field_idx), line);
                self.emit(OpCode::Pop, line);
            }
            PreparedTarget::Index { arr_slot, idx_slot } => {
                self.emit(OpCode::GetLocal(*arr_slot), line);
                self.emit(OpCode::GetLocal(*idx_slot), line);
                self.emit(OpCode::GetLocal(val_slot), line);
                self.emit(OpCode::SetIndex, line);
                self.emit(OpCode::Pop, line);
            }
            PreparedTarget::StructField { owner, field_idx } => {
                let tmp_parent = self.alloc_temp();
                self.emit_read_prepared(owner, line);
                self.emit(OpCode::GetLocal(val_slot), line);
                self.emit(OpCode::SetStructFieldCopy(*field_idx), line);
                self.emit(OpCode::SetLocal(tmp_parent), line);
                self.emit(OpCode::Pop, line);
                self.emit_write_prepared(owner, tmp_parent, line);
            }
        }
    }

    fn compile_assign(
        &mut self,
        target: &TypedTarget,
        op: AssignOp,
        value: &TypedExpr,
        compound_op: Option<TypedCompoundOp>,
        is_weak_target: bool,
        line: usize,
    ) {
        if let TypedTarget::StructField { .. } = target {
            let saved = self.next_slot;
            let pt = self.prepare_target(target, line);
            let tmp_val = self.alloc_temp();
            if op == AssignOp::Assign {
                self.compile_expr(value);
            } else {
                self.emit_read_prepared(&pt, line);
                self.compile_expr(value);
                self.emit_compound_op(compound_op.expect("compound_op"), line);
            }
            self.emit(OpCode::SetLocal(tmp_val), line);
            self.emit(OpCode::Pop, line);
            self.emit_write_prepared(&pt, tmp_val, line);
            self.emit(OpCode::GetLocal(tmp_val), line);
            self.clear_slots_from(saved, line);
            self.next_slot = saved;
            return;
        }

        match target {
            TypedTarget::Local(name) => {
                let slot = self.lookup_local(name);
                if self.is_captured(name) {
                    if is_weak_target {
                        let saved = self.next_slot;
                        let tmp_val = self.alloc_temp();
                        self.compile_expr(value);
                        self.emit(OpCode::SetLocal(tmp_val), line);
                        self.emit(OpCode::Pop, line);

                        self.emit(OpCode::GetLocal(slot), line);
                        self.emit(OpCode::GetLocal(tmp_val), line);
                        self.emit(OpCode::MakeWeak, line);
                        self.emit(OpCode::StoreCell, line);
                        self.emit(OpCode::Pop, line);

                        self.emit(OpCode::GetLocal(tmp_val), line);
                        self.clear_slots_from(saved, line);
                        self.next_slot = saved;
                    } else {
                        self.emit(OpCode::GetLocal(slot), line);
                        if op == AssignOp::Assign {
                            self.compile_expr(value);
                        } else {
                            self.emit(OpCode::Dup, line);
                            self.emit(OpCode::LoadCell, line);
                            self.compile_expr(value);
                            self.emit_compound_op(compound_op.expect("compound_op"), line);
                        }
                        self.emit(OpCode::StoreCell, line);
                    }
                } else if is_weak_target {
                    self.compile_expr(value);
                    self.emit(OpCode::Dup, line);
                    self.emit(OpCode::MakeWeak, line);
                    self.emit(OpCode::SetLocal(slot), line);
                    self.emit(OpCode::Pop, line);
                } else {
                    if op == AssignOp::Assign {
                        self.compile_expr(value);
                    } else {
                        self.emit(OpCode::GetLocal(slot), line);
                        self.compile_expr(value);
                        self.emit_compound_op(compound_op.expect("compound_op"), line);
                    }
                    self.emit(OpCode::SetLocal(slot), line);
                }
            }
            TypedTarget::Upvalue(idx) => {
                if is_weak_target {
                    self.compile_expr(value);
                    self.emit(OpCode::Dup, line);
                    self.emit(OpCode::MakeWeak, line);
                    self.emit(OpCode::SetUpvalue(*idx), line);
                    self.emit(OpCode::Pop, line);
                } else {
                    if op == AssignOp::Assign {
                        self.compile_expr(value);
                    } else {
                        self.emit(OpCode::GetUpvalue(*idx), line);
                        self.compile_expr(value);
                        self.emit_compound_op(compound_op.expect("compound_op"), line);
                    }
                    self.emit(OpCode::SetUpvalue(*idx), line);
                }
            }
            TypedTarget::Global(slot) => {
                if is_weak_target {
                    self.compile_expr(value);
                    self.emit(OpCode::Dup, line);
                    self.emit(OpCode::MakeWeak, line);
                    self.emit(OpCode::SetGlobal(*slot), line);
                    self.emit(OpCode::Pop, line);
                } else {
                    if op == AssignOp::Assign {
                        self.compile_expr(value);
                    } else {
                        self.emit(OpCode::GetGlobal(*slot), line);
                        self.compile_expr(value);
                        self.emit_compound_op(compound_op.expect("compound_op"), line);
                    }
                    self.emit(OpCode::SetGlobal(*slot), line);
                }
            }
            TypedTarget::Field { object, field_idx } => {
                if is_weak_target {
                    let saved = self.next_slot;
                    let tmp_obj = self.alloc_temp();
                    let tmp_val = self.alloc_temp();
                    self.compile_expr(object);
                    self.emit(OpCode::SetLocal(tmp_obj), line);
                    self.emit(OpCode::Pop, line);
                    self.compile_expr(value);
                    self.emit(OpCode::SetLocal(tmp_val), line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_obj), line);
                    self.emit(OpCode::GetLocal(tmp_val), line);
                    self.emit(OpCode::MakeWeak, line);
                    self.emit(OpCode::SetField(*field_idx), line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_val), line);
                    self.clear_slots_from(saved, line);
                    self.next_slot = saved;
                } else {
                    self.compile_expr(object);
                    if op == AssignOp::Assign {
                        self.compile_expr(value);
                    } else {
                        self.emit(OpCode::Dup, line);
                        self.emit(OpCode::GetField(*field_idx), line);
                        self.compile_expr(value);
                        self.emit_compound_op(compound_op.expect("compound_op"), line);
                    }
                    self.emit(OpCode::SetField(*field_idx), line);
                }
            }
            TypedTarget::Index { object, index } => {
                if op == AssignOp::Assign {
                    self.compile_expr(object);
                    self.compile_expr(index);
                    self.compile_expr(value);
                    self.emit(OpCode::SetIndex, line);
                } else {
                    let saved = self.next_slot;
                    let tmp_arr = self.alloc_temp();
                    let tmp_idx = self.alloc_temp();
                    self.compile_expr(object);
                    self.emit(OpCode::SetLocal(tmp_arr), line);
                    self.emit(OpCode::Pop, line);
                    self.compile_expr(index);
                    self.emit(OpCode::SetLocal(tmp_idx), line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_arr), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::GetLocal(tmp_arr), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::GetIndex, line);
                    self.compile_expr(value);
                    self.emit_compound_op(compound_op.expect("compound_op"), line);
                    self.emit(OpCode::SetIndex, line);
                    self.clear_slots_from(saved, line);
                    self.next_slot = saved;
                }
            }
            TypedTarget::StructField { .. } => unreachable!(),
        }
    }

    fn emit_step_one(&mut self, op: UpdateOp, num_kind: NumKind, line: usize) {
        self.emit_const(Constant::Num(NumVal::from_i128(num_kind, 1)), line);
        let code = if op == UpdateOp::Inc {
            OpCode::AddNum(num_kind.to_u8())
        } else {
            OpCode::SubNum(num_kind.to_u8())
        };
        self.emit(code, line);
    }

    fn compile_update(
        &mut self,
        target: &TypedTarget,
        op: UpdateOp,
        prefix: bool,
        num_kind: NumKind,
        line: usize,
    ) {
        if let TypedTarget::StructField { .. } = target {
            let saved = self.next_slot;
            let pt = self.prepare_target(target, line);
            let tmp_old = self.alloc_temp();
            let tmp_new = self.alloc_temp();

            self.emit_read_prepared(&pt, line);
            self.emit(OpCode::SetLocal(tmp_old), line);
            self.emit(OpCode::Pop, line);

            self.emit(OpCode::GetLocal(tmp_old), line);
            self.emit_step_one(op, num_kind, line);
            self.emit(OpCode::SetLocal(tmp_new), line);
            self.emit(OpCode::Pop, line);

            self.emit_write_prepared(&pt, tmp_new, line);
            self.emit(
                OpCode::GetLocal(if prefix { tmp_new } else { tmp_old }),
                line,
            );
            self.clear_slots_from(saved, line);
            self.next_slot = saved;
            return;
        }

        match target {
            TypedTarget::Local(name) => {
                let slot = self.lookup_local(name);
                if self.is_captured(name) {
                    if prefix {
                        self.emit(OpCode::GetLocal(slot), line);
                        self.emit(OpCode::Dup, line);
                        self.emit(OpCode::LoadCell, line);
                        self.emit_step_one(op, num_kind, line);
                        self.emit(OpCode::StoreCell, line);
                    } else {
                        let saved = self.next_slot;
                        let tmp_old = self.alloc_temp();
                        self.emit(OpCode::GetLocal(slot), line);
                        self.emit(OpCode::LoadCell, line);
                        self.emit(OpCode::SetLocal(tmp_old), line);
                        self.emit(OpCode::Pop, line);

                        self.emit(OpCode::GetLocal(slot), line);
                        self.emit(OpCode::GetLocal(tmp_old), line);
                        self.emit_step_one(op, num_kind, line);
                        self.emit(OpCode::StoreCell, line);
                        self.emit(OpCode::Pop, line);

                        self.emit(OpCode::GetLocal(tmp_old), line);
                        self.clear_slots_from(saved, line);
                        self.next_slot = saved;
                    }
                } else if prefix {
                    self.emit(OpCode::GetLocal(slot), line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetLocal(slot), line);
                } else {
                    self.emit(OpCode::GetLocal(slot), line);
                    self.emit(OpCode::Dup, line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetLocal(slot), line);
                    self.emit(OpCode::Pop, line);
                }
            }
            TypedTarget::Upvalue(idx) => {
                if prefix {
                    self.emit(OpCode::GetUpvalue(*idx), line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetUpvalue(*idx), line);
                } else {
                    self.emit(OpCode::GetUpvalue(*idx), line);
                    self.emit(OpCode::Dup, line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetUpvalue(*idx), line);
                    self.emit(OpCode::Pop, line);
                }
            }
            TypedTarget::Global(slot) => {
                if prefix {
                    self.emit(OpCode::GetGlobal(*slot), line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetGlobal(*slot), line);
                } else {
                    self.emit(OpCode::GetGlobal(*slot), line);
                    self.emit(OpCode::Dup, line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetGlobal(*slot), line);
                    self.emit(OpCode::Pop, line);
                }
            }
            TypedTarget::Field { object, field_idx } => {
                if prefix {
                    self.compile_expr(object);
                    self.emit(OpCode::Dup, line);
                    self.emit(OpCode::GetField(*field_idx), line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetField(*field_idx), line);
                } else {
                    let saved = self.next_slot;
                    let tmp_obj = self.alloc_temp();
                    let tmp_old = self.alloc_temp();
                    self.compile_expr(object);
                    self.emit(OpCode::SetLocal(tmp_obj), line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_obj), line);
                    self.emit(OpCode::GetField(*field_idx), line);
                    self.emit(OpCode::SetLocal(tmp_old), line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_obj), line);
                    self.emit(OpCode::GetLocal(tmp_old), line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetField(*field_idx), line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_old), line);
                    self.clear_slots_from(saved, line);
                    self.next_slot = saved;
                }
            }
            TypedTarget::Index { object, index } => {
                let saved = self.next_slot;
                let tmp_arr = self.alloc_temp();
                let tmp_idx = self.alloc_temp();
                self.compile_expr(object);
                self.emit(OpCode::SetLocal(tmp_arr), line);
                self.emit(OpCode::Pop, line);
                self.compile_expr(index);
                self.emit(OpCode::SetLocal(tmp_idx), line);
                self.emit(OpCode::Pop, line);

                if prefix {
                    self.emit(OpCode::GetLocal(tmp_arr), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::GetLocal(tmp_arr), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::GetIndex, line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetIndex, line);
                } else {
                    let tmp_old = self.alloc_temp();
                    self.emit(OpCode::GetLocal(tmp_arr), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::GetIndex, line);
                    self.emit(OpCode::SetLocal(tmp_old), line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_arr), line);
                    self.emit(OpCode::GetLocal(tmp_idx), line);
                    self.emit(OpCode::GetLocal(tmp_old), line);
                    self.emit_step_one(op, num_kind, line);
                    self.emit(OpCode::SetIndex, line);
                    self.emit(OpCode::Pop, line);

                    self.emit(OpCode::GetLocal(tmp_old), line);
                }
                self.clear_slots_from(saved, line);
                self.next_slot = saved;
            }
            TypedTarget::StructField { .. } => unreachable!(),
        }
    }
}
