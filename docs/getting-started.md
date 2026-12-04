[README](../README.md) · [Next: Language Basics →](language-basics.md)

# Getting Started with Crust

This guide walks you through building the Crust toolchain, running your first program, using the interactive REPL, packaging `.cre` binaries, and organizing multi-file projects.

---

## 1. Prerequisites & Building

Crust requires the **Rust toolchain** (Edition 2021, `cargo`).

```bash
git clone https://github.com/<your-username>/Crust.git
cd Crust

# Run unit and integration tests
cargo test

# Build the release binary (includes Cranelift JIT by default)
cargo build --release
```

> **Pure Interpreter Build:** To compile without the Cranelift JIT dependencies, disable default Cargo features:
> ```bash
> cargo build --release --no-default-features
> ```

After building, the executable is located at `target/release/crust` (or `target/release/crust.exe` on Windows). The examples below use `cargo run --`, which you can replace with `crust` once it is on your `PATH`.

---

## 2. Your First Program

Create a file named `hello.crust`:

```csharp
string Greet(string name, int level) {
    return $"Hello, {name}! Level: {level}";
}

void Main() {
    var language = "Crust";
    int version = 1;

    Console.WriteLine(Greet(language, version));

    for (int i = 1; i <= 3; i++) {
        Console.WriteLine($"Step {i}");
    }
}
```

Run it directly:

```bash
cargo run -- run hello.crust
```

Crust also supports top-level statements without a `Main()` function for quick scripts, and you can type-check a file without running it:

```bash
cargo run -- check hello.crust
```

---

## 3. Interactive REPL

Launch the multi-line REPL by running `crust` with no arguments (or `crust repl`):

```bash
cargo run
```

Inside the REPL you can define functions, classes, and variables incrementally, and inspect expressions immediately.

---

## 4. Packaging `.cre` Executables

Crust can compile source files or entire project directories into portable **`.cre`** (*Crust Executable*, `CRST v6`) binaries. Each `.cre` file contains compact bytecode, an embedded SHA-256 integrity hash, and a statically extracted permission manifest.

```bash
# Compile to a .cre binary
cargo run -- build hello.crust -o hello.cre

# Inspect header metadata, SHA-256 hash, and requested permissions
cargo run -- inspect hello.cre

# Execute the compiled binary
cargo run -- run hello.cre
```

---

## 5. Multi-File Projects (`namespace` & `using`)

For larger projects, organize `.crust` files inside a directory using `namespace` and `using` declarations.

**`models.crust`**:

```csharp
namespace App.Models;

record Product(string Name, int Price) {
    public string Describe() {
        return $"{this.Name} (${this.Price})";
    }
}
```

**`main.crust`**:

```csharp
using App.Models;

void Main() {
    var item = new Product("Keyboard", 99);
    Console.WriteLine(item.Describe());
}
```

Pass the project directory to `run`, `check`, or `build`:

```bash
cargo run -- check path/to/my_project
cargo run -- run path/to/my_project
cargo run -- build path/to/my_project -o my_app.cre
```

---

**Next:** [Language Basics →](language-basics.md)
