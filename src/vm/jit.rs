use crate::bytecode::{FunctionChunk, OpCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotnessConfig {
    pub call_threshold: u32,
    pub back_edge_threshold: u32,
}

impl Default for HotnessConfig {
    fn default() -> Self {
        Self {
            call_threshold: 1000,
            back_edge_threshold: 5000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitEligibility {
    NumericLeaf,
    LoopHotWithCalls,
    DynamicDispatchHeavy,
    UnsupportedArcOrFfi(&'static str),
}

impl JitEligibility {
    pub fn label(self) -> &'static str {
        match self {
            JitEligibility::NumericLeaf => "numeric_leaf",
            JitEligibility::LoopHotWithCalls => "loop_hot_with_calls",
            JitEligibility::DynamicDispatchHeavy => "dynamic_dispatch_heavy",
            JitEligibility::UnsupportedArcOrFfi("ffi") => "unsupported(ffi)",
            JitEligibility::UnsupportedArcOrFfi("exceptions") => "unsupported(exceptions)",
            JitEligibility::UnsupportedArcOrFfi("host_builtin") => "unsupported(host_builtin)",
            JitEligibility::UnsupportedArcOrFfi("heap_arc") => "unsupported(heap_arc)",
            JitEligibility::UnsupportedArcOrFfi(other) => other,
        }
    }
}

pub fn analyze_jit_eligibility(chunk: &FunctionChunk) -> JitEligibility {
    let mut has_ffi = false;
    let mut has_exc = false;
    let mut has_builtin = false;
    let mut has_dyn = false;
    let mut has_heap = false;
    let mut has_call = false;

    for &op in &chunk.code {
        match op {
            OpCode::CallExtern(_, _) | OpCode::CallExternVar(_, _) | OpCode::PinCallback(_) => {
                has_ffi = true;
            }
            OpCode::PushHandler(_) | OpCode::Throw => {
                has_exc = true;
            }
            OpCode::CallStd(_, _) => {
                has_builtin = true;
            }
            OpCode::CallVirtual(_, _) | OpCode::CallInterface(_, _, _) => {
                has_dyn = true;
            }
            OpCode::NewInstance(_)
            | OpCode::NewArray(_)
            | OpCode::NewStructArray(_)
            | OpCode::NewIntEnumArray(_)
            | OpCode::MakeArray(_)
            | OpCode::MakeEnum(_, _, _)
            | OpCode::MakeClosure(_, _)
            | OpCode::NewCell
            | OpCode::MakeWeak
            | OpCode::UpgradeWeak => {
                has_heap = true;
            }
            OpCode::Call(_, _) | OpCode::CallClosure(_) => {
                has_call = true;
            }
            _ => {}
        }
    }

    if has_ffi {
        JitEligibility::UnsupportedArcOrFfi("ffi")
    } else if has_exc {
        JitEligibility::UnsupportedArcOrFfi("exceptions")
    } else if has_builtin {
        JitEligibility::UnsupportedArcOrFfi("host_builtin")
    } else if has_dyn {
        JitEligibility::DynamicDispatchHeavy
    } else if has_heap {
        JitEligibility::UnsupportedArcOrFfi("heap_arc")
    } else if has_call {
        JitEligibility::LoopHotWithCalls
    } else {
        JitEligibility::NumericLeaf
    }
}

#[derive(Debug, Clone)]
pub struct HotFunctionEvent {
    pub func_id: u16,
    pub name: String,
    pub calls: u64,
    pub back_edges: u64,
    pub eligibility: JitEligibility,
}

pub trait JitBackend {
    fn name(&self) -> &'static str;
    fn on_hot_function(&mut self, event: &HotFunctionEvent, chunk: &FunctionChunk);
    fn compiled_count(&self) -> usize {
        0
    }
}

#[derive(Debug, Default)]
pub struct NoopJitBackend;

impl JitBackend for NoopJitBackend {
    fn name(&self) -> &'static str {
        "noop"
    }

    fn on_hot_function(&mut self, _event: &HotFunctionEvent, _chunk: &FunctionChunk) {}
}

#[derive(Debug, Default)]
pub struct RecordingJitBackend {
    pub events: Vec<HotFunctionEvent>,
}

impl JitBackend for RecordingJitBackend {
    fn name(&self) -> &'static str {
        "recording"
    }

    fn on_hot_function(&mut self, event: &HotFunctionEvent, _chunk: &FunctionChunk) {
        self.events.push(event.clone());
    }

    fn compiled_count(&self) -> usize {
        self.events.len()
    }
}
