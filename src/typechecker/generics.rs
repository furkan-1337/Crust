use super::*;
use super::driver::*;
use super::members::*;
use super::resolve::*;

pub(super) fn instantiate_generic_interface(
    env: &mut TypeEnv,
    cname: &str,
    args: Vec<Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    use_span: Span,
) -> Result<InterfaceId, Diagnostic> {
    let key = (cname.to_string(), args.clone());
    if let Some(&iid) = env.inst_interfaces.get(&key) {
        return Ok(iid);
    }
    let tpl = env
        .generic_interfaces
        .get(cname)
        .expect("generic interface template")
        .clone();
    if args.len() != tpl.decl.type_params.len() {
        return Err(Diagnostic::new(
            "type",
            format!(
                "generic interface '{}' expects {} type argument(s), got {}",
                cname,
                tpl.decl.type_params.len(),
                args.len()
            ),
            use_span,
        ));
    }
    if mono_stack.len() >= MAX_MONO_DEPTH || mono_stack.contains(&key) {
        return Err(Diagnostic::new(
            "type",
            format!(
                "recursive generic instantiation cycle or depth exceeded for '{}'",
                format_inst_name(cname, &args, env)
            ),
            use_span,
        ));
    }
    let mut new_subst = HashMap::new();
    for (tp, arg) in tpl.decl.type_params.iter().zip(args.iter()) {
        new_subst.insert(tp.name.clone(), arg.clone());
    }
    validate_where_constraints(
        env,
        &tpl.decl.type_params,
        &new_subst,
        &tpl.scope,
        worklist,
        mono_stack,
        use_span,
    )?;

    let iid = InterfaceId(env.interfaces.len());
    let mangled = format_inst_name(cname, &args, env);
    env.interfaces.push(InterfaceInfo {
        id: iid,
        name: mangled,
        properties: HashMap::new(),
        methods: Vec::new(),
        method_map: HashMap::new(),
    });
    env.inst_interfaces.insert(key.clone(), iid);
    env.iface_origin.insert(iid, key.clone());

    mono_stack.push(key);
    let res = populate_interface_methods(
        env,
        iid,
        &tpl.decl,
        &tpl.scope,
        &new_subst,
        worklist,
        mono_stack,
    );
    mono_stack.pop();
    res?;
    Ok(iid)
}

pub(super) fn instantiate_generic_class(
    env: &mut TypeEnv,
    cname: &str,
    args: Vec<Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    use_span: Span,
) -> Result<ClassId, Diagnostic> {
    let key = (cname.to_string(), args.clone());
    if let Some(&cid) = env.inst_classes.get(&key) {
        return Ok(cid);
    }
    if mono_stack.len() >= MAX_MONO_DEPTH || mono_stack.contains(&key) {
        return Err(Diagnostic::new(
            "type",
            format!(
                "recursive generic instantiation cycle or depth exceeded for '{}'",
                format_inst_name(cname, &args, env)
            ),
            use_span,
        ));
    }

    let (
        attrs,
        type_params,
        kind,
        is_abstract,
        bases,
        fields,
        properties,
        constructors,
        destructor,
        methods,
        operators,
        indexer,
        scope,
        span,
    ) = if let Some(tpl) = env.generic_classes.get(cname).cloned() {
        (
            tpl.decl.attrs,
            tpl.decl.type_params,
            ClassKind::Class,
            tpl.decl.is_abstract,
            tpl.decl.bases,
            tpl.decl.fields,
            tpl.decl.properties,
            tpl.decl.constructors,
            tpl.decl.destructor,
            tpl.decl.methods,
            tpl.decl.operators,
            tpl.decl.indexer,
            tpl.scope,
            tpl.decl.span,
        )
    } else {
        let tpl = env
            .generic_structs
            .get(cname)
            .expect("generic struct template")
            .clone();
        let kind = if tpl.decl.is_record {
            ClassKind::Record
        } else {
            ClassKind::Struct
        };
        (
            tpl.decl.attrs,
            tpl.decl.type_params,
            kind,
            false,
            tpl.decl.interfaces,
            tpl.decl.fields,
            tpl.decl.properties,
            tpl.decl.constructors,
            None,
            tpl.decl.methods,
            tpl.decl.operators,
            tpl.decl.indexer,
            tpl.scope,
            tpl.decl.span,
        )
    };

    if args.len() != type_params.len() {
        return Err(Diagnostic::new(
            "type",
            format!(
                "generic type '{}' expects {} type argument(s), got {}",
                cname,
                type_params.len(),
                args.len()
            ),
            use_span,
        ));
    }

    let mut new_subst = HashMap::new();
    for (tp, arg) in type_params.iter().zip(args.iter()) {
        new_subst.insert(tp.name.clone(), arg.clone());
    }
    validate_where_constraints(
        env,
        &type_params,
        &new_subst,
        &scope,
        worklist,
        mono_stack,
        use_span,
    )?;

    let cid = ClassId(env.classes.len());
    let mangled = format_inst_name(cname, &args, env);
    env.classes
        .push(empty_class_info(cid, mangled.clone(), kind, is_abstract));
    env.inst_classes.insert(key.clone(), cid);
    env.class_origin.insert(cid, key.clone());
    env.owner_new_params.insert(
        MethodOwner::Class(cid),
        collect_new_constrained_params(&type_params),
    );

    let decl_view = TypeDeclView {
        cid,
        attrs,
        name: mangled,
        kind,
        is_abstract,
        bases,
        fields,
        properties,
        constructors,
        destructor,
        methods,
        operators,
        indexer,
        scope,
        span,
    };

    mono_stack.push(key);
    let res = (|| {
        resolve_type_bases(
            env,
            cid,
            &decl_view.name,
            kind,
            &decl_view.bases,
            &decl_view.scope,
            &new_subst,
            worklist,
            mono_stack,
        )?;
        populate_class_members(env, &decl_view, &new_subst, worklist, mono_stack)?;
        finalize_pending_layouts(env, worklist)
    })();
    mono_stack.pop();
    res?;
    Ok(cid)
}

pub(super) fn instantiate_generic_enum(
    env: &mut TypeEnv,
    cname: &str,
    args: Vec<Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    use_span: Span,
) -> Result<EnumId, Diagnostic> {
    let key = (cname.to_string(), args.clone());
    if let Some(&eid) = env.inst_enums.get(&key) {
        return Ok(eid);
    }
    if mono_stack.len() >= MAX_MONO_DEPTH || mono_stack.contains(&key) {
        return Err(Diagnostic::new(
            "type",
            format!(
                "recursive generic instantiation cycle or depth exceeded for '{}'",
                format_inst_name(cname, &args, env)
            ),
            use_span,
        ));
    }

    let tpl = env
        .generic_enums
        .get(cname)
        .expect("generic enum template")
        .clone();
    if args.len() != tpl.decl.type_params.len() {
        return Err(Diagnostic::new(
            "type",
            format!(
                "generic enum '{}' expects {} type argument(s), got {}",
                cname,
                tpl.decl.type_params.len(),
                args.len()
            ),
            use_span,
        ));
    }
    let mut new_subst = HashMap::new();
    for (tp, arg) in tpl.decl.type_params.iter().zip(args.iter()) {
        new_subst.insert(tp.name.clone(), arg.clone());
    }
    validate_where_constraints(
        env,
        &tpl.decl.type_params,
        &new_subst,
        &tpl.scope,
        worklist,
        mono_stack,
        use_span,
    )?;

    let eid = EnumId(env.enums.len());
    let mangled = format_inst_name(cname, &args, env);
    env.enums.push(EnumInfo {
        id: eid,
        name: mangled.clone(),
        underlying: None,
        is_flags: false,
        variant_values: Vec::new(),
        interfaces: Vec::new(),
        variants: Vec::new(),
        variant_map: HashMap::new(),
        methods: HashMap::new(),
        static_methods: HashMap::new(),
        generic_methods: HashMap::new(),
        generic_static_methods: HashMap::new(),
        iface_tables: HashMap::new(),
    });
    env.inst_enums.insert(key.clone(), eid);
    env.enum_origin.insert(eid, key.clone());
    env.owner_new_params.insert(
        MethodOwner::Enum(eid),
        collect_new_constrained_params(&tpl.decl.type_params),
    );

    mono_stack.push(key);
    let res = (|| {
        resolve_enum_interfaces(
            env,
            eid,
            &mangled,
            &tpl.decl.interfaces,
            &tpl.scope,
            &new_subst,
            worklist,
            mono_stack,
        )?;
        populate_enum_members(
            env,
            eid,
            &tpl.decl,
            &tpl.scope,
            &new_subst,
            worklist,
            mono_stack,
        )
    })();
    mono_stack.pop();
    res?;
    Ok(eid)
}

pub(super) fn instantiate_generic_func(
    env: &mut TypeEnv,
    cname: &str,
    args: Vec<Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    use_span: Span,
) -> Result<FuncId, Diagnostic> {
    let key = (cname.to_string(), args.clone());
    if let Some(&fid) = env.inst_funcs.get(&key) {
        return Ok(fid);
    }
    if mono_stack.len() >= MAX_MONO_DEPTH {
        return Err(Diagnostic::new(
            "type",
            format!(
                "generic instantiation depth exceeded for '{}'",
                format_inst_name(cname, &args, env)
            ),
            use_span,
        ));
    }
    let tpl = env
        .generic_funcs
        .get(cname)
        .expect("generic func template")
        .clone();
    if args.len() != tpl.decl.type_params.len() {
        return Err(Diagnostic::new(
            "type",
            format!(
                "generic function '{}' expects {} type argument(s), got {}",
                cname,
                tpl.decl.type_params.len(),
                args.len()
            ),
            use_span,
        ));
    }
    let mut new_subst = HashMap::new();
    for (tp, arg) in tpl.decl.type_params.iter().zip(args.iter()) {
        new_subst.insert(tp.name.clone(), arg.clone());
    }
    validate_where_constraints(
        env,
        &tpl.decl.type_params,
        &new_subst,
        &tpl.scope,
        worklist,
        mono_stack,
        use_span,
    )?;

    let fid = FuncId(env.functions.len());
    let mangled = format_inst_name(cname, &args, env);
    env.inst_funcs.insert(key, fid);
    env.functions.push(FuncSig {
        id: fid,
        name: mangled.clone(),
        visibility: Visibility::Public,
        is_static: false,
        owner: None,
        params: Vec::new(),
        return_ty: Type::Void,
        extern_id: None,
        is_variadic: false,
    });
    env.func_scopes.insert(fid, tpl.scope.clone());
    env.func_new_params.insert(fid, collect_new_constrained_params(&tpl.decl.type_params));

    let return_ty = resolve_type_expr_with(
        env,
        &tpl.decl.return_ty,
        &tpl.scope,
        &new_subst,
        worklist,
        mono_stack,
        tpl.decl.span,
    )?;
    let params = resolve_params_with(
        env,
        &tpl.decl.params,
        &tpl.scope,
        &new_subst,
        worklist,
        mono_stack,
    )?;
    env.functions[fid.0].params = params;
    env.functions[fid.0].return_ty = return_ty;
    worklist.pending_defaults.push(PendingParamDefault {
        target: PendingDefaultTarget::Func(fid),
        owner: None,
        scope: tpl.scope.clone(),
        subst: new_subst.clone(),
        raw_defaults: tpl.decl.params.iter().map(|p| p.default.clone()).collect(),
    });
    worklist
        .pending_funcs
        .push((fid, tpl.scope, new_subst, tpl.decl));
    Ok(fid)
}

pub(super) fn instantiate_generic_method(
    env: &mut TypeEnv,
    owner: MethodOwner,
    method_name: &str,
    tpl: GenericMethodTemplate,
    args: Vec<Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    use_span: Span,
) -> Result<FuncId, Diagnostic> {
    let key = (owner, method_name.to_string(), args.clone());
    if let Some(&fid) = env.inst_methods.get(&key) {
        return Ok(fid);
    }
    if mono_stack.len() >= MAX_MONO_DEPTH {
        return Err(Diagnostic::new(
            "type",
            format!("generic instantiation depth exceeded for method '{}'", method_name),
            use_span,
        ));
    }
    if args.len() != tpl.decl.type_params.len() {
        return Err(Diagnostic::new(
            "type",
            format!(
                "generic method '{}' expects {} type argument(s), got {}",
                method_name,
                tpl.decl.type_params.len(),
                args.len()
            ),
            use_span,
        ));
    }
    let mut combined_subst = tpl.owner_subst.clone();
    for (tp, arg) in tpl.decl.type_params.iter().zip(args.iter()) {
        combined_subst.insert(tp.name.clone(), arg.clone());
    }
    validate_where_constraints(
        env,
        &tpl.decl.type_params,
        &combined_subst,
        &tpl.owner_scope,
        worklist,
        mono_stack,
        use_span,
    )?;

    let owner_name = match owner {
        MethodOwner::Class(cid) => env.classes[cid.0].name.clone(),
        MethodOwner::Enum(eid) => env.enums[eid.0].name.clone(),
    };
    let fid = FuncId(env.functions.len());
    let mangled = format!("{}.{}", owner_name, format_inst_name(method_name, &args, env));
    env.inst_methods.insert(key, fid);
    let mut method_new_params = collect_new_constrained_params(&tpl.decl.type_params);
    let method_tp_names: HashSet<&str> =
        tpl.decl.type_params.iter().map(|tp| tp.name.as_str()).collect();
    if let Some(owner_np) = env.owner_new_params.get(&owner) {
        for np in owner_np {
            if !method_tp_names.contains(np.as_str()) {
                method_new_params.insert(np.clone());
            }
        }
    }
    env.func_new_params.insert(fid, method_new_params);
    env.functions.push(FuncSig {
        id: fid,
        name: mangled,
        visibility: tpl.decl.visibility,
        is_static: tpl.decl.is_static,
        owner: Some(owner),
        params: Vec::new(),
        return_ty: Type::Void,
        extern_id: None,
        is_variadic: false,
    });

    let return_ty = resolve_type_expr_with(
        env,
        &tpl.decl.return_ty,
        &tpl.owner_scope,
        &combined_subst,
        worklist,
        mono_stack,
        tpl.decl.span,
    )?;
    let params = resolve_params_with(
        env,
        &tpl.decl.params,
        &tpl.owner_scope,
        &combined_subst,
        worklist,
        mono_stack,
    )?;
    env.functions[fid.0].params = params;
    env.functions[fid.0].return_ty = return_ty;
    worklist.pending_defaults.push(PendingParamDefault {
        target: PendingDefaultTarget::Func(fid),
        owner: Some(owner),
        scope: tpl.owner_scope.clone(),
        subst: combined_subst.clone(),
        raw_defaults: tpl.decl.params.iter().map(|p| p.default.clone()).collect(),
    });
    worklist.pending_methods.push((
        fid,
        Some(owner),
        tpl.owner_scope,
        combined_subst,
        tpl.decl,
    ));
    Ok(fid)
}

