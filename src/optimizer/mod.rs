pub mod hir;
pub mod peephole;

use crate::bytecode::FunctionChunk;
use crate::hir::TypedProgram;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLevel {
    O0,
    #[default]
    O1,
}

impl OptLevel {
    pub fn is_optimized(self) -> bool {
        matches!(self, OptLevel::O1)
    }
}

pub fn optimize_hir(program: &TypedProgram, level: OptLevel, is_repl: bool) -> TypedProgram {
    match level {
        OptLevel::O0 => program.clone(),
        OptLevel::O1 => hir::optimize_program(program, is_repl),
    }
}

pub fn optimize_chunk(chunk: &mut FunctionChunk, std_imports: &[String], level: OptLevel) {
    if level.is_optimized() {
        peephole::optimize_chunk(chunk, std_imports);
    }
}
