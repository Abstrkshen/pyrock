---
name: pyrock
description: Use pyrock, an ahead-of-time Python → Rust compiler, to compile, run, explain and benchmark Python programs as native executables (including single-file standalone binaries that need no Python installed), and to write Python that imports local .py, .rs and .c files or CPython packages. Use when a task mentions `pyrock`, a `.pyrock/` folder, `pyrock.toml`, compiling or speeding up a Python script with Rust, shipping a Python program as one executable, calling Rust or C from Python without bindings, a diagnostic code like P143/P215/P301, `--mode native-only`, `--standalone`, or changing the pyrock compiler repo itself.
---

# Using pyrock

pyrock compiles ordinary, unannotated Python into readable Rust, builds it with Cargo and
produces a native executable. It infers the types of every function from how it is called,
and compiles one specialized copy per type combination (`add(1, 2)` → `add__int_int`).
Anything it can't compile natively runs in an embedded CPython at an explicit, reported
**boundary** (hybrid mode, the default). `--mode native-only` turns boundaries into errors.

`pyrock` must be on PATH: install a release with
`curl -fsSL https://raw.githubusercontent.com/Abstrkshen/pyrock/main/install.sh | sh`, or from source
with `cargo install --git https://github.com/Abstrkshen/pyrock pyrock`. Check with `pyrock --version`. The binary carries its runtime crate and
extracts it to `~/.cache/pyrock/runtime/<hash>/` on first use, so it works from anywhere
(`PYROCK_RUNTIME` overrides it with a runtime crate path).

## Commands

```sh
pyrock run main.py [--release] [--mode native-only] [--no-wait] [-- args...]   # build + run (cached)
#   --fast-float: x**2 / x**3 on floats as multiplication (faster; last bit may differ from CPython)
#   --compile auto [--min-native-share 0.5]: run in the interpreter instead when too little compiles natively
pyrock build main.py [--release] [--out DIR] [--standalone]   # prints the executable path
pyrock check main.py [--mode native-only]      # diagnostics only, no build (fast)
pyrock explain main.py [--format json]         # imports, inferred generics, specializations, boundaries
pyrock emit main.py --out DIR                  # write the Cargo project, don't build
pyrock lib main.py --export geo[,sim] [--out DIR]   # Rust library (no PyO3) + pyrock-lib.json
pyrock bench main.py --runs 5 [--min-speedup X]  # wall-time vs CPython; fails if either run fails or outputs differ
```

Global option: `--python PATH` selects the interpreter used for parsing, for embedding and
for `sys.path` (use a venv's python to get its packages). A hybrid executable embeds that
`sys.path`; `PYROCK_SYS_PATH` (`:`-separated) replaces it at run time. The binary loads that
interpreter's own `libpython` (rpath when it isn't in a system folder); a static interpreter
(`Py_ENABLE_SHARED = 0`) is linked into the binary instead (see "Choosing the interpreter").

## pyrock.toml

Defaults for a project live in `pyrock.toml` in the program's folder or the nearest parent
(as Cargo finds `Cargo.toml`). Command-line flags win; an unknown key is an error.

```toml
python = ".venv/bin/python"   # --python (a relative path is relative to this file)
mode = "hybrid"               # --mode
fast-float = false            # --fast-float
release = true                # --release
standalone = false            # --standalone

[run]
compile = "auto"              # "always" (default) or "auto"
min-native-share = 0.5        # auto: compile only if at least this share of functions is native
```

`compile = "auto"`: `run` analyses the program once (no Cargo) and, when less than
`min-native-share` of its functions compile natively, runs `python file.py` instead and says
so in one stderr line. The decision is cached in `.pyrock/<stem>/pyrock-cache-python.json`
until a source changes. Use it for code that mostly calls into CPython (Markdown, tabulate):
compiled, such code is no faster and can be slower.

## Choosing the interpreter

Everything a hybrid binary runs in CPython (bridged calls, fallback modules) runs in the
`libpython` of `--python`. Debian/Ubuntu's shared `libpython3.x.so` is not PGO-optimized:
Python-Markdown ran at 0.80x of `python3` in a pyrock binary. Better:

* uv's / python-build-standalone's CPython (`--python ~/.local/share/uv/python/.../bin/python3.12`):
  PGO+LTO shared library, ~0.93x.
* A static PGO+LTO interpreter built once with
  `scripts/build_static_python.sh SOURCE_DIR PREFIX` (in the pyrock repo; needs a CPython source
  tree, no download, ~10 min; install the `-dev` packages it lists first or modules like
  `ctypes`/`sqlite3` are left out): linked into the binary like `python3` itself, 1.0x. Its own
  `site-packages` starts empty: packages installed for the system Python aren't visible
  (install into it, or make a venv from it).

## Standalone binaries

`--mode native-only` binaries need no Python at all. `--standalone` (or `standalone = true`)
makes a hybrid program one file too: the stdlib and every package it imports (found with
`modulefinder`, each package whole) are compiled to `.pyc`, zipped and appended to the
executable; its interpreter starts isolated (no `PYTHONHOME`/`PYTHONPATH`/site-packages) with
`sys.path` = the binary, and nothing is extracted.

```sh
pyrock build app.py --release --standalone --python PREFIX/bin/python3   # PREFIX from build_static_python.sh
```

* Requires a static interpreter with the stdlib's C modules built in (what the script makes);
  otherwise `--standalone` refuses with an explanation.
* System libraries (OpenSSL, libffi, SQLite, zlib, ...) are linked from static archives, so
  `ldd` shows only libc/libm/libgcc_s. Needs a glibc at least as new as the build machine's.
* Size: about 25 MB (Markdown: 26 MB, 4.5 MB of it Python). Speed: as `python3`.
* Packages with native extension modules (numpy, ...) are refused with their file list.
  Modules imported only by name at run time (`importlib.import_module("x")`) are bundled only
  if they belong to a package the program imports.

Output layout: `.pyrock/<stem>/` next to the source holds `Cargo.toml`, `src/main.rs`,
`pyrock-report.json`, `pyrock.sourcemap.json` and, after `build`/`run`, the executable
`.pyrock/<stem>/<stem>`. Cargo artifacts go in the shared cache `~/.cache/pyrock/target`
(`PYROCK_TARGET_DIR` overrides). The first build anywhere compiles the runtime and PyO3,
which takes a minute or two. Later builds are fast.

Compile cache: `build`/`run` write `.pyrock/<stem>/pyrock-cache-<profile>.json`. A later
`run` whose sources, neighbouring file names, mode, interpreter and pyrock binary are
unchanged starts the old executable without parsing or Cargo. `run --no-wait` runs a changed
program in CPython immediately and builds in the background (`build.log`); delete the stamp
to force a rebuild.

Requirements: `cargo` on PATH (in a non-login agent shell, run `export PATH=$HOME/.cargo/bin:$PATH`
first), `python3` with `libpython3.x.so` (or a static interpreter, above) if the program uses
CPython, and a C compiler if it imports `.c` files.

## Recommended workflow

1. `pyrock check file.py`. Fix every `error` (see [references/diagnostics.md](references/diagnostics.md)).
2. `pyrock explain file.py`. Confirm which imports resolved where, and read the "CPython
   boundaries" list. Every listed line runs through Python at runtime.
3. `pyrock run file.py`, then compare with `python3 file.py`. Output is meant to be identical,
   including the final `Kind: message` line of an uncaught exception and exit status 1.
4. For speed, use `--release` and remove boundaries from hot loops. A program that passes
   `pyrock check --mode native-only` never touches CPython and doesn't link libpython.
5. If `explain` shows most functions bridged (the work happens in CPython packages), compiling
   won't help: use `--compile auto`, or just `python3`. To ship it as one file, use
   `--standalone` with a static interpreter.

## Imports in one table

`import x` / `from x import f` looks in the importing file's directory, in this order:

| Found | Result |
|---|---|
| `x.py` | Compiled natively into the same binary. Functions are specialized per call types, and the module body runs once. If it can't be compiled (a class with a CPython base class, a metaclass, `match`, ...) or type inference rejects its code (P301/P303 inside it), it falls back to CPython with warning P220 (hybrid) |
| `x.rs` | `#[path] mod`. `pub fn` with scalars, strings, `Vec`/slices (`&mut` written back; an `array.array`/numpy/`bytearray`/`memoryview` of numbers is shared, not copied), `Option`, tuples, `HashMap`, `impl Fn` callbacks, `pub struct` handles with methods, `Result` (Err → `RuntimeError`); crates via `// pyrock: dep` |
| `x.c` (+`x.h`) | Built with `cc`, called over FFI. Scalars, strings, pointer+length arrays, `typedef struct` values, function pointers; `// pyrock: link` / `pkg-config` |
| nothing | CPython import at runtime (stdlib, site-packages, numpy, ...) |

Packages next to the program (`app/__init__.py`) compile natively, including relative imports
(`from .models import Item`). A relative import of a package module that falls back goes
through CPython under its absolute name (`pkg.base`) and the rest of the package stays native
(hybrid; native-only reports P100). Other dotted names (`import os.path`) go to CPython. Imports
inside functions and `try`/`if` blocks work (`try: import x` / `except ImportError: x = None`).
`import *` is rejected. Full details and type tables are in [references/imports.md](references/imports.md).

Where Python objects (CPython boundaries) still appear, what each costs, the GIL/threads limits and how to avoid them:
`docs/python-objects.md` in the repo (runnable examples in `docs/examples/python-objects/`, checked by `verify.sh`).

## What compiles natively (short version)

Native means plain Rust with no Python objects: functions (recursion, defaults, keyword
args, `*args`/`**kwargs`), int (i64, overflow raises `OverflowError`), float, str, bool, None,
`T | None`, all operators, lists/dicts/sets/tuples with their methods, comprehensions,
unpacking, string methods and formatting, most builtins, `try`/`except`/`raise`, classes
(properties, dataclasses, inheritance, dunders, user exceptions), lambdas, closures,
decorators, module globals, generators (`yield`), and `async def`/`await` run by asyncio.

Bridged through CPython (hybrid only): anything touching an object from a CPython import
(stdlib, site-packages), `with` on Python context managers, `await` of Python awaitables,
and variables or returns with mixed types (boxed).

Not supported in either mode: classes with a CPython base class or a metaclass (keep them in
an imported `.py`, which falls back to CPython),
`import *`.

Not supported either: `match`, classes with a CPython base class such as `dict` or `pydantic.BaseModel`,
method decorators other than `@property`/`@staticmethod`/`@classmethod`/`@abstractmethod`/
`@functools.cached_property`.
On the standard library as it is, 64% of functions are accepted (`docs/coverage.md` in the repo).

See [references/language.md](references/language.md) for the precise subset, semantics and
the rewrites that make code compile.

## Writing Python for pyrock: key rules

* Put logic in top-level functions. Module-level variables can be read (and, with `global`,
  assigned) inside functions; they are typed global cells.
* Keep each variable to one type. `x = 0` then `x = "a"` boxes it (hybrid) or is P304
  (native-only). `int`/`float` mixes (`x = 0; x += 0.5`) stay native as `int | float`.
* Dicts with literal string keys (`{"x": 1.0, "hp": 3}`) compile to structs with one type
  per key; using them like generic dicts (`d[k]` with a variable key, `.items()`) keeps one
  value type for all keys instead.
* Return one type on every path. `None` on some paths is a native `T | None`; other mixes
  box the result (P215).
* Define a function before the module-level code that calls it (P144).
* Annotations are optional. `def f(a: int) -> str` is understood, and an `int`/`str`/`bool`
  annotation unboxes a Python object (e.g. `json.loads(...)`) into a native value, with a
  checked `TypeError`.
* Hot loops should use native values (ints, floats, strings, native lists/dicts, instances)
  and call native or Rust/C functions. Each CPython operation in a loop costs a bridge crossing,
  roughly 2-4x what the same operation costs inside CPython (a method call ~100 ns, an
  attribute read ~45 ns). Passing the same unchanged native list of numbers/strings to CPython
  repeatedly is cheap (the Python copy is reused); a changed list is copied again.

## Changing the pyrock compiler itself

See [references/developing.md](references/developing.md) for the crate map, test suites,
snapshot re-blessing and reinstalling the binary after compiler changes.
