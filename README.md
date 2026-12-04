# Crust

[![Rust](https://img.shields.io/badge/Rust-Edition%202021-orange?logo=rust)](Cargo.toml)
[![Runtime](https://img.shields.io/badge/Runtime-Bytecode%20VM%20%2B%20Cranelift%20JIT-blue)](#architecture)
[![Binary Format](https://img.shields.io/badge/Binary-.cre%20(CRST%20v6)-blueviolet)](docs/sandbox-and-cli.md)
[![Memory Model](https://img.shields.io/badge/Memory-Deterministic%20ARC%20%2B%20Cycle%20Collector-green)](docs/memory-and-concurrency.md)

**Crust** is a statically-typed, C#-inspired programming language built on an optimizing Bytecode VM and native Cranelift JIT in Rust. It pairs everyday C# ergonomics with strict null safety, deterministic ARC memory management, colorless concurrency, and a capability-based security sandbox.

[Getting Started](#getting-started) · [Documentation](#documentation) · [Architecture](#architecture)

---

## Core Highlights

| Pillar | Overview |
| --- | --- |
| **Strict Null Safety** | Non-null by default (`T?`, `?.`, `??`, smart casts) so null-reference bugs are caught at compile time. |
| **Deterministic Memory** | Zero GC pauses via VM-managed ARC, weak references, destructors, and Bacon-Rajan cycle collection. |
| **Capability Sandbox** | Portable `.cre` binaries with SHA-256 verification and `Allow` / `Virtual` / `Deny` runtime policies. |
| **Bytecode VM & Cranelift JIT** | HIR/peephole optimization (`-O1`), 4-way inline caching, native Cranelift JIT, and zero-cost profiling. |
| **Colorless Concurrency** | Lightweight `Task<T>` fibers, typed `Channel<T>`, and isolated multi-core `Task.RunParallel` workers. |
| **Systems & C ABI FFI** | Value `struct`s, explicit C layouts, zero-allocation `Span<T>`, and cross-platform `[Extern]` bindings. |

---

## Getting Started

### Prerequisites
- **Rust toolchain** (Edition 2021, `cargo`)
- **Cranelift JIT** is enabled by default; pass `--no-default-features` to build a pure bytecode interpreter.

### Build & Run

```bash
git clone https://github.com/<your-username>/Crust.git
cd Crust

cargo test                  # Run the test suite
cargo build --release       # Build the release binary
cargo run                   # Start the interactive REPL
```

New to Crust? Follow the step-by-step **[Getting Started Guide](docs/getting-started.md)** to write your first program, package `.cre` executables, and explore the language.

---

## Documentation

| Guide | Topics Covered |
| --- | --- |
| [Getting Started](docs/getting-started.md) | Installation, Hello World, REPL, `.cre` packaging, and multi-file projects |
| [Language Basics](docs/language-basics.md) | Variables, numeric types, strings, collections, `when` matching, functions, and error handling |
| [Types & OOP](docs/types-and-oop.md) | Null safety, classes, interfaces, `struct`, `record`, enums, tuples, generics, and `using` |
| [Memory & Concurrency](docs/memory-and-concurrency.md) | Deterministic ARC, `weak` refs, cycle collection, `Task<T>` fibers, `Channel<T>`, and parallel workers |
| [Systems & C ABI FFI](docs/systems-and-ffi.md) | Memory layouts, `Span<T>` / `stackalloc`, `[Extern]` native bindings, callbacks, and `Marshal` |
| [Sandbox & CLI Reference](docs/sandbox-and-cli.md) | Capability permissions, `.cre` security gate, CLI commands, optimization, JIT, and profiling |

---

## Architecture

```text
  .crust source(s)
       │
       ▼  Lexer & Parser (src/lexer.rs, src/parser/, src/module.rs)
  AST + Multi-File Resolution
       │
       ▼  Type Checker & HIR Optimizer (src/typechecker/, src/optimizer/hir.rs)
  Null-Safe Typed HIR
       │
       ▼  Bytecode Compiler & Peephole (src/compiler.rs, src/optimizer/peephole.rs)
  Compact Bytecode + Permission Manifest
       │
       ├────────────────────►  .cre Binary (CRST v6 + SHA-256)
       ▼
  Execution Engine (src/vm/)
       ├── Register-Cached VM + 4-Way PIC + Zero-Cost Profiler
       ├── Cranelift Native JIT (src/vm/cranelift_jit.rs)
       ├── Deterministic ARC Heap + Cycle Collector (src/heap.rs)
       ├── Fiber Scheduler & Channels (src/concurrency.rs)
       └── Capability Sandbox & C ABI FFI (src/permissions.rs, src/ffi/)
```
