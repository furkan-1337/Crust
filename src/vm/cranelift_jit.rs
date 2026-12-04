use std::collections::{BTreeSet, VecDeque};

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{self, AbiParam, Block, BlockArg, InstBuilder, MemFlagsData, types};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module};

use crate::bytecode::{ClassMeta, Constant, FunctionChunk, OpCode};
use crate::heap::{HeapObject, ObjId};
use crate::types::{NumKind, NumVal};
use crate::value::{DefaultTag, Instance, Value};

use super::{build_default_fields, lookup_iface_func, ChunkRef, Vm, AUTO_CYCLE_THRESHOLD, MAX_FRAMES};

pub const NULL_OBJ: i32 = -1;
pub const JIT_CALL_THRESHOLD: u32 = 32;
pub const JIT_BACK_EDGE_THRESHOLD: u32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum JitType {
    I32 = 0,
    I64 = 1,
    F64 = 2,
    Bool = 3,
    ObjRef = 4,
    Void = 5,
}

impl JitType {
    #[inline]
    pub fn to_clif(self) -> ir::Type {
        match self {
            JitType::I32 | JitType::ObjRef => types::I32,
            JitType::I64 => types::I64,
            JitType::F64 => types::F64,
            JitType::Bool => types::I8,
            JitType::Void => types::I8,
        }
    }

    #[inline]
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(JitType::I32),
            1 => Some(JitType::I64),
            2 => Some(JitType::F64),
            3 => Some(JitType::Bool),
            4 => Some(JitType::ObjRef),
            5 => Some(JitType::Void),
            _ => None,
        }
    }

    #[inline]
    pub fn from_value(v: &Value) -> Option<Self> {
        match v {
            Value::Int(_) => Some(JitType::I32),
            Value::Long(_) => Some(JitType::I64),
            Value::Double(_) => Some(JitType::F64),
            Value::Bool(_) => Some(JitType::Bool),
            Value::Array(_) | Value::Instance(_) | Value::Null => Some(JitType::ObjRef),
            _ => None,
        }
    }

    #[inline]
    pub fn encode_to_u64(v: &Value) -> Option<u64> {
        match v {
            Value::Int(x) => Some(*x as u32 as u64),
            Value::Long(x) => Some(*x as u64),
            Value::Double(x) => Some(x.to_bits()),
            Value::Bool(b) => Some(u64::from(*b)),
            Value::Array(id) | Value::Instance(id) => Some(id.0 as i32 as u32 as u64),
            Value::Null => Some(NULL_OBJ as u32 as u64),
            _ => None,
        }
    }
}

#[repr(C)]
pub struct JitContext {
    pub has_error: u8,
    pub error_kind: u8,
    pub _pad: [u8; 2],
    pub call_depth: u32,
    pub vm: *mut Vm,
    pub error_msg: Option<String>,
}

const _: () = assert!(std::mem::offset_of!(JitContext, has_error) == 0);
const _: () = assert!(std::mem::offset_of!(JitContext, call_depth) == 4);

impl JitContext {
    #[inline]
    pub fn new(vm: *mut Vm, initial_depth: u32) -> Self {
        Self {
            has_error: 0,
            error_kind: 0,
            _pad: [0; 2],
            call_depth: initial_depth,
            vm,
            error_msg: None,
        }
    }

    #[inline]
    pub fn set_throw(&mut self, msg: String) {
        self.has_error = 1;
        self.error_kind = 1;
        self.error_msg = Some(msg);
    }

    #[inline]
    pub fn set_runtime_err(&mut self, msg: String) {
        self.has_error = 1;
        self.error_kind = 2;
        self.error_msg = Some(msg);
    }
}

pub type JitEntryFn = unsafe extern "C" fn(*mut JitContext, *const u64, *mut u64);
pub type DirectObjF64Fn = unsafe extern "C" fn(*mut JitContext, i32) -> f64;

#[derive(Clone, Copy)]
pub struct CompiledJitFunc {
    pub trampoline: JitEntryFn,
    pub direct_ptr: *const u8,
    pub arity: usize,
    pub ret_type: JitType,
}

#[derive(Clone)]
pub struct JitCompiledSlot {
    pub func: CompiledJitFunc,
    pub param_types: Vec<JitType>,
}

struct HelperIds {
    retain_obj: FuncId,
    release_obj: FuncId,
    new_array: FuncId,
    new_instance: FuncId,
    make_array_objs: FuncId,
    array_len: FuncId,
    array_get_bool: FuncId,
    array_set_bool: FuncId,
    array_get_obj: FuncId,
    get_field_f64: FuncId,
    sub_fields_f64: FuncId,
    add_field_f64: FuncId,
    call_vm_func: FuncId,
    call_iface_f64_1: FuncId,
    stack_overflow: FuncId,
}

pub struct CraneliftJit {
    module: JITModule,
    ctx: cranelift_codegen::Context,
    fb_ctx: FunctionBuilderContext,
    helpers: HelperIds,
    pub slots: Vec<Option<JitCompiledSlot>>,
    pub compiled_count: usize,
    unique_seq: u32,
}

unsafe extern "C" fn jit_retain_obj(ctx: *mut JitContext, obj: i32) {
    if obj != NULL_OBJ {
        let vm = unsafe { &mut *(*ctx).vm };
        vm.heap.retain_strong(ObjId(obj as u32));
    }
}

unsafe extern "C" fn jit_release_obj(ctx: *mut JitContext, obj: i32) {
    if obj == NULL_OBJ {
        return;
    }
    let ctx_ref = unsafe { &mut *ctx };
    let prev_err = ctx_ref.has_error;
    let res = {
        let vm = unsafe { &mut *ctx_ref.vm };
        vm.release_obj(ObjId(obj as u32))
    };
    if let Err(err) = res {
        if prev_err == 0 {
            ctx_ref.set_runtime_err(err.message);
        }
    }
}

unsafe extern "C" fn jit_new_array(ctx: *mut JitContext, size: i32, tag: u32) -> i32 {
    let ctx_ref = unsafe { &mut *ctx };
    if size < 0 {
        ctx_ref.set_throw(format!("negative array size: {}", size));
        return NULL_OBJ;
    }
    let Some(dtag) = DefaultTag::from_u8(tag as u8) else {
        ctx_ref.set_runtime_err("invalid array element tag".to_string());
        return NULL_OBJ;
    };
    if matches!(dtag, DefaultTag::Struct(_)) {
        ctx_ref.set_runtime_err("unsupported struct array in JIT".to_string());
        return NULL_OBJ;
    }
    let vm = unsafe { &mut *ctx_ref.vm };
    if vm.finalizer_depth == 0 && vm.heap.possible_roots_len() >= AUTO_CYCLE_THRESHOLD {
        if let Err(err) = vm.collect_cycles() {
            ctx_ref.set_runtime_err(err.message);
            return NULL_OBJ;
        }
    }
    let elems = vec![dtag.default_primitive_or_null(); size as usize];
    let id = vm.heap.alloc(HeapObject::Array(elems));
    id.0 as i32
}

unsafe extern "C" fn jit_new_instance(ctx: *mut JitContext, cid: u32) -> i32 {
    let vm = unsafe { &mut *(*ctx).vm };
    let fields = build_default_fields(&vm.classes, cid as u16);
    let id = vm.heap.alloc(HeapObject::Instance(Instance {
        class_id: cid as u16,
        fields,
    }));
    id.0 as i32
}

unsafe extern "C" fn jit_make_array_objs(ctx: *mut JitContext, ptr: *const i32, count: u32) -> i32 {
    let vm = unsafe { &mut *(*ctx).vm };
    let slice = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
    let mut elems = Vec::with_capacity(slice.len());
    for &raw_id in slice {
        if raw_id == NULL_OBJ {
            elems.push(Value::Null);
        } else {
            elems.push(vm.heap.value_for_obj_id(ObjId(raw_id as u32)));
        }
    }
    let id = vm.heap.alloc(HeapObject::Array(elems));
    id.0 as i32
}

unsafe extern "C" fn jit_array_len(ctx: *mut JitContext, obj: i32) -> i32 {
    let ctx_ref = unsafe { &mut *ctx };
    if obj == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on array Length".to_string());
        return 0;
    }
    let vm = unsafe { &*ctx_ref.vm };
    vm.heap.array_len(ObjId(obj as u32)) as i32
}

unsafe extern "C" fn jit_array_get_bool(ctx: *mut JitContext, arr: i32, idx: i32) -> i32 {
    let ctx_ref = unsafe { &mut *ctx };
    if arr == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on array index".to_string());
        return 0;
    }
    let vm = unsafe { &*ctx_ref.vm };
    let elems = vm.heap.get_array(ObjId(arr as u32));
    if idx < 0 || idx as usize >= elems.len() {
        ctx_ref.set_throw(format!(
            "array index {} out of bounds (length {})",
            idx,
            elems.len()
        ));
        return 0;
    }
    match unsafe { elems.get_unchecked(idx as usize) } {
        Value::Bool(b) => i32::from(*b),
        _ => {
            ctx_ref.set_runtime_err("internal VM error: expected bool array element".to_string());
            0
        }
    }
}

unsafe extern "C" fn jit_array_set_bool(ctx: *mut JitContext, arr: i32, idx: i32, bval: i32) {
    let ctx_ref = unsafe { &mut *ctx };
    if arr == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on array write".to_string());
        return;
    }
    let vm = unsafe { &mut *ctx_ref.vm };
    let elems = vm.heap.get_array_mut(ObjId(arr as u32));
    let len = elems.len();
    if idx < 0 || idx as usize >= len {
        ctx_ref.set_throw(format!("array index {} out of bounds (length {})", idx, len));
        return;
    }
    let slot = unsafe { elems.get_unchecked_mut(idx as usize) };
    let b = Value::Bool(bval != 0);
    if slot.is_trivial_drop() {
        unsafe { std::ptr::write(slot, b) };
    } else {
        let old = std::mem::replace(slot, b);
        if let Err(err) = vm.release_value(old) {
            ctx_ref.set_runtime_err(err.message);
        }
    }
}

unsafe extern "C" fn jit_array_get_obj(ctx: *mut JitContext, arr: i32, idx: i32) -> i32 {
    let ctx_ref = unsafe { &mut *ctx };
    if arr == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on array index".to_string());
        return NULL_OBJ;
    }
    let vm = unsafe { &mut *ctx_ref.vm };
    let elems = vm.heap.get_array(ObjId(arr as u32));
    if idx < 0 || idx as usize >= elems.len() {
        ctx_ref.set_throw(format!(
            "array index {} out of bounds (length {})",
            idx,
            elems.len()
        ));
        return NULL_OBJ;
    }
    match unsafe { elems.get_unchecked(idx as usize) } {
        Value::Instance(id) | Value::Array(id) => {
            let oid = *id;
            vm.heap.retain_strong(oid);
            oid.0 as i32
        }
        Value::Null => NULL_OBJ,
        _ => {
            ctx_ref.set_runtime_err("internal VM error: expected object array element".to_string());
            NULL_OBJ
        }
    }
}

unsafe extern "C" fn jit_get_field_f64(ctx: *mut JitContext, obj: i32, fidx: u32) -> f64 {
    let ctx_ref = unsafe { &mut *ctx };
    if obj == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on field read".to_string());
        return 0.0;
    }
    let vm = unsafe { &*ctx_ref.vm };
    let inst = vm.heap.get_instance(ObjId(obj as u32));
    match inst.fields.get(fidx as usize) {
        Some(Value::Double(d)) => *d,
        _ => {
            ctx_ref.set_runtime_err("internal VM error: expected double field".to_string());
            0.0
        }
    }
}

unsafe extern "C" fn jit_sub_fields_f64(ctx: *mut JitContext, a: i32, b: i32, fidx: u32) -> f64 {
    let ctx_ref = unsafe { &mut *ctx };
    if a == NULL_OBJ || b == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on field read".to_string());
        return 0.0;
    }
    let vm = unsafe { &*ctx_ref.vm };
    let fa = match vm
        .heap
        .get_instance(ObjId(a as u32))
        .fields
        .get(fidx as usize)
    {
        Some(Value::Double(d)) => *d,
        _ => {
            ctx_ref.set_runtime_err("internal VM error: expected double field".to_string());
            return 0.0;
        }
    };
    let fb = match vm
        .heap
        .get_instance(ObjId(b as u32))
        .fields
        .get(fidx as usize)
    {
        Some(Value::Double(d)) => *d,
        _ => {
            ctx_ref.set_runtime_err("internal VM error: expected double field".to_string());
            return 0.0;
        }
    };
    fa - fb
}

unsafe extern "C" fn jit_add_field_f64(ctx: *mut JitContext, obj: i32, fidx: u32, delta: f64) {
    let ctx_ref = unsafe { &mut *ctx };
    if obj == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on field write".to_string());
        return;
    }
    let vm = unsafe { &mut *ctx_ref.vm };
    match vm.heap.instance_field_mut(ObjId(obj as u32), fidx as usize) {
        Value::Double(d) => *d += delta,
        _ => {
            ctx_ref.set_runtime_err("internal VM error: expected double field".to_string());
        }
    }
}

unsafe extern "C" fn jit_stack_overflow(ctx: *mut JitContext) {
    let ctx_ref = unsafe { &mut *ctx };
    ctx_ref.set_runtime_err("stack overflow: maximum call frame depth exceeded".to_string());
}

fn decode_u64_to_value(raw: u64, tag: JitType, vm: &Vm) -> Result<Value, String> {
    match tag {
        JitType::I32 => Ok(Value::Int(raw as i32)),
        JitType::I64 => Ok(Value::Long(raw as i64)),
        JitType::F64 => Ok(Value::Double(f64::from_bits(raw))),
        JitType::Bool => Ok(Value::Bool(raw != 0)),
        JitType::ObjRef => {
            let oid = raw as i32;
            if oid == NULL_OBJ {
                Ok(Value::Null)
            } else {
                Ok(vm.heap.value_for_obj_id(ObjId(oid as u32)))
            }
        }
        JitType::Void => Ok(Value::Null),
    }
}

unsafe extern "C" fn jit_call_vm_func(
    ctx: *mut JitContext,
    fid: u32,
    args_raw: *const u64,
    packed_tags: u64,
    arity: u32,
    ret_tag: u32,
    ret_out: *mut u64,
) {
    let ctx_ref = unsafe { &mut *ctx };
    if ctx_ref.call_depth >= MAX_FRAMES as u32 {
        ctx_ref.set_runtime_err("stack overflow: maximum call frame depth exceeded".to_string());
        // Caller-transferred ObjRef arguments must be released on overflow error.
        let vm = unsafe { &mut *ctx_ref.vm };
        let args_slice = unsafe { std::slice::from_raw_parts(args_raw, arity as usize) };
        for (idx, &raw) in args_slice.iter().enumerate() {
            let tag_bits = ((packed_tags >> (idx * 4)) & 0xF) as u8;
            if tag_bits == JitType::ObjRef as u8 {
                let oid = raw as i32;
                if oid != NULL_OBJ {
                    let _ = vm.release_obj(ObjId(oid as u32));
                }
            }
        }
        return;
    }

    let direct_slot = {
        let vm = unsafe { &mut *ctx_ref.vm };
        let fidx = fid as usize;
        let state = vm.jit_compiled_state.get(fidx).copied().unwrap_or(2);
        if state == 0 {
            let calls = vm.jit_call_counts.get_mut(fidx).map(|c| {
                *c += 1;
                *c
            });
            if calls.is_some_and(|c| c >= JIT_CALL_THRESHOLD) {
                let mut ptypes = Vec::with_capacity(arity as usize);
                let mut ok = true;
                for idx in 0..arity as usize {
                    let tag_bits = ((packed_tags >> (idx * 4)) & 0xF) as u8;
                    if let Some(t) = JitType::from_u8(tag_bits) {
                        ptypes.push(t);
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let _ = vm.try_compile_jit_with_types(fid as u16, &ptypes);
                }
            }
        }
        if vm.jit_compiled_state.get(fidx).copied().unwrap_or(2) == 1 {
            vm.cranelift_jit
                .as_ref()
                .and_then(|j| j.slots.get(fidx))
                .and_then(|s| s.as_ref())
                .and_then(|s| {
                    let tags_ok = s.param_types.len() == arity as usize
                        && s.param_types.iter().enumerate().all(|(idx, &pt)| {
                            ((packed_tags >> (idx * 4)) & 0xF) as u8 == pt as u8
                        });
                    if tags_ok {
                        Some(s.func)
                    } else {
                        None
                    }
                })
        } else {
            None
        }
    };

    if let Some(compiled) = direct_slot {
        ctx_ref.call_depth += 1;
        unsafe { (compiled.trampoline)(ctx, args_raw, ret_out) };
        ctx_ref.call_depth -= 1;
        if ctx_ref.has_error == 0 {
            let expected = JitType::from_u8(ret_tag as u8).unwrap_or(JitType::Void);
            if expected == JitType::Void && compiled.ret_type == JitType::ObjRef {
                let raw = unsafe { *ret_out } as i32;
                if raw != NULL_OBJ {
                    let vm = unsafe { &mut *ctx_ref.vm };
                    let _ = vm.release_obj(ObjId(raw as u32));
                }
            }
        }
        return;
    }

    let vm = unsafe { &mut *ctx_ref.vm };
    let args_slice = unsafe { std::slice::from_raw_parts(args_raw, arity as usize) };
    let stop_depth = vm.frames.len();
    let saved_stack_len = vm.stack.len();
    for (idx, &raw) in args_slice.iter().enumerate() {
        let tag_bits = ((packed_tags >> (idx * 4)) & 0xF) as u8;
        let Some(jty) = JitType::from_u8(tag_bits) else {
            let _ = vm.truncate_stack(saved_stack_len);
            ctx_ref.set_runtime_err("invalid JIT call argument tag".to_string());
            return;
        };
        match decode_u64_to_value(raw, jty, vm) {
            Ok(v) => vm.stack.push(v),
            Err(m) => {
                let _ = vm.truncate_stack(saved_stack_len);
                ctx_ref.set_runtime_err(m);
                return;
            }
        }
    }
    if let Err(err) = vm.enter_frame(ChunkRef::Func(fid as u16), arity as u8, None) {
        let _ = vm.truncate_stack(saved_stack_len);
        ctx_ref.set_runtime_err(err.message);
        return;
    }
    match vm.execute_until(stop_depth) {
        Ok(ret_val) => {
            let expected = JitType::from_u8(ret_tag as u8).unwrap_or(JitType::Void);
            if expected == JitType::Void {
                if let Err(err) = vm.release_value(ret_val) {
                    ctx_ref.set_runtime_err(err.message);
                }
                unsafe { *ret_out = 0 };
            } else {
                match JitType::encode_to_u64(&ret_val) {
                    Some(bits) => {
                        unsafe { *ret_out = bits };
                        std::mem::forget(ret_val);
                    }
                    None => {
                        let _ = vm.release_value(ret_val);
                        ctx_ref.set_runtime_err(
                            "unexpected return value type from VM call in JIT".to_string(),
                        );
                    }
                }
            }
        }
        Err(err) => {
            let _ = vm.pop_frames_to(stop_depth);
            let _ = vm.truncate_stack(saved_stack_len);
            ctx_ref.set_runtime_err(err.message);
        }
    }
}

unsafe extern "C" fn jit_call_iface_f64_1(
    ctx: *mut JitContext,
    caller_fid: u32,
    op_pc: u32,
    iface_id: u32,
    method_idx: u32,
    recv_obj: i32,
) -> f64 {
    let ctx_ref = unsafe { &mut *ctx };
    if recv_obj == NULL_OBJ {
        ctx_ref.set_throw("null reference exception on interface method call".to_string());
        return 0.0;
    }
    let oid = ObjId(recv_obj as u32);
    let direct_fn: Option<DirectObjF64Fn> = {
        let vm = unsafe { &mut *ctx_ref.vm };
        let cid = vm.heap.instance_class_id(oid);
        let type_key = 0x0001_0000 | (cid as u32);
        let target_fid = if let Some(cached) = vm
            .ic_slot_mut(ChunkRef::Func(caller_fid as u16), op_pc as usize)
            .lookup(type_key)
        {
            vm.ic_stats.hits += 1;
            cached
        } else {
            let resolved = lookup_iface_func(
                &vm.classes[cid as usize].iface_tables,
                iface_id as u16,
                method_idx as u16,
            );
            let Some(resolved) = resolved else {
                let _ = vm.release_obj(oid);
                ctx_ref.set_runtime_err("interface method not implemented".to_string());
                return 0.0;
            };
            let ic = vm.ic_slot_mut(ChunkRef::Func(caller_fid as u16), op_pc as usize);
            if ic.megamorphic {
                vm.ic_stats.megamorphic_fallbacks += 1;
            } else {
                ic.insert(type_key, resolved);
                vm.ic_stats.misses += 1;
            }
            resolved
        };

        let tfid = target_fid as usize;
        if vm.jit_compiled_state.get(tfid).copied().unwrap_or(2) == 0 {
            let _ = vm.try_compile_jit_with_types(target_fid, &[JitType::ObjRef]);
        }
        let compiled_direct = if vm.jit_compiled_state.get(tfid).copied().unwrap_or(2) == 1 {
            vm.cranelift_jit
                .as_ref()
                .and_then(|j| j.slots.get(tfid))
                .and_then(|s| s.as_ref())
                .and_then(|s| {
                    if s.param_types.as_slice() == [JitType::ObjRef]
                        && s.func.ret_type == JitType::F64
                    {
                        Some(unsafe { std::mem::transmute::<*const u8, DirectObjF64Fn>(s.func.direct_ptr) })
                    } else {
                        None
                    }
                })
        } else {
            None
        };

        if let Some(dfn) = compiled_direct {
            Some(dfn)
        } else {
            // Fallback to VM interpreter for this target.
            let stop_depth = vm.frames.len();
            let saved_stack_len = vm.stack.len();
            vm.stack.push(Value::Instance(oid));
            if let Err(err) = vm.enter_frame(ChunkRef::Func(target_fid), 1, None) {
                let _ = vm.truncate_stack(saved_stack_len);
                ctx_ref.set_runtime_err(err.message);
                return 0.0;
            }
            return match vm.execute_until(stop_depth) {
                Ok(Value::Double(d)) => d,
                Ok(other) => {
                    let _ = vm.release_value(other);
                    ctx_ref.set_runtime_err("expected double return from interface call".to_string());
                    0.0
                }
                Err(err) => {
                    let _ = vm.pop_frames_to(stop_depth);
                    let _ = vm.truncate_stack(saved_stack_len);
                    ctx_ref.set_runtime_err(err.message);
                    0.0
                }
            };
        }
    };

    if let Some(dfn) = direct_fn {
        if ctx_ref.call_depth >= MAX_FRAMES as u32 {
            let vm = unsafe { &mut *ctx_ref.vm };
            let _ = vm.release_obj(oid);
            ctx_ref.set_runtime_err("stack overflow: maximum call frame depth exceeded".to_string());
            return 0.0;
        }
        ctx_ref.call_depth += 1;
        let res = unsafe { dfn(ctx, recv_obj) };
        ctx_ref.call_depth -= 1;
        return res;
    }
    0.0
}

fn declare_c_helper(
    module: &mut JITModule,
    name: &str,
    params: &[ir::Type],
    ret: Option<ir::Type>,
) -> Result<FuncId, String> {
    let mut sig = module.make_signature();
    sig.call_conv = module.isa().default_call_conv();
    for &p in params {
        sig.params.push(AbiParam::new(p));
    }
    if let Some(r) = ret {
        sig.returns.push(AbiParam::new(r));
    }
    module
        .declare_function(name, Linkage::Import, &sig)
        .map_err(|e| format!("failed to declare JIT helper {}: {}", name, e))
}

impl CraneliftJit {
    pub fn new(func_count: usize) -> Result<Self, String> {
        let mut flag_builder = settings::builder();
        flag_builder
            .set("use_colocated_libcalls", "false")
            .map_err(|e| e.to_string())?;
        flag_builder
            .set("is_pic", "false")
            .map_err(|e| e.to_string())?;
        flag_builder
            .set("opt_level", "speed")
            .map_err(|e| e.to_string())?;

        let isa_builder = cranelift_native::builder()
            .map_err(|m| format!("host machine unsupported by Cranelift JIT: {}", m))?;
        let isa = isa_builder
            .finish(settings::Flags::new(flag_builder))
            .map_err(|e| format!("Cranelift ISA error: {}", e))?;

        let mut jit_builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
        jit_builder.symbol("crust_jit_retain_obj", jit_retain_obj as *const u8);
        jit_builder.symbol("crust_jit_release_obj", jit_release_obj as *const u8);
        jit_builder.symbol("crust_jit_new_array", jit_new_array as *const u8);
        jit_builder.symbol("crust_jit_new_instance", jit_new_instance as *const u8);
        jit_builder.symbol("crust_jit_make_array_objs", jit_make_array_objs as *const u8);
        jit_builder.symbol("crust_jit_array_len", jit_array_len as *const u8);
        jit_builder.symbol("crust_jit_array_get_bool", jit_array_get_bool as *const u8);
        jit_builder.symbol("crust_jit_array_set_bool", jit_array_set_bool as *const u8);
        jit_builder.symbol("crust_jit_array_get_obj", jit_array_get_obj as *const u8);
        jit_builder.symbol("crust_jit_get_field_f64", jit_get_field_f64 as *const u8);
        jit_builder.symbol("crust_jit_sub_fields_f64", jit_sub_fields_f64 as *const u8);
        jit_builder.symbol("crust_jit_add_field_f64", jit_add_field_f64 as *const u8);
        jit_builder.symbol("crust_jit_call_vm_func", jit_call_vm_func as *const u8);
        jit_builder.symbol("crust_jit_call_iface_f64_1", jit_call_iface_f64_1 as *const u8);
        jit_builder.symbol("crust_jit_stack_overflow", jit_stack_overflow as *const u8);

        let mut module = JITModule::new(jit_builder);
        let target_cfg = module.target_config();
    let ptr_ty = target_cfg.pointer_type();
        let helpers = HelperIds {
            retain_obj: declare_c_helper(&mut module, "crust_jit_retain_obj", &[ptr_ty, types::I32], None)?,
            release_obj: declare_c_helper(&mut module, "crust_jit_release_obj", &[ptr_ty, types::I32], None)?,
            new_array: declare_c_helper(&mut module, "crust_jit_new_array", &[ptr_ty, types::I32, types::I32], Some(types::I32))?,
            new_instance: declare_c_helper(&mut module, "crust_jit_new_instance", &[ptr_ty, types::I32], Some(types::I32))?,
            make_array_objs: declare_c_helper(&mut module, "crust_jit_make_array_objs", &[ptr_ty, ptr_ty, types::I32], Some(types::I32))?,
            array_len: declare_c_helper(&mut module, "crust_jit_array_len", &[ptr_ty, types::I32], Some(types::I32))?,
            array_get_bool: declare_c_helper(&mut module, "crust_jit_array_get_bool", &[ptr_ty, types::I32, types::I32], Some(types::I32))?,
            array_set_bool: declare_c_helper(&mut module, "crust_jit_array_set_bool", &[ptr_ty, types::I32, types::I32, types::I32], None)?,
            array_get_obj: declare_c_helper(&mut module, "crust_jit_array_get_obj", &[ptr_ty, types::I32, types::I32], Some(types::I32))?,
            get_field_f64: declare_c_helper(&mut module, "crust_jit_get_field_f64", &[ptr_ty, types::I32, types::I32], Some(types::F64))?,
            sub_fields_f64: declare_c_helper(&mut module, "crust_jit_sub_fields_f64", &[ptr_ty, types::I32, types::I32, types::I32], Some(types::F64))?,
            add_field_f64: declare_c_helper(&mut module, "crust_jit_add_field_f64", &[ptr_ty, types::I32, types::I32, types::F64], None)?,
            call_vm_func: declare_c_helper(
                &mut module,
                "crust_jit_call_vm_func",
                &[ptr_ty, types::I32, ptr_ty, types::I64, types::I32, types::I32, ptr_ty],
                None,
            )?,
            call_iface_f64_1: declare_c_helper(
                &mut module,
                "crust_jit_call_iface_f64_1",
                &[ptr_ty, types::I32, types::I32, types::I32, types::I32, types::I32],
                Some(types::F64),
            )?,
            stack_overflow: declare_c_helper(&mut module, "crust_jit_stack_overflow", &[ptr_ty], None)?,
        };

        let ctx = module.make_context();
        Ok(Self {
            module,
            ctx,
            fb_ctx: FunctionBuilderContext::new(),
            helpers,
            slots: vec![None; func_count],
            compiled_count: 0,
            unique_seq: 0,
        })
    }

    pub fn ensure_slots(&mut self, len: usize) {
        if self.slots.len() < len {
            self.slots.resize(len, None);
        }
    }

    pub fn compile_function(
        &mut self,
        fid: u16,
        functions: &[FunctionChunk],
        classes: &[ClassMeta],
        param_types: &[JitType],
    ) -> Result<bool, String> {
        self.ensure_slots(functions.len());
        if self.slots[fid as usize].is_some() {
            return Ok(true);
        }
        let chunk = &functions[fid as usize];
        let Some(inferred) = infer_function_types(fid, chunk, functions, classes, param_types)
        else {
            return Ok(false);
        };

        let ptr_ty = self.module.target_config().pointer_type();
        let call_conv = self.module.isa().default_call_conv();

        let mut internal_sig = self.module.make_signature();
        internal_sig.call_conv = call_conv;
        internal_sig.params.push(AbiParam::new(ptr_ty));
        for &pt in param_types {
            internal_sig.params.push(AbiParam::new(pt.to_clif()));
        }
        if inferred.ret_type != JitType::Void {
            internal_sig
                .returns
                .push(AbiParam::new(inferred.ret_type.to_clif()));
        }

        let mut tramp_sig = self.module.make_signature();
        tramp_sig.call_conv = call_conv;
        tramp_sig.params.push(AbiParam::new(ptr_ty));
        tramp_sig.params.push(AbiParam::new(ptr_ty));
        tramp_sig.params.push(AbiParam::new(ptr_ty));

        let seq = self.unique_seq;
        self.unique_seq += 1;
        let internal_name = format!("crust_jit_fn_{}_{}", fid, seq);
        let tramp_name = format!("crust_jit_tramp_{}_{}", fid, seq);

        let internal_id = self
            .module
            .declare_function(&internal_name, Linkage::Local, &internal_sig)
            .map_err(|e| e.to_string())?;
        let tramp_id = self
            .module
            .declare_function(&tramp_name, Linkage::Local, &tramp_sig)
            .map_err(|e| e.to_string())?;

        // 1. Build internal IR function
        self.module.clear_context(&mut self.ctx);
        self.ctx.func.signature = internal_sig.clone();
        emit_internal_ir(
            fid,
            chunk,
            &inferred,
            param_types,
            internal_id,
            &mut self.module,
            &mut self.ctx,
            &mut self.fb_ctx,
            &self.helpers,
        )?;
        self.module
            .define_function(internal_id, &mut self.ctx)
            .map_err(|e| format!("Cranelift define_function error in {}: {:?}", chunk.name, e))?;

        // 2. Build trampoline wrapper
        self.module.clear_context(&mut self.ctx);
        self.ctx.func.signature = tramp_sig;
        emit_trampoline_ir(
            param_types,
            inferred.ret_type,
            internal_id,
            &mut self.module,
            &mut self.ctx,
            &mut self.fb_ctx,
        );
        self.module
            .define_function(tramp_id, &mut self.ctx)
            .map_err(|e| format!("Cranelift trampoline error in {}: {:?}", chunk.name, e))?;

        self.module
            .finalize_definitions()
            .map_err(|e| format!("Cranelift finalize_definitions error: {}", e))?;

        let tramp_ptr = self.module.get_finalized_function(tramp_id);
        let direct_ptr = self.module.get_finalized_function(internal_id);
        let trampoline: JitEntryFn = unsafe { std::mem::transmute(tramp_ptr) };

        self.slots[fid as usize] = Some(JitCompiledSlot {
            func: CompiledJitFunc {
                trampoline,
                direct_ptr,
                arity: param_types.len(),
                ret_type: inferred.ret_type,
            },
            param_types: param_types.to_vec(),
        });
        self.compiled_count += 1;
        Ok(true)
    }
}

struct InferredFn {
    local_types: Vec<Option<JitType>>,
    entry_stacks: Vec<Option<Vec<JitType>>>,
    fallthrough_ret_void: bool,
    ret_type: JitType,
    call_rets: Vec<Option<JitType>>,
    leaders: BTreeSet<usize>,
    has_self_call: bool,
}

fn op_jump_target(op: OpCode) -> Option<usize> {
    match op {
        OpCode::Jump(t)
        | OpCode::JumpIfFalse(t)
        | OpCode::JumpIfTrue(t)
        | OpCode::JumpIfFalseKeep(t)
        | OpCode::JumpIfTrueKeep(t)
        | OpCode::JumpIfNullKeep(t)
        | OpCode::JumpIfNotNullKeep(t)
        | OpCode::LtIntJumpIfFalse(t)
        | OpCode::LeIntJumpIfFalse(t)
        | OpCode::LeDoubleJumpIfFalse(t)
        | OpCode::LtDoubleJumpIfFalse(t)
        | OpCode::LtLocalsIntJumpIfFalse(_, _, t)
        | OpCode::LeLocalsIntJumpIfFalse(_, _, t)
        | OpCode::LeLocalIntConstJumpIfFalse(_, _, t)
        | OpCode::LtLocalIntConstIdxJumpIfFalse(_, _, t)
        | OpCode::LeLocalIntConstIdxJumpIfFalse(_, _, t)
        | OpCode::LeDoubleConstJumpIfFalse(_, t)
        | OpCode::GetLocalIndexJumpIfFalse(_, _, t) => Some(t as usize),
        _ => None,
    }
}

fn infer_const_type(c: &Constant) -> Option<JitType> {
    match c {
        Constant::Num(NumVal::Int(_)) => Some(JitType::I32),
        Constant::Num(NumVal::Long(_)) => Some(JitType::I64),
        Constant::Num(NumVal::Double(_)) => Some(JitType::F64),
        _ => None,
    }
}

fn infer_local_slot_hint(chunk: &FunctionChunk, slot: u16, param_types: &[JitType]) -> Option<JitType> {
    if (slot as usize) < param_types.len() {
        return Some(param_types[slot as usize]);
    }
    for (pc, &op) in chunk.code.iter().enumerate() {
        match op {
            OpCode::IncLocalInt(s, _) | OpCode::AddAssignLocalInt(s, _) if s == slot => {
                return Some(JitType::I32);
            }
            OpCode::IncLocalLong(s, _) if s == slot => return Some(JitType::I64),
            OpCode::StoreAddLocalDouble(s, _) | OpCode::AddLocalDouble(s)
            | OpCode::SubLocalDouble(s) | OpCode::MulLocalDouble(s)
                if s == slot =>
            {
                return Some(JitType::F64);
            }
            OpCode::AddLocalsDouble(a, b)
            | OpCode::SubLocalsDouble(a, b)
            | OpCode::MulLocalsDouble(a, b)
            | OpCode::AddMulLocalsDouble(a, b)
            | OpCode::SubMulLocalsDouble(a, b)
                if a == slot || b == slot =>
            {
                return Some(JitType::F64);
            }
            OpCode::StoreLocal(s) | OpCode::SetLocal(s) if s == slot && pc > 0 => {
                match chunk.code[pc - 1] {
                    OpCode::MakeArray(_) | OpCode::NewArray(_) | OpCode::NewInstance(_) | OpCode::Null => {
                        return Some(JitType::ObjRef);
                    }
                    OpCode::Const(ci) => {
                        if let Some(c) = chunk.constants.get(ci as usize) {
                            if let Some(jt) = infer_const_type(c) {
                                return Some(jt);
                            }
                        }
                    }
                    OpCode::AddInt | OpCode::SubInt | OpCode::MulInt | OpCode::BitAndInt
                    | OpCode::AddLocalIntConst(_, _) | OpCode::BitAndLocalIntConst(_, _) => {
                        return Some(JitType::I32);
                    }
                    OpCode::AddDouble | OpCode::SubDouble | OpCode::MulDouble | OpCode::DivDouble
                    | OpCode::NegDouble | OpCode::SqrtDouble | OpCode::AddLocalDouble(_)
                    | OpCode::SubLocalDouble(_) | OpCode::MulLocalDouble(_)
                    | OpCode::AddLocalsDouble(_, _) | OpCode::SubLocalsDouble(_, _)
                    | OpCode::MulLocalsDouble(_, _) | OpCode::AddMulLocalsDouble(_, _)
                    | OpCode::SubMulLocalsDouble(_, _) | OpCode::MulConstLocalDouble(_, _)
                    | OpCode::SubLocalFieldsDouble(_, _, _) | OpCode::MulLocalAndFieldDouble(_, _, _)
                    | OpCode::GetLocalField(_, _) => {
                        return Some(JitType::F64);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    None
}

fn quick_scan_return_type(
    fid: u16,
    functions: &[FunctionChunk],
    classes: &[ClassMeta],
    param_types: &[JitType],
) -> Option<JitType> {
    let chunk = functions.get(fid as usize)?;
    let mut found: Option<JitType> = None;
    let mut set_ret = |ty: JitType| -> bool {
        if let Some(prev) = found {
            prev == ty
        } else {
            found = Some(ty);
            true
        }
    };
    for (pc, &op) in chunk.code.iter().enumerate() {
        match op {
            OpCode::ReturnVoid => {
                if !set_ret(JitType::Void) {
                    return None;
                }
            }
            OpCode::ReturnLocal(slot) => {
                let lt = infer_local_slot_hint(chunk, slot, param_types)?;
                if !set_ret(lt) {
                    return None;
                }
            }
            OpCode::Return => {
                if pc == 0 {
                    return None;
                }
                match chunk.code[pc - 1] {
                    OpCode::AddInt
                    | OpCode::SubInt
                    | OpCode::MulInt
                    | OpCode::BitAndInt
                    | OpCode::AddLocalIntConst(_, _)
                    | OpCode::BitAndLocalIntConst(_, _) => {
                        if !set_ret(JitType::I32) {
                            return None;
                        }
                    }
                    OpCode::AddDouble
                    | OpCode::SubDouble
                    | OpCode::MulDouble
                    | OpCode::DivDouble
                    | OpCode::NegDouble
                    | OpCode::SqrtDouble
                    | OpCode::AddLocalsDouble(_, _)
                    | OpCode::SubLocalsDouble(_, _)
                    | OpCode::MulLocalsDouble(_, _)
                    | OpCode::AddLocalDouble(_)
                    | OpCode::SubLocalDouble(_)
                    | OpCode::MulLocalDouble(_)
                    | OpCode::AddMulLocalsDouble(_, _)
                    | OpCode::SubMulLocalsDouble(_, _)
                    | OpCode::MulConstLocalDouble(_, _)
                    | OpCode::SubLocalFieldsDouble(_, _, _)
                    | OpCode::MulLocalAndFieldDouble(_, _, _)
                    | OpCode::GetLocalField(_, _) => {
                        if !set_ret(JitType::F64) {
                            return None;
                        }
                    }
                    OpCode::CastNum(_, to_tag) => match NumKind::from_u8(to_tag)? {
                        NumKind::Int => {
                            if !set_ret(JitType::I32) {
                                return None;
                            }
                        }
                        NumKind::Long => {
                            if !set_ret(JitType::I64) {
                                return None;
                            }
                        }
                        NumKind::Double => {
                            if !set_ret(JitType::F64) {
                                return None;
                            }
                        }
                        _ => return None,
                    },
                    OpCode::Const(ci) => {
                        let ct = infer_const_type(chunk.constants.get(ci as usize)?)?;
                        if !set_ret(ct) {
                            return None;
                        }
                    }
                    OpCode::True | OpCode::False | OpCode::LtInt | OpCode::LeInt
                    | OpCode::GtInt | OpCode::GeInt | OpCode::LtDouble | OpCode::LeDouble
                    | OpCode::GtDouble | OpCode::GeDouble | OpCode::Not => {
                        if !set_ret(JitType::Bool) {
                            return None;
                        }
                    }
                    OpCode::NewArray(_)
                    | OpCode::NewInstance(_)
                    | OpCode::MakeArray(_)
                    | OpCode::Null => {
                        if !set_ret(JitType::ObjRef) {
                            return None;
                        }
                    }
                    OpCode::GetLocal(s) => {
                        let lt = infer_local_slot_hint(chunk, s, param_types)?;
                        if !set_ret(lt) {
                            return None;
                        }
                    }
                    OpCode::CallInterface(iid, midx, 1) => {
                        let iret = infer_iface_f64_1(iid, midx, functions, classes)?;
                        if !set_ret(iret) {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            _ => {}
        }
    }
    if found.is_none()
        && chunk.code.last().is_some_and(|op| {
            !matches!(
                op,
                OpCode::Return | OpCode::ReturnLocal(_) | OpCode::ReturnVoid | OpCode::Jump(_) | OpCode::Throw
            )
        })
    {
        found = Some(JitType::Void);
    }
    found
}

fn infer_iface_f64_1(
    iface_id: u16,
    method_idx: u16,
    functions: &[FunctionChunk],
    classes: &[ClassMeta],
) -> Option<JitType> {
    let mut found = false;
    for cls in classes {
        if let Some(fid) = lookup_iface_func(&cls.iface_tables, iface_id, method_idx) {
            found = true;
            let rt = quick_scan_return_type(fid, functions, classes, &[JitType::ObjRef])?;
            if rt != JitType::F64 {
                return None;
            }
        }
    }
    if found {
        Some(JitType::F64)
    } else {
        None
    }
}

fn op_stack_delta(op: OpCode) -> Option<(usize, usize)> {
    match op {
        OpCode::Const(_)
        | OpCode::Null
        | OpCode::True
        | OpCode::False
        | OpCode::GetLocal(_)
        | OpCode::Dup
        | OpCode::AddLocalIntConst(_, _)
        | OpCode::BitAndLocalIntConst(_, _)
        | OpCode::AddLocalsDouble(_, _)
        | OpCode::SubLocalsDouble(_, _)
        | OpCode::MulLocalsDouble(_, _)
        | OpCode::MulConstLocalDouble(_, _)
        | OpCode::NewInstance(_)
        | OpCode::GetLocalField(_, _)
        | OpCode::SubLocalFieldsDouble(_, _, _)
        | OpCode::MulLocalAndFieldDouble(_, _, _)
        | OpCode::GetLocalIndex(_, _) => Some((0, 1)),

        OpCode::IncLocalInt(_, _)
        | OpCode::IncLocalLong(_, _)
        | OpCode::AddAssignLocalInt(_, _)
        | OpCode::CopyLocal(_, _)
        | OpCode::ClearLocals(_, _)
        | OpCode::Jump(_)
        | OpCode::LtLocalsIntJumpIfFalse(_, _, _)
        | OpCode::LeLocalsIntJumpIfFalse(_, _, _)
        | OpCode::LeLocalIntConstJumpIfFalse(_, _, _)
        | OpCode::LtLocalIntConstIdxJumpIfFalse(_, _, _)
        | OpCode::LeLocalIntConstIdxJumpIfFalse(_, _, _)
        | OpCode::GetLocalIndexJumpIfFalse(_, _, _)
        | OpCode::StoreLocalIndexBool(_, _, _) => Some((0, 0)),

        OpCode::Pop
        | OpCode::StoreLocal(_)
        | OpCode::StoreAddLocalDouble(_, _)
        | OpCode::AddAssignLocalFieldDouble(_, _)
        | OpCode::SubAssignLocalFieldDouble(_, _)
        | OpCode::JumpIfFalse(_)
        | OpCode::JumpIfTrue(_)
        | OpCode::LeDoubleConstJumpIfFalse(_, _)
        | OpCode::Return => Some((1, 0)),

        OpCode::SetLocal(_) => Some((1, 1)),

        OpCode::NegNum(_)
        | OpCode::CastNum(_, _)
        | OpCode::NegDouble
        | OpCode::SqrtDouble
        | OpCode::Not
        | OpCode::AddLocalDouble(_)
        | OpCode::SubLocalDouble(_)
        | OpCode::MulLocalDouble(_)
        | OpCode::AddMulLocalsDouble(_, _)
        | OpCode::SubMulLocalsDouble(_, _)
        | OpCode::NewArray(_)
        | OpCode::ArrayLen
        | OpCode::GetLocalIndexPop(_)
        | OpCode::CallInterface(_, _, 1) => Some((1, 1)),

        OpCode::AddInt
        | OpCode::SubInt
        | OpCode::MulInt
        | OpCode::BitAndInt
        | OpCode::LtInt
        | OpCode::LeInt
        | OpCode::GtInt
        | OpCode::GeInt
        | OpCode::AddDouble
        | OpCode::SubDouble
        | OpCode::MulDouble
        | OpCode::DivDouble
        | OpCode::LtDouble
        | OpCode::LeDouble
        | OpCode::GtDouble
        | OpCode::GeDouble
        | OpCode::AddNum(_)
        | OpCode::SubNum(_)
        | OpCode::MulNum(_)
        | OpCode::DivNum(_) => Some((2, 1)),

        OpCode::LtIntJumpIfFalse(_)
        | OpCode::LeIntJumpIfFalse(_)
        | OpCode::LtDoubleJumpIfFalse(_)
        | OpCode::LeDoubleJumpIfFalse(_) => Some((2, 0)),

        OpCode::Call(_, arity) => Some((arity as usize, 1)),
        OpCode::MakeArray(c) => Some((c as usize, 1)),
        _ => None,
    }
}

fn infer_consumer_hint(code: &[OpCode], pc: usize) -> Option<JitType> {
    infer_consumer_hint_depth(code, pc, 0)
}

fn infer_consumer_hint_depth(code: &[OpCode], pc: usize, depth: u8) -> Option<JitType> {
    if depth >= 4 {
        return None;
    }
    let mut rel_depth = 0usize;
    let mut cur_pc = pc + 1;
    while let Some(&op) = code.get(cur_pc) {
        let (pops, pushes) = op_stack_delta(op)?;
        if pops > rel_depth {
            return match op {
                OpCode::AddDouble
                | OpCode::SubDouble
                | OpCode::MulDouble
                | OpCode::DivDouble
                | OpCode::NegDouble
                | OpCode::SqrtDouble
                | OpCode::AddLocalDouble(_)
                | OpCode::SubLocalDouble(_)
                | OpCode::MulLocalDouble(_)
                | OpCode::StoreAddLocalDouble(_, _)
                | OpCode::AddAssignLocalFieldDouble(_, _)
                | OpCode::SubAssignLocalFieldDouble(_, _)
                | OpCode::LtDouble
                | OpCode::LeDouble
                | OpCode::GtDouble
                | OpCode::GeDouble
                | OpCode::LeDoubleJumpIfFalse(_)
                | OpCode::LtDoubleJumpIfFalse(_)
                | OpCode::LeDoubleConstJumpIfFalse(_, _)
                | OpCode::AddNum(_)
                | OpCode::SubNum(_)
                | OpCode::MulNum(_)
                | OpCode::DivNum(_) => Some(JitType::F64),
                OpCode::JumpIfFalse(_)
                | OpCode::JumpIfTrue(_)
                | OpCode::JumpIfFalseKeep(_)
                | OpCode::JumpIfTrueKeep(_)
                | OpCode::Not => Some(JitType::Bool),
                OpCode::CallInterface(_, _, 1) | OpCode::ArrayLen => Some(JitType::ObjRef),
                OpCode::StoreLocal(dst) | OpCode::SetLocal(dst) => {
                    for (offset, &later) in code[cur_pc + 1..].iter().enumerate() {
                        match later {
                            OpCode::GetLocalField(o, _)
                            | OpCode::AddAssignLocalFieldDouble(o, _)
                            | OpCode::SubAssignLocalFieldDouble(o, _)
                            | OpCode::GetLocalIndex(o, _)
                            | OpCode::GetLocalIndexPop(o)
                            | OpCode::StoreLocalIndexBool(o, _, _)
                                if o == dst =>
                            {
                                return Some(JitType::ObjRef);
                            }
                            OpCode::SubLocalFieldsDouble(a, b, _)
                                if a as u16 == dst || b as u16 == dst =>
                            {
                                return Some(JitType::ObjRef);
                            }
                            OpCode::MulLocalAndFieldDouble(_, o, _)
                            | OpCode::GetLocalIndexJumpIfFalse(o, _, _)
                                if o as u16 == dst =>
                            {
                                return Some(JitType::ObjRef);
                            }
                            OpCode::AddLocalDouble(s)
                            | OpCode::SubLocalDouble(s)
                            | OpCode::MulLocalDouble(s)
                            | OpCode::StoreAddLocalDouble(_, s)
                                if s == dst =>
                            {
                                return Some(JitType::F64);
                            }
                            OpCode::AddAssignLocalInt(d, _)
                            | OpCode::IncLocalInt(d, _)
                            | OpCode::AddLocalIntConst(d, _)
                                if d == dst =>
                            {
                                return Some(JitType::I32);
                            }
                            OpCode::GetLocal(s) if s == dst => {
                                if let Some(t) =
                                    infer_consumer_hint_depth(code, cur_pc + 1 + offset, depth + 1)
                                {
                                    return Some(t);
                                }
                            }
                            _ => {}
                        }
                    }
                    None
                }
                _ => None,
            };
        }
        rel_depth = rel_depth - pops + pushes;
        cur_pc += 1;
    }
    None
}

fn infer_function_types(
    self_fid: u16,
    chunk: &FunctionChunk,
    functions: &[FunctionChunk],
    classes: &[ClassMeta],
    param_types: &[JitType],
) -> Option<InferredFn> {
    if param_types.len() != chunk.arity as usize || chunk.arity as usize > 16 {
        return None;
    }
    if chunk.local_count as usize > 128 || chunk.code.is_empty() {
        return None;
    }
    let self_ret_hint = quick_scan_return_type(self_fid, functions, classes, param_types);

    let len = chunk.code.len();
    let local_count = chunk.local_count as usize;
    let mut local_types: Vec<Option<JitType>> = vec![None; local_count];
    for (i, &pt) in param_types.iter().enumerate() {
        local_types[i] = Some(pt);
    }

    let mut leaders = BTreeSet::new();
    leaders.insert(0usize);
    for (_pc, &op) in chunk.code.iter().enumerate() {
        if let Some(t) = op_jump_target(op) {
            if t > len {
                return None;
            }
            leaders.insert(t);
        }
    }

    let mut entry_stacks: Vec<Option<Vec<JitType>>> = vec![None; len];
    let mut fallthrough_ret_void = false;
    let mut ret_type: Option<JitType> = None;
    let mut call_rets: Vec<Option<JitType>> = vec![None; len];
    let mut has_self_call = false;

    let mut worklist = VecDeque::new();
    entry_stacks[0] = Some(Vec::new());
    worklist.push_back(0usize);

    let bind_local = |local_types: &mut [Option<JitType>], slot: u16, ty: JitType| -> bool {
        let idx = slot as usize;
        if idx >= local_types.len() {
            return false;
        }
        match local_types[idx] {
            Some(prev) => prev == ty,
            None => {
                local_types[idx] = Some(ty);
                true
            }
        }
    };

    let merge_edge = |target: usize,
                          stack: &[JitType],
                          entry_stacks: &mut [Option<Vec<JitType>>],
                          fallthrough_ret_void: &mut bool,
                          ret_type: &mut Option<JitType>,
                          worklist: &mut VecDeque<usize>|
     -> bool {
        if target == len {
            if !stack.is_empty() {
                return false;
            }
            if let Some(rt) = *ret_type {
                if rt != JitType::Void {
                    return false;
                }
            } else {
                *ret_type = Some(JitType::Void);
            }
            *fallthrough_ret_void = true;
            return true;
        }
        if target > len {
            return false;
        }
        match &entry_stacks[target] {
            Some(prev) => *prev == stack,
            None => {
                entry_stacks[target] = Some(stack.to_vec());
                worklist.push_back(target);
                true
            }
        }
    };

    while let Some(start_pc) = worklist.pop_front() {
        let mut stack = entry_stacks[start_pc].clone().expect("queued pc has stack");
        let mut pc = start_pc;
        while pc < len {
            if pc != start_pc {
                match &entry_stacks[pc] {
                    Some(prev) => {
                        if *prev != stack {
                            return None;
                        }
                        break;
                    }
                    None => {
                        entry_stacks[pc] = Some(stack.clone());
                    }
                }
            }

            let op = chunk.code[pc];
            let mut terminated = false;
            match op {
                OpCode::Const(ci) => {
                    let ty = infer_const_type(chunk.constants.get(ci as usize)?)?;
                    stack.push(ty);
                }
                OpCode::Null => stack.push(JitType::ObjRef),
                OpCode::True | OpCode::False => stack.push(JitType::Bool),
                OpCode::Pop => {
                    stack.pop()?;
                }
                OpCode::Dup => {
                    let top = *stack.last()?;
                    if top == JitType::Void {
                        return None;
                    }
                    stack.push(top);
                }
                OpCode::GetLocal(s) => {
                    let ty = local_types.get(s as usize).copied().flatten()?;
                    stack.push(ty);
                }
                OpCode::SetLocal(s) => {
                    let top = *stack.last()?;
                    if top == JitType::Void
                        || ((s as usize) < param_types.len() && top == JitType::ObjRef)
                    {
                        return None;
                    }
                    if !bind_local(&mut local_types, s, top) {
                        return None;
                    }
                }
                OpCode::StoreLocal(s) => {
                    let top = stack.pop()?;
                    if top == JitType::Void
                        || ((s as usize) < param_types.len() && top == JitType::ObjRef)
                    {
                        return None;
                    }
                    if !bind_local(&mut local_types, s, top) {
                        return None;
                    }
                }
                OpCode::CopyLocal(dst, src) => {
                    let st = local_types.get(src as usize).copied().flatten()?;
                    if st == JitType::Void
                        || ((dst as usize) < param_types.len() && st == JitType::ObjRef)
                    {
                        return None;
                    }
                    if !bind_local(&mut local_types, dst, st) {
                        return None;
                    }
                }
                OpCode::ClearLocals(start, end) => {
                    if (start as usize) < param_types.len() || (end as usize) > local_count {
                        return None;
                    }
                }
                OpCode::AddInt | OpCode::SubInt | OpCode::MulInt | OpCode::BitAndInt => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != JitType::I32 || b != JitType::I32 {
                        return None;
                    }
                    stack.push(JitType::I32);
                }
                OpCode::AddNum(k) | OpCode::SubNum(k) | OpCode::MulNum(k) => {
                    let nk = NumKind::from_u8(k)?;
                    let jt = match nk {
                        NumKind::Int => JitType::I32,
                        NumKind::Long => JitType::I64,
                        NumKind::Double => JitType::F64,
                        _ => return None,
                    };
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != jt || b != jt {
                        return None;
                    }
                    stack.push(jt);
                }
                OpCode::DivNum(k) => {
                    if NumKind::from_u8(k)? != NumKind::Double {
                        return None;
                    }
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != JitType::F64 || b != JitType::F64 {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::NegNum(k) => {
                    let jt = match NumKind::from_u8(k)? {
                        NumKind::Int => JitType::I32,
                        NumKind::Long => JitType::I64,
                        NumKind::Double => JitType::F64,
                        _ => return None,
                    };
                    let a = stack.pop()?;
                    if a != jt {
                        return None;
                    }
                    stack.push(jt);
                }
                OpCode::CastNum(from_u8, to_u8) => {
                    let fk = match NumKind::from_u8(from_u8)? {
                        NumKind::Int => JitType::I32,
                        NumKind::Long => JitType::I64,
                        NumKind::Double => JitType::F64,
                        _ => return None,
                    };
                    let tk = match NumKind::from_u8(to_u8)? {
                        NumKind::Int => JitType::I32,
                        NumKind::Long => JitType::I64,
                        NumKind::Double => JitType::F64,
                        _ => return None,
                    };
                    if stack.pop()? != fk {
                        return None;
                    }
                    stack.push(tk);
                }
                OpCode::AddDouble | OpCode::SubDouble | OpCode::MulDouble | OpCode::DivDouble => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != JitType::F64 || b != JitType::F64 {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::NegDouble | OpCode::SqrtDouble => {
                    if stack.pop()? != JitType::F64 {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::LtInt | OpCode::LeInt | OpCode::GtInt | OpCode::GeInt => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != JitType::I32 || b != JitType::I32 {
                        return None;
                    }
                    stack.push(JitType::Bool);
                }
                OpCode::LtDouble | OpCode::LeDouble | OpCode::GtDouble | OpCode::GeDouble => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != JitType::F64 || b != JitType::F64 {
                        return None;
                    }
                    stack.push(JitType::Bool);
                }
                OpCode::Not => {
                    if stack.pop()? != JitType::Bool {
                        return None;
                    }
                    stack.push(JitType::Bool);
                }
                OpCode::IncLocalInt(s, _) => {
                    if !bind_local(&mut local_types, s, JitType::I32) {
                        return None;
                    }
                }
                OpCode::IncLocalLong(s, _) => {
                    if !bind_local(&mut local_types, s, JitType::I64) {
                        return None;
                    }
                }
                OpCode::AddLocalIntConst(s, _) | OpCode::BitAndLocalIntConst(s, _) => {
                    if !bind_local(&mut local_types, s, JitType::I32) {
                        return None;
                    }
                    stack.push(JitType::I32);
                }
                OpCode::AddAssignLocalInt(dst, src) => {
                    if !bind_local(&mut local_types, dst, JitType::I32)
                        || !bind_local(&mut local_types, src, JitType::I32)
                    {
                        return None;
                    }
                }
                OpCode::AddLocalsDouble(a, b)
                | OpCode::SubLocalsDouble(a, b)
                | OpCode::MulLocalsDouble(a, b) => {
                    if !bind_local(&mut local_types, a, JitType::F64)
                        || !bind_local(&mut local_types, b, JitType::F64)
                    {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::AddLocalDouble(s) | OpCode::SubLocalDouble(s) | OpCode::MulLocalDouble(s) => {
                    if stack.pop()? != JitType::F64 || !bind_local(&mut local_types, s, JitType::F64) {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::AddMulLocalsDouble(a, b) | OpCode::SubMulLocalsDouble(a, b) => {
                    if stack.pop()? != JitType::F64
                        || !bind_local(&mut local_types, a, JitType::F64)
                        || !bind_local(&mut local_types, b, JitType::F64)
                    {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::MulConstLocalDouble(ci, s) => {
                    if infer_const_type(chunk.constants.get(ci as usize)?)? != JitType::F64
                        || !bind_local(&mut local_types, s, JitType::F64)
                    {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::StoreAddLocalDouble(dst, rhs) => {
                    if stack.pop()? != JitType::F64
                        || !bind_local(&mut local_types, rhs, JitType::F64)
                        || !bind_local(&mut local_types, dst, JitType::F64)
                    {
                        return None;
                    }
                }
                OpCode::Jump(t) => {
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                    terminated = true;
                }
                OpCode::JumpIfFalse(t) | OpCode::JumpIfTrue(t) => {
                    if stack.pop()? != JitType::Bool {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::JumpIfFalseKeep(t) | OpCode::JumpIfTrueKeep(t) => {
                    if *stack.last()? != JitType::Bool {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::LtIntJumpIfFalse(t) | OpCode::LeIntJumpIfFalse(t) => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != JitType::I32 || b != JitType::I32 {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::LtDoubleJumpIfFalse(t) | OpCode::LeDoubleJumpIfFalse(t) => {
                    let b = stack.pop()?;
                    let a = stack.pop()?;
                    if a != JitType::F64 || b != JitType::F64 {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::LeDoubleConstJumpIfFalse(ci, t) => {
                    if infer_const_type(chunk.constants.get(ci as usize)?)? != JitType::F64
                        || stack.pop()? != JitType::F64
                    {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::LtLocalsIntJumpIfFalse(a, b, t)
                | OpCode::LeLocalsIntJumpIfFalse(a, b, t) => {
                    if !bind_local(&mut local_types, a as u16, JitType::I32)
                        || !bind_local(&mut local_types, b as u16, JitType::I32)
                    {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::LeLocalIntConstJumpIfFalse(a, _, t) => {
                    if !bind_local(&mut local_types, a as u16, JitType::I32) {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::LtLocalIntConstIdxJumpIfFalse(a, ci, t)
                | OpCode::LeLocalIntConstIdxJumpIfFalse(a, ci, t) => {
                    if infer_const_type(chunk.constants.get(ci as usize)?)? != JitType::I32
                        || !bind_local(&mut local_types, a as u16, JitType::I32)
                    {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::NewArray(tag) => {
                    if stack.pop()? != JitType::I32 {
                        return None;
                    }
                    let dtag = DefaultTag::from_u8(tag)?;
                    if matches!(dtag, DefaultTag::Struct(_)) {
                        return None;
                    }
                    stack.push(JitType::ObjRef);
                }
                OpCode::NewInstance(_) => {
                    stack.push(JitType::ObjRef);
                }
                OpCode::MakeArray(count) => {
                    if stack.len() < count as usize {
                        return None;
                    }
                    for _ in 0..count {
                        if stack.pop()? != JitType::ObjRef {
                            return None;
                        }
                    }
                    stack.push(JitType::ObjRef);
                }
                OpCode::ArrayLen => {
                    if stack.pop()? != JitType::ObjRef {
                        return None;
                    }
                    stack.push(JitType::I32);
                }
                OpCode::GetLocalIndex(arr, idx) => {
                    if !bind_local(&mut local_types, arr, JitType::ObjRef)
                        || !bind_local(&mut local_types, idx, JitType::I32)
                    {
                        return None;
                    }
                    let elem_ty = infer_consumer_hint(&chunk.code, pc)?;
                    if elem_ty != JitType::Bool && elem_ty != JitType::ObjRef {
                        return None;
                    }
                    call_rets[pc] = Some(elem_ty);
                    stack.push(elem_ty);
                }
                OpCode::GetLocalIndexPop(arr) => {
                    if stack.pop()? != JitType::I32
                        || !bind_local(&mut local_types, arr, JitType::ObjRef)
                    {
                        return None;
                    }
                    let elem_ty = infer_consumer_hint(&chunk.code, pc)?;
                    if elem_ty != JitType::ObjRef && elem_ty != JitType::Bool {
                        return None;
                    }
                    call_rets[pc] = Some(elem_ty);
                    stack.push(elem_ty);
                }
                OpCode::GetLocalIndexJumpIfFalse(arr, idx, t) => {
                    if !bind_local(&mut local_types, arr as u16, JitType::ObjRef)
                        || !bind_local(&mut local_types, idx as u16, JitType::I32)
                    {
                        return None;
                    }
                    if !merge_edge(
                        t as usize,
                        &stack,
                        &mut entry_stacks,
                        &mut fallthrough_ret_void,
                        &mut ret_type,
                        &mut worklist,
                    ) {
                        return None;
                    }
                }
                OpCode::StoreLocalIndexBool(arr, idx, _) => {
                    if !bind_local(&mut local_types, arr, JitType::ObjRef)
                        || !bind_local(&mut local_types, idx, JitType::I32)
                    {
                        return None;
                    }
                }
                OpCode::GetLocalField(obj, _) => {
                    if !bind_local(&mut local_types, obj, JitType::ObjRef) {
                        return None;
                    }
                    if infer_consumer_hint(&chunk.code, pc) != Some(JitType::F64) {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::SubLocalFieldsDouble(a, b, _) => {
                    if !bind_local(&mut local_types, a as u16, JitType::ObjRef)
                        || !bind_local(&mut local_types, b as u16, JitType::ObjRef)
                    {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::MulLocalAndFieldDouble(l, obj, _) => {
                    if !bind_local(&mut local_types, l as u16, JitType::F64)
                        || !bind_local(&mut local_types, obj as u16, JitType::ObjRef)
                    {
                        return None;
                    }
                    stack.push(JitType::F64);
                }
                OpCode::AddAssignLocalFieldDouble(obj, _)
                | OpCode::SubAssignLocalFieldDouble(obj, _) => {
                    if stack.pop()? != JitType::F64
                        || !bind_local(&mut local_types, obj, JitType::ObjRef)
                    {
                        return None;
                    }
                }
                OpCode::Call(target_fid, arity) => {
                    if arity as usize > 16 || stack.len() < arity as usize {
                        return None;
                    }
                    let start = stack.len() - arity as usize;
                    let arg_tys = stack[start..].to_vec();
                    stack.truncate(start);
                    if target_fid == self_fid {
                        if arg_tys != param_types {
                            return None;
                        }
                        let rt = self_ret_hint?;
                        has_self_call = true;
                        call_rets[pc] = Some(rt);
                        stack.push(rt);
                    } else {
                        let rt = if arg_tys.iter().all(|t| *t != JitType::Void) {
                            quick_scan_return_type(target_fid, functions, classes, &arg_tys)?
                        } else {
                            return None;
                        };
                        call_rets[pc] = Some(rt);
                        stack.push(rt);
                    }
                }
                OpCode::CallInterface(iid, midx, arity) => {
                    if arity != 1 || stack.pop()? != JitType::ObjRef {
                        return None;
                    }
                    let rt = infer_iface_f64_1(iid, midx, functions, classes)?;
                    call_rets[pc] = Some(rt);
                    stack.push(rt);
                }
                OpCode::Return => {
                    let top = stack.pop()?;
                    if top == JitType::Void {
                        return None;
                    }
                    if let Some(prev) = ret_type {
                        if prev != top {
                            return None;
                        }
                    } else {
                        ret_type = Some(top);
                    }
                    terminated = true;
                }
                OpCode::ReturnLocal(s) => {
                    let lt = local_types.get(s as usize).copied().flatten()?;
                    if lt == JitType::Void {
                        return None;
                    }
                    if let Some(prev) = ret_type {
                        if prev != lt {
                            return None;
                        }
                    } else {
                        ret_type = Some(lt);
                    }
                    terminated = true;
                }
                OpCode::ReturnVoid => {
                    if let Some(prev) = ret_type {
                        if prev != JitType::Void {
                            return None;
                        }
                    } else {
                        ret_type = Some(JitType::Void);
                    }
                    terminated = true;
                }
                _ => return None,
            }

            if terminated {
                break;
            }
            if pc + 1 == len {
                if !merge_edge(
                    len,
                    &stack,
                    &mut entry_stacks,
                    &mut fallthrough_ret_void,
                    &mut ret_type,
                    &mut worklist,
                ) {
                    return None;
                }
                break;
            }
            pc += 1;
        }
    }

    let final_ret = ret_type?;
    Some(InferredFn {
        local_types,
        entry_stacks,
        fallthrough_ret_void,
        ret_type: final_ret,
        call_rets,
        leaders,
        has_self_call,
    })
}

fn default_clif_val(builder: &mut FunctionBuilder<'_>, ty: JitType) -> ir::Value {
    match ty {
        JitType::I32 => builder.ins().iconst(types::I32, 0),
        JitType::I64 => builder.ins().iconst(types::I64, 0),
        JitType::F64 => builder.ins().f64const(0.0),
        JitType::Bool | JitType::Void => builder.ins().iconst(types::I8, 0),
        JitType::ObjRef => builder.ins().iconst(types::I32, i64::from(NULL_OBJ)),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_internal_ir(
    self_fid: u16,
    chunk: &FunctionChunk,
    inferred: &InferredFn,
    param_types: &[JitType],
    internal_id: FuncId,
    module: &mut JITModule,
    ctx: &mut cranelift_codegen::Context,
    fb_ctx: &mut FunctionBuilderContext,
    helpers: &HelperIds,
) -> Result<(), String> {
    let target_cfg = module.target_config();
    let ptr_ty = target_cfg.pointer_type();
    let self_fref = module.declare_func_in_func(internal_id, &mut ctx.func);
    let fn_retain_obj = module.declare_func_in_func(helpers.retain_obj, &mut ctx.func);
    let fn_release_obj = module.declare_func_in_func(helpers.release_obj, &mut ctx.func);
    let fn_new_array = module.declare_func_in_func(helpers.new_array, &mut ctx.func);
    let fn_new_instance = module.declare_func_in_func(helpers.new_instance, &mut ctx.func);
    let fn_make_array_objs = module.declare_func_in_func(helpers.make_array_objs, &mut ctx.func);
    let fn_array_len = module.declare_func_in_func(helpers.array_len, &mut ctx.func);
    let fn_array_get_bool = module.declare_func_in_func(helpers.array_get_bool, &mut ctx.func);
    let fn_array_set_bool = module.declare_func_in_func(helpers.array_set_bool, &mut ctx.func);
    let fn_array_get_obj = module.declare_func_in_func(helpers.array_get_obj, &mut ctx.func);
    let fn_get_field_f64 = module.declare_func_in_func(helpers.get_field_f64, &mut ctx.func);
    let fn_sub_fields_f64 = module.declare_func_in_func(helpers.sub_fields_f64, &mut ctx.func);
    let fn_add_field_f64 = module.declare_func_in_func(helpers.add_field_f64, &mut ctx.func);
    let fn_call_vm_func = module.declare_func_in_func(helpers.call_vm_func, &mut ctx.func);
    let fn_call_iface_f64_1 = module.declare_func_in_func(helpers.call_iface_f64_1, &mut ctx.func);
    let fn_stack_overflow = module.declare_func_in_func(helpers.stack_overflow, &mut ctx.func);

    let mut builder = FunctionBuilder::new(&mut ctx.func, fb_ctx);

    let code_len = chunk.code.len();
    let mut block_at: Vec<Option<Block>> = vec![None; code_len + 1];
    for &leader in &inferred.leaders {
        if leader < code_len && inferred.entry_stacks[leader].is_some() {
            let blk = builder.create_block();
            if let Some(ref st) = inferred.entry_stacks[leader] {
                for &ty in st {
                    builder.append_block_param(blk, ty.to_clif());
                }
            }
            block_at[leader] = Some(blk);
        } else if leader == code_len && inferred.fallthrough_ret_void {
            block_at[code_len] = Some(builder.create_block());
        }
    }

    let entry_block = builder.create_block();
    builder.append_block_params_for_function_params(entry_block);
    builder.switch_to_block(entry_block);

    let entry_params: Vec<ir::Value> = builder.block_params(entry_block).to_vec();
    let ctx_ptr = entry_params[0];

    let vars: Vec<Option<Variable>> = inferred
        .local_types
        .iter()
        .map(|opt_ty| opt_ty.map(|ty| builder.declare_var(ty.to_clif())))
        .collect();

    for (i, &ty) in inferred.local_types.iter().enumerate() {
        if let (Some(var), Some(t)) = (vars[i], ty) {
            if i < param_types.len() {
                builder.def_var(var, entry_params[1 + i]);
            } else {
                let def_v = default_clif_val(&mut builder, t);
                builder.def_var(var, def_v);
            }
        }
    }

    let saved_depth = builder.ins().load(types::I32, MemFlagsData::new(), ctx_ptr, 4);
    let err_exit_block = builder.create_block();

    if inferred.has_self_call {
        let ok_depth_blk = builder.create_block();
        let overflow_blk = builder.create_block();
        let over = builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, saved_depth, MAX_FRAMES as i64);
        builder.ins().brif(over, overflow_blk, &[], ok_depth_blk, &[]);

        builder.switch_to_block(overflow_blk);
        builder.ins().call(fn_stack_overflow, &[ctx_ptr]);
        builder.ins().jump(err_exit_block, &[]);

        builder.switch_to_block(ok_depth_blk);
        let new_depth = builder.ins().iadd_imm_s(saved_depth, 1);
        builder.ins().store(MemFlagsData::new(), new_depth, ctx_ptr, 4);
    }

    let zero_block = block_at[0].expect("pc 0 must have block");
    builder.ins().jump(zero_block, &[]);

    let emit_release_all_locals = |builder: &mut FunctionBuilder<'_>| {
        for (i, &opt_ty) in inferred.local_types.iter().enumerate() {
            if opt_ty == Some(JitType::ObjRef) {
                if let Some(var) = vars[i] {
                    let obj = builder.use_var(var);
                    builder.ins().call(fn_release_obj, &[ctx_ptr, obj]);
                }
            }
        }
    };

    // Emit shared error exit block (releases all ObjRef params/locals, restores depth, returns dummy).
    builder.switch_to_block(err_exit_block);
    emit_release_all_locals(&mut builder);
    if inferred.has_self_call {
        builder.ins().store(MemFlagsData::new(), saved_depth, ctx_ptr, 4);
    }
    if inferred.ret_type == JitType::Void {
        builder.ins().return_(&[]);
    } else {
        let dummy = default_clif_val(&mut builder, inferred.ret_type);
        builder.ins().return_(&[dummy]);
    }

    if let Some(ft_blk) = block_at[code_len] {
        builder.switch_to_block(ft_blk);
        emit_release_all_locals(&mut builder);
        if inferred.has_self_call {
            builder.ins().store(MemFlagsData::new(), saved_depth, ctx_ptr, 4);
        }
        builder.ins().return_(&[]);
    }

    let args_slot = builder.create_sized_stack_slot(ir::StackSlotData::new(
        ir::StackSlotKind::ExplicitSlot,
        128,
        3,
    ));
    let ret_slot = builder.create_sized_stack_slot(ir::StackSlotData::new(
        ir::StackSlotKind::ExplicitSlot,
        8,
        3,
    ));

    let check_error_and_continue = |builder: &mut FunctionBuilder<'_>,
                                    live_stack_vals: &[ir::Value],
                                    live_stack_tys: &[JitType]| {
        let cont_blk = builder.create_block();
        let has_err_byte = builder.ins().load(types::I8, MemFlagsData::new(), ctx_ptr, 0);
        let has_err = builder.ins().icmp_imm_s(IntCC::NotEqual, has_err_byte, 0);
        if live_stack_tys.iter().any(|t| *t == JitType::ObjRef) {
            let err_cleanup_blk = builder.create_block();
            builder.ins().brif(has_err, err_cleanup_blk, &[], cont_blk, &[]);
            builder.switch_to_block(err_cleanup_blk);
            for (&v, &ty) in live_stack_vals.iter().zip(live_stack_tys.iter()) {
                if ty == JitType::ObjRef {
                    builder.ins().call(fn_release_obj, &[ctx_ptr, v]);
                }
            }
            builder.ins().jump(err_exit_block, &[]);
        } else {
            builder.ins().brif(has_err, err_exit_block, &[], cont_blk, &[]);
        }
        builder.switch_to_block(cont_blk);
    };

    // Emit blocks by walking reachable instructions linearly.
    let mut prev_terminated = true;
    let mut cur_vals: Vec<ir::Value> = Vec::new();
    let mut cur_tys: Vec<JitType> = Vec::new();

    for pc in 0..code_len {
        let Some(ref expected_tys) = inferred.entry_stacks[pc] else {
            prev_terminated = true;
            cur_vals.clear();
            cur_tys.clear();
            continue;
        };

        if let Some(blk) = block_at[pc] {
            if !prev_terminated {
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().jump(blk, &bargs);
            }
            builder.switch_to_block(blk);
            cur_vals = builder.block_params(blk).to_vec();
            cur_tys = expected_tys.clone();
            prev_terminated = false;
        } else if prev_terminated {
            continue;
        }

        let op = chunk.code[pc];
        match op {
            OpCode::Const(ci) => {
                let (v, ty) = match chunk.constants[ci as usize] {
                    Constant::Num(NumVal::Int(k)) => {
                        (builder.ins().iconst(types::I32, k as i64), JitType::I32)
                    }
                    Constant::Num(NumVal::Long(k)) => {
                        (builder.ins().iconst(types::I64, k), JitType::I64)
                    }
                    Constant::Num(NumVal::Double(d)) => {
                        (builder.ins().f64const(d), JitType::F64)
                    }
                    _ => unreachable!("filtered non-numeric constant"),
                };
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::Null => {
                cur_vals.push(builder.ins().iconst(types::I32, i64::from(NULL_OBJ)));
                cur_tys.push(JitType::ObjRef);
            }
            OpCode::True => {
                cur_vals.push(builder.ins().iconst(types::I8, 1));
                cur_tys.push(JitType::Bool);
            }
            OpCode::False => {
                cur_vals.push(builder.ins().iconst(types::I8, 0));
                cur_tys.push(JitType::Bool);
            }
            OpCode::Pop => {
                let v = cur_vals.pop().expect("stack non-empty");
                let ty = cur_tys.pop().expect("stack non-empty");
                if ty == JitType::ObjRef {
                    builder.ins().call(fn_release_obj, &[ctx_ptr, v]);
                }
            }
            OpCode::Dup => {
                let v = *cur_vals.last().expect("stack non-empty");
                let ty = *cur_tys.last().expect("stack non-empty");
                if ty == JitType::ObjRef {
                    builder.ins().call(fn_retain_obj, &[ctx_ptr, v]);
                }
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::GetLocal(slot) => {
                let ty = inferred.local_types[slot as usize].expect("typed local");
                let var = vars[slot as usize].expect("declared var");
                let v = builder.use_var(var);
                if ty == JitType::ObjRef {
                    builder.ins().call(fn_retain_obj, &[ctx_ptr, v]);
                }
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::SetLocal(slot) => {
                let ty = inferred.local_types[slot as usize].expect("typed local");
                let var = vars[slot as usize].expect("declared var");
                let v = *cur_vals.last().expect("stack non-empty");
                if ty == JitType::ObjRef {
                    builder.ins().call(fn_retain_obj, &[ctx_ptr, v]);
                    let old = builder.use_var(var);
                    builder.ins().call(fn_release_obj, &[ctx_ptr, old]);
                }
                builder.def_var(var, v);
            }
            OpCode::StoreLocal(slot) => {
                let ty = inferred.local_types[slot as usize].expect("typed local");
                let var = vars[slot as usize].expect("declared var");
                let v = cur_vals.pop().expect("stack non-empty");
                cur_tys.pop();
                if ty == JitType::ObjRef {
                    let old = builder.use_var(var);
                    builder.ins().call(fn_release_obj, &[ctx_ptr, old]);
                }
                builder.def_var(var, v);
            }
            OpCode::CopyLocal(dst, src) => {
                let ty = inferred.local_types[src as usize].expect("typed local");
                let src_var = vars[src as usize].expect("declared var");
                let dst_var = vars[dst as usize].expect("declared var");
                let v = builder.use_var(src_var);
                if ty == JitType::ObjRef {
                    builder.ins().call(fn_retain_obj, &[ctx_ptr, v]);
                    let old = builder.use_var(dst_var);
                    builder.ins().call(fn_release_obj, &[ctx_ptr, old]);
                }
                builder.def_var(dst_var, v);
            }
            OpCode::ClearLocals(start, end) => {
                for slot in start..end {
                    let s = slot as usize;
                    if let (Some(var), Some(ty)) = (vars[s], inferred.local_types[s]) {
                        if ty == JitType::ObjRef {
                            let old = builder.use_var(var);
                            builder.ins().call(fn_release_obj, &[ctx_ptr, old]);
                            let null_v = builder.ins().iconst(types::I32, i64::from(NULL_OBJ));
                            builder.def_var(var, null_v);
                        } else {
                            let zero_v = default_clif_val(&mut builder, ty);
                            builder.def_var(var, zero_v);
                        }
                    }
                }
            }
            OpCode::AddInt => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().iadd(a, b));
                cur_tys.push(JitType::I32);
            }
            OpCode::SubInt => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().isub(a, b));
                cur_tys.push(JitType::I32);
            }
            OpCode::MulInt => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().imul(a, b));
                cur_tys.push(JitType::I32);
            }
            OpCode::BitAndInt => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().band(a, b));
                cur_tys.push(JitType::I32);
            }
            OpCode::AddNum(k) => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                let (v, ty) = match NumKind::from_u8(k).unwrap() {
                    NumKind::Int => (builder.ins().iadd(a, b), JitType::I32),
                    NumKind::Long => (builder.ins().iadd(a, b), JitType::I64),
                    NumKind::Double => (builder.ins().fadd(a, b), JitType::F64),
                    _ => unreachable!(),
                };
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::SubNum(k) => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                let (v, ty) = match NumKind::from_u8(k).unwrap() {
                    NumKind::Int => (builder.ins().isub(a, b), JitType::I32),
                    NumKind::Long => (builder.ins().isub(a, b), JitType::I64),
                    NumKind::Double => (builder.ins().fsub(a, b), JitType::F64),
                    _ => unreachable!(),
                };
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::MulNum(k) => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                let (v, ty) = match NumKind::from_u8(k).unwrap() {
                    NumKind::Int => (builder.ins().imul(a, b), JitType::I32),
                    NumKind::Long => (builder.ins().imul(a, b), JitType::I64),
                    NumKind::Double => (builder.ins().fmul(a, b), JitType::F64),
                    _ => unreachable!(),
                };
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::DivNum(_) => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().fdiv(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::NegNum(k) => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                let (v, ty) = match NumKind::from_u8(k).unwrap() {
                    NumKind::Int => (builder.ins().ineg(a), JitType::I32),
                    NumKind::Long => (builder.ins().ineg(a), JitType::I64),
                    NumKind::Double => (builder.ins().fneg(a), JitType::F64),
                    _ => unreachable!(),
                };
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::CastNum(from_u8, to_u8) => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                let from_k = NumKind::from_u8(from_u8).unwrap();
                let to_k = NumKind::from_u8(to_u8).unwrap();
                let (v, ty) = match (from_k, to_k) {
                    (NumKind::Int, NumKind::Int) => (a, JitType::I32),
                    (NumKind::Long, NumKind::Long) => (a, JitType::I64),
                    (NumKind::Double, NumKind::Double) => (a, JitType::F64),
                    (NumKind::Int, NumKind::Long) => {
                        (builder.ins().sextend(types::I64, a), JitType::I64)
                    }
                    (NumKind::Long, NumKind::Int) => {
                        (builder.ins().ireduce(types::I32, a), JitType::I32)
                    }
                    (NumKind::Int | NumKind::Long, NumKind::Double) => {
                        (builder.ins().fcvt_from_sint(types::F64, a), JitType::F64)
                    }
                    (NumKind::Double, NumKind::Int) => {
                        (builder.ins().fcvt_to_sint_sat(types::I32, a), JitType::I32)
                    }
                    (NumKind::Double, NumKind::Long) => {
                        (builder.ins().fcvt_to_sint_sat(types::I64, a), JitType::I64)
                    }
                    _ => unreachable!(),
                };
                cur_vals.push(v);
                cur_tys.push(ty);
            }
            OpCode::AddDouble => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().fadd(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::SubDouble => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().fsub(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::MulDouble => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().fmul(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::DivDouble => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                cur_vals.push(builder.ins().fdiv(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::NegDouble => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_vals.push(builder.ins().fneg(a));
                cur_tys.push(JitType::F64);
            }
            OpCode::SqrtDouble => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_vals.push(builder.ins().sqrt(a));
                cur_tys.push(JitType::F64);
            }
            OpCode::LtInt | OpCode::LeInt | OpCode::GtInt | OpCode::GeInt => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                let cc = match op {
                    OpCode::LtInt => IntCC::SignedLessThan,
                    OpCode::LeInt => IntCC::SignedLessThanOrEqual,
                    OpCode::GtInt => IntCC::SignedGreaterThan,
                    OpCode::GeInt => IntCC::SignedGreaterThanOrEqual,
                    _ => unreachable!(),
                };
                cur_vals.push(builder.ins().icmp(cc, a, b));
                cur_tys.push(JitType::Bool);
            }
            OpCode::LtDouble | OpCode::LeDouble | OpCode::GtDouble | OpCode::GeDouble => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                let cc = match op {
                    OpCode::LtDouble => FloatCC::LessThan,
                    OpCode::LeDouble => FloatCC::LessThanOrEqual,
                    OpCode::GtDouble => FloatCC::GreaterThan,
                    OpCode::GeDouble => FloatCC::GreaterThanOrEqual,
                    _ => unreachable!(),
                };
                cur_vals.push(builder.ins().fcmp(cc, a, b));
                cur_tys.push(JitType::Bool);
            }
            OpCode::Not => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_vals.push(builder.ins().icmp_imm_s(IntCC::Equal, a, 0));
                cur_tys.push(JitType::Bool);
            }
            OpCode::IncLocalInt(slot, delta) | OpCode::IncLocalLong(slot, delta) => {
                let var = vars[slot as usize].expect("declared var");
                let v = builder.use_var(var);
                let next = builder.ins().iadd_imm_s(v, i64::from(delta));
                builder.def_var(var, next);
            }
            OpCode::AddLocalIntConst(slot, k) => {
                let var = vars[slot as usize].expect("declared var");
                let v = builder.use_var(var);
                cur_vals.push(builder.ins().iadd_imm_s(v, i64::from(k)));
                cur_tys.push(JitType::I32);
            }
            OpCode::BitAndLocalIntConst(slot, mask) => {
                let var = vars[slot as usize].expect("declared var");
                let v = builder.use_var(var);
                cur_vals.push(builder.ins().band_imm_s(v, i64::from(mask)));
                cur_tys.push(JitType::I32);
            }
            OpCode::AddAssignLocalInt(dst, src) => {
                let dvar = vars[dst as usize].expect("declared var");
                let svar = vars[src as usize].expect("declared var");
                let dval = builder.use_var(dvar);
                let sval = builder.use_var(svar);
                let sum = builder.ins().iadd(dval, sval);
                builder.def_var(dvar, sum);
            }
            OpCode::AddLocalsDouble(a, b) => {
                let va = builder.use_var(vars[a as usize].unwrap());
                let vb = builder.use_var(vars[b as usize].unwrap());
                cur_vals.push(builder.ins().fadd(va, vb));
                cur_tys.push(JitType::F64);
            }
            OpCode::SubLocalsDouble(a, b) => {
                let va = builder.use_var(vars[a as usize].unwrap());
                let vb = builder.use_var(vars[b as usize].unwrap());
                cur_vals.push(builder.ins().fsub(va, vb));
                cur_tys.push(JitType::F64);
            }
            OpCode::MulLocalsDouble(a, b) => {
                let va = builder.use_var(vars[a as usize].unwrap());
                let vb = builder.use_var(vars[b as usize].unwrap());
                cur_vals.push(builder.ins().fmul(va, vb));
                cur_tys.push(JitType::F64);
            }
            OpCode::AddLocalDouble(s) => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                let b = builder.use_var(vars[s as usize].unwrap());
                cur_vals.push(builder.ins().fadd(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::SubLocalDouble(s) => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                let b = builder.use_var(vars[s as usize].unwrap());
                cur_vals.push(builder.ins().fsub(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::MulLocalDouble(s) => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                let b = builder.use_var(vars[s as usize].unwrap());
                cur_vals.push(builder.ins().fmul(a, b));
                cur_tys.push(JitType::F64);
            }
            OpCode::AddMulLocalsDouble(a, b) => {
                let top = cur_vals.pop().unwrap();
                cur_tys.pop();
                let va = builder.use_var(vars[a as usize].unwrap());
                let vb = builder.use_var(vars[b as usize].unwrap());
                let prod = builder.ins().fmul(va, vb);
                cur_vals.push(builder.ins().fadd(top, prod));
                cur_tys.push(JitType::F64);
            }
            OpCode::SubMulLocalsDouble(a, b) => {
                let top = cur_vals.pop().unwrap();
                cur_tys.pop();
                let va = builder.use_var(vars[a as usize].unwrap());
                let vb = builder.use_var(vars[b as usize].unwrap());
                let prod = builder.ins().fmul(va, vb);
                cur_vals.push(builder.ins().fsub(top, prod));
                cur_tys.push(JitType::F64);
            }
            OpCode::MulConstLocalDouble(ci, s) => {
                let Constant::Num(NumVal::Double(cval)) = chunk.constants[ci as usize] else {
                    unreachable!()
                };
                let c = builder.ins().f64const(cval);
                let v = builder.use_var(vars[s as usize].unwrap());
                cur_vals.push(builder.ins().fmul(c, v));
                cur_tys.push(JitType::F64);
            }
            OpCode::StoreAddLocalDouble(dst, rhs) => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                let b = builder.use_var(vars[rhs as usize].unwrap());
                let sum = builder.ins().fadd(a, b);
                builder.def_var(vars[dst as usize].unwrap(), sum);
            }
            OpCode::Jump(t) => {
                let tblk = block_at[t as usize].expect("target block");
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().jump(tblk, &bargs);
                prev_terminated = true;
            }
            OpCode::JumpIfFalse(t) => {
                let cond = cur_vals.pop().unwrap();
                cur_tys.pop();
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::JumpIfTrue(t) => {
                let cond = cur_vals.pop().unwrap();
                cur_tys.pop();
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, tblk, &bargs, cont, &[]);
                builder.switch_to_block(cont);
            }
            OpCode::JumpIfFalseKeep(t) => {
                let cond = *cur_vals.last().unwrap();
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::JumpIfTrueKeep(t) => {
                let cond = *cur_vals.last().unwrap();
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, tblk, &bargs, cont, &[]);
                builder.switch_to_block(cont);
            }
            OpCode::LtIntJumpIfFalse(t) | OpCode::LeIntJumpIfFalse(t) => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                let cc = if matches!(op, OpCode::LtIntJumpIfFalse(_)) {
                    IntCC::SignedLessThan
                } else {
                    IntCC::SignedLessThanOrEqual
                };
                let cond = builder.ins().icmp(cc, a, b);
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::LtDoubleJumpIfFalse(t) | OpCode::LeDoubleJumpIfFalse(t) => {
                let b = cur_vals.pop().unwrap();
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                cur_tys.pop();
                let cc = if matches!(op, OpCode::LtDoubleJumpIfFalse(_)) {
                    FloatCC::LessThan
                } else {
                    FloatCC::LessThanOrEqual
                };
                let cond = builder.ins().fcmp(cc, a, b);
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::LeDoubleConstJumpIfFalse(ci, t) => {
                let a = cur_vals.pop().unwrap();
                cur_tys.pop();
                let Constant::Num(NumVal::Double(cval)) = chunk.constants[ci as usize] else {
                    unreachable!()
                };
                let b = builder.ins().f64const(cval);
                let cond = builder.ins().fcmp(FloatCC::LessThanOrEqual, a, b);
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::LtLocalsIntJumpIfFalse(a, b, t) | OpCode::LeLocalsIntJumpIfFalse(a, b, t) => {
                let va = builder.use_var(vars[a as usize].unwrap());
                let vb = builder.use_var(vars[b as usize].unwrap());
                let cc = if matches!(op, OpCode::LtLocalsIntJumpIfFalse(_, _, _)) {
                    IntCC::SignedLessThan
                } else {
                    IntCC::SignedLessThanOrEqual
                };
                let cond = builder.ins().icmp(cc, va, vb);
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::LeLocalIntConstJumpIfFalse(a, c, t) => {
                let va = builder.use_var(vars[a as usize].unwrap());
                let cond = builder
                    .ins()
                    .icmp_imm_s(IntCC::SignedLessThanOrEqual, va, i64::from(c));
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::LtLocalIntConstIdxJumpIfFalse(a, ci, t)
            | OpCode::LeLocalIntConstIdxJumpIfFalse(a, ci, t) => {
                let va = builder.use_var(vars[a as usize].unwrap());
                let Constant::Num(NumVal::Int(cval)) = chunk.constants[ci as usize] else {
                    unreachable!()
                };
                let cc = if matches!(op, OpCode::LtLocalIntConstIdxJumpIfFalse(_, _, _)) {
                    IntCC::SignedLessThan
                } else {
                    IntCC::SignedLessThanOrEqual
                };
                let cond = builder.ins().icmp_imm_s(cc, va, i64::from(cval));
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(cond, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::NewArray(tag) => {
                let size = cur_vals.pop().unwrap();
                cur_tys.pop();
                let tag_v = builder.ins().iconst(types::I32, i64::from(tag));
                let call = builder.ins().call(fn_new_array, &[ctx_ptr, size, tag_v]);
                let obj = builder.inst_results(call)[0];
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                cur_vals.push(obj);
                cur_tys.push(JitType::ObjRef);
            }
            OpCode::NewInstance(cid) => {
                let cid_v = builder.ins().iconst(types::I32, i64::from(cid));
                let call = builder.ins().call(fn_new_instance, &[ctx_ptr, cid_v]);
                let obj = builder.inst_results(call)[0];
                cur_vals.push(obj);
                cur_tys.push(JitType::ObjRef);
            }
            OpCode::MakeArray(count) => {
                let cnt = count as usize;
                let base = cur_vals.len() - cnt;
                let slot = builder.create_sized_stack_slot(ir::StackSlotData::new(
                    ir::StackSlotKind::ExplicitSlot,
                    ((cnt.max(1)) * 4) as u32,
                    2,
                ));
                for idx in 0..cnt {
                    builder
                        .ins()
                        .stack_store(ptr_ty, cur_vals[base + idx], slot, (idx * 4) as i32);
                }
                cur_vals.truncate(base);
                cur_tys.truncate(base);
                let arr_ptr = builder.ins().stack_addr(ptr_ty, slot, 0);
                let cnt_v = builder.ins().iconst(types::I32, cnt as i64);
                let call = builder
                    .ins()
                    .call(fn_make_array_objs, &[ctx_ptr, arr_ptr, cnt_v]);
                let arr_obj = builder.inst_results(call)[0];
                cur_vals.push(arr_obj);
                cur_tys.push(JitType::ObjRef);
            }
            OpCode::ArrayLen => {
                let arr = cur_vals.pop().unwrap();
                cur_tys.pop();
                let call = builder.ins().call(fn_array_len, &[ctx_ptr, arr]);
                let alen = builder.inst_results(call)[0];
                builder.ins().call(fn_release_obj, &[ctx_ptr, arr]);
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                cur_vals.push(alen);
                cur_tys.push(JitType::I32);
            }
            OpCode::GetLocalIndex(arr_s, idx_s) => {
                let elem_ty = inferred.call_rets[pc].expect("elem type inferred");
                let arr_v = builder.use_var(vars[arr_s as usize].unwrap());
                let idx_v = builder.use_var(vars[idx_s as usize].unwrap());
                let res_v = if elem_ty == JitType::Bool {
                    let call = builder
                        .ins()
                        .call(fn_array_get_bool, &[ctx_ptr, arr_v, idx_v]);
                    let b32 = builder.inst_results(call)[0];
                    check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                    builder.ins().icmp_imm_s(IntCC::NotEqual, b32, 0)
                } else {
                    let call = builder
                        .ins()
                        .call(fn_array_get_obj, &[ctx_ptr, arr_v, idx_v]);
                    let obj = builder.inst_results(call)[0];
                    check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                    obj
                };
                cur_vals.push(res_v);
                cur_tys.push(elem_ty);
            }
            OpCode::GetLocalIndexPop(arr_s) => {
                let elem_ty = inferred.call_rets[pc].expect("elem type inferred");
                let idx_v = cur_vals.pop().unwrap();
                cur_tys.pop();
                let arr_v = builder.use_var(vars[arr_s as usize].unwrap());
                let res_v = if elem_ty == JitType::Bool {
                    let call = builder
                        .ins()
                        .call(fn_array_get_bool, &[ctx_ptr, arr_v, idx_v]);
                    let b32 = builder.inst_results(call)[0];
                    check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                    builder.ins().icmp_imm_s(IntCC::NotEqual, b32, 0)
                } else {
                    let call = builder
                        .ins()
                        .call(fn_array_get_obj, &[ctx_ptr, arr_v, idx_v]);
                    let obj = builder.inst_results(call)[0];
                    check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                    obj
                };
                cur_vals.push(res_v);
                cur_tys.push(elem_ty);
            }
            OpCode::GetLocalIndexJumpIfFalse(arr_s, idx_s, t) => {
                let arr_v = builder.use_var(vars[arr_s as usize].unwrap());
                let idx_v = builder.use_var(vars[idx_s as usize].unwrap());
                let call = builder
                    .ins()
                    .call(fn_array_get_bool, &[ctx_ptr, arr_v, idx_v]);
                let b32 = builder.inst_results(call)[0];
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                let tblk = block_at[t as usize].expect("target block");
                let cont = builder.create_block();
                let bargs: Vec<BlockArg> = cur_vals.iter().map(|&v| v.into()).collect();
                builder.ins().brif(b32, cont, &[], tblk, &bargs);
                builder.switch_to_block(cont);
            }
            OpCode::StoreLocalIndexBool(arr_s, idx_s, bval) => {
                let arr_v = builder.use_var(vars[arr_s as usize].unwrap());
                let idx_v = builder.use_var(vars[idx_s as usize].unwrap());
                let bv = builder.ins().iconst(types::I32, i64::from(bval));
                builder
                    .ins()
                    .call(fn_array_set_bool, &[ctx_ptr, arr_v, idx_v, bv]);
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
            }
            OpCode::GetLocalField(obj_s, fidx) => {
                let obj_v = builder.use_var(vars[obj_s as usize].unwrap());
                let fv = builder.ins().iconst(types::I32, i64::from(fidx));
                let call = builder.ins().call(fn_get_field_f64, &[ctx_ptr, obj_v, fv]);
                let res = builder.inst_results(call)[0];
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                cur_vals.push(res);
                cur_tys.push(JitType::F64);
            }
            OpCode::SubLocalFieldsDouble(a_s, b_s, fidx) => {
                let av = builder.use_var(vars[a_s as usize].unwrap());
                let bv = builder.use_var(vars[b_s as usize].unwrap());
                let fv = builder.ins().iconst(types::I32, i64::from(fidx));
                let call = builder
                    .ins()
                    .call(fn_sub_fields_f64, &[ctx_ptr, av, bv, fv]);
                let res = builder.inst_results(call)[0];
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                cur_vals.push(res);
                cur_tys.push(JitType::F64);
            }
            OpCode::MulLocalAndFieldDouble(l_s, obj_s, fidx) => {
                let lv = builder.use_var(vars[l_s as usize].unwrap());
                let ov = builder.use_var(vars[obj_s as usize].unwrap());
                let fv = builder.ins().iconst(types::I32, i64::from(fidx));
                let call = builder.ins().call(fn_get_field_f64, &[ctx_ptr, ov, fv]);
                let fval = builder.inst_results(call)[0];
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                cur_vals.push(builder.ins().fmul(lv, fval));
                cur_tys.push(JitType::F64);
            }
            OpCode::AddAssignLocalFieldDouble(obj_s, fidx) => {
                let delta = cur_vals.pop().unwrap();
                cur_tys.pop();
                let ov = builder.use_var(vars[obj_s as usize].unwrap());
                let fv = builder.ins().iconst(types::I32, i64::from(fidx));
                builder
                    .ins()
                    .call(fn_add_field_f64, &[ctx_ptr, ov, fv, delta]);
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
            }
            OpCode::SubAssignLocalFieldDouble(obj_s, fidx) => {
                let delta = cur_vals.pop().unwrap();
                cur_tys.pop();
                let neg_delta = builder.ins().fneg(delta);
                let ov = builder.use_var(vars[obj_s as usize].unwrap());
                let fv = builder.ins().iconst(types::I32, i64::from(fidx));
                builder
                    .ins()
                    .call(fn_add_field_f64, &[ctx_ptr, ov, fv, neg_delta]);
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
            }
            OpCode::Call(target_fid, arity) => {
                let cnt = arity as usize;
                let base = cur_vals.len() - cnt;
                let rt = inferred.call_rets[pc].expect("call ret inferred");
                if target_fid == self_fid {
                    let mut cargs = Vec::with_capacity(1 + cnt);
                    cargs.push(ctx_ptr);
                    cargs.extend_from_slice(&cur_vals[base..]);
                    cur_vals.truncate(base);
                    cur_tys.truncate(base);
                    let call = builder.ins().call(self_fref, &cargs);
                    let res_v = if rt == JitType::Void {
                        builder.ins().iconst(types::I8, 0)
                    } else {
                        builder.inst_results(call)[0]
                    };
                    // Note: callee self-call already released its ObjRef args; on error we keep
                    // stack clean by releasing only the caller's remaining live stack items below `base`.
                    let has_err_byte =
                        builder.ins().load(types::I8, MemFlagsData::new(), ctx_ptr, 0);
                    let has_err = builder.ins().icmp_imm_s(IntCC::NotEqual, has_err_byte, 0);
                    let cont_blk = builder.create_block();
                    if cur_tys.iter().any(|t| *t == JitType::ObjRef) {
                        let cleanup = builder.create_block();
                        builder.ins().brif(has_err, cleanup, &[], cont_blk, &[]);
                        builder.switch_to_block(cleanup);
                        if rt == JitType::ObjRef {
                            builder.ins().call(fn_release_obj, &[ctx_ptr, res_v]);
                        }
                        for (&v, &t) in cur_vals.iter().zip(cur_tys.iter()) {
                            if t == JitType::ObjRef {
                                builder.ins().call(fn_release_obj, &[ctx_ptr, v]);
                            }
                        }
                        builder.ins().jump(err_exit_block, &[]);
                    } else {
                        let cleanup = builder.create_block();
                        if rt == JitType::ObjRef {
                            builder.ins().brif(has_err, cleanup, &[], cont_blk, &[]);
                            builder.switch_to_block(cleanup);
                            builder.ins().call(fn_release_obj, &[ctx_ptr, res_v]);
                            builder.ins().jump(err_exit_block, &[]);
                        } else {
                            builder.ins().brif(has_err, err_exit_block, &[], cont_blk, &[]);
                        }
                    }
                    builder.switch_to_block(cont_blk);
                    cur_vals.push(res_v);
                    cur_tys.push(rt);
                } else {
                    let mut packed_tags: u64 = 0;
                    for i in 0..cnt {
                        let t = cur_tys[base + i];
                        packed_tags |= (t as u64) << (i * 4);
                        let raw64 = match t {
                            JitType::I32 | JitType::ObjRef => {
                                builder.ins().uextend(types::I64, cur_vals[base + i])
                            }
                            JitType::I64 => cur_vals[base + i],
                            JitType::F64 => builder.ins().bitcast(
                                types::I64,
                                MemFlagsData::new(),
                                cur_vals[base + i],
                            ),
                            JitType::Bool | JitType::Void => {
                                builder.ins().uextend(types::I64, cur_vals[base + i])
                            }
                        };
                        builder
                            .ins()
                            .stack_store(ptr_ty, raw64, args_slot, (i * 8) as i32);
                    }
                    cur_vals.truncate(base);
                    cur_tys.truncate(base);

                    let fid_v = builder.ins().iconst(types::I32, i64::from(target_fid));
                    let args_ptr = builder.ins().stack_addr(ptr_ty, args_slot, 0);
                    let tags_v = builder.ins().iconst(types::I64, packed_tags as i64);
                    let arity_v = builder.ins().iconst(types::I32, i64::from(arity));
                    let rtag_v = builder.ins().iconst(types::I32, i64::from(rt as u8));
                    let ret_ptr = builder.ins().stack_addr(ptr_ty, ret_slot, 0);
                    builder.ins().call(
                        fn_call_vm_func,
                        &[ctx_ptr, fid_v, args_ptr, tags_v, arity_v, rtag_v, ret_ptr],
                    );
                    check_error_and_continue(&mut builder, &cur_vals, &cur_tys);

                    let res_v = if rt == JitType::Void {
                        builder.ins().iconst(types::I8, 0)
                    } else {
                        let r64 = builder
                            .ins()
                            .stack_load(ptr_ty, types::I64, ret_slot, 0);
                        match rt {
                            JitType::I32 | JitType::ObjRef => {
                                builder.ins().ireduce(types::I32, r64)
                            }
                            JitType::I64 => r64,
                            JitType::F64 => {
                                builder.ins().bitcast(types::F64, MemFlagsData::new(), r64)
                            }
                            JitType::Bool => builder.ins().ireduce(types::I8, r64),
                            JitType::Void => unreachable!(),
                        }
                    };
                    cur_vals.push(res_v);
                    cur_tys.push(rt);
                }
            }
            OpCode::CallInterface(iid, midx, 1) => {
                let recv = cur_vals.pop().unwrap();
                cur_tys.pop();
                let cfid_v = builder.ins().iconst(types::I32, i64::from(self_fid));
                let pc_v = builder.ins().iconst(types::I32, pc as i64);
                let iid_v = builder.ins().iconst(types::I32, i64::from(iid));
                let midx_v = builder.ins().iconst(types::I32, i64::from(midx));
                let call = builder.ins().call(
                    fn_call_iface_f64_1,
                    &[ctx_ptr, cfid_v, pc_v, iid_v, midx_v, recv],
                );
                let res = builder.inst_results(call)[0];
                check_error_and_continue(&mut builder, &cur_vals, &cur_tys);
                cur_vals.push(res);
                cur_tys.push(JitType::F64);
            }
            OpCode::Return => {
                let rv = cur_vals.pop().unwrap();
                let rty = cur_tys.pop().unwrap();
                emit_release_all_locals(&mut builder);
                if inferred.has_self_call {
                    builder.ins().store(MemFlagsData::new(), saved_depth, ctx_ptr, 4);
                }
                debug_assert_eq!(rty, inferred.ret_type);
                builder.ins().return_(&[rv]);
                prev_terminated = true;
            }
            OpCode::ReturnLocal(slot) => {
                let rty = inferred.ret_type;
                let var = vars[slot as usize].expect("declared var");
                let rv = builder.use_var(var);
                if rty == JitType::ObjRef {
                    builder.ins().call(fn_retain_obj, &[ctx_ptr, rv]);
                }
                emit_release_all_locals(&mut builder);
                if inferred.has_self_call {
                    builder.ins().store(MemFlagsData::new(), saved_depth, ctx_ptr, 4);
                }
                builder.ins().return_(&[rv]);
                prev_terminated = true;
            }
            OpCode::ReturnVoid => {
                emit_release_all_locals(&mut builder);
                if inferred.has_self_call {
                    builder.ins().store(MemFlagsData::new(), saved_depth, ctx_ptr, 4);
                }
                builder.ins().return_(&[]);
                prev_terminated = true;
            }
            other => {
                return Err(format!("unsupported opcode in Cranelift JIT: {:?}", other));
            }
        }
    }

    builder.seal_all_blocks();
    builder.finalize(target_cfg);
    Ok(())
}

fn emit_trampoline_ir(
    param_types: &[JitType],
    ret_type: JitType,
    internal_id: FuncId,
    module: &mut JITModule,
    ctx: &mut cranelift_codegen::Context,
    fb_ctx: &mut FunctionBuilderContext,
) {
    let target_cfg = module.target_config();
    let internal_fref = module.declare_func_in_func(internal_id, &mut ctx.func);
    let mut builder = FunctionBuilder::new(&mut ctx.func, fb_ctx);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);

    let params = builder.block_params(entry).to_vec();
    let ctx_ptr = params[0];
    let args_ptr = params[1];
    let ret_ptr = params[2];

    let mut call_args = Vec::with_capacity(1 + param_types.len());
    call_args.push(ctx_ptr);
    for (idx, &pt) in param_types.iter().enumerate() {
        let raw64 = builder
            .ins()
            .load(types::I64, MemFlagsData::new(), args_ptr, (idx * 8) as i32);
        let arg = match pt {
            JitType::I32 | JitType::ObjRef => builder.ins().ireduce(types::I32, raw64),
            JitType::I64 => raw64,
            JitType::F64 => builder.ins().bitcast(types::F64, MemFlagsData::new(), raw64),
            JitType::Bool => builder.ins().ireduce(types::I8, raw64),
            JitType::Void => unreachable!(),
        };
        call_args.push(arg);
    }

    let call = builder.ins().call(internal_fref, &call_args);
    if ret_type != JitType::Void {
        let res = builder.inst_results(call)[0];
        let out64 = match ret_type {
            JitType::I32 | JitType::ObjRef => builder.ins().uextend(types::I64, res),
            JitType::I64 => res,
            JitType::F64 => builder.ins().bitcast(types::I64, MemFlagsData::new(), res),
            JitType::Bool => builder.ins().uextend(types::I64, res),
            JitType::Void => unreachable!(),
        };
        builder
            .ins()
            .store(MemFlagsData::new(), out64, ret_ptr, 0);
    }
    builder.ins().return_(&[]);
    builder.seal_all_blocks();
    builder.finalize(target_cfg);
}
