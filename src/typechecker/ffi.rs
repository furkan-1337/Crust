use super::*;

#[derive(Clone)]
pub(in crate::typechecker) struct PendingExternDecl {
    pub fid: FuncId,
    pub canonical_name: String,
    pub bare_name: String,
    pub attrs: Vec<Attribute>,
    pub params: Vec<Param>,
    pub is_variadic: bool,
    pub span: Span,
}

pub(super) fn validate_and_register_extern(
    env: &mut TypeEnv,
    pending: PendingExternDecl,
    typed_funcs_by_id: &mut HashMap<usize, TypedFunc>,
) -> Result<(), Diagnostic> {
    let mut ext_attr: Option<&Attribute> = None;
    for attr in &pending.attrs {
        if attr.name == "Extern" {
            if ext_attr.is_some() {
                return Err(Diagnostic::new(
                    "type",
                    format!("duplicate [Extern] attribute on '{}'", pending.canonical_name),
                    attr.span,
                ));
            }
            ext_attr = Some(attr);
        } else {
            return Err(Diagnostic::new(
                "type",
                format!("attribute '[{}]' is not valid on extern declaration '{}'", attr.name, pending.canonical_name),
                attr.span,
            ));
        }
    }
    let Some(attr) = ext_attr else {
        return Err(Diagnostic::new(
            "type",
            format!("extern declaration '{}' requires an [Extern(...)] attribute", pending.canonical_name),
            pending.span,
        ));
    };

    if attr.args.len() > 1 {
        return Err(Diagnostic::new(
            "type",
            "[Extern(...)] accepts at most one positional library string",
            attr.span,
        ));
    }
    let lib_default = if let Some(lib) = attr.args.first() {
        if lib.is_empty() {
            return Err(Diagnostic::new(
                "type",
                "[Extern] library name cannot be empty",
                attr.span,
            ));
        }
        Some(lib.clone())
    } else {
        None
    };

    let mut lib_windows: Option<String> = None;
    let mut lib_linux: Option<String> = None;
    let mut lib_macos: Option<String> = None;
    let mut entry_point: Option<String> = None;
    let mut charset: Option<FfiCharSet> = None;

    for (k, v) in &attr.named {
        match k.as_str() {
            "Windows" => {
                if lib_windows.is_some() {
                    return Err(Diagnostic::new("type", "duplicate 'Windows' key in [Extern]", attr.span));
                }
                if v.is_empty() {
                    return Err(Diagnostic::new("type", "'Windows' library name cannot be empty", attr.span));
                }
                lib_windows = Some(v.clone());
            }
            "Linux" => {
                if lib_linux.is_some() {
                    return Err(Diagnostic::new("type", "duplicate 'Linux' key in [Extern]", attr.span));
                }
                if v.is_empty() {
                    return Err(Diagnostic::new("type", "'Linux' library name cannot be empty", attr.span));
                }
                lib_linux = Some(v.clone());
            }
            "MacOS" => {
                if lib_macos.is_some() {
                    return Err(Diagnostic::new("type", "duplicate 'MacOS' key in [Extern]", attr.span));
                }
                if v.is_empty() {
                    return Err(Diagnostic::new("type", "'MacOS' library name cannot be empty", attr.span));
                }
                lib_macos = Some(v.clone());
            }
            "EntryPoint" => {
                if entry_point.is_some() {
                    return Err(Diagnostic::new("type", "duplicate 'EntryPoint' key in [Extern]", attr.span));
                }
                if v.is_empty() {
                    return Err(Diagnostic::new("type", "'EntryPoint' symbol cannot be empty", attr.span));
                }
                entry_point = Some(v.clone());
            }
            "CharSet" => {
                if charset.is_some() {
                    return Err(Diagnostic::new("type", "duplicate 'CharSet' key in [Extern]", attr.span));
                }
                charset = Some(match v.as_str() {
                    "Utf8" => FfiCharSet::Utf8,
                    "Utf16" => FfiCharSet::Utf16,
                    other => {
                        return Err(Diagnostic::new(
                            "type",
                            format!("invalid CharSet '{}' in [Extern]; expected 'Utf8' or 'Utf16'", other),
                            attr.span,
                        ));
                    }
                });
            }
            other => {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "unknown [Extern] option '{}' (expected Windows, Linux, MacOS, EntryPoint, or CharSet)",
                        other
                    ),
                    attr.span,
                ));
            }
        }
    }

    if lib_default.is_none() && lib_windows.is_none() && lib_linux.is_none() && lib_macos.is_none() {
        return Err(Diagnostic::new(
            "type",
            "[Extern(...)] must specify a library name or at least one platform library (Windows, Linux, MacOS)",
            attr.span,
        ));
    }

    for p in &pending.params {
        if p.default.is_some() {
            return Err(Diagnostic::new(
                "type",
                format!("extern parameter '{}' cannot have a default value", p.name),
                p.span,
            ));
        }
        if p.is_params {
            return Err(Diagnostic::new(
                "type",
                format!("extern parameter '{}' cannot use 'params'; use C variadic '...' instead", p.name),
                p.span,
            ));
        }
    }

    let charset = charset.unwrap_or(FfiCharSet::Utf8);
    let symbol = entry_point.unwrap_or_else(|| pending.bare_name.clone());

    let sig = env.functions[pending.fid.0].clone();
    let return_ty = map_extern_return(env, &sig.return_ty, charset, pending.span)?;
    let mut ffi_params = Vec::with_capacity(sig.params.len());
    for (i, p) in sig.params.iter().enumerate() {
        let pspan = pending.params.get(i).map(|ap| ap.span).unwrap_or(pending.span);
        ffi_params.push(map_extern_param(env, p, charset, pspan)?);
    }

    let eid = env.externs.len() as u16;
    env.externs.push(ExternMeta {
        name: pending.canonical_name.clone(),
        symbol,
        lib_default,
        lib_windows,
        lib_linux,
        lib_macos,
        charset,
        params: ffi_params,
        return_ty,
        is_variadic: pending.is_variadic,
    });
    env.functions[pending.fid.0].extern_id = Some(eid);

    let ref_param_indices: Vec<usize> = sig
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| matches!(p.pass_mode, ParamPassMode::Ref | ParamPassMode::Out))
        .map(|(i, _)| i)
        .collect();
    typed_funcs_by_id.insert(
        pending.fid.0,
        TypedFunc {
            id: pending.fid.0 as u16,
            name: sig.name,
            param_names: sig.params.iter().map(|p| p.name.clone()).collect(),
            param_count: sig.params.len() as u8,
            ref_param_indices,
            return_ty: sig.return_ty,
            returns_this: false,
            has_receiver: false,
            is_closure: false,
            captured_locals: Vec::new(),
            body: Vec::new(),
        },
    );
    Ok(())
}

pub(super) fn is_c_blittable_struct(env: &TypeEnv, cid: ClassId, allow_packed: bool) -> bool {
    let mut visited = Vec::new();
    is_c_blittable_struct_inner(env, cid, allow_packed, &mut visited)
}

fn is_c_blittable_struct_inner(
    env: &TypeEnv,
    cid: ClassId,
    allow_packed: bool,
    visited: &mut Vec<ClassId>,
) -> bool {
    let Some(cls) = env.classes.get(cid.0) else {
        return false;
    };
    if cls.kind == ClassKind::Class {
        return false;
    }
    let Some(ref layout) = cls.layout else {
        return false;
    };
    match layout.kind {
        StructLayoutKind::C => {}
        StructLayoutKind::Packed if allow_packed => {}
        _ => return false,
    }
    if visited.contains(&cid) {
        return false;
    }
    visited.push(cid);
    let ok = cls.fields.iter().all(|f| {
        if f.ty.num_kind().is_some() || f.ty == Type::Bool {
            return true;
        }
        match f.ty {
            Type::Enum(eid) => env.enums.get(eid.0).is_some_and(|e| e.underlying.is_some()),
            Type::Class(fcid) => is_c_blittable_struct_inner(env, fcid, allow_packed, visited),
            _ => false,
        }
    });
    visited.pop();
    ok
}

fn map_element_ffi_type(
    env: &TypeEnv,
    elem: &Type,
    context: &str,
    span: Span,
) -> Result<FfiType, Diagnostic> {
    if let Some(nk) = elem.num_kind() {
        return Ok(FfiType::Num(nk));
    }
    match elem {
        Type::Bool => Ok(FfiType::Bool),
        Type::Class(cid) if is_c_blittable_struct(env, *cid, true) => Ok(FfiType::Struct(cid.0 as u16)),
        other => Err(Diagnostic::new(
            "type",
            format!(
                "type '{}' is not supported inside {} for FFI (must be primitive numeric, bool, or [Layout(C)]/[Layout(Packed)] struct)",
                other.format(&env.classes, &env.enums, &env.interfaces),
                context
            ),
            span,
        )),
    }
}

fn map_extern_return(
    env: &TypeEnv,
    ty: &Type,
    charset: FfiCharSet,
    span: Span,
) -> Result<FfiType, Diagnostic> {
    if *ty == Type::Void {
        return Ok(FfiType::Void);
    }
    if let Some(nk) = ty.num_kind() {
        return Ok(FfiType::Num(nk));
    }
    match ty {
        Type::Bool => Ok(FfiType::Bool),
        Type::String => Err(Diagnostic::new(
            "type",
            "extern string return type must be nullable 'string?' because native C functions may return NULL",
            span,
        )),
        Type::Nullable(inner) if **inner == Type::String => Ok(FfiType::CStringNullable(charset)),
        Type::Class(cid) if env.classes.get(cid.0).is_some_and(|c| c.kind != ClassKind::Class) => {
            if is_c_blittable_struct(env, *cid, false) {
                Ok(FfiType::Struct(cid.0 as u16))
            } else {
                Err(Diagnostic::new(
                    "type",
                    format!(
                        "extern by-value return struct '{}' must have [Layout(C)] with only primitive, bool, or nested [Layout(C)] struct fields ([Layout(Packed)] is not supported by-value)",
                        env.classes[cid.0].name
                    ),
                    span,
                ))
            }
        }
        other => Err(Diagnostic::new(
            "type",
            format!(
                "unsupported extern return type '{}' (allowed: void, primitive numerics, nint/nuint, bool, string?, or [Layout(C)] struct)",
                other.format(&env.classes, &env.enums, &env.interfaces)
            ),
            span,
        )),
    }
}

fn map_extern_param(
    env: &mut TypeEnv,
    p: &ParamInfo,
    charset: FfiCharSet,
    span: Span,
) -> Result<FfiType, Diagnostic> {
    if p.pass_mode != ParamPassMode::Value {
        let inner = if let Some(nk) = p.ty.num_kind() {
            FfiType::Num(nk)
        } else {
            match &p.ty {
                Type::Bool => FfiType::Bool,
                Type::Class(cid) if is_c_blittable_struct(env, *cid, true) => {
                    FfiType::Struct(cid.0 as u16)
                }
                other => {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "extern '{} {}' parameter must be a primitive numeric, bool, or [Layout(C)]/[Layout(Packed)] struct, found '{}'",
                            p.pass_mode.keyword_str(),
                            p.name,
                            other.format(&env.classes, &env.enums, &env.interfaces)
                        ),
                        span,
                    ));
                }
            }
        };
        return Ok(FfiType::ByRef {
            inner: Box::new(inner),
            mode: p.pass_mode,
        });
    }

    if let Some(nk) = p.ty.num_kind() {
        return Ok(FfiType::Num(nk));
    }
    match &p.ty {
        Type::Bool => Ok(FfiType::Bool),
        Type::String => Ok(FfiType::CString(charset)),
        Type::Nullable(inner) if **inner == Type::String => Ok(FfiType::CStringNullable(charset)),
        Type::Array(elem) => {
            let elem_ffi = map_element_ffi_type(env, elem, "array parameter", span)?;
            Ok(FfiType::Array {
                elem: Box::new(elem_ffi),
                readonly: false,
                nullable: false,
            })
        }
        Type::Nullable(inner) if matches!(inner.as_ref(), Type::Array(_)) => {
            if let Type::Array(elem) = inner.as_ref() {
                let elem_ffi = map_element_ffi_type(env, elem, "nullable array parameter", span)?;
                Ok(FfiType::Array {
                    elem: Box::new(elem_ffi),
                    readonly: false,
                    nullable: true,
                })
            } else {
                unreachable!()
            }
        }
        Type::SpanView { elem, readonly } => {
            let elem_ffi = map_element_ffi_type(env, elem, "Span parameter", span)?;
            Ok(FfiType::Span {
                elem: Box::new(elem_ffi),
                readonly: *readonly,
            })
        }
        Type::Class(cid) if env.classes.get(cid.0).is_some_and(|c| c.kind != ClassKind::Class) => {
            if is_c_blittable_struct(env, *cid, false) {
                Ok(FfiType::Struct(cid.0 as u16))
            } else {
                Err(Diagnostic::new(
                    "type",
                    format!(
                        "extern by-value parameter struct '{}' must have [Layout(C)] with only C-blittable fields ([Layout(Packed)] is only valid via 'ref'/'in'/'out', array, or Span)",
                        env.classes[cid.0].name
                    ),
                    span,
                ))
            }
        }
        Type::Func { params, return_ty } => {
            let sig_id = intern_callback_sig(env, params, return_ty, charset, span)?;
            Ok(FfiType::Callback(sig_id))
        }
        other => Err(Diagnostic::new(
            "type",
            format!(
                "unsupported extern parameter '{}' type '{}'",
                p.name,
                other.format(&env.classes, &env.enums, &env.interfaces)
            ),
            span,
        )),
    }
}

pub(super) fn intern_callback_sig(
    env: &mut TypeEnv,
    params: &[Type],
    return_ty: &Type,
    charset: FfiCharSet,
    span: Span,
) -> Result<u16, Diagnostic> {
    let mut ffi_params = Vec::with_capacity(params.len());
    for pty in params {
        let fp = if let Some(nk) = pty.num_kind() {
            FfiType::Num(nk)
        } else {
            match pty {
                Type::Bool => FfiType::Bool,
                Type::String => {
                    return Err(Diagnostic::new(
                        "type",
                        "FFI callback string parameter must be nullable 'string?' because native code may pass NULL",
                        span,
                    ));
                }
                Type::Nullable(inner) if **inner == Type::String => {
                    FfiType::CStringNullable(charset)
                }
                Type::Class(cid) if is_c_blittable_struct(env, *cid, false) => {
                    FfiType::Struct(cid.0 as u16)
                }
                other => {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "unsupported FFI callback parameter type '{}' (allowed: primitive numerics, nint/nuint, bool, string?, or [Layout(C)] struct)",
                            other.format(&env.classes, &env.enums, &env.interfaces)
                        ),
                        span,
                    ));
                }
            }
        };
        ffi_params.push(fp);
    }

    let ffi_ret = if *return_ty == Type::Void {
        FfiType::Void
    } else if let Some(nk) = return_ty.num_kind() {
        FfiType::Num(nk)
    } else {
        match return_ty {
            Type::Bool => FfiType::Bool,
            Type::Class(cid) if is_c_blittable_struct(env, *cid, false) => {
                FfiType::Struct(cid.0 as u16)
            }
            other => {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "unsupported FFI callback return type '{}' (allowed: void, primitive numerics, nint/nuint, bool, or [Layout(C)] struct)",
                        other.format(&env.classes, &env.enums, &env.interfaces)
                    ),
                    span,
                ));
            }
        }
    };

    let sig = FfiCallbackSig {
        params: ffi_params,
        return_ty: ffi_ret,
    };
    if let Some(pos) = env.callback_sigs.iter().position(|existing| *existing == sig) {
        return Ok(pos as u16);
    }
    let idx = env.callback_sigs.len() as u16;
    env.callback_sigs.push(sig);
    Ok(idx)
}

pub(super) fn check_extern_vararg_type(
    env: &TypeEnv,
    ty: &Type,
    charset: FfiCharSet,
    span: Span,
) -> Result<FfiType, Diagnostic> {
    if let Some(nk) = ty.num_kind() {
        let promoted = match nk {
            NumKind::SByte | NumKind::Byte | NumKind::Short | NumKind::UShort => NumKind::Int,
            NumKind::Float => NumKind::Double,
            other => other,
        };
        return Ok(FfiType::Num(promoted));
    }
    match ty {
        Type::Bool => Ok(FfiType::Num(NumKind::Int)),
        Type::String => Ok(FfiType::CString(charset)),
        Type::Nullable(inner) if **inner == Type::String => Ok(FfiType::CStringNullable(charset)),
        Type::Array(elem) => {
            let elem_ffi = map_element_ffi_type(env, elem, "variadic array argument", span)?;
            Ok(FfiType::Array {
                elem: Box::new(elem_ffi),
                readonly: false,
                nullable: false,
            })
        }
        Type::Nullable(inner) if matches!(inner.as_ref(), Type::Array(_)) => {
            if let Type::Array(elem) = inner.as_ref() {
                let elem_ffi =
                    map_element_ffi_type(env, elem, "nullable variadic array argument", span)?;
                Ok(FfiType::Array {
                    elem: Box::new(elem_ffi),
                    readonly: false,
                    nullable: true,
                })
            } else {
                unreachable!()
            }
        }
        Type::SpanView { elem, readonly } => {
            let elem_ffi = map_element_ffi_type(env, elem, "variadic Span argument", span)?;
            Ok(FfiType::Span {
                elem: Box::new(elem_ffi),
                readonly: *readonly,
            })
        }
        Type::Class(cid) if is_c_blittable_struct(env, *cid, false) => {
            Ok(FfiType::Struct(cid.0 as u16))
        }
        other => Err(Diagnostic::new(
            "type",
            format!(
                "unsupported C variadic argument type '{}'",
                other.format(&env.classes, &env.enums, &env.interfaces)
            ),
            span,
        )),
    }
}

pub(super) fn intern_variadic_sig(
    env: &mut TypeEnv,
    extern_id: u16,
    vararg_types: Vec<FfiType>,
) -> u16 {
    let sig = VariadicCallSig {
        extern_id,
        vararg_types,
    };
    if let Some(pos) = env.variadic_sigs.iter().position(|existing| *existing == sig) {
        return pos as u16;
    }
    let idx = env.variadic_sigs.len() as u16;
    env.variadic_sigs.push(sig);
    idx
}
