use std::fs::OpenOptions;
use std::io::Write;
use std::rc::Rc;

use crate::permissions::{Permission, ResolvedFsAction};
use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdParamSpec, StdTypeRef};
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_FILE_READ_TEXT: &str = "io::File.ReadText";
pub const SYM_FILE_WRITE_TEXT: &str = "io::File.WriteText";
pub const SYM_FILE_APPEND_TEXT: &str = "io::File.AppendText";
pub const SYM_FILE_EXISTS: &str = "io::File.Exists";
pub const SYM_FILE_DELETE: &str = "io::File.Delete";
pub const SYM_FILE_LIST_DIR: &str = "io::File.ListDir";

fn file_read_text(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let path = vm.pop_string("File.ReadText")?;
    match vm.policy.resolve_fs_action(Permission::FsRead, &path) {
        ResolvedFsAction::Real(real_path) => match std::fs::read_to_string(&real_path) {
            Ok(content) => {
                vm.stack.push(Value::String(Rc::new(content)));
                Ok(())
            }
            Err(e) => vm.throw_exception(
                format!("File.ReadText('{}') failed: {}", path, e),
                stop_depth,
            ),
        },
        ResolvedFsAction::Virtual => {
            let content = vm.vfs.read_text(&path);
            vm.stack.push(Value::String(Rc::new(content)));
            Ok(())
        }
        ResolvedFsAction::Deny => vm.throw_permission_denied(
            Permission::FsRead,
            format!("File.ReadText('{}')", path),
            stop_depth,
        ),
    }
}

fn file_exists(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let path = vm.pop_string("File.Exists")?;
    match vm.policy.resolve_fs_action(Permission::FsRead, &path) {
        ResolvedFsAction::Real(real_path) => {
            vm.stack.push(Value::Bool(real_path.exists()));
            Ok(())
        }
        ResolvedFsAction::Virtual => {
            vm.stack.push(Value::Bool(vm.vfs.exists(&path)));
            Ok(())
        }
        ResolvedFsAction::Deny => vm.throw_permission_denied(
            Permission::FsRead,
            format!("File.Exists('{}')", path),
            stop_depth,
        ),
    }
}

fn file_list_dir(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let path = vm.pop_string("File.ListDir")?;
    match vm.policy.resolve_fs_action(Permission::FsRead, &path) {
        ResolvedFsAction::Real(real_path) => match std::fs::read_dir(&real_path) {
            Ok(rd) => {
                let mut names = Vec::new();
                for entry in rd {
                    match entry {
                        Ok(e) => names.push(e.file_name().to_string_lossy().into_owned()),
                        Err(e) => {
                            return vm.throw_exception(
                                format!("File.ListDir('{}') failed: {}", path, e),
                                stop_depth,
                            );
                        }
                    }
                }
                names.sort();
                let arr = vm.alloc_string_array(names);
                vm.stack.push(arr);
                Ok(())
            }
            Err(e) => vm.throw_exception(
                format!("File.ListDir('{}') failed: {}", path, e),
                stop_depth,
            ),
        },
        ResolvedFsAction::Virtual => {
            let names = vm.vfs.list_dir(&path);
            let arr = vm.alloc_string_array(names);
            vm.stack.push(arr);
            Ok(())
        }
        ResolvedFsAction::Deny => vm.throw_permission_denied(
            Permission::FsRead,
            format!("File.ListDir('{}')", path),
            stop_depth,
        ),
    }
}

fn file_write_text(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let content = vm.pop_string("File.WriteText content")?;
    let path = vm.pop_string("File.WriteText path")?;
    match vm.policy.resolve_fs_action(Permission::FsWrite, &path) {
        ResolvedFsAction::Real(real_path) => {
            if let Err(e) = std::fs::write(&real_path, content.as_str()) {
                return vm.throw_exception(
                    format!("File.WriteText('{}') failed: {}", path, e),
                    stop_depth,
                );
            }
            vm.stack.push(Value::Null);
            Ok(())
        }
        ResolvedFsAction::Virtual => {
            vm.vfs.write_text(&path, content.as_ref().clone());
            vm.stack.push(Value::Null);
            Ok(())
        }
        ResolvedFsAction::Deny => vm.throw_permission_denied(
            Permission::FsWrite,
            format!("File.WriteText('{}')", path),
            stop_depth,
        ),
    }
}

fn file_append_text(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let content = vm.pop_string("File.AppendText content")?;
    let path = vm.pop_string("File.AppendText path")?;
    match vm.policy.resolve_fs_action(Permission::FsWrite, &path) {
        ResolvedFsAction::Real(real_path) => {
            let write_res = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&real_path)
                .and_then(|mut f| f.write_all(content.as_bytes()));
            if let Err(e) = write_res {
                return vm.throw_exception(
                    format!("File.AppendText('{}') failed: {}", path, e),
                    stop_depth,
                );
            }
            vm.stack.push(Value::Null);
            Ok(())
        }
        ResolvedFsAction::Virtual => {
            vm.vfs.append_text(&path, &content);
            vm.stack.push(Value::Null);
            Ok(())
        }
        ResolvedFsAction::Deny => vm.throw_permission_denied(
            Permission::FsWrite,
            format!("File.AppendText('{}')", path),
            stop_depth,
        ),
    }
}

fn file_delete(vm: &mut Vm, stop_depth: usize) -> Result<(), RuntimeError> {
    let path = vm.pop_string("File.Delete")?;
    match vm.policy.resolve_fs_action(Permission::FsWrite, &path) {
        ResolvedFsAction::Real(real_path) => {
            if !real_path.exists() {
                vm.stack.push(Value::Bool(false));
                Ok(())
            } else {
                match std::fs::remove_file(&real_path) {
                    Ok(()) => {
                        vm.stack.push(Value::Bool(true));
                        Ok(())
                    }
                    Err(e) => vm.throw_exception(
                        format!("File.Delete('{}') failed: {}", path, e),
                        stop_depth,
                    ),
                }
            }
        }
        ResolvedFsAction::Virtual => {
            vm.stack.push(Value::Bool(vm.vfs.delete(&path)));
            Ok(())
        }
        ResolvedFsAction::Deny => vm.throw_permission_denied(
            Permission::FsWrite,
            format!("File.Delete('{}')", path),
            stop_depth,
        ),
    }
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec {
        symbol: SYM_FILE_READ_TEXT,
        display_name: "File.ReadText",
        arity: 1,
        permission: Some(Permission::FsRead),
        handler: file_read_text,
    },
    StdFnSpec {
        symbol: SYM_FILE_WRITE_TEXT,
        display_name: "File.WriteText",
        arity: 2,
        permission: Some(Permission::FsWrite),
        handler: file_write_text,
    },
    StdFnSpec {
        symbol: SYM_FILE_APPEND_TEXT,
        display_name: "File.AppendText",
        arity: 2,
        permission: Some(Permission::FsWrite),
        handler: file_append_text,
    },
    StdFnSpec {
        symbol: SYM_FILE_EXISTS,
        display_name: "File.Exists",
        arity: 1,
        permission: Some(Permission::FsRead),
        handler: file_exists,
    },
    StdFnSpec {
        symbol: SYM_FILE_DELETE,
        display_name: "File.Delete",
        arity: 1,
        permission: Some(Permission::FsWrite),
        handler: file_delete,
    },
    StdFnSpec {
        symbol: SYM_FILE_LIST_DIR,
        display_name: "File.ListDir",
        arity: 1,
        permission: Some(Permission::FsRead),
        handler: file_list_dir,
    },
];

const P_PATH: &[StdParamSpec] = &[StdParamSpec::new("path", StdTypeRef::String)];
const P_PATH_TEXT: &[StdParamSpec] = &[
    StdParamSpec::new("path", StdTypeRef::String),
    StdParamSpec::new("content", StdTypeRef::String),
];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig { namespace: "File", method: "ReadText", params: P_PATH, ret: StdTypeRef::String, symbol: SYM_FILE_READ_TEXT },
    StdMethodSig { namespace: "File", method: "WriteText", params: P_PATH_TEXT, ret: StdTypeRef::Void, symbol: SYM_FILE_WRITE_TEXT },
    StdMethodSig { namespace: "File", method: "AppendText", params: P_PATH_TEXT, ret: StdTypeRef::Void, symbol: SYM_FILE_APPEND_TEXT },
    StdMethodSig { namespace: "File", method: "Exists", params: P_PATH, ret: StdTypeRef::Bool, symbol: SYM_FILE_EXISTS },
    StdMethodSig { namespace: "File", method: "Delete", params: P_PATH, ret: StdTypeRef::Bool, symbol: SYM_FILE_DELETE },
    StdMethodSig { namespace: "File", method: "ListDir", params: P_PATH, ret: StdTypeRef::StringArray, symbol: SYM_FILE_LIST_DIR },
];

pub struct IoModule;
pub static MODULE: IoModule = IoModule;

impl StdModule for IoModule {
    fn name(&self) -> &'static str {
        "io"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["File"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
