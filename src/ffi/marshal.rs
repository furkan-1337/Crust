use std::ffi::{c_void, CString};
use std::rc::Rc;

use libffi::middle::{arg, Arg, Cif, CodePtr, Ret};

use crate::bytecode::ClassMeta;
use crate::heap::{Heap, ObjId};
use crate::types::{FfiCallbackSig, FfiCharSet, FfiType, NumKind, ParamPassMode};
use crate::value::Value;
use crate::vm::numerics::{read_prim_from_bytes, read_struct_from_bytes, write_val_to_bytes};

use super::callback::{read_native_cstr, ClosureAlloc};
use super::types::build_callback_cif;

pub(crate) enum ArgStorage {
    Scalar8([u64; 1]),
    Struct(Box<[u8]>),
    CStringUtf8(#[allow(dead_code)] CString, Box<usize>),
    CStringUtf16(#[allow(dead_code)] Vec<u16>, Box<usize>),
    PtrSlot(Box<usize>),
    Buffer {
        elem_ffi: FfiType,
        obj_id: ObjId,
        start: usize,
        len: usize,
        writeback: bool,
        bytes: Box<[u8]>,
        ptr_slot: Box<usize>,
    },
    ByRefSlot {
        cell_id: Option<ObjId>,
        inner_ty: FfiType,
        writeback: bool,
        bytes: Box<[u8]>,
        ptr_slot: Box<usize>,
    },
    CallbackSlot {
        ptr_slot: Box<usize>,
        _closure: Option<ClosureAlloc>,
    },
}

pub(crate) struct PreparedCall {
    pub(crate) items: Vec<ArgStorage>,
}

impl PreparedCall {
    pub(crate) fn libffi_args(&self) -> Vec<Arg<'_>> {
        self.items
            .iter()
            .map(|item| match item {
                ArgStorage::Scalar8(arr) => arg(&arr[0]),
                ArgStorage::Struct(bytes) => {
                    if bytes.is_empty() {
                        arg(&0u8)
                    } else {
                        arg(&bytes[0])
                    }
                }
                ArgStorage::CStringUtf8(_, slot)
                | ArgStorage::CStringUtf16(_, slot)
                | ArgStorage::PtrSlot(slot)
                | ArgStorage::Buffer { ptr_slot: slot, .. }
                | ArgStorage::ByRefSlot { ptr_slot: slot, .. }
                | ArgStorage::CallbackSlot { ptr_slot: slot, .. } => arg(slot.as_ref()),
            })
            .collect()
    }
}

pub(crate) fn prepare_args(
    arg_specs: &[FfiType],
    values: &[Value],
    classes: &[ClassMeta],
    callback_sigs: &[FfiCallbackSig],
    heap: &Heap,
) -> Result<PreparedCall, String> {
    if arg_specs.len() != values.len() {
        return Err(format!(
            "FFI argument count mismatch: expected {}, got {}",
            arg_specs.len(),
            values.len()
        ));
    }
    let mut items = Vec::with_capacity(values.len());
    for (spec, val) in arg_specs.iter().zip(values.iter()) {
        items.push(marshal_one_arg(spec, val, classes, callback_sigs, heap)?);
    }
    Ok(PreparedCall { items })
}

fn marshal_one_arg(
    spec: &FfiType,
    val: &Value,
    classes: &[ClassMeta],
    callback_sigs: &[FfiCallbackSig],
    heap: &Heap,
) -> Result<ArgStorage, String> {
    match spec {
        FfiType::Num(nk) => marshal_num_scalar(*nk, val),
        FfiType::Bool => {
            let b = match val {
                Value::Bool(v) => *v,
                _ => return Err("expected bool value for FFI parameter".to_string()),
            };
            Ok(ArgStorage::Scalar8([u64::from(b)]))
        }
        FfiType::CString(charset) => marshal_string(val, *charset, false),
        FfiType::CStringNullable(charset) => marshal_string(val, *charset, true),
        FfiType::Array {
            elem,
            readonly,
            nullable,
        } => match val {
            Value::Null if *nullable => Ok(ArgStorage::PtrSlot(Box::new(0))),
            Value::Array(id) => {
                let slice = heap.get_array(*id);
                marshal_elem_slice(elem, *id, 0, slice.len(), !*readonly, slice, classes)
            }
            _ => Err("expected array value for FFI array parameter".to_string()),
        },
        FfiType::Span { elem, readonly } => {
            let Value::SpanView(sv) = val else {
                return Err("expected Span/ReadOnlySpan value for FFI parameter".to_string());
            };
            let Some(obj_id) = sv.obj else {
                return Ok(ArgStorage::PtrSlot(Box::new(0)));
            };
            let slice = heap.get_array(obj_id);
            let start = sv.start as usize;
            let len = sv.len as usize;
            if start.saturating_add(len) > slice.len() {
                return Err("Span out of bounds in FFI marshalling".to_string());
            }
            marshal_elem_slice(
                elem,
                obj_id,
                start,
                len,
                !*readonly,
                &slice[start..start + len],
                classes,
            )
        }
        FfiType::Struct(cid) => {
            let layout = classes
                .get(*cid as usize)
                .and_then(|c| c.layout.as_ref())
                .ok_or_else(|| format!("missing [Layout(C)] on struct class#{}", cid))?;
            let mut bytes = vec![0u8; layout.size as usize];
            write_val_to_bytes(val, &mut bytes, 0, classes).map_err(|e| e.to_string())?;
            Ok(ArgStorage::Struct(bytes.into_boxed_slice()))
        }
        FfiType::ByRef { inner, mode } => match mode {
            ParamPassMode::In => {
                let sz = byref_inner_size(inner, classes)?;
                let mut bytes = vec![0u8; sz];
                write_ffi_inner_to_bytes(inner, val, &mut bytes, classes)?;
                let boxed = bytes.into_boxed_slice();
                let ptr = boxed.as_ptr() as usize;
                Ok(ArgStorage::ByRefSlot {
                    cell_id: None,
                    inner_ty: (**inner).clone(),
                    writeback: false,
                    bytes: boxed,
                    ptr_slot: Box::new(ptr),
                })
            }
            ParamPassMode::Ref | ParamPassMode::Out => {
                let Value::Cell(cell_id) = val else {
                    return Err("expected Cell for FFI ref/out argument".to_string());
                };
                let sz = byref_inner_size(inner, classes)?;
                let mut bytes = vec![0u8; sz];
                if *mode == ParamPassMode::Ref {
                    let cur = heap.get_cell(*cell_id);
                    write_ffi_inner_to_bytes(inner, cur, &mut bytes, classes)?;
                }
                let boxed = bytes.into_boxed_slice();
                let ptr = boxed.as_ptr() as usize;
                Ok(ArgStorage::ByRefSlot {
                    cell_id: Some(*cell_id),
                    inner_ty: (**inner).clone(),
                    writeback: true,
                    bytes: boxed,
                    ptr_slot: Box::new(ptr),
                })
            }
            ParamPassMode::Value => unreachable!(),
        },
        FfiType::Callback(sig_id) => match val {
            Value::Null => Ok(ArgStorage::CallbackSlot {
                ptr_slot: Box::new(0),
                _closure: None,
            }),
            Value::Closure(cl_id) => {
                let sig = callback_sigs
                    .get(*sig_id as usize)
                    .ok_or_else(|| format!("invalid callback_sig id {}", sig_id))?;
                let cif = build_callback_cif(sig, classes)?;
                let alloc = ClosureAlloc::new(cif, *cl_id, *sig_id)?;
                let ptr = alloc.code_ptr();
                Ok(ArgStorage::CallbackSlot {
                    ptr_slot: Box::new(ptr),
                    _closure: Some(alloc),
                })
            }
            _ => Err("expected delegate closure for FFI callback parameter".to_string()),
        },
        FfiType::Void => Err("void cannot be used as an FFI argument".to_string()),
    }
}

fn marshal_num_scalar(nk: NumKind, val: &Value) -> Result<ArgStorage, String> {
    // Support C vararg promotions cleanly (e.g. Bool / Short / Byte -> Int, Float -> Double).
    match nk {
        NumKind::Int => {
            let iv: i32 = match val {
                Value::Int(v) => *v,
                Value::SByte(v) => i32::from(*v),
                Value::Byte(v) => i32::from(*v),
                Value::Short(v) => i32::from(*v),
                Value::UShort(v) => i32::from(*v),
                Value::Bool(b) => i32::from(*b),
                _ => return Err("expected integer/bool compatible with C int".to_string()),
            };
            Ok(ArgStorage::Scalar8([u64::from(iv as u32)]))
        }
        NumKind::Double => {
            let dv: f64 = match val {
                Value::Double(v) => *v,
                Value::Float(v) => f64::from(*v),
                _ => return Err("expected double/float for C double".to_string()),
            };
            Ok(ArgStorage::Scalar8([dv.to_bits()]))
        }
        _ => {
            let mut buf = [0u8; 8];
            write_val_to_bytes(val, &mut buf, 0, &[]).map_err(|e| e.to_string())?;
            Ok(ArgStorage::Scalar8([u64::from_le_bytes(buf)]))
        }
    }
}

fn marshal_string(val: &Value, charset: FfiCharSet, nullable: bool) -> Result<ArgStorage, String> {
    match val {
        Value::Null if nullable => Ok(ArgStorage::PtrSlot(Box::new(0))),
        Value::String(rc) => match charset {
            FfiCharSet::Utf8 => {
                let cstr = CString::new(rc.as_str()).map_err(|_| {
                    "string passed to FFI C function contains an embedded NUL ('\\0') character"
                        .to_string()
                })?;
                let ptr = cstr.as_ptr() as usize;
                Ok(ArgStorage::CStringUtf8(cstr, Box::new(ptr)))
            }
            FfiCharSet::Utf16 => {
                if rc.contains('\0') {
                    return Err(
                        "UTF-16 string passed to FFI C function contains an embedded NUL ('\\0') character"
                            .to_string(),
                    );
                }
                let mut wide: Vec<u16> = rc.encode_utf16().collect();
                wide.push(0);
                let ptr = wide.as_ptr() as usize;
                Ok(ArgStorage::CStringUtf16(wide, Box::new(ptr)))
            }
        },
        _ => Err("expected string for FFI string parameter".to_string()),
    }
}

fn byref_inner_size(inner: &FfiType, classes: &[ClassMeta]) -> Result<usize, String> {
    match inner {
        FfiType::Num(nk) => Ok(nk.byte_size() as usize),
        FfiType::Bool => Ok(1),
        FfiType::Struct(cid) => classes
            .get(*cid as usize)
            .and_then(|c| c.layout.as_ref())
            .map(|l| l.size as usize)
            .ok_or_else(|| format!("missing [Layout] on struct class#{}", cid)),
        _ => Err("unsupported inner type for ref/in/out".to_string()),
    }
}

fn write_ffi_inner_to_bytes(
    inner: &FfiType,
    val: &Value,
    buf: &mut [u8],
    classes: &[ClassMeta],
) -> Result<(), String> {
    match inner {
        FfiType::Num(_) | FfiType::Bool | FfiType::Struct(_) => {
            write_val_to_bytes(val, buf, 0, classes).map_err(|e| e.to_string())
        }
        _ => Err("unsupported value type in FFI buffer marshal".to_string()),
    }
}

fn read_ffi_inner_from_bytes(
    inner: &FfiType,
    buf: &[u8],
    off: usize,
    classes: &[ClassMeta],
) -> Result<Value, String> {
    match inner {
        FfiType::Num(nk) => read_prim_from_bytes(nk.to_u8(), buf, off).map_err(|e| e.to_string()),
        FfiType::Bool => Ok(Value::Bool(buf[off] != 0)),
        FfiType::Struct(cid) => {
            read_struct_from_bytes(*cid, buf, off, classes).map_err(|e| e.to_string())
        }
        _ => Err("unsupported inner type in FFI buffer unmarshal".to_string()),
    }
}

fn marshal_elem_slice(
    elem: &FfiType,
    obj_id: ObjId,
    start: usize,
    len: usize,
    writeback: bool,
    slice: &[Value],
    classes: &[ClassMeta],
) -> Result<ArgStorage, String> {
    if len == 0 {
        return Ok(ArgStorage::PtrSlot(Box::new(0)));
    }
    let stride = byref_inner_size(elem, classes)?;
    let mut bytes = vec![0u8; len * stride];
    for (i, item) in slice.iter().enumerate() {
        write_val_to_bytes(item, &mut bytes, i * stride, classes).map_err(|e| e.to_string())?;
    }
    let boxed = bytes.into_boxed_slice();
    let ptr = boxed.as_ptr() as usize;
    Ok(ArgStorage::Buffer {
        elem_ffi: elem.clone(),
        obj_id,
        start,
        len,
        writeback,
        bytes: boxed,
        ptr_slot: Box::new(ptr),
    })
}

pub(crate) fn apply_writebacks(
    prepared: &PreparedCall,
    classes: &[ClassMeta],
    heap: &mut Heap,
) -> Result<Vec<Value>, String> {
    let mut displaced_old = Vec::new();
    for item in &prepared.items {
        match item {
            ArgStorage::Buffer {
                elem_ffi,
                obj_id,
                start,
                len,
                writeback,
                bytes,
                ..
            } if *writeback && *len > 0 => {
                let stride = byref_inner_size(elem_ffi, classes)?;
                let mut decoded = Vec::with_capacity(*len);
                for i in 0..*len {
                    decoded.push(read_ffi_inner_from_bytes(
                        elem_ffi,
                        bytes,
                        i * stride,
                        classes,
                    )?);
                }
                let arr_mut = heap.get_array_mut(*obj_id);
                if start + len <= arr_mut.len() {
                    for (i, new_val) in decoded.into_iter().enumerate() {
                        let old = std::mem::replace(&mut arr_mut[start + i], new_val);
                        displaced_old.push(old);
                    }
                }
            }
            ArgStorage::ByRefSlot {
                cell_id: Some(cid),
                inner_ty,
                writeback: true,
                bytes,
                ..
            } => {
                let new_val = read_ffi_inner_from_bytes(inner_ty, bytes, 0, classes)?;
                let old = heap.cell_replace(*cid, new_val);
                displaced_old.push(old);
            }
            _ => {}
        }
    }
    Ok(displaced_old)
}

pub(crate) enum RawCifResult {
    Void,
    Bool(u8),
    Scalar([u8; 8]),
    Ptr(usize),
    Struct(Vec<u8>),
}

pub(crate) unsafe fn call_cif_raw(
    cif: &Cif,
    code: CodePtr,
    args: &[Arg<'_>],
    ret_ty: &FfiType,
    struct_size: usize,
) -> (RawCifResult, i32) {
    match ret_ty {
        FfiType::Void => {
            // SAFETY: caller ensures `cif`, `code`, and `args` match C function ABI.
            unsafe { cif.call_return_into(code, args, Ret::void()) };
            (RawCifResult::Void, last_os_error())
        }
        FfiType::Bool => {
            let mut slot: u8 = 0;
            // SAFETY: caller ensures `cif` returns `u8`/C99 `_Bool`.
            unsafe { cif.call_return_into(code, args, Ret::new(&mut slot)) };
            (RawCifResult::Bool(slot), last_os_error())
        }
        FfiType::Num(nk) => {
            let mut buf = [0u8; 8];
            let sz = nk.byte_size() as usize;
            // SAFETY: `cif.call_return_into` writes `sz` bytes into `&mut buf[..sz]`.
            unsafe { cif.call_return_into(code, args, Ret::new(&mut buf[..sz])) };
            (RawCifResult::Scalar(buf), last_os_error())
        }
        FfiType::CStringNullable(_) => {
            let mut ptr: *const c_void = std::ptr::null();
            // SAFETY: `cif.call_return_into` writes pointer value into `ptr`.
            unsafe { cif.call_return_into(code, args, Ret::new(&mut ptr)) };
            (RawCifResult::Ptr(ptr as usize), last_os_error())
        }
        FfiType::Struct(_) => {
            let mut buf = vec![0u8; struct_size.max(8)];
            // SAFETY: `buf` is allocated to at least `struct_size` bytes.
            unsafe { cif.call_return_into(code, args, Ret::new(&mut buf[..struct_size])) };
            buf.truncate(struct_size);
            (RawCifResult::Struct(buf), last_os_error())
        }
        _ => (RawCifResult::Void, 0),
    }
}

pub(crate) fn decode_raw_result(
    raw: RawCifResult,
    ret_ty: &FfiType,
    classes: &[ClassMeta],
) -> Result<Value, String> {
    match (raw, ret_ty) {
        (RawCifResult::Void, FfiType::Void) => Ok(Value::Null),
        (RawCifResult::Bool(slot), FfiType::Bool) => Ok(Value::Bool(slot != 0)),
        (RawCifResult::Scalar(buf), FfiType::Num(nk)) => {
            let sz = nk.byte_size() as usize;
            read_prim_from_bytes(nk.to_u8(), &buf[..sz], 0).map_err(|e| e.to_string())
        }
        (RawCifResult::Ptr(addr), FfiType::CStringNullable(charset)) => {
            if addr == 0 {
                Ok(Value::Null)
            } else {
                // SAFETY: returned non-null native pointer is read (not freed) up to NUL terminator.
                let s = unsafe { read_native_cstr(addr as *const c_void, *charset)? };
                Ok(Value::String(Rc::new(s)))
            }
        }
        (RawCifResult::Struct(buf), FfiType::Struct(cid)) => {
            read_struct_from_bytes(*cid, &buf, 0, classes).map_err(|e| e.to_string())
        }
        _ => Err(format!("unsupported extern return type {:?}", ret_ty)),
    }
}

fn last_os_error() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}
