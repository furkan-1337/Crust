use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::{self, BufRead, Write};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::bytecode::{ClassMeta, CompiledProgram, Constant, EnumMeta, FunctionChunk, OpCode};
use crate::concurrency::{
    export_value, import_value, FiberStatus, TaskStatus, TaskVal, TaskWaitKind, TransferValue,
};
use crate::ffi::FfiRuntime;
use crate::heap::{collect_all_refs_from_obj, DecrementOutcome, Heap, HeapObject, ObjId};
use crate::permissions::{Permission, PermissionPolicy, VirtualFs};
use crate::std_ext::Rng64;
use crate::stdlib::{global_registry, StdFnHandler};
use crate::types::{ExternMeta, FfiCallbackSig, NumKind, NumVal, VariadicCallSig};
use crate::value::{
    format_value, value_eq, ClosureVal, DefaultTag, EnumVal, FfiCallbackObj, Instance, SpanVal,
    StructVal, Value,
};

mod concurrency;
#[cfg(feature = "jit")]
pub(super) mod cranelift_jit;
mod dispatch;
pub mod jit;
pub(crate) mod numerics;
pub mod profiler;
pub use jit::{
    analyze_jit_eligibility, HotFunctionEvent, HotnessConfig, JitBackend, JitEligibility,
    NoopJitBackend, RecordingJitBackend,
};
pub use profiler::{FunctionProfile, OpcodeProfile, ProfileFormat, ProfileReport};
use profiler::ProfilerState;
use numerics::*;

pub(super) const MAX_FRAMES: usize = 1024;
pub(super) const AUTO_CYCLE_THRESHOLD: usize = 64;
pub(super) const FIBER_QUANTUM: u32 = 1024;
pub(super) const SAFEPOINT_INTERVAL: u32 = 512;
pub const PIC_WAYS: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IcStats {
    pub hits: u64,
    pub misses: u64,
    pub megamorphic_fallbacks: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapStats {
    pub live_objects: usize,
    pub peak_live_objects: usize,
    pub total_allocs: u64,
    pub total_frees: u64,
    pub cycles_collected: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PicEntry {
    pub(super) type_key: u32,
    pub(super) func_id: u16,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CallSiteCache {
    pub(super) entries: [PicEntry; PIC_WAYS],
    pub(super) len: u8,
    pub(super) megamorphic: bool,
}

impl CallSiteCache {
    pub(super) const EMPTY: Self = Self {
        entries: [PicEntry {
            type_key: 0,
            func_id: u16::MAX,
        }; PIC_WAYS],
        len: 0,
        megamorphic: false,
    };

    #[inline(always)]
    pub(super) fn lookup(&self, type_key: u32) -> Option<u16> {
        debug_assert_ne!(type_key, 0);
        if self.entries[0].type_key == type_key {
            return Some(self.entries[0].func_id);
        }
        if self.entries[1].type_key == type_key {
            return Some(self.entries[1].func_id);
        }
        if self.entries[2].type_key == type_key {
            return Some(self.entries[2].func_id);
        }
        if self.entries[3].type_key == type_key {
            return Some(self.entries[3].func_id);
        }
        None
    }

    #[inline]
    pub(super) fn insert(&mut self, type_key: u32, func_id: u16) {
        let count = self.len as usize;
        for i in 0..count {
            if self.entries[i].type_key == type_key {
                self.entries[i].func_id = func_id;
                return;
            }
        }
        if count < PIC_WAYS {
            self.entries[count] = PicEntry { type_key, func_id };
            self.len += 1;
        } else {
            self.megamorphic = true;
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct FiberEntry {
    pub(super) stack: Vec<Value>,
    pub(super) frames: Vec<CallFrame>,
    pub(super) handlers: Vec<HandlerEntry>,
    pub(super) status: FiberStatus,
    pub(super) task_obj: Option<ObjId>,
    pub(super) foreach_chan_item: Option<Value>,
    pub(super) timeout_deadline: Option<Instant>,
}

impl FiberEntry {
    pub(super) fn new_running() -> Self {
        Self {
            stack: Vec::new(),
            frames: Vec::new(),
            handlers: Vec::new(),
            status: FiberStatus::Running,
            task_obj: None,
            foreach_chan_item: None,
            timeout_deadline: None,
        }
    }
}

pub(super) struct PendingWorker {
    pub(super) task_id: ObjId,
    pub(super) rx: std::sync::mpsc::Receiver<(Result<TransferValue, String>, Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub struct RuntimeError {
    pub message: String,
    pub trace: Vec<String>,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "runtime error: {}", self.message)?;
        for frame in &self.trace {
            writeln!(f, "  at {}", frame)?;
        }
        Ok(())
    }
}

#[inline]
pub(super) fn default_tag_val(classes: &[ClassMeta], tag: DefaultTag) -> Value {
    match tag {
        DefaultTag::Struct(cid) => Value::Struct(Box::new(StructVal {
            class_id: cid,
            fields: build_default_fields(classes, cid),
        })),
        other => other.default_primitive_or_null(),
    }
}

#[inline]
pub(super) fn build_default_fields(classes: &[ClassMeta], cid: u16) -> Vec<Value> {
    let defaults = &classes[cid as usize].field_defaults;
    let mut fields = Vec::with_capacity(defaults.len());
    for &tag in defaults {
        fields.push(default_tag_val(classes, tag));
    }
    fields
}

pub(super) fn lookup_iface_func(tables: &[(u16, Vec<u16>)], iface_id: u16, method_idx: u16) -> Option<u16> {
    tables
        .iter()
        .find(|(id, _)| *id == iface_id)
        .and_then(|(_, slots)| slots.get(method_idx as usize).copied())
        .filter(|&fid| fid != u16::MAX)
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ChunkRef {
    Func(u16),
    Script,
}

#[cfg(feature = "jit")]
pub(super) enum JitInvokeOutcome {
    Completed,
    Thrown(String),
    FallbackToVm,
}

#[derive(Debug, Clone)]
pub(super) struct CallFrame {
    pub(super) chunk: ChunkRef,
    pub(super) ip: usize,
    pub(super) base_slot: usize,
    pub(super) closure: Option<ObjId>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct HandlerEntry {
    pub(super) frame_idx: usize,
    pub(super) catch_pc: usize,
    pub(super) stack_len: usize,
}

#[derive(Clone, Default)]
pub struct SharedOutput(pub Rc<RefCell<Vec<u8>>>);

impl SharedOutput {
    pub fn into_string(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }
}

impl Write for SharedOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Vm {
    pub(crate) heap: Heap,
    pub(crate) stack: Vec<Value>,
    pub(super) frames: Vec<CallFrame>,
    pub(super) handlers: Vec<HandlerEntry>,
    pub(crate) globals: Vec<Value>,
    pub(crate) classes: Vec<ClassMeta>,
    pub(crate) enums: Vec<EnumMeta>,
    pub(crate) functions: Vec<FunctionChunk>,
    pub(crate) std_imports: Vec<String>,
    pub(crate) std_handlers: Vec<StdFnHandler>,
    pub(super) active_script: Option<FunctionChunk>,
    pub(super) func_string_cache: Vec<Vec<Option<Rc<String>>>>,
    pub(super) script_string_cache: Vec<Option<Rc<String>>>,
    pub(super) func_ic: Vec<Vec<CallSiteCache>>,
    pub(super) script_ic: Vec<CallSiteCache>,
    pub(super) ic_stats: IcStats,
    pub(super) release_queue_scratch: Vec<ObjId>,
    pub(super) release_strong_scratch: Vec<ObjId>,
    pub(super) release_weak_scratch: Vec<ObjId>,
    pub(super) hotness_enabled: bool,
    pub(super) hotness_config: HotnessConfig,
    pub(super) jit_backend: Box<dyn JitBackend>,
    pub(super) func_calls: Vec<u64>,
    pub(super) func_back_edges: Vec<u64>,
    pub(super) func_hot_notified: Vec<bool>,
    pub(super) jit_enabled: bool,
    #[cfg(feature = "jit")]
    pub(super) cranelift_jit: Option<cranelift_jit::CraneliftJit>,
    pub(super) jit_call_counts: Vec<u32>,
    pub(super) jit_back_edge_counts: Vec<u32>,
    pub(super) jit_compiled_state: Vec<u8>,
    pub(super) profiling_enabled: bool,
    profiler: Option<ProfilerState>,
    pub(super) last_profile_report: Option<ProfileReport>,
    pub(crate) exception_class_id: u16,
    pub(crate) permission_denied_class_id: u16,
    pub(crate) ffi_exception_class_id: u16,
    pub(crate) externs: Vec<ExternMeta>,
    pub(crate) variadic_sigs: Vec<VariadicCallSig>,
    pub(crate) callback_sigs: Vec<FfiCallbackSig>,
    pub(crate) ffi: Box<FfiRuntime>,
    pub(crate) callback_depth: usize,
    pub(crate) pending_callback_exception: Option<Value>,
    pub(crate) policy: PermissionPolicy,
    pub(crate) vfs: VirtualFs,
    pub(crate) finalizer_depth: usize,
    pub(crate) start_time: Instant,
    pub(crate) rng: Rng64,
    pub(crate) fibers: Vec<FiberEntry>,
    pub(crate) current_fiber: usize,
    pub(crate) ready_queue: VecDeque<usize>,
    pub(crate) pending_workers: Vec<PendingWorker>,
    pub(crate) timer_tasks: Vec<ObjId>,
    pub(crate) composite_tasks: Vec<ObjId>,
    pub(super) quantum_steps: u32,
    pub(super) repl_session_active: bool,
    pub(crate) output: Box<dyn Write>,
    pub(crate) input: Box<dyn BufRead>,
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

impl Vm {
    pub fn new() -> Self {
        Self::with_policy(PermissionPolicy::sandbox_all())
    }

    pub fn with_policy(policy: PermissionPolicy) -> Self {
        Self::with_io_and_policy(
            Box::new(io::stdout()),
            Box::new(io::stdin().lock()),
            policy,
        )
    }

    pub fn with_io(output: Box<dyn Write>, input: Box<dyn BufRead>) -> Self {
        Self::with_io_and_policy(output, input, PermissionPolicy::sandbox_all())
    }

    pub fn with_io_and_policy(
        output: Box<dyn Write>,
        input: Box<dyn BufRead>,
        policy: PermissionPolicy,
    ) -> Self {
        Self {
            heap: Heap::new(),
            stack: Vec::with_capacity(256),
            frames: Vec::with_capacity(64),
            handlers: Vec::with_capacity(16),
            globals: Vec::new(),
            classes: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            std_imports: Vec::new(),
            std_handlers: Vec::new(),
            active_script: None,
            func_string_cache: Vec::new(),
            script_string_cache: Vec::new(),
            func_ic: Vec::new(),
            script_ic: Vec::new(),
            ic_stats: IcStats::default(),
            release_queue_scratch: Vec::with_capacity(16),
            release_strong_scratch: Vec::with_capacity(16),
            release_weak_scratch: Vec::with_capacity(8),
            hotness_enabled: false,
            hotness_config: HotnessConfig::default(),
            jit_backend: Box::new(NoopJitBackend),
            func_calls: Vec::new(),
            func_back_edges: Vec::new(),
            func_hot_notified: Vec::new(),
            jit_enabled: cfg!(feature = "jit"),
            #[cfg(feature = "jit")]
            cranelift_jit: None,
            jit_call_counts: Vec::new(),
            jit_back_edge_counts: Vec::new(),
            jit_compiled_state: Vec::new(),
            profiling_enabled: false,
            profiler: None,
            last_profile_report: None,
            exception_class_id: 0,
            permission_denied_class_id: 1,
            ffi_exception_class_id: 2,
            externs: Vec::new(),
            variadic_sigs: Vec::new(),
            callback_sigs: Vec::new(),
            ffi: Box::new(FfiRuntime::new()),
            callback_depth: 0,
            pending_callback_exception: None,
            policy,
            vfs: VirtualFs::new(),
            finalizer_depth: 0,
            start_time: Instant::now(),
            rng: Rng64::new_from_clock(),
            fibers: vec![FiberEntry::new_running()],
            current_fiber: 0,
            ready_queue: VecDeque::new(),
            pending_workers: Vec::new(),
            timer_tasks: Vec::new(),
            composite_tasks: Vec::new(),
            quantum_steps: 0,
            repl_session_active: false,
            output,
            input,
        }
    }

    pub fn run_program(&mut self, program: CompiledProgram) -> Result<Value, RuntimeError> {
        self.repl_session_active = false;
        self.reset_scheduler_state();
        self.heap = Heap::new();
        self.vfs = VirtualFs::new();
        self.finalizer_depth = 0;
        self.stack.clear();
        self.frames.clear();
        self.handlers.clear();
        self.classes = program.classes;
        self.enums = program.enums;
        self.functions = program.functions;
        let mut handlers = Vec::with_capacity(program.std_imports.len());
        for sym in &program.std_imports {
            let h = global_registry()
                .resolve_handler(sym)
                .map_err(|msg| self.runtime_error(msg))?;
            handlers.push(h);
        }
        self.std_imports = program.std_imports;
        self.std_handlers = handlers;
        self.func_string_cache.clear();
        self.script_string_cache.clear();
        self.func_ic.clear();
        self.script_ic.clear();
        self.ic_stats = IcStats::default();
        self.func_calls.clear();
        self.func_back_edges.clear();
        self.func_hot_notified.clear();
        let fcount = self.functions.len();
        self.jit_call_counts.clear();
        self.jit_call_counts.resize(fcount, 0);
        self.jit_back_edge_counts.clear();
        self.jit_back_edge_counts.resize(fcount, 0);
        self.jit_compiled_state.clear();
        self.jit_compiled_state.resize(fcount, 0);
        #[cfg(feature = "jit")]
        {
            self.cranelift_jit =
                if self.jit_enabled && program.optimized && !self.profiling_enabled {
                    cranelift_jit::CraneliftJit::new(fcount).ok()
                } else {
                    None
                };
        }
        self.last_profile_report = None;
        self.profiler = if self.profiling_enabled {
            Some(ProfilerState::new(self.functions.len(), program.optimized))
        } else {
            None
        };
        self.globals = vec![Value::Null; program.global_count];
        self.active_script = program.script;
        self.init_all_ic();
        self.exception_class_id = program.exception_class_id;
        self.permission_denied_class_id = program.permission_denied_class_id;
        self.ffi_exception_class_id = program.ffi_exception_class_id;
        self.externs = program.externs;
        self.variadic_sigs = program.variadic_sigs;
        self.callback_sigs = program.callback_sigs;
        *self.ffi = FfiRuntime::new();
        self.callback_depth = 0;
        self.pending_callback_exception = None;

        let mut res_val = Value::Null;
        if self.active_script.is_some() {
            self.enter_frame(ChunkRef::Script, 0, None)?;
            let script_res = self.execute_until(0);
            match script_res {
                Ok(v) => {
                    if program.entry_func.is_some() {
                        self.release_value(v)?;
                    } else {
                        res_val = v;
                    }
                }
                Err(err) => {
                    let _ = self.teardown_background_fibers();
                    self.handlers.clear();
                    let _ = self.pop_frames_to(0);
                    self.globals.clear();
                    self.finalize_profiler();
                    return Err(err);
                }
            }
        }
        if let Some(entry_id) = program.entry_func {
            self.enter_frame(ChunkRef::Func(entry_id), 0, None)?;
            let main_res = self.execute_until(0);
            match main_res {
                Ok(v) => {
                    res_val = v;
                }
                Err(err) => {
                    let _ = self.teardown_background_fibers();
                    self.handlers.clear();
                    let _ = self.pop_frames_to(0);
                    self.globals.clear();
                    self.finalize_profiler();
                    return Err(err);
                }
            }
        }
        self.finalize_profiler();
        Ok(res_val)
    }

    pub fn run_repl_chunk(&mut self, chunk: CompiledProgram) -> Result<Value, RuntimeError> {
        self.repl_session_active = true;
        self.stack.clear();
        self.frames.clear();
        self.handlers.clear();
        self.exception_class_id = chunk.exception_class_id;
        self.permission_denied_class_id = chunk.permission_denied_class_id;
        self.ffi_exception_class_id = chunk.ffi_exception_class_id;

        let prev_classes = self.classes.len();
        let prev_enums = self.enums.len();
        let prev_funcs = self.functions.len();
        let prev_globals = self.globals.len();
        let prev_externs = self.externs.len();
        let prev_var_sigs = self.variadic_sigs.len();
        let prev_cb_sigs = self.callback_sigs.len();
        let prev_std_imports = self.std_imports.len();

        let mut remap = Vec::with_capacity(chunk.std_imports.len());
        for sym in &chunk.std_imports {
            if let Some(pos) = self.std_imports.iter().position(|s| s == sym) {
                remap.push(pos as u16);
            } else {
                let h = match global_registry().resolve_handler(sym) {
                    Ok(h) => h,
                    Err(msg) => {
                        self.std_imports.truncate(prev_std_imports);
                        self.std_handlers.truncate(prev_std_imports);
                        return Err(self.runtime_error(msg));
                    }
                };
                let new_idx = self.std_imports.len() as u16;
                self.std_imports.push(sym.clone());
                self.std_handlers.push(h);
                remap.push(new_idx);
            }
        }

        let mut new_functions = chunk.functions;
        for f in &mut new_functions {
            for op in &mut f.code {
                if let OpCode::CallStd(idx, argc) = *op {
                    let Some(&mapped) = remap.get(idx as usize) else {
                        self.std_imports.truncate(prev_std_imports);
                        self.std_handlers.truncate(prev_std_imports);
                        return Err(self.runtime_error("invalid CallStd index in REPL chunk"));
                    };
                    *op = OpCode::CallStd(mapped, argc);
                }
            }
        }
        let mut new_script = chunk.script;
        if let Some(ref mut sc) = new_script {
            for op in &mut sc.code {
                if let OpCode::CallStd(idx, argc) = *op {
                    let Some(&mapped) = remap.get(idx as usize) else {
                        self.std_imports.truncate(prev_std_imports);
                        self.std_handlers.truncate(prev_std_imports);
                        return Err(self.runtime_error("invalid CallStd index in REPL script"));
                    };
                    *op = OpCode::CallStd(mapped, argc);
                }
            }
        }

        self.classes.extend(chunk.classes);
        self.enums.extend(chunk.enums);
        self.functions.extend(new_functions);
        self.externs.extend(chunk.externs);
        self.variadic_sigs.extend(chunk.variadic_sigs);
        self.callback_sigs.extend(chunk.callback_sigs);
        if chunk.global_count > self.globals.len() {
            self.globals.resize(chunk.global_count, Value::Null);
        }
        self.active_script = new_script;
        self.script_string_cache.clear();
        self.script_ic.clear();
        self.init_all_ic();
        let fcount = self.functions.len();
        self.jit_call_counts.resize(fcount, 0);
        self.jit_back_edge_counts.resize(fcount, 0);
        self.jit_compiled_state.resize(fcount, 0);
        #[cfg(feature = "jit")]
        {
            if self.cranelift_jit.is_none()
                && self.jit_enabled
                && chunk.optimized
                && !self.profiling_enabled
            {
                self.cranelift_jit = cranelift_jit::CraneliftJit::new(fcount).ok();
            } else if let Some(ref mut j) = self.cranelift_jit {
                j.ensure_slots(fcount);
            }
        }

        if self.active_script.is_none() {
            return Ok(Value::Null);
        }

        if let Err(err) = self.enter_frame(ChunkRef::Script, 0, None) {
            self.rollback_repl(
                prev_classes,
                prev_enums,
                prev_funcs,
                prev_globals,
                prev_externs,
                prev_var_sigs,
                prev_cb_sigs,
                prev_std_imports,
            );
            return Err(err);
        }

        let res = self.execute_until(0);
        if res.is_err() {
            self.rollback_repl(
                prev_classes,
                prev_enums,
                prev_funcs,
                prev_globals,
                prev_externs,
                prev_var_sigs,
                prev_cb_sigs,
                prev_std_imports,
            );
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn rollback_repl(
        &mut self,
        prev_classes: usize,
        prev_enums: usize,
        prev_funcs: usize,
        prev_globals: usize,
        prev_externs: usize,
        prev_var_sigs: usize,
        prev_cb_sigs: usize,
        prev_std_imports: usize,
    ) {
        let _ = self.teardown_background_fibers();
        self.handlers.clear();
        let drained_frames: Vec<CallFrame> = self.frames.drain(..).collect();
        for frame in drained_frames {
            if let Some(cid) = frame.closure {
                let _ = self.release_obj(cid);
            }
        }
        let _ = self.truncate_stack(0);
        let drained_globals: Vec<Value> = self.globals.drain(prev_globals..).collect();
        for g in drained_globals {
            let _ = self.release_value(g);
        }
        self.classes.truncate(prev_classes);
        self.enums.truncate(prev_enums);
        self.functions.truncate(prev_funcs);
        self.func_string_cache.truncate(prev_funcs);
        self.func_ic.truncate(prev_funcs);
        self.script_string_cache.clear();
        self.script_ic.clear();
        self.func_calls.truncate(prev_funcs);
        self.func_back_edges.truncate(prev_funcs);
        self.func_hot_notified.truncate(prev_funcs);
        self.jit_call_counts.truncate(prev_funcs);
        self.jit_back_edge_counts.truncate(prev_funcs);
        self.jit_compiled_state.truncate(prev_funcs);
        #[cfg(feature = "jit")]
        {
            if let Some(ref mut j) = self.cranelift_jit {
                j.slots.truncate(prev_funcs);
            }
        }
        self.externs.truncate(prev_externs);
        self.variadic_sigs.truncate(prev_var_sigs);
        self.callback_sigs.truncate(prev_cb_sigs);
        self.std_imports.truncate(prev_std_imports);
        self.std_handlers.truncate(prev_std_imports);
    }

    pub fn format_val(&self, val: &Value) -> String {
        format_value(val, &self.heap, &self.classes, &self.enums)
    }

    pub fn ic_stats(&self) -> IcStats {
        self.ic_stats
    }

    pub fn heap_stats(&self) -> HeapStats {
        HeapStats {
            live_objects: self.heap.live_objects(),
            peak_live_objects: self.heap.peak_live_objects(),
            total_allocs: self.heap.total_allocs(),
            total_frees: self.heap.total_frees(),
            cycles_collected: self.heap.cycles_collected(),
        }
    }

    pub fn set_jit_backend(&mut self, backend: Box<dyn JitBackend>, config: HotnessConfig) {
        self.jit_backend = backend;
        self.hotness_config = config;
        self.hotness_enabled = true;
        self.jit_enabled = false;
    }

    pub fn enable_jit(&mut self, enabled: bool) {
        self.jit_enabled = enabled && cfg!(feature = "jit");
    }

    pub fn jit_compiled_count(&self) -> usize {
        #[cfg(feature = "jit")]
        {
            return self.cranelift_jit.as_ref().map_or(0, |j| j.compiled_count);
        }
        #[cfg(not(feature = "jit"))]
        0
    }

    #[cfg_attr(not(feature = "jit"), allow(dead_code))]
    #[inline(always)]
    pub(super) fn jit_active(&self) -> bool {
        #[cfg(feature = "jit")]
        {
            self.jit_enabled && self.cranelift_jit.is_some()
        }
        #[cfg(not(feature = "jit"))]
        {
            false
        }
    }

    #[cfg(feature = "jit")]
    pub(super) fn try_compile_jit_with_types(
        &mut self,
        fid: u16,
        param_types: &[cranelift_jit::JitType],
    ) -> bool {
        let fidx = fid as usize;
        if fidx >= self.jit_compiled_state.len() {
            return false;
        }
        let state = self.jit_compiled_state[fidx];
        if state != 0 {
            return state == 1;
        }
        let Some(mut jit) = self.cranelift_jit.take() else {
            return false;
        };
        let compiled = jit.compile_function(fid, &self.functions, &self.classes, param_types);
        self.cranelift_jit = Some(jit);
        match compiled {
            Ok(true) => {
                self.jit_compiled_state[fidx] = 1;
                true
            }
            _ => {
                self.jit_compiled_state[fidx] = 2;
                false
            }
        }
    }

    #[cfg(feature = "jit")]
    pub(super) fn try_compile_jit_from_stack(&mut self, fid: u16, arity: u8) -> bool {
        let fidx = fid as usize;
        if fidx >= self.functions.len() || self.functions[fidx].arity != arity {
            if let Some(s) = self.jit_compiled_state.get_mut(fidx) {
                *s = 2;
            }
            return false;
        }
        let base = self.stack.len() - arity as usize;
        let mut ptypes = Vec::with_capacity(arity as usize);
        for v in &self.stack[base..] {
            let Some(jt) = cranelift_jit::JitType::from_value(v) else {
                self.jit_compiled_state[fidx] = 2;
                return false;
            };
            ptypes.push(jt);
        }
        self.try_compile_jit_with_types(fid, &ptypes)
    }

    #[cfg(feature = "jit")]
    pub(super) fn try_compile_jit_from_frame(&mut self, fid: u16, base_slot: usize) -> bool {
        let fidx = fid as usize;
        if fidx >= self.functions.len() {
            return false;
        }
        let arity = self.functions[fidx].arity as usize;
        let mut ptypes = Vec::with_capacity(arity);
        for v in &self.stack[base_slot..base_slot + arity] {
            let Some(jt) = cranelift_jit::JitType::from_value(v) else {
                self.jit_compiled_state[fidx] = 2;
                return false;
            };
            ptypes.push(jt);
        }
        self.try_compile_jit_with_types(fid, &ptypes)
    }

    #[cfg(feature = "jit")]
    pub(super) fn invoke_jit_func(
        &mut self,
        fid: u16,
        arity: u8,
    ) -> Result<JitInvokeOutcome, RuntimeError> {
        if self.frames.len() >= MAX_FRAMES {
            return Err(self.runtime_error("call stack overflow"));
        }
        let fidx = fid as usize;
        let Some((compiled, param_types)) = self
            .cranelift_jit
            .as_ref()
            .and_then(|j| j.slots.get(fidx))
            .and_then(|s| s.as_ref())
            .map(|s| (s.func, s.param_types.clone()))
        else {
            return Ok(JitInvokeOutcome::FallbackToVm);
        };
        if arity as usize != compiled.arity || arity as usize > 16 {
            return Ok(JitInvokeOutcome::FallbackToVm);
        }
        let base = self.stack.len() - arity as usize;
        let mut raw_args = [0u64; 16];
        for (i, v) in self.stack[base..].iter().enumerate() {
            if cranelift_jit::JitType::from_value(v) != Some(param_types[i]) {
                return Ok(JitInvokeOutcome::FallbackToVm);
            }
            let Some(bits) = cranelift_jit::JitType::encode_to_u64(v) else {
                return Ok(JitInvokeOutcome::FallbackToVm);
            };
            raw_args[i] = bits;
        }
        // Pop arguments transferring any ObjRef ownership cleanly into JIT callee.
        self.stack.truncate(base);

        let mut ctx = cranelift_jit::JitContext::new(self as *mut Vm, self.frames.len() as u32);
        let mut ret_raw: u64 = 0;
        unsafe { (compiled.trampoline)(&mut ctx, raw_args.as_ptr(), &mut ret_raw) };

        if ctx.has_error == 0 {
            let ret_val = match compiled.ret_type {
                cranelift_jit::JitType::Void => Value::Null,
                cranelift_jit::JitType::I32 => Value::Int(ret_raw as i32),
                cranelift_jit::JitType::I64 => Value::Long(ret_raw as i64),
                cranelift_jit::JitType::F64 => Value::Double(f64::from_bits(ret_raw)),
                cranelift_jit::JitType::Bool => Value::Bool(ret_raw != 0),
                cranelift_jit::JitType::ObjRef => {
                    let oid = ret_raw as i32;
                    if oid == cranelift_jit::NULL_OBJ {
                        Value::Null
                    } else {
                        self.heap.value_for_obj_id(ObjId(oid as u32))
                    }
                }
            };
            self.stack.push(ret_val);
            Ok(JitInvokeOutcome::Completed)
        } else {
            let msg = ctx
                .error_msg
                .take()
                .unwrap_or_else(|| "JIT execution error".to_string());
            if ctx.error_kind == 1 {
                Ok(JitInvokeOutcome::Thrown(msg))
            } else {
                Err(self.runtime_error(msg))
            }
        }
    }

    pub fn jit_backend(&self) -> &dyn JitBackend {
        self.jit_backend.as_ref()
    }

    pub fn jit_backend_mut(&mut self) -> &mut dyn JitBackend {
        self.jit_backend.as_mut()
    }

    pub fn enable_profiling(&mut self, enabled: bool) {
        self.profiling_enabled = enabled;
        if !enabled {
            self.profiler = None;
        }
    }

    pub fn take_profile_report(&mut self) -> Option<ProfileReport> {
        self.last_profile_report.take()
    }

    pub fn profile_report(&self) -> Option<&ProfileReport> {
        self.last_profile_report.as_ref()
    }

    fn finalize_profiler(&mut self) {
        if let Some(prof) = self.profiler.take() {
            let heap_stats = self.heap_stats();
            self.last_profile_report = Some(prof.finalize(
                &self.functions,
                self.active_script.as_ref(),
                self.ic_stats,
                heap_stats,
            ));
        }
    }

    pub(crate) fn init_all_ic(&mut self) {
        if self.func_ic.len() < self.functions.len() {
            let start = self.func_ic.len();
            self.func_ic.resize_with(self.functions.len(), Vec::new);
            for i in start..self.functions.len() {
                self.func_ic[i] = vec![CallSiteCache::EMPTY; self.functions[i].code.len()];
            }
        }
        for i in 0..self.functions.len() {
            let needed = self.functions[i].code.len();
            if self.func_ic[i].len() != needed {
                self.func_ic[i] = vec![CallSiteCache::EMPTY; needed];
            }
        }
        match &self.active_script {
            Some(s) => {
                if self.script_ic.len() != s.code.len() {
                    self.script_ic = vec![CallSiteCache::EMPTY; s.code.len()];
                }
            }
            None => self.script_ic.clear(),
        }
    }

    #[inline(always)]
    pub(super) fn ic_slot_mut(&mut self, chunk_ref: ChunkRef, pc: usize) -> &mut CallSiteCache {
        match chunk_ref {
            ChunkRef::Func(fid) => {
                let fid_usize = fid as usize;
                debug_assert!(fid_usize < self.func_ic.len());
                debug_assert!(pc < self.func_ic[fid_usize].len());
                // SAFETY: `init_all_ic` pre-allocates `func_ic[fid]` to `functions[fid].code.len()`
                // on program load, REPL chunk append, and worker VM spawn.
                unsafe { self.func_ic.get_unchecked_mut(fid_usize).get_unchecked_mut(pc) }
            }
            ChunkRef::Script => {
                debug_assert!(pc < self.script_ic.len());
                // SAFETY: `init_all_ic` pre-allocates `script_ic` to `active_script.code.len()`.
                unsafe { self.script_ic.get_unchecked_mut(pc) }
            }
        }
    }

    #[inline]
    pub(super) fn record_func_call(&mut self, fid: u16) {
        let idx = fid as usize;
        if self.func_calls.len() <= idx {
            let len = self.functions.len().max(idx + 1);
            self.func_calls.resize(len, 0);
            self.func_back_edges.resize(len, 0);
            self.func_hot_notified.resize(len, false);
        }
        self.func_calls[idx] += 1;
        if !self.func_hot_notified[idx]
            && self.hotness_config.call_threshold > 0
            && self.func_calls[idx] >= self.hotness_config.call_threshold as u64
        {
            self.notify_hot_function(fid);
        }
    }

    #[inline]
    pub(super) fn record_back_edge(&mut self, chunk_ref: ChunkRef) {
        if let ChunkRef::Func(fid) = chunk_ref {
            let idx = fid as usize;
            if self.func_back_edges.len() <= idx {
                let len = self.functions.len().max(idx + 1);
                self.func_calls.resize(len, 0);
                self.func_back_edges.resize(len, 0);
                self.func_hot_notified.resize(len, false);
            }
            self.func_back_edges[idx] += 1;
            if !self.func_hot_notified[idx]
                && self.hotness_config.back_edge_threshold > 0
                && self.func_back_edges[idx] >= self.hotness_config.back_edge_threshold as u64
            {
                self.notify_hot_function(fid);
            }
        }
    }

    #[cold]
    fn notify_hot_function(&mut self, fid: u16) {
        let idx = fid as usize;
        self.func_hot_notified[idx] = true;
        let event = HotFunctionEvent {
            func_id: fid,
            name: self.functions[idx].name.clone(),
            calls: self.func_calls[idx],
            back_edges: self.func_back_edges[idx],
            eligibility: analyze_jit_eligibility(&self.functions[idx]),
        };
        self.jit_backend
            .on_hot_function(&event, &self.functions[idx]);
    }

    #[inline]
    pub(super) fn load_string_const(&mut self, chunk_ref: ChunkRef, idx: u16) -> Rc<String> {
        let idx_usize = idx as usize;
        match chunk_ref {
            ChunkRef::Func(fid) => {
                let fid_usize = fid as usize;
                if self.func_string_cache.len() <= fid_usize {
                    self.func_string_cache.resize_with(fid_usize + 1, Vec::new);
                }
                let slots = &mut self.func_string_cache[fid_usize];
                if slots.len() <= idx_usize {
                    slots.resize(idx_usize + 1, None);
                }
                if let Some(rc) = &slots[idx_usize] {
                    return Rc::clone(rc);
                }
                let rc = match &self.functions[fid_usize].constants[idx_usize] {
                    Constant::String(s) => Rc::new(s.as_ref().clone()),
                    Constant::Num(_) => unreachable!("expected string constant"),
                };
                slots[idx_usize] = Some(Rc::clone(&rc));
                rc
            }
            ChunkRef::Script => {
                if self.script_string_cache.len() <= idx_usize {
                    self.script_string_cache.resize(idx_usize + 1, None);
                }
                if let Some(rc) = &self.script_string_cache[idx_usize] {
                    return Rc::clone(rc);
                }
                let rc = match &self
                    .active_script
                    .as_ref()
                    .expect("missing active script")
                    .constants[idx_usize]
                {
                    Constant::String(s) => Rc::new(s.as_ref().clone()),
                    Constant::Num(_) => unreachable!("expected string constant"),
                };
                self.script_string_cache[idx_usize] = Some(Rc::clone(&rc));
                rc
            }
        }
    }

    pub fn release_external_value(&mut self, val: Value) -> Result<(), RuntimeError> {
        self.release_value(val)
    }

    #[inline(always)]
    pub(crate) fn retain_value(&mut self, val: &Value) {
        if !val.needs_arc() {
            return;
        }
        match val {
            Value::Array(id)
            | Value::List(id)
            | Value::Map(id)
            | Value::Set(id)
            | Value::Json(id)
            | Value::Channel(id)
            | Value::Task(id)
            | Value::Instance(id)
            | Value::Closure(id)
            | Value::FfiCallback(id)
            | Value::Resource(id)
            | Value::Cell(id)
            | Value::Enum(id) => self.heap.retain_strong(*id),
            Value::Weak(Some(id)) => self.heap.retain_weak(*id),
            Value::SpanView(sv) => {
                if let Some(id) = sv.obj {
                    self.heap.retain_strong(id);
                }
            }
            Value::Struct(sv) => {
                for f in &sv.fields {
                    self.retain_value(f);
                }
            }
            _ => {}
        }
    }

    #[inline(always)]
    pub(crate) fn release_value(&mut self, val: Value) -> Result<(), RuntimeError> {
        if !val.needs_arc() {
            return Ok(());
        }
        match val {
            Value::Array(id)
            | Value::List(id)
            | Value::Map(id)
            | Value::Set(id)
            | Value::Json(id)
            | Value::Channel(id)
            | Value::Task(id)
            | Value::Instance(id)
            | Value::Closure(id)
            | Value::FfiCallback(id)
            | Value::Resource(id)
            | Value::Cell(id)
            | Value::Enum(id) => self.release_obj(id),
            Value::Weak(Some(id)) => {
                self.heap.release_weak(id);
                Ok(())
            }
            Value::SpanView(sv) => {
                if let Some(id) = sv.obj {
                    self.release_obj(id)
                } else {
                    Ok(())
                }
            }
            Value::Struct(sv) => {
                for f in sv.fields {
                    self.release_value(f)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    #[inline(always)]
    pub(crate) fn release_obj(&mut self, id: ObjId) -> Result<(), RuntimeError> {
        if self.heap.decrement_strong(id) != DecrementOutcome::Zero {
            return Ok(());
        }
        self.release_obj_zero(id)
    }

    #[cold]
    #[inline(never)]
    fn release_obj_zero(&mut self, id: ObjId) -> Result<(), RuntimeError> {
        let mut queue = std::mem::take(&mut self.release_queue_scratch);
        queue.clear();
        let res = (|| -> Result<(), RuntimeError> {
            self.release_zero_obj(id, &mut queue)?;
            while let Some(cur) = queue.pop() {
                if self.heap.decrement_strong(cur) == DecrementOutcome::Zero {
                    self.release_zero_obj(cur, &mut queue)?;
                }
            }
            Ok(())
        })();
        queue.clear();
        if queue.capacity() >= self.release_queue_scratch.capacity() {
            self.release_queue_scratch = queue;
        }
        res
    }

    fn release_zero_obj(
        &mut self,
        cur: ObjId,
        queue: &mut Vec<ObjId>,
    ) -> Result<(), RuntimeError> {
        self.heap.mark_finalizing(cur);
        if let Some(cid) = self.heap.instance_class_id_opt(cur) {
            if !self.heap.is_finalized(cur) {
                let dtor_chain = self.classes[cid as usize].dtor_chain.clone();
                if !dtor_chain.is_empty() {
                    self.heap.mark_finalized(cur);
                    self.run_destructor_chain(cur, dtor_chain)?;
                    if self.heap.strong_count(cur) > 0 {
                        self.heap.resurrect(cur);
                        return Ok(());
                    }
                }
            }
        }

        let mut old_obj = self.heap.take_dead_payload(cur);
        self.heap.try_reclaim_slot(cur);
        if let HeapObject::FfiCallback(ref cb) = old_obj {
            if !cb.disposed {
                self.ffi.free_pinned_callback(cb.handle_id);
            }
        }
        if let HeapObject::Resource(ref mut res) = old_obj {
            res.dispose();
        }

        let mut strong_children = std::mem::take(&mut self.release_strong_scratch);
        let mut weak_children = std::mem::take(&mut self.release_weak_scratch);
        strong_children.clear();
        weak_children.clear();
        collect_all_refs_from_obj(old_obj, &mut strong_children, &mut weak_children);
        for wid in weak_children.drain(..) {
            self.heap.release_weak(wid);
        }
        queue.extend(strong_children.drain(..));
        if strong_children.capacity() >= self.release_strong_scratch.capacity() {
            self.release_strong_scratch = strong_children;
        }
        if weak_children.capacity() >= self.release_weak_scratch.capacity() {
            self.release_weak_scratch = weak_children;
        }
        Ok(())
    }

    pub(super) fn run_destructor_chain(
        &mut self,
        id: ObjId,
        dtor_chain: Vec<u16>,
    ) -> Result<(), RuntimeError> {
        self.finalizer_depth += 1;
        for fid in dtor_chain {
            let stop_depth = self.frames.len();
            self.heap.retain_strong(id);
            self.stack.push(Value::Instance(id));
            if let Err(err) = self.enter_frame(ChunkRef::Func(fid), 1, None) {
                self.finalizer_depth -= 1;
                return Err(err);
            }
            match self.execute_until(stop_depth) {
                Ok(ret_val) => {
                    if let Err(err) = self.release_value(ret_val) {
                        self.finalizer_depth -= 1;
                        return Err(err);
                    }
                }
                Err(err) => {
                    self.finalizer_depth -= 1;
                    return Err(err);
                }
            }
        }
        self.finalizer_depth -= 1;
        Ok(())
    }

    pub(crate) fn collect_cycles(&mut self) -> Result<usize, RuntimeError> {
        let garbage = self.heap.find_garbage_cycles();
        if garbage.is_empty() {
            return Ok(0);
        }

        let mut garbage_set: HashSet<ObjId> = garbage.iter().copied().collect();
        let mut pre_dtor_rc: HashMap<ObjId, u32> = HashMap::with_capacity(garbage.len());
        let mut dtors_to_run: Vec<(ObjId, Vec<u16>)> = Vec::new();

        for &id in &garbage {
            pre_dtor_rc.insert(id, self.heap.strong_count(id));
            self.heap.mark_finalizing(id);
            if let Some(cid) = self.heap.instance_class_id_opt(id) {
                if !self.heap.is_finalized(id) {
                    let dtor_chain = self.classes[cid as usize].dtor_chain.clone();
                    if !dtor_chain.is_empty() {
                        self.heap.mark_finalized(id);
                        dtors_to_run.push((id, dtor_chain));
                    }
                }
            }
        }

        for (id, dtor_chain) in dtors_to_run {
            self.run_destructor_chain(id, dtor_chain)?;
        }

        // Check if any destructor resurrected objects out of the garbage cycle.
        let mut res_queue: VecDeque<ObjId> = VecDeque::new();
        for &id in &garbage {
            if let Some(&prev_rc) = pre_dtor_rc.get(&id) {
                if self.heap.strong_count(id) > prev_rc && garbage_set.remove(&id) {
                    res_queue.push_back(id);
                }
            }
        }
        while let Some(id) = res_queue.pop_front() {
            self.heap.resurrect(id);
            let mut children = Vec::new();
            self.heap.collect_strong_children(id, &mut children);
            for cid in children {
                if garbage_set.remove(&cid) {
                    res_queue.push_back(cid);
                }
            }
        }

        let mut detached = Vec::with_capacity(garbage_set.len());
        for &id in &garbage {
            if garbage_set.contains(&id) {
                detached.push(self.heap.take_dead_payload(id));
            }
        }

        let collected = detached.len();
        self.heap.add_cycles_collected(collected);

        let mut strong_refs = Vec::new();
        let mut weak_refs = Vec::new();
        for mut obj in detached {
            if let HeapObject::FfiCallback(ref cb) = obj {
                if !cb.disposed {
                    self.ffi.free_pinned_callback(cb.handle_id);
                }
            }
            if let HeapObject::Resource(ref mut res) = obj {
                res.dispose();
            }
            collect_all_refs_from_obj(obj, &mut strong_refs, &mut weak_refs);
        }

        for wid in weak_refs {
            self.heap.release_weak(wid);
        }
        for cid in strong_refs {
            if !garbage_set.contains(&cid) {
                self.release_obj(cid)?;
            }
        }
        for id in garbage_set {
            self.heap.try_reclaim_slot(id);
        }

        Ok(collected)
    }

    pub(super) fn truncate_stack(&mut self, target_len: usize) -> Result<(), RuntimeError> {
        while self.stack.len() > target_len {
            let val = self.stack.pop().unwrap();
            self.release_value(val)?;
        }
        Ok(())
    }

    pub(super) fn pop_frames_to(&mut self, target_frame_len: usize) -> Result<(), RuntimeError> {
        while self.frames.len() > target_frame_len {
            let frame = self.frames.pop().unwrap();
            if self.profiling_enabled {
                let cur_fiber = self.current_fiber;
                if let Some(p) = &mut self.profiler {
                    p.exit_frame(cur_fiber);
                }
            }
            if let Some(cid) = frame.closure {
                self.release_obj(cid)?;
            }
            self.truncate_stack(frame.base_slot)?;
        }
        Ok(())
    }

    pub(super) fn default_tag_value(&self, tag: DefaultTag) -> Value {
        default_tag_val(&self.classes, tag)
    }

    pub(super) fn default_struct_value(&self, cid: u16) -> Value {
        Value::Struct(Box::new(StructVal {
            class_id: cid,
            fields: build_default_fields(&self.classes, cid),
        }))
    }

    #[inline(always)]
    pub(super) fn get_chunk_views(
        &self,
        chunk_ref: ChunkRef,
    ) -> (*const OpCode, usize, *const Constant) {
        let chunk = self.get_chunk(chunk_ref);
        (chunk.code.as_ptr(), chunk.code.len(), chunk.constants.as_ptr())
    }

    #[inline(always)]
    pub(super) fn get_chunk(&self, cref: ChunkRef) -> &FunctionChunk {
        match cref {
            ChunkRef::Func(id) => &self.functions[id as usize],
            ChunkRef::Script => self.active_script.as_ref().expect("active script"),
        }
    }

    pub(crate) fn enter_frame(
        &mut self,
        cref: ChunkRef,
        arity: u8,
        closure: Option<ObjId>,
    ) -> Result<(), RuntimeError> {
        if self.frames.len() >= MAX_FRAMES {
            if let Some(cid) = closure {
                let _ = self.release_obj(cid);
            }
            return Err(self.runtime_error("call stack overflow"));
        }
        let local_count = self.get_chunk(cref).local_count as usize;
        let base_slot = self.stack.len() - arity as usize;
        let extra = local_count.saturating_sub(arity as usize);
        if extra > 0 {
            self.stack.resize(self.stack.len() + extra, Value::Null);
        }
        self.frames.push(CallFrame {
            chunk: cref,
            ip: 0,
            base_slot,
            closure,
        });
        if self.profiling_enabled {
            let cur_fiber = self.current_fiber;
            let name = self.get_chunk(cref).name.clone();
            if let Some(p) = &mut self.profiler {
                p.enter_frame(cur_fiber, cref, &name);
            }
        }
        Ok(())
    }

    pub(crate) fn runtime_error(&self, message: impl Into<String>) -> RuntimeError {
        let mut trace = Vec::new();
        for frame in self.frames.iter().rev() {
            let chunk = self.get_chunk(frame.chunk);
            let line = frame
                .ip
                .checked_sub(1)
                .and_then(|idx| chunk.lines.get(idx).copied())
                .unwrap_or(0);
            if line > 0 {
                trace.push(format!("{} (line {})", chunk.name, line));
            } else {
                trace.push(chunk.name.clone());
            }
        }
        RuntimeError {
            message: message.into(),
            trace,
        }
    }

    pub(crate) fn throw_exception(
        &mut self,
        message: impl Into<String>,
        stop_depth: usize,
    ) -> Result<(), RuntimeError> {
        let id = self.heap.alloc(HeapObject::Instance(Instance {
            class_id: self.exception_class_id,
            fields: vec![Value::String(Rc::new(message.into()))],
        }));
        self.throw_value(Value::Instance(id), stop_depth)
    }

    pub(crate) fn throw_ffi_exception(
        &mut self,
        message: impl Into<String>,
        stop_depth: usize,
    ) -> Result<(), RuntimeError> {
        let id = self.heap.alloc(HeapObject::Instance(Instance {
            class_id: self.ffi_exception_class_id,
            fields: vec![Value::String(Rc::new(message.into()))],
        }));
        self.throw_value(Value::Instance(id), stop_depth)
    }

    pub(crate) fn record_ffi_callback_error(&mut self, message: String) {
        if self.pending_callback_exception.is_none() {
            let id = self.heap.alloc(HeapObject::Instance(Instance {
                class_id: self.ffi_exception_class_id,
                fields: vec![Value::String(Rc::new(message))],
            }));
            self.pending_callback_exception = Some(Value::Instance(id));
        }
    }

    pub(crate) fn invoke_ffi_callback(
        &mut self,
        closure_obj: ObjId,
        args: Vec<Value>,
    ) -> Result<Value, RuntimeError> {
        let func_id = self.heap.get_closure(closure_obj).func_id;
        let argc = (args.len() + 1) as u8;
        let stop_depth = self.frames.len();
        let saved_stack_len = self.stack.len();
        self.heap.retain_strong(closure_obj);
        self.heap.retain_strong(closure_obj);
        self.stack.push(Value::Closure(closure_obj));
        for v in args {
            self.stack.push(v);
        }
        self.callback_depth += 1;
        let res = match self.enter_frame(ChunkRef::Func(func_id), argc, Some(closure_obj)) {
            Ok(()) => self.execute_until(stop_depth),
            Err(err) => Err(err),
        };
        self.callback_depth -= 1;
        if let Err(ref err) = res {
            while self.handlers.last().is_some_and(|h| h.frame_idx >= stop_depth) {
                self.handlers.pop();
            }
            let _ = self.pop_frames_to(stop_depth);
            let _ = self.truncate_stack(saved_stack_len);
            if self.pending_callback_exception.is_none() {
                self.record_ffi_callback_error(err.message.clone());
            }
        }
        res
    }

    pub(crate) fn dispose_ffi_callback_obj(&mut self, id: ObjId) {
        let cb = self.heap.get_ffi_callback_mut(id);
        if !cb.disposed {
            cb.disposed = true;
            let hid = cb.handle_id;
            cb.code_ptr = 0;
            self.ffi.free_pinned_callback(hid);
        }
    }

    pub(crate) fn throw_value(&mut self, exc: Value, stop_depth: usize) -> Result<(), RuntimeError> {
        if self
            .handlers
            .last()
            .is_some_and(|h| h.frame_idx >= stop_depth)
        {
            let h = self.handlers.pop().unwrap();
            self.pop_frames_to(h.frame_idx + 1)?;
            self.truncate_stack(h.stack_len)?;
            self.stack.push(exc);
            self.frames[h.frame_idx].ip = h.catch_pc;
            Ok(())
        } else if self.callback_depth > 0 && stop_depth > 0 {
            let msg = match &exc {
                Value::Instance(id) => match self.heap.get_instance(*id).fields.first() {
                    Some(Value::String(s)) => s.as_ref().clone(),
                    _ => "uncaught callback exception".to_string(),
                },
                _ => "uncaught callback exception".to_string(),
            };
            let err = self.runtime_error(msg);
            if self.pending_callback_exception.is_none() {
                self.pending_callback_exception = Some(exc);
            } else {
                let _ = self.release_value(exc);
            }
            Err(err)
        } else if self.current_fiber != 0 && stop_depth == 0 {
            let fid = self.current_fiber;
            self.pop_frames_to(0)?;
            self.complete_current_fiber(fid, TaskStatus::Failed(exc))?;
            self.schedule_next(stop_depth)
        } else {
            let msg = match &exc {
                Value::Instance(id) => match self.heap.get_instance(*id).fields.first() {
                    Some(Value::String(s)) => s.as_ref().clone(),
                    _ => "uncaught exception".to_string(),
                },
                _ => "uncaught exception".to_string(),
            };
            let err = self.runtime_error(msg);
            let _ = self.release_value(exc);
            Err(err)
        }
    }

    #[inline(always)]
    pub(crate) fn pop(&mut self) -> Result<Value, RuntimeError> {
        self.stack
            .pop()
            .ok_or_else(|| self.runtime_error("internal VM error: stack underflow"))
    }

    #[inline(always)]
    pub(crate) fn pop_i32(&mut self) -> Result<i32, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Int(v) => Ok(v),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error("internal VM error: expected int"))
            }
        }
    }

    pub(crate) fn pop_i64(&mut self) -> Result<i64, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Long(v) => Ok(v),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error("internal VM error: expected long"))
            }
        }
    }

    pub(crate) fn pop_nint(&mut self, ctx: &str) -> Result<isize, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::NInt(v) => Ok(v),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error(format!("expected nint in {}", ctx)))
            }
        }
    }

    pub(crate) fn pop_f32(&mut self) -> Result<f32, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Float(v) => Ok(v),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error("internal VM error: expected float"))
            }
        }
    }

    #[inline(always)]
    pub(crate) fn pop_f64(&mut self) -> Result<f64, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Double(v) => Ok(v),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error("internal VM error: expected double"))
            }
        }
    }

    pub(crate) fn pop_num(&mut self, expected: NumKind) -> Result<NumVal, RuntimeError> {
        let val = self.pop()?;
        if let Some(nv) = val.to_num_val() {
            if nv.num_kind() == expected {
                return Ok(nv);
            }
        }
        let _ = self.release_value(val);
        Err(self.runtime_error(format!("internal VM error: expected {}", expected.name())))
    }

    #[inline(always)]
    pub(crate) fn pop_bool(&mut self) -> Result<bool, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Bool(b) => Ok(b),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error("internal VM error: expected bool"))
            }
        }
    }

    pub(crate) fn pop_string(&mut self, ctx: &str) -> Result<Rc<String>, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::String(s) => Ok(s),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error(format!("expected string in {}", ctx)))
            }
        }
    }

    pub(crate) fn pop_cell(&mut self, ctx: &str) -> Result<ObjId, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::Cell(id) => Ok(id),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error(format!("expected cell in {}", ctx)))
            }
        }
    }

    pub(crate) fn pop_span(&mut self, ctx: &str) -> Result<SpanVal, RuntimeError> {
        let val = self.pop()?;
        match val {
            Value::SpanView(sv) => Ok(*sv),
            other => {
                let _ = self.release_value(other);
                Err(self.runtime_error(format!("expected Span in {}", ctx)))
            }
        }
    }

    pub(crate) fn pop_byte_slice(
        &mut self,
        ctx: &str,
    ) -> Result<Result<Vec<u8>, String>, RuntimeError> {
        let arr = self.pop()?;
        match arr {
            Value::Null => Ok(Err(format!("null reference exception in {}", ctx))),
            Value::Array(id) => {
                let len = self.heap.array_len(id);
                let mut out = Vec::with_capacity(len);
                for i in 0..len {
                    match self.heap.array_get(id, i) {
                        Value::Byte(b) => out.push(b),
                        other => {
                            self.release_obj(id)?;
                            return Err(self.runtime_error(format!(
                                "expected byte[] element in {}, found {:?}",
                                ctx, other
                            )));
                        }
                    }
                }
                self.release_obj(id)?;
                Ok(Ok(out))
            }
            Value::SpanView(sv) => {
                let mut out = Vec::with_capacity(sv.len as usize);
                if sv.len > 0 {
                    let oid = sv.obj.expect("non-empty span has array");
                    let start = sv.start as usize;
                    let len = sv.len as usize;
                    for i in 0..len {
                        match self.heap.array_get(oid, start + i) {
                            Value::Byte(b) => out.push(b),
                            other => {
                                self.release_obj(oid)?;
                                return Err(self.runtime_error(format!(
                                    "expected byte span element in {}, found {:?}",
                                    ctx, other
                                )));
                            }
                        }
                    }
                }
                if let Some(oid) = sv.obj {
                    self.release_obj(oid)?;
                }
                Ok(Ok(out))
            }
            other => {
                self.release_value(other)?;
                Err(self.runtime_error(format!(
                    "expected byte[] or ReadOnlySpan<byte> in {}",
                    ctx
                )))
            }
        }
    }

    pub(crate) fn alloc_string_array(&mut self, items: Vec<String>) -> Value {
        let elems: Vec<Value> = items
            .into_iter()
            .map(|s| Value::String(Rc::new(s)))
            .collect();
        let id = self.heap.alloc(HeapObject::Array(elems));
        Value::Array(id)
    }

    pub(crate) fn alloc_bytes_array(&mut self, bytes: Vec<u8>) -> Value {
        let elems: Vec<Value> = bytes.into_iter().map(Value::Byte).collect();
        let id = self.heap.alloc(HeapObject::Array(elems));
        Value::Array(id)
    }

    pub(crate) fn throw_permission_denied(
        &mut self,
        perm: Permission,
        detail: impl Into<String>,
        stop_depth: usize,
    ) -> Result<(), RuntimeError> {
        let msg = format!("permission '{}' denied: {}", perm.id(), detail.into());
        let id = self.heap.alloc(HeapObject::Instance(Instance {
            class_id: self.permission_denied_class_id,
            fields: vec![
                Value::String(Rc::new(msg)),
                Value::String(Rc::new(perm.id().to_string())),
            ],
        }));
        self.throw_value(Value::Instance(id), stop_depth)
    }

}
