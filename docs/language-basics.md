[← Getting Started](getting-started.md) · [README](../README.md) · [Next: Types & OOP →](types-and-oop.md)

# Language Basics

Crust uses familiar C# syntax with clear rules for mutability, exact-width numeric types, pattern matching, functions, and error handling.

---

## 1. Variables & Constants

Local variables are mutable by default (`int`, `string`, `var`), while `const` and `readonly` enforce immutability at compile time.

```csharp
const string AppName = "Crust";
readonly int maxRetries = 3;

var count = 10;       // Type inferred as int
count += 5;           // Allowed

// maxRetries = 4;    // Compile error: cannot reassign readonly
```

The compiler also performs *effectively-immutable* analysis on normal variables that are never reassigned, enabling constant propagation under `-O1`.

---

## 2. Numeric Types, Literals & Bitwise Ops

Crust supports all 12 exact-width C# numeric types with wrapping integer overflow and lossless implicit widening:

| Category | Types |
| --- | --- |
| Signed integers | `sbyte`, `short`, `int`, `long`, `nint` |
| Unsigned integers | `byte`, `ushort`, `uint`, `ulong`, `nuint` |
| Floating-point | `float`, `double` |

Numeric literals support hex (`0xFF`), binary (`0b1010_0101`), digit separators (`1_000_000`), and suffixes (`u`, `L`, `UL`, `f`, `d`). Narrowing conversions require an explicit `(T)` cast:

```csharp
byte b = 250;
b += 10;                                  // Wraps mod 256 -> 4

uint mask = (0x00FFu << 8) | 0b1010_0101u;
int shifted = -16 >> 2;
int truncated = (int)3.9;                 // Explicit cast -> 3
```

---

## 3. Strings, Bytes & JSON

Use `$"..."` for string interpolation. Built-in helpers cover string manipulation, byte encoding (`UTF-8`, Hex, Base64), and zero-dependency RFC 8259 JSON parsing.

```csharp
string raw = "  alpha, beta, gamma  ".Trim();
string[] parts = raw.Split(",");
string joined = string.Join(" | ", parts);

byte[] utf8 = Bytes.ToUtf8("Crust");
string hex = Bytes.ToHex(utf8);
string b64 = Bytes.ToBase64(utf8);

var doc = Json.Parse("{\"name\":\"Crust\",\"version\":1}");
Console.WriteLine($"{doc["name"].AsString()} v{doc["version"].AsInt()}");
```

---

## 4. Collections & `foreach`

Crust provides built-in generic collections (`List<T>`, `Dictionary<K, V>`, `HashSet<T>`) with indexing, collection initializers, and `foreach` loops:

```csharp
var scores = new List<int> { 42, 7, 19 };
scores[0] += 8;
scores.Sort();

foreach (int s in scores) {
    Console.WriteLine($"Score: {s}");
}

var inventory = new Dictionary<string, int> {
    { "potion", 3 },
    { "arrow", 20 }
};

int? elixir = inventory.TryGet("elixir");  // Returns null if missing
Console.WriteLine($"Missing: {elixir ?? -1}");

foreach (var (key, qty) in inventory) {
    Console.WriteLine($"{key} = {qty}");
}
```

`HashSet<T>` supports structural hashing on value types (`struct`, `enum`) out of the box, and `foreach` works over arrays, `List<T>`, `Dictionary<K, V>`, `HashSet<T>`, `Channel<T>`, `Span<T>`, and Unicode scalar characters in `string`.

---

## 5. Control Flow & `when` Expressions

Standard `if` / `else`, `for`, `while`, `break`, and `continue` behave as in C#. For expressive branching, Crust replaces verbose `switch` blocks with exhaustive **`when` expressions** (both value-matching and condition-based):

```csharp
int score = 75;

// Subjected `when` with guards and blocks
string grade = score when {
    100 => "Perfect",
    var v if v >= 70 => $"Pass ({v})",
    1, 2, 3 => "Starter",
    _ => "Try again",
};

// Subjectless `when`
int hp = 20;
string status = when {
    hp <= 0 => "Down",
    hp < 30 => "Critical",
    _ => "Healthy",
};
```

When a `when` expression produces a value, the compiler verifies exhaustiveness at compile time.

---

## 6. Functions & Parameter Passing

Functions support `=>` expression bodies, overloading, default values, named arguments, `params T[]`, and `ref` / `in` / `out` parameter modifiers:

```csharp
int Add(int a, int b = 10) => a + b;

int SumAll(int factor = 1, params int[] nums) {
    int total = 0;
    foreach (int n in nums) {
        total += n;
    }
    return total * factor;
}

void Swap(ref int a, ref int b) {
    int tmp = a;
    a = b;
    b = tmp;
}

void Main() {
    Console.WriteLine(Add(5));
    Console.WriteLine(SumAll(factor: 2, 1, 2, 3));

    int x = 10;
    int y = 20;
    Swap(ref x, ref y);

    if (int.TryParse("42", out int parsed)) {
        Console.WriteLine($"Parsed: {parsed}");
    }
}
```

- `ref`: Read/write reference to the caller's variable or lvalue.
- `in`: Read-only reference (prevents copying large structs).
- `out`: Must be assigned before the function returns (`out var` and `out _` discards are supported).

---

## 7. Error Handling

Crust supports classic `try` / `catch` / `finally` blocks, custom `Exception` subclasses, and concise single-expression `catch` fallbacks:

```csharp
class DomainException : Exception {
    public int Code;
    public DomainException(string msg, int code) : base(msg) {
        this.Code = code;
    }
}

void Main() {
    // Single-expression fallback
    int port = int.Parse("not_a_number") catch 8080;

    // Safe exit block on error
    int count = int.Parse("abc") catch (e) {
        Console.WriteLine($"Invalid count: {e.Message}");
        return;
    };

    try {
        throw new DomainException("Limit exceeded", 422);
    } catch (DomainException ex) {
        Console.WriteLine($"Error {ex.Code}: {ex.Message}");
    } finally {
        Console.WriteLine("Cleanup finished");
    }
}
```

---

**Next:** [Types & OOP →](types-and-oop.md)
