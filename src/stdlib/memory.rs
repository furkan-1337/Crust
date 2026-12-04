use crate::stdlib::{StdFnSpec, StdMethodSig, StdModule, StdTypeRef};
use crate::types::NumKind;
use crate::value::Value;
use crate::vm::{RuntimeError, Vm};

pub const SYM_COLLECT_CYCLES: &str = "memory::Memory.CollectCycles";
pub const SYM_LIVE_OBJECTS: &str = "memory::Memory.LiveObjects";
pub const SYM_CYCLES_COLLECTED: &str = "memory::Memory.CyclesCollected";

fn collect_cycles(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    let collected = vm.collect_cycles()?;
    vm.stack.push(Value::Int(collected as i32));
    Ok(())
}

fn live_objects(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    vm.stack.push(Value::Int(vm.heap.live_objects() as i32));
    Ok(())
}

fn cycles_collected(vm: &mut Vm, _stop_depth: usize) -> Result<(), RuntimeError> {
    vm.stack.push(Value::Int(vm.heap.cycles_collected() as i32));
    Ok(())
}

const FUNCTIONS: &[StdFnSpec] = &[
    StdFnSpec {
        symbol: SYM_COLLECT_CYCLES,
        display_name: "Memory.CollectCycles",
        arity: 0,
        permission: None,
        handler: collect_cycles,
    },
    StdFnSpec {
        symbol: SYM_LIVE_OBJECTS,
        display_name: "Memory.LiveObjects",
        arity: 0,
        permission: None,
        handler: live_objects,
    },
    StdFnSpec {
        symbol: SYM_CYCLES_COLLECTED,
        display_name: "Memory.CyclesCollected",
        arity: 0,
        permission: None,
        handler: cycles_collected,
    },
];

const STATIC_METHODS: &[StdMethodSig] = &[
    StdMethodSig {
        namespace: "Memory",
        method: "CollectCycles",
        params: &[],
        ret: StdTypeRef::Num(NumKind::Int),
        symbol: SYM_COLLECT_CYCLES,
    },
    StdMethodSig {
        namespace: "Memory",
        method: "LiveObjects",
        params: &[],
        ret: StdTypeRef::Num(NumKind::Int),
        symbol: SYM_LIVE_OBJECTS,
    },
    StdMethodSig {
        namespace: "Memory",
        method: "CyclesCollected",
        params: &[],
        ret: StdTypeRef::Num(NumKind::Int),
        symbol: SYM_CYCLES_COLLECTED,
    },
];

pub struct MemoryModule;
pub static MODULE: MemoryModule = MemoryModule;

impl StdModule for MemoryModule {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn namespaces(&self) -> &'static [&'static str] {
        &["Memory"]
    }

    fn functions(&self) -> &'static [StdFnSpec] {
        FUNCTIONS
    }

    fn static_methods(&self) -> &'static [StdMethodSig] {
        STATIC_METHODS
    }
}
