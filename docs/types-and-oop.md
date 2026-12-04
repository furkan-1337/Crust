[← Language Basics](language-basics.md) · [README](../README.md) · [Next: Memory & Concurrency →](memory-and-concurrency.md)

# Types & Object-Oriented Programming

Crust combines C#-style OOP, strict compile-time null safety, stack-allocated value types, algebraic enums, generics, and deterministic resource disposal.

---

## 1. Strict Null Safety

In Crust, normal types cannot hold `null`. You must opt in with `?` (`T?`) and safely unwrap values using `?.`, `??`, or flow-sensitive **smart casts**:

```csharp
class Profile {
    public string Username;
    public Profile(string username) { this.Username = username; }
}

Profile? FindProfile(string id) {
    if (id == "ada") { return new Profile("Ada"); }
    return null;
}

void Main() {
    Profile? guest = FindProfile("unknown");
    string display = guest?.Username ?? "Guest";

    Profile? ada = FindProfile("ada");
    if (ada != null) {
        // Smart cast: `ada` is non-null `Profile` inside this block
        Console.WriteLine($"Found: {ada.Username}");
    }
}
```

---

## 2. Classes, Inheritance & Interfaces

Crust supports single class inheritance (`abstract`, `virtual`, `override`, `protected`, `: base(...)`, `: this(...)`), multiple `interface` implementations, and runtime `is` / `as` type checks:

```csharp
interface IRunnable {
    string Run(int speed);
}

abstract class Animal {
    protected string name;
    public Animal(string name) { this.name = name; }

    public abstract string Speak();
    public virtual string Describe() => $"Animal: {this.name}";
}

class Dog : Animal, IRunnable {
    public Dog(string name) : base(name) { }

    public override string Speak() => "Woof!";
    public string Run(int speed) => $"{this.name} runs at {speed} km/h";
    public string Fetch() => $"{this.name} fetched the ball!";
}

void Main() {
    Animal pet = new Dog("Rex");
    if (pet is Dog d) {
        Console.WriteLine(d.Fetch());
    }

    string maybeFetch = (pet as Dog)?.Fetch() ?? "Cannot fetch";
    Console.WriteLine(maybeFetch);
}
```

Interfaces can be implemented by `class`, `struct`, `record`, and `enum` types alike.

---

## 3. Properties, Initializers, Indexers & Operators

Classes and structs support auto-properties (`get`, `set`, `init`, `private set`), custom accessors, `=>` computed properties, object/collection initializers, `this[...]` indexers, and operator overloading:

```csharp
class Rect {
    public int Id { get; init; }
    public int Width { get; set; }
    public int Height { get; set; }
    public int Area => this.Width * this.Height;
}

struct Vec2 {
    public float X;
    public float Y;
    public Vec2(float x, float y) { this.X = x; this.Y = y; }

    public float this[int idx] {
        get {
            if (idx == 0) { return this.X; }
            return this.Y;
        }
        set {
            if (idx == 0) { this.X = value; }
            else { this.Y = value; }
        }
    }

    public static Vec2 operator +(Vec2 a, Vec2 b) {
        return new Vec2(a.X + b.X, a.Y + b.Y);
    }
}

void Main() {
    var r = new Rect { Id = 1, Width = 4, Height = 5 };
    var v = new Vec2(1.0f, 2.0f) + new Vec2(3.0f, 4.0f);
    Console.WriteLine($"Area={r.Area}, v=({v[0]}, {v[1]})");
}
```

---

## 4. Value Types: `struct`, `record` & Tuples

### `struct` & `record`
- **`struct`**: Value semantics (copied on assignment), stack-allocated, structural `==` equality.
- **`record`**: Immutable data carriers supporting concise copy-with-update `with` expressions and automatic deconstruction.

```csharp
record User(string Name, int Level);

void Main() {
    var u1 = new User("Ada", 1);
    var u2 = u1 with { Level = 5 };
    Console.WriteLine($"{u2.Name} Lv.{u2.Level}");
}
```

### Value Tuples & Deconstruction
Tuples support named or positional fields, value equality, tuple swaps, nested deconstruction, and custom `Deconstruct(out ...)` methods:

```csharp
(int X, int Y) pt = (10, 20);
var (x, y) = pt;
(x, y) = (y, x); // Swap

var user = new User("Ada", 5);
var (uname, ulevel) = user; // Synthesized record Deconstruct
```

---

## 5. Algebraic & Numeric Enums

Crust supports **both** Rust-style tagged-union enums (with data payloads and methods) and C#-style numeric / `[Flags]` enums:

```csharp
// 1. Algebraic tagged union enum
enum Shape {
    Circle(float r),
    Rect(float w, float h),
    Empty;

    public float Area() => this when {
        Shape.Circle(r) => 3.14159f * r * r,
        Shape.Rect(w, h) => w * h,
        Shape.Empty => 0.0f,
    };
}

// 2. Numeric & [Flags] enum
[Flags]
enum Perms : byte {
    None = 0,
    Read = 1,
    Write = 2,
    Exec = 4,
    ReadWrite = Read | Write
}

void Main() {
    Shape s = Shape.Circle(2.0f);
    Perms p = Perms.Read | Perms.Exec;
    Console.WriteLine($"Area={s.Area()}, HasExec={p.HasFlag(Perms.Exec)}");
}
```

---

## 6. Generics, Closures & `using`

### Generics & Constraints
Generic classes and functions are monomorphized and support `where` constraints (`struct`, `class`, `unmanaged`, `notnull`, `new()`, base classes, and interfaces) plus null-safe `default(T)`:

```csharp
class Box<T> {
    public T Value;
    public Box(T v) { this.Value = v; }
}

T CreateAndTag<T>() where T : class, new() {
    return new T();
}
```

### First-Class Functions & Closures
Lambdas (`=>`) can capture and mutate local variables and are typed with `Func<...>` and `Action<...>`:

```csharp
int factor = 3;
Func<int, int> scale = x => x * factor;
Console.WriteLine(scale(5)); // 15
```

### Deterministic Disposal (`using` & `IDisposable`)
Types implementing the built-in `IDisposable` interface clean up deterministically in LIFO order when leaving scope via `using var` or `using (...)`, even on early `return` or `throw`:

```csharp
class Guard : IDisposable {
    public string Name;
    public Guard(string name) { this.Name = name; }
    public void Dispose() { Console.WriteLine($"Disposed {this.Name}"); }
}

void Main() {
    using var g = new Guard("Session");
    Console.WriteLine("Working...");
} // Guard.Dispose() runs automatically here
```

---

**Next:** [Memory & Concurrency →](memory-and-concurrency.md)
