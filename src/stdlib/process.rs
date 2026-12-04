use crate::permissions::{enumerate_host_processes, Permission, PermissionAction};
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdTypeRef};
use crate::types::NumKind;
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_PROCESS_LIST: &str = "process::Process.List";
pub const SYM_PROCESS_CURRENT_PID: &str = "process::Process.CurrentPid";

fn process_list(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    match vm.policy.action_for(Permission::ProcessEnumerate) {
        PermissionAction::AllowAll | PermissionAction::AllowScoped { .. } => {
            let list = enumerate_host_processes();
            let arr = vm.alloc_string_array(list);
            vm.stack.push(arr);
            Ok(())
        }
        PermissionAction::Virtual => {
            let arr = vm.alloc_string_array(vec!["crust-sandbox.cre (pid=1000)".to_string()]);
            vm.stack.push(arr);
            Ok(())
        }
        PermissionAction::Deny | PermissionAction::AllowFfiScoped { .. } => {
            vm.throw_permission_denied(
                Permission::ProcessEnumerate,
                "Process.List()",
                stop_depth,
            )
        }
    }
}

fn process_current_pid(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    match vm.policy.action_for(Permission::ProcessEnumerate) {
        PermissionAction::AllowAll | PermissionAction::AllowScoped { .. } => {
            vm.stack.push(Value::Int(std::process::id() as i32));
            Ok(())
        }
        PermissionAction::Virtual => {
            vm.stack.push(Value::Int(1000));
            Ok(())
        }
        PermissionAction::Deny | PermissionAction::AllowFfiScoped { .. } => {
            vm.throw_permission_denied(
                Permission::ProcessEnumerate,
                "Process.CurrentPid()",
                stop_depth,
            )
        }
    }
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec {
        symbol: SYM_PROCESS_LIST,
        display_name: "Process.List",
        arity: 0,
        permission: Some(Permission::ProcessEnumerate),
        handler: process_list,
    },
    StdFnSpec {
        symbol: SYM_PROCESS_CURRENT_PID,
        display_name: "Process.CurrentPid",
        arity: 0,
        permission: Some(Permission::ProcessEnumerate),
        handler: process_current_pid,
    },
];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "Process", method: "List", params: &[], ret: StdTypeRef::StringArray, symbol: SYM_PROCESS_LIST },
    StdMethodSig { namespace: "Process", method: "CurrentPid", params: &[], ret: StdTypeRef::Num(NumKind::Int), symbol: SYM_PROCESS_CURRENT_PID },
];

pub struct ProcessModule;
pub static MODULE: ProcessModule = ProcessModule;

impl StdModule for ProcessModule {
    fn name(&self) -> &'static str {
        "process"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Process"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
