use libffi::middle::{Cif, Type as FfiMidType};

use crate::bytecode::ClassMeta;
use crate::types::{ExternMeta, FfiCallbackSig, FfiType, NumKind};
use crate::value::DefaultTag;

pub(crate) fn num_kind_to_libffi(nk: NumKind) -> FfiMidType {
    match nk {
        NumKind::SByte => FfiMidType::i8(),
        NumKind::Byte => FfiMidType::u8(),
        NumKind::Short => FfiMidType::i16(),
        NumKind::UShort => FfiMidType::u16(),
        NumKind::Int => FfiMidType::i32(),
        NumKind::UInt => FfiMidType::u32(),
        NumKind::Long => FfiMidType::i64(),
        NumKind::ULong => FfiMidType::u64(),
        NumKind::NInt => FfiMidType::isize(),
        NumKind::NUInt => FfiMidType::usize(),
        NumKind::Float => FfiMidType::f32(),
        NumKind::Double => FfiMidType::f64(),
    }
}

pub(crate) fn ffi_type_to_libffi(
    ty: &FfiType,
    classes: &[ClassMeta],
) -> Result<FfiMidType, String> {
    match ty {
        FfiType::Void => Ok(FfiMidType::void()),
        FfiType::Num(nk) => Ok(num_kind_to_libffi(*nk)),
        FfiType::Bool => Ok(FfiMidType::u8()),
        FfiType::CString(_)
        | FfiType::CStringNullable(_)
        | FfiType::Array { .. }
        | FfiType::Span { .. }
        | FfiType::ByRef { .. }
        | FfiType::Callback(_) => Ok(FfiMidType::pointer()),
        FfiType::Struct(cid) => struct_to_libffi(*cid, classes, &mut Vec::new()),
    }
}

fn struct_to_libffi(
    cid: u16,
    classes: &[ClassMeta],
    visiting: &mut Vec<u16>,
) -> Result<FfiMidType, String> {
    if visiting.contains(&cid) {
        return Err(format!("recursive struct layout cycle for class#{}", cid));
    }
    let meta = classes
        .get(cid as usize)
        .ok_or_else(|| format!("invalid struct class id {}", cid))?;
    visiting.push(cid);
    let mut fields = Vec::with_capacity(meta.field_defaults.len());
    for dtag in &meta.field_defaults {
        let ft = match dtag {
            DefaultTag::Num(nk) => num_kind_to_libffi(*nk),
            DefaultTag::Bool => FfiMidType::u8(),
            DefaultTag::IntEnum(_, nk) => num_kind_to_libffi(*nk),
            DefaultTag::Struct(nested_cid) => struct_to_libffi(*nested_cid, classes, visiting)?,
            other => {
                visiting.pop();
                return Err(format!(
                    "non-blittable field {:?} in C struct '{}'",
                    other, meta.name
                ));
            }
        };
        fields.push(ft);
    }
    visiting.pop();
    if fields.is_empty() {
        return Err(format!("empty struct '{}' cannot cross C FFI", meta.name));
    }
    Ok(FfiMidType::structure(fields))
}

pub(crate) fn ffi_type_byte_size(ty: &FfiType, classes: &[ClassMeta]) -> Result<usize, String> {
    match ty {
        FfiType::Void => Ok(0),
        FfiType::Num(nk) => Ok(nk.byte_size() as usize),
        FfiType::Bool => Ok(1),
        FfiType::CString(_)
        | FfiType::CStringNullable(_)
        | FfiType::Array { .. }
        | FfiType::Span { .. }
        | FfiType::ByRef { .. }
        | FfiType::Callback(_) => Ok(std::mem::size_of::<usize>()),
        FfiType::Struct(cid) => classes
            .get(*cid as usize)
            .and_then(|c| c.layout.as_ref())
            .map(|l| l.size as usize)
            .ok_or_else(|| format!("missing C layout on struct class#{}", cid)),
    }
}

pub(crate) fn build_fixed_cif(meta: &ExternMeta, classes: &[ClassMeta]) -> Result<Cif, String> {
    let mut arg_types = Vec::with_capacity(meta.params.len());
    for p in &meta.params {
        arg_types.push(ffi_type_to_libffi(p, classes)?);
    }
    let ret_ty = ffi_type_to_libffi(&meta.return_ty, classes)?;
    Cif::try_new(arg_types, ret_ty).map_err(|e| format!("failed to prepare FFI CIF: {:?}", e))
}

pub(crate) fn build_variadic_cif(
    meta: &ExternMeta,
    varargs: &[FfiType],
    classes: &[ClassMeta],
) -> Result<Cif, String> {
    let fixed_len = meta.params.len();
    let mut arg_types = Vec::with_capacity(fixed_len + varargs.len());
    for p in &meta.params {
        arg_types.push(ffi_type_to_libffi(p, classes)?);
    }
    for v in varargs {
        arg_types.push(ffi_type_to_libffi(v, classes)?);
    }
    let ret_ty = ffi_type_to_libffi(&meta.return_ty, classes)?;
    Cif::try_new_variadic(arg_types, fixed_len, ret_ty)
        .map_err(|e| format!("failed to prepare variadic FFI CIF: {:?}", e))
}

pub(crate) fn build_callback_cif(
    sig: &FfiCallbackSig,
    classes: &[ClassMeta],
) -> Result<Cif, String> {
    let mut arg_types = Vec::with_capacity(sig.params.len());
    for p in &sig.params {
        arg_types.push(ffi_type_to_libffi(p, classes)?);
    }
    let ret_ty = ffi_type_to_libffi(&sig.return_ty, classes)?;
    Cif::try_new(arg_types, ret_ty)
        .map_err(|e| format!("failed to prepare FFI callback CIF: {:?}", e))
}
