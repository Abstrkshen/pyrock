# Where Python objects still appear, why, and how to avoid them

pyrock turns Python into Rust. Most of a program becomes plain Rust values (`i64`, `f64`,
`String`, `Vec<f64>`, structs) and runs at native speed. But some values stay **Python objects**:
real CPython objects that pyrock holds a reference to and talks to through the CPython C API.
Every operation on such an object crosses a **boundary**, and a boundary costs far more than the same
operation in plain Rust, and often more than in CPython itself.

This page lists **every place** a program can hit this, with a runnable example for each (all in
[examples/python-objects/](examples/python-objects/), outputs below are real `pyrock explain` / `check`
output), why it happens, what it costs, and how to avoid it. The rules of the supported language are in
[subset.md](subset.md); the diagnostic codes in
[skills/pyrock/references/diagnostics.md](../skills/pyrock/references/diagnostics.md).

* [1. Two kinds of values](#1-two-kinds-of-values)
* [2. Why pyrock does not compile everything](#2-why-pyrock-does-not-compile-everything)
* [3. How to see the boundaries in your program](#3-how-to-see-the-boundaries-in-your-program)
* [4. Every place a Python object appears](#4-every-place-a-python-object-appears)
* [5. What a boundary costs](#5-what-a-boundary-costs)
* [6. The GIL and threads](#6-the-gil-and-threads)
* [7. Recommendations](#7-recommendations)
* [8. Quick lookup: diagnostic to action](#8-quick-lookup-diagnostic-to-action)

## 1. Two kinds of values

| | Native value | Python object (`Obj`) |
|---|---|---|
| Examples | `x = 3`, `"abc"`, `[1.0, 2.0]` you built, an instance of your own class | the result of `statistics.pstdev(xs)`, a `re.Match`, a numpy array, anything a CPython module returned |
| In Rust | `i64`, `f64`, `String`, `Vec<T>`-like list, a struct | an owned reference to a CPython object (`rt::py::Obj`) |
| `a + b` | one machine instruction (checked for overflow) | a call into CPython (`PyNumber_Add`), a new object, a reference-count update |
| `x.attr` | a field read | a CPython attribute lookup |
| `for v in x` | a counted loop | CPython's iterator protocol, one call per item |

The two meet at the **boundary**. Native values are converted when they go to CPython (an `int` becomes a Python `int`
object), and Python objects are converted back only when you ask for it: an `int`/`str`/`bool` annotation
unboxes a Python object into a native value (checked: `TypeError` if it does not match). A Python object that is
not unboxed stays a Python object, and so does everything computed from it.

That last point is the whole problem: **it spreads.** The result of a bridged call is an object; anything you
compute from it with `+`, `[]`, `.attr`, `for` is a bridged operation producing another object. One call to a
library in the middle of a hot loop can turn the whole loop into bridged operations (see [e02](#42-p215-an-object-spreads-through-the-code)).

## 2. Why pyrock does not compile everything

There are four separate reasons. They need different fixes, so it matters which one applies.

**1. The code is not Python source: it is C.** `statistics` is Python, but `re`, `json`'s speedups, `math`'s
internals, `socket`, `numpy`, `pandas`, `PIL` and most of what makes Python useful are C extensions or wrap
them. There is no Python code to translate. pyrock can only call them, so their return values are Python
objects by definition. (`math` on native numbers is the exception: pyrock implements it natively, with
CPython's errors.)

**2. The code is Python, but dynamic in a way a compiler cannot close.** Compiling a function to Rust means
choosing a Rust type for every variable *before the program runs*. pyrock infers them from how functions are
called and compiles one copy per type combination (`add(1, 2)` becomes `add__int_int`). That works for
the large part of Python that is, in practice, used in a typed way. It cannot work where the type depends on a
run-time value or on code pyrock cannot see:

* a variable that holds an `int` on one path and a `str` on another (no single Rust type; **boxed**, P215);
* `getattr(o, name)` with a computed name, `eval`/`exec` without a namespace, `globals()`/`locals()`,
  metaclasses, a class that inherits from a CPython class (`json.JSONEncoder`, `threading.Thread`, `dict`).

**3. Not implemented yet.** `match`, `type X = ...`, `except*`, complex numbers, decorators other than the
supported ones. These are engineering work, not impossibilities. They are P100 errors in both modes (in an
imported `.py`, hybrid mode falls back to importing the whole module through CPython, P220).

**4. Different semantics on purpose.** A native `int` is a 64-bit integer. Python's is unbounded.
pyrock raises `OverflowError` instead of silently promoting (see [e14](#47-the-int-is-64-bits)), because a
promoted value would have to become an object.

The consequence: **hybrid mode (the default) always works** (anything pyrock cannot compile runs in
CPython at a reported boundary), and **`--mode native-only` refuses to build** instead, which is the way to
guarantee a hot path has no objects at all.

## 3. How to see the boundaries in your program

```sh
pyrock explain app.py                       # imports, inferred types, native vs bridge, every boundary with line:column
pyrock explain app.py --format json         # the same for tools
pyrock check   app.py --mode native-only    # turns every boundary into an error: "this code has no Python objects"
pyrock bench   app.py --runs 5 --release    # wall time against CPython, outputs compared
```

Reading `explain` (from [e01](examples/python-objects/e01_import.py)):

```text
Specializations (reachable from module entry)
  bridge  spread(xs: list[float]) -> object  spread__list_float       effects: calls_python

CPython boundaries
  e01_import.py:1:1  P200  runtime import of `statistics`  [<module>]
      no .py/.rs/.c of that name next to the source: CPython import
  e01_import.py:5:12  P210  statistics.pstdev(...)  [spread(list[float])]
      CPython attribute lookup + call
```

* **`native`** specialization: pure Rust. **`bridge`**: touches Python objects.
* Each boundary line is a **place the program crosses into CPython**: `file:line:column`, the code, the
  function and argument types it was compiled for.

The goal is not zero boundaries. It is **no boundary inside a hot loop.**

## 4. Every place a Python object appears

Each entry: the code, what pyrock reports, why, the cost, and the way out.

### 4.1 P200 / P210: calling anything from a CPython module

[e01_import.py](examples/python-objects/e01_import.py):

```python
import statistics

def spread(xs):
    return statistics.pstdev(xs)

print(spread([1.0, 2.0, 4.0, 8.0]))
```

```text
P200  runtime import of `statistics`        (the import itself)
P210  statistics.pstdev(...)  [spread(list[float])]   (the attribute lookup + the call)
```

**Why:** a module pyrock did not compile is a CPython module. Importing it happens at run time through the
interpreter, and the result of calling into it is a Python object.

**Cost:** in the measurements below one bridged call costs roughly 150-250 ns (look the name up, convert each argument to
a Python object, call, convert the result). Fine once; ruinous 3 million times
(see [e02](#42-p215-an-object-spreads-through-the-code)).

**Avoid:**
* Call it once, outside the loop, on a whole collection, not once per element.
* For arithmetic, use the operator: `a + b`, not `operator.add(a, b)`; `sum(xs) / len(xs)`, not `statistics.fmean(xs)`;
  `math.sqrt` on native numbers is native already.
* If the module is yours, put a `.py` of that name next to the program: it is compiled natively.
* For a hot kernel, write it in Rust or C and import the `.rs`/`.c` file: see [imports.md](imports.md).

### 4.2 P215: an object spreads through the code

[e02_loop_calls.py](examples/python-objects/e02_loop_calls.py) calls a library function inside a loop:

```python
import operator

def total(n):
    acc = 0
    for i in range(n):
        acc = operator.add(acc, i)
    return acc

print(total(1000000))
```

```text
P215  variable `acc` holds int and object   [total(int)]
      boxed as a Python object (no common native type)
P210  operator.add(...)                     [total(int)]
```

`acc` starts as a native `int` (`0`), then receives a Python object (the result of `operator.add`). It has no
single native type, so it is **boxed**: from then on `acc` is a Python object, and `acc = operator.add(acc, i)`
has to convert `i` and `acc` to objects every iteration.

The native version, [e03_loop_native.py](examples/python-objects/e03_loop_native.py) (`acc = acc + i`), is one
native specialization with no boundaries.

| | time (1,000,000 iterations, `pyrock bench --release`) |
|---|---|
| CPython | 69 ms |
| `acc = operator.add(acc, i)` (bridged) | 187 ms (**0.37x**, slower than CPython) |
| `acc = acc + i` (native) | 2.7 ms (**28x** faster) |

**Why it is slower than CPython:** CPython runs `operator.add` as one C call. pyrock does the same call *plus* the
conversions on both sides.

**Avoid:** keep the value native: use the operator or a native function, and let library results enter the loop only after you
convert them (4.5).

### 4.3 P215: a value with two types

Two forms, both from [e05](examples/python-objects/e05_mixed_types.py) and [e06](examples/python-objects/e06_mixed_var.py):

```python
def parse(s):
    if s.isdigit():
        return int(s)       # int on this path
    return s                # str on this one
```

```python
def f(flag):
    x = 0
    if flag:
        x = "text"          # same variable, now a str
    return x
```

```text
hybrid:       P215  return value is int or str   -> boxed as a Python object
              P215  variable `x` holds int and str -> boxed
native-only:  P305  parse(str) returns both int and str
              P304  `x` in f(bool) is bound to both int and str
```

**Why:** Rust needs one type per variable and per return. `int | str` has no Rust type, so the value is boxed.

**Not a problem** (these stay native, no object): `T | None` (a Rust `Option<T>`), `int | float` (a native
`Num` with exact int/float semantics), a list of instances of different classes (a closed union), a dict with
literal string keys (a struct). Mixed element types in a list give `list[object]`: the list is native, its
elements are objects.

**Avoid:** one type per variable and per return. Return `None` for "no value" instead of a different type; use two
names for two kinds of data; return a tuple `(kind, value)` instead of either type.

### 4.4 P214 / P212 / P213: operations on a Python object

Once you hold an object, `for`, `[]`, `+`, `.attr` on it are each a CPython call. From
[e07_pyiter.py](examples/python-objects/e07_pyiter.py):

```python
import re

def words(text):
    n = 0
    for m in re.finditer(r"\w+", text):     # P214: the iterator is a Python object
        n += len(m.group(0))                # P210: m is a Python object
    return n
```

| Code | Operation on a Python object | Per use |
|---|---|---|
| P210 | attribute (`m.group`), method call, calling it | CPython lookup + call |
| P211 | builtin applied to it (`len(m)`) | CPython builtin call |
| P212 | subscript/slice (`x[i]`), item or attribute assignment, a container escaping to CPython | `__getitem__` / `__setitem__` |
| P213 | operator or comparison (`a < b`, `a + b`) | CPython rich comparison / number protocol |
| P214 | `for v in x` | the iterator protocol: one call per item |

**Avoid:** convert once, then work natively (4.5).

### 4.5 The conversion point (what to do about results from CPython)

You cannot stop a library from returning an object. You *can* choose where it becomes native. Two measured examples.

**(a) Convert a result once, compute many times.**
[e21_every_pass.py](examples/python-objects/e21_every_pass.py) reads `rows` (a Python list of dicts from
`json.loads`) in every one of 50 passes: every access is a bridged subscript.
[e22_convert_once.py](examples/python-objects/e22_convert_once.py) copies the numbers into a native `list[int]`
first, and the 50 passes run natively:

```python
rows = json.loads(text)
ns: list[int] = []
for r in rows:                  # still bridged, but once, not 50 times
    ns.append(int(r["n"]))
best = 0
for _ in range(50):
    total = 0
    for n in ns:                # native
        total += n * 3 % 7
    best = max(best, total)
```

| (20,000 rows, 50 passes) | CPython | pyrock | vs CPython |
|---|---|---|---|
| e21: read the Python list every pass | 220 ms | 284 ms | **0.78x** |
| e22: convert once | 145 ms | 82 ms | **1.77x** |

**(b) Annotations unbox scalars only.** `x: int = ...`, `-> int`, `-> str`, `-> bool` turn a Python object into a
native scalar, with a checked `TypeError`. They do **not** turn a Python list or dict into a native one:
[e16_unbox_fixed.py](examples/python-objects/e16_unbox_fixed.py) annotates `data: list[dict[str, int]] = json.loads(text)`
and `explain` still reports P214 and P212 on it, because `data` is still the Python list. To get a native
list you have to build one: the loop in (a).

### 4.6 P216 / P217: `with`, `except`, `await` on Python things

[e08_with.py](examples/python-objects/e08_with.py) and [e09_except.py](examples/python-objects/e09_except.py):

```python
with tempfile.TemporaryDirectory() as d:        # P216: a Python context manager
    ...

try:
    return json.loads(s)
except json.JSONDecodeError:                     # P216: an exception class from CPython,
    return None                                  #       matched with isinstance through CPython
                                                 # P215: the return is "object or None"
```

* `with` on a Python context manager (`open`, locks, temp files) and `except SomeLibraryError` are bridged.
  `with` on **your own class** with `__enter__`/`__exit__`, and `except` of your own or builtin exceptions, are native.
* `await` of a Python awaitable, `async with` and `async for` on Python objects (P217) hand control to asyncio:
  native `async def` bodies run natively, but each await of a Python awaitable suspends and resumes through it.

**Avoid:** these are not hot: a `with open(...)` around a loop costs two calls. Keep the *work between* the
awaits and inside the `with` native.

### 4.7 Builtins with no native version (P210)

`getattr`, `setattr`, `open`, `type`, `vars`, ... have no native version. [e10_getattr.py](examples/python-objects/e10_getattr.py):

```text
P210  getattr(...)  [read(P, str)]    builtin without a native implementation: CPython builtin
```

`print(..., file=)` and `bytes` literals (`b"..."`) are CPython too. **Avoid** `getattr` with a name known at
write time (`o.x`); use a dict or an `if`/`elif` chain for dispatch; take `bytes` from `open(...).read()` once.

### 4.8 A native value passed to CPython

Passing a native value to a CPython function converts it, and what you pass can be **kept or changed** by Python:

* ints, floats, strings, bools, `None` become Python values (copied).
* a native **list, dict or set** that can reach CPython is built as a **Python object from the moment it is created**
  (the *escape rule*), so both sides see the same object and Python can mutate it, as in CPython. A few read-only
  consumers (`json.dumps`, `statistics.*`, ...) receive a copy instead.
* a **function** becomes a Python callable, and CPython calls its *all-`object` specialization*: the
  native function runs with every argument as an object ([e17_callback.py](examples/python-objects/e17_callback.py):
  `re.sub(pattern, shout, text)`, where `shout(m)` takes a `re.Match`).
* an **instance** of your class becomes a `native_object`: Python reads fields, calls methods (all-`object`
  specializations), assigns scalar fields, and gets the same Python object back each time.
* **generators** become Python iterators, **coroutines** awaitables.

**The trap:** the escape is decided **per variable, not per line**. A list that reaches CPython *anywhere* in the
function is a Python list *everywhere*, from its creation, including the loops before the call.
[e04_escape.py](examples/python-objects/e04_escape.py):

```python
xs = []
for i in range(n):
    xs.append(float(i))        # P210: xs is a Python list, so append is a CPython call
random.shuffle(xs)             # the call that makes xs escape
total = 0.0
for x in xs:                   # P214: iterating a Python list
    total += x * 0.5           # P213: and total (boxed, P215) is now an object too
```

pyrock reports nine boundary lines here (three P215 among them), and `xs` and `total` are boxed. One call turned a fully native loop into
object operations. The read-only consumers (`json.dumps`, `statistics.*`) are the exception: they get a copy, so
[e04b_no_escape.py](examples/python-objects/e04b_no_escape.py) (a list of dicts passed to `json.dumps`) keeps the
list native and reports only the `dumps` call.

**Avoid:** hand CPython a **copy**, so the escape is confined to the copy
([e04c_escape_fixed.py](examples/python-objects/e04c_escape_fixed.py)): `ys = list(xs); random.shuffle(ys)`. Now
`explain` lists only the `shuffle` call and one subscript; `xs` and `total` are native. (The total time barely
moves in that example, 0.64x to 0.87x, because `random.shuffle` itself dominates it, but the loops are native.)
Build data for libraries in a separate function; pass scalars and strings rather than containers when you can.

### 4.9 Whole modules that cannot be compiled (P100, then P220)

A construct pyrock does not compile ([e11 `match`](examples/python-objects/e11_match.py),
[e12 `class Enc(json.JSONEncoder)`](examples/python-objects/e12_basecls.py), [e13 `eval(src)`](examples/python-objects/e13_eval.py)):

```text
e11_match.py:2:5   P100  error: statement `Match` is not supported yet
e12_basecls.py:4:1 P100  error: class `Enc` with a base class that is not a natively compiled class is not supported yet
                         keep this class in a module that is imported through CPython
e13_eval.py:2:12   P100  error: `eval()` without an explicit namespace is not supported yet
```

In the **main file**, P100 is an error. In a **local module you import**, hybrid mode runs the *whole module* through
CPython instead (warning P220), so **one unsupported statement turns every function in that module into Python
objects**. Only that one module, though: the others stay native.

**Avoid:** isolate the unsupported code into its own small module (`legacy.py`), so the rest of the code stays
native. Rewrite `match` as `if`/`elif`. Pass a namespace to `eval(src, {})`.

### 4.10 The specialization limit (P310)

pyrock compiles one copy of a function per combination of argument types. More than **16** combinations for one
function and hybrid mode shares a single all-`object` copy for the rest (native-only reports an error). It only happens for
functions called with many different type combinations. **Avoid** by calling it with fewer distinct type combinations.

### 4.11 The int is 64 bits

[e14_bigint.py](examples/python-objects/e14_bigint.py) computes `25!`:

```text
OverflowError: int result does not fit in the 64-bit int subset (pyrock: arbitrary precision is not implemented yet)
```

This is a **deliberate divergence**, not a boundary: the program stays native and refuses to be silently wrong.
Python objects are the alternative (a Python `int` has no limit), so the way out is to do that computation in CPython
(a module imported through CPython) or in floats. See the divergence table in [subset.md](subset.md#known-divergences-documented-tested-where-possible).

## 5. What a boundary costs

Measured on one laptop (Intel Core 7 240H, `pyrock bench --release`, median of 3, CPython 3.12.3 from Ubuntu with a
*shared* `libpython`). A boundary costs more with Ubuntu's shared libpython than with a static one built with PGO+LTO
(`scripts/build_static_python.sh`; 20-30% less in the benchmark in [../benchmarks/runtimes/](../benchmarks/runtimes/)).

| Program | What it does | pyrock vs CPython |
|---|---|---|
| [e03](examples/python-objects/e03_loop_native.py) | 1M additions, native | **28x faster** |
| [e02](examples/python-objects/e02_loop_calls.py) | the same, through `operator.add` | **0.37x** (2.7x slower) |
| [e20](examples/python-objects/e20_window_native.py) | moving average of 20,000 windows, `sum(xs[i:i+k]) / k` | **2.37x faster** |
| [e19](examples/python-objects/e19_window_bridge.py) | the same, `statistics.fmean(xs[i:i+k])` | **0.39x** (2.6x slower) |
| [e21](examples/python-objects/e21_every_pass.py) | reads a Python list in each of 50 passes | **0.78x** |
| [e22](examples/python-objects/e22_convert_once.py) | converts once, then native | **1.77x faster** |
| [e04](examples/python-objects/e04_escape.py) / [e04c](examples/python-objects/e04c_escape_fixed.py) | a list handed to `random.shuffle`, without / with a copy | 0.64x / 0.87x (`shuffle` dominates both) |
| [e15](examples/python-objects/e15_unbox.py) | one `json.loads`, 2 rows | 0.99x (no change: nothing hot) |

Two facts follow:

1. **A bridged operation is slower than the same operation in CPython**, because it does the same C call plus
   conversions. Speedups come only from code that *stops* being Python objects.
2. **A boundary outside a hot loop costs about nothing.** e15 and
   [e04b](examples/python-objects/e04b_no_escape.py) run at the same speed as CPython (0.99x, 1.00x). The cost is
   per crossing, so the number of crossings inside loops is what to count.

## 6. The GIL and threads

pyrock embeds CPython in the same process. All of it runs **under the GIL**:

* Compiled code holds the GIL while it runs. The runtime's shared state (module globals, stdout, the
  exception-class registry) depends on it to be sound. Native functions can be called from CPython threads.
* **Python threads therefore do not run native code in parallel.** They interleave only while compiled code
  waits (I/O, `sleep`, `join`, the event loop). This is listed as a divergence in [subset.md](subset.md): CPython threads
  would interleave during a long loop, native code does not.

Measured ([e18_t1.py](examples/python-objects/e18_t1.py), [e18_t4.py](examples/python-objects/e18_t4.py): each thread runs
a 40-million-iteration native loop):

| | 1 thread | 4 threads | 4 threads / 1 thread |
|---|---|---|---|
| CPython | 3.7 s | 22.2 s | 6.0x (threads *hurt*: contention) |
| pyrock, compiled | 0.32 s | 1.24 s | **3.8x**: the four loops run one after the other |

So pyrock is 11-18x faster here because the loop is native, **not because the threads run in parallel**: four threads
take four times as long as one. If you need parallel work today:

* **Processes**: split the work and run several copies of the compiled program (a shell, `subprocess`, a job runner),
  each on its own slice. Separate processes share no GIL. (Not measured here.)
* **Rust that spawns its own threads**: an imported `.rs` file may use `std::thread` or `rayon`. Its threads run in
  parallel with each other and never touch a Python object. The call itself is made from compiled code, which holds
  the GIL, so other Python threads wait until it returns. (Not measured here.)
* **Do not expect** more Python threads to speed up compiled loops.

Releasing the GIL around fully native functions, and a parallel Rust runtime for threaded work, are possible
extensions. They are **not implemented**.

## 7. Recommendations

Ordered by payoff.

1. **Measure first.** Run `pyrock explain` and `pyrock bench --release` before changing anything. Boundaries outside hot loops
   do not matter (e04, e15).
2. **Keep hot loops free of CPython calls.** Use operators and builtins, not `operator.add`/`statistics.fmean`
   (e02 vs e03: 0.37x to 28x; e19 vs e20: 0.39x to 2.37x).
3. **Convert once, then compute natively.** Copy a Python result into a native list/dict/instance a single time
   (e21 vs e22: 0.78x to 1.77x). Annotate scalars (`-> int`, `x: int = ...`) to unbox them.
4. **One type per variable and per return** (P215/P304/P305). `T | None`, `int | float`, a union of your own classes
   and a literal-key dict stay native.
5. **Call libraries on whole collections**, once, not once per element.
6. **Fence off what pyrock cannot compile** in its own module (a `match`, a class deriving from a CPython class),
   so only that module is a Python object.
7. **Put hot kernels in a `.rs` or `.c` file** next to the program ([imports.md](imports.md)): no objects, typed
   signatures, you get native speed for any algorithm.
8. **Use `--mode native-only` as a gate** in tests for the functions that must not touch Python: it turns every
   boundary into a compile error, and a program that passes it never links `libpython`.
9. **For parallelism use separate processes or a Rust `.rs` file that spawns its own threads** (section 6), not Python threads.
10. **If the program is mostly CPython, let `--compile auto` decide.** With `pyrock.toml`'s `compile = "auto"` a program whose
    native share is low runs in the interpreter, where the bridge cost does not exist (see the README).

## 8. Quick lookup: diagnostic to action

| You see | It means | Do this |
|---|---|---|
| `P200` | a CPython module is imported | call it outside hot loops; replace with operators, a `.py`, or a `.rs`/`.c` |
| `P210` in a loop | attribute/method/call on a Python object, or a builtin with no native version | hoist it out; use a native equivalent; convert the object once (4.5) |
| `P211` | builtin applied to a Python object | annotate to unbox, or convert once |
| `P212` | subscript/assignment on a Python object, or a container escaping to CPython | build native containers from the data once; build library arguments in a separate function |
| `P213` | operator/comparison involving a Python object | unbox the operand first |
| `P214` | `for` over a Python iterable | convert to a native list once |
| `P215` | a value with two types, or a Python object in a native variable | one type per variable/return; separate names |
| `P216` / `P217` | `with` / `except` / `await` on Python things | fine if not hot; keep the body native |
| `P220` | a local `.py` is imported through CPython because it cannot be compiled | fix the first blocker the note shows, or isolate it |
| `P100` | unsupported construct | rewrite (`match` to `if`/`elif`); isolate in its own module |
| `P231` | a Rust/C struct handle passed to CPython | pass its fields |
| `P304` / `P305` (native-only) | the same mixed types as P215, as errors | one type per variable/return |
| `P310` | more than 16 type combinations for one function | call it with fewer type combinations |
| `OverflowError: int result does not fit in the 64-bit int subset` | a result passed 64 bits | use floats, or compute in CPython |
| threads do not speed up | the GIL | use processes (section 6) |
