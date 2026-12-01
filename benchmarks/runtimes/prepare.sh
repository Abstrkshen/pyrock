#!/bin/sh
# Build the pyrock variants of every app, check each against python3, and write dataset.jsonl
# (reference = python3's output). See README.md.
#   bin/shared      pyrock, the default python3 (usually a shared libpython)
#   bin/static      pyrock, a static PGO+LTO libpython ($STATIC_PY)
#   bin/standalone  pyrock --standalone: one file, no Python needed
# Environment:
#   STATIC_PY     static interpreter from scripts/build_static_python.sh
#                 (default ~/.local/share/pyrock/cpython-3.12.16-static/bin/python3)
#   MARKDOWN_SRC  a Python-Markdown checkout (git clone https://github.com/Python-Markdown/markdown)
#                 (default vendor/Python-Markdown); without one the markdown record is skipped
# Nothing is downloaded.
set -eu
cd "$(dirname "$0")"
STATIC_PY=${STATIC_PY:-$HOME/.local/share/pyrock/cpython-3.12.16-static/bin/python3}
MARKDOWN_SRC=${MARKDOWN_SRC:-vendor/Python-Markdown}
export PATH="$HOME/.cargo/bin:$PATH"
command -v pyrock >/dev/null || { echo "pyrock is not on PATH" >&2; exit 1; }
[ -x "$STATIC_PY" ] || { echo "STATIC_PY=$STATIC_PY: no such interpreter (scripts/build_static_python.sh)" >&2; exit 1; }

apps="collatz nbody sieve wordfreq matmul fib_rec json_bridge bridge_call bridge_list"
if [ -d "$MARKDOWN_SRC/markdown" ]; then
    rm -rf apps/markdown/markdown
    cp -r "$MARKDOWN_SRC/markdown" apps/markdown/markdown
    # The document to convert: this repository's own README and import guide.
    cat ../../README.md ../../docs/imports.md > corpus.md
    apps="markdown $apps"
else
    echo "markdown: skipped (no Python-Markdown checkout at MARKDOWN_SRC=$MARKDOWN_SRC)" >&2
fi

: > dataset.jsonl
for app in $apps; do
    src=apps/$app/main.py
    mkdir -p apps/$app/bin
    cp "$(pyrock build "$src" --release --out apps/$app/.pyrock/shared)" apps/$app/bin/shared
    cp "$(pyrock build "$src" --release --python "$STATIC_PY" --out apps/$app/.pyrock/static)" apps/$app/bin/static
    cp "$(pyrock build "$src" --release --standalone --python "$STATIC_PY" --out apps/$app/.pyrock/standalone)" apps/$app/bin/standalone
    expected=$(python3 "$src")
    for v in shared static standalone; do
        got=$(apps/$app/bin/$v)
        [ "$got" = "$expected" ] || { echo "$app/$v differs from python3: $got" >&2; exit 1; }
    done
    # Warm `pyrock run --compile auto` (its decision and build are cached): runs measure steady state.
    pyrock run "$src" --release --compile auto > /dev/null
    python3 - "$app" "$expected" >> dataset.jsonl <<'PY'
import json, sys
app, expected = sys.argv[1], sys.argv[2]
kind = {"markdown": "cpython-heavy", "collatz": "native", "nbody": "native", "sieve": "native", "wordfreq": "native", "matmul": "native", "fib_rec": "native", "json_bridge": "bridge", "bridge_call": "bridge", "bridge_list": "bridge"}[app]
d = f"apps/{app}"
print(json.dumps({"id": app, "tags": [kind], "reference": {"text": expected},
    "input": {"python": f"python3 {d}/main.py", "shared": f"{d}/bin/shared", "static": f"{d}/bin/static",
              "standalone": f"{d}/bin/standalone", "auto": f"pyrock run {d}/main.py --release --compile auto"}}))
PY
    echo "$app: built, all variants print python3's output" >&2
done
