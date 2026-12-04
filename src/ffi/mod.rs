#![deny(unsafe_op_in_unsafe_fn)]

pub mod callback;
pub mod marshal;
pub mod types;

use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

use libffi::middle::{Cif, CodePtr};
use libloading::{Library, Symbol};

use crate::bytecode::ClassMeta;
use crate::heap::ObjId;
use crate::types::{ExternMeta, FfiCallbackSig, FfiType, VariadicCallSig};
use crate::value::Value;

use self::callback::{read_native_cstr, ActiveVmGuard, ClosureAlloc};

pub struct FfiRuntime {
    // Keep `symbols` and `pinned_callbacks` before `libraries` so Drop clears them before libraries unload.
    symbols: HashMap<u16, *const c_void>,
    cifs: HashMap<u16, Rc<Cif>>,
    var_cifs: HashMap<u16, Rc<Cif>>,
    pinned_callbacks: HashMap<u64, ClosureAlloc>,
    next_cb_id: u64,
    marshal_allocs: HashMap<usize, Layout>,
    libraries: HashMap<String, Library>,
    pub last_os_error: i32,
}

impl Default for FfiRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl FfiRuntime {
    pub fn new() -> Self {
        Self {
            symbols: HashMap::new(),
            cifs: HashMap::new(),
            var_cifs: HashMap::new(),
            pinned_callbacks: HashMap::new(),
            next_cb_id: 1,
            marshal_allocs: HashMap::new(),
            libraries: HashMap::new(),
            last_os_error: 0,
        }
    }

    pub(crate) fn select_library(meta: &ExternMeta) -> Result<String, String> {
        #[cfg(target_os = "windows")]
        let platform = &meta.lib_windows;
        #[cfg(target_os = "linux")]
        let platform = &meta.lib_linux;
        #[cfg(target_os = "macos")]
        let platform = &meta.lib_macos;
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        let platform: &Option<String> = &None;

        platform
            .clone()
            .or_else(|| meta.lib_default.clone())
            .ok_or_else(|| {
                format!(
                    "no library configured in [Extern(...)] for '{}' on {}",
                    meta.name,
                    current_os_name()
                )
            })
    }

    pub(crate) fn resolve_extern_entry(
        &mut self,
        extern_id: u16,
        meta: &ExternMeta,
        classes: &[ClassMeta],
    ) -> Result<(CodePtr, Rc<Cif>), String> {
        let ptr = self.resolve_symbol(extern_id, meta)?;
        if !self.cifs.contains_key(&extern_id) {
            let cif = types::build_fixed_cif(meta, classes)?;
            self.cifs.insert(extern_id, Rc::new(cif));
        }
        let cif = self.cifs.get(&extern_id).expect("inserted cif").clone();
        Ok((CodePtr::from_ptr(ptr), cif))
    }

    pub(crate) fn resolve_variadic_entry(
        &mut self,
        vsig_id: u16,
        vsig: &VariadicCallSig,
        meta: &ExternMeta,
        classes: &[ClassMeta],
    ) -> Result<(CodePtr, Rc<Cif>), String> {
        let ptr = self.resolve_symbol(vsig.extern_id, meta)?;
        if !self.var_cifs.contains_key(&vsig_id) {
            let cif = types::build_variadic_cif(meta, &vsig.vararg_types, classes)?;
            self.var_cifs.insert(vsig_id, Rc::new(cif));
        }
        let cif = self.var_cifs.get(&vsig_id).expect("inserted var_cif").clone();
        Ok((CodePtr::from_ptr(ptr), cif))
    }

    fn resolve_symbol(&mut self, extern_id: u16, meta: &ExternMeta) -> Result<*const c_void, String> {
        if let Some(&ptr) = self.symbols.get(&extern_id) {
            return Ok(ptr);
        }
        let lib_name = Self::select_library(meta)?;
        if !self.libraries.contains_key(&lib_name) {
            // SAFETY: Loading a native dynamic library after `Permission::FfiLoad` check has passed.
            // Errors (missing library, bad image) are caught cleanly and returned as `Err` -> `FfiException`.
            let lib = unsafe { Library::new(&lib_name) }.map_err(|e| {
                format!(
                    "failed to load native library '{}' for extern '{}': {}",
                    lib_name, meta.name, e
                )
            })?;
            self.libraries.insert(lib_name.clone(), lib);
        }
        let lib = self.libraries.get(&lib_name).expect("loaded library");
        let mut sym_bytes = meta.symbol.as_bytes().to_vec();
        sym_bytes.push(0);
        // SAFETY: Look up symbol address as function entry point inside kept-alive `Library`.
        let sym: Symbol<'_, unsafe extern "C" fn()> = unsafe { lib.get(&sym_bytes) }.map_err(|e| {
            format!(
                "symbol '{}' not found in library '{}' for extern '{}': {}",
                meta.symbol, lib_name, meta.name, e
            )
        })?;
        let raw_ptr = (*sym) as *const c_void;
        if raw_ptr.is_null() {
            return Err(format!(
                "resolved null symbol '{}' in library '{}'",
                meta.symbol, lib_name
            ));
        }
        self.symbols.insert(extern_id, raw_ptr);
        Ok(raw_ptr)
    }

    pub(crate) fn pin_callback(
        &mut self,
        closure_obj: ObjId,
        sig_id: u16,
        sig: &FfiCallbackSig,
        classes: &[ClassMeta],
    ) -> Result<(u64, isize), String> {
        let cif = types::build_callback_cif(sig, classes)?;
        let alloc = ClosureAlloc::new(cif, closure_obj, sig_id)?;
        let code_ptr = alloc.code_ptr() as isize;
        let id = self.next_cb_id;
        self.next_cb_id += 1;
        self.pinned_callbacks.insert(id, alloc);
        Ok((id, code_ptr))
    }

    pub(crate) fn free_pinned_callback(&mut self, handle_id: u64) {
        self.pinned_callbacks.remove(&handle_id);
    }

    pub(crate) fn marshal_alloc(&mut self, size: i32) -> Result<isize, String> {
        if size < 0 {
            return Err(format!("Marshal.Alloc size cannot be negative ({})", size));
        }
        let alloc_size = (size as usize).max(1);
        let layout = Layout::from_size_align(alloc_size, 16)
            .map_err(|_| format!("invalid Marshal.Alloc size {}", size))?;
        // SAFETY: `alloc_size >= 1` and alignment 16 is valid; returned pointer is tracked in `marshal_allocs`.
        let ptr = unsafe { alloc_zeroed(layout) };
        if ptr.is_null() {
            return Err(format!("Marshal.Alloc({}) failed out of memory", size));
        }
        self.marshal_allocs.insert(ptr as usize, layout);
        Ok(ptr as isize)
    }

    pub(crate) fn marshal_free(&mut self, ptr: isize) -> Result<(), String> {
        if ptr == 0 {
            return Ok(());
        }
        let addr = ptr as usize;
        let Some(layout) = self.marshal_allocs.remove(&addr) else {
            return Err(format!(
                "Marshal.Free(0x{:x}) called on invalid, untracked, or already freed pointer",
                addr
            ));
        };
        // SAFETY: `addr` and `layout` came directly from our own `alloc_zeroed` call above.
        unsafe { dealloc(addr as *mut u8, layout) };
        Ok(())
    }

    pub(crate) fn marshal_read_bytes(&self, ptr: isize, len: i32) -> Result<Vec<Value>, String> {
        if len < 0 {
            return Err(format!("Marshal.ReadBytes length cannot be negative ({})", len));
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        if ptr == 0 {
            return Err("Marshal.ReadBytes called on null pointer".to_string());
        }
        let n = len as usize;
        // SAFETY: Caller has granted `ffi.memory` and provided non-null native pointer + byte length.
        let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, n) };
        Ok(slice.iter().copied().map(Value::Byte).collect())
    }

    pub(crate) fn marshal_write_bytes(&self, ptr: isize, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        if ptr == 0 {
            return Err("Marshal.WriteBytes called on null pointer".to_string());
        }
        // SAFETY: Caller has granted `ffi.memory` and provided non-null writable destination address.
        let dst = unsafe { std::slice::from_raw_parts_mut(ptr as *mut u8, bytes.len()) };
        dst.copy_from_slice(bytes);
        Ok(())
    }

    pub(crate) fn marshal_ptr_to_string_utf8(&self, ptr: isize) -> Result<Option<String>, String> {
        if ptr == 0 {
            return Ok(None);
        }
        // SAFETY: Caller has granted `ffi.memory` and provided native UTF-8 C string pointer.
        let s = unsafe { read_native_cstr(ptr as *const c_void, crate::types::FfiCharSet::Utf8)? };
        Ok(Some(s))
    }

    pub(crate) fn marshal_ptr_to_string_utf16(&self, ptr: isize) -> Result<Option<String>, String> {
        if ptr == 0 {
            return Ok(None);
        }
        // SAFETY: Caller has granted `ffi.memory` and provided native UTF-16 C string pointer.
        let s = unsafe { read_native_cstr(ptr as *const c_void, crate::types::FfiCharSet::Utf16)? };
        Ok(Some(s))
    }
}

impl Drop for FfiRuntime {
    fn drop(&mut self) {
        self.symbols.clear();
        self.cifs.clear();
        self.var_cifs.clear();
        self.pinned_callbacks.clear();
        for (addr, layout) in self.marshal_allocs.drain() {
            // SAFETY: every entry was allocated in `marshal_alloc` and not yet freed.
            unsafe { dealloc(addr as *mut u8, layout) };
        }
        self.libraries.clear();
    }
}

pub(crate) fn invoke_cif_guarded(
    vm: &mut crate::vm::Vm,
    cif: &Cif,
    code_ptr: CodePtr,
    prepared: &marshal::PreparedCall,
    ret_ty: &FfiType,
) -> Result<(Value, i32), String> {
    let struct_size = match ret_ty {
        FfiType::Struct(cid) => vm
            .classes
            .get(*cid as usize)
            .and_then(|c| c.layout.as_ref())
            .map(|l| l.size as usize)
            .ok_or_else(|| format!("missing [Layout(C)] on return struct class#{}", cid))?,
        _ => 0,
    };
    let (raw, err) = {
        let _guard = ActiveVmGuard::enter(vm);
        let args = prepared.libffi_args();
        // SAFETY: `cif`, `code_ptr`, and `prepared` have been validated and kept alive for the call; `_guard` ensures callbacks re-enter `vm` on the same thread cleanly.
        unsafe { marshal::call_cif_raw(cif, code_ptr, &args, ret_ty, struct_size) }
    };
    let val = marshal::decode_raw_result(raw, ret_ty, &vm.classes)?;
    Ok((val, err))
}

pub(crate) fn current_os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        std::env::consts::OS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::{ClassMeta, CompiledProgram, FunctionChunk, OpCode};
    use crate::heap::HeapObject;
    use crate::permissions::{PermissionManifest, PermissionPolicy};
    use crate::types::{ClassKind, NumKind, NumVal, StructLayoutInfo, StructLayoutKind};
    use crate::value::{ClosureVal, DefaultTag, StructVal};
    use crate::vm::Vm;

    #[repr(C)]
    #[derive(Debug, Copy, Clone, PartialEq)]
    struct TestInner {
        a: i32,
        b: i32,
    }

    #[repr(C)]
    #[derive(Debug, Copy, Clone, PartialEq)]
    struct TestOuter {
        inner: TestInner,
        c: i64,
    }

    extern "C" fn add_outer(o: TestOuter, delta: i32) -> TestOuter {
        TestOuter {
            inner: TestInner {
                a: o.inner.a + delta,
                b: o.inner.b + delta * 2,
            },
            c: o.c + delta as i64 * 10,
        }
    }

    extern "C" fn mix_many_args(
        a: i8,
        b: u16,
        c: i32,
        d: i64,
        e: f32,
        f: f64,
        g: i32,
        h: f64,
        flag: u8,
        k: i16,
    ) -> f64 {
        let base = a as f64 + b as f64 + c as f64 + d as f64 + e as f64 + f + g as f64 + h + k as f64;
        if flag != 0 { base + 100.0 } else { base }
    }

    extern "C" fn promoted_vararg_target(tag: i32, p_int: i32, p_double: f64, p_bool: i32) -> f64 {
        tag as f64 + p_int as f64 + p_double + (p_bool * 10) as f64
    }

    extern "C" fn invoke_c_callback(cb_addr: usize, x: i32, y: i32) -> i32 {
        // SAFETY: `cb_addr` comes directly from `ClosureAlloc` with signature `(i32, i32) -> i32`.
        let cb: extern "C" fn(i32, i32) -> i32 = unsafe { std::mem::transmute(cb_addr) };
        cb(x, y)
    }

    fn test_struct_classes() -> Vec<ClassMeta> {
        let inner_meta = ClassMeta {
            name: "TestInner".to_string(),
            kind: ClassKind::Struct,
            layout: Some(StructLayoutInfo {
                kind: StructLayoutKind::C,
                size: 8,
                align: 4,
                field_offsets: vec![0, 4],
            }),
            field_names: vec!["a".to_string(), "b".to_string()],
            field_defaults: vec![DefaultTag::Num(NumKind::Int), DefaultTag::Num(NumKind::Int)],
            dtor_chain: Vec::new(),
            ancestors: vec![0],
            vtable: Vec::new(),
            iface_tables: Vec::new(),
        };
        let outer_meta = ClassMeta {
            name: "TestOuter".to_string(),
            kind: ClassKind::Struct,
            layout: Some(StructLayoutInfo {
                kind: StructLayoutKind::C,
                size: 16,
                align: 8,
                field_offsets: vec![0, 8],
            }),
            field_names: vec!["inner".to_string(), "c".to_string()],
            field_defaults: vec![DefaultTag::Struct(0), DefaultTag::Num(NumKind::Long)],
            dtor_chain: Vec::new(),
            ancestors: vec![1],
            vtable: Vec::new(),
            iface_tables: Vec::new(),
        };
        vec![inner_meta, outer_meta]
    }

    #[test]
    fn ffi_nested_by_value_struct_param_and_return() {
        let classes = test_struct_classes();
        let meta = ExternMeta {
            name: "add_outer".to_string(),
            symbol: "add_outer".to_string(),
            lib_default: None,
            lib_windows: None,
            lib_linux: None,
            lib_macos: None,
            charset: crate::types::FfiCharSet::Utf8,
            params: vec![FfiType::Struct(1), FfiType::Num(NumKind::Int)],
            return_ty: FfiType::Struct(1),
            is_variadic: false,
        };
        let cif = types::build_fixed_cif(&meta, &classes).expect("build nested struct cif");
        let mut vm = Vm::with_policy(PermissionPolicy::allow_all());
        vm.classes = classes.clone();

        let outer_val = Value::Struct(Box::new(StructVal {
            class_id: 1,
            fields: vec![
                Value::Struct(Box::new(StructVal {
                    class_id: 0,
                    fields: vec![Value::Int(10), Value::Int(20)],
                })),
                Value::Long(100),
            ],
        }));
        let args = [outer_val, Value::Int(3)];
        let prepared = marshal::prepare_args(&meta.params, &args, &classes, &[], &vm.heap)
            .expect("prepare nested struct args");
        let code = CodePtr::from_fun(unsafe {
            std::mem::transmute::<extern "C" fn(TestOuter, i32) -> TestOuter, unsafe extern "C" fn()>(add_outer)
        });
        let (ret, _) = invoke_cif_guarded(&mut vm, &cif, code, &prepared, &meta.return_ty)
            .expect("invoke add_outer");
        match ret {
            Value::Struct(sv) => {
                assert_eq!(sv.class_id, 1);
                assert!(matches!(sv.fields[1], Value::Long(130)));
                match &sv.fields[0] {
                    Value::Struct(inner) => {
                        assert!(matches!(
                            inner.fields.as_slice(),
                            [Value::Int(13), Value::Int(26)]
                        ));
                    }
                    other => panic!("expected nested inner struct, found {:?}", other),
                }
            }
            other => panic!("expected Outer struct return, found {:?}", other),
        }
    }

    #[test]
    fn ffi_ten_mixed_int_and_float_args() {
        let meta = ExternMeta {
            name: "mix_many_args".to_string(),
            symbol: "mix_many_args".to_string(),
            lib_default: None,
            lib_windows: None,
            lib_linux: None,
            lib_macos: None,
            charset: crate::types::FfiCharSet::Utf8,
            params: vec![
                FfiType::Num(NumKind::SByte),
                FfiType::Num(NumKind::UShort),
                FfiType::Num(NumKind::Int),
                FfiType::Num(NumKind::Long),
                FfiType::Num(NumKind::Float),
                FfiType::Num(NumKind::Double),
                FfiType::Num(NumKind::Int),
                FfiType::Num(NumKind::Double),
                FfiType::Bool,
                FfiType::Num(NumKind::Short),
            ],
            return_ty: FfiType::Num(NumKind::Double),
            is_variadic: false,
        };
        let cif = types::build_fixed_cif(&meta, &[]).expect("build 10-arg cif");
        let mut vm = Vm::with_policy(PermissionPolicy::allow_all());
        let args = vec![
            Value::SByte(-2),
            Value::UShort(5),
            Value::Int(10),
            Value::Long(20),
            Value::Float(1.5),
            Value::Double(2.5),
            Value::Int(30),
            Value::Double(4.0),
            Value::Bool(true),
            Value::Short(-4),
        ];
        let prepared = marshal::prepare_args(&meta.params, &args, &[], &[], &vm.heap)
            .expect("prepare 10 args");
        let code = CodePtr::from_fun(unsafe {
            std::mem::transmute::<
                extern "C" fn(i8, u16, i32, i64, f32, f64, i32, f64, u8, i16) -> f64,
                unsafe extern "C" fn(),
            >(mix_many_args)
        });
        let (ret, _) = invoke_cif_guarded(&mut vm, &cif, code, &prepared, &meta.return_ty)
            .expect("invoke 10 args");
        assert!(matches!(ret, Value::Double(v) if (v - 167.0).abs() < 1e-9));
    }

    #[test]
    fn ffi_variadic_cif_promoted_args() {
        let meta = ExternMeta {
            name: "promoted_vararg_target".to_string(),
            symbol: "promoted_vararg_target".to_string(),
            lib_default: None,
            lib_windows: None,
            lib_linux: None,
            lib_macos: None,
            charset: crate::types::FfiCharSet::Utf8,
            params: vec![FfiType::Num(NumKind::Int)],
            return_ty: FfiType::Num(NumKind::Double),
            is_variadic: true,
        };
        let varargs = vec![
            FfiType::Num(NumKind::Int),
            FfiType::Num(NumKind::Double),
            FfiType::Num(NumKind::Int),
        ];
        let cif = types::build_variadic_cif(&meta, &varargs, &[]).expect("build variadic cif");
        let mut vm = Vm::with_policy(PermissionPolicy::allow_all());
        let mut all_specs = meta.params.clone();
        all_specs.extend(varargs);
        let args = vec![
            Value::Int(1),
            Value::Short(4),
            Value::Float(2.5),
            Value::Bool(true),
        ];
        let prepared = marshal::prepare_args(&all_specs, &args, &[], &[], &vm.heap)
            .expect("prepare variadic promoted args");
        let code = CodePtr::from_fun(unsafe {
            std::mem::transmute::<extern "C" fn(i32, i32, f64, i32) -> f64, unsafe extern "C" fn()>(
                promoted_vararg_target,
            )
        });
        let (ret, _) = invoke_cif_guarded(&mut vm, &cif, code, &prepared, &meta.return_ty)
            .expect("invoke variadic cif");
        assert!(matches!(ret, Value::Double(v) if (v - 17.5).abs() < 1e-9));
    }

    #[test]
    fn ffi_callback_and_exception_without_unwinding_across_c() {
        let mut vm = Vm::with_policy(PermissionPolicy::allow_all());
        // Func 0: closure `(this_closure, x, y) => if x == 99 { throw "cb boom" } else { x + y }`
        let cb_chunk = FunctionChunk {
            name: "cb".to_string(),
            arity: 3,
            local_count: 3,
            has_receiver: false,
            code: vec![
                OpCode::GetLocal(1),
                OpCode::Const(0),
                OpCode::Eq,
                OpCode::JumpIfFalse(6),
                OpCode::Const(1),
                OpCode::Throw,
                OpCode::GetLocal(1),
                OpCode::GetLocal(2),
                OpCode::AddNum(NumKind::Int.to_u8()),
                OpCode::Return,
            ],
            lines: vec![1; 10],
            constants: vec![
                crate::bytecode::Constant::Num(NumVal::Int(99)),
                crate::bytecode::Constant::String(std::sync::Arc::new("cb boom".to_string())),
            ],
        };
        let caller_chunk = FunctionChunk {
            name: "main".to_string(),
            arity: 0,
            local_count: 0,
            has_receiver: false,
            code: vec![OpCode::ReturnVoid],
            lines: vec![1],
            constants: Vec::new(),
        };
        let compiled = CompiledProgram {
            classes: Vec::new(),
            enums: Vec::new(),
            functions: vec![cb_chunk, caller_chunk],
            global_count: 0,
            global_names: Vec::new(),
            script: None,
            entry_func: None,
            exception_class_id: 0,
            permission_denied_class_id: 1,
            ffi_exception_class_id: 2,
            externs: Vec::new(),
            variadic_sigs: Vec::new(),
            callback_sigs: vec![FfiCallbackSig {
                params: vec![FfiType::Num(NumKind::Int), FfiType::Num(NumKind::Int)],
                return_ty: FfiType::Num(NumKind::Int),
            }],
            std_imports: Vec::new(),
            manifest: PermissionManifest::empty(),
            optimized: false,
        };
        let _ = vm.run_program(compiled).expect("init vm");
        let cl_id = vm.heap.alloc(HeapObject::Closure(ClosureVal {
            func_id: 0,
            upvalues: Vec::new(),
        }));
        let sig = vm.callback_sigs[0].clone();
        let (handle_id, cb_ptr) = vm.ffi.pin_callback(cl_id, 0, &sig, &vm.classes).expect("pin cb");

        let ext_meta = ExternMeta {
            name: "invoke_c_callback".to_string(),
            symbol: "invoke_c_callback".to_string(),
            lib_default: None,
            lib_windows: None,
            lib_linux: None,
            lib_macos: None,
            charset: crate::types::FfiCharSet::Utf8,
            params: vec![
                FfiType::Num(NumKind::NUInt),
                FfiType::Num(NumKind::Int),
                FfiType::Num(NumKind::Int),
            ],
            return_ty: FfiType::Num(NumKind::Int),
            is_variadic: false,
        };
        let ext_cif = types::build_fixed_cif(&ext_meta, &[]).expect("ext cif");
        let ext_code = CodePtr::from_fun(unsafe {
            std::mem::transmute::<extern "C" fn(usize, i32, i32) -> i32, unsafe extern "C" fn()>(
                invoke_c_callback,
            )
        });

        // Push a synthetic caller frame so `stop_depth > 0` matches real execution.
        let mut fake_frame_entered = true;
        if let Err(_) = vm.enter_frame(crate::vm::ChunkRef::Func(1), 0, None) {
            fake_frame_entered = false;
        }
        assert!(fake_frame_entered);

        // Normal callback invocation
        let args_ok = [Value::NUInt(cb_ptr as usize), Value::Int(7), Value::Int(5)];
        let prep_ok = marshal::prepare_args(&ext_meta.params, &args_ok, &[], &[], &vm.heap).unwrap();
        let (ret_ok, _) = invoke_cif_guarded(&mut vm, &ext_cif, ext_code, &prep_ok, &ext_meta.return_ty)
            .expect("normal callback return");
        assert!(matches!(ret_ok, Value::Int(12)));
        assert!(vm.pending_callback_exception.is_none());

        // Exception inside callback: returns safely to Rust with pending_callback_exception set!
        let args_err = [Value::NUInt(cb_ptr as usize), Value::Int(99), Value::Int(1)];
        let prep_err = marshal::prepare_args(&ext_meta.params, &args_err, &[], &[], &vm.heap).unwrap();
        let (ret_err, _) = invoke_cif_guarded(&mut vm, &ext_cif, ext_code, &prep_err, &ext_meta.return_ty)
            .expect("exception captured cleanly across C");
        assert!(matches!(ret_err, Value::Int(0)));
        let exc = vm.pending_callback_exception.take().expect("captured callback exception");
        assert!(matches!(&exc, Value::String(s) if s.as_str() == "cb boom"));
        let _ = vm.release_value(exc);
        vm.ffi.free_pinned_callback(handle_id);
        let _ = vm.release_obj(cl_id);
    }
}
