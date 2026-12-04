use super::*;
use super::builtins::*;
use super::fn_ctx::*;
use super::resolve::*;

pub(super) fn populate_interface_methods(
    env: &mut TypeEnv,
    iid: InterfaceId,
    iface: &InterfaceDecl,
    scope: &NameScope,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
) -> Result<(), Diagnostic> {
    let mut properties = HashMap::new();
    let mut method_map: HashMap<String, Vec<usize>> = HashMap::new();
    let mut methods = Vec::new();
    let iface_name = env.interfaces[iid.0].name.clone();

    for ip in &iface.properties {
        if properties.contains_key(&ip.name) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate property '{}' in interface '{}'", ip.name, iface_name),
                ip.span,
            ));
        }
        let prop_ty =
            resolve_value_type_with(env, &ip.ty, scope, subst, worklist, mono_stack, ip.span)?;
        let getter_idx = if ip.has_get {
            let gname = format!("get_{}", ip.name);
            let idx = methods.len();
            method_map.entry(gname.clone()).or_default().push(idx);
            methods.push(InterfaceMethodSig {
                name: gname,
                params: Vec::new(),
                return_ty: prop_ty.clone(),
                index: idx,
            });
            Some(idx)
        } else {
            None
        };
        let setter_idx = if ip.has_set {
            let sname = format!("set_{}", ip.name);
            let idx = methods.len();
            method_map.entry(sname.clone()).or_default().push(idx);
            methods.push(InterfaceMethodSig {
                name: sname,
                params: vec![ParamInfo {
                    name: "value".to_string(),
                    ty: prop_ty.clone(),
                    pass_mode: ParamPassMode::Value,
                    has_default: false,
                    is_params: false,
                }],
                return_ty: Type::Void,
                index: idx,
            });
            Some(idx)
        } else {
            None
        };
        properties.insert(
            ip.name.clone(),
            InterfacePropertyInfo {
                name: ip.name.clone(),
                ty: prop_ty,
                getter_idx,
                setter_idx,
            },
        );
    }

    for im in &iface.methods {
        if properties.contains_key(&im.name) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate member '{}' in interface '{}'", im.name, iface_name),
                im.span,
            ));
        }
        let return_ty =
            resolve_type_expr_with(env, &im.return_ty, scope, subst, worklist, mono_stack, im.span)?;
        let params = resolve_params_with(env, &im.params, scope, subst, worklist, mono_stack)?;
        if let Some(existing) = method_map.get(&im.name) {
            for &midx in existing {
                let ep = &methods[midx].params;
                if ep.len() == params.len()
                    && ep
                        .iter()
                        .zip(params.iter())
                        .all(|(a, b)| a.ty == b.ty && a.pass_mode.is_by_ref() == b.pass_mode.is_by_ref())
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "interface '{}' already defines method '{}' with the same parameter types",
                            iface_name, im.name
                        ),
                        im.span,
                    ));
                }
            }
        }
        let idx = methods.len();
        method_map.entry(im.name.clone()).or_default().push(idx);
        methods.push(InterfaceMethodSig {
            name: im.name.clone(),
            params,
            return_ty,
            index: idx,
        });
        worklist.pending_defaults.push(PendingParamDefault {
            target: PendingDefaultTarget::Interface(iid, idx),
            owner: None,
            scope: scope.clone(),
            subst: subst.clone(),
            raw_defaults: im.params.iter().map(|p| p.default.clone()).collect(),
        });
    }
    env.interfaces[iid.0].properties = properties;
    env.interfaces[iid.0].methods = methods;
    env.interfaces[iid.0].method_map = method_map;
    Ok(())
}

pub(super) fn resolve_type_bases(
    env: &mut TypeEnv,
    cid: ClassId,
    name: &str,
    kind: ClassKind,
    bases: &[(TypeExpr, Span)],
    scope: &NameScope,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
) -> Result<(), Diagnostic> {
    let mut base_class = None;
    let mut ifaces = Vec::new();
    let mut seen_ifaces = HashSet::new();

    for (bty_expr, bspan) in bases {
        let resolved =
            resolve_type_expr_with(env, bty_expr, scope, subst, worklist, mono_stack, *bspan)?;
        match resolved {
            Type::Class(bcid) => {
                if kind != ClassKind::Class {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "struct/record '{}' cannot inherit from '{}'; only interfaces are allowed",
                            name, env.classes[bcid.0].name
                        ),
                        *bspan,
                    ));
                }
                if env.classes[bcid.0].kind != ClassKind::Class {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "class '{}' cannot inherit from struct/record '{}'",
                            name, env.classes[bcid.0].name
                        ),
                        *bspan,
                    ));
                }
                if base_class.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("class '{}' cannot inherit from multiple base classes", name),
                        *bspan,
                    ));
                }
                base_class = Some(bcid);
            }
            Type::Interface(iid) => {
                if !seen_ifaces.insert(iid) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "duplicate interface '{}' in '{}'",
                            env.interfaces[iid.0].name, name
                        ),
                        *bspan,
                    ));
                }
                ifaces.push(iid);
            }
            other => {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "invalid base type '{}'",
                        other.format(&env.classes, &env.enums, &env.interfaces)
                    ),
                    *bspan,
                ));
            }
        }
    }

    env.classes[cid.0].base_class = base_class;
    env.classes[cid.0].interfaces = ifaces;
    Ok(())
}

pub(super) fn resolve_enum_interfaces(
    env: &mut TypeEnv,
    eid: EnumId,
    name: &str,
    interfaces: &[(TypeExpr, Span)],
    scope: &NameScope,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
) -> Result<(), Diagnostic> {
    let mut ifaces = Vec::new();
    let mut seen = HashSet::new();
    for (iexpr, ispan) in interfaces {
        let resolved =
            resolve_type_expr_with(env, iexpr, scope, subst, worklist, mono_stack, *ispan)?;
        let Type::Interface(iid) = resolved else {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "enum '{}' can only implement interfaces, found '{}'",
                    name,
                    resolved.format(&env.classes, &env.enums, &env.interfaces)
                ),
                *ispan,
            ));
        };
        if !seen.insert(iid) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "duplicate interface '{}' on enum '{}'",
                    env.interfaces[iid.0].name, name
                ),
                *ispan,
            ));
        }
        ifaces.push(iid);
    }
    env.enums[eid.0].interfaces = ifaces;
    Ok(())
}

pub(super) fn vis_rank(v: Visibility) -> u8 {
    match v {
        Visibility::Public => 2,
        Visibility::Protected => 1,
        Visibility::Private => 0,
    }
}

pub(super) fn populate_class_members(
    env: &mut TypeEnv,
    decl: &TypeDeclView,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
) -> Result<(), Diagnostic> {
    let cid = decl.cid;
    let kind = decl.kind;
    let base_cid = env.classes[cid.0].base_class;

    if let Some(bcid) = base_cid {
        let base = env.classes[bcid.0].clone();
        let cls = &mut env.classes[cid.0];
        cls.fields = base.fields;
        cls.field_map = base.field_map;
        cls.static_fields = base.static_fields;
        cls.static_field_map = base.static_field_map;
        cls.properties = base.properties;
        cls.methods = base.methods;
        cls.static_methods = base.static_methods;
        cls.method_by_sig = base.method_by_sig;
        cls.generic_methods = base.generic_methods;
        cls.generic_static_methods = base.generic_static_methods;
        cls.indexer = base.indexer;
        cls.method_modifiers = base.method_modifiers;
        cls.method_owners = base.method_owners;
        cls.vtable = base.vtable;
        cls.vtable_slots = base.vtable_slots;
        for bi in base.interfaces {
            if !cls.interfaces.contains(&bi) {
                cls.interfaces.push(bi);
            }
        }
    }

    let mut own_non_method_names = HashSet::new();
    let mut own_method_names = HashSet::new();
    let mut own_method_sigs: HashSet<MethodSigKey> = HashSet::new();
    let mut own_instance_inits: Vec<(usize, Option<Expr>, Span)> = Vec::new();

    for f in &decl.fields {
        if kind != ClassKind::Class && f.visibility == Visibility::Protected {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "{} '{}' members cannot be 'protected'",
                    match kind {
                        ClassKind::Struct => "struct",
                        _ => "record",
                    },
                    decl.name
                ),
                f.span,
            ));
        }
        if !own_non_method_names.insert(f.name.clone()) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate member '{}' in '{}'", f.name, decl.name),
                f.span,
            ));
        }
        let ty = resolve_value_type_with(
            env,
            &f.ty,
            &decl.scope,
            subst,
            worklist,
            mono_stack,
            f.span,
        )?;
        if f.is_weak {
            validate_weak_storage_type(&ty, &env.classes, &env.enums, &env.interfaces, f.span)?;
        }
        if f.is_static {
            if env.classes[cid.0].field_map.contains_key(&f.name)
                || env.classes[cid.0].static_field_map.contains_key(&f.name)
                || env.classes[cid.0].properties.contains_key(&f.name)
            {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "static field '{}.{}' hides an inherited member from base class",
                        decl.name, f.name
                    ),
                    f.span,
                ));
            }
            let gid = GlobalId(env.globals.len());
            env.globals.push(GlobalInfo {
                id: gid,
                name: format!("{}::{}", decl.name, f.name),
                ty: ty.clone(),
                is_const: f.is_const,
                is_weak: f.is_weak,
                mutated: false,
            });
            let sidx = env.classes[cid.0].static_fields.len();
            env.classes[cid.0].static_field_map.insert(f.name.clone(), sidx);
            env.classes[cid.0].static_fields.push(StaticFieldInfo {
                name: f.name.clone(),
                ty: ty.clone(),
                visibility: f.visibility,
                is_const: f.is_const,
                is_weak: f.is_weak,
                owner_class: cid,
                global_id: gid,
            });
            worklist.pending_static_inits.push_back(PendingStaticInit {
                global_id: gid,
                ty,
                is_const: f.is_const,
                is_weak: f.is_weak,
                owner_cid: cid,
                scope: decl.scope.clone(),
                subst: subst.clone(),
                init: f.init.clone(),
                span: f.span,
            });
        } else {
            if env.classes[cid.0].field_map.contains_key(&f.name)
                || env.classes[cid.0].static_field_map.contains_key(&f.name)
                || env.classes[cid.0].properties.contains_key(&f.name)
            {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "field '{}.{}' hides an inherited member from base class",
                        decl.name, f.name
                    ),
                    f.span,
                ));
            }
            let idx = env.classes[cid.0].fields.len();
            if f.init.is_some() {
                own_instance_inits.push((idx, f.init.clone(), f.span));
            }
            env.classes[cid.0].field_map.insert(f.name.clone(), idx);
            env.classes[cid.0].fields.push(FieldInfo {
                name: f.name.clone(),
                ty,
                visibility: f.visibility,
                is_const: f.is_const,
                is_weak: f.is_weak,
                owner_class: cid,
                index: idx,
            });
        }
    }

    for prop in &decl.properties {
        if kind != ClassKind::Class && prop.visibility == Visibility::Protected {
            return Err(Diagnostic::new(
                "type",
                "struct/record properties cannot be 'protected'",
                prop.span,
            ));
        }
        if kind == ClassKind::Record && prop.setter.is_some() && !prop.setter_is_init {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "immutable record '{}' cannot define a property 'set' accessor (use 'init' or '=>')",
                    decl.name
                ),
                prop.span,
            ));
        }
        if !own_non_method_names.insert(prop.name.clone()) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate member '{}' in '{}'", prop.name, decl.name),
                prop.span,
            ));
        }
        if env.classes[cid.0].field_map.contains_key(&prop.name)
            || env.classes[cid.0].static_field_map.contains_key(&prop.name)
        {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "property '{}.{}' hides an inherited field from base class",
                    decl.name, prop.name
                ),
                prop.span,
            ));
        }

        let explicit_vis_count = prop.getter.as_ref().and_then(|a| a.visibility).is_some() as u8
            + prop.setter.as_ref().and_then(|a| a.visibility).is_some() as u8;
        if explicit_vis_count > 1 {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "cannot specify accessibility modifiers for both accessors of property '{}.{}'",
                    decl.name, prop.name
                ),
                prop.span,
            ));
        }
        if explicit_vis_count == 1 && (prop.getter.is_none() || prop.setter.is_none()) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "accessibility modifiers on property accessors are only allowed when property '{}.{}' has both 'get' and 'set'/'init'",
                    decl.name, prop.name
                ),
                prop.span,
            ));
        }
        for acc in prop.getter.iter().chain(prop.setter.iter()) {
            if let Some(av) = acc.visibility {
                if kind != ClassKind::Class && av == Visibility::Protected {
                    return Err(Diagnostic::new(
                        "type",
                        "struct/record property accessor cannot be 'protected'",
                        acc.span,
                    ));
                }
                if vis_rank(av) >= vis_rank(prop.visibility) {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "accessibility modifier of '{}.{}' accessor must be more restrictive than the property",
                            decl.name, prop.name
                        ),
                        acc.span,
                    ));
                }
                if prop.modifier == MethodModifier::Abstract && av == Visibility::Private {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "abstract property '{}.{}' accessor cannot be 'private'",
                            decl.name, prop.name
                        ),
                        acc.span,
                    ));
                }
            }
        }

        let prop_ty = resolve_value_type_with(
            env,
            &prop.ty,
            &decl.scope,
            subst,
            worklist,
            mono_stack,
            prop.span,
        )?;

        let inherited_prop = env.classes[cid.0].properties.get(&prop.name).cloned();
        match prop.modifier {
            MethodModifier::Abstract => {
                if !decl.is_abstract {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "abstract property '{}.{}' cannot be declared in non-abstract class",
                            decl.name, prop.name
                        ),
                        prop.span,
                    ));
                }
                if inherited_prop.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "property '{}.{}' conflicts with inherited property",
                            decl.name, prop.name
                        ),
                        prop.span,
                    ));
                }
            }
            MethodModifier::Virtual => {
                if inherited_prop.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "property '{}.{}' hides an inherited property; use 'override'",
                            decl.name, prop.name
                        ),
                        prop.span,
                    ));
                }
            }
            MethodModifier::Override => {
                let Some(bp) = &inherited_prop else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "property '{}.{}' is marked 'override' but no inherited property was found",
                            decl.name, prop.name
                        ),
                        prop.span,
                    ));
                };
                if bp.is_static
                    || !matches!(
                        bp.modifier,
                        MethodModifier::Virtual | MethodModifier::Override | MethodModifier::Abstract
                    )
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!("cannot override non-virtual property '{}'", prop.name),
                        prop.span,
                    ));
                }
                if bp.visibility != prop.visibility || bp.ty != prop_ty {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "override property '{}.{}' type or visibility does not match base property",
                            decl.name, prop.name
                        ),
                        prop.span,
                    ));
                }
                if prop.getter.is_some() && bp.getter.is_none() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "override property '{}.{}' cannot add a 'get' accessor not present on base property",
                            decl.name, prop.name
                        ),
                        prop.span,
                    ));
                }
                if let Some(setter_decl) = &prop.setter {
                    let Some((_, _)) = bp.setter else {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "override property '{}.{}' cannot add a 'set'/'init' accessor not present on base property",
                                decl.name, prop.name
                            ),
                            setter_decl.span,
                        ));
                    };
                    if bp.setter_is_init != prop.setter_is_init {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "override property '{}.{}' must preserve 'set' vs 'init' accessor kind",
                                decl.name, prop.name
                            ),
                            setter_decl.span,
                        ));
                    }
                }
            }
            MethodModifier::Normal => {
                if inherited_prop.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "property '{}.{}' hides an inherited property; use 'override'",
                            decl.name, prop.name
                        ),
                        prop.span,
                    ));
                }
            }
        }

        let needs_backing = prop.modifier != MethodModifier::Abstract
            && (prop
                .getter
                .as_ref()
                .is_some_and(|g| matches!(g.body, PropertyAccessorBody::Auto))
                || prop
                    .setter
                    .as_ref()
                    .is_some_and(|s| matches!(s.body, PropertyAccessorBody::Auto)));
        let backing_field_name = if needs_backing {
            let bf_name = format!("<{}>k__BackingField", prop.name);
            if prop.is_static {
                let gid = GlobalId(env.globals.len());
                env.globals.push(GlobalInfo {
                    id: gid,
                    name: format!("{}::{}", decl.name, bf_name),
                    ty: prop_ty.clone(),
                    is_const: false,
                    is_weak: false,
                    mutated: false,
                });
                let sidx = env.classes[cid.0].static_fields.len();
                env.classes[cid.0]
                    .static_field_map
                    .insert(bf_name.clone(), sidx);
                env.classes[cid.0].static_fields.push(StaticFieldInfo {
                    name: bf_name.clone(),
                    ty: prop_ty.clone(),
                    visibility: Visibility::Private,
                    is_const: false,
                    is_weak: false,
                    owner_class: cid,
                    global_id: gid,
                });
                worklist.pending_static_inits.push_back(PendingStaticInit {
                    global_id: gid,
                    ty: prop_ty.clone(),
                    is_const: false,
                    is_weak: false,
                    owner_cid: cid,
                    scope: decl.scope.clone(),
                    subst: subst.clone(),
                    init: prop.init.clone(),
                    span: prop.span,
                });
            } else {
                let bf_idx = env.classes[cid.0].fields.len();
                if prop.init.is_some() {
                    own_instance_inits.push((bf_idx, prop.init.clone(), prop.span));
                }
                env.classes[cid.0].field_map.insert(bf_name.clone(), bf_idx);
                env.classes[cid.0].fields.push(FieldInfo {
                    name: bf_name.clone(),
                    ty: prop_ty.clone(),
                    visibility: Visibility::Private,
                    is_const: false,
                    is_weak: false,
                    owner_class: cid,
                    index: bf_idx,
                });
            }
            Some(bf_name)
        } else {
            None
        };

        let make_backing_expr = |bf_name: &str, sp: Span| -> Expr {
            if prop.is_static {
                Expr::new(ExprKind::Ident(bf_name.to_string()), sp)
            } else {
                Expr::new(
                    ExprKind::Member {
                        object: Box::new(Expr::new(ExprKind::This, sp)),
                        name: bf_name.to_string(),
                    },
                    sp,
                )
            }
        };

        let mut register_accessor = |acc_name: String,
                                     acc_vis: Visibility,
                                     params: Vec<ParamInfo>,
                                     ret_ty: Type,
                                     stmts_opt: Option<Vec<Stmt>>,
                                     is_struct_setter: bool,
                                     acc_span: Span|
         -> Result<FuncId, Diagnostic> {
            let sig_key = MethodSigKey::from_params(acc_name.clone(), &params);
            if !own_method_sigs.insert(sig_key.clone()) {
                return Err(Diagnostic::new(
                    "type",
                    format!("duplicate accessor or method '{}.{}'", decl.name, acc_name),
                    acc_span,
                ));
            }
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}.{}", decl.name, acc_name),
                visibility: acc_vis,
                is_static: prop.is_static,
                owner: Some(MethodOwner::Class(cid)),
                params,
                return_ty: ret_ty.clone(),
                extern_id: None,
                is_variadic: false,
            });
            if prop.is_static {
                env.classes[cid.0]
                    .static_methods
                    .entry(acc_name.clone())
                    .or_default()
                    .push(fid);
            } else {
                match prop.modifier {
                    MethodModifier::Abstract => {
                        let slot = env.classes[cid.0].vtable.len();
                        let cls = &mut env.classes[cid.0];
                        cls.vtable.push(None);
                        cls.vtable_slots.insert(sig_key.clone(), slot);
                        cls.methods.entry(acc_name.clone()).or_default().push(fid);
                        cls.method_by_sig.insert(sig_key.clone(), fid);
                        cls.method_modifiers
                            .insert(sig_key.clone(), MethodModifier::Abstract);
                        cls.method_owners.insert(sig_key, cid);
                        worklist.pending_abstract_stubs.push(fid);
                        return Ok(fid);
                    }
                    MethodModifier::Virtual => {
                        let slot = env.classes[cid.0].vtable.len();
                        let cls = &mut env.classes[cid.0];
                        cls.vtable.push(Some(fid));
                        cls.vtable_slots.insert(sig_key.clone(), slot);
                        cls.methods.entry(acc_name.clone()).or_default().push(fid);
                        cls.method_by_sig.insert(sig_key.clone(), fid);
                        cls.method_modifiers
                            .insert(sig_key.clone(), MethodModifier::Virtual);
                        cls.method_owners.insert(sig_key, cid);
                    }
                    MethodModifier::Override => {
                        let old_fid = env.classes[cid.0].method_by_sig.get(&sig_key).copied();
                        let slot = env.classes[cid.0].vtable_slots[&sig_key];
                        let cls = &mut env.classes[cid.0];
                        cls.vtable[slot] = Some(fid);
                        let list = cls.methods.entry(acc_name.clone()).or_default();
                        if let Some(old) = old_fid {
                            if let Some(pos) = list.iter().position(|&x| x == old) {
                                list[pos] = fid;
                            } else {
                                list.push(fid);
                            }
                        } else {
                            list.push(fid);
                        }
                        cls.method_by_sig.insert(sig_key.clone(), fid);
                        cls.method_modifiers
                            .insert(sig_key.clone(), MethodModifier::Override);
                        cls.method_owners.insert(sig_key, cid);
                    }
                    MethodModifier::Normal => {
                        let cls = &mut env.classes[cid.0];
                        cls.methods.entry(acc_name.clone()).or_default().push(fid);
                        cls.method_by_sig.insert(sig_key.clone(), fid);
                        cls.method_modifiers
                            .insert(sig_key.clone(), MethodModifier::Normal);
                        cls.method_owners.insert(sig_key, cid);
                    }
                }
            }
            if let Some(stmts) = stmts_opt {
                worklist.pending_prop_accessors.push(PendingPropAccessor {
                    cid,
                    fid,
                    scope: decl.scope.clone(),
                    subst: subst.clone(),
                    ret_opt: if ret_ty == Type::Void {
                        None
                    } else {
                        Some(ret_ty)
                    },
                    stmts,
                    is_static: prop.is_static,
                    is_struct_setter,
                    prop_span: acc_span,
                });
            }
            Ok(fid)
        };

        let getter_pair = if let Some(g) = &prop.getter {
            let gvis = g.visibility.unwrap_or(prop.visibility);
            let stmts_opt = match &g.body {
                PropertyAccessorBody::Auto => backing_field_name
                    .as_ref()
                    .map(|bf| vec![Stmt::Return(Some(make_backing_expr(bf, g.span)), g.span)]),
                PropertyAccessorBody::Block(stmts) => Some(stmts.clone()),
                PropertyAccessorBody::Expr(e) => Some(vec![Stmt::Return(Some(e.clone()), e.span)]),
            };
            let gfid = register_accessor(
                format!("get_{}", prop.name),
                gvis,
                Vec::new(),
                prop_ty.clone(),
                stmts_opt,
                false,
                g.span,
            )?;
            Some((gfid, gvis))
        } else {
            inherited_prop.as_ref().and_then(|bp| bp.getter)
        };

        let setter_pair = if let Some(s) = &prop.setter {
            let svis = s.visibility.unwrap_or(prop.visibility);
            let stmts_opt = match &s.body {
                PropertyAccessorBody::Auto => backing_field_name.as_ref().map(|bf| {
                    let assign = Expr::new(
                        ExprKind::Assign {
                            target: Box::new(make_backing_expr(bf, s.span)),
                            op: AssignOp::Assign,
                            value: Box::new(Expr::new(ExprKind::Ident("value".to_string()), s.span)),
                        },
                        s.span,
                    );
                    vec![Stmt::ExprStmt(assign, s.span)]
                }),
                PropertyAccessorBody::Block(stmts) => Some(stmts.clone()),
                PropertyAccessorBody::Expr(e) => Some(vec![Stmt::ExprStmt(e.clone(), e.span)]),
            };
            let is_struct_setter = !prop.is_static && kind_is_struct_or_record(kind);
            let sfid = register_accessor(
                format!("set_{}", prop.name),
                svis,
                vec![ParamInfo {
                    name: "value".to_string(),
                    ty: prop_ty.clone(),
                    pass_mode: ParamPassMode::Value,
                    has_default: false,
                    is_params: false,
                }],
                Type::Void,
                stmts_opt,
                is_struct_setter,
                s.span,
            )?;
            Some((sfid, svis))
        } else {
            inherited_prop.as_ref().and_then(|bp| bp.setter)
        };

        let setter_is_init = if prop.setter.is_some() {
            prop.setter_is_init
        } else {
            inherited_prop.as_ref().is_some_and(|bp| bp.setter_is_init)
        };

        env.classes[cid.0].properties.insert(
            prop.name.clone(),
            PropertyInfo {
                name: prop.name.clone(),
                ty: prop_ty,
                visibility: prop.visibility,
                is_static: prop.is_static,
                modifier: prop.modifier,
                owner_class: cid,
                getter: getter_pair,
                setter: setter_pair,
                setter_is_init,
                backing_field_name,
            },
        );
    }

    let base_ctors = base_cid
        .map(|b| env.classes[b.0].ctors.clone())
        .unwrap_or_default();

    if decl.constructors.is_empty() {
        if !base_ctors.is_empty() {
            let has_zero_arg = base_ctors.iter().any(|&bfid| {
                env.functions[bfid.0]
                    .params
                    .iter()
                    .all(|p| p.has_default || p.is_params)
            });
            if !has_zero_arg {
                let bname = &env.classes[base_cid.unwrap().0].name;
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "class '{}' must define a constructor calling ': base(...)' for '{}'",
                        decl.name, bname
                    ),
                    decl.span,
                ));
            }
        }
        if !own_instance_inits.is_empty() || !base_ctors.is_empty() {
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}::.ctor", decl.name),
                visibility: Visibility::Public,
                is_static: false,
                owner: Some(MethodOwner::Class(cid)),
                params: Vec::new(),
                return_ty: Type::Void,
                extern_id: None,
                is_variadic: false,
            });
            env.classes[cid.0].ctors.push(fid);
            worklist.pending_defaults.push(PendingParamDefault {
                target: PendingDefaultTarget::Func(fid),
                owner: Some(MethodOwner::Class(cid)),
                scope: decl.scope.clone(),
                subst: subst.clone(),
                raw_defaults: Vec::new(),
            });
            worklist.pending_ctors.push((
                cid,
                fid,
                decl.scope.clone(),
                subst.clone(),
                own_instance_inits,
                None,
                decl.name.clone(),
                decl.span,
            ));
        }
    } else {
        for ctor in &decl.constructors {
            if kind != ClassKind::Class && ctor.visibility == Visibility::Protected {
                return Err(Diagnostic::new(
                    "type",
                    "struct/record constructors cannot be 'protected'",
                    ctor.span,
                ));
            }
            if matches!(ctor.init, Some(CtorInit::Base(_, _))) && base_cid.is_none() {
                return Err(Diagnostic::new(
                    "type",
                    format!("'{}' has no base class for ': base(...)'", decl.name),
                    ctor.span,
                ));
            }
            let params =
                resolve_params_with(env, &ctor.params, &decl.scope, subst, worklist, mono_stack)?;
            for &existing_cfid in &env.classes[cid.0].ctors {
                let eparams = &env.functions[existing_cfid.0].params;
                if eparams.len() == params.len()
                    && eparams.iter().zip(params.iter()).all(|(a, b)| {
                        a.ty == b.ty && a.pass_mode.is_by_ref() == b.pass_mode.is_by_ref()
                    })
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "constructor of '{}' already defines an overload with the same parameter types",
                            decl.name
                        ),
                        ctor.span,
                    ));
                }
            }
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}::.ctor", decl.name),
                visibility: ctor.visibility,
                is_static: false,
                owner: Some(MethodOwner::Class(cid)),
                params,
                return_ty: Type::Void,
                extern_id: None,
                is_variadic: false,
            });
            env.classes[cid.0].ctors.push(fid);
            worklist.pending_defaults.push(PendingParamDefault {
                target: PendingDefaultTarget::Func(fid),
                owner: Some(MethodOwner::Class(cid)),
                scope: decl.scope.clone(),
                subst: subst.clone(),
                raw_defaults: ctor.params.iter().map(|p| p.default.clone()).collect(),
            });
            worklist.pending_ctors.push((
                cid,
                fid,
                decl.scope.clone(),
                subst.clone(),
                own_instance_inits.clone(),
                Some(ctor.clone()),
                decl.name.clone(),
                decl.span,
            ));
        }
    }

    if let Some(dtor) = &decl.destructor {
        let fid = FuncId(env.functions.len());
        env.functions.push(FuncSig {
            id: fid,
            name: format!("{}::.dtor", decl.name),
            visibility: Visibility::Private,
            is_static: false,
            owner: Some(MethodOwner::Class(cid)),
            params: Vec::new(),
            return_ty: Type::Void,
            extern_id: None,
            is_variadic: false,
        });
        env.classes[cid.0].dtor = Some(fid);
        worklist.pending_dtors.push((
            cid,
            fid,
            decl.scope.clone(),
            subst.clone(),
            dtor.clone(),
        ));
    }

    for m in &decl.methods {
        if kind != ClassKind::Class && m.visibility == Visibility::Protected {
            return Err(Diagnostic::new(
                "type",
                "struct/record methods cannot be 'protected'",
                m.span,
            ));
        }
        if own_non_method_names.contains(&m.name) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate member '{}' in '{}'", m.name, decl.name),
                m.span,
            ));
        }

        if !m.type_params.is_empty() {
            if !own_method_names.insert(m.name.clone()) {
                return Err(Diagnostic::new(
                    "type",
                    format!("duplicate generic member '{}' in '{}'", m.name, decl.name),
                    m.span,
                ));
            }
            if m.is_static {
                validate_type_params_unique(&m.type_params)?;
                env.classes[cid.0].generic_static_methods.insert(
                    m.name.clone(),
                    GenericMethodTemplate {
                        owner_scope: decl.scope.clone(),
                        owner_subst: subst.clone(),
                        decl: m.clone(),
                    },
                );
                continue;
            }
            if m.modifier != MethodModifier::Normal {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "generic method '{}.{}' cannot be 'virtual', 'override', or 'abstract'",
                        decl.name, m.name
                    ),
                    m.span,
                ));
            }
            validate_type_params_unique(&m.type_params)?;
            if env.classes[cid.0].methods.contains_key(&m.name)
                || env.classes[cid.0].generic_methods.contains_key(&m.name)
            {
                return Err(Diagnostic::new(
                    "type",
                    format!("method '{}.{}' conflicts with inherited method", decl.name, m.name),
                    m.span,
                ));
            }
            env.classes[cid.0].generic_methods.insert(
                m.name.clone(),
                GenericMethodTemplate {
                    owner_scope: decl.scope.clone(),
                    owner_subst: subst.clone(),
                    decl: m.clone(),
                },
            );
            continue;
        }
        own_method_names.insert(m.name.clone());

        let return_ty = resolve_type_expr_with(
            env,
            &m.return_ty,
            &decl.scope,
            subst,
            worklist,
            mono_stack,
            m.span,
        )?;
        let params =
            resolve_params_with(env, &m.params, &decl.scope, subst, worklist, mono_stack)?;
        let sig_key = MethodSigKey::from_params(m.name.clone(), &params);
        if !own_method_sigs.insert(sig_key.clone()) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "type '{}' already defines member '{}' with the same parameter types",
                    decl.name, m.name
                ),
                m.span,
            ));
        }

        if m.is_extern {
            if !m.is_static {
                return Err(Diagnostic::new(
                    "type",
                    format!("extern method '{}.{}' must be 'static'", decl.name, m.name),
                    m.span,
                ));
            }
            if !subst.is_empty() {
                return Err(Diagnostic::new(
                    "type",
                    format!("extern method '{}.{}' cannot be declared inside a generic type", decl.name, m.name),
                    m.span,
                ));
            }
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}.{}", decl.name, m.name),
                visibility: m.visibility,
                is_static: true,
                owner: Some(MethodOwner::Class(cid)),
                params,
                return_ty,
                extern_id: None,
                is_variadic: m.is_variadic,
            });
            env.classes[cid.0]
                .static_methods
                .entry(m.name.clone())
                .or_default()
                .push(fid);
            worklist.pending_externs.push(PendingExternDecl {
                fid,
                canonical_name: format!("{}.{}", decl.name, m.name),
                bare_name: m.name.clone(),
                attrs: m.attrs.clone(),
                params: m.params.clone(),
                is_variadic: m.is_variadic,
                span: m.span,
            });
            continue;
        }

        if m.is_static {
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}.{}", decl.name, m.name),
                visibility: m.visibility,
                is_static: true,
                owner: Some(MethodOwner::Class(cid)),
                params,
                return_ty,
                extern_id: None,
                is_variadic: false,
            });
            env.classes[cid.0]
                .static_methods
                .entry(m.name.clone())
                .or_default()
                .push(fid);
            worklist.pending_defaults.push(PendingParamDefault {
                target: PendingDefaultTarget::Func(fid),
                owner: Some(MethodOwner::Class(cid)),
                scope: decl.scope.clone(),
                subst: subst.clone(),
                raw_defaults: m.params.iter().map(|p| p.default.clone()).collect(),
            });
            worklist.pending_methods.push((
                fid,
                Some(MethodOwner::Class(cid)),
                decl.scope.clone(),
                subst.clone(),
                m.clone(),
            ));
            continue;
        }

        let inherited_fid = env.classes[cid.0].method_by_sig.get(&sig_key).copied();
        let inherited_mod = env.classes[cid.0].method_modifiers.get(&sig_key).copied();

        match m.modifier {
            MethodModifier::Abstract => {
                if !decl.is_abstract {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "abstract method '{}.{}' cannot be declared in non-abstract class",
                            decl.name, m.name
                        ),
                        m.span,
                    ));
                }
                if inherited_fid.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "method '{}.{}' conflicts with inherited method",
                            decl.name, m.name
                        ),
                        m.span,
                    ));
                }
                let fid = FuncId(env.functions.len());
                env.functions.push(FuncSig {
                    id: fid,
                    name: format!("{}.{}", decl.name, m.name),
                    visibility: m.visibility,
                    is_static: false,
                    owner: Some(MethodOwner::Class(cid)),
                    params,
                    return_ty,
                    extern_id: None,
                    is_variadic: false,
                });
                worklist.pending_abstract_stubs.push(fid);
                worklist.pending_defaults.push(PendingParamDefault {
                    target: PendingDefaultTarget::Func(fid),
                    owner: Some(MethodOwner::Class(cid)),
                    scope: decl.scope.clone(),
                    subst: subst.clone(),
                    raw_defaults: m.params.iter().map(|p| p.default.clone()).collect(),
                });
                let slot = env.classes[cid.0].vtable.len();
                let cls = &mut env.classes[cid.0];
                cls.vtable.push(None);
                cls.vtable_slots.insert(sig_key.clone(), slot);
                cls.methods.entry(m.name.clone()).or_default().push(fid);
                cls.method_by_sig.insert(sig_key.clone(), fid);
                cls.method_modifiers
                    .insert(sig_key.clone(), MethodModifier::Abstract);
                cls.method_owners.insert(sig_key, cid);
            }
            MethodModifier::Virtual => {
                if inherited_fid.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "method '{}.{}' hides an inherited method; use 'override' instead of 'virtual'",
                            decl.name, m.name
                        ),
                        m.span,
                    ));
                }
                let fid = FuncId(env.functions.len());
                env.functions.push(FuncSig {
                    id: fid,
                    name: format!("{}.{}", decl.name, m.name),
                    visibility: m.visibility,
                    is_static: false,
                    owner: Some(MethodOwner::Class(cid)),
                    params,
                    return_ty,
                    extern_id: None,
                    is_variadic: false,
                });
                let slot = env.classes[cid.0].vtable.len();
                let cls = &mut env.classes[cid.0];
                cls.vtable.push(Some(fid));
                cls.vtable_slots.insert(sig_key.clone(), slot);
                cls.methods.entry(m.name.clone()).or_default().push(fid);
                cls.method_by_sig.insert(sig_key.clone(), fid);
                cls.method_modifiers
                    .insert(sig_key.clone(), MethodModifier::Virtual);
                cls.method_owners.insert(sig_key, cid);
                worklist.pending_defaults.push(PendingParamDefault {
                    target: PendingDefaultTarget::Func(fid),
                    owner: Some(MethodOwner::Class(cid)),
                    scope: decl.scope.clone(),
                    subst: subst.clone(),
                    raw_defaults: m.params.iter().map(|p| p.default.clone()).collect(),
                });
                worklist.pending_methods.push((
                    fid,
                    Some(MethodOwner::Class(cid)),
                    decl.scope.clone(),
                    subst.clone(),
                    m.clone(),
                ));
            }
            MethodModifier::Override => {
                let Some(base_fid) = inherited_fid else {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "method '{}.{}' is marked 'override' but no suitable inherited method was found",
                            decl.name, m.name
                        ),
                        m.span,
                    ));
                };
                let base_mod = inherited_mod.unwrap_or(MethodModifier::Normal);
                if !matches!(
                    base_mod,
                    MethodModifier::Virtual | MethodModifier::Override | MethodModifier::Abstract
                ) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("cannot override non-virtual method '{}'", m.name),
                        m.span,
                    ));
                }
                let base_sig = env.functions[base_fid.0].clone();
                if base_sig.visibility != m.visibility {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "override '{}.{}' must keep the same visibility as base method",
                            decl.name, m.name
                        ),
                        m.span,
                    ));
                }
                if base_sig.return_ty != return_ty
                    || base_sig.params.len() != params.len()
                    || base_sig
                        .params
                        .iter()
                        .zip(params.iter())
                        .any(|(a, b)| a.ty != b.ty || a.pass_mode != b.pass_mode)
                {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "override '{}.{}' signature does not match base method",
                            decl.name, m.name
                        ),
                        m.span,
                    ));
                }
                let fid = FuncId(env.functions.len());
                env.functions.push(FuncSig {
                    id: fid,
                    name: format!("{}.{}", decl.name, m.name),
                    visibility: m.visibility,
                    is_static: false,
                    owner: Some(MethodOwner::Class(cid)),
                    params,
                    return_ty,
                    extern_id: None,
                    is_variadic: false,
                });
                let slot = env.classes[cid.0].vtable_slots[&sig_key];
                let cls = &mut env.classes[cid.0];
                cls.vtable[slot] = Some(fid);
                let list = cls.methods.entry(m.name.clone()).or_default();
                if let Some(pos) = list.iter().position(|&x| x == base_fid) {
                    list[pos] = fid;
                } else {
                    list.push(fid);
                }
                cls.method_by_sig.insert(sig_key.clone(), fid);
                cls.method_modifiers
                    .insert(sig_key.clone(), MethodModifier::Override);
                cls.method_owners.insert(sig_key, cid);
                worklist.pending_defaults.push(PendingParamDefault {
                    target: PendingDefaultTarget::Func(fid),
                    owner: Some(MethodOwner::Class(cid)),
                    scope: decl.scope.clone(),
                    subst: subst.clone(),
                    raw_defaults: m.params.iter().map(|p| p.default.clone()).collect(),
                });
                worklist.pending_methods.push((
                    fid,
                    Some(MethodOwner::Class(cid)),
                    decl.scope.clone(),
                    subst.clone(),
                    m.clone(),
                ));
            }
            MethodModifier::Normal => {
                if inherited_fid.is_some() {
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "method '{}.{}' hides inherited method; use 'override'",
                            decl.name, m.name
                        ),
                        m.span,
                    ));
                }
                let fid = FuncId(env.functions.len());
                env.functions.push(FuncSig {
                    id: fid,
                    name: format!("{}.{}", decl.name, m.name),
                    visibility: m.visibility,
                    is_static: false,
                    owner: Some(MethodOwner::Class(cid)),
                    params,
                    return_ty,
                    extern_id: None,
                    is_variadic: false,
                });
                let cls = &mut env.classes[cid.0];
                cls.methods.entry(m.name.clone()).or_default().push(fid);
                cls.method_by_sig.insert(sig_key.clone(), fid);
                cls.method_modifiers
                    .insert(sig_key.clone(), MethodModifier::Normal);
                cls.method_owners.insert(sig_key, cid);
                worklist.pending_defaults.push(PendingParamDefault {
                    target: PendingDefaultTarget::Func(fid),
                    owner: Some(MethodOwner::Class(cid)),
                    scope: decl.scope.clone(),
                    subst: subst.clone(),
                    raw_defaults: m.params.iter().map(|p| p.default.clone()).collect(),
                });
                worklist.pending_methods.push((
                    fid,
                    Some(MethodOwner::Class(cid)),
                    decl.scope.clone(),
                    subst.clone(),
                    m.clone(),
                ));
            }
        }
    }

    if kind == ClassKind::Record
        && !decl.constructors.is_empty()
        && !decl.constructors[0].params.is_empty()
        && !own_non_method_names.contains("Deconstruct")
    {
        let pos_params = &decl.constructors[0].params;
        let out_ast_params: Vec<Param> = pos_params
            .iter()
            .map(|p| Param {
                pass_mode: ParamPassMode::Out,
                ty: p.ty.clone(),
                name: p.name.clone(),
                is_params: false,
                default: None,
                span: p.span,
            })
            .collect();
        let params = resolve_params_with(
            env,
            &out_ast_params,
            &decl.scope,
            subst,
            worklist,
            mono_stack,
        )?;
        let sig_key = MethodSigKey::from_params("Deconstruct", &params);
        if !own_method_sigs.contains(&sig_key)
            && !env.classes[cid.0].method_by_sig.contains_key(&sig_key)
        {
            own_method_sigs.insert(sig_key.clone());
            let body: Vec<Stmt> = pos_params
                .iter()
                .map(|p| {
                    let assign = Expr::new(
                        ExprKind::Assign {
                            target: Box::new(Expr::new(ExprKind::Ident(p.name.clone()), p.span)),
                            op: AssignOp::Assign,
                            value: Box::new(Expr::new(
                                ExprKind::Member {
                                    object: Box::new(Expr::new(ExprKind::This, p.span)),
                                    name: p.name.clone(),
                                },
                                p.span,
                            )),
                        },
                        p.span,
                    );
                    Stmt::ExprStmt(assign, p.span)
                })
                .collect();
            let synth_decl = MethodDecl {
                attrs: Vec::new(),
                visibility: Visibility::Public,
                is_static: false,
                is_extern: false,
                modifier: MethodModifier::Normal,
                return_ty: TypeExpr::Void,
                name: "Deconstruct".to_string(),
                type_params: Vec::new(),
                params: out_ast_params,
                is_variadic: false,
                body: Some(body),
                span: decl.span,
            };
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}.Deconstruct", decl.name),
                visibility: Visibility::Public,
                is_static: false,
                owner: Some(MethodOwner::Class(cid)),
                params,
                return_ty: Type::Void,
                extern_id: None,
                is_variadic: false,
            });
            let cls = &mut env.classes[cid.0];
            cls.methods
                .entry("Deconstruct".to_string())
                .or_default()
                .push(fid);
            cls.method_by_sig.insert(sig_key.clone(), fid);
            cls.method_modifiers
                .insert(sig_key.clone(), MethodModifier::Normal);
            cls.method_owners.insert(sig_key, cid);
            worklist.pending_defaults.push(PendingParamDefault {
                target: PendingDefaultTarget::Func(fid),
                owner: Some(MethodOwner::Class(cid)),
                scope: decl.scope.clone(),
                subst: subst.clone(),
                raw_defaults: vec![None; pos_params.len()],
            });
            worklist.pending_methods.push((
                fid,
                Some(MethodOwner::Class(cid)),
                decl.scope.clone(),
                subst.clone(),
                synth_decl,
            ));
        }
    }

    for op_decl in &decl.operators {
        let return_ty = resolve_value_type_with(
            env,
            &op_decl.return_ty,
            &decl.scope,
            subst,
            worklist,
            mono_stack,
            op_decl.span,
        )?;
        let params =
            resolve_params_with(env, &op_decl.params, &decl.scope, subst, worklist, mono_stack)?;
        let param_types: Vec<Type> = params.iter().map(|p| p.ty.clone()).collect();
        let owner_ty = Type::Class(cid);
        if !param_types.iter().any(|t| *t == owner_ty) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "at least one parameter of operator '{}' on '{}' must be of type '{}'",
                    op_decl.op.symbol(),
                    decl.name,
                    decl.name
                ),
                op_decl.span,
            ));
        }
        if env.classes[cid.0]
            .operators
            .iter()
            .any(|existing| existing.op == op_decl.op && existing.params == param_types)
        {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "duplicate operator '{}' with same parameter types on '{}'",
                    op_decl.op.symbol(),
                    decl.name
                ),
                op_decl.span,
            ));
        }
        let fid = FuncId(env.functions.len());
        env.functions.push(FuncSig {
            id: fid,
            name: format!("{}::operator{}", decl.name, op_decl.op.symbol()),
            visibility: op_decl.visibility,
            is_static: true,
            owner: Some(MethodOwner::Class(cid)),
            params,
            return_ty: return_ty.clone(),
            extern_id: None,
            is_variadic: false,
        });
        env.classes[cid.0].operators.push(OperatorSig {
            op: op_decl.op,
            func_id: fid,
            params: param_types,
            return_ty,
        });
        worklist.pending_operators.push((
            cid,
            fid,
            decl.scope.clone(),
            subst.clone(),
            op_decl.clone(),
        ));
    }

    if let Some(idx_decl) = &decl.indexer {
        if kind != ClassKind::Class && idx_decl.visibility == Visibility::Protected {
            return Err(Diagnostic::new(
                "type",
                "struct/record indexers cannot be 'protected'",
                idx_decl.span,
            ));
        }
        if kind == ClassKind::Record && idx_decl.setter.is_some() {
            return Err(Diagnostic::new(
                "type",
                format!("immutable record '{}' cannot define an indexer 'set' accessor", decl.name),
                idx_decl.span,
            ));
        }
        let value_ty = resolve_value_type_with(
            env,
            &idx_decl.value_ty,
            &decl.scope,
            subst,
            worklist,
            mono_stack,
            idx_decl.span,
        )?;
        let key_ty = resolve_value_type_with(
            env,
            &idx_decl.key_param.ty,
            &decl.scope,
            subst,
            worklist,
            mono_stack,
            idx_decl.key_param.span,
        )?;
        let getter = if let Some(get_stmts) = &idx_decl.getter {
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}::this[get]", decl.name),
                visibility: idx_decl.visibility,
                is_static: false,
                owner: Some(MethodOwner::Class(cid)),
                params: vec![ParamInfo {
                    name: idx_decl.key_param.name.clone(),
                    ty: key_ty.clone(),
                    pass_mode: ParamPassMode::Value,
                    has_default: false,
                    is_params: false,
                }],
                return_ty: value_ty.clone(),
                extern_id: None,
                is_variadic: false,
            });
            worklist.pending_indexer_accessors.push((
                cid,
                fid,
                decl.scope.clone(),
                subst.clone(),
                idx_decl.key_param.clone(),
                Some(value_ty.clone()),
                get_stmts.clone(),
                false,
                idx_decl.span,
            ));
            Some(fid)
        } else {
            None
        };
        let setter = if let Some(set_stmts) = &idx_decl.setter {
            let fid = FuncId(env.functions.len());
            env.functions.push(FuncSig {
                id: fid,
                name: format!("{}::this[set]", decl.name),
                visibility: idx_decl.visibility,
                is_static: false,
                owner: Some(MethodOwner::Class(cid)),
                params: vec![
                    ParamInfo {
                        name: idx_decl.key_param.name.clone(),
                        ty: key_ty.clone(),
                        pass_mode: ParamPassMode::Value,
                        has_default: false,
                        is_params: false,
                    },
                    ParamInfo {
                        name: "value".to_string(),
                        ty: value_ty.clone(),
                        pass_mode: ParamPassMode::Value,
                        has_default: false,
                        is_params: false,
                    },
                ],
                return_ty: Type::Void,
                extern_id: None,
                is_variadic: false,
            });
            worklist.pending_indexer_accessors.push((
                cid,
                fid,
                decl.scope.clone(),
                subst.clone(),
                idx_decl.key_param.clone(),
                None,
                set_stmts.clone(),
                kind == ClassKind::Struct,
                idx_decl.span,
            ));
            Some(fid)
        } else {
            None
        };
        env.classes[cid.0].indexer = Some(IndexerInfo {
            key_ty,
            value_ty,
            getter,
            setter,
        });
    }

    worklist
        .pending_layouts
        .insert(cid, (decl.attrs.clone(), decl.span));

    if !decl.is_abstract {
        let cls = &env.classes[cid.0];
        for (sig_key, &slot) in &cls.vtable_slots {
            if cls.vtable[slot].is_none() {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "concrete class '{}' does not implement abstract member '{}'",
                        decl.name, sig_key.name
                    ),
                    decl.span,
                ));
            }
        }
    }

    let ifaces = env.classes[cid.0].interfaces.clone();
    let mut iface_tables = HashMap::new();
    for iid in ifaces {
        let iface = &env.interfaces[iid.0];
        let mut slots = Vec::with_capacity(iface.methods.len());
        for im in &iface.methods {
            let key = MethodSigKey::from_params(im.name.clone(), &im.params);
            let Some(&fid) = env.classes[cid.0].method_by_sig.get(&key) else {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "'{}' does not implement interface member '{}.{}'",
                        decl.name, iface.name, im.name
                    ),
                    decl.span,
                ));
            };
            if let Some(prop_name) = im.name.strip_prefix("set_") {
                if let Some(pinfo) = env.classes[cid.0].properties.get(prop_name) {
                    if pinfo.setter_is_init {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "init-only property '{}.{}' cannot implement writable interface property '{}.{}'",
                                decl.name, prop_name, iface.name, prop_name
                            ),
                            decl.span,
                        ));
                    }
                }
            }
            let sig = &env.functions[fid.0];
            if sig.visibility != Visibility::Public {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "interface implementation '{}.{}' must be 'public'",
                        decl.name, im.name
                    ),
                    decl.span,
                ));
            }
            if sig.return_ty != im.return_ty
                || sig.params.len() != im.params.len()
                || sig
                    .params
                    .iter()
                    .zip(im.params.iter())
                    .any(|(a, b)| a.ty != b.ty || a.pass_mode != b.pass_mode)
            {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "method '{}.{}' signature does not match interface '{}.{}'",
                        decl.name, im.name, iface.name, im.name
                    ),
                    decl.span,
                ));
            }
            let is_abs_slot = env.classes[cid.0]
                .vtable_slots
                .get(&key)
                .is_some_and(|&s| env.classes[cid.0].vtable[s].is_none());
            slots.push(if is_abs_slot { None } else { Some(fid) });
        }
        iface_tables.insert(iid, slots);
    }
    env.classes[cid.0].iface_tables = iface_tables;

    worklist.pending_struct_checks.push((
        cid,
        decl.name.clone(),
        decl.fields.clone(),
        decl.properties.clone(),
        decl.constructors.is_empty(),
        decl.span,
    ));
    Ok(())
}

pub(super) fn eval_enum_const_expr(
    expr: &Expr,
    enum_name: &str,
    resolved: &HashMap<String, i128>,
) -> Result<i128, Diagnostic> {
    match &expr.kind {
        ExprKind::Int(v, _) => Ok(i128::from(*v)),
        ExprKind::Unary { op, expr: inner } => {
            let val = eval_enum_const_expr(inner, enum_name, resolved)?;
            match op {
                UnaryOp::Plus => Ok(val),
                UnaryOp::Neg => val.checked_neg().ok_or_else(|| {
                    Diagnostic::new("type", "constant overflow in enum value", expr.span)
                }),
                UnaryOp::BitNot => Ok(!val),
                UnaryOp::Not => Err(Diagnostic::new(
                    "type",
                    "enum variant value must be a constant integer expression",
                    expr.span,
                )),
            }
        }
        ExprKind::Binary { op, left, right } => {
            let l = eval_enum_const_expr(left, enum_name, resolved)?;
            let r = eval_enum_const_expr(right, enum_name, resolved)?;
            match op {
                BinOp::Add => l.checked_add(r).ok_or_else(|| {
                    Diagnostic::new("type", "constant overflow in enum value", expr.span)
                }),
                BinOp::Sub => l.checked_sub(r).ok_or_else(|| {
                    Diagnostic::new("type", "constant overflow in enum value", expr.span)
                }),
                BinOp::Mul => l.checked_mul(r).ok_or_else(|| {
                    Diagnostic::new("type", "constant overflow in enum value", expr.span)
                }),
                BinOp::Div => {
                    if r == 0 {
                        Err(Diagnostic::new(
                            "type",
                            "division by zero in enum constant expression",
                            expr.span,
                        ))
                    } else {
                        l.checked_div(r).ok_or_else(|| {
                            Diagnostic::new("type", "constant overflow in enum value", expr.span)
                        })
                    }
                }
                BinOp::Mod => {
                    if r == 0 {
                        Err(Diagnostic::new(
                            "type",
                            "modulo by zero in enum constant expression",
                            expr.span,
                        ))
                    } else {
                        l.checked_rem(r).ok_or_else(|| {
                            Diagnostic::new("type", "constant overflow in enum value", expr.span)
                        })
                    }
                }
                BinOp::BitAnd => Ok(l & r),
                BinOp::BitOr => Ok(l | r),
                BinOp::BitXor => Ok(l ^ r),
                BinOp::Shl => {
                    if !(0..128).contains(&r) {
                        Err(Diagnostic::new(
                            "type",
                            "invalid shift amount in enum constant expression",
                            expr.span,
                        ))
                    } else {
                        l.checked_shl(r as u32).ok_or_else(|| {
                            Diagnostic::new("type", "constant overflow in enum value", expr.span)
                        })
                    }
                }
                BinOp::Shr => {
                    if !(0..128).contains(&r) {
                        Err(Diagnostic::new(
                            "type",
                            "invalid shift amount in enum constant expression",
                            expr.span,
                        ))
                    } else {
                        l.checked_shr(r as u32).ok_or_else(|| {
                            Diagnostic::new("type", "constant overflow in enum value", expr.span)
                        })
                    }
                }
                _ => Err(Diagnostic::new(
                    "type",
                    "enum variant value must be a constant integer expression",
                    expr.span,
                )),
            }
        }
        ExprKind::Ident(name) => resolved.get(name).copied().ok_or_else(|| {
            Diagnostic::new(
                "type",
                format!(
                    "enum variant value references unknown or forward-declared identifier '{}'",
                    name
                ),
                expr.span,
            )
        }),
        ExprKind::Member { object, name } => {
            if let ExprKind::Ident(obj_name) = &object.kind {
                if obj_name == enum_name {
                    if let Some(&v) = resolved.get(name) {
                        return Ok(v);
                    }
                }
            }
            Err(Diagnostic::new(
                "type",
                "enum variant value must be a constant integer expression",
                expr.span,
            ))
        }
        _ => Err(Diagnostic::new(
            "type",
            "enum variant value must be a constant integer expression",
            expr.span,
        )),
    }
}

pub(super) fn populate_enum_members(
    env: &mut TypeEnv,
    eid: EnumId,
    en: &EnumDecl,
    scope: &NameScope,
    subst: &HashMap<String, Type>,
    worklist: &mut MonoWorklist,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
) -> Result<(), Diagnostic> {
    let ename = env.enums[eid.0].name.clone();
    if en.variants.is_empty() {
        return Err(Diagnostic::new(
            "type",
            format!("enum '{}' must define at least one variant", ename),
            en.span,
        ));
    }

    let mut is_flags = false;
    for attr in &en.attrs {
        if attr.name == "Flags" {
            if is_flags {
                return Err(Diagnostic::new(
                    "type",
                    format!("duplicate [Flags] attribute on enum '{}'", ename),
                    attr.span,
                ));
            }
            if !attr.args.is_empty() {
                return Err(Diagnostic::new(
                    "type",
                    "[Flags] attribute does not take arguments",
                    attr.span,
                ));
            }
            is_flags = true;
        } else {
            return Err(Diagnostic::new(
                "type",
                format!("unknown attribute '[{}]'", attr.name),
                attr.span,
            ));
        }
    }

    let has_any_payload = en.variants.iter().any(|v| !v.fields.is_empty());
    let has_any_explicit_val = en.variants.iter().any(|v| v.value.is_some());
    let explicit_int_enum = is_flags || en.underlying_type.is_some() || has_any_explicit_val;

    if explicit_int_enum {
        if !en.type_params.is_empty() {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "generic enum '{}' cannot use '[Flags]', an underlying integer type, or explicit variant values",
                    ename
                ),
                en.span,
            ));
        }
        if !en.interfaces.is_empty() {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "integer-backed or '[Flags]' enum '{}' cannot implement interfaces",
                    ename
                ),
                en.span,
            ));
        }
        if has_any_payload {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "integer-backed or '[Flags]' enum '{}' cannot have payload variants",
                    ename
                ),
                en.span,
            ));
        }
    }

    let is_int_backed = en.type_params.is_empty() && en.interfaces.is_empty() && !has_any_payload;
    let underlying = if is_int_backed {
        if let Some((ute, uspan)) = &en.underlying_type {
            let resolved_ut =
                resolve_type_expr_with(env, ute, scope, subst, worklist, mono_stack, *uspan)?;
            let nk = match resolved_ut {
                Type::SByte => NumKind::SByte,
                Type::Byte => NumKind::Byte,
                Type::Short => NumKind::Short,
                Type::UShort => NumKind::UShort,
                Type::Int => NumKind::Int,
                Type::UInt => NumKind::UInt,
                Type::Long => NumKind::Long,
                Type::ULong => NumKind::ULong,
                _ => {
                    return Err(Diagnostic::new(
                        "type",
                        "enum underlying type must be sbyte, byte, short, ushort, int, uint, long, or ulong",
                        *uspan,
                    ));
                }
            };
            Some(nk)
        } else {
            Some(NumKind::Int)
        }
    } else {
        None
    };

    let mut seen_variants = HashSet::new();
    let mut variants = Vec::with_capacity(en.variants.len());
    let mut variant_map = HashMap::new();
    let mut variant_values = Vec::new();
    let mut resolved_const_map = HashMap::new();
    let mut prev_val: Option<i128> = None;

    for (vidx, v) in en.variants.iter().enumerate() {
        if !seen_variants.insert(v.name.clone()) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate variant '{}' in enum '{}'", v.name, ename),
                v.span,
            ));
        }
        if let Some(nk) = underlying {
            let val = if let Some(val_expr) = &v.value {
                eval_enum_const_expr(val_expr, &en.name, &resolved_const_map)?
            } else {
                match prev_val {
                    None => 0,
                    Some(prev) => prev.checked_add(1).ok_or_else(|| {
                        Diagnostic::new(
                            "type",
                            format!("enum variant '{}.{}' overflows underlying type", ename, v.name),
                            v.span,
                        )
                    })?,
                }
            };
            if !nk.fits_i128(val) {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "enum value {} for '{}.{}' is outside range of underlying type '{}'",
                        val, ename, v.name, nk.name()
                    ),
                    v.span,
                ));
            }
            resolved_const_map.insert(v.name.clone(), val);
            variant_values.push(val);
            prev_val = Some(val);
        }
        let mut field_types = Vec::with_capacity(v.fields.len());
        for p in &v.fields {
            field_types.push(resolve_value_type_with(
                env, &p.ty, scope, subst, worklist, mono_stack, p.span,
            )?);
        }
        variant_map.insert(v.name.clone(), vidx);
        variants.push(EnumVariantInfo {
            name: v.name.clone(),
            field_types,
            index: vidx,
        });
    }

    env.enums[eid.0].underlying = underlying;
    env.enums[eid.0].is_flags = is_flags;
    env.enums[eid.0].variant_values = variant_values;
    env.enums[eid.0].variants = variants;
    env.enums[eid.0].variant_map = variant_map;

    let mut own_method_sigs: HashSet<MethodSigKey> = HashSet::new();
    let mut own_generic_names: HashSet<String> = HashSet::new();
    for m in &en.methods {
        if m.visibility == Visibility::Protected {
            return Err(Diagnostic::new(
                "type",
                "enum methods cannot be 'protected'",
                m.span,
            ));
        }
        if seen_variants.contains(&m.name) {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate member '{}' in enum '{}'", m.name, ename),
                m.span,
            ));
        }
        if !m.type_params.is_empty() {
            if !own_generic_names.insert(m.name.clone()) {
                return Err(Diagnostic::new(
                    "type",
                    format!("duplicate generic method '{}' in enum '{}'", m.name, ename),
                    m.span,
                ));
            }
            validate_type_params_unique(&m.type_params)?;
            let target_map = if m.is_static {
                &mut env.enums[eid.0].generic_static_methods
            } else {
                &mut env.enums[eid.0].generic_methods
            };
            target_map.insert(
                m.name.clone(),
                GenericMethodTemplate {
                    owner_scope: scope.clone(),
                    owner_subst: subst.clone(),
                    decl: m.clone(),
                },
            );
            continue;
        }

        let return_ty =
            resolve_type_expr_with(env, &m.return_ty, scope, subst, worklist, mono_stack, m.span)?;
        let params = resolve_params_with(env, &m.params, scope, subst, worklist, mono_stack)?;
        let sig_key = MethodSigKey::from_params(m.name.clone(), &params);
        if !own_method_sigs.insert(sig_key) {
            return Err(Diagnostic::new(
                "type",
                format!(
                    "enum '{}' already defines method '{}' with the same parameter types",
                    ename, m.name
                ),
                m.span,
            ));
        }
        let fid = FuncId(env.functions.len());
        env.functions.push(FuncSig {
            id: fid,
            name: format!("{}.{}", ename, m.name),
            visibility: m.visibility,
            is_static: m.is_static,
            owner: Some(MethodOwner::Enum(eid)),
            params,
            return_ty,
            extern_id: None,
            is_variadic: false,
        });
        if m.is_static {
            env.enums[eid.0]
                .static_methods
                .entry(m.name.clone())
                .or_default()
                .push(fid);
        } else {
            env.enums[eid.0]
                .methods
                .entry(m.name.clone())
                .or_default()
                .push(fid);
        }
        worklist.pending_defaults.push(PendingParamDefault {
            target: PendingDefaultTarget::Func(fid),
            owner: Some(MethodOwner::Enum(eid)),
            scope: scope.clone(),
            subst: subst.clone(),
            raw_defaults: m.params.iter().map(|p| p.default.clone()).collect(),
        });
        worklist.pending_methods.push((
            fid,
            Some(MethodOwner::Enum(eid)),
            scope.clone(),
            subst.clone(),
            m.clone(),
        ));
    }

    let ifaces = env.enums[eid.0].interfaces.clone();
    let mut iface_tables = HashMap::new();
    for iid in ifaces {
        let iface = &env.interfaces[iid.0];
        let mut slots = Vec::with_capacity(iface.methods.len());
        for im in &iface.methods {
            let matching_fid = env.enums[eid.0].methods.get(&im.name).and_then(|fids| {
                fids.iter().copied().find(|&fid| {
                    let sig = &env.functions[fid.0];
                    sig.params.len() == im.params.len()
                        && sig
                            .params
                            .iter()
                            .zip(im.params.iter())
                            .all(|(a, b)| a.ty == b.ty && a.pass_mode == b.pass_mode)
                })
            });
            let Some(fid) = matching_fid else {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "enum '{}' does not implement interface member '{}.{}'",
                        ename, iface.name, im.name
                    ),
                    en.span,
                ));
            };
            let sig = &env.functions[fid.0];
            if sig.visibility != Visibility::Public {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "interface implementation '{}.{}' must be 'public'",
                        ename, im.name
                    ),
                    en.span,
                ));
            }
            if sig.return_ty != im.return_ty {
                return Err(Diagnostic::new(
                    "type",
                    format!(
                        "method '{}.{}' signature does not match interface '{}.{}'",
                        ename, im.name, iface.name, im.name
                    ),
                    en.span,
                ));
            }
            slots.push(fid);
        }
        iface_tables.insert(iid, slots);
    }
    env.enums[eid.0].iface_tables = iface_tables;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check_ctor_body(
    env: &mut TypeEnv,
    worklist: &mut MonoWorklist,
    typed_funcs_by_id: &mut HashMap<usize, TypedFunc>,
    mono_stack: &mut Vec<(String, Vec<Type>)>,
    cid: ClassId,
    fid: FuncId,
    scope: NameScope,
    subst: HashMap<String, Type>,
    own_inits: &[(usize, Option<Expr>, Span)],
    ctor_opt: Option<&CtorDecl>,
    cname: &str,
    cspan: Span,
) -> Result<TypedFunc, Diagnostic> {
    let kind = env.classes[cid.0].kind;
    let is_struct_or_rec = kind != ClassKind::Class;
    let base_cid = env.classes[cid.0].base_class;
    let base_ctors = base_cid
        .map(|b| env.classes[b.0].ctors.clone())
        .unwrap_or_default();

    let mut body_stmts = Vec::new();
    let mut param_names = vec!["this".to_string()];
    let mut initialized_fields = HashSet::new();

    let mut fn_ctx = FnChecker::new(
        env,
        worklist,
        typed_funcs_by_id,
        mono_stack,
        scope,
        subst,
        Some(MethodOwner::Class(cid)),
        Some(Type::Void),
        true,
        false,
    );
    fn_ctx.init_func_context(fid);
    fn_ctx.declare_local("this".to_string(), Type::Class(cid), is_struct_or_rec, false, cspan)?;

    let mut delegated_to_this = false;
    let mut ref_param_indices = Vec::new();
    if let Some(ctor) = ctor_opt {
        let sig = fn_ctx.env.functions[fid.0].clone();
        ref_param_indices = fn_ctx.bind_sig_params(&sig, true, &mut param_names, ctor.span)?;

        match &ctor.init {
            Some(CtorInit::This(args, isp)) => {
                let sibling_ctors: Vec<FuncId> = fn_ctx.env.classes[cid.0]
                    .ctors
                    .iter()
                    .copied()
                    .filter(|&c| c != fid)
                    .collect();
                if sibling_ctors.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        format!("constructor of '{}' cannot delegate to itself with ': this(...)'", cname),
                        *isp,
                    ));
                }
                let (target_fid, checked_args, writebacks) =
                    fn_ctx.resolve_overload_call(&sibling_ctors, args, cname, *isp)?;
                body_stmts.extend(std::mem::take(&mut fn_ctx.cur_mut().pending_out_decls));
                fn_ctx.env.ctor_this_target.insert(fid, target_fid);
                let mut visited = HashSet::new();
                visited.insert(fid);
                let mut cur = target_fid;
                loop {
                    if !visited.insert(cur) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("circular constructor delegation involving '{}'", cname),
                            *isp,
                        ));
                    }
                    if let Some(&next) = fn_ctx.env.ctor_this_target.get(&cur) {
                        cur = next;
                    } else {
                        break;
                    }
                }
                let raw_call = TypedExpr::new(
                    TypedExprKind::CallMethod {
                        receiver: Box::new(TypedExpr::new(
                            TypedExprKind::This,
                            Type::Class(cid),
                            *isp,
                        )),
                        func_id: target_fid.0 as u16,
                        args: checked_args,
                    },
                    if is_struct_or_rec {
                        Type::Class(cid)
                    } else {
                        Type::Void
                    },
                    *isp,
                );
                let call_expr = fn_ctx.wrap_call_with_writebacks(raw_call, writebacks);
                if is_struct_or_rec {
                    body_stmts.push(TypedStmt::ExprStmt(TypedExpr::new(
                        TypedExprKind::Assign {
                            target: TypedTarget::Local("this".to_string()),
                            op: AssignOp::Assign,
                            value: Box::new(call_expr),
                            compound_op: None,
                            is_weak_target: false,
                        },
                        Type::Class(cid),
                        *isp,
                    )));
                } else {
                    body_stmts.push(TypedStmt::ExprStmt(call_expr));
                }
                delegated_to_this = true;
            }
            Some(CtorInit::Base(args, isp)) => {
                if !base_ctors.is_empty() {
                    let bcid = base_cid.unwrap();
                    let bname = fn_ctx.env.classes[bcid.0].name.clone();
                    let (bfid, checked_bargs, writebacks) =
                        fn_ctx.resolve_overload_call(&base_ctors, args, &bname, *isp)?;
                    body_stmts.extend(std::mem::take(&mut fn_ctx.cur_mut().pending_out_decls));
                    let bvis = fn_ctx.env.functions[bfid.0].visibility;
                    if !fn_ctx.can_access_class_member(bcid, bvis) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("base constructor of '{}' is not accessible", bname),
                            *isp,
                        ));
                    }
                    let raw_call = TypedExpr::new(
                        TypedExprKind::CallMethod {
                            receiver: Box::new(TypedExpr::new(
                                TypedExprKind::This,
                                Type::Class(cid),
                                *isp,
                            )),
                            func_id: bfid.0 as u16,
                            args: checked_bargs,
                        },
                        Type::Void,
                        *isp,
                    );
                    body_stmts.push(TypedStmt::ExprStmt(
                        fn_ctx.wrap_call_with_writebacks(raw_call, writebacks),
                    ));
                } else if !args.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "base class constructor takes 0 arguments",
                        *isp,
                    ));
                }
            }
            None => {
                if !base_ctors.is_empty() {
                    let bcid = base_cid.unwrap();
                    let bname = fn_ctx.env.classes[bcid.0].name.clone();
                    let (bfid, checked_bargs, writebacks) =
                        fn_ctx.resolve_overload_call(&base_ctors, &[], &bname, ctor.span)?;
                    let bvis = fn_ctx.env.functions[bfid.0].visibility;
                    if !fn_ctx.can_access_class_member(bcid, bvis) {
                        return Err(Diagnostic::new(
                            "type",
                            format!("base constructor of '{}' is not accessible", bname),
                            ctor.span,
                        ));
                    }
                    let raw_call = TypedExpr::new(
                        TypedExprKind::CallMethod {
                            receiver: Box::new(TypedExpr::new(
                                TypedExprKind::This,
                                Type::Class(cid),
                                ctor.span,
                            )),
                            func_id: bfid.0 as u16,
                            args: checked_bargs,
                        },
                        Type::Void,
                        ctor.span,
                    );
                    body_stmts.push(TypedStmt::ExprStmt(
                        fn_ctx.wrap_call_with_writebacks(raw_call, writebacks),
                    ));
                }
            }
        }
    } else if !base_ctors.is_empty() {
        let bcid = base_cid.unwrap();
        let bname = fn_ctx.env.classes[bcid.0].name.clone();
        let (bfid, checked_bargs, writebacks) =
            fn_ctx.resolve_overload_call(&base_ctors, &[], &bname, cspan)?;
        let bvis = fn_ctx.env.functions[bfid.0].visibility;
        if !fn_ctx.can_access_class_member(bcid, bvis) {
            return Err(Diagnostic::new(
                "type",
                format!("base constructor of '{}' is not accessible", bname),
                cspan,
            ));
        }
        let raw_call = TypedExpr::new(
            TypedExprKind::CallMethod {
                receiver: Box::new(TypedExpr::new(
                    TypedExprKind::This,
                    Type::Class(cid),
                    cspan,
                )),
                func_id: bfid.0 as u16,
                args: checked_bargs,
            },
            Type::Void,
            cspan,
        );
        body_stmts.push(TypedStmt::ExprStmt(
            fn_ctx.wrap_call_with_writebacks(raw_call, writebacks),
        ));
    }

    if !delegated_to_this {
        for (fidx, init_opt, ispan) in own_inits {
            if let Some(init_expr) = init_opt {
                initialized_fields.insert(*fidx as u16);
                let field_ty = fn_ctx.env.classes[cid.0].fields[*fidx].ty.clone();
                let field_is_weak = fn_ctx.env.classes[cid.0].fields[*fidx].is_weak;
                let checked = fn_ctx.check_expr_expect(init_expr, &field_ty)?;
                let target = if is_struct_or_rec {
                    TypedTarget::StructField {
                        owner: Box::new(TypedTarget::Local("this".to_string())),
                        field_idx: *fidx as u16,
                    }
                } else {
                    TypedTarget::Field {
                        object: Box::new(TypedExpr::new(
                            TypedExprKind::This,
                            Type::Class(cid),
                            *ispan,
                        )),
                        field_idx: *fidx as u16,
                    }
                };
                body_stmts.push(TypedStmt::ExprStmt(TypedExpr::new(
                    TypedExprKind::Assign {
                        target,
                        op: AssignOp::Assign,
                        value: Box::new(checked),
                        compound_op: None,
                        is_weak_target: field_is_weak,
                    },
                    field_ty,
                    *ispan,
                )));
            }
        }
    }

    if let Some(ctor) = ctor_opt {
        let mut ctor_body = fn_ctx.check_stmt_sequence(&ctor.body)?;
        fn_ctx.finalize_param_immutability(&mut ctor_body);

        if !delegated_to_this {
            let mut setter_to_bf = HashMap::new();
            for pinfo in fn_ctx.env.classes[cid.0].properties.values() {
                if !pinfo.is_static {
                    if let (Some((sfid, _)), Some(bf_name)) =
                        (pinfo.setter, pinfo.backing_field_name.as_ref())
                    {
                        if let Some(&bf_idx) = fn_ctx.env.classes[cid.0].field_map.get(bf_name) {
                            setter_to_bf.insert(sfid.0 as u16, bf_idx as u16);
                        }
                    }
                }
            }
            let ctor_assigned = assigned_this_fields_in_stmts(&ctor_body, &setter_to_bf);
            for field in &fn_ctx.env.classes[cid.0].fields {
                if field.owner_class != cid {
                    continue;
                }
                let fidx = field.index as u16;
                if field
                    .ty
                    .requires_explicit_init(&fn_ctx.env.classes, &fn_ctx.env.enums)
                    && !initialized_fields.contains(&fidx)
                    && !ctor_assigned.contains(&fidx)
                {
                    let display_name = field
                        .name
                        .strip_prefix('<')
                        .and_then(|s| s.strip_suffix(">k__BackingField"))
                        .unwrap_or(&field.name);
                    return Err(Diagnostic::new(
                        "type",
                        format!(
                            "constructor of '{}' must initialize '{}'",
                            cname, display_name
                        ),
                        ctor.span,
                    ));
                }
            }
        }

        body_stmts.extend(ctor_body);
        if !stmts_diverge(&body_stmts) {
            fn_ctx.verify_all_out_assigned(ctor.span)?;
        }
    }

    let captured_locals: Vec<String> = fn_ctx.frames[0].captured_locals.iter().cloned().collect();
    let sig = &env.functions[fid.0];
    Ok(TypedFunc {
        id: fid.0 as u16,
        name: sig.name.clone(),
        param_names,
        param_count: (sig.params.len() + 1) as u8,
        ref_param_indices,
        return_ty: Type::Void,
        returns_this: is_struct_or_rec,
        has_receiver: true,
        is_closure: false,
        captured_locals,
        body: body_stmts,
    })
}

pub(super) fn kind_is_struct_or_record(k: ClassKind) -> bool {
    k != ClassKind::Class
}

pub(super) fn builtin_exception_ctor() -> TypedFunc {
    TypedFunc {
        id: EXCEPTION_CTOR_ID.0 as u16,
        name: "Exception::.ctor".to_string(),
        param_names: vec!["this".to_string(), "message".to_string()],
        param_count: 2,
        ref_param_indices: Vec::new(),
        return_ty: Type::Void,
        returns_this: false,
        has_receiver: true,
        is_closure: false,
        captured_locals: Vec::new(),
        body: vec![TypedStmt::ExprStmt(TypedExpr::new(
            TypedExprKind::Assign {
                target: TypedTarget::Field {
                    object: Box::new(TypedExpr::new(
                        TypedExprKind::This,
                        Type::Class(EXCEPTION_CLASS_ID),
                        Span::default(),
                    )),
                    field_idx: 0,
                },
                op: AssignOp::Assign,
                value: Box::new(TypedExpr::new(
                    TypedExprKind::LocalGet {
                        name: "message".to_string(),
                        is_weak: false,
                    },
                    Type::String,
                    Span::default(),
                )),
                compound_op: None,
                is_weak_target: false,
            },
            Type::String,
            Span::default(),
        ))],
    }
}

pub(super) fn builtin_permission_denied_ctor() -> TypedFunc {
    TypedFunc {
        id: PERMISSION_DENIED_CTOR_ID.0 as u16,
        name: "PermissionDeniedException::.ctor".to_string(),
        param_names: vec![
            "this".to_string(),
            "permission".to_string(),
            "message".to_string(),
        ],
        param_count: 3,
        ref_param_indices: Vec::new(),
        return_ty: Type::Void,
        returns_this: false,
        has_receiver: true,
        is_closure: false,
        captured_locals: Vec::new(),
        body: vec![
            TypedStmt::ExprStmt(TypedExpr::new(
                TypedExprKind::CallMethod {
                    receiver: Box::new(TypedExpr::new(
                        TypedExprKind::This,
                        Type::Class(PERMISSION_DENIED_CLASS_ID),
                        Span::default(),
                    )),
                    func_id: EXCEPTION_CTOR_ID.0 as u16,
                    args: vec![TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: "message".to_string(),
                            is_weak: false,
                        },
                        Type::String,
                        Span::default(),
                    )],
                },
                Type::Void,
                Span::default(),
            )),
            TypedStmt::ExprStmt(TypedExpr::new(
                TypedExprKind::Assign {
                    target: TypedTarget::Field {
                        object: Box::new(TypedExpr::new(
                            TypedExprKind::This,
                            Type::Class(PERMISSION_DENIED_CLASS_ID),
                            Span::default(),
                        )),
                        field_idx: 1,
                    },
                    op: AssignOp::Assign,
                    value: Box::new(TypedExpr::new(
                        TypedExprKind::LocalGet {
                            name: "permission".to_string(),
                            is_weak: false,
                        },
                        Type::String,
                        Span::default(),
                    )),
                    compound_op: None,
                    is_weak_target: false,
                },
                Type::String,
                Span::default(),
            )),
        ],
    }
}

pub(super) fn builtin_ffi_exception_ctor() -> TypedFunc {
    TypedFunc {
        id: FFI_EXCEPTION_CTOR_ID.0 as u16,
        name: "FfiException::.ctor".to_string(),
        param_names: vec!["this".to_string(), "message".to_string()],
        param_count: 2,
        ref_param_indices: Vec::new(),
        return_ty: Type::Void,
        returns_this: false,
        has_receiver: true,
        is_closure: false,
        captured_locals: Vec::new(),
        body: vec![TypedStmt::ExprStmt(TypedExpr::new(
            TypedExprKind::CallMethod {
                receiver: Box::new(TypedExpr::new(
                    TypedExprKind::This,
                    Type::Class(FFI_EXCEPTION_CLASS_ID),
                    Span::default(),
                )),
                func_id: EXCEPTION_CTOR_ID.0 as u16,
                args: vec![TypedExpr::new(
                    TypedExprKind::LocalGet {
                        name: "message".to_string(),
                        is_weak: false,
                    },
                    Type::String,
                    Span::default(),
                )],
            },
            Type::Void,
            Span::default(),
        ))],
    }
}

