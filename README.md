# pyrock

An ahead-of-time compiler that turns ordinary, unannotated Python into readable Rust. It
infers generic function signatures, specializes each function for the concrete types it is
called with, and builds a native executable with Cargo. It explains every decision it makes.

Website: **https://abstrkshen.github.io/pyrock/**, with a [playground](https://abstrkshen.github.io/pyrock/play.html)
that runs the compiler in your browser, and runs the examples as pyrock compiled them
(to WebAssembly), timed against CPython. Releases: [github.com/Abstrkshen/pyrock/releases](https://github.com/Abstrkshen/pyrock/releases)

Status: **prototype.** Classes, closures, exceptions, native collections, generators and
async/await compile natively, as does Rust and C interop with structs, slices and callbacks.
52 of Python's 55 statement and expression kinds compile; on the standard library as it is,
64% of functions and methods are accepted ([docs/coverage.md](docs/coverage.md)).
The current state, with measured speedups and known differences, is in
[docs/status.md](docs/status.md); the history is in [docs/roadmap.md](docs/roadmap.md).
In hybrid mode (the default), anything that can't be compiled natively crosses into an
embedded CPython at an explicit, reported boundary. `--mode native-only` rejects those
boundaries instead.

## Installation

pyrock compiles your program to Rust and builds it with Cargo, so besides the `pyrock`
command it needs:

* a Rust toolchain ([rustup](https://rustup.rs); tested with Rust 1.96);
* Python 3 (tested with 3.12): pyrock parses with CPython's own `ast` module, and programs
  that use Python packages embed it, which needs the shared `libpython` (Debian/Ubuntu:
  `sudo apt install python3-dev`);
* a C compiler (`cc`) if your programs import `.c` files.

**Prebuilt binary** (Linux x86-64 and arm64, macOS on Apple silicon):

```sh
curl -fsSL https://raw.githubusercontent.com/Abstrkshen/pyrock/main/install.sh | sh
```

The script downloads the archive for your platform from the
[releases](https://github.com/Abstrkshen/pyrock/releases), checks its SHA-256 and installs
`pyrock` into `~/.local/bin` (`PYROCK_INSTALL_DIR` changes that, `PYROCK_VERSION=v0.1.0`
picks a release). You can also download an archive from the releases page yourself. The
Linux binaries are static and run on any distribution.

**From source** (any platform with Rust; tested on Ubuntu 24.04):

```sh
cargo install --git https://github.com/Abstrkshen/pyrock pyrock
# or, from a clone:
git clone https://github.com/Abstrkshen/pyrock.git && cd pyrock
cargo install --path crates/driver     # installs ~/.cargo/bin/pyrock
```

Check it with `pyrock --version`. The binary carries its runtime crate, so nothing else
from the repository is needed. The first build of any program compiles the runtime (and
PyO3 if needed) into `~/.cache/pyrock/target`, which takes a minute or two; later builds
take seconds.

A first program:

```sh
cat > fib.py <<'EOF'
def fib(n):
    return n if n < 2 else fib(n - 1) + fib(n - 2)

print(fib(30))
EOF
pyrock run fib.py            # build and run (the executable is .pyrock/fib/fib)
pyrock explain fib.py        # what was inferred and compiled natively
pyrock check fib.py --mode native-only
```

The [examples](examples/) show Rust and C imports, Python packages and larger programs.
Optional: `bash skills/install.sh` links an agent skill describing pyrock into Claude
Code, Codex and Cursor.

## Usage

```sh
pyrock check   main.py [--mode native-only]          # diagnostics only, no build (fast)
pyrock explain main.py [--format json]               # imports, inferred types, boundaries
pyrock run     main.py [--release] [--mode native-only] [--no-wait] [-- ARGS...]
pyrock build   main.py [--release] [--out DIR]       # prints the executable's path
pyrock build   main.py --mode native-only --target wasm32-wasip1   # WebAssembly (WASI)
pyrock emit    main.py [--out DIR]                   # write the Cargo project, don't build
pyrock bench   main.py [--runs N] [--min-speedup X]  # time against CPython
pyrock lib     main.py --export geo,sim [--out DIR]  # a Rust library of geo's and sim's functions
```

`main.py` is the program's entry file; the `.py`, `.rs` and `.c` files it imports from its
directory are compiled into the same executable. A typical session:

1. **`pyrock check main.py`** reports what can't compile, with a code and a reason for each
   problem (`main.py:12:5  P301  error: ...`). It doesn't build anything, so it is quick.
2. **`pyrock explain main.py`** shows how each import was resolved (Python, Rust, C or
   CPython), the generic signature inferred for each function, every specialization that was
   compiled (`native  add(a: int, b: int) -> int  add__int_int`), and the list of
   **CPython boundaries**: each line of your program that will run through Python.
3. **`pyrock run main.py`** builds and runs. Arguments after `--` go to your program. Output,
   exit status and the final `Kind: message` line of an uncaught exception match `python3`.
   When nothing changed since the last build (the program, the files it imports, the files
   next to them, the mode, the interpreter, the pyrock binary), `run` starts that build
   immediately without parsing or calling Cargo. **`--no-wait`** handles a changed program
   by running it in CPython right away and building in the background
   (`.pyrock/<name>/build.log`); the next `run` uses the new build.
4. **`pyrock run main.py --release`** turns on optimizations; use it to measure speed.
   **`pyrock bench main.py`** times the program against CPython. It reports a speedup only
   when both runs exit 0 and print the same output, and fails otherwise.

Options:

| Option | Effect |
|---|---|
| `--mode hybrid` (default) | Code that can't be compiled natively (Python packages, values without a single type) runs in an embedded CPython at a reported boundary |
| `--mode native-only` | Every boundary is an error instead. The executable doesn't link libpython and needs no Python to run |
| `--release` | Optimized build (Cargo's release profile) |
| `--fast-float` | `x ** 2` and `x ** 3` on floats become multiplications instead of calls to the C library's `pow`. Faster (8.4x CPython instead of 4.6x on a game simulation), but the last bit can differ from CPython: on glibc, `pow(x, 2)` and `x * x` disagree for about 0.06% of inputs. Overflow still raises. Recorded as `float_semantics` in `pyrock-report.json` |
| `--python PATH` | The interpreter used to parse, to embed, and whose `sys.path` the program sees. Pass a virtualenv's `python` to use its packages. The binary loads that interpreter's own `libpython` (an rpath is recorded when it isn't in a system folder). Code that runs in CPython is ~20% faster with a PGO/LTO-built interpreter such as uv's or python-build-standalone's than with Debian/Ubuntu's `libpython3.x.so`. A static interpreter (`Py_ENABLE_SHARED = 0`, e.g. one from `scripts/build_static_python.sh`) is linked into the binary instead, as `python3` itself is (see below) |
| `--out DIR` | Where `emit`/`build` write the Cargo project (default `.pyrock/<name>/` next to the source) |
| `--standalone` | `build`/`run`: one file that runs on a Linux x86_64 machine with no Python installed (below). Needs a static interpreter with built-in modules (`scripts/build_static_python.sh`) |
| `--compile auto` | `run`: compile the program only if at least `--min-native-share` (default 0.5) of its functions compile natively; otherwise run it with the interpreter (`python file.py`). Code that mostly calls into CPython (Markdown, tabulate) gets no faster compiled and can get slower, so this never makes a program slower than CPython. The decision is cached like a build. Default `--compile always` |
| `--min-native-share X` | `run --compile auto`: the share of functions (0 to 1) that must be native |
| `--target T` | `build` for a Rust target triple. `wasm32-wasip1` makes a `.wasm` file for a WASI runtime (wasmtime, Node, a browser shim like the playground's); the program must pass `--mode native-only`, and generators aren't supported there. Needs `rustup target add T` |
| `--format json` | `explain` as JSON, for tools |
| `--runs N` | `bench`: runs of each program (default 5); the median is reported |
| `--min-speedup X` | `bench`: exit 1 unless the native build is at least X times faster (for CI) |
| `--hardware` | `bench`: also print the CPU model |

**`pyrock.toml`.** Put defaults for a project in a `pyrock.toml` in the program's folder or
any parent folder (the nearest one applies, as with `Cargo.toml`). Flags on the command line
win over it, and an unknown key is an error, not ignored.

```toml
python = ".venv/bin/python"   # --python (relative to this file)
mode = "hybrid"               # --mode
fast-float = false            # --fast-float
release = true                # --release for build/run/emit
standalone = false            # --standalone: one file, no Python needed to run it

[run]
compile = "auto"              # --compile: "always" (default) or "auto"
min-native-share = 0.5        # --min-native-share
```

With `compile = "auto"`, `pyrock run` analyzes the program once (no Cargo) and runs it in the
interpreter when too little of it compiles natively, printing one line that says so; later
runs reuse that decision until a source file changes:

```
pyrock: running app.py in python3: 0 of 1 functions compile natively, below min-native-share = 0.5 ([run] compile = "auto" in /path/pyrock.toml)
```

**Static CPython.** A hybrid binary runs its bridged code and fallback modules in the CPython
it embeds, and how that CPython is built matters: Debian/Ubuntu's `libpython3.12.so` is not
PGO-optimized, so Python-Markdown ran at 0.80x of `python3` in a pyrock binary. Build a
static, PGO+LTO-optimized CPython once (nothing is downloaded; give it a source tree):

```sh
scripts/build_static_python.sh ~/src/Python-3.12.16 ~/.local/share/pyrock/cpython-3.12.16-static
```

and point pyrock at it (`--python .../bin/python3`, or `python = ".../bin/python3"` in
`pyrock.toml`). pyrock sees `Py_ENABLE_SHARED = 0` and links its `libpython3.12.a` into the
binary, as `python3` is linked: no `libpython*.so` dependency, the C API exported so the
stdlib's extension modules load, and a non-PIE executable (CPython's static objects aren't
position-independent, as in `python3` itself). Python-Markdown then runs at 1.0x of
`python3` (0.63 s against 0.63-0.66 s, from 0.80 s). Stdlib modules whose development headers
were missing when it was built (`ctypes`, `bz2`, `lzma`, `sqlite3`, ...) are absent from it;
the script lists the Debian packages that provide them.

**Standalone binaries.** `--mode native-only` binaries never needed Python. With
`--standalone` (or `standalone = true` in `pyrock.toml`), a hybrid program becomes one file
too: the Python code it runs in CPython (the standard library and every package or module it
imports outside it, found with `modulefinder`, each package whole) is compiled to `.pyc`,
zipped and appended to the executable, and its embedded interpreter starts isolated
(`PYTHONHOME`/`PYTHONPATH` ignored, no site-packages) with `sys.path` holding only the
binary itself, which `zipimport` reads in place. Nothing is extracted.

```sh
scripts/build_static_python.sh ~/src/Python-3.12.16 ~/.local/share/pyrock/cpython-3.12.16-static
pyrock build app.py --release --standalone --python ~/.local/share/pyrock/cpython-3.12.16-static/bin/python3
```

The interpreter must be static with the stdlib's C modules built in, which the script does
(`--standalone` says so otherwise). System libraries those modules use (OpenSSL, libffi,
zlib, SQLite, ...) are linked from their static archives when installed, so the binary needs
only the C library: Python-Markdown as one 26 MB file (4.5 MB of it Python code) depends on
`libc`, `libm` and `libgcc_s` alone and runs at the speed of `python3` (0.65 s against 0.63 s).
It needs a glibc at least as new as the build machine's. Packages with native extension
modules (numpy, ...) can't be imported from inside the binary: `--standalone` lists them and
stops. Modules imported only by name at run time (`importlib.import_module("x")` with no
`import x` anywhere) are bundled only when they belong to a package the program imports.

**What you get.** `.pyrock/<name>/` holds the generated `Cargo.toml` and `src/main.rs`
(readable Rust, one function per specialization, each with a comment pointing at its
Python line), `pyrock-report.json`, `pyrock.sourcemap.json` and, after a build, the
executable `.pyrock/<name>/<name>`. A native-only executable is self-contained: copy it to
another machine with the same OS and architecture and run it.

**Hybrid executables need the build machine's Python.** A hybrid executable loads
`libpython` of the same Python version it was built with, and starts CPython with the
build interpreter's `sys.path` (its standard library, its virtualenv's site-packages, the
source folder) compiled in. It runs as is where that Python and those packages are at the
same paths. Elsewhere, set `PYROCK_SYS_PATH` (a `:`-separated list that replaces the
compiled-in one) and, if the standard library lives elsewhere, `PYTHONHOME`. Compiled
modules keep their source path as `__file__`, as in CPython. Other source paths compiled
into a binary (in panic messages) show your home directory as `~`.

**Diagnostics.** Codes are grouped by kind: `P0xx` the source couldn't be read, `P1xx` a
construct pyrock doesn't support or a name problem, `P2xx` a CPython boundary (errors only
in native-only mode), `P3xx` types (`P301` is an operation CPython would reject with
`TypeError`). The full table is in [docs/subset.md](docs/subset.md#rejected-at-compile-time-diagnostic-codes).

**Environment.** `PYROCK_TARGET_DIR` moves the shared Cargo build cache (default
`~/.cache/pyrock/target`); `PYROCK_RUNTIME` points at a runtime crate to use instead of the
embedded one. At run time, `PYROCK_SYS_PATH` replaces a hybrid executable's compiled-in
`sys.path`.


### Library output (`pyrock lib`)

`pyrock lib main.py --export geo` (or `--export-all`) writes a Rust library crate
(`.pyrock/main-lib/`) for a host program that makes its own Python bindings (PRDK does). `main.py`
is only where the argument types come from: its calls are what gets compiled. The crate depends on
pyrock's runtime **without PyO3**, so it links into a program using any PyO3 version.

It exposes, as `pub fn`s, each specialization of the exported modules' top-level functions and
classes: constructors, methods, `@property` getters, and a getter and setter per attribute. A
parameter with a literal or module-level default also gets a variant without it. Values cross by copy
(numbers, `bool`, `str`, `None`, `T | None`, and lists, tuples and dicts of those); instances of
exported classes cross as shared handles. Every loop polls a host check every 1024 iterations
(`rt::set_interrupt_check`), so a host's deadline stops compiled loops too.

Inference runs in hybrid mode, but only code that never reaches CPython is emitted: a function, or a
whole module whose top-level code imports something from CPython, is left out and reported with the
reason, and the rest still compiles. `pyrock-lib.json` (format 2) lists every export with its types
as JSON and its effects, the classes with their members, the compiled modules and their files, the
pyrock version and float semantics, and what was not exported and why. Exports must not run on two
threads at once: hold one lock (CPython's GIL, for example) around every call.

## Imports: Python, Rust and C

A plain `import x` (or `from x import f`) is resolved next to the importing file, in this order:

| Found | What happens |
|---|---|
| `x.py` | Compiled natively as part of the same binary (functions, classes, module variables). Its module body runs once, at the first import. If it uses unsupported syntax, hybrid mode imports it through CPython instead and warns (P220). |
| `x.rs` | Linked into the binary with `#[path] mod`. `pub fn` with scalars, strings, `Vec`/slices (`&mut` written back), `Option`, tuples, `HashMap`, callbacks (`impl Fn`), `pub struct` handles with methods, and `Result` (errors raise). Crates via `// pyrock: dep`. |
| `x.c` | Compiled with the system C compiler (`cc` crate). Signatures come from `x.h` when it exists, otherwise from the non-static definitions in `x.c`. Scalars, strings, pointer+length arrays, `typedef struct` values and function pointers cross the boundary; `// pyrock: link` / `pkg-config` add libraries. |
| `x/__init__.py` | A package: its modules compile natively, with `import x.y`, `from x import y` and relative imports (`from .y import f`) inside it. |
| nothing | A CPython import at runtime: the stdlib, site-packages and C-extension packages (numpy, ...). The build interpreter's `sys.path` is embedded, so a venv works. |

```python
import json            # CPython
import geometry        # geometry.py, compiled natively
import vecmath         # vecmath.rs
import fastc           # fastc.c + fastc.h

print(vecmath.dot(1.5, 2.0, 3.0, 4.0), fastc.gcd(1071, 462))
print(json.dumps({"area": geometry.circle_area(2.0)}))
```

Arguments are converted with checks: a Python int that doesn't fit a C `int` raises
`OverflowError`, and a `str` containing NUL raises `ValueError`. Values returned from Python
(e.g. `json.loads("12")`) can be passed to Rust or C, and they are unboxed with the same
checks. See [examples/interop/imports/](examples/interop/imports/).

## Type annotations

Annotations are optional. Where present, they act as checked type information:

```python
def add(a: int, b: int) -> int:      # add(int, int) -> int
    return a + b

def add2(a, b: int) -> int:          # add2(A, int) -> int where Add(A, int, R): generic in `a` only
    return a + b

def parse(s: str) -> int:
    return json.loads(s)             # the Python object is unboxed to a native i64 here

count: int = json.loads("41")        # native i64 from here on
```

* **Python objects flowing into an annotated slot are unboxed.** This covers arguments,
  `return` values and `x: T = ...`. For `int`, `str` and `bool` the object must be exactly
  that type, otherwise `TypeError`. This is the one place pyrock enforces annotations, because
  converting silently would change behaviour. `float` annotations leave objects boxed: PEP 484
  lets an int stand in for a float, and turning `2` into `2.0` would change the output.
* **Native values keep their runtime type,** as in CPython: `scale(2, 3)` with
  `x: float, k: float` returns the int `6`. A mismatch, such as passing a `str` to `a: int`,
  is warning P307, not an error, because CPython doesn't enforce annotations either.
* `int`, `float`, `str`, `bool`, `None`, `object`/`Any` and string forward references are
  understood. On variables, container annotations (`parts: list[str] = []`,
  `REGISTRY: dict[str, Agent] = {}`, `best: Optional[str] = None`) give a still-empty
  container its element types. Other annotations are accepted and don't constrain anything.
* `typing`, `typing_extensions` and `__future__` imports used only in annotations are dropped,
  so they never touch CPython.

## The CPython bridge

* Values from CPython imports (stdlib, site-packages, numpy, ...) are Python objects; every
  operation on them goes through CPython, so they behave exactly as in Python.
* In hybrid mode, a variable that takes types pyrock can't unify (`x = 1; x = "s"`) is
  boxed as a Python object instead of rejected. (`int`/`float` mixes, `T | None` and dicts
  with fixed string keys stay native.)
* Native values passed to CPython keep working there: functions become callables, instances
  become objects, generators and coroutines become iterators and awaitables. Native
  functions can be called from CPython threads.
* Python exceptions keep their type and message (e.g.
  `json.decoder.JSONDecodeError: Expecting value...`).
* A program that embeds CPython holds the GIL while native code runs; CPython threads run
  while it waits. Programs without boundaries don't link libpython at all.

```console
$ pyrock explain examples/tour/06_generics.py
Inferred generic signatures
  add(A, B) -> R where Add(A, B, R)
  twice(A) -> R where Add(A, A, R)
  square(A) -> R where Mul(A, A, R)
  sum_squares(int) -> int
  fib(A) -> A where Lt(A, int), Sub(A, int, A), Add(A, A, A)

Specializations (reachable from module entry)
  twice(x: int) -> int              native  twice__int        effects: may_raise
  twice(x: float) -> float          native  twice__float      effects: pure
  add(a: str, b: str) -> str        native  add__str_str      effects: pure
  ...
$ pyrock run examples/tour/06_generics.py
```

## Examples

Everything runnable is in [examples/](examples/), grouped by what it shows; its README is
the index and covers setup:

| Folder | What's in it |
|---|---|
| [tour/](examples/tour/) | 23 small numbered programs, one idea each, checked against CPython |
| [interop/](examples/interop/) | Importing `.rs`, `.c` and `.py` files, and CPython modules |
| [packages/](examples/packages/) | pip packages (`huggingface_hub`, LangChain) through CPython |
| [apps/](examples/apps/) | A JSON API on asyncio, an AI pipeline with no CPython (tokenizer in Python, model in Rust, sampling in C), a raylib physics sim, an AI-agent server |
| [graphics/](examples/graphics/) | raylib windows, a platformer, live YOLO vision with OpenCV and ONNX Runtime |
| [playground/](examples/playground/) | The [browser playground](https://abstrkshen.github.io/pyrock/play.html)'s programs, including pictures and animations drawn from printed SVG, HTML and PPM |

Speed measurements are in [benchmarks/](benchmarks/) and [docs/status.md](docs/status.md).

## How it works

```
Python source ─► CPython ast (JSON protocol v1) ─► scope-resolved HIR
   ─► generic schemes (for explain)    ─► reachability-driven specialization
   ─► eligibility plan + effects       ─► Rust emitter ─► cargo ─► executable
```

| Crate | Role |
|---|---|
| `crates/frontend` | Runs `python3 -I` with [dump_ast.py](crates/frontend/src/dump_ast.py), resolves imports (.py / .rs / .c / CPython), extracts Rust and C signatures, and lowers to HIR |
| `crates/ir` | Spans, diagnostics, HIR, the type lattice |
| `crates/infer` | Operator table, definite assignment, generic schemes, specialization fixed point |
| `crates/analysis` | Call graph, recursion detection, effects, native/bridge tiers, and the CPython boundary list |
| `crates/codegen-rust` | One Rust function per specialization |
| `crates/runtime` | Python semantics in Rust (checked ints, floor/mod, float repr, exceptions, `int \| float`), collections, generators and coroutines (stackful, `corosensei`), `math`, FFI conversions, and the PyO3 bridge (`python` feature). Embedded in the `pyrock` binary |
| `crates/driver` | The `pyrock` CLI |
| `crates/playground` | The compiler as a WebAssembly module for the website's playground: takes `dump_ast.py`'s JSON (parsed by Pyodide in the browser) and returns `check`, `explain` and the generated Rust. The playground's Run uses the examples' own builds (`pyrock build --target wasm32-wasip1`) |

## Tests

```console
cargo test --workspace                 # unit + differential + golden + diagnostics
UPDATE_SNAPSHOTS=1 cargo test -p pyrock --test suites   # re-bless snapshots
bash examples/tour/run_all.sh          # every tour program vs CPython
bash examples/apps/run_all.sh          # the apps vs their expected output
bash scripts/readme_check.sh           # every example README's commands, verbatim
bash scripts/build_site.sh             # the playground: compiler as wasm, examples built to wasm and checked vs CPython
```

Progress towards compiling real backend, AI and GUI apps is tracked in
[docs/roadmap.md](docs/roadmap.md).

* `tests/differential/*.py`: each program is compiled and run, then compared with CPython
  on stdout, exit status and the final exception line.
* `tests/golden/*.py`: snapshots of the generated Rust and the `explain` output.
* `tests/diagnostics/*.py`: snapshots of `pyrock check` on rejected programs.
* `tests/interop/*/main.py`: programs that import Rust/C modules (CPython can't run these),
  compared against `expected.stdout` / `expected.stderr`.

## Benchmarks

`bash scripts/bench_all.sh` measures each benchmark against CPython with `pyrock bench`
and prints a table for the current commit. At commit `1c69939`, on an Intel Core 7 240H
with Python 3.12.3:

| Program | Speedup |
|---|---|
| `benchmarks/numeric_loop.py` (int and float loops, recursion) | 47.9x |
| `benchmarks/game_state_dicts.py` (game state in dicts) | 17.7x |
| `examples/apps/gui/headless.py` (300 balls, pairwise collisions) | 16.3x |
| `benchmarks/game_state_classes.py` (the same state in classes) | 11.8x |
| `examples/apps/ai/bench_bpe.py` (BPE tokenizer training, string-heavy) | 3.0x |
| `benchmarks/collections_bench.py` (word counts, sorting, a prime sieve) | 3.0x |

Times are in [docs/status.md](docs/status.md). They are wall-clock times including process
start, not a general speedup claim. Code that spends its time in Python packages
(LangChain, `huggingface_hub`, numpy) gives the same output but is no faster, since that
work still runs in CPython, and its executable needs the build machine's virtualenv. CI
fails when a speedup drops well below these figures.

More documentation:

* [docs/status.md](docs/status.md): the current state, measured speedups, known differences
* [docs/coverage.md](docs/coverage.md): how much of Python compiles, by construct and measured on real code
* [docs/imports.md](docs/imports.md): how to import Python, Rust, C and CPython modules
* [docs/how-it-works.md](docs/how-it-works.md): each compiler stage with real generated code
* [docs/python-objects.md](docs/python-objects.md): where Python objects still appear (every boundary), why pyrock can't compile everything, the GIL and threads, what each costs and how to avoid it, with runnable examples
* [docs/subset.md](docs/subset.md): the supported subset, known divergences and diagnostic codes
