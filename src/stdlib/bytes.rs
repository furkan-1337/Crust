use std::rc::Rc;

use crate::std_ext::{
    base64_to_bytes, bytes_to_base64 as ext_bytes_to_base64, bytes_to_hex as ext_bytes_to_hex,
    hex_to_bytes,
};
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::types::NumKind;
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_BYTES_CONCAT: &str = "bytes::Bytes.Concat";
pub const SYM_BYTES_SLICE: &str = "bytes::Bytes.Slice";
pub const SYM_BYTES_EQUAL: &str = "bytes::Bytes.Equal";
pub const SYM_BYTES_TO_HEX: &str = "bytes::Bytes.ToHex";
pub const SYM_BYTES_FROM_HEX: &str = "bytes::Bytes.FromHex";
pub const SYM_BYTES_TO_BASE64: &str = "bytes::Bytes.ToBase64";
pub const SYM_BYTES_FROM_BASE64: &str = "bytes::Bytes.FromBase64";
pub const SYM_BYTES_TO_UTF8: &str = "bytes::Bytes.ToUtf8";
pub const SYM_BYTES_FROM_UTF8: &str = "bytes::Bytes.FromUtf8";

fn bytes_concat(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let b = match vm.pop_byte_slice("Bytes.Concat")? {
        Ok(v) => v,
        Err(msg) => {
            let _ = vm.pop();
            return vm.throw_exception(msg, stop_depth);
        }
    };
    let mut a = match vm.pop_byte_slice("Bytes.Concat")? {
        Ok(v) => v,
        Err(msg) => return vm.throw_exception(msg, stop_depth),
    };
    a.extend_from_slice(&b);
    let arr = vm.alloc_bytes_array(a);
    vm.stack.push(arr);
    Ok(())
}

fn bytes_slice(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let len = vm.pop_i32()?;
    let start = vm.pop_i32()?;
    let bytes = match vm.pop_byte_slice("Bytes.Slice")? {
        Ok(v) => v,
        Err(msg) => return vm.throw_exception(msg, stop_depth),
    };
    let total = bytes.len();
    if start < 0
        || len < 0
        || (start as usize)
            .checked_add(len as usize)
            .map_or(true, |end| end > total)
    {
        return vm.throw_exception(
            format!("Bytes.Slice({}, {}) out of bounds (length {})", start, len, total),
            stop_depth,
        );
    }
    let s = start as usize;
    let sliced = bytes[s..s + len as usize].to_vec();
    let arr = vm.alloc_bytes_array(sliced);
    vm.stack.push(arr);
    Ok(())
}

fn bytes_equal(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let b = match vm.pop_byte_slice("Bytes.Equal")? {
        Ok(v) => v,
        Err(msg) => {
            let _ = vm.pop();
            return vm.throw_exception(msg, stop_depth);
        }
    };
    let a = match vm.pop_byte_slice("Bytes.Equal")? {
        Ok(v) => v,
        Err(msg) => return vm.throw_exception(msg, stop_depth),
    };
    vm.stack.push(Value::Bool(a == b));
    Ok(())
}

fn bytes_to_hex(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let bytes = match vm.pop_byte_slice("Bytes.ToHex")? {
        Ok(v) => v,
        Err(msg) => return vm.throw_exception(msg, stop_depth),
    };
    vm.stack.push(Value::String(Rc::new(ext_bytes_to_hex(&bytes))));
    Ok(())
}

fn bytes_from_hex(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("Bytes.FromHex")?;
    match hex_to_bytes(&s) {
        Ok(bytes) => {
            let arr = vm.alloc_bytes_array(bytes);
            vm.stack.push(arr);
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn bytes_to_base64(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let bytes = match vm.pop_byte_slice("Bytes.ToBase64")? {
        Ok(v) => v,
        Err(msg) => return vm.throw_exception(msg, stop_depth),
    };
    vm.stack.push(Value::String(Rc::new(ext_bytes_to_base64(&bytes))));
    Ok(())
}

fn bytes_from_base64(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("Bytes.FromBase64")?;
    match base64_to_bytes(&s) {
        Ok(bytes) => {
            let arr = vm.alloc_bytes_array(bytes);
            vm.stack.push(arr);
            Ok(())
        }
        Err(msg) => vm.throw_exception(msg, stop_depth),
    }
}

fn bytes_to_utf8(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let s = vm.pop_string("Bytes.ToUtf8")?;
    let arr = vm.alloc_bytes_array(s.as_bytes().to_vec());
    vm.stack.push(arr);
    Ok(())
}

fn bytes_from_utf8(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let bytes = match vm.pop_byte_slice("Bytes.FromUtf8")? {
        Ok(v) => v,
        Err(msg) => return vm.throw_exception(msg, stop_depth),
    };
    match String::from_utf8(bytes) {
        Ok(text) => {
            vm.stack.push(Value::String(Rc::new(text)));
            Ok(())
        }
        Err(e) => vm.throw_exception(format!("invalid UTF-8 bytes: {}", e), stop_depth),
    }
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec { symbol: SYM_BYTES_CONCAT, display_name: "Bytes.Concat", arity: 2, permission: None, handler: bytes_concat },
    StdFnSpec { symbol: SYM_BYTES_SLICE, display_name: "Bytes.Slice", arity: 3, permission: None, handler: bytes_slice },
    StdFnSpec { symbol: SYM_BYTES_EQUAL, display_name: "Bytes.Equal", arity: 2, permission: None, handler: bytes_equal },
    StdFnSpec { symbol: SYM_BYTES_TO_HEX, display_name: "Bytes.ToHex", arity: 1, permission: None, handler: bytes_to_hex },
    StdFnSpec { symbol: SYM_BYTES_FROM_HEX, display_name: "Bytes.FromHex", arity: 1, permission: None, handler: bytes_from_hex },
    StdFnSpec { symbol: SYM_BYTES_TO_BASE64, display_name: "Bytes.ToBase64", arity: 1, permission: None, handler: bytes_to_base64 },
    StdFnSpec { symbol: SYM_BYTES_FROM_BASE64, display_name: "Bytes.FromBase64", arity: 1, permission: None, handler: bytes_from_base64 },
    StdFnSpec { symbol: SYM_BYTES_TO_UTF8, display_name: "Bytes.ToUtf8", arity: 1, permission: None, handler: bytes_to_utf8 },
    StdFnSpec { symbol: SYM_BYTES_FROM_UTF8, display_name: "Bytes.FromUtf8", arity: 1, permission: None, handler: bytes_from_utf8 },
];

const P_AB: &[StdParamSpec] = &[
    StdParamSpec::new("a", StdTypeRef::ByteArray),
    StdParamSpec::new("b", StdTypeRef::ByteArray),
];
const P_SLICE: &[StdParamSpec] = &[
    StdParamSpec::new("bytes", StdTypeRef::ByteArray),
    StdParamSpec::new("start", StdTypeRef::Num(NumKind::Int)),
    StdParamSpec::new("len", StdTypeRef::Num(NumKind::Int)),
];
const P_BYTES: &[StdParamSpec] = &[StdParamSpec::new("bytes", StdTypeRef::ByteArray)];
const P_HEX: &[StdParamSpec] = &[StdParamSpec::new("hex", StdTypeRef::String)];
const P_B64: &[StdParamSpec] = &[StdParamSpec::new("b64", StdTypeRef::String)];
const P_STR: &[StdParamSpec] = &[StdParamSpec::new("s", StdTypeRef::String)];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Bytes", method: "Concat", params: P_AB, ret: StdTypeRef::ByteArray, symbol: SYM_BYTES_CONCAT },
    StdMethodSig { namespace: "Bytes", method: "Slice", params: P_SLICE, ret: StdTypeRef::ByteArray, symbol: SYM_BYTES_SLICE },
    StdMethodSig { namespace: "Bytes", method: "Equal", params: P_AB, ret: StdTypeRef::Bool, symbol: SYM_BYTES_EQUAL },
    StdMethodSig { namespace: "Bytes", method: "ToHex", params: P_BYTES, ret: StdTypeRef::String, symbol: SYM_BYTES_TO_HEX },
    StdMethodSig { namespace: "Bytes", method: "FromHex", params: P_HEX, ret: StdTypeRef::ByteArray, symbol: SYM_BYTES_FROM_HEX },
    StdMethodSig { namespace: "Bytes", method: "ToBase64", params: P_BYTES, ret: StdTypeRef::String, symbol: SYM_BYTES_TO_BASE64 },
    StdMethodSig { namespace: "Bytes", method: "FromBase64", params: P_B64, ret: StdTypeRef::ByteArray, symbol: SYM_BYTES_FROM_BASE64 },
    StdMethodSig { namespace: "Bytes", method: "ToUtf8", params: P_STR, ret: StdTypeRef::ByteArray, symbol: SYM_BYTES_TO_UTF8 },
    StdMethodSig { namespace: "Bytes", method: "FromUtf8", params: P_BYTES, ret: StdTypeRef::String, symbol: SYM_BYTES_FROM_UTF8 },
];

pub struct BytesModule;
pub static MODULE: BytesModule = BytesModule;

impl StdModule for BytesModule {
    fn name(&self) -> &'static str {
        "bytes"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Bytes"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
