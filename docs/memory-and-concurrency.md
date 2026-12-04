[← Types & OOP](types-and-oop.md) · [README](../README.md) · [Next: Systems & C ABI FFI →](systems-and-ffi.md)

# Memory Management & Concurrency

Crust guarantees **zero stop-the-world GC pauses** through deterministic Automatic Reference Counting (ARC) paired with a cycle collector, and avoids viral `async` function coloring using lightweight VM fibers.

---

## 1. Deterministic ARC & Destructors

- **Value types (`struct`, `record`)** live directly on the stack with zero heap allocations.
- **Reference types (`class`, arrays, closures, tagged enums)** live on the VM-managed ARC heap. When the last strong reference leaves scope, the object is freed immediately—no background GC sweep required.
- **Destructors (`~ClassName()`)** run deterministically when an object is reclaimed, executing from derived class up to base class.

```csharp
class Resource {
    public string Name;
    public Resource(string name) { this.Name = name; }

    ~Resource() {
        Console.WriteLine($"Reclaimed: {this.Name}");
    }
}

void Main() {
    {
        var r = new Resource("Buffer");
        Console.WriteLine($"Live objects: {Memory.LiveObjects()}");
    } // `r` leaves scope and `~Resource()` runs right here
    Console.WriteLine($"After block: {Memory.LiveObjects()}");
}
```

---

## 2. Weak References & Cycle Collection

### Breaking Cycles with `weak` and `Weak<T>`
Use `weak T?` on parent/observer back-references so they do not keep target objects alive. Reading a `weak` reference automatically yields `null` once the target is reclaimed:

```csharp
class Node {
    public string Name;
    private weak Node? _parent;
    public Node? Child;

    public Node(string name) { this.Name = name; }

    public void Attach(Node child) {
        child._parent = this;
        this.Child = child;
    }

    public string ParentName() => this._parent?.Name ?? "<none>";
}
```

For arrays, structs, or generic containers, use the covariant `Weak<T>` wrapper (`new Weak<T>(obj)`), which exposes `.IsAlive` and `.Target` (`T?`).

### Bacon-Rajan Cycle Collector
If two objects form an unreachable strong reference cycle, Crust's iterative Bacon-Rajan cycle collector reclaims them automatically once the candidate threshold is reached, or on demand via `Memory.CollectCycles()`:

```csharp
int freed = Memory.CollectCycles();
Console.WriteLine($"Total cycles collected: {Memory.CyclesCollected()}");
```

---

## 3. Colorless Concurrency (`Task<T>` & `await`)

Crust runs concurrent tasks on a cooperative VM fiber scheduler. Because fibers yield transparently inside the VM, **any function can `await` a `Task<T>` without needing an `async` keyword**:

```csharp
int ComputeWork() {
    await Task.Delay(5);
    return 21;
}

void Main() {
    var t1 = Task.Run(() => ComputeWork());
    var t2 = Task.Run(() => 21);

    int[] results = await Task.WhenAll(t1, t2);
    Console.WriteLine($"Sum = {results[0] + results[1]}");

    // Race a slow task against a timeout
    var slow = Task.Run(() => {
        await Task.Delay(100);
        return "done";
    });
    int winnerIndex = await Task.WhenAny(slow, Task.Delay(10));
    Console.WriteLine($"First finished index: {winnerIndex}");
    await slow;
}
```

Tasks also expose `.IsCompleted`, `.IsFaulted`, `.Result`, `.Wait()`, and cooperative yielding via `Task.Yield()`. Exceptions thrown inside a task propagate cleanly to the caller on `await`.

---

## 4. Typed Channels (`Channel<T>`)

`Channel<T>` provides safe producer/consumer communication between fibers, supporting both unbuffered (`new Channel<T>()`) and bounded (`new Channel<T>(capacity)`) modes:

```csharp
void Main() {
    var jobs = new Channel<string>(4);

    var producer = Task.Run(() => {
        jobs.Write("parse");
        jobs.Write("compile");
        jobs.Write("verify");
        jobs.Complete();
    });

    foreach (string job in jobs) {
        Console.WriteLine($"Processed: {job.ToUpper()}");
    }
    await producer;
}
```

Available operations include `Write`, `TryWrite`, `Read`, `TryRead`, `ReadTimeout(ms)`, `Complete()`, `Count`, `Capacity`, and `IsCompleted`.

---

## 5. Multi-Core Workers (`Task.RunParallel`)

To utilize multiple CPU cores without compromising single-threaded ARC speed, `Task.RunParallel` runs closures on **isolated OS-thread worker VMs**. Inputs and results are deep-copied across thread boundaries (`Channel`, `Task`, and cyclic graphs are rejected at transfer), and workers inherit the active sandbox `PermissionPolicy`.

```csharp
int Fib(int n) {
    if (n <= 1) { return n; }
    return Fib(n - 1) + Fib(n - 2);
}

void Main() {
    var w1 = Task.RunParallel(() => Fib(20));
    var w2 = Task.RunParallel(() => Fib(21));

    int[] results = await Task.WhenAll(w1, w2);
    Console.WriteLine($"Parallel results: {results[0]}, {results[1]} (CPUs: {Task.CpuCount()})");
}
```

---

**Next:** [Systems & C ABI FFI →](systems-and-ffi.md)
