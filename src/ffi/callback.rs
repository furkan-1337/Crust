use std::cell::Cell;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::thread::ThreadId;

use libffi::low::{closure_free, ffi_arg, ffi_cif, ffi_closure, ffi_sarg, try_closure_alloc};
use libffi::middle::{Cif, CodePtr};
use libffi::raw;

use crate::bytecode::ClassMeta;
use crate::heap::ObjId;
use crate::types::{FfiCharSet, FfiType, NumKind};
use crate::value::Value;
use crate::vm::numerics::{read_prim_from_bytes, read_struct_from_bytes, write_val_to_bytes};
use crate::vm::Vm;

use super::types::ffi_type_byte_size;

thread_local! {
    static ACTIVE_VM: Cell<*mut Vm> = const { Cell::new(std::ptr::null_mut()) };
    static ACTIVE_THREAD: Cell<Option<ThreadId>> = const { Cell::new(None) };
}

pub(crate) struct ActiveVmGuard {
    prev_vm: *mut Vm,
    prev_thread: Option<ThreadId>,
}

impl ActiveVmGuard {
    pub(crate) fn enter(vm: &mut Vm) -> Self {
        let prev_vm = ACTIVE_VM.replace(vm as *mut Vm);
        let prev_thread = ACTIVE_THREAD.replace(Some(std::thread::current().id()));
        Self {
            prev_vm,
            prev_thread,
        }
    }
}

impl Drop for ActiveVmGuard {
    fn drop(&mut self) {
        ACTIVE_VM.set(self.prev_vm);
        ACTIVE_THREAD.set(self.prev_thread);
    }
}

pub(crate) struct CallbackUserData {
    pub(crate) vm_thread: ThreadId,
    pub(crate) closure_obj: ObjId,
    pub(crate) sig_id: u16,
}

pub(crate) struct ClosureAlloc {
    closure: *mut ffi_closure,
    code_ptr: usize,
    _cif: Box<Cif>,
    userdata: *mut CallbackUserData,
}

impl ClosureAlloc {
    pub(crate) fn new(cif: Cif, closure_obj: ObjId, sig_id: u16) -> Result<Self, String> {
        let cif_box = Box::new(cif);
        let Some((closure, code)) = try_closure_alloc() else {
            return Err("failed to allocate libffi closure".to_string());
        };
        let ud = Box::into_raw(Box::new(CallbackUserData {
            vm_thread: std::thread::current().id(),
            closure_obj,
            sig_id,
        }));

        // SAFETY: `closure` was returned by `try_closure_alloc`, `cif_box` stays boxed & pinned
        // until `ClosureAlloc::drop`, `ud` stays valid until after `closure_free`, and `code.0` is
        // the writable code buffer returned paired with `closure`.
        let status = unsafe {
            raw::ffi_prep_closure_loc(
                closure.cast(),
                cif_box.as_raw_ptr(),
                Some(raw_callback_trampoline),
                ud.cast::<c_void>(),
                code.0,
            )
        };
        if status != raw::ffi_status_FFI_OK {
            // SAFETY: Clean up the allocated closure and userdata box on initialization error.
            unsafe {
                closure_free(closure);
                drop(Box::from_raw(ud));
            }
            return Err(format!("ffi_prep_closure_loc failed with status {}", status));
        }

        Ok(Self {
            closure,
            code_ptr: code.0 as usize,
            _cif: cif_box,
            userdata: ud,
        })
    }

    pub(crate) fn code_ptr(&self) -> usize {
        self.code_ptr
    }

    #[allow(dead_code)]
    pub(crate) fn as_code_ptr(&self) -> CodePtr {
        CodePtr::from_ptr(self.code_ptr as *const c_void)
    }
}

impl Drop for ClosureAlloc {
    fn drop(&mut self) {
        // SAFETY: `self.closure` was allocated via `try_closure_alloc` and `self.userdata`
        // via `Box::into_raw`; closure is freed before freeing its userdata pointer.
        unsafe {
            closure_free(self.closure);
            drop(Box::from_raw(self.userdata));
        }
    }
}

unsafe extern "C" fn raw_callback_trampoline(
    _cif: *mut ffi_cif,
    result: *mut c_void,
    args: *mut *mut c_void,
    userdata: *mut c_void,
) {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if userdata.is_null() {
            return;
        }
        // SAFETY: `userdata` points to the heap-allocated `CallbackUserData` owned by `ClosureAlloc`.
        let ud = unsafe { &*userdata.cast::<CallbackUserData>() };
        let cur_thread = std::thread::current().id();
        if ud.vm_thread != cur_thread || ACTIVE_THREAD.get() != Some(cur_thread) {
            // Cross-thread callback invocations cannot touch !Send Vm; zero result and bail safely.
            if !result.is_null() {
                // SAFETY: caller guarantees `result` holds at least `ffi_arg` bytes on non-void returns.
                unsafe { std::ptr::write_bytes(result.cast::<u8>(), 0, std::mem::size_of::<ffi_arg>()) };
            }
            return;
        }
        let vm_ptr = ACTIVE_VM.get();
        if vm_ptr.is_null() {
            if !result.is_null() {
                // SAFETY: zero-fill fallback buffer when VM is inactive.
                unsafe { std::ptr::write_bytes(result.cast::<u8>(), 0, std::mem::size_of::<ffi_arg>()) };
            }
            return;
        }

        // SAFETY: `vm_ptr` is uniquely entered for this VM on this OS thread by `ActiveVmGuard`,
        // and no nested Rust `&mut Vm` borrows exist across the `call_return_into` invocation.
        let vm = unsafe { &mut *vm_ptr };
        let sig = vm.callback_sigs[ud.sig_id as usize].clone();

        if vm.pending_callback_exception.is_some() {
            zero_callback_result(&sig.return_ty, result, &vm.classes);
            return;
        }

        // SAFETY: `args` contains `sig.params.len()` valid pointers prepared by libffi.
        let cargs = match unsafe { unmarshal_callback_args(&sig.params, args, &vm.classes) } {
            Ok(v) => v,
            Err(msg) => {
                vm.record_ffi_callback_error(msg);
                zero_callback_result(&sig.return_ty, result, &vm.classes);
                return;
            }
        };

        match vm.invoke_ffi_callback(ud.closure_obj, cargs) {
            Ok(ret_val) => {
                // SAFETY: `result` points to libffi's closure return buffer with size matching `sig.return_ty`.
                if let Err(msg) =
                    unsafe { marshal_callback_return(&sig.return_ty, &ret_val, result, &vm.classes) }
                {
                    vm.record_ffi_callback_error(msg);
                    zero_callback_result(&sig.return_ty, result, &vm.classes);
                }
                let _ = vm.release_value(ret_val);
            }
            Err(_) => {
                zero_callback_result(&sig.return_ty, result, &vm.classes);
            }
        }
    }));

    if outcome.is_err() && !result.is_null() {
        // Never panic across C ABI boundary.
        // SAFETY: zero-fill minimum `ffi_arg` size slot if unexpected panic occurred.
        unsafe { std::ptr::write_bytes(result.cast::<u8>(), 0, std::mem::size_of::<ffi_arg>()) };
    }
}

unsafe fn unmarshal_callback_args(
    params: &[FfiType],
    args: *mut *mut c_void,
    classes: &[ClassMeta],
) -> Result<Vec<Value>, String> {
    let mut out = Vec::with_capacity(params.len());
    for (i, pty) in params.iter().enumerate() {
        // SAFETY: caller provides `args` with `params.len()` valid slots.
        let arg_ptr = unsafe { *args.add(i) };
        if arg_ptr.is_null() {
            return Err(format!("null argument slot #{} in FFI callback", i));
        }
        let val = match pty {
            FfiType::Num(nk) => {
                let sz = nk.byte_size() as usize;
                // SAFETY: `arg_ptr` points to a readable primitive of `sz` bytes.
                let bytes = unsafe { std::slice::from_raw_parts(arg_ptr.cast::<u8>(), sz) };
                read_prim_from_bytes(nk.to_u8(), bytes, 0).map_err(|e| e.to_string())?
            }
            FfiType::Bool => {
                // SAFETY: `arg_ptr` points to a C bool/u8 byte.
                let b = unsafe { *arg_ptr.cast::<u8>() };
                Value::Bool(b != 0)
            }
            FfiType::CStringNullable(charset) => {
                // SAFETY: `arg_ptr` holds a `*const c_void` pointer value.
                let str_ptr = unsafe { *arg_ptr.cast::<*const c_void>() };
                if str_ptr.is_null() {
                    Value::Null
                } else {
                    // SAFETY: native C pointer is expected to be a valid NUL-terminated string.
                    let s = unsafe { read_native_cstr(str_ptr, *charset)? };
                    Value::String(Rc::new(s))
                }
            }
            FfiType::Struct(cid) => {
                let sz = classes
                    .get(*cid as usize)
                    .and_then(|c| c.layout.as_ref())
                    .map(|l| l.size as usize)
                    .ok_or_else(|| format!("missing layout on callback struct class#{}", cid))?;
                // SAFETY: `arg_ptr` points to `sz` bytes of a C struct argument.
                let bytes = unsafe { std::slice::from_raw_parts(arg_ptr.cast::<u8>(), sz) };
                read_struct_from_bytes(*cid, bytes, 0, classes).map_err(|e| e.to_string())?
            }
            other => {
                return Err(format!(
                    "unsupported parameter type {:?} in FFI callback",
                    other
                ));
            }
        };
        out.push(val);
    }
    Ok(out)
}

unsafe fn marshal_callback_return(
    ret_ty: &FfiType,
    val: &Value,
    result: *mut c_void,
    classes: &[ClassMeta],
) -> Result<(), String> {
    if matches!(ret_ty, FfiType::Void) || result.is_null() {
        return Ok(());
    }
    match ret_ty {
        FfiType::Void => Ok(()),
        FfiType::Bool => {
            let Value::Bool(b) = val else {
                return Err("FFI callback expected bool return value".to_string());
            };
            // SAFETY: libffi closure return slot holds at least `ffi_arg` for sub-word integers.
            unsafe { *result.cast::<ffi_arg>() = ffi_arg::from(*b) };
            Ok(())
        }
        FfiType::Num(nk) => {
            let nv = val
                .to_num_val()
                .ok_or_else(|| "FFI callback expected numeric return value".to_string())?;
            match (nk, nv) {
                (NumKind::SByte, crate::types::NumVal::SByte(v)) => unsafe {
                    *result.cast::<ffi_sarg>() = v as ffi_sarg;
                },
                (NumKind::Byte, crate::types::NumVal::Byte(v)) => unsafe {
                    *result.cast::<ffi_arg>() = v as ffi_arg;
                },
                (NumKind::Short, crate::types::NumVal::Short(v)) => unsafe {
                    *result.cast::<ffi_sarg>() = v as ffi_sarg;
                },
                (NumKind::UShort, crate::types::NumVal::UShort(v)) => unsafe {
                    *result.cast::<ffi_arg>() = v as ffi_arg;
                },
                (NumKind::Int, crate::types::NumVal::Int(v)) => unsafe {
                    *result.cast::<ffi_sarg>() = v as ffi_sarg;
                },
                (NumKind::UInt, crate::types::NumVal::UInt(v)) => unsafe {
                    *result.cast::<ffi_arg>() = v as ffi_arg;
                },
                (NumKind::Long, crate::types::NumVal::Long(v)) => unsafe {
                    *result.cast::<i64>() = v;
                },
                (NumKind::ULong, crate::types::NumVal::ULong(v)) => unsafe {
                    *result.cast::<u64>() = v;
                },
                (NumKind::NInt, crate::types::NumVal::NInt(v)) => unsafe {
                    *result.cast::<isize>() = v as isize;
                },
                (NumKind::NUInt, crate::types::NumVal::NUInt(v)) => unsafe {
                    *result.cast::<usize>() = v as usize;
                },
                (NumKind::Float, crate::types::NumVal::Float(v)) => unsafe {
                    *result.cast::<f32>() = v;
                },
                (NumKind::Double, crate::types::NumVal::Double(v)) => unsafe {
                    *result.cast::<f64>() = v;
                },
                _ => return Err("mismatched numeric return kind from FFI callback".to_string()),
            }
            Ok(())
        }
        FfiType::Struct(cid) => {
            let sz = classes
                .get(*cid as usize)
                .and_then(|c| c.layout.as_ref())
                .map(|l| l.size as usize)
                .ok_or_else(|| format!("missing layout on return struct class#{}", cid))?;
            // SAFETY: libffi closure allocates `max(sizeof(ffi_arg), sz)` at `result` for struct returns.
            let dst = unsafe { std::slice::from_raw_parts_mut(result.cast::<u8>(), sz) };
            dst.fill(0);
            write_val_to_bytes(val, dst, 0, classes).map_err(|e| e.to_string())
        }
        other => Err(format!(
            "unsupported return type {:?} in FFI callback",
            other
        )),
    }
}

fn zero_callback_result(ret_ty: &FfiType, result: *mut c_void, classes: &[ClassMeta]) {
    if matches!(ret_ty, FfiType::Void) || result.is_null() {
        return;
    }
    let sz = ffi_type_byte_size(ret_ty, classes)
        .unwrap_or(0)
        .max(std::mem::size_of::<ffi_arg>());
    // SAFETY: `result` is non-null and holds at least `max(size, sizeof(ffi_arg))` bytes.
    unsafe { std::ptr::write_bytes(result.cast::<u8>(), 0, sz) };
}

pub(crate) unsafe fn read_native_cstr(
    ptr: *const c_void,
    charset: FfiCharSet,
) -> Result<String, String> {
    const MAX_CSTR_UNITS: usize = 16 * 1024 * 1024;
    if ptr.is_null() {
        return Err("unexpected NULL C string".to_string());
    }
    match charset {
        FfiCharSet::Utf8 => {
            let mut len = 0usize;
            // SAFETY: reads bytes up to NUL terminator bounded by MAX_CSTR_UNITS.
            unsafe {
                let p = ptr.cast::<u8>();
                while len < MAX_CSTR_UNITS && *p.add(len) != 0 {
                    len += 1;
                }
                if len == MAX_CSTR_UNITS && *p.add(len) != 0 {
                    return Err("native UTF-8 string exceeded 16 MiB limit without NUL terminator".to_string());
                }
                let slice = std::slice::from_raw_parts(p, len);
                Ok(String::from_utf8_lossy(slice).into_owned())
            }
        }
        FfiCharSet::Utf16 => {
            let mut units = Vec::new();
            // SAFETY: reads u16 code units up to NUL terminator bounded by MAX_CSTR_UNITS.
            unsafe {
                let p = ptr.cast::<u16>();
                while units.len() < MAX_CSTR_UNITS {
                    let u = std::ptr::read_unaligned(p.add(units.len()));
                    if u == 0 {
                        return Ok(String::from_utf16_lossy(&units));
                    }
                    units.push(u);
                }
            }
            Err("native UTF-16 string exceeded maximum length without NUL terminator".to_string())
        }
    }
}
