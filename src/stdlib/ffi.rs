use std::rc::Rc;

use crate::heap::HeapObject;
use crate::permissions::Permission;
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::types::NumKind;
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_MARSHAL_PTR_TO_UTF8: &str = "ffi::Marshal.PtrToStringUtf8";
pub const SYM_MARSHAL_PTR_TO_UTF16: &str = "ffi::Marshal.PtrToStringUtf16";
pub const SYM_MARSHAL_READ_BYTES: &str = "ffi::Marshal.ReadBytes";
pub const SYM_MARSHAL_WRITE_BYTES: &str = "ffi::Marshal.WriteBytes";
pub const SYM_MARSHAL_ALLOC: &str = "ffi::Marshal.Alloc";
pub const SYM_MARSHAL_FREE: &str = "ffi::Marshal.Free";
pub const SYM_MARSHAL_GET_LAST_ERROR: &str = "ffi::Marshal.GetLastError";
pub const SYM_CALLBACK_POINTER: &str = "ffi::FfiCallback.Pointer";
pub const SYM_CALLBACK_IS_DISPOSED: &str = "ffi::FfiCallback.IsDisposed";
pub const SYM_CALLBACK_DISPOSE: &str = "ffi::FfiCallback.Dispose";

fn marshal_get_last_error(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    vm.stack.push(Value::Int(vm.ffi.last_os_error));
    Ok(())
}

fn marshal_ptr_to_utf8(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ptr = vm.pop_nint("Marshal.PtrToStringUtf8")?;
    if let Err(msg) = vm.policy.check_ffi_memory("Marshal.PtrToStringUtf8") {
        return vm.throw_permission_denied(Permission::FfiMemory, msg, stop_depth);
    }
    match vm.ffi.marshal_ptr_to_string_utf8(ptr) {
        Ok(Some(s)) => {
            vm.stack.push(Value::String(Rc::new(s)));
            Ok(())
        }
        Ok(None) => {
            vm.stack.push(Value::Null);
            Ok(())
        }
        Err(msg) => vm.throw_ffi_exception(msg, stop_depth),
    }
}

fn marshal_ptr_to_utf16(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ptr = vm.pop_nint("Marshal.PtrToStringUtf16")?;
    if let Err(msg) = vm.policy.check_ffi_memory("Marshal.PtrToStringUtf16") {
        return vm.throw_permission_denied(Permission::FfiMemory, msg, stop_depth);
    }
    match vm.ffi.marshal_ptr_to_string_utf16(ptr) {
        Ok(Some(s)) => {
            vm.stack.push(Value::String(Rc::new(s)));
            Ok(())
        }
        Ok(None) => {
            vm.stack.push(Value::Null);
            Ok(())
        }
        Err(msg) => vm.throw_ffi_exception(msg, stop_depth),
    }
}

fn marshal_read_bytes(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let len = vm.pop_i32()?;
    let ptr = vm.pop_nint("Marshal.ReadBytes")?;
    if let Err(msg) = vm.policy.check_ffi_memory("Marshal.ReadBytes") {
        return vm.throw_permission_denied(Permission::FfiMemory, msg, stop_depth);
    }
    match vm.ffi.marshal_read_bytes(ptr, len) {
        Ok(elems) => {
            let id = vm.heap.alloc(HeapObject::Array(elems));
            vm.stack.push(Value::Array(id));
            Ok(())
        }
        Err(msg) => vm.throw_ffi_exception(msg, stop_depth),
    }
}

fn marshal_write_bytes(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let bytes = match vm.pop_byte_slice("Marshal.WriteBytes")? {
        Ok(b) => b,
        Err(msg) => {
            let _ = vm.pop();
            return vm.throw_exception(msg, stop_depth);
        }
    };
    let ptr = vm.pop_nint("Marshal.WriteBytes")?;
    if let Err(msg) = vm.policy.check_ffi_memory("Marshal.WriteBytes") {
        return vm.throw_permission_denied(Permission::FfiMemory, msg, stop_depth);
    }
    if let Err(msg) = vm.ffi.marshal_write_bytes(ptr, &bytes) {
        return vm.throw_ffi_exception(msg, stop_depth);
    }
    vm.stack.push(Value::Null);
    Ok(())
}

fn marshal_alloc(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let size = vm.pop_i32()?;
    if let Err(msg) = vm.policy.check_ffi_memory("Marshal.Alloc") {
        return vm.throw_permission_denied(Permission::FfiMemory, msg, stop_depth);
    }
    match vm.ffi.marshal_alloc(size) {
        Ok(ptr) => {
            vm.stack.push(Value::NInt(ptr));
            Ok(())
        }
        Err(msg) => vm.throw_ffi_exception(msg, stop_depth),
    }
}

fn marshal_free(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let ptr = vm.pop_nint("Marshal.Free")?;
    if let Err(msg) = vm.policy.check_ffi_memory("Marshal.Free") {
        return vm.throw_permission_denied(Permission::FfiMemory, msg, stop_depth);
    }
    if let Err(msg) = vm.ffi.marshal_free(ptr) {
        return vm.throw_ffi_exception(msg, stop_depth);
    }
    vm.stack.push(Value::Null);
    Ok(())
}

fn callback_pointer(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let ptr = match val {
        Value::FfiCallback(id) => {
            let p = vm.heap.get_ffi_callback(id).code_ptr;
            vm.release_obj(id)?;
            p
        }
        other => {
            let _ = vm.release_value(other);
            return Err(vm.runtime_error("expected FfiCallback in FfiCallback.Pointer"));
        }
    };
    vm.stack.push(Value::NInt(ptr));
    Ok(())
}

fn callback_is_disposed(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let d = match val {
        Value::FfiCallback(id) => {
            let d = vm.heap.get_ffi_callback(id).disposed;
            vm.release_obj(id)?;
            d
        }
        other => {
            let _ = vm.release_value(other);
            return Err(vm.runtime_error("expected FfiCallback in FfiCallback.IsDisposed"));
        }
    };
    vm.stack.push(Value::Bool(d));
    Ok(())
}

fn callback_dispose(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    match val {
        Value::FfiCallback(id) => {
            vm.dispose_ffi_callback_obj(id);
            vm.release_obj(id)?;
        }
        other => {
            let _ = vm.release_value(other);
            return Err(vm.runtime_error("expected FfiCallback in FfiCallback.Dispose"));
        }
    }
    vm.stack.push(Value::Null);
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_MARSHAL_PTR_TO_UTF8, display_name: "Marshal.PtrToStringUtf8", arity: 1, permission: Some(Permission::FfiMemory), handler: marshal_ptr_to_utf8 },
    StdFnSpec { symbol: SYM_MARSHAL_PTR_TO_UTF16, display_name: "Marshal.PtrToStringUtf16", arity: 1, permission: Some(Permission::FfiMemory), handler: marshal_ptr_to_utf16 },
    StdFnSpec { symbol: SYM_MARSHAL_READ_BYTES, display_name: "Marshal.ReadBytes", arity: 2, permission: Some(Permission::FfiMemory), handler: marshal_read_bytes },
    StdFnSpec { symbol: SYM_MARSHAL_WRITE_BYTES, display_name: "Marshal.WriteBytes", arity: 2, permission: Some(Permission::FfiMemory), handler: marshal_write_bytes },
    StdFnSpec { symbol: SYM_MARSHAL_ALLOC, display_name: "Marshal.Alloc", arity: 1, permission: Some(Permission::FfiMemory), handler: marshal_alloc },
    StdFnSpec { symbol: SYM_MARSHAL_FREE, display_name: "Marshal.Free", arity: 1, permission: Some(Permission::FfiMemory), handler: marshal_free },
    StdFnSpec { symbol: SYM_MARSHAL_GET_LAST_ERROR, display_name: "Marshal.GetLastError", arity: 0, permission: None, handler: marshal_get_last_error },
    StdFnSpec { symbol: SYM_CALLBACK_POINTER, display_name: "FfiCallback.Pointer", arity: 1, permission: None, handler: callback_pointer },
    StdFnSpec { symbol: SYM_CALLBACK_IS_DISPOSED, display_name: "FfiCallback.IsDisposed", arity: 1, permission: None, handler: callback_is_disposed },
    StdFnSpec { symbol: SYM_CALLBACK_DISPOSE, display_name: "FfiCallback.Dispose", arity: 1, permission: None, handler: callback_dispose },
];

const P_PTR: &[StdParamSpec] = &[StdParamSpec::new("ptr", StdTypeRef::Num(NumKind::NInt))];
const P_READ: &[StdParamSpec] = &[
    StdParamSpec::new("ptr", StdTypeRef::Num(NumKind::NInt)),
    StdParamSpec::new("len", StdTypeRef::Num(NumKind::Int)),
];
const P_WRITE: &[StdParamSpec] = &[
    StdParamSpec::new("ptr", StdTypeRef::Num(NumKind::NInt)),
    StdParamSpec::new("data", StdTypeRef::ReadOnlyByteSpan),
];
const P_SIZE: &[StdParamSpec] = &[StdParamSpec::new("size", StdTypeRef::Num(NumKind::Int))];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Marshal", method: "PtrToStringUtf8", params: P_PTR, ret: StdTypeRef::NullableString, symbol: SYM_MARSHAL_PTR_TO_UTF8 },
    StdMethodSig { namespace: "Marshal", method: "PtrToStringUtf16", params: P_PTR, ret: StdTypeRef::NullableString, symbol: SYM_MARSHAL_PTR_TO_UTF16 },
    StdMethodSig { namespace: "Marshal", method: "ReadBytes", params: P_READ, ret: StdTypeRef::ByteArray, symbol: SYM_MARSHAL_READ_BYTES },
    StdMethodSig { namespace: "Marshal", method: "WriteBytes", params: P_WRITE, ret: StdTypeRef::Void, symbol: SYM_MARSHAL_WRITE_BYTES },
    StdMethodSig { namespace: "Marshal", method: "Alloc", params: P_SIZE, ret: StdTypeRef::Num(NumKind::NInt), symbol: SYM_MARSHAL_ALLOC },
    StdMethodSig { namespace: "Marshal", method: "Free", params: P_PTR, ret: StdTypeRef::Void, symbol: SYM_MARSHAL_FREE },
    StdMethodSig { namespace: "Marshal", method: "GetLastError", params: &[], ret: StdTypeRef::Num(NumKind::Int), symbol: SYM_MARSHAL_GET_LAST_ERROR },
];

pub struct FfiModule;
pub static MODULE: FfiModule = FfiModule;

impl StdModule for FfiModule {
    fn name(&self) -> &'static str {
        "ffi"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Marshal", "Ffi"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
