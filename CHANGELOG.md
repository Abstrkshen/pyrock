# Changelog

The release workflow puts a version's section at the top of its GitHub release notes.

## Unreleased

- `docs/python-objects.md`: every place a program still works with Python objects (CPython boundaries), why pyrock
  does not compile everything, what a crossing costs (measured), the GIL and threads (compiled code holds the GIL: four
  threads take four times as long as one), and how to avoid each. 24 runnable examples in `docs/examples/python-objects/`;
  `verify.sh` checks they still report the diagnostics the page shows.

- `--standalone` (`build`, `run`; `standalone = true` in `pyrock.toml`): a hybrid program
  becomes one file that runs on a Linux x86_64 machine with no Python installed. The
  standard library and the packages the program imports are compiled to `.pyc`, zipped and
  appended to the executable, and the embedded interpreter starts isolated, importing only
  from the binary itself (nothing is extracted). Needs a static interpreter with built-in
  modules (`scripts/build_static_python.sh`); system libraries are linked from their static
  archives, so the binary depends only on the C library. Packages with native extension
  modules are refused. Python-Markdown as one 26 MB file runs at the speed of `python3`.
- A static interpreter (`Py_ENABLE_SHARED = 0`) given with `--python` is linked into the
  binary, as `python3` itself is. `scripts/build_static_python.sh SOURCE PREFIX` builds one
  (PGO + LTO, stdlib C modules built in, no download). Code that runs in CPython inside a
  pyrock binary then runs as fast as in `python3`: Python-Markdown went from 0.80x to 1.0x.
- A binary built with `--python X` loads X's own `libpython` (an rpath is recorded when it
  isn't in a system folder). Before, a uv or python-build-standalone build silently loaded
  the system's `libpython3.x.so` at run time.
- `pyrock.toml` in the program's folder or a parent sets defaults for `python`, `mode`,
  `fast-float`, `release`, `standalone` and `[run] compile` / `min-native-share`; flags on
  the command line win, and unknown keys are errors.
- `run --compile auto` (or `[run] compile = "auto"`): a program that would mostly call into
  CPython runs in the interpreter instead of being compiled, so it is never slower than
  CPython. The decision is cached like a build.
- Relative imports (`from .base import X`, `from . import util`, `from ..x import y`) of a
  module that can't be compiled natively import it through CPython under its absolute name,
  and the rest of the package stays native. Before, one such module made the whole package
  fall back (P100). A module whose code type inference rejects (P301/P303 inside it) now
  falls back the same way instead of failing the program.
- The CPython bridge is faster. In-place operators (`+=`, ...) on Python objects called
  `operator.iadd` through an import each time (about 1 us); they and every other operator
  now use the C API directly. Attribute names are interned once per call site, calls use
  vectorcall without building an argument tuple, and `obj.method(args)` is a single method
  call. A loop calling a CPython function went from 1,405 ns to about 230 ns per iteration;
  `d.get(k)` from 240 to 106 ns.
- A native list passed to CPython repeatedly (`statistics.fmean(xs)` in a loop) is converted
  once and reused while it and the Python copy are unchanged: 51 us to 10 us per call for
  1,000 floats.
- Rust and C functions taking `&[T]` / `&mut [T]` of numbers work directly on the memory of
  an `array.array`, numpy array, `bytearray`, `bytes` or `memoryview` instead of copying it in
  and writing it back: 1.7 s to 0.15 s for five passes over a million doubles.
- Fix: generated code depended on hash order (comprehension temporaries), so the same
  program could produce different Rust from run to run.
- `pyrock run` keeps a compile cache. When the program, the files it imports and the
  build settings haven't changed since its last build, `run` starts that executable straight
  away, without parsing, inferring or calling Cargo. With `--no-wait`, a changed program
  runs in CPython at once while it builds in the background (log in
  `.pyrock/<name>/build.log`), and the next `run` uses the new build. Without the flag, `run`
  still builds first. Measured on a 300-line simulation: 204 ms on a cache hit, the same as
  starting the executable directly, against 1.9 s for a rebuild.
- Fix: `range(self.attr)` (any bound that reads an attribute) inside a comprehension
  generated Rust that didn't compile.
- `math.dist` is native. Before, it went through CPython, and the untyped result spread to
  every variable computed from it: in a racing game's track code, 20 of 25 functions ended
  up bridged, and the program ran 8x slower than CPython.
- Fix: `math.hypot` now computes exactly as CPython 3.12. It used a simpler formula that gave
  a different last bit for 11,704 of 60,003 test cases, and `hypot(nan)` returned `0.0`.
- `min`, `max` and `sum` of a generator expression over ints, floats, strings or bools add
  up the items as the loop produces them, without building a list first.
- Unpacking a list or a `tuple[float, ...]` (`x, z = points[k]`) reads the items in place.
  Before, each unpack copied the sequence into a new heap allocation.
- `pyrock lib` exports classes (constructors, methods, properties, attribute getters and
  setters), optional values, and variants without trailing defaults; `--export-all` exports
  every compiled module. It infers in hybrid mode and emits only code that never reaches
  CPython, reporting the rest per function or module, so one CPython import no longer stops
  the whole library. Compiled loops in libraries poll the host's interrupt check
  (`rt::set_interrupt_check`). `pyrock-lib.json` is format 2.
- `pyrock lib <entry.py> --export MOD,...` writes a Rust library crate exposing those
  modules' top-level functions, plus `pyrock-lib.json` describing every export (types as
  JSON, effects, sources) and what wasn't exported and why. The crate has no PyO3, so a host
  with its own PyO3 version can wrap it. Values cross by copy (numbers, bool, str, None and
  lists, tuples and dicts of those). Library output is always native-only.
- `and`/`or` whose value is only tested for truth (`if`, `while`, `assert`, `not`, a
  conditional expression's test) compiles natively when its operands have different types,
  for example `if brake_force and abs(v) < 0.4:`. Before, native-only mode rejected it
  (P302) and hybrid mode boxed it as a Python object.
- `--fast-float` (build, run, bench): `x ** 2` and `x ** 3` on floats compile to
  multiplications instead of the C library's `pow`. On glibc the two disagree in the last
  bit for about 0.06% of squares, so this is opt-in; overflow still raises
  `OverflowError`. The game simulation goes from 4.55x to 8.39x CPython (its printed output
  is unchanged). The compile cache keeps fast and exact builds apart.
- Speed on the unmodified game simulation (8 AI cars, 120 s at 60 Hz): 4.55x CPython, up
  from 0.12x (with `math.dist` bridged) and 3.95x (with `math.dist` hand-replaced).
- `pyrock build --target wasm32-wasip1` compiles a native-only program to WebAssembly, for
  any WASI runtime. Generators aren't supported there, because WebAssembly can't switch
  stacks: creating one raises `RuntimeError`.
- The playground's Run starts the WebAssembly build pyrock made of the example, then runs
  the same source in CPython (Pyodide) and shows both times and whether the outputs match.
  Before, Run only used CPython. Code you edit still runs in CPython, since building needs
  Rust's compiler, and the page says so.

## v0.1.2 (2026-11-23)

### Speed

- Generator expressions passed to `tuple`, `list`, `set`, `frozenset`, `dict`, `sorted`,
  `sum`, `min`, `max` or `"...".join` compile to plain loops. Before, each one ran as a
  coroutine with its own 2 MiB stack, costing about 5 µs per call. The BPE tokenizer
  benchmark goes from 0.23x to 3.0x CPython.
- Other generators reuse coroutine stacks instead of mapping a new one each time.
- Every speed figure in the docs was re-measured at a named commit. Run
  `scripts/bench_all.sh` to repeat the measurements. CI now fails when a speedup drops well
  below its documented figure.

### Fixes

- `any()` and `all()` over a generator stop at the first item that decides the result, as
  in CPython. Before, they read the whole generator, so an infinite one hung.
- `isinstance` narrows a variable that can hold several classes: inside
  `if isinstance(v, A):`, `v.x` and `v.method()` use class `A`. This covers `elif`, `not`,
  `and`/`or`, `while`, conditional expressions and tuples of classes.
- Programs no longer fall back to Python objects everywhere in these cases:
  - `zip(obj.items, args)` in a recursive function;
  - methods overridden across a class hierarchy;
  - a recursive call inside a comprehension, such as
    `" ".join([c.show() for c in self.kids])`.
- `for x in []` compiles in more places.

### Command line

- `pyrock bench` reports a speedup only when both runs exit 0 and print the same output.
  Otherwise it fails and shows the failing run's error output.
- `bench --min-speedup X` fails when the speedup is below X, for use in CI.
- `bench` prints the CPU model only with `--hardware`.
- `--help` and `-h` print the usage and exit 0, after any command. An unknown command is
  reported as such.
- `explain` shows file paths relative to the current directory. A long record-type
  signature no longer widens every row of the table.

### Executables

- Source paths compiled into executables show your home directory as `~`.
- `PYROCK_SYS_PATH` replaces a hybrid executable's built-in `sys.path` at run time, so it
  can use another installation of the same Python version. The README explains what a
  hybrid executable needs on another machine.
- macOS: hybrid programs built with Xcode's `/usr/bin/python3` start. Before, they failed
  with `dyld: Library not loaded: @rpath/Python3.framework`.

### Website and examples

- The playground runs the compiler in the browser and highlights Python syntax. It draws
  programs that print SVG, HTML or PPM images, including animations.
- New playground programs: a ray tracer, a Lisp interpreter, maze search, flocking birds,
  double pendulums and an L-system plant.
- Examples live in one `examples/` tree: `tour`, `interop`, `packages`, `apps`, `graphics`
  and `playground`.

## v0.1.1 (2026-11-23)

- First published binaries: Linux x86-64 and arm64 (static), and macOS on Apple silicon,
  each smoke-tested before publishing; `install.sh`.

## v0.1.0 (2026-11-23)

- Tagged; the macOS build did not run, so v0.1.1 is the first complete release.
