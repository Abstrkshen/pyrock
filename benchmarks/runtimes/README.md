# Runtime benchmarks (autobench)

The same Python programs run five ways and measured with `autobench`
(`autobench run start`), with `python3`'s output
as the reference: every timed run is also checked for the right answer.

| Target | What runs |
|---|---|
| `python3` | the default CPython |
| `pyrock-shared` | pyrock binary built with `python3` (usually linked to a shared `libpython3.x.so`) |
| `pyrock-static` | pyrock binary built with a static PGO+LTO interpreter (`scripts/build_static_python.sh`), libpython linked in |
| `pyrock-standalone` | `pyrock build --standalone`: one file, run with an empty environment |
| `pyrock-auto` | `pyrock run --compile auto`: compiled only when most of the program compiles natively |

| Record | Tag | Program |
|---|---|---|
| `markdown` | cpython-heavy | Python-Markdown converting this repository's README and `docs/imports.md` (40 KB) 30 times; the package runs in CPython |
| `collatz` | native | longest Collatz chain below 300,000: pure native code |
| `bridge_call` | bridge | 3 million `operator.add` calls from a native loop |
| `bridge_list` | bridge | 30,000 `statistics.fmean` calls on a 1,000-float native list |

## Running it

Needs `pyrock` and `autobench` on `PATH`, a static interpreter
(`scripts/build_static_python.sh SOURCE PREFIX`; `STATIC_PY` names it, default
`~/.local/share/pyrock/cpython-3.12.16-static/bin/python3`) and, for the `markdown` record, a
Python-Markdown checkout (`MARKDOWN_SRC`, default `vendor/Python-Markdown`, git-ignored;
`git clone https://github.com/Python-Markdown/markdown vendor/Python-Markdown`). Without one that
record is skipped. Nothing is downloaded by the scripts.

From the repository root, with autobench's default home (`~/.autobench`), so runs show up in
`autobench ui --root .` started there:

```sh
benchmarks/runtimes/prepare.sh       # build every variant, check it against python3, write dataset.jsonl
autobench schema save --input benchmarks/runtimes/schema-argv.json        # once: run a record's command line, no shell
autobench environment save --input benchmarks/runtimes/environment.json   # once: describe your machine (edit it first)
autobench run start benchmarks/runtimes/benchmark.json --repeats 5 --environment dev-linux-16cpu
autobench run get <run-id> --json | python3 benchmarks/runtimes/report.py  # per-program table with speedups
autobench ui --root .                # the runs, per-record outputs and machine load in the browser
```

A run records the benchmark path it was given, and the UI resolves it against its `--root`:
start runs and the UI from the same folder.

Targets run one at a time (`concurrency: 1`), and `prepare.sh` warms the `--compile auto`
cache, so the numbers are steady-state runs, including process start.

## Results

Run `20261201-094511-pyrock-runtimes`: pyrock 4eff48d, CPython 3.12.3 (Ubuntu) and a static
CPython 3.12.16, Intel Core 7 240H (16 CPUs), load about 1, power profile balanced. All 100
runs printed python3's output. Median of 5 repeats in ms, speedup against python3, and the
spread (max - min) across repeats:

| Record | python3 | pyrock-shared | pyrock-static | pyrock-standalone | pyrock-auto |
|---|---|---|---|---|---|
| markdown | 512 ±1% | 630 (0.81x) ±3% | 517 (0.99x) ±4% | 525 (0.98x) ±2% | 510 (1.00x) ±2% |
| collatz | 1561 ±1% | 66 (23.61x) ±17% | 66 (23.57x) ±13% | 66 (23.74x) ±10% | 67 (23.45x) ±11% |
| bridge_call | 133 ±3% | 401 (0.33x) ±2% | 284 (0.47x) ±1% | 286 (0.46x) ±2% | 141 (0.94x) ±6% |
| bridge_list | 133 ±2% | 179 (0.74x) ±2% | 167 (0.80x) ±4% | 172 (0.77x) ±6% | 136 (0.98x) ±5% |

* Native code is about 24x faster however the binary is linked (the spread there is a few
  milliseconds on a 66 ms run).
* Code that runs in CPython: Ubuntu's shared libpython costs about 20% (markdown 0.81x); the
  static PGO libpython removes it (0.99x), and the standalone single file runs the same.
* Hot loops that call into CPython stay slower than CPython (0.47x and 0.80x with the static
  libpython): each bridged operation costs more than the same operation inside CPython.
* `--compile auto` compiled `collatz` and ran the other three in `python3` (0.94x to 1.00x): the
  remaining cost is pyrock itself starting, checking its cache and starting `python3`, about
  2-8 ms per run, which shows on programs this short.
