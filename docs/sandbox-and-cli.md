[← Systems & C ABI FFI](systems-and-ffi.md) · [README](../README.md)

# Sandbox, `.cre` Executables & CLI Reference

Crust pairs portable `.cre` bytecode packaging with capability-based sandboxing, compiler optimizations, Cranelift native JIT compilation, and zero-cost profiling.

---

## 1. `.cre` Executables (`CRST v6`)

Compiling `.crust` sources with `crust build` produces a `.cre` (*Crust Executable*) binary containing:
- Compact bytecode and modular standard library import metadata (`CRST v6`)
- An embedded **FIPS 180-4 SHA-256** integrity hash checked before loading
- A statically extracted **Permission Manifest** listing every host and FFI capability the program can invoke

```bash
cargo run -- build app.crust -o app.cre
cargo run -- inspect app.cre
```

---

## 2. Capability-Based Security Sandbox

Every privileged host or FFI operation maps to one of six capabilities:

| Capability | Guarded Operations |
| --- | --- |
| `fs.read` | `File.ReadText`, `File.Exists`, `File.ListDir` |
| `fs.write` | `File.WriteText`, `File.AppendText`, `File.Delete` |
| `env.read` | `Env.Get`, `Env.CurrentDir` |
| `process.enumerate` | `Process.List`, `Process.CurrentPid` |
| `ffi.load` | Native library & symbol calls via `[Extern]` (supports `lib[:sym\|!sym]` scoping) |
| `ffi.memory` | Raw pointer ops (`Marshal.*`) and persistent callbacks (`Ffi.PinCallback`) |

### Enforcement Modes
When executing a `.crust` or `.cre` program without explicit policy flags, Crust pauses before running a single instruction and opens an interactive **Security Gate** (`Allow`, `Virtual`, `Deny`, or scoped `Allow`). Non-interactive CLI presets are also supported:

- **`Allow`**: Real host access. `fs.read` / `fs.write` can be restricted to specific directories (with path-traversal protection), and `ffi.load` can be restricted to specific libraries or symbols.
- **`Virtual` (`--sandbox`)**: Hides real host resources behind an ephemeral in-memory `VirtualFs` (`/sandbox`), synthetic environment, and isolated process list; FFI calls are blocked cleanly.
- **`Deny` (`--deny-all`)**: Rejects privileged calls by throwing a catchable `PermissionDeniedException`.

```bash
# Run inside the isolated in-memory virtual sandbox
cargo run -- run --sandbox app.cre

# Allow file reads only inside ./data, falling back to virtual elsewhere
cargo run -- run --allow=fs.read:./data --scope-fallback=virtual app.cre

# Allow FFI only for a specific library and raw memory marshaling
cargo run -- run --allow=ffi.load:ucrtbase.dll --allow=ffi.memory native_app.crust

# Deny all capabilities
cargo run -- run --deny-all app.cre
```

---

## 3. CLI Reference

### Subcommands

| Command | Description |
| --- | --- |
| `crust` / `crust repl` | Start the interactive multi-line REPL |
| `crust run [flags] <path>...` | Compile and run `.crust` files/directories or execute a `.cre` file |
| `crust [flags] <path>` | Shorthand for `crust run [flags] <path>` |
| `crust build [opts] <path>... [-o out]` | Compile `.crust` source(s) or a directory into a `.cre` executable |
| `crust inspect [--pause-on-exit] <file.cre>` | Inspect `.cre` version, SHA-256 hash, FFI metadata, and permission manifest |
| `crust check <path>...` | Run static type checking and null-safety analysis without executing |
| `crust disasm [opts] <path>...` | Print bytecode disassembly for `.crust` sources or `.cre` executables |
| `crust register [--in-place] [--add-path]` | Register `.cre` file associations and context menu entries in Windows `HKCU` |
| `crust unregister [--remove-bin]` | Remove Windows `HKCU` `.cre` file associations |

### Flags

| Category | Flags |
| --- | --- |
| **Optimization** | `-O1` / `--opt` (default), `-O0` / `--no-opt` |
| **Native JIT** | `--jit` / `--no-jit` (enabled by default when built with the `jit` feature) |
| **Profiling** | `--profile` (text), `--profile=text\|json\|folded` (`flamegraph` alias), `--profile-out=<path>` |
| **Permissions** | `--sandbox`, `--allow-all`, `--deny-all`, `--allow=<perm>[:<scope>]`, `--virtual=<perm>`, `--deny=<perm>`, `--scope-fallback=virtual\|deny` |
| **UX** | `--pause-on-exit` |

---

## 4. Optimization, Cranelift JIT & Profiling

- **Optimization (`-O1` vs `-O0`)**: Enabled by default (`-O1`). Runs HIR constant folding/propagation, dead-code elimination, closed-world devirtualization, jump-aware peephole fusion, and constant pool compaction. Pass `-O0` to inspect unoptimized bytecode.
- **Cranelift Native JIT (`--jit` / `--no-jit`)**: Compiles hot numeric loops and eligible functions to native machine code at runtime via Cranelift when the `jit` Cargo feature is active.
- **Zero-Cost Profiler (`--profile`)**: Powered by compile-time const-generic VM dispatch so profiling adds **zero overhead** when disabled. Export text summaries, JSON metrics (function timings, opcodes, 4-way inline-cache stats, ARC heap stats, JIT eligibility), or flamegraph folded stacks:

```bash
# Compare unoptimized vs optimized bytecode
cargo run -- disasm -O0 app.crust
cargo run -- disasm -O1 app.crust

# Print execution profile to stderr
cargo run -- run --profile app.crust

# Export folded flamegraph stacks to a file
cargo run -- run --profile=folded --profile-out=target/profile.folded app.crust
```

---

**Back to:** [README](../README.md)
