pub mod ast;
pub mod bytecode;
pub mod compiler;
pub mod concurrency;
pub mod cre;
pub mod ffi;
pub mod heap;
pub mod hir;
pub mod lexer;
pub mod module;
pub mod optimizer;
pub mod parser;
pub mod permissions;
pub mod register;
pub mod span;
pub mod std_ext;
pub mod stdlib;
pub mod token;
pub mod typechecker;
pub mod types;
pub mod value;
pub mod vm;

use std::io::Cursor;
use std::path::Path;

use crate::bytecode::{disassemble_program, CompiledProgram};
use crate::compiler::{
    compile_program_with_opt, compile_repl_program_with_opt,
};
use crate::cre::{decode_cre, encode_cre, inspect_cre_bytes, CreInspectInfo, CreModule};
use crate::hir::{TypedProgram, TypedStmt};
use crate::lexer::{lex, lex_with_file_id};
use crate::module::load_paths;
pub use crate::optimizer::OptLevel;
use crate::parser::{parse, parse_repl};
use crate::permissions::PermissionPolicy;
use crate::typechecker::{check_program, check_programs, TypeChecker};
use crate::types::Type;
use crate::value::Value;
pub use crate::vm::{
    HeapStats, HotFunctionEvent, HotnessConfig, IcStats, JitBackend, JitEligibility,
    ProfileFormat, ProfileReport,
};
use crate::vm::{SharedOutput, Vm};

pub fn compile_source(source: &str) -> Result<CompiledProgram, String> {
    compile_source_with_opt(source, OptLevel::O1)
}

pub fn compile_source_with_opt(source: &str, opt: OptLevel) -> Result<CompiledProgram, String> {
    let tokens = lex(source).map_err(|d| d.format(source))?;
    let program = parse(&tokens).map_err(|d| d.format(source))?;
    let typed = check_program(&program).map_err(|d| d.format(source))?;
    Ok(compile_program_with_opt(&typed, opt))
}

pub fn check_source(source: &str) -> Result<TypedProgram, String> {
    let tokens = lex(source).map_err(|d| d.format(source))?;
    let program = parse(&tokens).map_err(|d| d.format(source))?;
    check_program(&program).map_err(|d| d.format(source))
}

pub fn disassemble_source(source: &str) -> Result<String, String> {
    disassemble_source_with_opt(source, OptLevel::O1)
}

pub fn disassemble_source_with_opt(source: &str, opt: OptLevel) -> Result<String, String> {
    let compiled = compile_source_with_opt(source, opt)?;
    Ok(disassemble_program(&compiled))
}

pub fn run_source(source: &str) -> Result<Value, String> {
    let compiled = compile_source(source)?;
    let mut vm = Vm::new();
    vm.run_program(compiled).map_err(|e| e.to_string())
}

pub fn run_source_capture(source: &str, stdin_data: &str) -> Result<(Value, String), String> {
    run_source_capture_with_opt(source, stdin_data, OptLevel::O1)
}

pub fn run_source_capture_with_opt(
    source: &str,
    stdin_data: &str,
    opt: OptLevel,
) -> Result<(Value, String), String> {
    let compiled = compile_source_with_opt(source, opt)?;
    let out = SharedOutput::default();
    let input = Cursor::new(stdin_data.as_bytes().to_vec());
    let mut vm = Vm::with_io(Box::new(out.clone()), Box::new(input));
    let val = vm.run_program(compiled).map_err(|e| e.to_string())?;
    Ok((val, out.into_string()))
}

pub fn check_sources(sources: &[(&str, &str)]) -> Result<TypedProgram, String> {
    let files: Vec<(String, String)> = sources
        .iter()
        .map(|(p, s)| ((*p).to_string(), (*s).to_string()))
        .collect();
    let mut programs = Vec::with_capacity(files.len());
    for (idx, (_, src)) in files.iter().enumerate() {
        let tokens =
            lex_with_file_id(src, idx as u16).map_err(|d| d.format_in_files(&files))?;
        let prog = parse(&tokens).map_err(|d| d.format_in_files(&files))?;
        programs.push(prog);
    }
    check_programs(&programs).map_err(|d| d.format_in_files(&files))
}

pub fn compile_sources(sources: &[(&str, &str)]) -> Result<CompiledProgram, String> {
    compile_sources_with_opt(sources, OptLevel::O1)
}

pub fn compile_sources_with_opt(
    sources: &[(&str, &str)],
    opt: OptLevel,
) -> Result<CompiledProgram, String> {
    let typed = check_sources(sources)?;
    Ok(compile_program_with_opt(&typed, opt))
}

pub fn disassemble_sources(sources: &[(&str, &str)]) -> Result<String, String> {
    disassemble_sources_with_opt(sources, OptLevel::O1)
}

pub fn disassemble_sources_with_opt(
    sources: &[(&str, &str)],
    opt: OptLevel,
) -> Result<String, String> {
    let compiled = compile_sources_with_opt(sources, opt)?;
    Ok(disassemble_program(&compiled))
}

pub fn run_sources_capture(
    sources: &[(&str, &str)],
    stdin_data: &str,
) -> Result<(Value, String), String> {
    let compiled = compile_sources(sources)?;
    let out = SharedOutput::default();
    let input = Cursor::new(stdin_data.as_bytes().to_vec());
    let mut vm = Vm::with_io(Box::new(out.clone()), Box::new(input));
    let val = vm.run_program(compiled).map_err(|e| e.to_string())?;
    Ok((val, out.into_string()))
}

pub fn check_files(paths: &[&Path]) -> Result<TypedProgram, String> {
    let loaded = load_paths(paths)?;
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|f| (f.path.as_str(), f.source.as_str()))
        .collect();
    check_sources(&refs)
}

pub fn compile_files(paths: &[&Path]) -> Result<CompiledProgram, String> {
    compile_files_with_opt(paths, OptLevel::O1)
}

pub fn compile_files_with_opt(paths: &[&Path], opt: OptLevel) -> Result<CompiledProgram, String> {
    let loaded = load_paths(paths)?;
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|f| (f.path.as_str(), f.source.as_str()))
        .collect();
    compile_sources_with_opt(&refs, opt)
}

pub fn disassemble_files(paths: &[&Path]) -> Result<String, String> {
    disassemble_files_with_opt(paths, OptLevel::O1)
}

pub fn disassemble_files_with_opt(paths: &[&Path], opt: OptLevel) -> Result<String, String> {
    let compiled = compile_files_with_opt(paths, opt)?;
    Ok(disassemble_program(&compiled))
}

pub fn run_files(paths: &[&Path]) -> Result<Value, String> {
    let compiled = compile_files(paths)?;
    let mut vm = Vm::new();
    vm.run_program(compiled).map_err(|e| e.to_string())
}

pub fn run_files_capture(paths: &[&Path], stdin_data: &str) -> Result<(Value, String), String> {
    let loaded = load_paths(paths)?;
    let refs: Vec<(&str, &str)> = loaded
        .iter()
        .map(|f| (f.path.as_str(), f.source.as_str()))
        .collect();
    run_sources_capture(&refs, stdin_data)
}

pub fn build_cre_file(inputs: &[&Path], output: &Path) -> Result<CreInspectInfo, String> {
    build_cre_file_with_opt(inputs, output, OptLevel::O1)
}

pub fn build_cre_file_with_opt(
    inputs: &[&Path],
    output: &Path,
    opt: OptLevel,
) -> Result<CreInspectInfo, String> {
    let compiled = compile_files_with_opt(inputs, opt)?;
    let bytes = encode_cre(&compiled);
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create output directory '{}': {}", parent.display(), e))?;
        }
    }
    std::fs::write(output, &bytes)
        .map_err(|e| format!("cannot write '{}': {}", output.display(), e))?;
    inspect_cre_bytes(&bytes)
}

pub fn load_cre_file(path: &Path) -> Result<CreModule, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    decode_cre(&bytes)
}

pub fn inspect_cre_file(path: &Path) -> Result<CreInspectInfo, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    inspect_cre_bytes(&bytes)
}

pub fn disassemble_cre_file(path: &Path) -> Result<String, String> {
    let module = load_cre_file(path)?;
    Ok(disassemble_program(&module.program))
}

pub fn run_program_with_policy(
    program: CompiledProgram,
    policy: PermissionPolicy,
) -> Result<Value, String> {
    let mut vm = Vm::with_policy(policy);
    vm.run_program(program).map_err(|e| e.to_string())
}

pub fn run_program_with_policy_and_jit(
    program: CompiledProgram,
    policy: PermissionPolicy,
    jit_enabled: bool,
) -> Result<Value, String> {
    let mut vm = Vm::with_policy(policy);
    vm.enable_jit(jit_enabled);
    vm.run_program(program).map_err(|e| e.to_string())
}

pub fn run_program_with_policy_profiled(
    program: CompiledProgram,
    policy: PermissionPolicy,
) -> Result<(Value, ProfileReport), String> {
    let mut vm = Vm::with_policy(policy);
    vm.enable_profiling(true);
    let val = vm.run_program(program).map_err(|e| e.to_string())?;
    let report = vm
        .take_profile_report()
        .expect("profiler enabled must yield report");
    Ok((val, report))
}

pub fn run_source_capture_profiled(
    source: &str,
    stdin_data: &str,
    opt: OptLevel,
) -> Result<(Value, String, ProfileReport), String> {
    let compiled = compile_source_with_opt(source, opt)?;
    let out = SharedOutput::default();
    let input = Cursor::new(stdin_data.as_bytes().to_vec());
    let mut vm = Vm::with_io(Box::new(out.clone()), Box::new(input));
    vm.enable_profiling(true);
    let val = vm.run_program(compiled).map_err(|e| e.to_string())?;
    let report = vm
        .take_profile_report()
        .expect("profiler enabled must yield report");
    Ok((val, out.into_string(), report))
}

pub fn run_source_capture_with_policy(
    source: &str,
    stdin_data: &str,
    policy: PermissionPolicy,
) -> Result<(Value, String), String> {
    let compiled = compile_source(source)?;
    let out = SharedOutput::default();
    let input = Cursor::new(stdin_data.as_bytes().to_vec());
    let mut vm = Vm::with_io_and_policy(Box::new(out.clone()), Box::new(input), policy);
    let val = vm.run_program(compiled).map_err(|e| e.to_string())?;
    Ok((val, out.into_string()))
}

pub fn run_cre_bytes_capture_with_policy(
    bytes: &[u8],
    stdin_data: &str,
    policy: PermissionPolicy,
) -> Result<(Value, String), String> {
    let module = decode_cre(bytes)?;
    let out = SharedOutput::default();
    let input = Cursor::new(stdin_data.as_bytes().to_vec());
    let mut vm = Vm::with_io_and_policy(Box::new(out.clone()), Box::new(input), policy);
    let val = vm.run_program(module.program).map_err(|e| e.to_string())?;
    Ok((val, out.into_string()))
}

#[derive(Debug, Clone)]
pub struct ReplEvalResult {
    pub value: Option<String>,
    pub bytecode: Option<String>,
}

pub struct ReplSession {
    checker: TypeChecker,
    vm: Vm,
    pub show_bytecode: bool,
    pub opt_level: OptLevel,
    captured_out: Option<SharedOutput>,
}

impl Default for ReplSession {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplSession {
    pub fn new() -> Self {
        Self {
            checker: TypeChecker::new(),
            vm: Vm::new(),
            show_bytecode: false,
            opt_level: OptLevel::O1,
            captured_out: None,
        }
    }

    pub fn new_captured() -> Self {
        let out = SharedOutput::default();
        let input = Cursor::new(Vec::new());
        Self {
            checker: TypeChecker::new(),
            vm: Vm::with_io(Box::new(out.clone()), Box::new(input)),
            show_bytecode: false,
            opt_level: OptLevel::O1,
            captured_out: Some(out),
        }
    }

    pub fn reset(&mut self) {
        self.checker = TypeChecker::new();
        if let Some(out) = &self.captured_out {
            out.0.borrow_mut().clear();
            self.vm = Vm::with_io(Box::new(out.clone()), Box::new(Cursor::new(Vec::new())));
        } else {
            self.vm = Vm::new();
        }
    }

    pub fn take_captured_output(&self) -> String {
        match &self.captured_out {
            Some(out) => {
                let s = out.into_string();
                out.0.borrow_mut().clear();
                s
            }
            None => String::new(),
        }
    }

    pub fn eval(&mut self, source: &str) -> Result<ReplEvalResult, String> {
        let tokens = lex(source).map_err(|d| d.format(source))?;
        let (program, trailing_bare) = parse_repl(&tokens).map_err(|d| d.format(source))?;

        let env_snapshot = self.checker.snapshot();
        let typed = self
            .checker
            .check_repl(&program)
            .map_err(|d| d.format(source))?;

        let return_last = trailing_bare
            && matches!(
                typed.top_level.last(),
                Some(TypedStmt::ExprStmt(expr)) if expr.ty != Type::Void && expr.ty != Type::Never
            );

        let compiled = compile_repl_program_with_opt(&typed, return_last, self.opt_level);
        let bytecode = if self.show_bytecode {
            Some(disassemble_program(&compiled))
        } else {
            None
        };

        match self.vm.run_repl_chunk(compiled) {
            Ok(val) => {
                let value = if return_last {
                    Some(self.vm.format_val(&val))
                } else {
                    None
                };
                self.vm
                    .release_external_value(val)
                    .map_err(|e| e.to_string())?;
                Ok(ReplEvalResult { value, bytecode })
            }
            Err(err) => {
                self.checker.restore(env_snapshot);
                Err(err.to_string())
            }
        }
    }
}
