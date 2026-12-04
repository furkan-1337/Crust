use super::*;

impl Vm {
    pub(super) fn reset_scheduler_state(&mut self) {
        self.fibers.clear();
        self.fibers.push(FiberEntry::new_running());
        self.current_fiber = 0;
        self.ready_queue.clear();
        self.pending_workers.clear();
        self.timer_tasks.clear();
        self.composite_tasks.clear();
        self.quantum_steps = 0;
    }

    pub(crate) fn active_fiber_count(&self) -> usize {
        self.fibers
            .iter()
            .filter(|f| !matches!(f.status, FiberStatus::Done))
            .count()
    }

    pub(crate) fn rewind_current_ip(&mut self) {
        if let Some(f) = self.frames.last_mut() {
            f.ip = f.ip.saturating_sub(1);
        }
    }

    pub(super) fn swap_to_fiber(&mut self, next_id: usize) {
        let prev_id = self.current_fiber;
        if prev_id != next_id {
            std::mem::swap(&mut self.stack, &mut self.fibers[prev_id].stack);
            std::mem::swap(&mut self.frames, &mut self.fibers[prev_id].frames);
            std::mem::swap(&mut self.handlers, &mut self.fibers[prev_id].handlers);

            std::mem::swap(&mut self.stack, &mut self.fibers[next_id].stack);
            std::mem::swap(&mut self.frames, &mut self.fibers[next_id].frames);
            std::mem::swap(&mut self.handlers, &mut self.fibers[next_id].handlers);
            self.current_fiber = next_id;
            if self.profiling_enabled {
                if let Some(p) = &mut self.profiler {
                    p.on_fiber_switch(prev_id, next_id);
                }
            }
        }
        self.fibers[next_id].status = FiberStatus::Running;
    }

    pub(crate) fn wake_fiber(&mut self, fid: usize) -> Result<(), RuntimeError> {
        if fid >= self.fibers.len() {
            return Ok(());
        }
        match self.fibers[fid].status {
            FiberStatus::Waiting | FiberStatus::WaitingTimeout(_) | FiberStatus::Sleeping(_) => {
                self.fibers[fid].status = FiberStatus::Ready;
                self.ready_queue.push_back(fid);
            }
            FiberStatus::WaitingHandoff(h_ch) => {
                self.fibers[fid].status = FiberStatus::Ready;
                self.ready_queue.push_back(fid);
                self.release_obj(h_ch)?;
            }
            FiberStatus::Running | FiberStatus::Ready | FiberStatus::Done => {}
        }
        Ok(())
    }

    pub(crate) fn pop_live_waiter(fibers: &[FiberEntry], queue: &mut VecDeque<usize>) -> Option<usize> {
        while let Some(fid) = queue.pop_front() {
            if let Some(f) = fibers.get(fid) {
                if matches!(f.status, FiberStatus::Waiting | FiberStatus::WaitingTimeout(_)) {
                    return Some(fid);
                }
            }
        }
        None
    }

    pub(crate) fn wake_next_channel_waiter(
        &mut self,
        ch_id: ObjId,
        recv_side: bool,
    ) -> Result<(), RuntimeError> {
        let ch = self.heap.get_channel_mut(ch_id);
        let q = if recv_side {
            &mut ch.recv_waiters
        } else {
            &mut ch.send_waiters
        };
        if let Some(fid) = Self::pop_live_waiter(&self.fibers, q) {
            self.wake_fiber(fid)?;
        }
        Ok(())
    }

    pub(super) fn complete_task(&mut self, task_id: ObjId, status: TaskStatus) -> Result<(), RuntimeError> {
        let waiters = {
            let t = self.heap.get_task_mut(task_id);
            if t.is_completed() {
                match status {
                    TaskStatus::Pending => {}
                    TaskStatus::Completed(v) | TaskStatus::Failed(v) => {
                        self.release_value(v)?;
                    }
                }
                return Ok(());
            }
            t.status = status;
            std::mem::take(&mut t.join_waiters)
        };
        for wid in waiters {
            self.wake_fiber(wid)?;
        }
        self.resolve_composites()
    }

    pub(super) fn complete_current_fiber(
        &mut self,
        fid: usize,
        status: TaskStatus,
    ) -> Result<(), RuntimeError> {
        self.fibers[fid].status = FiberStatus::Done;
        self.fibers[fid].timeout_deadline = None;
        if let Some(v) = self.fibers[fid].foreach_chan_item.take() {
            self.release_value(v)?;
        }
        if let Some(tid) = self.fibers[fid].task_obj.take() {
            self.complete_task(tid, status)?;
            self.release_obj(tid)?;
        } else if let TaskStatus::Completed(v) | TaskStatus::Failed(v) = status {
            self.release_value(v)?;
        }
        Ok(())
    }

    pub(crate) fn try_resolve_composite_status(&mut self, cid: ObjId) -> Option<TaskStatus> {
        let (wait_kind, children) = {
            let t = self.heap.get_task(cid);
            (t.wait_kind.clone(), t.children.clone())
        };
        match wait_kind {
            TaskWaitKind::WhenAll { is_void } => {
                for &child_id in &children {
                    if let TaskStatus::Failed(exc) = &self.heap.get_task(child_id).status {
                        let exc_clone = exc.clone();
                        self.retain_value(&exc_clone);
                        return Some(TaskStatus::Failed(exc_clone));
                    }
                }
                for &child_id in &children {
                    if matches!(self.heap.get_task(child_id).status, TaskStatus::Pending) {
                        return None;
                    }
                }
                if is_void {
                    Some(TaskStatus::Completed(Value::Null))
                } else {
                    let mut out = Vec::with_capacity(children.len());
                    for &child_id in &children {
                        if let TaskStatus::Completed(v) = &self.heap.get_task(child_id).status {
                            out.push(v.clone());
                        }
                    }
                    for v in &out {
                        self.retain_value(v);
                    }
                    let arr_id = self.heap.alloc(HeapObject::Array(out));
                    Some(TaskStatus::Completed(Value::Array(arr_id)))
                }
            }
            TaskWaitKind::WhenAny => {
                for (idx, &child_id) in children.iter().enumerate() {
                    if !matches!(self.heap.get_task(child_id).status, TaskStatus::Pending) {
                        return Some(TaskStatus::Completed(Value::Int(idx as i32)));
                    }
                }
                None
            }
            TaskWaitKind::Normal | TaskWaitKind::Timer(_) => None,
        }
    }

    pub(super) fn resolve_composites(&mut self) -> Result<(), RuntimeError> {
        loop {
            let mut progressed = false;
            let mut idx = 0;
            while idx < self.composite_tasks.len() {
                let cid = self.composite_tasks[idx];
                if let Some(status) = self.try_resolve_composite_status(cid) {
                    self.composite_tasks.swap_remove(idx);
                    self.complete_task(cid, status)?;
                    self.release_obj(cid)?;
                    progressed = true;
                } else {
                    idx += 1;
                }
            }
            if !progressed {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn poll_scheduler_events(&mut self) -> Result<(), RuntimeError> {
        use std::sync::mpsc::TryRecvError;

        let mut i = 0;
        while i < self.pending_workers.len() {
            match self.pending_workers[i].rx.try_recv() {
                Ok((res, out_bytes)) => {
                    let worker = self.pending_workers.swap_remove(i);
                    if !out_bytes.is_empty() {
                        let _ = self.output.write_all(&out_bytes);
                    }
                    let status = match res {
                        Ok(tv) => TaskStatus::Completed(import_value(tv, &mut self.heap)),
                        Err(msg) => {
                            let exc_id = self.heap.alloc(HeapObject::Instance(Instance {
                                class_id: self.exception_class_id,
                                fields: vec![Value::String(Rc::new(msg))],
                            }));
                            TaskStatus::Failed(Value::Instance(exc_id))
                        }
                    };
                    self.complete_task(worker.task_id, status)?;
                    self.release_obj(worker.task_id)?;
                }
                Err(TryRecvError::Disconnected) => {
                    let worker = self.pending_workers.swap_remove(i);
                    let exc_id = self.heap.alloc(HeapObject::Instance(Instance {
                        class_id: self.exception_class_id,
                        fields: vec![Value::String(Rc::new(
                            "parallel task exited unexpectedly".to_string(),
                        ))],
                    }));
                    self.complete_task(worker.task_id, TaskStatus::Failed(Value::Instance(exc_id)))?;
                    self.release_obj(worker.task_id)?;
                }
                Err(TryRecvError::Empty) => {
                    i += 1;
                }
            }
        }

        let now = Instant::now();
        let mut ti = 0;
        while ti < self.timer_tasks.len() {
            let tid = self.timer_tasks[ti];
            let expired = matches!(
                self.heap.get_task(tid).wait_kind,
                TaskWaitKind::Timer(dl) if now >= dl
            );
            if expired {
                self.timer_tasks.swap_remove(ti);
                self.complete_task(tid, TaskStatus::Completed(Value::Null))?;
                self.release_obj(tid)?;
            } else {
                ti += 1;
            }
        }

        let fiber_len = self.fibers.len();
        for fid in 0..fiber_len {
            let should_wake = matches!(
                self.fibers[fid].status,
                FiberStatus::Sleeping(dl) | FiberStatus::WaitingTimeout(dl) if now >= dl
            );
            if should_wake {
                self.wake_fiber(fid)?;
            }
        }

        self.resolve_composites()
    }

    pub(crate) fn schedule_next(&mut self, stop_depth: usize) -> Result<(), RuntimeError> {
        if self.callback_depth > 0 {
            return Err(self.runtime_error("cannot suspend or yield task while inside an FFI callback"));
        }
        loop {
            self.poll_scheduler_events()?;

            while let Some(next_id) = self.ready_queue.pop_front() {
                if next_id < self.fibers.len()
                    && matches!(self.fibers[next_id].status, FiberStatus::Ready)
                {
                    self.swap_to_fiber(next_id);
                    return Ok(());
                }
            }

            let mut earliest: Option<Instant> = None;
            for &tid in &self.timer_tasks {
                if let TaskWaitKind::Timer(dl) = self.heap.get_task(tid).wait_kind {
                    earliest = Some(earliest.map_or(dl, |e| e.min(dl)));
                }
            }
            for f in &self.fibers {
                if let FiberStatus::Sleeping(dl) | FiberStatus::WaitingTimeout(dl) = f.status {
                    earliest = Some(earliest.map_or(dl, |e| e.min(dl)));
                }
            }

            let has_workers = !self.pending_workers.is_empty();
            if earliest.is_none() && !has_workers {
                self.swap_to_fiber(0);
                if let FiberStatus::WaitingHandoff(h_ch) = self.fibers[0].status {
                    self.fibers[0].status = FiberStatus::Running;
                    self.release_obj(h_ch)?;
                } else {
                    self.fibers[0].status = FiberStatus::Running;
                }
                self.fibers[0].timeout_deadline = None;
                self.teardown_background_fibers()?;
                return self.throw_exception("deadlock: all tasks are blocked", stop_depth);
            }

            let now = Instant::now();
            let sleep_dur = match (earliest, has_workers) {
                (Some(dl), true) => dl
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(2)),
                (Some(dl), false) => dl
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(50)),
                (None, true) => Duration::from_millis(2),
                (None, false) => Duration::ZERO,
            };
            if !sleep_dur.is_zero() {
                std::thread::sleep(sleep_dur);
            }
        }
    }

    pub(super) fn teardown_background_fibers(&mut self) -> Result<(), RuntimeError> {
        self.swap_to_fiber(0);
        self.ready_queue.clear();
        self.quantum_steps = 0;

        if let FiberStatus::WaitingHandoff(h_ch) = self.fibers[0].status {
            self.fibers[0].status = FiberStatus::Running;
            self.release_obj(h_ch)?;
        } else {
            self.fibers[0].status = FiberStatus::Running;
        }
        self.fibers[0].timeout_deadline = None;
        if let Some(v) = self.fibers[0].foreach_chan_item.take() {
            self.release_value(v)?;
        }

        let workers: Vec<PendingWorker> = self.pending_workers.drain(..).collect();
        for w in workers {
            self.release_obj(w.task_id)?;
        }
        let timers: Vec<ObjId> = self.timer_tasks.drain(..).collect();
        for tid in timers {
            self.release_obj(tid)?;
        }
        let composites: Vec<ObjId> = self.composite_tasks.drain(..).collect();
        for cid in composites {
            self.release_obj(cid)?;
        }

        if self.fibers.len() > 1 {
            let bg: Vec<FiberEntry> = self.fibers.drain(1..).collect();
            for mut f in bg.into_iter().rev() {
                if let FiberStatus::WaitingHandoff(h_ch) = f.status {
                    self.release_obj(h_ch)?;
                }
                if let Some(tid) = f.task_obj.take() {
                    self.release_obj(tid)?;
                }
                if let Some(v) = f.foreach_chan_item.take() {
                    self.release_value(v)?;
                }
                for frame in f.frames.drain(..).rev() {
                    if let Some(cid) = frame.closure {
                        self.release_obj(cid)?;
                    }
                }
                for v in f.stack.drain(..).rev() {
                    self.release_value(v)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn pop_task(&mut self, ctx: &str) -> Result<ObjId, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Task(id) => Ok(id),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error(format!("expected Task in {}", ctx)))
            }
        }
    }

    pub(crate) fn pop_channel(&mut self, ctx: &str) -> Result<ObjId, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Channel(id) => Ok(id),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error(format!("expected Channel in {}", ctx)))
            }
        }
    }

    pub(crate) fn collect_task_ids_from_array(&mut self, arr_id: ObjId, ctx: &str) -> Result<Vec<ObjId>, RuntimeError> {
        let len = self.heap.array_len(arr_id);
        let mut ids = Vec::with_capacity(len);
        for i in 0..len {
            match self.heap.array_get(arr_id, i) {
                Value::Task(tid) => ids.push(tid),
                other => {
                    self.release_value(other)?;
                    self.release_obj(arr_id)?;
                    return Err(self.runtime_error(format!("expected Task element in {}", ctx)));
                }
            }
        }
        for &tid in &ids {
            self.heap.retain_strong(tid);
        }
        self.release_obj(arr_id)?;
        Ok(ids)
    }

    pub(crate) fn spawn_task_fiber(&mut self, func_id: u16, cl_id: ObjId) -> ObjId {
        let local_count = self.functions[func_id as usize].local_count as usize;
        let task_id = self.heap.alloc(HeapObject::Task(TaskVal::pending()));
        self.heap.retain_strong(task_id);

        let mut fstack = Vec::with_capacity(local_count.max(1));
        fstack.push(Value::Closure(cl_id));
        if local_count > 1 {
            fstack.resize(local_count, Value::Null);
        }
        self.heap.retain_strong(cl_id);
        let fframe = CallFrame {
            chunk: ChunkRef::Func(func_id),
            ip: 0,
            base_slot: 0,
            closure: Some(cl_id),
        };
        let fid = self.fibers.len();
        self.fibers.push(FiberEntry {
            stack: fstack,
            frames: vec![fframe],
            handlers: Vec::new(),
            status: FiberStatus::Ready,
            task_obj: Some(task_id),
            foreach_chan_item: None,
            timeout_deadline: None,
        });
        self.ready_queue.push_back(fid);
        if self.profiling_enabled {
            let name = self.functions[func_id as usize].name.clone();
            if let Some(p) = &mut self.profiler {
                p.enter_frame(fid, ChunkRef::Func(func_id), &name);
            }
        }
        task_id
    }

    pub(crate) fn spawn_parallel_worker(
        &mut self,
        func_id: u16,
        exported_upvalues: Vec<TransferValue>,
    ) -> ObjId {
        let mut worker_globals = Vec::with_capacity(self.globals.len());
        for g in &self.globals {
            worker_globals.push(export_value(g, &self.heap).unwrap_or(TransferValue::Null));
        }

        let w_classes = self.classes.clone();
        let w_enums = self.enums.clone();
        let w_functions = self.functions.clone();
        let w_std_imports = self.std_imports.clone();
        let w_std_handlers = self.std_handlers.clone();
        let w_policy = self.policy.clone();
        let w_exc_cid = self.exception_class_id;
        let w_perm_cid = self.permission_denied_class_id;
        let w_ffi_cid = self.ffi_exception_class_id;
        let w_externs = self.externs.clone();
        let w_var_sigs = self.variadic_sigs.clone();
        let w_cb_sigs = self.callback_sigs.clone();
        let w_start_time = self.start_time;

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let out_buf = SharedOutput::default();
            let mut child = Vm::with_io_and_policy(
                Box::new(out_buf.clone()),
                Box::new(std::io::Cursor::new(Vec::<u8>::new())),
                w_policy,
            );
            child.classes = w_classes;
            child.enums = w_enums;
            child.functions = w_functions;
            child.std_imports = w_std_imports;
            child.std_handlers = w_std_handlers;
            child.init_all_ic();
            child.exception_class_id = w_exc_cid;
            child.permission_denied_class_id = w_perm_cid;
            child.ffi_exception_class_id = w_ffi_cid;
            child.externs = w_externs;
            child.variadic_sigs = w_var_sigs;
            child.callback_sigs = w_cb_sigs;
            child.start_time = w_start_time;
            child.globals = worker_globals
                .into_iter()
                .map(|tv| import_value(tv, &mut child.heap))
                .collect();

            let mut cell_ids = Vec::with_capacity(exported_upvalues.len());
            for tv in exported_upvalues {
                let iv = import_value(tv, &mut child.heap);
                cell_ids.push(child.heap.alloc(HeapObject::Cell(iv)));
            }
            let child_cl_id = child.heap.alloc(HeapObject::Closure(ClosureVal {
                func_id,
                upvalues: cell_ids,
            }));
            child.heap.retain_strong(child_cl_id);
            child.stack.push(Value::Closure(child_cl_id));
            let run_res = match child.enter_frame(ChunkRef::Func(func_id), 1, Some(child_cl_id)) {
                Ok(()) => match child.execute_until(0) {
                    Ok(ret_val) => export_value(&ret_val, &child.heap),
                    Err(err) => Err(err.message),
                },
                Err(err) => Err(err.message),
            };
            let bytes = out_buf.0.borrow().clone();
            let _ = tx.send((run_res, bytes));
        });

        let task_id = self.heap.alloc(HeapObject::Task(TaskVal::pending()));
        self.heap.retain_strong(task_id);
        self.pending_workers.push(PendingWorker { task_id, rx });
        task_id
    }

    pub(crate) fn channel_try_pop_ready(&mut self, ch_id: ObjId) -> Result<Option<Value>, RuntimeError> {
        let capacity = self.heap.get_channel(ch_id).capacity;
        if capacity == 0 {
            let taken = self.heap.get_channel_mut(ch_id).handoff.take();
            if let Some((sender_opt, val)) = taken {
                if let Some(sender_fid) = sender_opt {
                    self.wake_fiber(sender_fid)?;
                }
                self.wake_next_channel_waiter(ch_id, false)?;
                return Ok(Some(val));
            }
            Ok(None)
        } else {
            let taken = self.heap.get_channel_mut(ch_id).buffer.pop_front();
            if let Some(val) = taken {
                self.wake_next_channel_waiter(ch_id, false)?;
                Ok(Some(val))
            } else {
                Ok(None)
            }
        }
    }
}

