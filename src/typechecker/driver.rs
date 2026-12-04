use super::*;
use super::builtins::*;
use super::fn_ctx::*;
use super::members::*;
use super::resolve::*;

impl TypeChecker {
    pub(super) fn check_modules(
        &mut self,
        units: &[Program],
        repl_mode: bool,
    ) -> Result<TypedProgram, Diagnostic> {
        let include_builtins = !self.env.builtins_emitted;
        let start_class = if include_builtins {
            0
        } else {
            self.env.classes.len()
        };
        let start_enum = self.env.enums.len();
        let start_func = if include_builtins {
            0
        } else {
            self.env.functions.len()
        };

        enum FlatItem {
            Interface(NameScope, InterfaceDecl),
            Class(NameScope, ClassDecl),
            Struct(NameScope, StructDecl),
            Enum(NameScope, EnumDecl),
            Function(NameScope, FuncDecl),
            Extern(NameScope, ExternDecl),
            Stmt(NameScope, Stmt),
        }

        fn record_ns_prefixes(env: &mut TypeEnv, ns: &[String]) {
            for i in 1..=ns.len() {
                env.namespaces.insert(ns[..i].join("."));
            }
        }

        fn collect_flat(
            items: &[TopLevel],
            ns: Vec<String>,
            inherited_usings: Vec<UsingDecl>,
            env: &mut TypeEnv,
            out: &mut Vec<FlatItem>,
        ) {
            let mut local_usings = inherited_usings;
            for item in items {
                if let TopLevel::Using(u) = item {
                    if !matches!(u.kind, UsingKind::File(_)) {
                        local_usings.push(u.clone());
                    }
                }
            }
            let scope = NameScope {
                namespace: ns.clone(),
                usings: local_usings.clone(),
            };
            record_ns_prefixes(env, &ns);

            for item in items {
                match item {
                    TopLevel::Using(_) => {}
                    TopLevel::Namespace(ndecl) => {
                        let mut sub_ns = ns.clone();
                        sub_ns.extend(ndecl.path.clone());
                        collect_flat(&ndecl.items, sub_ns, local_usings.clone(), env, out);
                    }
                    TopLevel::Interface(d) => out.push(FlatItem::Interface(scope.clone(), d.clone())),
                    TopLevel::Class(d) => out.push(FlatItem::Class(scope.clone(), d.clone())),
                    TopLevel::Struct(d) => out.push(FlatItem::Struct(scope.clone(), d.clone())),
                    TopLevel::Enum(d) => out.push(FlatItem::Enum(scope.clone(), d.clone())),
                    TopLevel::Function(d) => out.push(FlatItem::Function(scope.clone(), d.clone())),
                    TopLevel::Extern(d) => out.push(FlatItem::Extern(scope.clone(), d.clone())),
                    TopLevel::Stmt(s) => out.push(FlatItem::Stmt(scope.clone(), s.clone())),
                }
            }
        }

        let mut flat = Vec::new();
        for unit in units {
            collect_flat(&unit.items, Vec::new(), Vec::new(), &mut self.env, &mut flat);
        }

        let mut iface_decls: Vec<(InterfaceId, NameScope, InterfaceDecl)> = Vec::new();
        let mut type_decls: Vec<TypeDeclView> = Vec::new();
        let mut enum_decls: Vec<(EnumId, NameScope, EnumDecl)> = Vec::new();
        let mut func_decls: Vec<(FuncId, NameScope, FuncDecl)> = Vec::new();
        let mut extern_decls: Vec<(NameScope, ExternDecl)> = Vec::new();
        let mut top_stmts: Vec<(NameScope, Stmt)> = Vec::new();

        // Pass 1: Register all concrete types & generic templates.
        for item in flat {
            match item {
                FlatItem::Interface(scope, iface) => {
                    let cname = canonical_name(&scope, &iface.name);
                    self.ensure_type_name_free(&cname, iface.span)?;
                    if !iface.type_params.is_empty() {
                        validate_type_params_unique(&iface.type_params)?;
                        self.env.generic_interfaces.insert(
                            cname.clone(),
                            GenericInterfaceTemplate {
                                name: cname,
                                scope,
                                decl: iface,
                            },
                        );
                    } else {
                        let iid = InterfaceId(self.env.interfaces.len());
                        self.env.interface_map.insert(cname.clone(), iid);
                        self.env.interfaces.push(InterfaceInfo {
                            id: iid,
                            name: cname,
                            properties: HashMap::new(),
                            methods: Vec::new(),
                            method_map: HashMap::new(),
                        });
                        iface_decls.push((iid, scope, iface));
                    }
                }
                FlatItem::Class(scope, cls) => {
                    let cname = canonical_name(&scope, &cls.name);
                    self.ensure_type_name_free(&cname, cls.span)?;
                    if !cls.attrs.is_empty() {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "attributes such as '[{}]' are only allowed on 'struct' or 'record' declarations, not class '{}'",
                                cls.attrs[0].name, cls.name
                            ),
                            cls.attrs[0].span,
                        ));
                    }
                    if !cls.type_params.is_empty() {
                        if let Some(ext_m) = cls.methods.iter().find(|m| m.is_extern) {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "extern method '{}.{}' cannot be declared inside generic class '{}'",
                                    cls.name, ext_m.name, cls.name
                                ),
                                ext_m.span,
                            ));
                        }
                        validate_type_params_unique(&cls.type_params)?;
                        self.env.generic_classes.insert(
                            cname.clone(),
                            GenericClassTemplate {
                                name: cname,
                                scope,
                                decl: cls,
                            },
                        );
                    } else {
                        let cid = ClassId(self.env.classes.len());
                        self.env.class_map.insert(cname.clone(), cid);
                        self.env.classes.push(empty_class_info(
                            cid,
                            cname.clone(),
                            ClassKind::Class,
                            cls.is_abstract,
                        ));
                        type_decls.push(TypeDeclView {
                            cid,
                            attrs: cls.attrs,
                            name: cname,
                            kind: ClassKind::Class,
                            is_abstract: cls.is_abstract,
                            bases: cls.bases,
                            fields: cls.fields,
                            properties: cls.properties,
                            constructors: cls.constructors,
                            destructor: cls.destructor,
                            methods: cls.methods,
                            operators: cls.operators,
                            indexer: cls.indexer,
                            scope,
                            span: cls.span,
                        });
                    }
                }
                FlatItem::Struct(scope, st) => {
                    let cname = canonical_name(&scope, &st.name);
                    self.ensure_type_name_free(&cname, st.span)?;
                    let kind = if st.is_record {
                        ClassKind::Record
                    } else {
                        ClassKind::Struct
                    };
                    if !st.type_params.is_empty() {
                        if let Some(ext_m) = st.methods.iter().find(|m| m.is_extern) {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "extern method '{}.{}' cannot be declared inside generic struct '{}'",
                                    st.name, ext_m.name, st.name
                                ),
                                ext_m.span,
                            ));
                        }
                        validate_type_params_unique(&st.type_params)?;
                        self.env.generic_structs.insert(
                            cname.clone(),
                            GenericStructTemplate {
                                name: cname,
                                scope,
                                decl: st,
                            },
                        );
                    } else {
                        let cid = ClassId(self.env.classes.len());
                        self.env.class_map.insert(cname.clone(), cid);
                        self.env
                            .classes
                            .push(empty_class_info(cid, cname.clone(), kind, false));
                        type_decls.push(TypeDeclView {
                            cid,
                            attrs: st.attrs,
                            name: cname,
                            kind,
                            is_abstract: false,
                            bases: st.interfaces,
                            fields: st.fields,
                            properties: st.properties,
                            constructors: st.constructors,
                            destructor: None,
                            methods: st.methods,
                            operators: st.operators,
                            indexer: st.indexer,
                            scope,
                            span: st.span,
                        });
                    }
                }
                FlatItem::Enum(scope, en) => {
                    let cname = canonical_name(&scope, &en.name);
                    self.ensure_type_name_free(&cname, en.span)?;
                    if !en.type_params.is_empty() {
                        validate_type_params_unique(&en.type_params)?;
                        let has_flags = en.attrs.iter().any(|a| a.name == "Flags");
                        let has_explicit_val = en.variants.iter().any(|v| v.value.is_some());
                        if has_flags || en.underlying_type.is_some() || has_explicit_val {
                            return Err(Diagnostic::new(
                                "type",
                                format!(
                                    "generic enum '{}' cannot use '[Flags]', an underlying integer type, or explicit variant values",
                                    cname
                                ),
                                en.span,
                            ));
                        }
                        self.env.generic_enums.insert(
                            cname.clone(),
                            GenericEnumTemplate {
                                name: cname,
                                scope,
                                decl: en,
                            },
                        );
                    } else {
                        let eid = EnumId(self.env.enums.len());
                        self.env.enum_map.insert(cname.clone(), eid);
                        self.env.enums.push(EnumInfo {
                            id: eid,
                            name: cname,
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
                        enum_decls.push((eid, scope, en));
                    }
                }
                FlatItem::Function(scope, f) => {
                    let cname = canonical_name(&scope, &f.name);
                    if self.env.generic_funcs.contains_key(&cname)
                        || self.env.class_map.contains_key(&cname)
                        || self.env.enum_map.contains_key(&cname)
                        || self.env.interface_map.contains_key(&cname)
                        || self.env.generic_classes.contains_key(&cname)
                        || self.env.generic_structs.contains_key(&cname)
                        || self.env.generic_enums.contains_key(&cname)
                        || self.env.generic_interfaces.contains_key(&cname)
                        || (scope.namespace.is_empty() && is_reserved_namespace(&f.name))
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate or conflicting function name '{}'", cname),
                            f.span,
                        ));
                    }
                    if !f.type_params.is_empty() {
                        if self.env.func_map.contains_key(&cname) {
                            return Err(Diagnostic::new(
                                "type",
                                format!("duplicate or conflicting function name '{}'", cname),
                                f.span,
                            ));
                        }
                        validate_type_params_unique(&f.type_params)?;
                        self.env.generic_funcs.insert(
                            cname.clone(),
                            GenericFuncTemplate {
                                name: cname,
                                scope,
                                decl: f,
                            },
                        );
                    } else {
                        func_decls.push((FuncId(0), scope, f));
                    }
                }
                FlatItem::Extern(scope, ext) => {
                    let cname = canonical_name(&scope, &ext.name);
                    if self.env.generic_funcs.contains_key(&cname)
                        || self.env.class_map.contains_key(&cname)
                        || self.env.enum_map.contains_key(&cname)
                        || self.env.interface_map.contains_key(&cname)
                        || self.env.generic_classes.contains_key(&cname)
                        || self.env.generic_structs.contains_key(&cname)
                        || self.env.generic_enums.contains_key(&cname)
                        || self.env.generic_interfaces.contains_key(&cname)
                        || (scope.namespace.is_empty() && is_reserved_namespace(&ext.name))
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!("duplicate or conflicting extern function name '{}'", cname),
                            ext.span,
                        ));
                    }
                    extern_decls.push((scope, ext));
                }
                FlatItem::Stmt(scope, s) => {
                    top_stmts.push((scope, s));
                }
            }
        }

        for tpl in self.env.generic_classes.values() {
            validate_declared_type_param_bounds(&self.env, &tpl.decl.type_params, &tpl.scope)?;
        }
        for tpl in self.env.generic_structs.values() {
            validate_declared_type_param_bounds(&self.env, &tpl.decl.type_params, &tpl.scope)?;
        }
        for tpl in self.env.generic_interfaces.values() {
            validate_declared_type_param_bounds(&self.env, &tpl.decl.type_params, &tpl.scope)?;
        }
        for tpl in self.env.generic_enums.values() {
            validate_declared_type_param_bounds(&self.env, &tpl.decl.type_params, &tpl.scope)?;
        }
        for tpl in self.env.generic_funcs.values() {
            validate_declared_type_param_bounds(&self.env, &tpl.decl.type_params, &tpl.scope)?;
        }

        let mut worklist = MonoWorklist::default();
        let mut mono_stack = Vec::new();
        let empty_subst = HashMap::new();

        // Pass 2a: Concrete interfaces.
        for (iid, scope, iface) in &iface_decls {
            populate_interface_methods(
                &mut self.env,
                *iid,
                iface,
                scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
            )?;
        }

        // Pass 2b: Concrete class/struct/enum base classes & interfaces.
        for decl in &type_decls {
            resolve_type_bases(
                &mut self.env,
                decl.cid,
                &decl.name,
                decl.kind,
                &decl.bases,
                &decl.scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
            )?;
        }

        for (eid, scope, en) in &enum_decls {
            resolve_enum_interfaces(
                &mut self.env,
                *eid,
                &en.name,
                &en.interfaces,
                scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
            )?;
        }

        // Check inheritance cycles and topologically sort concrete type_decls.
        let mut cid_to_decl_idx = HashMap::new();
        for (i, d) in type_decls.iter().enumerate() {
            cid_to_decl_idx.insert(d.cid, i);
        }
        for d in &type_decls {
            let mut visiting = HashSet::new();
            let mut cur = Some(d.cid);
            while let Some(c) = cur {
                if !visiting.insert(c) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("circular class inheritance involving '{}'", d.name),
                        d.span,
                    ));
                }
                cur = self.env.classes[c.0].base_class;
            }
        }
        let mut sorted_indices = Vec::with_capacity(type_decls.len());
        let mut visited = vec![false; type_decls.len()];
        fn topo_visit(
            idx: usize,
            type_decls: &[TypeDeclView],
            classes: &[ClassInfo],
            cid_to_decl_idx: &HashMap<ClassId, usize>,
            visited: &mut [bool],
            out: &mut Vec<usize>,
        ) {
            if visited[idx] {
                return;
            }
            visited[idx] = true;
            if let Some(bcid) = classes[type_decls[idx].cid.0].base_class {
                if let Some(&bidx) = cid_to_decl_idx.get(&bcid) {
                    topo_visit(bidx, type_decls, classes, cid_to_decl_idx, visited, out);
                }
            }
            out.push(idx);
        }
        for i in 0..type_decls.len() {
            topo_visit(
                i,
                &type_decls,
                &self.env.classes,
                &cid_to_decl_idx,
                &mut visited,
                &mut sorted_indices,
            );
        }

        // Pass 2c & 2d: Populate concrete class, struct, and enum members.
        for &didx in &sorted_indices {
            let decl = &type_decls[didx];
            populate_class_members(
                &mut self.env,
                decl,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
            )?;
        }

        for (eid, scope, en) in &enum_decls {
            populate_enum_members(
                &mut self.env,
                *eid,
                en,
                scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
            )?;
        }

        finalize_pending_layouts(&mut self.env, &mut worklist)?;

        // Pass 2e: Register concrete top-level functions (supporting overloading).
        for (slot, scope, func) in &mut func_decls {
            let cname = canonical_name(scope, &func.name);
            let return_ty = resolve_type_expr_with(
                &mut self.env,
                &func.return_ty,
                scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
                func.span,
            )?;
            let params = resolve_params_with(
                &mut self.env,
                &func.params,
                scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
            )?;
            if let Some(existing_fids) = self.env.func_map.get(&cname) {
                for &efid in existing_fids {
                    let eparams = &self.env.functions[efid.0].params;
                    if eparams.len() == params.len()
                        && eparams
                            .iter()
                            .zip(params.iter())
                            .all(|(a, b)| a.ty == b.ty && a.pass_mode.is_by_ref() == b.pass_mode.is_by_ref())
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "function '{}' already defines an overload with the same parameter types and passing modes",
                                cname
                            ),
                            func.span,
                        ));
                    }
                }
            }
            let fid = FuncId(self.env.functions.len());
            self.env.functions.push(FuncSig {
                id: fid,
                name: cname.clone(),
                visibility: Visibility::Public,
                is_static: false,
                owner: None,
                params,
                return_ty,
                extern_id: None,
                is_variadic: false,
            });
            self.env.func_map.entry(cname).or_default().push(fid);
            self.env.func_scopes.insert(fid, scope.clone());
            worklist.pending_defaults.push(PendingParamDefault {
                target: PendingDefaultTarget::Func(fid),
                owner: None,
                scope: scope.clone(),
                subst: HashMap::new(),
                raw_defaults: func.params.iter().map(|p| p.default.clone()).collect(),
            });
            *slot = fid;
        }
        for (fid, scope, func) in func_decls {
            worklist
                .pending_funcs
                .push((fid, scope, HashMap::new(), func));
        }

        // Pass 2f: Register concrete top-level extern declarations and validate all externs now that layouts are finalized.
        for (scope, ext) in extern_decls {
            let cname = canonical_name(&scope, &ext.name);
            let return_ty = resolve_type_expr_with(
                &mut self.env,
                &ext.return_ty,
                &scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
                ext.span,
            )?;
            let params = resolve_params_with(
                &mut self.env,
                &ext.params,
                &scope,
                &empty_subst,
                &mut worklist,
                &mut mono_stack,
            )?;
            if let Some(existing_fids) = self.env.func_map.get(&cname) {
                for &efid in existing_fids {
                    let eparams = &self.env.functions[efid.0].params;
                    if eparams.len() == params.len()
                        && eparams
                            .iter()
                            .zip(params.iter())
                            .all(|(a, b)| a.ty == b.ty && a.pass_mode.is_by_ref() == b.pass_mode.is_by_ref())
                    {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "extern function '{}' conflicts with an existing overload with the same parameter types",
                                cname
                            ),
                            ext.span,
                        ));
                    }
                }
            }
            let fid = FuncId(self.env.functions.len());
            self.env.functions.push(FuncSig {
                id: fid,
                name: cname.clone(),
                visibility: Visibility::Public,
                is_static: false,
                owner: None,
                params,
                return_ty,
                extern_id: None,
                is_variadic: ext.is_variadic,
            });
            self.env.func_map.entry(cname.clone()).or_default().push(fid);
            self.env.func_scopes.insert(fid, scope);
            worklist.pending_externs.push(PendingExternDecl {
                fid,
                canonical_name: cname,
                bare_name: ext.name,
                attrs: ext.attrs,
                params: ext.params,
                is_variadic: ext.is_variadic,
                span: ext.span,
            });
        }

        let mut typed_funcs_by_id: HashMap<usize, TypedFunc> = HashMap::new();
        if include_builtins {
            typed_funcs_by_id.insert(EXCEPTION_CTOR_ID.0, builtin_exception_ctor());
            typed_funcs_by_id.insert(
                PERMISSION_DENIED_CTOR_ID.0,
                builtin_permission_denied_ctor(),
            );
            typed_funcs_by_id.insert(FFI_EXCEPTION_CTOR_ID.0, builtin_ffi_exception_ctor());
            self.env.builtins_emitted = true;
        }
        for pext in std::mem::take(&mut worklist.pending_externs) {
            ffi::validate_and_register_extern(&mut self.env, pext, &mut typed_funcs_by_id)?;
        }

        // Flush default parameter expressions and concrete static field initializers before top-level & Main().
        flush_pending_defaults(
            &mut self.env,
            &mut worklist,
            &mut typed_funcs_by_id,
            &mut mono_stack,
        )?;
        let mut static_init_stmts = Vec::new();
        flush_pending_static_inits(
            &mut self.env,
            &mut worklist,
            &mut typed_funcs_by_id,
            &mut mono_stack,
            &mut static_init_stmts,
        )?;

        // Pass 3a: Type-check top-level statements first so globals are visible everywhere.
        let (mut typed_top_level, top_level_captured_locals): (Vec<TypedStmt>, Vec<String>) = {
            let root_scope = NameScope::default();
            let mut top_ctx = FnChecker::new(
                &mut self.env,
                &mut worklist,
                &mut typed_funcs_by_id,
                &mut mono_stack,
                root_scope,
                empty_subst.clone(),
                None,
                Some(Type::Void),
                false,
                true,
            );
            let stmts = top_ctx.check_top_stmt_sequence(&top_stmts)?;
            let caps = top_ctx.frames[0].captured_locals.iter().cloned().collect();
            (stmts, caps)
        };
        let user_top_level_empty = typed_top_level.is_empty();
        finalize_pending_layouts(&mut self.env, &mut worklist)?;

        // Pass 3b: Drain worklist (abstract stubs, defaults, static inits, struct cycle/init checks,
        // layouts, ctors, methods, properties, operators, indexers, funcs, and monomorphizations).
        loop {
            let mut progressed = false;

            if !worklist.pending_defaults.is_empty() {
                progressed = true;
                flush_pending_defaults(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                )?;
            }

            if !worklist.pending_static_inits.is_empty() {
                progressed = true;
                flush_pending_static_inits(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    &mut static_init_stmts,
                )?;
            }

            if !worklist.pending_layouts.is_empty() {
                progressed = true;
                finalize_pending_layouts(&mut self.env, &mut worklist)?;
            }

            while let Some(fid) = worklist.pending_abstract_stubs.pop() {
                progressed = true;
                let sig = &self.env.functions[fid.0];
                let mut param_names = vec!["this".to_string()];
                for p in &sig.params {
                    param_names.push(p.name.clone());
                }
                let ref_param_indices: Vec<usize> = sig
                    .params
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| matches!(p.pass_mode, ParamPassMode::Ref | ParamPassMode::Out))
                    .map(|(i, _)| i + 1)
                    .collect();
                typed_funcs_by_id.insert(
                    fid.0,
                    TypedFunc {
                        id: fid.0 as u16,
                        name: sig.name.clone(),
                        param_names,
                        param_count: (sig.params.len() + 1) as u8,
                        ref_param_indices,
                        return_ty: sig.return_ty.clone(),
                        returns_this: false,
                        has_receiver: true,
                        is_closure: false,
                        captured_locals: Vec::new(),
                        body: Vec::new(),
                    },
                );
            }

            while let Some((cid, cname, fields, props, no_ctor, cspan)) =
                worklist.pending_struct_checks.pop()
            {
                progressed = true;
                if kind_is_struct_or_record(self.env.classes[cid.0].kind) {
                    let mut visiting = HashSet::new();
                    if self.has_struct_value_cycle(cid, &mut visiting) {
                        return Err(Diagnostic::new(
                            "type",
                            format!(
                                "struct/record '{}' cannot directly or indirectly contain itself by value",
                                cname
                            ),
                            fields.first().map(|f| f.span).unwrap_or(cspan),
                        ));
                    }
                }
                if no_ctor && !self.env.classes[cid.0].is_abstract {
                    for f in &fields {
                        if !f.is_static && f.init.is_none() {
                            let fidx = self.env.classes[cid.0].field_map[&f.name];
                            let fty = &self.env.classes[cid.0].fields[fidx].ty;
                            if fty.requires_explicit_init(&self.env.classes, &self.env.enums) {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "field '{}.{}' of type '{}' must have an initializer or be assigned in a constructor",
                                        cname,
                                        f.name,
                                        fty.format(&self.env.classes, &self.env.enums, &self.env.interfaces)
                                    ),
                                    f.span,
                                ));
                            }
                        }
                    }
                    for p in &props {
                        if !p.is_static
                            && p.modifier != MethodModifier::Abstract
                            && p.init.is_none()
                            && self.env.classes[cid.0]
                                .properties
                                .get(&p.name)
                                .is_some_and(|pi| pi.backing_field_name.is_some())
                        {
                            let pty = &self.env.classes[cid.0].properties[&p.name].ty;
                            if pty.requires_explicit_init(&self.env.classes, &self.env.enums) {
                                return Err(Diagnostic::new(
                                    "type",
                                    format!(
                                        "auto-property '{}.{}' of type '{}' must have an initializer or be assigned in a constructor",
                                        cname,
                                        p.name,
                                        pty.format(&self.env.classes, &self.env.enums, &self.env.interfaces)
                                    ),
                                    p.span,
                                ));
                            }
                        }
                    }
                }
            }

            if let Some((cid, fid, scope, subst, own_inits, ctor_opt, cname, cspan)) =
                worklist.pending_ctors.pop()
            {
                let checked_ctor = check_ctor_body(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    cid,
                    fid,
                    scope,
                    subst,
                    &own_inits,
                    ctor_opt.as_ref(),
                    &cname,
                    cspan,
                )?;
                typed_funcs_by_id.insert(fid.0, checked_ctor);
                continue;
            }

            if let Some((cid, fid, scope, subst, dtor)) = worklist.pending_dtors.pop() {
                let sig = self.env.functions[fid.0].clone();
                let mut fn_ctx = FnChecker::new(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    scope,
                    subst,
                    Some(MethodOwner::Class(cid)),
                    Some(Type::Void),
                    false,
                    false,
                );
                fn_ctx.init_func_context(fid);
                fn_ctx.declare_local("this".to_string(), Type::Class(cid), true, false, dtor.span)?;
                let mut typed_body = fn_ctx.check_stmt_sequence(&dtor.body)?;
                fn_ctx.finalize_param_immutability(&mut typed_body);
                let captured_locals: Vec<String> =
                    fn_ctx.frames[0].captured_locals.iter().cloned().collect();
                typed_funcs_by_id.insert(
                    fid.0,
                    TypedFunc {
                        id: fid.0 as u16,
                        name: sig.name,
                        param_names: vec!["this".to_string()],
                        param_count: 1,
                        ref_param_indices: Vec::new(),
                        return_ty: Type::Void,
                        returns_this: false,
                        has_receiver: true,
                        is_closure: false,
                        captured_locals,
                        body: typed_body,
                    },
                );
                continue;
            }

            if let Some((fid, owner, scope, subst, m)) = worklist.pending_methods.pop() {
                let Some(body) = &m.body else {
                    continue;
                };
                let sig = self.env.functions[fid.0].clone();
                let mut param_names = Vec::new();
                let mut fn_ctx = FnChecker::new(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    scope,
                    subst,
                    owner,
                    Some(sig.return_ty.clone()),
                    false,
                    false,
                );
                fn_ctx.init_func_context(fid);
                if !sig.is_static {
                    param_names.push("this".to_string());
                    if let Some(MethodOwner::Class(cid)) = owner {
                        fn_ctx.declare_local("this".to_string(), Type::Class(cid), true, false, m.span)?;
                    } else if let Some(MethodOwner::Enum(eid)) = owner {
                        fn_ctx.declare_local("this".to_string(), Type::Enum(eid), true, false, m.span)?;
                    }
                }
                let ref_param_indices =
                    fn_ctx.bind_sig_params(&sig, !sig.is_static, &mut param_names, m.span)?;
                let mut typed_body = fn_ctx.check_stmt_sequence(body)?;
                fn_ctx.finalize_param_immutability(&mut typed_body);
                if sig.return_ty != Type::Void && !stmts_diverge(&typed_body) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("not all code paths return a value in '{}'", sig.name),
                        m.span,
                    ));
                }
                if !stmts_diverge(&typed_body) {
                    fn_ctx.verify_all_out_assigned(m.span)?;
                }
                let captured_locals: Vec<String> =
                    fn_ctx.frames[0].captured_locals.iter().cloned().collect();
                let param_count = param_names.len() as u8;
                typed_funcs_by_id.insert(
                    fid.0,
                    TypedFunc {
                        id: fid.0 as u16,
                        name: sig.name,
                        param_names,
                        param_count,
                        ref_param_indices,
                        return_ty: sig.return_ty,
                        returns_this: false,
                        has_receiver: !sig.is_static,
                        is_closure: false,
                        captured_locals,
                        body: typed_body,
                    },
                );
                continue;
            }

            if let Some(pa) = worklist.pending_prop_accessors.pop() {
                let sig = self.env.functions[pa.fid.0].clone();
                let expected_ret = pa.ret_opt.clone().unwrap_or(Type::Void);
                let mut param_names = Vec::new();
                let mut fn_ctx = FnChecker::new(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    pa.scope,
                    pa.subst,
                    Some(MethodOwner::Class(pa.cid)),
                    Some(expected_ret.clone()),
                    false,
                    false,
                );
                fn_ctx.init_func_context(pa.fid);
                if !pa.is_static {
                    param_names.push("this".to_string());
                    fn_ctx.frames[0].can_mutate_this_struct = pa.is_struct_setter;
                    fn_ctx.declare_local(
                        "this".to_string(),
                        Type::Class(pa.cid),
                        !pa.is_struct_setter,
                        false,
                        pa.prop_span,
                    )?;
                }
                let ref_param_indices =
                    fn_ctx.bind_sig_params(&sig, !pa.is_static, &mut param_names, pa.prop_span)?;
                let mut typed_body = fn_ctx.check_stmt_sequence(&pa.stmts)?;
                fn_ctx.finalize_param_immutability(&mut typed_body);
                if pa.ret_opt.is_some() && expected_ret != Type::Void && !stmts_diverge(&typed_body) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("not all code paths return a value in '{}'", sig.name),
                        pa.prop_span,
                    ));
                }
                let captured_locals: Vec<String> =
                    fn_ctx.frames[0].captured_locals.iter().cloned().collect();
                let param_count = param_names.len() as u8;
                typed_funcs_by_id.insert(
                    pa.fid.0,
                    TypedFunc {
                        id: pa.fid.0 as u16,
                        name: sig.name,
                        param_names,
                        param_count,
                        ref_param_indices,
                        return_ty: sig.return_ty,
                        returns_this: pa.is_struct_setter,
                        has_receiver: !pa.is_static,
                        is_closure: false,
                        captured_locals,
                        body: typed_body,
                    },
                );
                continue;
            }

            if let Some((cid, fid, scope, subst, op_decl)) = worklist.pending_operators.pop() {
                let sig = self.env.functions[fid.0].clone();
                let mut param_names = Vec::with_capacity(sig.params.len());
                let mut fn_ctx = FnChecker::new(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    scope,
                    subst,
                    Some(MethodOwner::Class(cid)),
                    Some(sig.return_ty.clone()),
                    false,
                    false,
                );
                fn_ctx.init_func_context(fid);
                let ref_param_indices =
                    fn_ctx.bind_sig_params(&sig, false, &mut param_names, op_decl.span)?;
                let mut typed_body = fn_ctx.check_stmt_sequence(&op_decl.body)?;
                fn_ctx.finalize_param_immutability(&mut typed_body);
                if sig.return_ty != Type::Void && !stmts_diverge(&typed_body) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("not all code paths return a value in '{}'", sig.name),
                        op_decl.span,
                    ));
                }
                let captured_locals: Vec<String> =
                    fn_ctx.frames[0].captured_locals.iter().cloned().collect();
                typed_funcs_by_id.insert(
                    fid.0,
                    TypedFunc {
                        id: fid.0 as u16,
                        name: sig.name,
                        param_names,
                        param_count: sig.params.len() as u8,
                        ref_param_indices,
                        return_ty: sig.return_ty,
                        returns_this: false,
                        has_receiver: false,
                        is_closure: false,
                        captured_locals,
                        body: typed_body,
                    },
                );
                continue;
            }

            if let Some((cid, fid, scope, subst, key_param, ret_opt, stmts, is_struct_setter, acc_span)) =
                worklist.pending_indexer_accessors.pop()
            {
                let sig = self.env.functions[fid.0].clone();
                let expected_ret = ret_opt.clone().unwrap_or(Type::Void);
                let mut param_names = vec!["this".to_string()];
                let mut fn_ctx = FnChecker::new(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    scope,
                    subst,
                    Some(MethodOwner::Class(cid)),
                    Some(expected_ret.clone()),
                    false,
                    false,
                );
                fn_ctx.init_func_context(fid);
                fn_ctx.frames[0].can_mutate_this_struct = is_struct_setter;
                fn_ctx.declare_local(
                    "this".to_string(),
                    Type::Class(cid),
                    !is_struct_setter,
                    false,
                    acc_span,
                )?;
                let _ = key_param;
                let ref_param_indices =
                    fn_ctx.bind_sig_params(&sig, true, &mut param_names, acc_span)?;
                let mut typed_body = fn_ctx.check_stmt_sequence(&stmts)?;
                fn_ctx.finalize_param_immutability(&mut typed_body);
                if ret_opt.is_some() && expected_ret != Type::Void && !stmts_diverge(&typed_body) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("not all code paths return a value in '{}'", sig.name),
                        acc_span,
                    ));
                }
                let captured_locals: Vec<String> =
                    fn_ctx.frames[0].captured_locals.iter().cloned().collect();
                let param_count = param_names.len() as u8;
                typed_funcs_by_id.insert(
                    fid.0,
                    TypedFunc {
                        id: fid.0 as u16,
                        name: sig.name,
                        param_names,
                        param_count,
                        ref_param_indices,
                        return_ty: sig.return_ty,
                        returns_this: is_struct_setter,
                        has_receiver: true,
                        is_closure: false,
                        captured_locals,
                        body: typed_body,
                    },
                );
                continue;
            }

            if let Some((fid, scope, subst, func)) = worklist.pending_funcs.pop() {
                let sig = self.env.functions[fid.0].clone();
                let mut param_names = Vec::with_capacity(sig.params.len());
                let mut fn_ctx = FnChecker::new(
                    &mut self.env,
                    &mut worklist,
                    &mut typed_funcs_by_id,
                    &mut mono_stack,
                    scope,
                    subst,
                    None,
                    Some(sig.return_ty.clone()),
                    false,
                    false,
                );
                fn_ctx.init_func_context(fid);
                let ref_param_indices =
                    fn_ctx.bind_sig_params(&sig, false, &mut param_names, func.span)?;
                let mut typed_body = fn_ctx.check_stmt_sequence(&func.body)?;
                fn_ctx.finalize_param_immutability(&mut typed_body);
                if sig.return_ty != Type::Void && !stmts_diverge(&typed_body) {
                    return Err(Diagnostic::new(
                        "type",
                        format!("not all code paths return a value in '{}'", sig.name),
                        func.span,
                    ));
                }
                if !stmts_diverge(&typed_body) {
                    fn_ctx.verify_all_out_assigned(func.span)?;
                }
                let captured_locals: Vec<String> =
                    fn_ctx.frames[0].captured_locals.iter().cloned().collect();
                typed_funcs_by_id.insert(
                    fid.0,
                    TypedFunc {
                        id: fid.0 as u16,
                        name: sig.name,
                        param_names,
                        param_count: sig.params.len() as u8,
                        ref_param_indices,
                        return_ty: sig.return_ty,
                        returns_this: false,
                        has_receiver: false,
                        is_closure: false,
                        captured_locals,
                        body: typed_body,
                    },
                );
                continue;
            }

            if !progressed {
                break;
            }
        }

        if !static_init_stmts.is_empty() {
            static_init_stmts.extend(typed_top_level);
            typed_top_level = static_init_stmts;
        }

        for stmt in &mut typed_top_level {
            if let TypedStmt::GlobalDecl {
                slot,
                is_const,
                effectively_immutable,
                ..
            } = stmt
            {
                let g = &self.env.globals[*slot as usize];
                *effectively_immutable = *is_const || !g.mutated;
            }
        }

        let mut entry_func = None;
        if !repl_mode && user_top_level_empty {
            let main_id_opt = if let Some(ids) = self.env.func_map.get("Main") {
                if ids.len() > 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "multiple 'Main' entry points found",
                        Span::default(),
                    ));
                }
                ids.first().copied()
            } else {
                let namespaced: Vec<FuncId> = self
                    .env
                    .func_map
                    .iter()
                    .filter(|(k, _)| k.ends_with(".Main"))
                    .flat_map(|(_, v)| v.iter().copied())
                    .collect();
                if namespaced.len() > 1 {
                    return Err(Diagnostic::new(
                        "type",
                        "multiple 'Main' entry points found across namespaces",
                        Span::default(),
                    ));
                }
                namespaced.first().copied()
            };
            if let Some(main_id) = main_id_opt {
                let sig = &self.env.functions[main_id.0];
                if !sig.params.is_empty() {
                    return Err(Diagnostic::new(
                        "type",
                        "'Main' entry point must take 0 parameters",
                        Span::default(),
                    ));
                }
                if sig.return_ty != Type::Void && sig.return_ty != Type::Int {
                    return Err(Diagnostic::new(
                        "type",
                        "'Main' entry point must return 'void' or 'int'",
                        Span::default(),
                    ));
                }
                entry_func = Some(main_id.0 as u16);
            }
        }

        let new_classes = self.env.classes[start_class..]
            .iter()
            .map(|c| {
                let mut iface_tables: Vec<(u16, Vec<u16>)> = c
                    .iface_tables
                    .iter()
                    .map(|(iid, fids)| {
                        (
                            iid.0 as u16,
                            fids.iter()
                                .map(|f| f.map(|id| id.0 as u16).unwrap_or(u16::MAX))
                                .collect(),
                        )
                    })
                    .collect();
                iface_tables.sort_by_key(|(id, _)| *id);

                let mut dtor_chain = Vec::new();
                let mut cur = Some(c.id);
                while let Some(id) = cur {
                    if let Some(dfid) = self.env.classes[id.0].dtor {
                        dtor_chain.push(dfid.0 as u16);
                    }
                    cur = self.env.classes[id.0].base_class;
                }

                TypedClass {
                    id: c.id.0 as u16,
                    name: c.name.clone(),
                    kind: c.kind,
                    layout: c.layout.clone(),
                    field_names: c.fields.iter().map(|f| f.name.clone()).collect(),
                    field_types: c.fields.iter().map(|f| f.ty.clone()).collect(),
                    field_is_weak: c.fields.iter().map(|f| f.is_weak).collect(),
                    dtor_chain,
                    ancestors: self.env.ancestors_of(c.id),
                    vtable: c
                        .vtable
                        .iter()
                        .map(|f| f.map(|id| id.0 as u16).unwrap_or(u16::MAX))
                        .collect(),
                    iface_tables,
                }
            })
            .collect();

        let new_enums = self.env.enums[start_enum..]
            .iter()
            .map(|e| {
                let mut iface_tables: Vec<(u16, Vec<u16>)> = e
                    .iface_tables
                    .iter()
                    .map(|(iid, fids)| (iid.0 as u16, fids.iter().map(|id| id.0 as u16).collect()))
                    .collect();
                iface_tables.sort_by_key(|(id, _)| *id);

                TypedEnum {
                    id: e.id.0 as u16,
                    name: e.name.clone(),
                    underlying: e.underlying,
                    is_flags: e.is_flags,
                    variant_values: e.variant_values.clone(),
                    variant_names: e.variants.iter().map(|v| v.name.clone()).collect(),
                    iface_tables,
                }
            })
            .collect();

        let mut new_functions = Vec::with_capacity(self.env.functions.len() - start_func);
        for fid in start_func..self.env.functions.len() {
            new_functions.push(typed_funcs_by_id.remove(&fid).expect("checked func"));
        }

        let all_struct_class_ids: Vec<u16> = self
            .env
            .classes
            .iter()
            .filter(|c| c.kind != ClassKind::Class)
            .map(|c| c.id.0 as u16)
            .collect();

        Ok(TypedProgram {
            classes: new_classes,
            enums: new_enums,
            all_struct_class_ids,
            functions: new_functions,
            total_globals: self.env.globals.len(),
            global_names: self.env.globals.iter().map(|g| g.name.clone()).collect(),
            top_level: typed_top_level,
            top_level_captured_locals,
            entry_func,
            exception_class_id: EXCEPTION_CLASS_ID.0 as u16,
            permission_denied_class_id: PERMISSION_DENIED_CLASS_ID.0 as u16,
            ffi_exception_class_id: FFI_EXCEPTION_CLASS_ID.0 as u16,
            externs: self.env.externs.clone(),
            variadic_sigs: self.env.variadic_sigs.clone(),
            callback_sigs: self.env.callback_sigs.clone(),
        })
    }

    pub(super) fn ensure_type_name_free(&self, cname: &str, span: Span) -> Result<(), Diagnostic> {
        if self.env.class_map.contains_key(cname)
            || self.env.enum_map.contains_key(cname)
            || self.env.interface_map.contains_key(cname)
            || self.env.func_map.contains_key(cname)
            || self.env.generic_classes.contains_key(cname)
            || self.env.generic_structs.contains_key(cname)
            || self.env.generic_enums.contains_key(cname)
            || self.env.generic_interfaces.contains_key(cname)
            || self.env.generic_funcs.contains_key(cname)
            || is_reserved_namespace(cname)
        {
            return Err(Diagnostic::new(
                "type",
                format!("duplicate or reserved type name '{}'", cname),
                span,
            ));
        }
        Ok(())
    }

    pub(super) fn has_struct_value_cycle(&self, cid: ClassId, visiting: &mut HashSet<ClassId>) -> bool {
        has_struct_value_cycle_in(&self.env.classes, cid, visiting)
    }
}

pub(super) fn has_struct_value_cycle_in(
    classes: &[ClassInfo],
    cid: ClassId,
    visiting: &mut HashSet<ClassId>,
) -> bool {
    if !visiting.insert(cid) {
        return true;
    }
    for f in &classes[cid.0].fields {
        if let Type::Class(fcid) = f.ty {
            if classes[fcid.0].kind != ClassKind::Class
                && has_struct_value_cycle_in(classes, fcid, visiting)
            {
                return true;
            }
        }
    }
    visiting.remove(&cid);
    false
}

pub(super) fn align_up(offset: u32, align: u32) -> u32 {
    if align <= 1 {
        return offset;
    }
    (offset + align - 1) & !(align - 1)
}

pub(super) fn validate_blittable_type(
    classes: &[ClassInfo],
    enums: &[EnumInfo],
    interfaces: &[InterfaceInfo],
    ty: &Type,
    span: Span,
) -> Result<(u32, u32), Diagnostic> {
    if let Some(nk) = ty.num_kind() {
        return Ok((nk.byte_size(), nk.align()));
    }
    match ty {
        Type::Bool => Ok((1, 1)),
        Type::Enum(eid) if enums.get(eid.0).is_some_and(|e| e.underlying.is_some()) => {
            let nk = enums[eid.0].underlying.unwrap();
            Ok((nk.byte_size(), nk.align()))
        }
        Type::Class(cid) if classes[cid.0].kind != ClassKind::Class => {
            if let Some(info) = &classes[cid.0].layout {
                if info.kind != StructLayoutKind::Auto {
                    return Ok((info.size, info.align));
                }
            }
            Err(Diagnostic::new(
                "type",
                format!(
                    "struct/record '{}' must be marked with [Layout(C)] or [Layout(Packed)] to be blittable",
                    classes[cid.0].name
                ),
                span,
            ))
        }
        other => Err(Diagnostic::new(
            "type",
            format!(
                "type '{}' is not blittable (must be primitive numeric, numeric enum, bool, or [Layout(C)]/[Layout(Packed)] struct)",
                other.format(classes, enums, interfaces)
            ),
            span,
        )),
    }
}

pub(super) fn finalize_pending_layouts(
    env: &mut TypeEnv,
    worklist: &mut MonoWorklist,
) -> Result<(), Diagnostic> {
    let mut pending = std::mem::take(&mut worklist.pending_layouts);
    let mut keys: Vec<ClassId> = pending.keys().copied().collect();
    keys.sort_by_key(|c| c.0);
    let mut visiting = HashSet::new();
    for cid in keys {
        if pending.contains_key(&cid) {
            resolve_single_layout(env, &mut pending, cid, &mut visiting)?;
        }
    }
    Ok(())
}

pub(super) fn resolve_single_layout(
    env: &mut TypeEnv,
    pending: &mut HashMap<ClassId, (Vec<Attribute>, Span)>,
    cid: ClassId,
    visiting: &mut HashSet<ClassId>,
) -> Result<(), Diagnostic> {
    let Some((attrs, decl_span)) = pending.remove(&cid) else {
        return Ok(());
    };
    let cls_name = env.classes[cid.0].name.clone();
    let cls_kind = env.classes[cid.0].kind;

    let mut layout_kind: Option<StructLayoutKind> = None;
    for attr in &attrs {
        if attr.name == "Layout" {
            if layout_kind.is_some() {
                return Err(Diagnostic::new(
                    "type",
                    format!("duplicate [Layout] attribute on '{}'", cls_name),
                    attr.span,
                ));
            }
            if cls_kind == ClassKind::Class {
                return Err(Diagnostic::new(
                    "type",
                    format!("[Layout(...)] is only allowed on 'struct' or 'record', not class '{}'", cls_name),
                    attr.span,
                ));
            }
            if attr.args.len() != 1 {
                return Err(Diagnostic::new(
                    "type",
                    "[Layout] requires 1 argument: 'C', 'Packed', or 'Auto'",
                    attr.span,
                ));
            }
            let k = match attr.args[0].as_str() {
                "C" => StructLayoutKind::C,
                "Packed" => StructLayoutKind::Packed,
                "Auto" => StructLayoutKind::Auto,
                other => {
                    return Err(Diagnostic::new(
                        "type",
                        format!("unknown [Layout({})] mode; expected 'C', 'Packed', or 'Auto'", other),
                        attr.span,
                    ));
                }
            };
            layout_kind = Some(k);
        } else {
            return Err(Diagnostic::new(
                "type",
                format!("unknown attribute '[{}]'", attr.name),
                attr.span,
            ));
        }
    }

    if !visiting.insert(cid) {
        return Err(Diagnostic::new(
            "type",
            format!(
                "struct/record '{}' cannot directly or indirectly contain itself by value",
                cls_name
            ),
            decl_span,
        ));
    }

    if cls_kind != ClassKind::Class {
        let mut cycle_vis = HashSet::new();
        if has_struct_value_cycle_in(&env.classes, cid, &mut cycle_vis) {
            visiting.remove(&cid);
            return Err(Diagnostic::new(
                "type",
                format!(
                    "struct/record '{}' cannot directly or indirectly contain itself by value",
                    cls_name
                ),
                decl_span,
            ));
        }
    }

    let res = match layout_kind {
        None | Some(StructLayoutKind::Auto) => Ok(None),
        Some(lk) => {
            let fields = env.classes[cid.0].fields.clone();
            if fields.is_empty() {
                visiting.remove(&cid);
                return Err(Diagnostic::new(
                    "type",
                    format!("[Layout] struct '{}' must define at least one field", cls_name),
                    decl_span,
                ));
            }
            let mut offset = 0u32;
            let mut max_align = 1u32;
            let mut field_offsets = Vec::with_capacity(fields.len());
            for f in &fields {
                if let Type::Class(fcid) = f.ty {
                    if pending.contains_key(&fcid) {
                        resolve_single_layout(env, pending, fcid, visiting)?;
                    }
                }
                let (f_size, f_align) =
                    validate_blittable_type(&env.classes, &env.enums, &env.interfaces, &f.ty, decl_span)?;
                let f_off = if lk == StructLayoutKind::Packed {
                    offset
                } else {
                    align_up(offset, f_align)
                };
                if lk != StructLayoutKind::Packed {
                    max_align = max_align.max(f_align);
                }
                offset = f_off + f_size;
                field_offsets.push(f_off);
            }
            let (total_size, total_align) = if lk == StructLayoutKind::Packed {
                (offset, 1)
            } else {
                let a = max_align.max(1);
                (align_up(offset, a), a)
            };
            Ok(Some(StructLayoutInfo {
                kind: lk,
                size: total_size,
                align: total_align,
                field_offsets,
            }))
        }
    };

    visiting.remove(&cid);
    env.classes[cid.0].layout = res?;
    Ok(())
}

