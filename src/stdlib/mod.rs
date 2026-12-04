use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::OnceLock;

use crate::heap::ObjId;
use crate::permissions::Permission;
use crate::types::NumKind;
use crate::vm::{RuntimeError, Vm};

pub mod bytes;
pub mod collections;
pub mod concurrency;
pub mod console;
pub mod env;
pub mod ffi;
pub mod io;
pub mod json;
pub mod math;
pub mod memory;
pub mod parse;
pub mod process;
pub mod span;
pub mod string;
pub mod time_random;

pub type StdFnHandler = fn(&mut Vm, usize) -> Result<(), RuntimeError>;

pub trait HostResource: fmt::Debug {
    fn type_name(&self) -> &'static str;
    fn is_disposed(&self) -> bool;
    fn dispose(&mut self);
    fn visit_children(&self, _visitor: &mut dyn FnMut(ObjId)) {}
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

#[derive(Clone, Copy)]
pub struct StdFnSpec {
    pub symbol: &'static str,
    pub display_name: &'static str,
    pub arity: u8,
    pub permission: Option<Permission>,
    pub handler: StdFnHandler,
}

impl fmt::Debug for StdFnSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StdFnSpec")
            .field("symbol", &self.symbol)
            .field("display_name", &self.display_name)
            .field("arity", &self.arity)
            .field("permission", &self.permission)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdTypeRef {
    Void,
    Bool,
    String,
    Num(NumKind),
    ByteArray,
    StringArray,
    IntArray,
    DoubleArray,
    Json,
    ReadOnlyByteSpan,
    NullableString,
    NullableJson,
    VoidTask,
    Resource(&'static str),
    Class(&'static str),
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StdDefaultVal {
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(&'static str),
    Null,
}

#[derive(Debug, Clone, Copy)]
pub struct StdParamSpec {
    pub name: &'static str,
    pub ty: StdTypeRef,
    pub default: Option<StdDefaultVal>,
}

impl StdParamSpec {
    pub const fn new(name: &'static str, ty: StdTypeRef) -> Self {
        Self {
            name,
            ty,
            default: None,
        }
    }

    pub const fn with_default(name: &'static str, ty: StdTypeRef, default: StdDefaultVal) -> Self {
        Self {
            name,
            ty,
            default: Some(default),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StdMethodSig {
    pub namespace: &'static str,
    pub method: &'static str,
    pub params: &'static [StdParamSpec],
    pub ret: StdTypeRef,
    pub symbol: &'static str,
}

pub trait StdModule: Sync {
    fn name(&self) -> &'static str;
    fn namespaces(&self) -> &'static [&'static str] {
        &[]
    }
    fn functions(&self) -> &'static [StdFnSpec];
    fn static_methods(&self) -> &'static [StdMethodSig] {
        &[]
    }
    fn instance_methods(&self) -> &'static [StdMethodSig] {
        &[]
    }
    fn embedded_crust_source(&self) -> Option<&'static str> {
        None
    }
}

pub struct StdRegistry {
    modules: Vec<&'static dyn StdModule>,
    functions: Vec<StdFnSpec>,
    by_symbol: HashMap<&'static str, usize>,
    static_by_ns: HashMap<&'static str, HashMap<&'static str, Vec<StdMethodSig>>>,
    reserved_namespaces: HashSet<&'static str>,
}

impl StdRegistry {
    pub fn new(modules: Vec<&'static dyn StdModule>) -> Self {
        let mut functions = Vec::new();
        let mut by_symbol = HashMap::new();
        let mut static_by_ns: HashMap<&'static str, HashMap<&'static str, Vec<StdMethodSig>>> =
            HashMap::new();
        let mut reserved_namespaces = HashSet::new();

        for &module in &modules {
            for &ns in module.namespaces() {
                reserved_namespaces.insert(ns);
            }
            for &spec in module.functions() {
                let idx = functions.len();
                if by_symbol.insert(spec.symbol, idx).is_some() {
                    panic!("duplicate stdlib symbol '{}'", spec.symbol);
                }
                functions.push(spec);
            }
        }

        for &module in &modules {
            for &sig in module.static_methods() {
                assert!(
                    by_symbol.contains_key(sig.symbol),
                    "static method '{}.{}' references unknown stdlib symbol '{}'",
                    sig.namespace,
                    sig.method,
                    sig.symbol
                );
                reserved_namespaces.insert(sig.namespace);
                static_by_ns
                    .entry(sig.namespace)
                    .or_default()
                    .entry(sig.method)
                    .or_default()
                    .push(sig);
            }
        }

        Self {
            modules,
            functions,
            by_symbol,
            static_by_ns,
            reserved_namespaces,
        }
    }

    pub fn lookup(&self, symbol: &str) -> Option<&StdFnSpec> {
        self.by_symbol.get(symbol).map(|&idx| &self.functions[idx])
    }

    pub fn resolve_handler(&self, symbol: &str) -> Result<StdFnHandler, String> {
        self.lookup(symbol)
            .map(|spec| spec.handler)
            .ok_or_else(|| format!("unknown stdlib symbol '{}'", symbol))
    }

    pub fn required_permission(&self, symbol: &str) -> Option<Permission> {
        self.lookup(symbol).and_then(|spec| spec.permission)
    }

    pub fn display_name(&self, symbol: &str) -> Option<&'static str> {
        self.lookup(symbol).map(|spec| spec.display_name)
    }

    pub fn static_overloads(&self, ns: &str, method: &str) -> &[StdMethodSig] {
        self.static_by_ns
            .get(ns)
            .and_then(|m| m.get(method))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn is_reserved_namespace(&self, name: &str) -> bool {
        self.reserved_namespaces.contains(name)
    }

    pub fn all_modules(&self) -> &[&'static dyn StdModule] {
        &self.modules
    }

    pub fn all_functions(&self) -> &[StdFnSpec] {
        &self.functions
    }
}

static GLOBAL_REGISTRY: OnceLock<StdRegistry> = OnceLock::new();

pub fn global_registry() -> &'static StdRegistry {
    GLOBAL_REGISTRY.get_or_init(|| {
        StdRegistry::new(vec![
            &console::MODULE,
            &math::MODULE,
            &parse::MODULE,
            &memory::MODULE,
            &io::MODULE,
            &env::MODULE,
            &process::MODULE,
            &collections::MODULE,
            &string::MODULE,
            &bytes::MODULE,
            &json::MODULE,
            &time_random::MODULE,
            &concurrency::MODULE,
            &span::MODULE,
            &ffi::MODULE,
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashSet;
    use std::rc::Rc;

    use crate::bytecode::{CompiledProgram, FunctionChunk, OpCode};
    use crate::concurrency::export_value;
    use crate::heap::HeapObject;
    use crate::permissions::PermissionManifest;
    use crate::value::Value;

    #[derive(Debug)]
    struct MockResource {
        dispose_calls: Rc<Cell<usize>>,
        disposed: bool,
        child: Option<ObjId>,
    }

    impl HostResource for MockResource {
        fn type_name(&self) -> &'static str {
            "MockResource"
        }

        fn is_disposed(&self) -> bool {
            self.disposed
        }

        fn dispose(&mut self) {
            if !self.disposed {
                self.disposed = true;
                self.dispose_calls.set(self.dispose_calls.get() + 1);
            }
        }

        fn visit_children(&self, visitor: &mut dyn FnMut(ObjId)) {
            if let Some(cid) = self.child {
                visitor(cid);
            }
        }

        fn as_any(&self) -> &dyn Any {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }
    }

    #[test]
    fn registry_symbols_unique_and_permissions_match() {
        let reg = global_registry();
        assert_eq!(reg.all_functions().len(), 219);

        let mut seen = HashSet::new();
        for f in reg.all_functions() {
            assert!(!f.symbol.is_empty());
            assert!(!f.display_name.is_empty());
            assert!(seen.insert(f.symbol), "duplicate symbol {}", f.symbol);
            assert!(reg.lookup(f.symbol).is_some());
            assert!(reg.resolve_handler(f.symbol).is_ok());
        }

        for m in reg.all_modules() {
            for sig in m.static_methods() {
                assert!(reg.lookup(sig.symbol).is_some());
                assert!(!reg.static_overloads(sig.namespace, sig.method).is_empty());
            }
        }

        assert_eq!(reg.required_permission(io::SYM_FILE_READ_TEXT), Some(Permission::FsRead));
        assert_eq!(reg.required_permission(io::SYM_FILE_EXISTS), Some(Permission::FsRead));
        assert_eq!(reg.required_permission(io::SYM_FILE_LIST_DIR), Some(Permission::FsRead));
        assert_eq!(reg.required_permission(io::SYM_FILE_WRITE_TEXT), Some(Permission::FsWrite));
        assert_eq!(reg.required_permission(io::SYM_FILE_APPEND_TEXT), Some(Permission::FsWrite));
        assert_eq!(reg.required_permission(io::SYM_FILE_DELETE), Some(Permission::FsWrite));
        assert_eq!(reg.required_permission(env::SYM_ENV_GET), Some(Permission::EnvRead));
        assert_eq!(reg.required_permission(env::SYM_ENV_CURRENT_DIR), Some(Permission::EnvRead));
        assert_eq!(reg.required_permission(env::SYM_ENV_OS), None);
        assert_eq!(
            reg.required_permission(process::SYM_PROCESS_LIST),
            Some(Permission::ProcessEnumerate)
        );
        assert_eq!(
            reg.required_permission(process::SYM_PROCESS_CURRENT_PID),
            Some(Permission::ProcessEnumerate)
        );
        assert_eq!(
            reg.required_permission(ffi::SYM_MARSHAL_ALLOC),
            Some(Permission::FfiMemory)
        );
        assert_eq!(reg.required_permission(math::SYM_MATH_SQRT), None);
        assert_eq!(reg.required_permission(console::SYM_WRITE_LINE), None);
    }

    #[test]
    fn host_resource_idisposable_arc_drop_cycle_cleanup_and_non_sendable() {
        let mut vm = Vm::new();

        // 1) Non-sendable check + ARC drop automatic dispose()
        let arc_calls = Rc::new(Cell::new(0));
        let r1 = vm.heap.alloc_resource(Box::new(MockResource {
            dispose_calls: arc_calls.clone(),
            disposed: false,
            child: None,
        }));
        let err = export_value(&Value::Resource(r1), &vm.heap).unwrap_err();
        assert!(err.contains("non-sendable"), "unexpected err: {}", err);
        assert_eq!(arc_calls.get(), 0);
        vm.release_value(Value::Resource(r1)).expect("arc release");
        assert_eq!(arc_calls.get(), 1);

        // 2) IDisposable bytecode dispatch (`is IDisposable` + `Dispose()`)
        let disp_calls = Rc::new(Cell::new(0));
        let r2 = vm.heap.alloc_resource(Box::new(MockResource {
            dispose_calls: disp_calls.clone(),
            disposed: false,
            child: None,
        }));
        assert!(vm.heap.get_resource(r2).as_any().is::<MockResource>());
        assert!(vm.heap.get_resource_mut(r2).as_any_mut().is::<MockResource>());
        vm.globals.push(Value::Resource(r2));
        let prog = CompiledProgram {
            classes: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            global_count: 1,
            global_names: vec!["res".to_string()],
            script: Some(FunctionChunk {
                name: "$script".to_string(),
                arity: 0,
                local_count: 0,
                has_receiver: false,
                code: vec![
                    OpCode::GetGlobal(0),
                    OpCode::IsInterface(0),
                    OpCode::GetGlobal(0),
                    OpCode::CallInterface(0, 0, 1),
                    OpCode::Pop,
                    OpCode::Return,
                ],
                lines: vec![1; 6],
                constants: Vec::new(),
            }),
            entry_func: None,
            exception_class_id: 0,
            permission_denied_class_id: 1,
            ffi_exception_class_id: 2,
            externs: Vec::new(),
            variadic_sigs: Vec::new(),
            callback_sigs: Vec::new(),
            std_imports: Vec::new(),
            manifest: PermissionManifest::empty(),
            optimized: false,
        };
        let is_disp = vm.run_repl_chunk(prog).expect("run IDisposable chunk");
        assert!(matches!(is_disp, Value::Bool(true)));
        assert_eq!(disp_calls.get(), 1);
        assert!(vm.heap.get_resource(r2).is_disposed());

        // 3) Cycle collector cleanup invokes dispose() on MockResource in cycle
        let cyc_calls = Rc::new(Cell::new(0));
        let list_id = vm.heap.alloc(HeapObject::List(Vec::new()));
        let r_cyc = vm.heap.alloc_resource(Box::new(MockResource {
            dispose_calls: cyc_calls.clone(),
            disposed: false,
            child: Some(list_id),
        }));
        vm.heap.get_list_mut(list_id).push(Value::Resource(r_cyc));
        vm.retain_value(&Value::Resource(r_cyc));
        // Drop external reference; r_cyc <-> list_id cycle keeps both rc == 1
        vm.release_value(Value::Resource(r_cyc))
            .expect("drop external cycle root");
        assert_eq!(cyc_calls.get(), 0);
        let collected = vm.collect_cycles().expect("collect cycles");
        assert!(collected >= 2, "expected cycle collection >= 2, got {}", collected);
        assert_eq!(cyc_calls.get(), 1);
    }
}
