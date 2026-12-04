[← Memory & Concurrency](memory-and-concurrency.md) · [README](../README.md) · [Next: Sandbox & CLI Reference →](sandbox-and-cli.md)

# Systems Programming & C ABI FFI

Crust provides explicit memory layouts, zero-allocation stack slices (`Span<T>`), and sandboxed native C ABI bindings via `[Extern]`.

---

## 1. Memory Layouts & Byte Serialization

Annotate structs with `[Layout(C)]`, `[Layout(Packed)]`, or `[Layout(Auto)]` to control field alignment and padding. Query layout metrics at compile time with `sizeof(T)`, `alignof(T)`, and `offsetof(S, F)`, and convert blittable structs to and from little-endian bytes via `Memory`:

```csharp
[Layout(C)]
struct PacketHeader {
    public byte Version;
    public ushort Flags;
    public uint Sequence;
    public double Timestamp;

    public PacketHeader(byte v, ushort f, uint seq, double ts) {
        this.Version = v;
        this.Flags = f;
        this.Sequence = seq;
        this.Timestamp = ts;
    }
}

void Main() {
    Console.WriteLine($"size={sizeof(PacketHeader)}, align={alignof(PacketHeader)}, seqOffset={offsetof(PacketHeader, Sequence)}");

    var pkt = new PacketHeader(2, 0x1234, 987654u, 1.5);
    byte[] raw = Memory.ToBytes(pkt);
    PacketHeader decoded = Memory.FromBytes<PacketHeader>(raw);

    Console.WriteLine($"Decoded version={decoded.Version}, seq={decoded.Sequence}");
}
```

---

## 2. Zero-Allocation Slices (`Span<T>` & `stackalloc`)

`Span<T>` and `ReadOnlySpan<T>` provide bounds-checked, zero-allocation views over arrays and `stackalloc` buffers. The compiler performs escape analysis so stack slices cannot outlive their scope:

```csharp
int SumSlice(ReadOnlySpan<int> data) {
    int total = 0;
    foreach (int x in data) {
        total += x;
    }
    return total;
}

void Main() {
    Span<int> buf = stackalloc int[4];
    buf.Fill(7);
    buf[1] = 20;
    buf[2] = 30;

    Span<int> mid = buf.Slice(1, 2); // [20, 30]
    Console.WriteLine($"Sum={SumSlice(mid)}, Contains(30)={mid.Contains(30)}");
}
```

`Span<T>` also supports `Clear`, `CopyTo`, `IndexOf`, `SequenceEqual`, `ToArray`, and implicit `T[] -> Span<T>` and `Span<T> -> ReadOnlySpan<T>` conversions.

---

## 3. Native C ABI Bindings (`[Extern]`)

Use `[Extern(...)]` to declare bindings to shared native libraries (`.dll`, `.so`, `.dylib`). Library names can be specified per OS, with optional `EntryPoint` and `CharSet` overrides:

```csharp
[Layout(C)]
struct NativePoint {
    public int X;
    public int Y;
}

class LibC {
    [Extern(Windows = "ucrtbase.dll", Linux = "libc.so.6", MacOS = "libSystem.B.dylib")]
    public static extern double sqrt(double x);

    [Extern(Windows = "ucrtbase.dll", Linux = "libc.so.6", MacOS = "libSystem.B.dylib")]
    public static extern int abs(int x);
}

void Main() {
    Console.WriteLine($"OS={Env.Os()}, sqrt(81)={LibC.sqrt(81.0)}, abs(-7)={LibC.abs(-7)}");
}
```

Additional C ABI features:
- **Blittable structs & `ref`/`in`/`out`**: Pass `[Layout(C)]` or `[Layout(Packed)]` structs by value or pointer with automatic writeback.
- **Variadic C calls**: Declare variadic signatures with trailing `...` (e.g., `snprintf`).
- **`Span<T>` buffers**: Pass `Span<T>` directly to native functions expecting contiguous memory buffers.

> **Sandbox note:** Calling `[Extern]` functions requires the `ffi.load` capability. Learn how to scope or allow libraries in the [Sandbox & CLI Reference](sandbox-and-cli.md).

---

## 4. Callbacks & Unmanaged Memory (`Marshal`)

### Scoped & Persistent Callbacks
Pass Crust `Func<...>` or `Action<...>` lambdas directly as C function pointers for the duration of a call, or pin them explicitly with `Ffi.PinCallback` (`IDisposable`) when native code stores a callback pointer:

```csharp
using (FfiCallback cb = Ffi.PinCallback((nint a, nint b) => 0)) {
    nint fnPtr = cb.Pointer;
    // Pass fnPtr to native API
} // Automatically unpinned and disposed here
```

### `Marshal` Helpers & `FfiException`
Allocate and inspect raw unmanaged memory with `Marshal.Alloc`, `Marshal.Free`, `Marshal.WriteBytes`, `Marshal.ReadBytes`, `Marshal.PtrToStringUtf8`, `Marshal.PtrToStringUtf16`, and `Marshal.GetLastError()`. Errors from invalid marshaling or FFI failures raise a catchable `FfiException`:

```csharp
nint mem = Marshal.Alloc(32);
try {
    byte[] bytes = [72, 105, 0]; // "Hi\0"
    Marshal.WriteBytes(mem, bytes);
    Console.WriteLine(Marshal.PtrToStringUtf8(mem));
} catch (FfiException ex) {
    Console.WriteLine($"FFI error: {ex.Message}");
} finally {
    Marshal.Free(mem);
}
```

Both `Ffi.PinCallback` and raw `Marshal` memory operations require the `ffi.memory` capability.

---

**Next:** [Sandbox & CLI Reference →](sandbox-and-cli.md)
