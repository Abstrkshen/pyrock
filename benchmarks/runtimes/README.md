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
| `collatz` | native | longest Collatz chain below 300,000 |
| `nbody` | native | 5-body float simulation, 200,000 steps, nested lists |
| `sieve` | native | prime sieve to 8 million |
| `wordfreq` | native | word counts in a dict over 1.5 million generated words, then a sort |
| `matmul` | native | 300x300 float matrix product on nested lists |
| `fib_rec` | native | recursive `fib(35)` as a class method |
| `json_bridge` | bridge | 400 rounds of `json.dumps`/`json.loads` on 2,000 native dicts |
| `bridge_call` | bridge | 3 million `operator.add` calls from a native loop |
| `bridge_list` | bridge | 30,000 `statistics.fmean` calls on a 1,000-float native list |

The score column (`correct`) is 1 for every target because each must print python3's output;
the targets differ in **latency** (the program's wall time), shown per record and in the
comparison. `report.py` turns the latencies into speedups.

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

Run `20261201-100256-pyrock-runtimes` (10 records, 5 repeats): Intel Core 7 240H (16 CPUs), CPython
3.12.3 (Ubuntu) and a static CPython 3.12.16. Every run printed python3's output. Median in ms,
speedup against python3, spread (max - min) across repeats:

| Record | python3 | pyrock-shared | pyrock-static | pyrock-standalone | pyrock-auto |
|---|---|---|---|---|---|
| markdown | 504 ±5% | 634 (0.79x) ±2% | 512 (0.99x) ±4% | 529 (0.95x) ±3% | 505 (1.00x) ±2% |
| collatz | 1554 ±1% | 68 (22.92x) ±5% | 65 (24.05x) ±6% | 64 (24.15x) ±9% | 68 (22.95x) ±10% |
| nbody | 774 ±10% | 111 (6.95x) ±16% | 116 (6.67x) ±14% | 115 (6.70x) ±4% | 118 (6.58x) ±9% |
| sieve | 412 ±38% | 95 (4.33x) ±33% | 72 (5.76x) ±44% | 72 (5.73x) ±43% | 70 (5.90x) ±7% |
| wordfreq | 431 ±4% | 309 (1.39x) ±5% | 302 (1.43x) ±2% | 306 (1.41x) ±4% | 305 (1.41x) ±2% |
| matmul | 852 ±2% | 118 (7.25x) ±11% | 116 (7.37x) ±6% | 119 (7.15x) ±4% | 120 (7.12x) ±5% |
| fib_rec | 1308 ±2% | 131 (9.99x) ±4% | 134 (9.76x) ±4% | 133 (9.81x) ±3% | 131 (9.97x) ±6% |
| json_bridge | 725 ±3% | 1050 (0.69x) ±3% | 798 (0.91x) ±3% | 795 (0.91x) ±2% | 1053 (0.69x) ±1% |
| bridge_call | 135 ±5% | 401 (0.34x) ±4% | 283 (0.48x) ±5% | 284 (0.47x) ±1% | 135 (1.00x) ±5% |
| bridge_list | 135 ±16% | 184 (0.74x) ±4% | 173 (0.78x) ±7% | 175 (0.77x) ±3% | 137 (0.98x) ±3% |

* Native programs run 1.4x (dict-heavy `wordfreq`) to 24x (`collatz`) faster, however the binary is
  linked. `sieve` varied a lot between repeats (the spread is a few tens of ms).
* Programs that run in CPython: Ubuntu's shared libpython costs about 20% (markdown 0.79x); the static
  PGO libpython removes it, and the standalone single file runs the same.
* Hot loops that call into CPython stay slower than CPython (0.47x to 0.91x with the static
  libpython): each bridged operation costs more than inside CPython.
* `--compile auto` ran `markdown`, `bridge_call` and `bridge_list` in `python3` (0.98x to 1.00x), and
  compiled the other seven. It compiled `json_bridge` too (0.69x, same as the shared build): its
  native share is above the default threshold even though the time goes to `json`. Lower
  `min-native-share`-style tuning would not help here; the policy counts functions, not time.
