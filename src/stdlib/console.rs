use std::rc::Rc;

use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdTypeRef};
use crate::value::{format_value, Value};
use crate::vm::{RuntimeError, Vm};

pub const SYM_WRITE_LINE: &str = "console::Console.WriteLine";
pub const SYM_WRITE_LINE_EMPTY: &str = "console::Console.WriteLineEmpty";
pub const SYM_WRITE: &str = "console::Console.Write";
pub const SYM_READ_LINE: &str = "console::Console.ReadLine";

fn write_line(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let text = format_value(&val, &vm.heap, &vm.classes, &vm.enums);
    vm.release_value(val)?;
    writeln!(vm.output, "{}", text)
        .map_err(|e| vm.runtime_error(format!("I/O error: {}", e)))?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn write_line_empty(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    writeln!(vm.output).map_err(|e| vm.runtime_error(format!("I/O error: {}", e)))?;
    vm.stack.push(Value::Null);
    Ok(())
}

fn write(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let val = vm.pop()?;
    let text = format_value(&val, &vm.heap, &vm.classes, &vm.enums);
    vm.release_value(val)?;
    write!(vm.output, "{}", text)
        .map_err(|e| vm.runtime_error(format!("I/O error: {}", e)))?;
    let _ = vm.output.flush();
    vm.stack.push(Value::Null);
    Ok(())
}

fn read_line(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let mut line = String::new();
    vm.input
        .read_line(&mut line)
        .map_err(|e| vm.runtime_error(format!("I/O error: {}", e)))?;
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    vm.stack.push(Value::String(Rc::new(line)));
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec {
        symbol: SYM_WRITE_LINE,
        display_name: "Console.WriteLine",
        arity: 1,
        permission: None,
        handler: write_line,
    },
    StdFnSpec {
        symbol: SYM_WRITE_LINE_EMPTY,
        display_name: "Console.WriteLine()",
        arity: 0,
        permission: None,
        handler: write_line_empty,
    },
    StdFnSpec {
        symbol: SYM_WRITE,
        display_name: "Console.Write",
        arity: 1,
        permission: None,
        handler: write,
    },
    StdFnSpec {
        symbol: SYM_READ_LINE,
        display_name: "Console.ReadLine",
        arity: 0,
        permission: None,
        handler: read_line,
    },
];

const STATIC_METHODS: &[StdMethodSig] = &[StdMethodSig {
    namespace: "Console",
    method: "ReadLine",
    params: &[],
    ret: StdTypeRef::String,
    symbol: SYM_READ_LINE,
}];

pub struct ConsoleModule;
pub static MODULE: ConsoleModule = ConsoleModule;

impl StdModule for ConsoleModule {
    fn name(&self) -> &'static str {
        "console"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Console"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
