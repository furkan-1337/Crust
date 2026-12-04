use super::*;
use super::fn_ctx::*;
use super::generics::*;

pub(super) fn canonical_name(scope: &NameScope, name: &str) -> String {
    if scope.namespace.is_empty() {
        name.to_string()
    } else {
        format!("{}.{}", scope.namespace.join("."), name)
    }
}

pub(super) fn collect_new_constrained_params(type_params: &[TypeParam]) -> HashSet<String> {
    type_params
        .iter()
        .filter(|tp| {
            tp.constraints.iter().any(|(c, _)| {
                matches!(
                    c,
                    GenericConstraint::New
                        | GenericConstraint::Struct
                        | GenericConstraint::Unmanaged
                )
            })
        })
        .map(|tp| tp.name.clone())
        .collect()
}

pub(super) fn validate_type_params_unique(type_params: &[TypeParam]) -> Result<(), Diagnostic> {
    let mut seen = HashSet::new();
    for tp in type_params {
        if !seen.insert(&tp.name) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate type parameter '{}'", tp.name),
                tp.span,
            ));
        }
        let mut has_struct = false;
        let mut has_class = false;
        let mut has_unmanaged = false;
        let mut has_notnull = false;
        let mut has_new = false;
        for (constraint, cspan) in &tp.constraints {
            match constraint {
                GenericConstraint::Struct => {
                    if has_struct {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate 'struct' constraint on type parameter '{}'", tp.name),
                            *cspan,
                        ));
                    }
                    has_struct = true;
                }
                GenericConstraint::Class => {
                    if has_class {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate 'class' constraint on type parameter '{}'", tp.name),
                            *cspan,
                        ));
                    }
                    has_class = true;
                }
                GenericConstraint::Unmanaged => {
                    if has_unmanaged {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate 'unmanaged' constraint on type parameter '{}'", tp.name),
                            *cspan,
                        ));
                    }
                    has_unmanaged = true;
                }
                GenericConstraint::NotNull => {
                    if has_notnull {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate 'notnull' constraint on type parameter '{}'", tp.name),
                            *cspan,
                        ));
                    }
                    has_notnull = true;
                }
                GenericConstraint::New => {
                    if has_new {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate 'new()' constraint on type parameter '{}'", tp.name),
                            *cspan,
                        ));
                    }
                    has_new = true;
                }
                GenericConstraint::BaseType(_) => {}
            }
        }
        if has_struct && has_class {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "type parameter '{}' cannot have both 'struct' and 'class' constraints",
                    tp.name
                ),
                tp.span,
            ));
        }
        if has_class && has_unmanaged {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "type parameter '{}' cannot have both 'class' and 'unmanaged' constraints",
                    tp.name
                ),
                tp.span,
            ));
        }
        if has_struct && has_unmanaged {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "type parameter '{}' cannot have both 'struct' and 'unmanaged' constraints ('unmanaged' implies 'struct')",
                    tp.name
                ),
                tp.span,
            ));
        }
        if (has_struct || has_unmanaged) && has_notnull {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "type parameter '{}' cannot combine 'notnull' with '{}' (already non-nullable)",
                    tp.name,
                    if has_unmanaged { "unmanaged" } else { "struct" }
                ),
                tp.span,
            ));
        }
        if (has_struct || has_unmanaged) && has_new {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "the 'new()' constraint cannot be used with the '{}' constraint on type parameter '{}'",
                    if has_unmanaged { "unmanaged" } else { "struct" },
                    tp.name
                ),
                tp.span,
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_declared_type_param_bounds(
    env: &TypeEnv,
    type_params: &[TypeParam],
    scope: &NameScope,
) -> Result<(), Diagnostic> {
    for tp in type_params {
        let has_struct = tp
            .constraints
            .iter()
            .any(|(c, _)| matches!(c, GenericConstraint::Struct | GenericConstraint::Unmanaged));
        let mut class_bound_count = 0usize;
        for (constraint, cspan) in &tp.constraints {
            if let GenericConstraint::BaseType(TypeExpr::Named { path, .. }) = constraint {
                let resolved = resolve_type_target(env, path, scope, *cspan)?;
                let is_class_bound = matches!(
                    resolved,
                    Some(ResolvedTypeTarget::Concrete(Type::Class(cid)))
                        if env.classes[cid.0].kind == ClassKind::Class
                ) || matches!(resolved, Some(ResolvedTypeTarget::GenericClass(_)));
                if is_class_bound {
                    if has_struct {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type parameter '{}' cannot combine 'struct'/'unmanaged' with class constraint '{}'",
                                tp.name,
                                path.join(".")
                            ),
                            *cspan,
                        ));
                    }
                    class_bound_count += 1;
                    if class_bound_count > 1 {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type parameter '{}' cannot have multiple class constraints",
                                tp.name
                            ),
                            *cspan,
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn empty_class_info(id: ClassId, name: String, kind: ClassKind, is_abstract: bool) -> ClassInfo {
    ClassInfo {
        id,
        name,
        kind,
        is_abstract,
        base_class: None,
        interfaces: Vec::new(),
        layout: None,
        fields: Vec::new(),
        field_map: HashMap::new(),
        static_fields: Vec::new(),
        static_field_map: HashMap::new(),
        properties: HashMap::new(),
        ctors: Vec::new(),
        dtor: None,
        methods: HashMap::new(),
        static_methods: HashMap::new(),
        method_by_sig: HashMap::new(),
        generic_methods: HashMap::new(),
        generic_static_methods: HashMap::new(),
        operators: Vec::new(),
        indexer: None,
        method_modifiers: HashMap::new(),
        method_owners: HashMap::new(),
        vtable: Vec::new(),
        vtable_slots: HashMap::new(),
        iface_tables: HashMap::new(),
    }
}

pub(super) fn validate_weak_storage_type(
    ty: &Type,
    classes: &[ClassInfo],
    enums: &[EnumInfo],
    interfaces: &[InterfaceInfo],
    span: Span,
) -> Result<(), Diagnostic> {
    let Some(inner) = ty.unwrap_nullable() else {
        return Err(Diagnostic::new(
            "type",
            format!(
                "weak variable or field must be nullable (use '{}?')",
                ty.format(classes, enums, interfaces)
            ),
            span,
        ));
    };
    if !inner.is_heap_reference(classes) {
        return Err(Diagnostic::new(
            "type",
            format!(
                "'weak' can only be applied to nullable reference types (class, interface, array, or Func/Action), found '{}'",
                ty.format(classes, enums, interfaces)
            ),
            span,
        ));
    }
    Ok(())
}

pub(super) fn format_inst_name(base: &str, args: &[Type], env: &TypeEnv) -> String {
    let strs: Vec<String> = args
        .iter()
        .map(|t| t.format(&env.classes, &env.enums, &env.interfaces))
        .collect();
    format!("{}<{}>", base, strs.join(", "))
}

pub(super) fn expand_alias_path<'a>(path: &[String], scope: &NameScope) -> Vec<String> {
    if let Some(first) = path.first() {
        for u in &scope.usings {
            if let UsingKind::Alias { alias, path: ap } = &u.kind {
                if alias == first {
                    let mut full = ap.clone();
                    full.extend(path[1..].iter().cloned());
                    return full;
                }
            }
        }
    }
    path.to_vec()
}

pub(super) fn resolve_type_target(
    env: &TypeEnv,
    path: &[String],
    scope: &NameScope,
    span: Span,
) -> Result<Option<ResolvedTypeTarget>, Diagnostic> {
    let check_exact = |cname: &str| -> Option<ResolvedTypeTarget> {
        if let Some(&cid) = env.class_map.get(cname) {
            Some(ResolvedTypeTarget::Concrete(Type::Class(cid)))
        } else if let Some(&eid) = env.enum_map.get(cname) {
            Some(ResolvedTypeTarget::Concrete(Type::Enum(eid)))
        } else if let Some(&iid) = env.interface_map.get(cname) {
            Some(ResolvedTypeTarget::Concrete(Type::Interface(iid)))
        } else if env.generic_classes.contains_key(cname) {
            Some(ResolvedTypeTarget::GenericClass(cname.to_string()))
        } else if env.generic_structs.contains_key(cname) {
            Some(ResolvedTypeTarget::GenericStruct(cname.to_string()))
        } else if env.generic_enums.contains_key(cname) {
            Some(ResolvedTypeTarget::GenericEnum(cname.to_string()))
        } else if env.generic_interfaces.contains_key(cname) {
            Some(ResolvedTypeTarget::GenericInterface(cname.to_string()))
        } else {
            None
        }
    };

    let eff_path = expand_alias_path(path, scope);
    if eff_path != path {
        let cname = eff_path.join(".");
        if let Some(hit) = check_exact(&cname) {
            return Ok(Some(hit));
        }
    }

    let suffix = path.join(".");
    for i in (0..=scope.namespace.len()).rev() {
        let cname = if i == 0 {
            suffix.clone()
        } else {
            format!("{}.{}", scope.namespace[..i].join("."), suffix)
        };
        if let Some(hit) = check_exact(&cname) {
            return Ok(Some(hit));
        }
    }

    let mut found: Vec<(String, ResolvedTypeTarget)> = Vec::new();
    let mut seen_names = HashSet::new();
    for u in &scope.usings {
        if let UsingKind::Namespace(ns) = &u.kind {
            let cname = format!("{}.{}", ns.join("."), suffix);
            if seen_names.insert(cname.clone()) {
                if let Some(hit) = check_exact(&cname) {
                    found.push((cname, hit));
                }
            }
        }
    }

    if found.len() > 1 {
        let names: Vec<String> = found.into_iter().map(|(n, _)| n).collect();
        return Err(Diagnostic::new(
            "type",
            format!(
                "ambiguous type reference '{}'; candidates: {}",
                suffix,
                names.join(", ")
            ),
            span,
        ));
    }

    Ok(found.into_iter().next().map(|(_, t)| t))
}

pub(super) fn resolve_func_target(
    env: &TypeEnv,
    path: &[String],
    scope: &NameScope,
    span: Span,
) -> Result<Option<ResolvedFuncTarget>, Diagnostic> {
    let check_exact = |cname: &str| -> Option<ResolvedFuncTarget> {
        if let Some(fids) = env.func_map.get(cname) {
            Some(ResolvedFuncTarget::Concrete(fids.clone()))
        } else if env.generic_funcs.contains_key(cname) {
            Some(ResolvedFuncTarget::Generic(cname.to_string()))
        } else {
            None
        }
    };

    let eff_path = expand_alias_path(path, scope);
    if eff_path != path {
        let cname = eff_path.join(".");
        if let Some(hit) = check_exact(&cname) {
            return Ok(Some(hit));
        }
    }

    let suffix = path.join(".");
    for i in (0..=scope.namespace.len()).rev() {
        let cname = if i == 0 {
            suffix.clone()
        } else {
            format!("{}.{}", scope.namespace[..i].join("."), suffix)
        };
        if let Some(hit) = check_exact(&cname) {
            return Ok(Some(hit));
        }
    }

    let mut found: Vec<(String, ResolvedFuncTarget)> = Vec::new();
    let mut seen_names = HashSet::new();
    for u in &scope.usings {
        if let UsingKind::Namespace(ns) = &u.kind {
            let cname = format!("{}.{}", ns.join("."), suffix);
            if seen_names.insert(cname.clone()) {
                if let Some(hit) = check_exact(&cname) {
                    found.push((cname, hit));
                }
            }
        }
    }

    if found.len() > 1 {
        let names: Vec<String> = found.into_iter().map(|(n, _)| n).collect();
        return Err(Diagnostic::new(
            "type",
            format!(
                "ambiguous function reference '{}'; candidates: {}",
                suffix,
                names.join(", ")
            ),
            span,
        ));
    }

    Ok(found.into_iter().next().map(|(_, t)| t))
}

pub(super) fn resolve_global_target(
    env: &TypeEnv,
    name: &str,
    scope: &NameScope,
) -> Option<GlobalId> {
    if let Some(&gid) = env.global_map.get(name) {
        return Some(gid);
    }
    let _ = scope;
    None
}

pub(super) fn validate_where_constraints(
    env: &mut TypeEnv,
    type_params: &[TypeParam],
    subst: &HashMap<String, Type>,
    tpl_scope: &NameScope,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    use_span: Span,
) -> Result<(), Diagnostic> {
    for tp in type_params {
        if tp.constraints.is_empty() {
            continue;
        }
        let arg_ty = &subst[&tp.name];
        for (constraint, _) in &tp.constraints {
            match constraint {
                GenericConstraint::Struct => {
                    if !arg_ty.is_value_type(&env.classes, &env.enums) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type argument '{}' must be a non-nullable value type to satisfy constraint 'struct' for type parameter '{}'",
                                arg_ty.format(&env.classes, &env.enums, &env.interfaces),
                                tp.name
                            ),
                            use_span,
                        ));
                    }
                }
                GenericConstraint::Class => {
                    if !arg_ty.is_class_constraint_match(&env.classes) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type argument '{}' must be a reference type to satisfy constraint 'class' for type parameter '{}'",
                                arg_ty.format(&env.classes, &env.enums, &env.interfaces),
                                tp.name
                            ),
                            use_span,
                        ));
                    }
                }
                GenericConstraint::Unmanaged => {
                    if !arg_ty.is_unmanaged(&env.classes, &env.enums) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type argument '{}' must be an unmanaged type to satisfy constraint 'unmanaged' for type parameter '{}'",
                                arg_ty.format(&env.classes, &env.enums, &env.interfaces),
                                tp.name
                            ),
                            use_span,
                        ));
                    }
                }
                GenericConstraint::NotNull => {
                    if !arg_ty.is_notnull() {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type argument '{}' cannot satisfy constraint 'notnull' for type parameter '{}'",
                                arg_ty.format(&env.classes, &env.enums, &env.interfaces),
                                tp.name
                            ),
                            use_span,
                        ));
                    }
                }
                GenericConstraint::New => {
                    if !env.type_has_parameterless_new(arg_ty) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type argument '{}' must have a public parameterless constructor to satisfy constraint 'new()' for type parameter '{}'",
                                arg_ty.format(&env.classes, &env.enums, &env.interfaces),
                                tp.name
                            ),
                            use_span,
                        ));
                    }
                }
                GenericConstraint::BaseType(bound_expr) => {
                    let bound_ty = resolve_value_type_with(
                        env,
                        bound_expr,
                        tpl_scope,
                        subst,
                        worklist,
                        mono_stack,
                        use_span,
                    )?;
                    if !env.is_assignable_subtype(arg_ty, &bound_ty) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "type argument '{}' does not satisfy constraint '{}' for type parameter '{}'",
                                arg_ty.format(&env.classes, &env.enums, &env.interfaces),
                                bound_ty.format(&env.classes, &env.enums, &env.interfaces),
                                tp.name
                            ),
                            use_span,
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn resolve_value_type_with(
    env: &mut TypeEnv,
    expr: &TypeExpr,
    scope: &NameScope,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    span: Span,
) -> Result<Type, Diagnostic> {
    let ty = resolve_type_expr_with(env, expr, scope, subst, worklist, mono_stack, span)?;
    if ty == Type::Void {
        return Err(Diagnostic::new(
            "type",
            "'void' cannot be used as a variable, field, parameter, or array element type",
            span,
        ));
    }
    Ok(ty)
}

pub(super) fn resolve_type_expr_with(
    env: &mut TypeEnv,
    expr: &TypeExpr,
    scope: &NameScope,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    span: Span,
) -> Result<Type, Diagnostic> {
    match expr {
        TypeExpr::SByte => Ok(Type::SByte),
        TypeExpr::Byte => Ok(Type::Byte),
        TypeExpr::Short => Ok(Type::Short),
        TypeExpr::UShort => Ok(Type::UShort),
        TypeExpr::Int => Ok(Type::Int),
        TypeExpr::UInt => Ok(Type::UInt),
        TypeExpr::Long => Ok(Type::Long),
        TypeExpr::ULong => Ok(Type::ULong),
        TypeExpr::NInt => Ok(Type::NInt),
        TypeExpr::NUInt => Ok(Type::NUInt),
        TypeExpr::Float => Ok(Type::Float),
        TypeExpr::Double => Ok(Type::Double),
        TypeExpr::Bool => Ok(Type::Bool),
        TypeExpr::String => Ok(Type::String),
        TypeExpr::Void => Ok(Type::Void),
        TypeExpr::Named { path, type_args } => {
            if path.len() == 1 && type_args.is_empty() {
                if let Some(sub_ty) = subst.get(&path[0]) {
                    return Ok(sub_ty.clone());
                }
            }

            if path.len() == 1 && path[0] == "Action" {
                let mut params = Vec::with_capacity(type_args.len());
                for ta in type_args {
                    params.push(resolve_value_type_with(
                        env, ta, scope, subst, worklist, mono_stack, span,
                    )?);
                }
                return Ok(Type::Func {
                    params,
                    return_ty: Box::new(Type::Void),
                });
            }

            if path.len() == 1 && path[0] == "Func" {
                if type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "'Func' requires at least a return type argument (e.g. Func<int>)",
                        span,
                    ));
                }
                let mut resolved = Vec::with_capacity(type_args.len());
                for ta in type_args {
                    resolved.push(resolve_value_type_with(
                        env, ta, scope, subst, worklist, mono_stack, span,
                    )?);
                }
                let ret = resolved.pop().unwrap();
                return Ok(Type::Func {
                    params: resolved,
                    return_ty: Box::new(ret),
                });
            }

            if path.len() == 1 && path[0] == "Weak" {
                if type_args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "'Weak<T>' requires exactly 1 type argument",
                        span,
                    ));
                }
                let inner = resolve_value_type_with(
                    env, &type_args[0], scope, subst, worklist, mono_stack, span,
                )?;
                if !inner.is_heap_reference(&env.classes) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "'Weak<T>' requires a non-nullable reference type (class, interface, array, or Func/Action), found '{}'",
                            inner.format(&env.classes, &env.enums, &env.interfaces)
                        ),
                        span,
                    ));
                }
                return Ok(Type::Weak(Box::new(inner)));
            }

            if path.len() == 1 && (path[0] == "Span" || path[0] == "ReadOnlySpan") {
                let readonly = path[0] == "ReadOnlySpan";
                if type_args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        format!("'{}<T>' requires exactly 1 type argument", path[0]),
                        span,
                    ));
                }
                let inner = resolve_value_type_with(
                    env, &type_args[0], scope, subst, worklist, mono_stack, span,
                )?;
                return Ok(Type::SpanView {
                    elem: Box::new(inner),
                    readonly,
                });
            }

            if path.len() == 1 && path[0] == "List" {
                if type_args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "'List<T>' requires exactly 1 type argument",
                        span,
                    ));
                }
                let inner = resolve_value_type_with(
                    env, &type_args[0], scope, subst, worklist, mono_stack, span,
                )?;
                return Ok(Type::List(Box::new(inner)));
            }

            if path.len() == 1 && path[0] == "Dictionary" {
                if type_args.len() != 2 {
                    return Err(Diagnostic::new(
                        "type",
                        "'Dictionary<K, V>' requires exactly 2 type arguments",
                        span,
                    ));
                }
                let k = resolve_value_type_with(
                    env, &type_args[0], scope, subst, worklist, mono_stack, span,
                )?;
                let v = resolve_value_type_with(
                    env, &type_args[1], scope, subst, worklist, mono_stack, span,
                )?;
                return Ok(Type::Map(Box::new(k), Box::new(v)));
            }

            if path.len() == 1 && path[0] == "HashSet" {
                if type_args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "'HashSet<T>' requires exactly 1 type argument",
                        span,
                    ));
                }
                let inner = resolve_value_type_with(
                    env, &type_args[0], scope, subst, worklist, mono_stack, span,
                )?;
                return Ok(Type::Set(Box::new(inner)));
            }

            if path.len() == 1 && path[0] == "JsonValue" {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "'JsonValue' is not generic",
                        span,
                    ));
                }
                return Ok(Type::Json);
            }

            if path.len() == 1 && path[0] == "Channel" {
                if type_args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "'Channel<T>' requires exactly 1 type argument",
                        span,
                    ));
                }
                let inner = resolve_value_type_with(
                    env, &type_args[0], scope, subst, worklist, mono_stack, span,
                )?;
                return Ok(Type::Channel(Box::new(inner)));
            }

            if path.len() == 1 && path[0] == "Task" {
                if type_args.len() != 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "'Task<T>' requires exactly 1 type argument (use 'Task<void>' for no return value)",
                        span,
                    ));
                }
                let inner = resolve_type_expr_with(
                    env, &type_args[0], scope, subst, worklist, mono_stack, span,
                )?;
                return Ok(Type::Task(Box::new(inner)));
            }

            if path.len() == 1 && path[0] == "FfiCallback" {
                if !type_args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "'FfiCallback' is not generic",
                        span,
                    ));
                }
                return Ok(Type::FfiCallback);
            }

            let target = resolve_type_target(env, path, scope, span)?;
            match target {
                Some(ResolvedTypeTarget::Concrete(ty)) => {
                    if !type_args.is_empty() {
                        return Err(Diagnostic::new(
                            "type",
                            format!("type '{}' is not generic", path.join(".")),
                            span,
                        ));
                    }
                    Ok(ty)
                }
                Some(ResolvedTypeTarget::GenericClass(cname))
                | Some(ResolvedTypeTarget::GenericStruct(cname)) => {
                    let mut args = Vec::with_capacity(type_args.len());
                    for ta in type_args {
                        args.push(resolve_value_type_with(
                            env, ta, scope, subst, worklist, mono_stack, span,
                        )?);
                    }
                    let cid =
                        instantiate_generic_class(env, &cname, args, worklist, mono_stack, span)?;
                    Ok(Type::Class(cid))
                }
                Some(ResolvedTypeTarget::GenericEnum(cname)) => {
                    let mut args = Vec::with_capacity(type_args.len());
                    for ta in type_args {
                        args.push(resolve_value_type_with(
                            env, ta, scope, subst, worklist, mono_stack, span,
                        )?);
                    }
                    let eid =
                        instantiate_generic_enum(env, &cname, args, worklist, mono_stack, span)?;
                    Ok(Type::Enum(eid))
                }
                Some(ResolvedTypeTarget::GenericInterface(cname)) => {
                    let mut args = Vec::with_capacity(type_args.len());
                    for ta in type_args {
                        args.push(resolve_value_type_with(
                            env, ta, scope, subst, worklist, mono_stack, span,
                        )?);
                    }
                    let iid = instantiate_generic_interface(
                        env, &cname, args, worklist, mono_stack, span,
                    )?;
                    Ok(Type::Interface(iid))
                }
                None => Err(Diagnostic::new(
                    "type",
                    format!("unknown type '{}'", path.join(".")),
                    span,
                )),
            }
        }
        TypeExpr::Array(inner) => {
            let elem =
                resolve_value_type_with(env, inner, scope, subst, worklist, mono_stack, span)?;
            Ok(Type::Array(Box::new(elem)))
        }
        TypeExpr::Nullable(inner) => {
            let base =
                resolve_value_type_with(env, inner, scope, subst, worklist, mono_stack, span)?;
            if matches!(base, Type::SpanView { .. }) {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "nullable '{}' is not supported (Span/ReadOnlySpan cannot be nullable)",
                        base.format(&env.classes, &env.enums, &env.interfaces)
                    ),
                    span,
                ));
            }
            Ok(Type::nullable(base))
        }
        TypeExpr::Tuple(elems) => {
            if elems.len() < 2 {
                return Err(Diagnostic::new(
                    "type",
                    "tuple types must have at least 2 elements",
                    span,
                ));
            }
            let mut resolved = Vec::with_capacity(elems.len());
            let mut seen_names = HashSet::new();
            for (idx, (lbl_opt, te)) in elems.iter().enumerate() {
                if let Some(lbl) = lbl_opt {
                    if !seen_names.insert(lbl.clone()) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate tuple element name '{}'", lbl),
                            span,
                        ));
                    }
                    if let Some(rest) = lbl.strip_prefix("Item") {
                        if let Ok(n) = rest.parse::<usize>() {
                            if n >= 1 && n <= elems.len() && n != idx + 1 {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "tuple element name '{}' is reserved for element {}",
                                        lbl, n
                                    ),
                                    span,
                                ));
                            }
                        }
                    }
                }
                let ty =
                    resolve_value_type_with(env, te, scope, subst, worklist, mono_stack, span)?;
                resolved.push((lbl_opt.clone(), ty));
            }
            let elem_types: Vec<Type> = resolved.iter().map(|(_, t)| t.clone()).collect();
            let class_id = env.intern_tuple_class(&elem_types);
            Ok(Type::Tuple(Box::new(TupleType {
                class_id,
                elems: resolved,
            })))
        }
    }
}

pub(super) fn resolve_params_with(
    env: &mut TypeEnv,
    params: &[Param],
    scope: &NameScope,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
) -> Result<Vec<ParamInfo>, Diagnostic> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(params.len());
    for (i, p) in params.iter().enumerate() {
        if !seen.insert(p.name.clone()) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate parameter name '{}'", p.name),
                p.span,
            ));
        }
        if p.is_params && i + 1 != params.len() {
            return Err(Diagnostic::new(
                "type",
                "a 'params' parameter must be the last parameter in a parameter list",
                p.span,
            ));
        }
        if p.pass_mode != ParamPassMode::Value {
            if p.is_params {
                return Err(Diagnostic::new(
                    "type",
                    "a 'params' parameter cannot have 'ref', 'in', or 'out' modifier",
                    p.span,
                ));
            }
            if p.default.is_some() {
                return Err(Diagnostic::new(
                    "type",
                    "a 'ref', 'in', or 'out' parameter cannot have a default value",
                    p.span,
                ));
            }
        }
        let ty = resolve_value_type_with(env, &p.ty, scope, subst, worklist, mono_stack, p.span)?;
        if p.is_params && !matches!(ty, Type::Array(_)) {
            return Err(Diagnostic::new(
                "type",
                "the parameter type following 'params' must be a single-dimensional array type",
                p.span,
            ));
        }
        out.push(ParamInfo {
            name: p.name.clone(),
            ty,
            pass_mode: p.pass_mode,
            has_default: p.default.is_some(),
            is_params: p.is_params,
        });
    }
    Ok(out)
}

pub(super) fn flush_pending_defaults(
    env: &mut TypeEnv,
    worklist: &mut MonoWorklist,
    typed_funcs_by_id: &mut HashMap<usize, TypedFunc>,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
) -> Result<(), Diagnostic> {
    while let Some(item) = worklist.pending_defaults.pop() {
        let param_types: Vec<Type> = match item.target {
            PendingDefaultTarget::Func(fid) => env.functions[fid.0]
                .params
                .iter()
                .map(|p| p.ty.clone())
                .collect(),
            PendingDefaultTarget::Interface(iid, midx) => env.interfaces[iid.0].methods[midx]
                .params
                .iter()
                .map(|p| p.ty.clone())
                .collect(),
        };
        let mut checked_defaults = Vec::with_capacity(item.raw_defaults.len());
        let mut fc = FnChecker::new(
            env,
            worklist,
            typed_funcs_by_id,
            mono_stack,
            item.scope,
            item.subst,
            item.owner,
            None,
            false,
            false,
        );
        for (raw_opt, pty) in item.raw_defaults.iter().zip(param_types.iter()) {
            if let Some(raw) = raw_opt {
                checked_defaults.push(Some(fc.check_expr_expect(raw, pty)?));
            } else {
                checked_defaults.push(None);
            }
        }
        match item.target {
            PendingDefaultTarget::Func(fid) => {
                env.func_defaults.insert(fid, checked_defaults);
            }
            PendingDefaultTarget::Interface(iid, midx) => {
                env.iface_defaults.insert((iid, midx), checked_defaults);
            }
        }
    }
    Ok(())
}

pub(super) fn flush_pending_static_inits(
    env: &mut TypeEnv,
    worklist: &mut MonoWorklist,
    typed_funcs_by_id: &mut HashMap<usize, TypedFunc>,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    out_stmts: &mut Vec<TypedStmt>,
) -> Result<(), Diagnostic> {
    while let Some(item) = worklist.pending_static_inits.pop_front() {
        let checked_init = if let Some(init_expr) = &item.init {
            let mut fc = FnChecker::new(
                env,
                worklist,
                typed_funcs_by_id,
                mono_stack,
                item.scope,
                item.subst,
                Some(MethodOwner::Class(item.owner_cid)),
                None,
                false,
                false,
            );
            Some(fc.check_expr_expect(init_expr, &item.ty)?)
        } else if item.ty.requires_explicit_init(&env.classes, &env.enums) && !item.is_weak {
            let gname = &env.globals[item.global_id.0].name;
            return Err(Diagnostic::new(
                "type",
                format!(
                    "static field '{}' of type '{}' requires an initializer",
                    gname,
                    item.ty.format(&env.classes, &env.enums, &env.interfaces)
                ),
                item.span,
            ));
        } else {
            None
        };
        out_stmts.push(TypedStmt::GlobalDecl {
            slot: item.global_id.0 as u16,
            ty: item.ty,
            is_const: item.is_const,
            is_weak: item.is_weak,
            effectively_immutable: item.is_const,
            init: checked_init,
        });
    }
    Ok(())
}

