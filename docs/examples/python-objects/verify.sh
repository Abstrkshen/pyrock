#!/bin/sh
# Checks that every example in docs/python-objects.md still reports the diagnostics the page shows.
# Usage: docs/examples/python-objects/verify.sh      (needs pyrock on PATH)
set -eu
cd "$(dirname "$0")"
fail=0
# file -> codes that `pyrock explain` must report (space separated); "native" = no boundary at all
expect() {
    f=$1; shift
    out=$(pyrock explain "$f" 2>&1 || true)
    for code in "$@"; do
        if [ "$code" = native ]; then
            if echo "$out" | grep -q 'P2[0-9][0-9]'; then echo "FAIL $f: expected no boundary"; fail=1; fi
        else
            if ! echo "$out" | grep -q "$code"; then echo "FAIL $f: missing $code"; fail=1; fi
        fi
    done
}
expect e01_import.py P200 P210
expect e02_loop_calls.py P200 P210 P215
expect e03_loop_native.py native
expect e04_escape.py P200 P210 P213 P214 P215
expect e04b_no_escape.py P200 P210
expect e04c_escape_fixed.py P200 P210 P212
expect e05_mixed_types.py P215
expect e06_mixed_var.py P215
expect e07_pyiter.py P200 P210 P214
expect e08_with.py P210 P216
expect e09_except.py P210 P215 P216
expect e10_getattr.py P210
expect e11_match.py P100
expect e12_basecls.py P100
expect e13_eval.py P100
expect e14_bigint.py native
expect e15_unbox.py P210 P212 P214 P215
expect e16_unbox_fixed.py P210 P212 P214
expect e17_callback.py P200 P210
expect e19_window_bridge.py P200 P210
expect e20_window_native.py native
expect e21_every_pass.py P210 P212 P214
expect e22_convert_once.py P210 P212 P214
# native-only turns mixed types into errors
pyrock check e05_mixed_types.py --mode native-only 2>&1 | grep -q P305 || { echo "FAIL e05 native-only: missing P305"; fail=1; }
pyrock check e06_mixed_var.py --mode native-only 2>&1 | grep -q P304 || { echo "FAIL e06 native-only: missing P304"; fail=1; }
# the 64-bit int limit
pyrock run e14_bigint.py 2>&1 | grep -q 'OverflowError' || { echo "FAIL e14: no OverflowError"; fail=1; }
if [ $fail = 0 ]; then echo "all examples report what python-objects.md says"; fi
exit $fail
