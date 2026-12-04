use std::collections::{HashMap, HashSet, VecDeque};

use crate::ast::*;
use crate::hir::*;
use crate::span::{Diagnostic, Span};
use crate::token::{FloatSuffix, IntSuffix};
use crate::types::*;


mod builtins;
mod calls;
mod driver;
mod expr;
mod ffi;
mod fn_ctx;
mod generics;
mod members;
mod ops;
mod resolve;
mod stmt;
use ffi::PendingExternDecl;
use resolve::empty_class_info;
pub(super) const EXCEPTION_CLASS_ID: ClassId = ClassId(0);
pub(super) const EXCEPTION_CTOR_ID: FuncId = FuncId(0);
pub(super) const PERMISSION_DENIED_CLASS_ID: ClassId = ClassId(1);
pub(super) const PERMISSION_DENIED_CTOR_ID: FuncId = FuncId(1);
pub(super) const FFI_EXCEPTION_CLASS_ID: ClassId = ClassId(2);
pub(super) const FFI_EXCEPTION_CTOR_ID: FuncId = FuncId(2);
pub(super) const IDISPOSABLE_INTERFACE_ID: InterfaceId = InterfaceId(0);
pub(super) const MAX_MONO_DEPTH: usize = 64;

pub fn check_program(program: &Program) -> Result<TypedProgram, Diagnostic> {
    let mut checker = Box::new(TypeChecker::new());
    checker.check_modules(std::slice::from_ref(program), false)
}

pub fn check_programs(units: &[Program]) -> Result<TypedProgram, Diagnostic> {
    let mut checker = Box::new(TypeChecker::new());
    checker.check_modules(units, false)
}

#[derive(Debug, Clone)]
pub struct TypeEnv {
    pub classes: Vec<ClassInfo>,
    pub class_map: HashMap<String, ClassId>,
    pub enums: Vec<EnumInfo>,
    pub enum_map: HashMap<String, EnumId>,
    pub interfaces: Vec<InterfaceInfo>,
    pub interface_map: HashMap<String, InterfaceId>,
    pub functions: Vec<FuncSig>,
    pub func_map: HashMap<String, Vec<FuncId>>,
    pub func_scopes: HashMap<FuncId, NameScope>,
    pub func_defaults: HashMap<FuncId, Vec<Option<TypedExpr>>>,
    pub iface_defaults: HashMap<(InterfaceId, usize), Vec<Option<TypedExpr>>>,
    pub ctor_this_target: HashMap<FuncId, FuncId>,
    pub globals: Vec<GlobalInfo>,
    pub global_map: HashMap<String, GlobalId>,
    pub namespaces: HashSet<String>,

    pub generic_classes: HashMap<String, GenericClassTemplate>,
    pub generic_structs: HashMap<String, GenericStructTemplate>,
    pub generic_enums: HashMap<String, GenericEnumTemplate>,
    pub generic_interfaces: HashMap<String, GenericInterfaceTemplate>,
    pub generic_funcs: HashMap<String, GenericFuncTemplate>,

    pub inst_classes: HashMap<(String, Vec<Type>), ClassId>,
    pub class_origin: HashMap<ClassId, (String, Vec<Type>)>,
    pub inst_enums: HashMap<(String, Vec<Type>), EnumId>,
    pub enum_origin: HashMap<EnumId, (String, Vec<Type>)>,
    pub inst_interfaces: HashMap<(String, Vec<Type>), InterfaceId>,
    pub iface_origin: HashMap<InterfaceId, (String, Vec<Type>)>,
    pub inst_funcs: HashMap<(String, Vec<Type>), FuncId>,
    pub inst_methods: HashMap<(MethodOwner, String, Vec<Type>), FuncId>,
    pub fn_value_wrappers: HashMap<FuncId, FuncId>,
    pub tuple_classes: HashMap<Vec<Type>, ClassId>,
    pub func_new_params: HashMap<FuncId, HashSet<String>>,
    pub owner_new_params: HashMap<MethodOwner, HashSet<String>>,

    pub externs: Vec<ExternMeta>,
    pub variadic_sigs: Vec<VariadicCallSig>,
    pub callback_sigs: Vec<FfiCallbackSig>,

    pub builtins_emitted: bool,
}

impl Default for TypeEnv {
    #[inline(never)]
    fn default() -> Self {
        let mut field_map = HashMap::new();
        field_map.insert("Message".to_string(), 0);
        let exc_class = ClassInfo {
            id: EXCEPTION_CLASS_ID,
            name: "Exception".to_string(),
            kind: ClassKind::Class,
            is_abstract: false,
            base_class: None,
            interfaces: Vec::new(),
            layout: None,
            fields: vec![FieldInfo {
                name: "Message".to_string(),
                ty: Type::String,
                visibility: Visibility::Public,
                is_const: true,
                is_weak: false,
                owner_class: EXCEPTION_CLASS_ID,
                index: 0,
            }],
            field_map,
            static_fields: Vec::new(),
            static_field_map: HashMap::new(),
            properties: HashMap::new(),
            ctors: vec![EXCEPTION_CTOR_ID],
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
        };
        let exc_ctor = FuncSig {
            id: EXCEPTION_CTOR_ID,
            name: "Exception::.ctor".to_string(),
            visibility: Visibility::Public,
            is_static: false,
            owner: Some(MethodOwner::Class(EXCEPTION_CLASS_ID)),
            params: vec![ParamInfo {
                name: "message".to_string(),
                ty: Type::String,
                has_default: false,
                is_params: false,
                pass_mode: ParamPassMode::Value,
            }],
            return_ty: Type::Void,
            extern_id: None,
            is_variadic: false,
        };

        let mut perm_field_map = HashMap::new();
        perm_field_map.insert("Message".to_string(), 0);
        perm_field_map.insert("Permission".to_string(), 1);
        let perm_class = ClassInfo {
            id: PERMISSION_DENIED_CLASS_ID,
            name: "PermissionDeniedException".to_string(),
            kind: ClassKind::Class,
            is_abstract: false,
            base_class: Some(EXCEPTION_CLASS_ID),
            interfaces: Vec::new(),
            layout: None,
            fields: vec![
                FieldInfo {
                    name: "Message".to_string(),
                    ty: Type::String,
                    visibility: Visibility::Public,
                    is_const: true,
                    is_weak: false,
                    owner_class: EXCEPTION_CLASS_ID,
                    index: 0,
                },
                FieldInfo {
                    name: "Permission".to_string(),
                    ty: Type::String,
                    visibility: Visibility::Public,
                    is_const: true,
                    is_weak: false,
                    owner_class: PERMISSION_DENIED_CLASS_ID,
                    index: 1,
                },
            ],
            field_map: perm_field_map,
            static_fields: Vec::new(),
            static_field_map: HashMap::new(),
            properties: HashMap::new(),
            ctors: vec![PERMISSION_DENIED_CTOR_ID],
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
        };
        let perm_ctor = FuncSig {
            id: PERMISSION_DENIED_CTOR_ID,
            name: "PermissionDeniedException::.ctor".to_string(),
            visibility: Visibility::Public,
            is_static: false,
            owner: Some(MethodOwner::Class(PERMISSION_DENIED_CLASS_ID)),
            params: vec![
                ParamInfo {
                    name: "permission".to_string(),
                    ty: Type::String,
                    has_default: false,
                    is_params: false,
                    pass_mode: ParamPassMode::Value,
                },
                ParamInfo {
                    name: "message".to_string(),
                    ty: Type::String,
                    has_default: false,
                    is_params: false,
                    pass_mode: ParamPassMode::Value,
                },
            ],
            return_ty: Type::Void,
            extern_id: None,
            is_variadic: false,
        };

        let mut ffi_field_map = HashMap::new();
        ffi_field_map.insert("Message".to_string(), 0);
        let ffi_class = ClassInfo {
            id: FFI_EXCEPTION_CLASS_ID,
            name: "FfiException".to_string(),
            kind: ClassKind::Class,
            is_abstract: false,
            base_class: Some(EXCEPTION_CLASS_ID),
            interfaces: Vec::new(),
            layout: None,
            fields: vec![FieldInfo {
                name: "Message".to_string(),
                ty: Type::String,
                visibility: Visibility::Public,
                is_const: true,
                is_weak: false,
                owner_class: EXCEPTION_CLASS_ID,
                index: 0,
            }],
            field_map: ffi_field_map,
            static_fields: Vec::new(),
            static_field_map: HashMap::new(),
            properties: HashMap::new(),
            ctors: vec![FFI_EXCEPTION_CTOR_ID],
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
        };
        let ffi_ctor = FuncSig {
            id: FFI_EXCEPTION_CTOR_ID,
            name: "FfiException::.ctor".to_string(),
            visibility: Visibility::Public,
            is_static: false,
            owner: Some(MethodOwner::Class(FFI_EXCEPTION_CLASS_ID)),
            params: vec![ParamInfo {
                name: "message".to_string(),
                ty: Type::String,
                has_default: false,
                is_params: false,
                pass_mode: ParamPassMode::Value,
            }],
            return_ty: Type::Void,
            extern_id: None,
            is_variadic: false,
        };

        let mut class_map = HashMap::new();
        class_map.insert("Exception".to_string(), EXCEPTION_CLASS_ID);
        class_map.insert(
            "PermissionDeniedException".to_string(),
            PERMISSION_DENIED_CLASS_ID,
        );
        class_map.insert("FfiException".to_string(), FFI_EXCEPTION_CLASS_ID);

        let mut disp_mmap = HashMap::new();
        disp_mmap.insert("Dispose".to_string(), vec![0]);
        let disposable_iface = InterfaceInfo {
            id: IDISPOSABLE_INTERFACE_ID,
            name: "IDisposable".to_string(),
            properties: HashMap::new(),
            methods: vec![InterfaceMethodSig {
                name: "Dispose".to_string(),
                params: Vec::new(),
                return_ty: Type::Void,
                index: 0,
            }],
            method_map: disp_mmap,
        };
        let mut interface_map = HashMap::new();
        interface_map.insert("IDisposable".to_string(), IDISPOSABLE_INTERFACE_ID);

        Self {
            classes: vec![exc_class, perm_class, ffi_class],
            class_map,
            enums: Vec::new(),
            enum_map: HashMap::new(),
            interfaces: vec![disposable_iface],
            interface_map,
            functions: vec![exc_ctor, perm_ctor, ffi_ctor],
            func_map: HashMap::new(),
            func_scopes: HashMap::new(),
            func_defaults: HashMap::new(),
            iface_defaults: HashMap::new(),
            ctor_this_target: HashMap::new(),
            globals: Vec::new(),
            global_map: HashMap::new(),
            namespaces: HashSet::new(),
            generic_classes: HashMap::new(),
            generic_structs: HashMap::new(),
            generic_enums: HashMap::new(),
            generic_interfaces: HashMap::new(),
            generic_funcs: HashMap::new(),
            inst_classes: HashMap::new(),
            class_origin: HashMap::new(),
            inst_enums: HashMap::new(),
            enum_origin: HashMap::new(),
            inst_interfaces: HashMap::new(),
            iface_origin: HashMap::new(),
            inst_funcs: HashMap::new(),
            inst_methods: HashMap::new(),
            fn_value_wrappers: HashMap::new(),
            tuple_classes: HashMap::new(),
            func_new_params: HashMap::new(),
            owner_new_params: HashMap::new(),
            externs: Vec::new(),
            variadic_sigs: Vec::new(),
            callback_sigs: Vec::new(),
            builtins_emitted: false,
        }
    }
}

impl TypeEnv {
    pub fn intern_tuple_class(&mut self, elem_types: &[Type]) -> ClassId {
        if let Some(&cid) = self.tuple_classes.get(elem_types) {
            return cid;
        }
        let cid = ClassId(self.classes.len());
        let elems_str: Vec<String> = elem_types
            .iter()
            .map(|t| t.format(&self.classes, &self.enums, &self.interfaces))
            .collect();
        let name = format!("({})", elems_str.join(", "));
        let mut fields = Vec::with_capacity(elem_types.len());
        let mut field_map = HashMap::with_capacity(elem_types.len());
        for (i, ety) in elem_types.iter().enumerate() {
            let fname = format!("Item{}", i + 1);
            field_map.insert(fname.clone(), i);
            fields.push(FieldInfo {
                name: fname,
                ty: ety.clone(),
                visibility: Visibility::Public,
                is_const: false,
                is_weak: false,
                owner_class: cid,
                index: i,
            });
        }
        let mut info = empty_class_info(cid, name, ClassKind::Tuple, false);
        info.fields = fields;
        info.field_map = field_map;
        self.classes.push(info);
        self.tuple_classes.insert(elem_types.to_vec(), cid);
        cid
    }

    pub fn type_has_parameterless_new(&self, ty: &Type) -> bool {
        if ty.is_numeric() || matches!(ty, Type::Bool) {
            return true;
        }
        match ty {
            Type::Enum(eid) => self.enums.get(eid.0).is_some_and(|e| e.underlying.is_some()),
            Type::Tuple(_) => !ty.requires_explicit_init(&self.classes, &self.enums),
            Type::SpanView { .. } => true,
            Type::Class(cid) => {
                let cls = &self.classes[cid.0];
                if cls.is_abstract {
                    return false;
                }
                let has_zero_arg_ctor = cls.ctors.iter().any(|&fid| {
                    let sig = &self.functions[fid.0];
                    sig.visibility == Visibility::Public
                        && sig.params.iter().all(|p| p.has_default || p.is_params)
                });
                if has_zero_arg_ctor {
                    return true;
                }
                if cls.kind != ClassKind::Class {
                    return (cls.ctors.is_empty() || cls.kind == ClassKind::Struct)
                        && !ty.requires_explicit_init(&self.classes, &self.enums);
                }
                cls.ctors.is_empty()
                    && !cls
                        .fields
                        .iter()
                        .any(|f| f.ty.requires_explicit_init(&self.classes, &self.enums))
            }
            _ => false,
        }
    }
    pub fn is_subclass_of(&self, sub: ClassId, ancestor: ClassId) -> bool {
        let mut cur = Some(sub);
        while let Some(id) = cur {
            if id == ancestor {
                return true;
            }
            cur = self.classes[id.0].base_class;
        }
        false
    }

    pub fn ancestors_of(&self, cid: ClassId) -> Vec<u16> {
        let mut out = Vec::new();
        let mut cur = Some(cid);
        while let Some(id) = cur {
            out.push(id.0 as u16);
            cur = self.classes[id.0].base_class;
        }
        out
    }

    pub fn implements_interface(&self, ty: &Type, iid: InterfaceId) -> bool {
        match ty {
            Type::Class(cid) => self.classes[cid.0].interfaces.contains(&iid),
            Type::Enum(eid) => self.enums[eid.0].interfaces.contains(&iid),
            Type::FfiCallback => iid == IDISPOSABLE_INTERFACE_ID,
            _ => false,
        }
    }

    pub fn is_assignable_subtype(&self, from: &Type, to: &Type) -> bool {
        if from == to {
            return true;
        }
        match (from, to) {
            (Type::Class(sub), Type::Class(anc)) => self.is_subclass_of(*sub, *anc),
            (Type::Class(_), Type::Interface(iid))
            | (Type::Enum(_), Type::Interface(iid))
            | (Type::FfiCallback, Type::Interface(iid)) => self.implements_interface(from, *iid),
            (Type::Weak(a), Type::Weak(b)) => self.is_assignable_subtype(a, b),
            (
                Type::SpanView {
                    elem: a,
                    readonly: false,
                },
                Type::SpanView {
                    elem: b,
                    readonly: true,
                },
            ) => a == b,
            _ => false,
        }
    }
}

#[derive(Clone)]
pub(super) struct TypeDeclView {
    pub(super) cid: ClassId,
    pub(super) attrs: Vec<Attribute>,
    pub(super) name: String,
    pub(super) kind: ClassKind,
    pub(super) is_abstract: bool,
    pub(super) bases: Vec<(TypeExpr, Span)>,
    pub(super) fields: Vec<FieldDecl>,
    pub(super) properties: Vec<PropertyDecl>,
    pub(super) constructors: Vec<CtorDecl>,
    pub(super) destructor: Option<DtorDecl>,
    pub(super) methods: Vec<MethodDecl>,
    pub(super) operators: Vec<OperatorDecl>,
    pub(super) indexer: Option<IndexerDecl>,
    pub(super) scope: NameScope,
    pub(super) span: Span,
}

#[derive(Clone, Copy)]
pub(super) enum PendingDefaultTarget {
    Func(FuncId),
    Interface(InterfaceId, usize),
}

#[derive(Clone)]
pub(super) struct PendingParamDefault {
    pub(super) target: PendingDefaultTarget,
    pub(super) owner: Option<MethodOwner>,
    pub(super) scope: NameScope,
    pub(super) subst: HashMap<String, Type>,
    pub(super) raw_defaults: Vec<Option<Expr>>,
}

#[derive(Clone)]
pub(super) struct PendingStaticInit {
    pub(super) global_id: GlobalId,
    pub(super) ty: Type,
    pub(super) is_const: bool,
    pub(super) is_weak: bool,
    pub(super) owner_cid: ClassId,
    pub(super) scope: NameScope,
    pub(super) subst: HashMap<String, Type>,
    pub(super) init: Option<Expr>,
    pub(super) span: Span,
}

#[derive(Clone)]
pub(super) struct PendingPropAccessor {
    pub(super) cid: ClassId,
    pub(super) fid: FuncId,
    pub(super) scope: NameScope,
    pub(super) subst: HashMap<String, Type>,
    pub(super) ret_opt: Option<Type>,
    pub(super) stmts: Vec<Stmt>,
    pub(super) is_static: bool,
    pub(super) is_struct_setter: bool,
    pub(super) prop_span: Span,
}

#[derive(Default)]
pub(super) struct MonoWorklist {
    pub(super) pending_ctors: Vec<(
        ClassId,
        FuncId,
        NameScope,
        HashMap<String, Type>,
        Vec<(usize, Option<Expr>, Span)>,
        Option<CtorDecl>,
        String,
        Span,
    )>,
    pub(super) pending_dtors: Vec<(
        ClassId,
        FuncId,
        NameScope,
        HashMap<String, Type>,
        DtorDecl,
    )>,
    pub(super) pending_methods: Vec<(
        FuncId,
        Option<MethodOwner>,
        NameScope,
        HashMap<String, Type>,
        MethodDecl,
    )>,
    pub(super) pending_prop_accessors: Vec<PendingPropAccessor>,
    pub(super) pending_operators: Vec<(
        ClassId,
        FuncId,
        NameScope,
        HashMap<String, Type>,
        OperatorDecl,
    )>,
    pub(super) pending_indexer_accessors: Vec<(
        ClassId,
        FuncId,
        NameScope,
        HashMap<String, Type>,
        Param,
        Option<Type>,
        Vec<Stmt>,
        bool,
        Span,
    )>,
    pub(super) pending_defaults: Vec<PendingParamDefault>,
    pub(super) pending_static_inits: VecDeque<PendingStaticInit>,
    pub(super) pending_layouts: HashMap<ClassId, (Vec<Attribute>, Span)>,
    pub(super) pending_funcs: Vec<(FuncId, NameScope, HashMap<String, Type>, FuncDecl)>,
    pub(in crate::typechecker) pending_externs: Vec<PendingExternDecl>,
    pub(super) pending_abstract_stubs: Vec<FuncId>,
    pub(super) pending_struct_checks: Vec<(ClassId, String, Vec<FieldDecl>, Vec<PropertyDecl>, bool, Span)>,
}

pub(super) enum ResolvedTypeTarget {
    Concrete(Type),
    GenericClass(String),
    GenericStruct(String),
    GenericEnum(String),
    GenericInterface(String),
}

pub(super) enum ResolvedFuncTarget {
    Concrete(Vec<FuncId>),
    Generic(String),
}

pub struct TypeChecker {
    pub(super) env: TypeEnv,
}

impl Default for TypeChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl TypeChecker {
    pub fn new() -> Self {
        Self {
            env: TypeEnv::default(),
        }
    }

    pub fn env(&self) -> &TypeEnv {
        &self.env
    }

    pub fn snapshot(&self) -> TypeEnv {
        self.env.clone()
    }

    pub fn restore(&mut self, env: TypeEnv) {
        self.env = env;
    }

    pub fn check_repl(&mut self, program: &Program) -> Result<TypedProgram, Diagnostic> {
        let snapshot = self.env.clone();
        match self.check_modules(std::slice::from_ref(program), true) {
            Ok(typed) => Ok(typed),
            Err(err) => {
                self.env = snapshot;
                Err(err)
            }
        }
    }

}
