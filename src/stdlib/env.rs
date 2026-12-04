use std::rc::Rc;

use crate::permissions::{Permission, PermissionAction};
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_ENV_GET: &str = "env::Env.Get";
pub const SYM_ENV_CURRENT_DIR: &str = "env::Env.CurrentDir";
pub const SYM_ENV_OS: &str = "env::Env.Os";

fn env_get(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let name = vm.pop_string("Env.Get")?;
    match vm.policy.action_for(Permission::EnvRead) {
        PermissionAction::AllowAll | PermissionAction::AllowScoped { .. } => {
            let val = match std::env::var(name.as_str()) {
                Ok(v) => Value::String(Rc::new(v)),
                Err(_) => Value::Null,
            };
            vm.stack.push(val);
            Ok(())
        }
        PermissionAction::Virtual => {
            vm.stack.push(Value::Null);
            Ok(())
        }
        PermissionAction::Deny | PermissionAction::AllowFfiScoped { .. } => {
            vm.throw_permission_denied(
                Permission::EnvRead,
                format!("Env.Get('{}')", name),
                stop_depth,
            )
        }
    }
}

fn env_current_dir(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    match vm.policy.action_for(Permission::EnvRead) {
        PermissionAction::AllowAll | PermissionAction::AllowScoped { .. } => {
            match std::env::current_dir() {
                Ok(dir) => {
                    let s = dir.to_string_lossy().into_owned();
                    vm.stack.push(Value::String(Rc::new(s)));
                    Ok(())
                }
                Err(e) => vm.throw_exception(
                    format!("Env.CurrentDir() failed: {}", e),
                    stop_depth,
                ),
            }
        }
        PermissionAction::Virtual => {
            vm.stack.push(Value::String(Rc::new("/sandbox".to_string())));
            Ok(())
        }
        PermissionAction::Deny | PermissionAction::AllowFfiScoped { .. } => {
            vm.throw_permission_denied(Permission::EnvRead, "Env.CurrentDir()", stop_depth)
        }
    }
}

fn env_os(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    vm.stack.push(Value::String(Rc::new(
        crate::ffi::current_os_name().to_string(),
    )));
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec {
        symbol: SYM_ENV_GET,
        display_name: "Env.Get",
        arity: 1,
        permission: Some(Permission::EnvRead),
        handler: env_get,
    },
    StdFnSpec {
        symbol: SYM_ENV_CURRENT_DIR,
        display_name: "Env.CurrentDir",
        arity: 0,
        permission: Some(Permission::EnvRead),
        handler: env_current_dir,
    },
    StdFnSpec {
        symbol: SYM_ENV_OS,
        display_name: "Env.Os",
        arity: 0,
        permission: None,
        handler: env_os,
    },
];

const P_NAME: &[StdParamSpec] = &[StdParamSpec::new("name", StdTypeRef::String)];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Env", method: "Get", params: P_NAME, ret: StdTypeRef::NullableString, symbol: SYM_ENV_GET },
    StdMethodSig { namespace: "Env", method: "CurrentDir", params: &[], ret: StdTypeRef::String, symbol: SYM_ENV_CURRENT_DIR },
    StdMethodSig { namespace: "Env", method: "Os", params: &[], ret: StdTypeRef::String, symbol: SYM_ENV_OS },
];

pub struct EnvModule;
pub static MODULE: EnvModule = EnvModule;

impl StdModule for EnvModule {
    fn name(&self) -> &'static str {
        "env"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Env"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
