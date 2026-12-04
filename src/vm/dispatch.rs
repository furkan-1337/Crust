use super::*;

impl Vm {
    #[inline]
    pub(super) fn run_safepoint(
        &mut self,
        stop_depth: usize,
        elapsed_ops: u32,
    ) -> Result<bool, RuntimeError> {
        if self.finalizer_depth == 0 && self.heap.possible_roots_len() >= AUTO_CYCLE_THRESHOLD {
            self.collect_cycles()?;
        }

        if self.finalizer_depth == 0 && stop_depth == 0 {
            if !self.pending_workers.is_empty()
                || !self.timer_tasks.is_empty()
                || !self.composite_tasks.is_empty()
            {
                self.poll_scheduler_events()?;
            }
            if !self.ready_queue.is_empty() {
                self.quantum_steps += elapsed_ops;
                if self.quantum_steps >= FIBER_QUANTUM {
                    self.quantum_steps = 0;
                    let cur = self.current_fiber;
                    self.fibers[cur].status = FiberStatus::Ready;
                    self.ready_queue.push_back(cur);
                    self.schedule_next(stop_depth)?;
                    return Ok(true);
                }
            } else {
                self.quantum_steps = 0;
            }
        }
        Ok(false)
    }

    pub(super) fn execute_until(&mut self, stop_depth: usize) -> Result<Value, RuntimeError> {
        if self.profiling_enabled && self.profiler.is_some() {
            self.execute_until_impl::<true>(stop_depth)
        } else {
            self.execute_until_impl::<false>(stop_depth)
        }
    }

    fn execute_until_impl<const PROFILE: bool>(
        &mut self,
        stop_depth: usize,
    ) -> Result<Value, RuntimeError> {
        let mut frame_idx = self.frames.len() - 1;
        let mut chunk_ref = self.frames[frame_idx].chunk;
        let mut ip = self.frames[frame_idx].ip;
        let mut base_slot = self.frames[frame_idx].base_slot;
        let (mut code_ptr, mut code_len, mut consts_ptr) = self.get_chunk_views(chunk_ref);
        let mut ops_since_safepoint: u32 = 0;

        macro_rules! sync_ip {
            () => {
                self.frames[frame_idx].ip = ip;
            };
        }

        macro_rules! local_ref {
            ($slot:expr) => {{
                let idx = base_slot + ($slot as usize);
                debug_assert!(idx < self.stack.len());
                // SAFETY: `enter_frame` / `enter_func_fast!` pre-allocates `local_count` slots on entry.
                unsafe { self.stack.get_unchecked(idx) }
            }};
        }

        macro_rules! local_mut {
            ($slot:expr) => {{
                let idx = base_slot + ($slot as usize);
                debug_assert!(idx < self.stack.len());
                // SAFETY: `enter_frame` / `enter_func_fast!` pre-allocates `local_count` slots on entry.
                unsafe { self.stack.get_unchecked_mut(idx) }
            }};
        }

        macro_rules! write_slot_fast {
            ($dst:expr, $val:expr) => {{
                let dst: &mut Value = $dst;
                let new_v: Value = $val;
                if dst.is_trivial_drop() {
                    // SAFETY: `is_trivial_drop()` guarantees the overwritten value has no destructor.
                    unsafe { std::ptr::write(dst, new_v) };
                } else {
                    let old = std::mem::replace(dst, new_v);
                    release_val_synced!(old);
                }
            }};
        }

        macro_rules! reload_frame {
            () => {{
                frame_idx = self.frames.len() - 1;
                let f = &self.frames[frame_idx];
                chunk_ref = f.chunk;
                ip = f.ip;
                base_slot = f.base_slot;
                let views = self.get_chunk_views(chunk_ref);
                code_ptr = views.0;
                code_len = views.1;
                consts_ptr = views.2;
            }};
        }

        macro_rules! release_val_synced {
            ($val:expr) => {{
                let v = $val;
                if v.needs_arc() {
                    sync_ip!();
                    self.release_value(v)?;
                }
            }};
        }

        macro_rules! throw_exc_and_reload {
            ($msg:expr) => {{
                sync_ip!();
                self.throw_exception($msg, stop_depth)?;
                reload_frame!();
                continue;
            }};
        }

        macro_rules! err_synced {
            ($msg:expr) => {{
                sync_ip!();
                return Err(self.runtime_error($msg));
            }};
        }

        macro_rules! pop_i32_fast {
            () => {
                match self.stack.pop() {
                    Some(Value::Int(v)) => v,
                    Some(other) => {
                        sync_ip!();
                        let _ = self.release_value(other);
                        return Err(self.runtime_error("internal VM error: expected int"));
                    }
                    None => err_synced!("internal VM error: stack underflow"),
                }
            };
        }

        macro_rules! pop_f64_fast {
            () => {
                match self.stack.pop() {
                    Some(Value::Double(v)) => v,
                    Some(other) => {
                        sync_ip!();
                        let _ = self.release_value(other);
                        return Err(self.runtime_error("internal VM error: expected double"));
                    }
                    None => err_synced!("internal VM error: stack underflow"),
                }
            };
        }

        macro_rules! pop_bool_fast {
            () => {
                match self.stack.pop() {
                    Some(Value::Bool(v)) => v,
                    Some(other) => {
                        sync_ip!();
                        let _ = self.release_value(other);
                        return Err(self.runtime_error("internal VM error: expected bool"));
                    }
                    None => err_synced!("internal VM error: stack underflow"),
                }
            };
        }

        macro_rules! enter_func_fast {
            ($fid:expr, $arity:expr) => {{
                let fid_v: u16 = $fid;
                let arity_v: u8 = $arity;
                if !PROFILE && !self.hotness_enabled && self.frames.len() < MAX_FRAMES {
                    sync_ip!();
                    debug_assert!((fid_v as usize) < self.functions.len());
                    // SAFETY: compiler-validated function index; single lookup caches ptrs too.
                    let local_count =
                        unsafe { self.functions.get_unchecked(fid_v as usize) }.local_count as usize;
                    let new_base = self.stack.len() - arity_v as usize;
                    let extra = local_count.saturating_sub(arity_v as usize);
                    if extra > 0 {
                        self.stack.resize(self.stack.len() + extra, Value::Null);
                    }
                    let cref = ChunkRef::Func(fid_v);
                    self.frames.push(CallFrame {
                        chunk: cref,
                        ip: 0,
                        base_slot: new_base,
                        closure: None,
                    });
                    frame_idx = self.frames.len() - 1;
                    chunk_ref = cref;
                    ip = 0;
                    base_slot = new_base;
                    let f = unsafe { self.functions.get_unchecked(fid_v as usize) };
                    code_ptr = f.code.as_ptr();
                    code_len = f.code.len();
                    consts_ptr = f.constants.as_ptr();
                    ops_since_safepoint = ops_since_safepoint.saturating_add(16);
                    if ops_since_safepoint >= SAFEPOINT_INTERVAL {
                        let elapsed = ops_since_safepoint;
                        ops_since_safepoint = 0;
                        sync_ip!();
                        if self.run_safepoint(stop_depth, elapsed)? {
                            reload_frame!();
                        }
                    }
                } else {
                    sync_ip!();
                    if self.hotness_enabled {
                        self.record_func_call(fid_v);
                    }
                    self.enter_frame(ChunkRef::Func(fid_v), arity_v, None)?;
                    reload_frame!();
                    ops_since_safepoint = ops_since_safepoint.saturating_add(16);
                    if ops_since_safepoint >= SAFEPOINT_INTERVAL {
                        let elapsed = ops_since_safepoint;
                        ops_since_safepoint = 0;
                        sync_ip!();
                        if self.run_safepoint(stop_depth, elapsed)? {
                            reload_frame!();
                        }
                    }
                }
            }};
        }

        macro_rules! return_val_fast {
            ($ret:expr) => {{
                let ret_v = $ret;
                let has_handler = self
                    .handlers
                    .last()
                    .is_some_and(|h| h.frame_idx >= frame_idx);
                if !PROFILE
                    && !has_handler
                    && self.frames[frame_idx].closure.is_none()
                    && self.frames.len() > stop_depth + 1
                {
                    self.frames.pop();
                    while self.stack.len() > base_slot {
                        let val = unsafe { self.stack.pop().unwrap_unchecked() };
                        if val.is_trivial_drop() {
                            std::mem::forget(val);
                        } else if val.needs_arc() {
                            if let Err(err) = self.release_value(val) {
                                let _ = self.release_value(ret_v);
                                return Err(err);
                            }
                        }
                    }
                    self.stack.push(ret_v);
                    frame_idx = self.frames.len() - 1;
                    let f = unsafe { self.frames.get_unchecked(frame_idx) };
                    chunk_ref = f.chunk;
                    ip = f.ip;
                    base_slot = f.base_slot;
                    let views = self.get_chunk_views(chunk_ref);
                    code_ptr = views.0;
                    code_len = views.1;
                    consts_ptr = views.2;
                } else {
                    sync_ip!();
                    while self.handlers.last().is_some_and(|h| h.frame_idx >= frame_idx) {
                        self.handlers.pop();
                    }
                    if let Err(err) = self.pop_frames_to(frame_idx) {
                        let _ = self.release_value(ret_v);
                        return Err(err);
                    }
                    if self.frames.len() <= stop_depth {
                        if self.current_fiber == 0 {
                            if !self.repl_session_active {
                                self.teardown_background_fibers()?;
                            }
                            return Ok(ret_v);
                        }
                        let fid = self.current_fiber;
                        self.complete_current_fiber(fid, TaskStatus::Completed(ret_v))?;
                        self.schedule_next(stop_depth)?;
                        reload_frame!();
                        continue;
                    }
                    self.stack.push(ret_v);
                    reload_frame!();
                }
            }};
        }

        macro_rules! take_jump {
            ($target:expr) => {{
                let target_usize = $target as usize;
                let prev_ip = ip;
                ip = target_usize;
                if target_usize < prev_ip {
                    if PROFILE {
                        if let Some(p) = &mut self.profiler {
                            p.on_back_edge(chunk_ref);
                        }
                    }
                    if self.hotness_enabled {
                        self.record_back_edge(chunk_ref);
                    }
                    #[cfg(feature = "jit")]
                    if !PROFILE && self.jit_active() {
                        if let ChunkRef::Func(fid) = chunk_ref {
                            let fidx = fid as usize;
                            if unsafe { *self.jit_compiled_state.get_unchecked(fidx) } == 0 {
                                let bc = unsafe { self.jit_back_edge_counts.get_unchecked_mut(fidx) };
                                *bc += 1;
                                if *bc >= cranelift_jit::JIT_BACK_EDGE_THRESHOLD {
                                    let _ = self.try_compile_jit_from_frame(fid, base_slot);
                                }
                            }
                        }
                    }
                    ops_since_safepoint =
                        ops_since_safepoint.saturating_add((prev_ip - target_usize + 1) as u32);
                    if ops_since_safepoint >= SAFEPOINT_INTERVAL {
                        let elapsed = ops_since_safepoint;
                        ops_since_safepoint = 0;
                        sync_ip!();
                        if self.run_safepoint(stop_depth, elapsed)? {
                            reload_frame!();
                        }
                    }
                }
            }};
        }

        loop {
            let op_pc = ip;
            let op = if op_pc < code_len {
                // SAFETY: `code_ptr` points into the immutable `Vec<OpCode>` of the active chunk,
                // refreshed whenever the active frame changes via `reload_frame!` / `enter_func_fast!`.
                unsafe { *code_ptr.add(op_pc) }
            } else {
                OpCode::ReturnVoid
            };
            ip = op_pc + 1;
            if PROFILE {
                let cur_fiber = self.current_fiber;
                if let Some(p) = &mut self.profiler {
                    p.on_op(cur_fiber, chunk_ref, op);
                }
            }

            match op {
                OpCode::Const(idx) => {
                    // SAFETY: `consts_ptr` points to the active chunk's constant pool and `idx` is compiler-validated.
                    let num_opt = match unsafe { &*consts_ptr.add(idx as usize) } {
                        Constant::Num(nv) => Some(*nv),
                        Constant::String(_) => None,
                    };
                    let val = match num_opt {
                        Some(nv) => Value::from_num_val(nv),
                        None => Value::String(self.load_string_const(chunk_ref, idx)),
                    };
                    self.stack.push(val);
                }
                OpCode::Null => self.stack.push(Value::Null),
                OpCode::True => self.stack.push(Value::Bool(true)),
                OpCode::False => self.stack.push(Value::Bool(false)),
                OpCode::Pop => {
                    let val = self.pop()?;
                    release_val_synced!(val);
                }
                OpCode::Dup => {
                    let top = match self.stack.last().cloned() {
                        Some(v) => v,
                        None => err_synced!("stack underflow on DUP"),
                    };
                    if top.needs_arc() {
                        self.retain_value(&top);
                    }
                    self.stack.push(top);
                }
                OpCode::GetLocal(slot) => {
                    let val = local_ref!(slot).clone();
                    if val.needs_arc() {
                        self.retain_value(&val);
                    }
                    self.stack.push(val);
                }
                OpCode::SetLocal(slot) => {
                    let val = match self.stack.last().cloned() {
                        Some(v) => v,
                        None => err_synced!("stack underflow on SET_LOCAL"),
                    };
                    if val.needs_arc() {
                        self.retain_value(&val);
                    }
                    write_slot_fast!(local_mut!(slot), val);
                }
                OpCode::StoreLocal(slot) => {
                    let val = match self.stack.pop() {
                        Some(v) => v,
                        None => err_synced!("stack underflow on STORE_LOCAL"),
                    };
                    write_slot_fast!(local_mut!(slot), val);
                }
                OpCode::CopyLocal(dst, src) => {
                    let val = local_ref!(src).clone();
                    if val.needs_arc() {
                        self.retain_value(&val);
                    }
                    write_slot_fast!(local_mut!(dst), val);
                }
                OpCode::ClearLocals(start, end) => {
                    let s = base_slot + start as usize;
                    let e = base_slot + end as usize;
                    for slot_idx in (s..e).rev() {
                        let old = std::mem::replace(&mut self.stack[slot_idx], Value::Null);
                        release_val_synced!(old);
                    }
                }
                OpCode::GetGlobal(slot) => {
                    let val = self.globals[slot as usize].clone();
                    self.retain_value(&val);
                    self.stack.push(val);
                }
                OpCode::SetGlobal(slot) => {
                    let val = match self.stack.last().cloned() {
                        Some(v) => v,
                        None => err_synced!("stack underflow on SET_GLOBAL"),
                    };
                    self.retain_value(&val);
                    let old = std::mem::replace(&mut self.globals[slot as usize], val);
                    release_val_synced!(old);
                }
                OpCode::StoreGlobal(slot) => {
                    let val = self.pop()?;
                    let old = std::mem::replace(&mut self.globals[slot as usize], val);
                    release_val_synced!(old);
                }
                OpCode::MakeWeak => {
                    let val = self.pop()?;
                    match val {
                        Value::Null => {
                            self.stack.push(Value::Weak(None));
                        }
                        Value::Instance(id)
                        | Value::Array(id)
                        | Value::List(id)
                        | Value::Map(id)
                        | Value::Set(id)
                        | Value::Json(id)
                        | Value::Channel(id)
                        | Value::Task(id)
                        | Value::Closure(id)
                        | Value::Cell(id)
                        | Value::Enum(id) => {
                            self.heap.retain_weak(id);
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(Value::Weak(Some(id)));
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected reference or null in MAKE_WEAK");
                        }
                    }
                }
                OpCode::UpgradeWeak => {
                    let val = self.pop()?;
                    match val {
                        Value::Weak(None) => {
                            self.stack.push(Value::Null);
                        }
                        Value::Weak(Some(id)) => {
                            let upgraded = self.heap.upgrade_weak(id).unwrap_or(Value::Null);
                            self.heap.release_weak(id);
                            self.stack.push(upgraded);
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected weak reference in UPGRADE_WEAK");
                        }
                    }
                }
                OpCode::WeakIsAlive => {
                    let val = self.pop()?;
                    match val {
                        Value::Weak(None) => {
                            self.stack.push(Value::Bool(false));
                        }
                        Value::Weak(Some(id)) => {
                            let alive = self.heap.is_alive(id);
                            self.heap.release_weak(id);
                            self.stack.push(Value::Bool(alive));
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected weak reference in WEAK_IS_ALIVE");
                        }
                    }
                }
                OpCode::NewCell => {
                    let v = self.pop()?;
                    let cid = self.heap.alloc(HeapObject::Cell(v));
                    self.stack.push(Value::Cell(cid));
                }
                OpCode::LoadCell => {
                    let cell_val = self.pop()?;
                    match cell_val {
                        Value::Cell(id) => {
                            let inner = self.heap.get_cell(id).clone();
                            self.retain_value(&inner);
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(inner);
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected cell in LOAD_CELL");
                        }
                    }
                }
                OpCode::StoreCell => {
                    let val = self.pop()?;
                    let cell_val = self.pop()?;
                    match cell_val {
                        Value::Cell(id) => {
                            self.retain_value(&val);
                            let old = self.heap.cell_replace(id, val.clone());
                            release_val_synced!(old);
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(val);
                        }
                        other => {
                            release_val_synced!(val);
                            release_val_synced!(other);
                            err_synced!("expected cell in STORE_CELL");
                        }
                    }
                }
                OpCode::MakeClosure(fid, cap_count) => {
                    let start = self.stack.len() - cap_count as usize;
                    let raw_caps: Vec<Value> = self.stack.drain(start..).collect();
                    let mut upvalues = Vec::with_capacity(cap_count as usize);
                    let mut iter = raw_caps.into_iter();
                    while let Some(v) = iter.next() {
                        match v {
                            Value::Cell(id) => upvalues.push(id),
                            other => {
                                release_val_synced!(other);
                                for rem in iter {
                                    release_val_synced!(rem);
                                }
                                sync_ip!();
                                for uid in upvalues {
                                    self.release_obj(uid)?;
                                }
                                err_synced!("expected cell in MAKE_CLOSURE");
                            }
                        }
                    }
                    let cid = self.heap.alloc(HeapObject::Closure(ClosureVal {
                        func_id: fid,
                        upvalues,
                    }));
                    self.stack.push(Value::Closure(cid));
                }
                OpCode::GetUpvalue(idx) => {
                    let Some(cid) = self.frames[frame_idx].closure else {
                        err_synced!("missing closure in GET_UPVALUE");
                    };
                    let cell_id = self.heap.get_closure(cid).upvalues[idx as usize];
                    let val = self.heap.get_cell(cell_id).clone();
                    self.retain_value(&val);
                    self.stack.push(val);
                }
                OpCode::SetUpvalue(idx) => {
                    let val = match self.stack.last().cloned() {
                        Some(v) => v,
                        None => err_synced!("stack underflow on SET_UPVALUE"),
                    };
                    self.retain_value(&val);
                    let Some(cid) = self.frames[frame_idx].closure else {
                        err_synced!("missing closure in SET_UPVALUE");
                    };
                    let cell_id = self.heap.get_closure(cid).upvalues[idx as usize];
                    let old = self.heap.cell_replace(cell_id, val);
                    release_val_synced!(old);
                }
                OpCode::GetUpvalueCell(idx) => {
                    let cid = self.frames[frame_idx]
                        .closure
                        .ok_or_else(|| {
                            self.runtime_error("missing closure in GET_UPVALUE_CELL")
                        })?;
                    let cell_id = self.heap.get_closure(cid).upvalues[idx as usize];
                    self.heap.retain_strong(cell_id);
                    self.stack.push(Value::Cell(cell_id));
                }
                OpCode::CallClosure(argc) => {
                    let callee_idx = self.stack.len() - 1 - argc as usize;
                    let (cid, fid) = match &self.stack[callee_idx] {
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on closure call");
                        }
                        Value::Closure(id) => {
                            let id = *id;
                            let fid = self.heap.get_closure(id).func_id;
                            (id, fid)
                        }
                        _ => err_synced!("expected closure in CALL_CLOSURE"),
                    };
                    let total_arity = 1 + argc;
                    if self.functions[fid as usize].arity != total_arity {
                        err_synced!("closure arity mismatch");
                    }
                    self.heap.retain_strong(cid);
                    sync_ip!();
                    if self.hotness_enabled {
                        self.record_func_call(fid);
                    }
                    self.enter_frame(ChunkRef::Func(fid), total_arity, Some(cid))?;
                    reload_frame!();
                }
                OpCode::CastNum(from_u8, to_u8) => {
                    let from_k = NumKind::from_u8(from_u8)
                        .ok_or_else(|| self.runtime_error("invalid source numeric kind"))?;
                    let to_k = NumKind::from_u8(to_u8)
                        .ok_or_else(|| self.runtime_error("invalid target numeric kind"))?;
                    let v = self.pop_num(from_k)?;
                    self.stack.push(Value::from_num_val(cast_num_val(v, to_k)));
                }
                OpCode::ToString => {
                    let val = self.pop()?;
                    let s = format_value(&val, &self.heap, &self.classes, &self.enums);
                    release_val_synced!(val);
                    self.stack.push(Value::String(Rc::new(s)));
                }
                OpCode::AddNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_add(a, b)));
                }
                OpCode::SubNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_sub(a, b)));
                }
                OpCode::MulNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_mul(a, b)));
                }
                OpCode::DivNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    match num_div(a, b) {
                        Ok(res) => self.stack.push(Value::from_num_val(res)),
                        Err(msg) => {
                            throw_exc_and_reload!(msg);
                        }
                    }
                }
                OpCode::ModNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    match num_rem(a, b) {
                        Ok(res) => self.stack.push(Value::from_num_val(res)),
                        Err(msg) => {
                            throw_exc_and_reload!(msg);
                        }
                    }
                }
                OpCode::NegNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_neg(a)));
                }
                OpCode::AddInt => {
                    let b = pop_i32_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Int(a)) => *a = a.wrapping_add(b),
                        Some(_) => err_synced!("internal VM error: expected int"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::SubInt => {
                    let b = pop_i32_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Int(a)) => *a = a.wrapping_sub(b),
                        Some(_) => err_synced!("internal VM error: expected int"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::MulInt => {
                    let b = pop_i32_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Int(a)) => *a = a.wrapping_mul(b),
                        Some(_) => err_synced!("internal VM error: expected int"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::LtInt => {
                    let b = pop_i32_fast!();
                    let a = pop_i32_fast!();
                    self.stack.push(Value::Bool(a < b));
                }
                OpCode::LeInt => {
                    let b = pop_i32_fast!();
                    let a = pop_i32_fast!();
                    self.stack.push(Value::Bool(a <= b));
                }
                OpCode::GtInt => {
                    let b = pop_i32_fast!();
                    let a = pop_i32_fast!();
                    self.stack.push(Value::Bool(a > b));
                }
                OpCode::GeInt => {
                    let b = pop_i32_fast!();
                    let a = pop_i32_fast!();
                    self.stack.push(Value::Bool(a >= b));
                }
                OpCode::BitAndInt => {
                    let b = pop_i32_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Int(a)) => *a &= b,
                        Some(_) => err_synced!("internal VM error: expected int"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::BitAndLocalIntConst(slot, mask) => {
                    let v = match local_ref!(slot) {
                        Value::Int(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected int in BIT_AND_LOCAL_INT_CONST"
                        ),
                    };
                    self.stack.push(Value::Int(v & (mask as i32)));
                }
                OpCode::AddDouble => {
                    let b = pop_f64_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a += b,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::SubDouble => {
                    let b = pop_f64_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a -= b,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::MulDouble => {
                    let b = pop_f64_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a *= b,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::DivDouble => {
                    let b = pop_f64_fast!();
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a /= b,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::NegDouble => {
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a = -*a,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::LtDouble => {
                    let b = pop_f64_fast!();
                    let a = pop_f64_fast!();
                    self.stack.push(Value::Bool(a < b));
                }
                OpCode::LeDouble => {
                    let b = pop_f64_fast!();
                    let a = pop_f64_fast!();
                    self.stack.push(Value::Bool(a <= b));
                }
                OpCode::GtDouble => {
                    let b = pop_f64_fast!();
                    let a = pop_f64_fast!();
                    self.stack.push(Value::Bool(a > b));
                }
                OpCode::GeDouble => {
                    let b = pop_f64_fast!();
                    let a = pop_f64_fast!();
                    self.stack.push(Value::Bool(a >= b));
                }
                OpCode::SqrtDouble => {
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a = a.sqrt(),
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::LeDoubleJumpIfFalse(target) => {
                    let b = pop_f64_fast!();
                    let a = pop_f64_fast!();
                    if !(a <= b) {
                        take_jump!(target);
                    }
                }
                OpCode::LeDoubleConstJumpIfFalse(cidx, target) => {
                    let a = pop_f64_fast!();
                    let b = match unsafe { &*consts_ptr.add(cidx as usize) } {
                        Constant::Num(NumVal::Double(v)) => *v,
                        _ => err_synced!(
                            "internal VM error: expected double const in LE_DOUBLE_CONST_JUMP_IF_FALSE"
                        ),
                    };
                    if !(a <= b) {
                        take_jump!(target);
                    }
                }
                OpCode::LtDoubleJumpIfFalse(target) => {
                    let b = pop_f64_fast!();
                    let a = pop_f64_fast!();
                    if !(a < b) {
                        take_jump!(target);
                    }
                }
                OpCode::IncLocalInt(slot, delta) => {
                    match local_mut!(slot) {
                        Value::Int(v) => *v = v.wrapping_add(delta as i32),
                        _ => err_synced!("internal VM error: expected int in INC_LOCAL_INT"),
                    }
                }
                OpCode::AddLocalIntConst(slot, k) => {
                    let v = match local_ref!(slot) {
                        Value::Int(x) => *x,
                        _ => err_synced!("internal VM error: expected int in ADD_LOCAL_INT_CONST"),
                    };
                    self.stack.push(Value::Int(v.wrapping_add(k as i32)));
                }
                OpCode::AddAssignLocalInt(dst, src) => {
                    let s = match local_ref!(src) {
                        Value::Int(x) => *x,
                        _ => err_synced!("internal VM error: expected int src in ADD_ASSIGN_LOCAL_INT"),
                    };
                    match local_mut!(dst) {
                        Value::Int(d) => *d = d.wrapping_add(s),
                        _ => err_synced!("internal VM error: expected int dst in ADD_ASSIGN_LOCAL_INT"),
                    }
                }
                OpCode::IncLocalLong(slot, delta) => {
                    match local_mut!(slot) {
                        Value::Long(v) => *v = v.wrapping_add(delta as i64),
                        _ => err_synced!("internal VM error: expected long in INC_LOCAL_LONG"),
                    }
                }
                OpCode::AddLocalsDouble(a, b) => {
                    let (va, vb) = match (local_ref!(a), local_ref!(b)) {
                        (Value::Double(x), Value::Double(y)) => (*x, *y),
                        _ => err_synced!("internal VM error: expected double in ADD_LOCALS_DOUBLE"),
                    };
                    self.stack.push(Value::Double(va + vb));
                }
                OpCode::SubLocalsDouble(a, b) => {
                    let (va, vb) = match (local_ref!(a), local_ref!(b)) {
                        (Value::Double(x), Value::Double(y)) => (*x, *y),
                        _ => err_synced!("internal VM error: expected double in SUB_LOCALS_DOUBLE"),
                    };
                    self.stack.push(Value::Double(va - vb));
                }
                OpCode::MulLocalsDouble(a, b) => {
                    let (va, vb) = match (local_ref!(a), local_ref!(b)) {
                        (Value::Double(x), Value::Double(y)) => (*x, *y),
                        _ => err_synced!("internal VM error: expected double in MUL_LOCALS_DOUBLE"),
                    };
                    self.stack.push(Value::Double(va * vb));
                }
                OpCode::AddMulLocalsDouble(a, b) => {
                    let (va, vb) = match (local_ref!(a), local_ref!(b)) {
                        (Value::Double(x), Value::Double(y)) => (*x, *y),
                        _ => err_synced!(
                            "internal VM error: expected double in ADD_MUL_LOCALS_DOUBLE"
                        ),
                    };
                    let prod = va * vb;
                    match self.stack.last_mut() {
                        Some(Value::Double(top)) => *top += prod,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::SubMulLocalsDouble(a, b) => {
                    let (va, vb) = match (local_ref!(a), local_ref!(b)) {
                        (Value::Double(x), Value::Double(y)) => (*x, *y),
                        _ => err_synced!(
                            "internal VM error: expected double in SUB_MUL_LOCALS_DOUBLE"
                        ),
                    };
                    let prod = va * vb;
                    match self.stack.last_mut() {
                        Some(Value::Double(top)) => *top -= prod,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::MulConstLocalDouble(cidx, slot) => {
                    let c = match unsafe { &*consts_ptr.add(cidx as usize) } {
                        Constant::Num(NumVal::Double(v)) => *v,
                        _ => err_synced!(
                            "internal VM error: expected double const in MUL_CONST_LOCAL_DOUBLE"
                        ),
                    };
                    let v = match local_ref!(slot) {
                        Value::Double(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected double in MUL_CONST_LOCAL_DOUBLE"
                        ),
                    };
                    self.stack.push(Value::Double(c * v));
                }
                OpCode::StoreAddLocalDouble(dst, rhs) => {
                    let a = pop_f64_fast!();
                    let b = match local_ref!(rhs) {
                        Value::Double(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected double in STORE_ADD_LOCAL_DOUBLE"
                        ),
                    };
                    write_slot_fast!(local_mut!(dst), Value::Double(a + b));
                }
                OpCode::AddLocalDouble(slot) => {
                    let b = match local_ref!(slot) {
                        Value::Double(x) => *x,
                        _ => err_synced!("internal VM error: expected double in ADD_LOCAL_DOUBLE"),
                    };
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a += b,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::SubLocalDouble(slot) => {
                    let b = match local_ref!(slot) {
                        Value::Double(x) => *x,
                        _ => err_synced!("internal VM error: expected double in SUB_LOCAL_DOUBLE"),
                    };
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a -= b,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::MulLocalDouble(slot) => {
                    let b = match local_ref!(slot) {
                        Value::Double(x) => *x,
                        _ => err_synced!("internal VM error: expected double in MUL_LOCAL_DOUBLE"),
                    };
                    match self.stack.last_mut() {
                        Some(Value::Double(a)) => *a *= b,
                        Some(_) => err_synced!("internal VM error: expected double"),
                        None => err_synced!("internal VM error: stack underflow"),
                    }
                }
                OpCode::LtIntJumpIfFalse(target) => {
                    let b = pop_i32_fast!();
                    let a = pop_i32_fast!();
                    if !(a < b) {
                        take_jump!(target);
                    }
                }
                OpCode::LeIntJumpIfFalse(target) => {
                    let b = pop_i32_fast!();
                    let a = pop_i32_fast!();
                    if !(a <= b) {
                        take_jump!(target);
                    }
                }
                OpCode::LtLocalsIntJumpIfFalse(a, b, target) => {
                    let (va, vb) = match (local_ref!(a), local_ref!(b)) {
                        (Value::Int(x), Value::Int(y)) => (*x, *y),
                        _ => err_synced!(
                            "internal VM error: expected int in LT_LOCALS_INT_JUMP_IF_FALSE"
                        ),
                    };
                    if !(va < vb) {
                        take_jump!(target);
                    }
                }
                OpCode::LeLocalsIntJumpIfFalse(a, b, target) => {
                    let (va, vb) = match (local_ref!(a), local_ref!(b)) {
                        (Value::Int(x), Value::Int(y)) => (*x, *y),
                        _ => err_synced!(
                            "internal VM error: expected int in LE_LOCALS_INT_JUMP_IF_FALSE"
                        ),
                    };
                    if !(va <= vb) {
                        take_jump!(target);
                    }
                }
                OpCode::LeLocalIntConstJumpIfFalse(a, c, target) => {
                    let va = match local_ref!(a) {
                        Value::Int(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected int in LE_LOCAL_INT_CONST_JUMP_IF_FALSE"
                        ),
                    };
                    if !(va <= c as i32) {
                        take_jump!(target);
                    }
                }
                OpCode::LtLocalIntConstIdxJumpIfFalse(a, cidx, target) => {
                    let va = match local_ref!(a) {
                        Value::Int(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected int in LT_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE"
                        ),
                    };
                    let k = match unsafe { &*consts_ptr.add(cidx as usize) } {
                        Constant::Num(NumVal::Int(v)) => *v,
                        _ => err_synced!(
                            "internal VM error: expected int const in LT_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE"
                        ),
                    };
                    if !(va < k) {
                        take_jump!(target);
                    }
                }
                OpCode::LeLocalIntConstIdxJumpIfFalse(a, cidx, target) => {
                    let va = match local_ref!(a) {
                        Value::Int(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected int in LE_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE"
                        ),
                    };
                    let k = match unsafe { &*consts_ptr.add(cidx as usize) } {
                        Constant::Num(NumVal::Int(v)) => *v,
                        _ => err_synced!(
                            "internal VM error: expected int const in LE_LOCAL_INT_CONST_IDX_JUMP_IF_FALSE"
                        ),
                    };
                    if !(va <= k) {
                        take_jump!(target);
                    }
                }
                OpCode::BitAnd(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_bitand(a, b)));
                }
                OpCode::BitOr(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_bitor(a, b)));
                }
                OpCode::BitXor(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_bitxor(a, b)));
                }
                OpCode::BitNot(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_bitnot(a)));
                }
                OpCode::Shl(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let cnt = self.pop_i32()?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_shl(a, cnt)));
                }
                OpCode::Shr(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let cnt = self.pop_i32()?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::from_num_val(num_shr(a, cnt)));
                }
                OpCode::LtNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::Bool(num_cmp_lt(a, b)));
                }
                OpCode::LeNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::Bool(num_cmp_le(a, b)));
                }
                OpCode::GtNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::Bool(num_cmp_gt(a, b)));
                }
                OpCode::GeNum(k) => {
                    let nk = NumKind::from_u8(k)
                        .ok_or_else(|| self.runtime_error("invalid numeric kind"))?;
                    let b = self.pop_num(nk)?;
                    let a = self.pop_num(nk)?;
                    self.stack.push(Value::Bool(num_cmp_ge(a, b)));
                }
                OpCode::Concat => {
                    let b = match self.pop()? {
                        Value::String(s) => s,
                        other => {
                            self.release_value(other)?;
                            return Err(self.runtime_error("expected string in CONCAT"));
                        }
                    };
                    let a = match self.pop()? {
                        Value::String(s) => s,
                        other => {
                            self.release_value(other)?;
                            return Err(self.runtime_error("expected string in CONCAT"));
                        }
                    };
                    let mut combined = String::with_capacity(a.len() + b.len());
                    combined.push_str(&a);
                    combined.push_str(&b);
                    self.stack.push(Value::String(Rc::new(combined)));
                }
                OpCode::StringLen => {
                    let val = self.pop()?;
                    match val {
                        Value::String(s) => {
                            self.stack.push(Value::Int(s.chars().count() as i32));
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on string Length");
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected string for Length");
                        }
                    }
                }
                OpCode::Eq => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    let eq = value_eq(&a, &b, &self.heap);
                    release_val_synced!(b);
                    release_val_synced!(a);
                    self.stack.push(Value::Bool(eq));
                }
                OpCode::Ne => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    let eq = value_eq(&a, &b, &self.heap);
                    release_val_synced!(b);
                    release_val_synced!(a);
                    self.stack.push(Value::Bool(!eq));
                }
                OpCode::Not => {
                    let a = self.pop_bool()?;
                    self.stack.push(Value::Bool(!a));
                }
                OpCode::Jump(target) => {
                    take_jump!(target);
                }
                OpCode::JumpIfFalse(target) => {
                    if !pop_bool_fast!() {
                        take_jump!(target);
                    }
                }
                OpCode::JumpIfTrue(target) => {
                    if pop_bool_fast!() {
                        take_jump!(target);
                    }
                }
                OpCode::JumpIfFalseKeep(target) => {
                    let cond = match self.stack.last() {
                        Some(Value::Bool(b)) => *b,
                        _ => err_synced!("expected bool"),
                    };
                    if !cond {
                        take_jump!(target);
                    }
                }
                OpCode::JumpIfTrueKeep(target) => {
                    let cond = match self.stack.last() {
                        Some(Value::Bool(b)) => *b,
                        _ => err_synced!("expected bool"),
                    };
                    if cond {
                        take_jump!(target);
                    }
                }
                OpCode::JumpIfNullKeep(target) => {
                    if matches!(self.stack.last(), Some(Value::Null)) {
                        take_jump!(target);
                    }
                }
                OpCode::JumpIfNotNullKeep(target) => {
                    if !matches!(self.stack.last(), Some(Value::Null)) {
                        take_jump!(target);
                    }
                }
                OpCode::PushHandler(catch_pc) => {
                    self.handlers.push(HandlerEntry {
                        frame_idx,
                        catch_pc: catch_pc as usize,
                        stack_len: self.stack.len(),
                    });
                }
                OpCode::PopHandler => {
                    self.handlers.pop();
                }
                OpCode::Throw => {
                    let exc = self.pop()?;
                    sync_ip!();
                    self.throw_value(exc, stop_depth)?;
                    reload_frame!();
                }
                OpCode::Call(fid, arity) => {
                    let is_method_call =
                        unsafe { self.functions.get_unchecked(fid as usize) }.has_receiver;
                    if is_method_call && arity > 0 {
                        let recv_idx = self.stack.len() - arity as usize;
                        if matches!(unsafe { self.stack.get_unchecked(recv_idx) }, Value::Null) {
                            throw_exc_and_reload!("null reference exception on method call");
                        }
                    }
                    #[cfg(feature = "jit")]
                    if !PROFILE
                        && self.jit_active()
                        && self.ready_queue.is_empty()
                        && self.pending_workers.is_empty()
                        && self.timer_tasks.is_empty()
                    {
                        let fidx = fid as usize;
                        let mut state = unsafe { *self.jit_compiled_state.get_unchecked(fidx) };
                        if state == 0 {
                            let c = unsafe { self.jit_call_counts.get_unchecked_mut(fidx) };
                            *c += 1;
                            if *c >= cranelift_jit::JIT_CALL_THRESHOLD {
                                sync_ip!();
                                if self.try_compile_jit_from_stack(fid, arity) {
                                    state = 1;
                                }
                            }
                        }
                        if state == 1 {
                            sync_ip!();
                            match self.invoke_jit_func(fid, arity)? {
                                JitInvokeOutcome::Completed => continue,
                                JitInvokeOutcome::Thrown(msg) => {
                                    throw_exc_and_reload!(msg);
                                }
                                JitInvokeOutcome::FallbackToVm => {}
                            }
                        }
                    }
                    enter_func_fast!(fid, arity);
                }
                OpCode::CallVirtual(slot, arity) => {
                    let recv_idx = self.stack.len() - arity as usize;
                    let cid = match &self.stack[recv_idx] {
                        Value::Null => {
                            throw_exc_and_reload!(
                                "null reference exception on virtual method call"
                            );
                        }
                        Value::Instance(id) => self.heap.instance_class_id(*id),
                        _ => err_synced!("expected instance in CALL_VIRTUAL"),
                    };
                    let type_key = 0x0001_0000 | (cid as u32);
                    let fid = if let Some(cached) =
                        self.ic_slot_mut(chunk_ref, op_pc).lookup(type_key)
                    {
                        self.ic_stats.hits += 1;
                        cached
                    } else {
                        let resolved = self.classes[cid as usize].vtable[slot as usize];
                        if resolved == u16::MAX {
                            err_synced!("called unimplemented abstract method");
                        }
                        let ic = self.ic_slot_mut(chunk_ref, op_pc);
                        if ic.megamorphic {
                            self.ic_stats.megamorphic_fallbacks += 1;
                        } else {
                            ic.insert(type_key, resolved);
                            self.ic_stats.misses += 1;
                        }
                        resolved
                    };
                    enter_func_fast!(fid, arity);
                }
                OpCode::CallInterface(iface_id, method_idx, arity) => {
                    let recv_idx = self.stack.len() - arity as usize;
                    let (type_key, kind_tag, raw_id) = match &self.stack[recv_idx] {
                        Value::Null => {
                            throw_exc_and_reload!(
                                "null reference exception on interface method call"
                            );
                        }
                        Value::Instance(id) => {
                            let cid = self.heap.instance_class_id(*id);
                            (0x0001_0000 | (cid as u32), 1u8, cid)
                        }
                        Value::Struct(sv) => (0x0002_0000 | (sv.class_id as u32), 2u8, sv.class_id),
                        Value::Enum(id) => {
                            let eid = self.heap.get_enum(*id).enum_id;
                            (0x0003_0000 | (eid as u32), 3u8, eid)
                        }
                        Value::FfiCallback(id) if iface_id == 0 && method_idx == 0 => {
                            let id = *id;
                            let recv = self.pop()?;
                            sync_ip!();
                            self.dispose_ffi_callback_obj(id);
                            self.release_value(recv)?;
                            self.stack.push(Value::Null);
                            continue;
                        }
                        Value::Resource(id) if iface_id == 0 && method_idx == 0 => {
                            let id = *id;
                            let recv = self.pop()?;
                            sync_ip!();
                            self.heap.get_resource_mut(id).dispose();
                            self.release_value(recv)?;
                            self.stack.push(Value::Null);
                            continue;
                        }
                        _ => err_synced!("expected interface receiver in CALL_INTERFACE"),
                    };
                    let fid = if let Some(cached) =
                        self.ic_slot_mut(chunk_ref, op_pc).lookup(type_key)
                    {
                        self.ic_stats.hits += 1;
                        cached
                    } else {
                        let resolved = match kind_tag {
                            1 | 2 => lookup_iface_func(
                                &self.classes[raw_id as usize].iface_tables,
                                iface_id,
                                method_idx,
                            ),
                            3 => lookup_iface_func(
                                &self.enums[raw_id as usize].iface_tables,
                                iface_id,
                                method_idx,
                            ),
                            _ => None,
                        };
                        let Some(resolved) = resolved else {
                            err_synced!("interface method not implemented");
                        };
                        let ic = self.ic_slot_mut(chunk_ref, op_pc);
                        if ic.megamorphic {
                            self.ic_stats.megamorphic_fallbacks += 1;
                        } else {
                            ic.insert(type_key, resolved);
                            self.ic_stats.misses += 1;
                        }
                        resolved
                    };
                    enter_func_fast!(fid, arity);
                }
                OpCode::CallStd(idx, _argc) => {
                    let Some(&handler) = self.std_handlers.get(idx as usize) else {
                        err_synced!("unknown stdlib handler index");
                    };
                    sync_ip!();
                    handler(self, stop_depth)?;
                    reload_frame!();
                }
                OpCode::Return => {
                    let ret = self.pop()?;
                    return_val_fast!(ret);
                }
                OpCode::ReturnLocal(slot) => {
                    let ret = local_ref!(slot).clone();
                    if ret.needs_arc() {
                        self.retain_value(&ret);
                    }
                    return_val_fast!(ret);
                }
                OpCode::ReturnVoid => {
                    return_val_fast!(Value::Null);
                }
                OpCode::NewInstance(cid) => {
                    let fields = build_default_fields(&self.classes, cid);
                    let id = self
                        .heap
                        .alloc(HeapObject::Instance(Instance { class_id: cid, fields }));
                    self.stack.push(Value::Instance(id));
                }
                OpCode::NewStruct(cid) => {
                    let val = self.default_struct_value(cid);
                    self.stack.push(val);
                }
                OpCode::GetField(idx) => {
                    let obj = self.pop()?;
                    match obj {
                        Value::Instance(id) => {
                            let val = self.heap.instance_get_field(id, idx as usize);
                            self.retain_value(&val);
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(val);
                        }
                        Value::Struct(sv) => {
                            let val = sv.fields[idx as usize].clone();
                            self.retain_value(&val);
                            for f in sv.fields {
                                release_val_synced!(f);
                            }
                            self.stack.push(val);
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on field read");
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected instance or struct in GET_FIELD");
                        }
                    }
                }
                OpCode::SetField(idx) => {
                    let value = self.pop()?;
                    let obj = self.pop()?;
                    match obj {
                        Value::Instance(id) => {
                            self.retain_value(&value);
                            let old =
                                self.heap
                                    .instance_replace_field(id, idx as usize, value.clone());
                            release_val_synced!(old);
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(value);
                        }
                        Value::Null => {
                            release_val_synced!(value);
                            throw_exc_and_reload!("null reference exception on field write");
                        }
                        other => {
                            release_val_synced!(value);
                            release_val_synced!(other);
                            err_synced!("expected instance in SET_FIELD");
                        }
                    }
                }
                OpCode::GetLocalField(obj_slot, idx) => {
                    let obj = local_ref!(obj_slot);
                    match obj {
                        Value::Instance(id) => {
                            let val = self.heap.instance_get_field(*id, idx as usize);
                            if val.needs_arc() {
                                self.retain_value(&val);
                            }
                            self.stack.push(val);
                        }
                        Value::Struct(sv) => {
                            let val = sv.fields[idx as usize].clone();
                            if val.needs_arc() {
                                self.retain_value(&val);
                            }
                            self.stack.push(val);
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on field read");
                        }
                        _ => err_synced!("expected instance or struct in GET_LOCAL_FIELD"),
                    }
                }
                OpCode::SubLocalFieldsDouble(a_slot, b_slot, f_idx) => {
                    let va = match local_ref!(a_slot) {
                        Value::Instance(id) => {
                            match &self.heap.get_instance(*id).fields[f_idx as usize] {
                                Value::Double(d) => *d,
                                _ => err_synced!(
                                    "internal VM error: expected double field in SUB_LOCAL_FIELDS_DOUBLE"
                                ),
                            }
                        }
                        Value::Struct(sv) => match &sv.fields[f_idx as usize] {
                            Value::Double(d) => *d,
                            _ => err_synced!(
                                "internal VM error: expected double field in SUB_LOCAL_FIELDS_DOUBLE"
                            ),
                        },
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on field read");
                        }
                        _ => err_synced!("expected instance or struct in SUB_LOCAL_FIELDS_DOUBLE"),
                    };
                    let vb = match local_ref!(b_slot) {
                        Value::Instance(id) => {
                            match &self.heap.get_instance(*id).fields[f_idx as usize] {
                                Value::Double(d) => *d,
                                _ => err_synced!(
                                    "internal VM error: expected double field in SUB_LOCAL_FIELDS_DOUBLE"
                                ),
                            }
                        }
                        Value::Struct(sv) => match &sv.fields[f_idx as usize] {
                            Value::Double(d) => *d,
                            _ => err_synced!(
                                "internal VM error: expected double field in SUB_LOCAL_FIELDS_DOUBLE"
                            ),
                        },
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on field read");
                        }
                        _ => err_synced!("expected instance or struct in SUB_LOCAL_FIELDS_DOUBLE"),
                    };
                    self.stack.push(Value::Double(va - vb));
                }
                OpCode::MulLocalAndFieldDouble(l_slot, obj_slot, f_idx) => {
                    let lval = match local_ref!(l_slot) {
                        Value::Double(d) => *d,
                        _ => err_synced!(
                            "internal VM error: expected double in MUL_LOCAL_AND_FIELD_DOUBLE"
                        ),
                    };
                    let fval = match local_ref!(obj_slot) {
                        Value::Instance(id) => {
                            match &self.heap.get_instance(*id).fields[f_idx as usize] {
                                Value::Double(d) => *d,
                                _ => err_synced!(
                                    "internal VM error: expected double field in MUL_LOCAL_AND_FIELD_DOUBLE"
                                ),
                            }
                        }
                        Value::Struct(sv) => match &sv.fields[f_idx as usize] {
                            Value::Double(d) => *d,
                            _ => err_synced!(
                                "internal VM error: expected double field in MUL_LOCAL_AND_FIELD_DOUBLE"
                            ),
                        },
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on field read");
                        }
                        _ => err_synced!("expected instance or struct in MUL_LOCAL_AND_FIELD_DOUBLE"),
                    };
                    self.stack.push(Value::Double(lval * fval));
                }
                OpCode::StoreField(idx) => {
                    let value = self.pop()?;
                    let obj = self.pop()?;
                    match obj {
                        Value::Instance(id) => {
                            let old = self.heap.instance_replace_field(id, idx as usize, value);
                            release_val_synced!(old);
                            sync_ip!();
                            self.release_obj(id)?;
                        }
                        Value::Null => {
                            release_val_synced!(value);
                            throw_exc_and_reload!("null reference exception on field write");
                        }
                        other => {
                            release_val_synced!(value);
                            release_val_synced!(other);
                            err_synced!("expected instance in STORE_FIELD");
                        }
                    }
                }
                OpCode::AddAssignLocalFieldDouble(obj_slot, idx) => {
                    let delta = pop_f64_fast!();
                    match local_ref!(obj_slot) {
                        Value::Instance(id) => {
                            let f = self.heap.instance_field_mut(*id, idx as usize);
                            match f {
                                Value::Double(d) => *d += delta,
                                _ => err_synced!(
                                    "internal VM error: expected double field in ADD_ASSIGN_LOCAL_FIELD_DOUBLE"
                                ),
                            }
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on field write");
                        }
                        _ => err_synced!("expected instance in ADD_ASSIGN_LOCAL_FIELD_DOUBLE"),
                    }
                }
                OpCode::SubAssignLocalFieldDouble(obj_slot, idx) => {
                    let delta = pop_f64_fast!();
                    match local_ref!(obj_slot) {
                        Value::Instance(id) => {
                            let f = self.heap.instance_field_mut(*id, idx as usize);
                            match f {
                                Value::Double(d) => *d -= delta,
                                _ => err_synced!(
                                    "internal VM error: expected double field in SUB_ASSIGN_LOCAL_FIELD_DOUBLE"
                                ),
                            }
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on field write");
                        }
                        _ => err_synced!("expected instance in SUB_ASSIGN_LOCAL_FIELD_DOUBLE"),
                    }
                }
                OpCode::SetStructFieldCopy(idx) => {
                    let value = self.pop()?;
                    let sv_val = self.pop()?;
                    match sv_val {
                        Value::Struct(mut sv) => {
                            let old = std::mem::replace(&mut sv.fields[idx as usize], value);
                            release_val_synced!(old);
                            self.stack.push(Value::Struct(sv));
                        }
                        other => {
                            release_val_synced!(value);
                            release_val_synced!(other);
                            err_synced!("expected struct in SET_STRUCT_FIELD_COPY");
                        }
                    }
                }
                OpCode::IsClass(target_cid) => {
                    let val = self.pop()?;
                    let matched = match &val {
                        Value::Instance(id) => {
                            let cid = self.heap.instance_class_id(*id);
                            self.classes[cid as usize].ancestors.contains(&target_cid)
                        }
                        Value::Struct(sv) => self.classes[sv.class_id as usize]
                            .ancestors
                            .contains(&target_cid),
                        _ => false,
                    };
                    release_val_synced!(val);
                    self.stack.push(Value::Bool(matched));
                }
                OpCode::IsEnum(target_eid) => {
                    let val = self.pop()?;
                    let matched = match val {
                        Value::Enum(id) => self.heap.get_enum(id).enum_id == target_eid,
                        Value::IntEnum { enum_id, .. } => enum_id == target_eid,
                        _ => false,
                    };
                    release_val_synced!(val);
                    self.stack.push(Value::Bool(matched));
                }
                OpCode::IsInterface(target_iid) => {
                    let val = self.pop()?;
                    let matched = match &val {
                        Value::Instance(id) => {
                            let cid = self.heap.instance_class_id(*id);
                            self.classes[cid as usize]
                                .iface_tables
                                .iter()
                                .any(|(iid, _)| *iid == target_iid)
                        }
                        Value::Struct(sv) => self.classes[sv.class_id as usize]
                            .iface_tables
                            .iter()
                            .any(|(iid, _)| *iid == target_iid),
                        Value::Enum(id) => {
                            let eid = self.heap.get_enum(*id).enum_id;
                            self.enums[eid as usize]
                                .iface_tables
                                .iter()
                                .any(|(iid, _)| *iid == target_iid)
                        }
                        Value::FfiCallback(_) | Value::Resource(_) => target_iid == 0,
                        _ => false,
                    };
                    release_val_synced!(val);
                    self.stack.push(Value::Bool(matched));
                }
                OpCode::IsPrimitive(tag) => {
                    let val = self.pop()?;
                    let matched = match (tag, &val) {
                        (0..=11, _) => NumKind::from_u8(tag)
                            .and_then(|nk| val.to_num_val().map(|nv| nv.num_kind() == nk))
                            .unwrap_or(false),
                        (12, Value::Bool(_)) => true,
                        (13, Value::String(_)) => true,
                        (14, Value::Json(_)) => true,
                        _ => false,
                    };
                    release_val_synced!(val);
                    self.stack.push(Value::Bool(matched));
                }
                OpCode::MakeEnum(eid, vidx, argc) => {
                    let start = self.stack.len() - argc as usize;
                    let fields: Vec<Value> = self.stack.drain(start..).collect();
                    let id = self.heap.alloc(HeapObject::Enum(EnumVal {
                        enum_id: eid,
                        variant_idx: vidx,
                        fields,
                    }));
                    self.stack.push(Value::Enum(id));
                }
                OpCode::CheckEnumTag(vidx) => {
                    let val = self.pop()?;
                    let matched = match val {
                        Value::Enum(id) => self.heap.get_enum(id).variant_idx == vidx,
                        Value::Null => false,
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected enum in CHECK_ENUM_TAG");
                        }
                    };
                    release_val_synced!(val);
                    self.stack.push(Value::Bool(matched));
                }
                OpCode::GetEnumField(idx) => {
                    let val = self.pop()?;
                    match val {
                        Value::Enum(id) => {
                            let fval = self.heap.get_enum(id).fields[idx as usize].clone();
                            self.retain_value(&fval);
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(fval);
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected enum in GET_ENUM_FIELD");
                        }
                    }
                }
                OpCode::MakeIntEnum(eid) => {
                    let val = self.pop()?;
                    let Some(nv) = val.to_num_val() else {
                        self.release_value(val)?;
                        return Err(self.runtime_error("expected numeric value in MAKE_INT_ENUM"));
                    };
                    self.stack.push(Value::int_enum(eid, nv));
                }
                OpCode::UnboxIntEnum => {
                    let val = self.pop()?;
                    match val {
                        Value::IntEnum { kind, bits, .. } => {
                            self.stack.push(Value::from_num_val(NumVal::from_bits_u64(kind, bits)));
                        }
                        other => {
                            self.release_value(other)?;
                            return Err(
                                self.runtime_error("expected integer enum in UNBOX_INT_ENUM"),
                            );
                        }
                    }
                }
                OpCode::NewIntEnumArray(eid) => {
                    let size = self.pop_i32()?;
                    if size < 0 {
                        throw_exc_and_reload!(format!("negative array size: {}", size));
                    }
                    let nk = self.enums[eid as usize]
                        .underlying
                        .unwrap_or(NumKind::Int);
                    let def = Value::int_enum(eid, NumVal::from_i128(nk, 0));
                    let elems = vec![def; size as usize];
                    let id = self.heap.alloc(HeapObject::Array(elems));
                    self.stack.push(Value::Array(id));
                }
                OpCode::NewArray(tag) => {
                    let size = pop_i32_fast!();
                    if size < 0 {
                        throw_exc_and_reload!(format!("negative array size: {}", size));
                    }
                    let Some(dtag) = DefaultTag::from_u8(tag) else {
                        err_synced!("invalid array element tag");
                    };
                    let elems = if matches!(dtag, DefaultTag::Struct(_)) {
                        let mut elems = Vec::with_capacity(size as usize);
                        for _ in 0..size {
                            elems.push(self.default_tag_value(dtag));
                        }
                        elems
                    } else {
                        vec![dtag.default_primitive_or_null(); size as usize]
                    };
                    let id = self.heap.alloc(HeapObject::Array(elems));
                    self.stack.push(Value::Array(id));
                }
                OpCode::NewStructArray(cid) => {
                    let size = pop_i32_fast!();
                    if size < 0 {
                        throw_exc_and_reload!(format!("negative array size: {}", size));
                    }
                    let mut elems = Vec::with_capacity(size as usize);
                    for _ in 0..size {
                        elems.push(self.default_struct_value(cid));
                    }
                    let id = self.heap.alloc(HeapObject::Array(elems));
                    self.stack.push(Value::Array(id));
                }
                OpCode::MakeArray(count) => {
                    let start = self.stack.len() - count as usize;
                    let elems: Vec<Value> = self.stack.drain(start..).collect();
                    let id = self.heap.alloc(HeapObject::Array(elems));
                    self.stack.push(Value::Array(id));
                }
                OpCode::GetIndex => {
                    let idx = pop_i32_fast!();
                    let arr = self.pop()?;
                    match arr {
                        Value::Array(id) => {
                            let len = self.heap.array_len(id);
                            if idx < 0 || idx as usize >= len {
                                sync_ip!();
                                self.release_obj(id)?;
                                throw_exc_and_reload!(format!(
                                    "array index {} out of bounds (length {})",
                                    idx, len
                                ));
                            }
                            let val = self.heap.array_get(id, idx as usize);
                            if val.needs_arc() {
                                self.retain_value(&val);
                            }
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(val);
                        }
                        Value::SpanView(sv) => {
                            if idx < 0 || (idx as u32) >= sv.len {
                                if let Some(oid) = sv.obj {
                                    sync_ip!();
                                    self.release_obj(oid)?;
                                }
                                throw_exc_and_reload!(format!(
                                    "span index {} out of bounds (length {})",
                                    idx, sv.len
                                ));
                            }
                            let oid = sv.obj.expect("non-empty span has array");
                            let val = self.heap.array_get(oid, sv.start as usize + idx as usize);
                            if val.needs_arc() {
                                self.retain_value(&val);
                            }
                            sync_ip!();
                            self.release_obj(oid)?;
                            self.stack.push(val);
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on array index");
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected array in GET_INDEX");
                        }
                    }
                }
                OpCode::GetLocalIndex(arr_slot, idx_slot) => {
                    let idx = match local_ref!(idx_slot) {
                        Value::Int(x) => *x,
                        _ => err_synced!("internal VM error: expected int in GET_LOCAL_INDEX"),
                    };
                    match local_ref!(arr_slot) {
                        Value::Array(id) => {
                            let id = *id;
                            let elems = self.heap.get_array(id);
                            if idx < 0 || idx as usize >= elems.len() {
                                throw_exc_and_reload!(format!(
                                    "array index {} out of bounds (length {})",
                                    idx,
                                    elems.len()
                                ));
                            }
                            let val = unsafe { elems.get_unchecked(idx as usize) }.clone();
                            if val.needs_arc() {
                                self.retain_value(&val);
                            }
                            self.stack.push(val);
                        }
                        Value::SpanView(sv) => {
                            if idx < 0 || (idx as u32) >= sv.len {
                                throw_exc_and_reload!(format!(
                                    "span index {} out of bounds (length {})",
                                    idx, sv.len
                                ));
                            }
                            let oid = sv.obj.expect("non-empty span has array");
                            let elems = self.heap.get_array(oid);
                            let val = unsafe {
                                elems.get_unchecked(sv.start as usize + idx as usize)
                            }
                            .clone();
                            if val.needs_arc() {
                                self.retain_value(&val);
                            }
                            self.stack.push(val);
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on array index");
                        }
                        _ => err_synced!("expected array in GET_LOCAL_INDEX"),
                    }
                }
                OpCode::GetLocalIndexJumpIfFalse(arr_slot, idx_slot, target) => {
                    let idx = match local_ref!(idx_slot) {
                        Value::Int(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected int in GET_LOCAL_INDEX_JUMP_IF_FALSE"
                        ),
                    };
                    let flag = match local_ref!(arr_slot) {
                        Value::Array(id) => {
                            let elems = self.heap.get_array(*id);
                            let len = elems.len();
                            if idx < 0 || idx as usize >= len {
                                throw_exc_and_reload!(format!(
                                    "array index {} out of bounds (length {})",
                                    idx, len
                                ));
                            }
                            match unsafe { elems.get_unchecked(idx as usize) } {
                                Value::Bool(b) => *b,
                                _ => err_synced!(
                                    "internal VM error: expected bool in GET_LOCAL_INDEX_JUMP_IF_FALSE"
                                ),
                            }
                        }
                        Value::SpanView(sv) => {
                            if idx < 0 || (idx as u32) >= sv.len {
                                throw_exc_and_reload!(format!(
                                    "span index {} out of bounds (length {})",
                                    idx, sv.len
                                ));
                            }
                            let oid = sv.obj.expect("non-empty span has array");
                            let elems = self.heap.get_array(oid);
                            match unsafe { elems.get_unchecked(sv.start as usize + idx as usize) } {
                                Value::Bool(b) => *b,
                                _ => err_synced!(
                                    "internal VM error: expected bool in GET_LOCAL_INDEX_JUMP_IF_FALSE"
                                ),
                            }
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on array index");
                        }
                        _ => err_synced!("expected array in GET_LOCAL_INDEX_JUMP_IF_FALSE"),
                    };
                    if !flag {
                        take_jump!(target);
                    }
                }
                OpCode::GetLocalIndexPop(arr_slot) => {
                    let idx = pop_i32_fast!();
                    let val = match local_ref!(arr_slot) {
                        Value::Array(id) => {
                            let elems = self.heap.get_array(*id);
                            let len = elems.len();
                            if idx < 0 || idx as usize >= len {
                                throw_exc_and_reload!(format!(
                                    "array index {} out of bounds (length {})",
                                    idx, len
                                ));
                            }
                            unsafe { elems.get_unchecked(idx as usize) }.clone()
                        }
                        Value::SpanView(sv) => {
                            if idx < 0 || (idx as u32) >= sv.len {
                                throw_exc_and_reload!(format!(
                                    "span index {} out of bounds (length {})",
                                    idx, sv.len
                                ));
                            }
                            let oid = sv.obj.expect("non-empty span has array");
                            let elems = self.heap.get_array(oid);
                            unsafe { elems.get_unchecked(sv.start as usize + idx as usize) }.clone()
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on array index");
                        }
                        _ => err_synced!("expected array in GET_LOCAL_INDEX_POP"),
                    };
                    if val.needs_arc() {
                        self.retain_value(&val);
                    }
                    self.stack.push(val);
                }
                OpCode::SetIndex => {
                    let value = self.pop()?;
                    let idx = pop_i32_fast!();
                    let arr = self.pop()?;
                    match arr {
                        Value::Array(id) => {
                            let len = self.heap.array_len(id);
                            if idx < 0 || idx as usize >= len {
                                release_val_synced!(value);
                                sync_ip!();
                                self.release_obj(id)?;
                                throw_exc_and_reload!(format!(
                                    "array index {} out of bounds (length {})",
                                    idx, len
                                ));
                            }
                            self.retain_value(&value);
                            let old = self.heap.array_replace(id, idx as usize, value.clone());
                            release_val_synced!(old);
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(value);
                        }
                        Value::SpanView(sv) => {
                            if idx < 0 || (idx as u32) >= sv.len {
                                release_val_synced!(value);
                                if let Some(oid) = sv.obj {
                                    sync_ip!();
                                    self.release_obj(oid)?;
                                }
                                throw_exc_and_reload!(format!(
                                    "span index {} out of bounds (length {})",
                                    idx, sv.len
                                ));
                            }
                            let oid = sv.obj.expect("non-empty span has array");
                            self.retain_value(&value);
                            let old = self.heap.array_replace(
                                oid,
                                sv.start as usize + idx as usize,
                                value.clone(),
                            );
                            release_val_synced!(old);
                            sync_ip!();
                            self.release_obj(oid)?;
                            self.stack.push(value);
                        }
                        Value::Null => {
                            release_val_synced!(value);
                            throw_exc_and_reload!("null reference exception on array write");
                        }
                        other => {
                            release_val_synced!(value);
                            release_val_synced!(other);
                            err_synced!("expected array in SET_INDEX");
                        }
                    }
                }
                OpCode::StoreIndex => {
                    let value = self.pop()?;
                    let idx = pop_i32_fast!();
                    let arr = self.pop()?;
                    match arr {
                        Value::Array(id) => {
                            let len = self.heap.array_len(id);
                            if idx < 0 || idx as usize >= len {
                                release_val_synced!(value);
                                sync_ip!();
                                self.release_obj(id)?;
                                throw_exc_and_reload!(format!(
                                    "array index {} out of bounds (length {})",
                                    idx, len
                                ));
                            }
                            let old = self.heap.array_replace(id, idx as usize, value);
                            release_val_synced!(old);
                            sync_ip!();
                            self.release_obj(id)?;
                        }
                        Value::SpanView(sv) => {
                            if idx < 0 || (idx as u32) >= sv.len {
                                release_val_synced!(value);
                                if let Some(oid) = sv.obj {
                                    sync_ip!();
                                    self.release_obj(oid)?;
                                }
                                throw_exc_and_reload!(format!(
                                    "span index {} out of bounds (length {})",
                                    idx, sv.len
                                ));
                            }
                            let oid = sv.obj.expect("non-empty span has array");
                            let start = sv.start as usize;
                            let old = self.heap.array_replace(oid, start + idx as usize, value);
                            release_val_synced!(old);
                            sync_ip!();
                            self.release_obj(oid)?;
                        }
                        Value::Null => {
                            release_val_synced!(value);
                            throw_exc_and_reload!("null reference exception on array write");
                        }
                        other => {
                            release_val_synced!(value);
                            release_val_synced!(other);
                            err_synced!("expected array in STORE_INDEX");
                        }
                    }
                }
                OpCode::StoreLocalIndexBool(arr_slot, idx_slot, bval) => {
                    let idx = match local_ref!(idx_slot) {
                        Value::Int(x) => *x,
                        _ => err_synced!(
                            "internal VM error: expected int in STORE_LOCAL_INDEX_BOOL"
                        ),
                    };
                    match local_ref!(arr_slot) {
                        Value::Array(id) => {
                            let id = *id;
                            let elems = self.heap.get_array_mut(id);
                            let len = elems.len();
                            if idx < 0 || idx as usize >= len {
                                throw_exc_and_reload!(format!(
                                    "array index {} out of bounds (length {})",
                                    idx, len
                                ));
                            }
                            let slot = unsafe { elems.get_unchecked_mut(idx as usize) };
                            if slot.is_trivial_drop() {
                                unsafe { std::ptr::write(slot, Value::Bool(bval)) };
                            } else {
                                let old = std::mem::replace(slot, Value::Bool(bval));
                                release_val_synced!(old);
                            }
                        }
                        Value::SpanView(sv) => {
                            if idx < 0 || (idx as u32) >= sv.len {
                                throw_exc_and_reload!(format!(
                                    "span index {} out of bounds (length {})",
                                    idx, sv.len
                                ));
                            }
                            let oid = sv.obj.expect("non-empty span has array");
                            let pos = sv.start as usize + idx as usize;
                            let elems = self.heap.get_array_mut(oid);
                            let slot = unsafe { elems.get_unchecked_mut(pos) };
                            if slot.is_trivial_drop() {
                                unsafe { std::ptr::write(slot, Value::Bool(bval)) };
                            } else {
                                let old = std::mem::replace(slot, Value::Bool(bval));
                                release_val_synced!(old);
                            }
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on array write");
                        }
                        _ => err_synced!("expected array in STORE_LOCAL_INDEX_BOOL"),
                    }
                }
                OpCode::ArrayLen => {
                    let arr = self.pop()?;
                    match arr {
                        Value::Array(id) => {
                            let len = self.heap.array_len(id) as i32;
                            sync_ip!();
                            self.release_obj(id)?;
                            self.stack.push(Value::Int(len));
                        }
                        Value::SpanView(sv) => {
                            if let Some(oid) = sv.obj {
                                sync_ip!();
                                self.release_obj(oid)?;
                            }
                            self.stack.push(Value::Int(sv.len as i32));
                        }
                        Value::Null => {
                            throw_exc_and_reload!("null reference exception on array Length");
                        }
                        other => {
                            release_val_synced!(other);
                            err_synced!("expected array in ARRAY_LEN");
                        }
                    }
                }
                OpCode::ToBytes => {
                    let val = self.pop()?;
                    let size = match val_byte_size(&val, &self.classes) {
                        Ok(s) => s,
                        Err(m) => {
                            release_val_synced!(val);
                            err_synced!(m);
                        }
                    };
                    let mut buf = vec![0u8; size];
                    if let Err(m) = write_val_to_bytes(&val, &mut buf, 0, &self.classes) {
                        release_val_synced!(val);
                        err_synced!(m);
                    }
                    release_val_synced!(val);
                    let elems: Vec<Value> = buf.into_iter().map(Value::Byte).collect();
                    let id = self.heap.alloc(HeapObject::Array(elems));
                    self.stack.push(Value::Array(id));
                }
                OpCode::FromBytesPrim(tag) => {
                    let offset = self.pop_i32()?;
                    sync_ip!();
                    let bytes = match self.pop_byte_slice("Memory.FromBytes")? {
                        Ok(b) => b,
                        Err(msg) => {
                            throw_exc_and_reload!(msg);
                        }
                    };
                    let need = if tag == 12 {
                        1usize
                    } else if let Some(nk) = NumKind::from_u8(tag) {
                        nk.byte_size() as usize
                    } else {
                        err_synced!("invalid primitive tag in FromBytesPrim");
                    };
                    if offset < 0
                        || (offset as usize)
                            .checked_add(need)
                            .map_or(true, |end| end > bytes.len())
                    {
                        throw_exc_and_reload!(format!(
                            "Memory.FromBytes out of bounds: offset {}, size {}, length {}",
                            offset,
                            need,
                            bytes.len()
                        ));
                    }
                    let val = match read_prim_from_bytes(tag, &bytes, offset as usize) {
                        Ok(v) => v,
                        Err(m) => err_synced!(m),
                    };
                    self.stack.push(val);
                }
                OpCode::FromBytesStruct(cid) => {
                    let offset = self.pop_i32()?;
                    sync_ip!();
                    let bytes = match self.pop_byte_slice("Memory.FromBytes")? {
                        Ok(b) => b,
                        Err(msg) => {
                            throw_exc_and_reload!(msg);
                        }
                    };
                    let Some(need) = self.classes[cid as usize]
                        .layout
                        .as_ref()
                        .map(|l| l.size as usize)
                    else {
                        err_synced!("missing layout on FromBytes struct");
                    };
                    if offset < 0
                        || (offset as usize)
                            .checked_add(need)
                            .map_or(true, |end| end > bytes.len())
                    {
                        throw_exc_and_reload!(format!(
                            "Memory.FromBytes out of bounds: offset {}, size {}, length {}",
                            offset,
                            need,
                            bytes.len()
                        ));
                    }
                    let val = match read_struct_from_bytes(cid, &bytes, offset as usize, &self.classes)
                    {
                        Ok(v) => v,
                        Err(m) => err_synced!(m),
                    };
                    self.stack.push(val);
                }
                OpCode::CallExtern(extern_id, argc) => {
                    sync_ip!();
                    self.exec_call_extern(extern_id, None, argc, stop_depth)?;
                    reload_frame!();
                }
                OpCode::CallExternVar(vsig_id, argc) => {
                    let ext_id = self.variadic_sigs[vsig_id as usize].extern_id;
                    sync_ip!();
                    self.exec_call_extern(ext_id, Some(vsig_id), argc, stop_depth)?;
                    reload_frame!();
                }
                OpCode::PinCallback(sig_id) => {
                    sync_ip!();
                    self.exec_pin_callback(sig_id, stop_depth)?;
                    reload_frame!();
                }
            }
        }
    }

    #[inline(never)]
    fn exec_call_extern(
        &mut self,
        extern_id: u16,
        variadic_sig_id: Option<u16>,
        argc: u8,
        stop_depth: usize,
    ) -> Result<(), RuntimeError> {
        let base = self
            .stack
            .len()
            .checked_sub(argc as usize)
            .ok_or_else(|| self.runtime_error("internal VM error: stack underflow in CallExtern"))?;
        let vals: Vec<Value> = self.stack.drain(base..).collect();

        let meta = self.externs[extern_id as usize].clone();
        let lib_name = match FfiRuntime::select_library(&meta) {
            Ok(l) => l,
            Err(msg) => {
                for v in vals {
                    let _ = self.release_value(v);
                }
                return self.throw_ffi_exception(msg, stop_depth);
            }
        };

        if let Err(msg) = self.policy.check_ffi_load(&lib_name, &meta.symbol) {
            for v in vals {
                let _ = self.release_value(v);
            }
            return self.throw_permission_denied(Permission::FfiLoad, msg, stop_depth);
        }

        let param_specs: Vec<crate::types::FfiType> = if let Some(vsig_id) = variadic_sig_id {
            let vsig = &self.variadic_sigs[vsig_id as usize];
            let mut all = meta.params.clone();
            all.extend(vsig.vararg_types.iter().cloned());
            all
        } else {
            meta.params.clone()
        };

        let prepared = match crate::ffi::marshal::prepare_args(
            &param_specs,
            &vals,
            &self.classes,
            &self.callback_sigs,
            &self.heap,
        ) {
            Ok(p) => p,
            Err(msg) => {
                for v in vals {
                    let _ = self.release_value(v);
                }
                return self.throw_ffi_exception(msg, stop_depth);
            }
        };

        let resolved = if let Some(vsig_id) = variadic_sig_id {
            let vsig = self.variadic_sigs[vsig_id as usize].clone();
            self.ffi
                .resolve_variadic_entry(vsig_id, &vsig, &meta, &self.classes)
        } else {
            self.ffi
                .resolve_extern_entry(extern_id, &meta, &self.classes)
        };
        let (code_ptr, cif) = match resolved {
            Ok(pair) => pair,
            Err(msg) => {
                drop(prepared);
                for v in vals {
                    let _ = self.release_value(v);
                }
                return self.throw_ffi_exception(msg, stop_depth);
            }
        };

        let call_res =
            crate::ffi::invoke_cif_guarded(self, &cif, code_ptr, &prepared, &meta.return_ty);

        if let Some(exc) = self.pending_callback_exception.take() {
            if let Ok((ret_v, err)) = call_res {
                self.ffi.last_os_error = err;
                let _ = self.release_value(ret_v);
            }
            drop(prepared);
            for v in vals {
                let _ = self.release_value(v);
            }
            return self.throw_value(exc, stop_depth);
        }

        let wb_res =
            crate::ffi::marshal::apply_writebacks(&prepared, &self.classes, &mut self.heap);
        drop(prepared);
        for v in vals {
            self.release_value(v)?;
        }

        match wb_res {
            Ok(displaced) => {
                for old in displaced {
                    self.release_value(old)?;
                }
            }
            Err(msg) => {
                if let Ok((ret_v, err)) = call_res {
                    self.ffi.last_os_error = err;
                    let _ = self.release_value(ret_v);
                }
                return self.throw_ffi_exception(msg, stop_depth);
            }
        }

        match call_res {
            Ok((ret_val, err)) => {
                self.ffi.last_os_error = err;
                self.stack.push(ret_val);
                Ok(())
            }
            Err(msg) => self.throw_ffi_exception(msg, stop_depth),
        }
    }

    #[inline(never)]
    fn exec_pin_callback(&mut self, sig_id: u16, stop_depth: usize) -> Result<(), RuntimeError> {
        let val = self.pop()?;
        if let Err(msg) = self.policy.check_ffi_memory("Ffi.PinCallback") {
            let _ = self.release_value(val);
            return self.throw_permission_denied(Permission::FfiMemory, msg, stop_depth);
        }
        let Value::Closure(cl_id) = val else {
            let _ = self.release_value(val);
            return Err(self.runtime_error("expected delegate closure in PinCallback"));
        };
        let sig = self.callback_sigs[sig_id as usize].clone();
        let (handle_id, code_ptr) = match self.ffi.pin_callback(cl_id, sig_id, &sig, &self.classes)
        {
            Ok(res) => res,
            Err(msg) => {
                self.release_obj(cl_id)?;
                return self.throw_ffi_exception(msg, stop_depth);
            }
        };
        let obj_id = self.heap.alloc(HeapObject::FfiCallback(FfiCallbackObj {
            closure_obj: cl_id,
            handle_id,
            code_ptr,
            disposed: false,
        }));
        self.stack.push(Value::FfiCallback(obj_id));
        Ok(())
    }

}
