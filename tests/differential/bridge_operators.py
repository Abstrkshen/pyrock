# Every binary, in-place and unary operator on objects that stay in CPython (they come
# from json.loads), through the C API directly instead of the `operator` module.
import json
from fractions import Fraction

n = json.loads("7")
m = json.loads("3")
f = json.loads("2.5")
print(n + m, n - m, n * m, n / m, n // m, n % m, n ** m, n & m, n | m, n ^ m, n << m, n >> m)
print(f + n, f - n, f * n, f / n, f // n, f % n, f ** m)
print(-n, +n, ~n, abs(-f), -f, abs(json.loads("-4")))

# In-place on numbers: a new object each time.
a = json.loads("10")
a += 5
a -= 3
a *= 4
a //= 5
a %= 7
a **= 3
a <<= 2
a >>= 1
a &= 0b1111111
a |= 0b100000000
a ^= 0b101
print(a)
b = json.loads("9")
b /= 2
print(b)

# In place on mutable objects: the same object, so aliases see the change.
lst = json.loads("[1, 2]")
alias = lst
lst += [3]
lst *= 2
print(lst, alias, lst is alias)
s = json.loads("[1, 2, 3]")
s = set(s)
t = s
s |= {9}
s &= {1, 9, 3}
s -= {3}
s ^= {1, 5}
print(sorted(s), t is s)
d = json.loads('{"x": 1}')
dd = d
d |= json.loads('{"y": 2}')
print(d, dd is d)

# Fractions and strings through the same operators.
q = Fraction(json.loads("1"), json.loads("3"))
q += Fraction(1, 6)
q *= 4
q **= 2
print(q, -q, abs(-q), q / 3, q // 1, q % Fraction(1, 2))
w = json.loads('"ab"')
w += "cd"
w *= 2
print(w, w % (), json.loads('"x%sy"') % "-")

# Errors are raised as in CPython.
def attempt(name, fn):
    try:
        fn()
    except Exception as e:
        print(name, type(e).__name__)


attempt("div0", lambda: n / 0)
attempt("floordiv0", lambda: n // 0)
attempt("mod0", lambda: n % 0)
attempt("add str", lambda: n + "a")
attempt("neg str", lambda: -json.loads('"a"'))
attempt("invert float", lambda: ~f)
attempt("matmul", lambda: n @ m)
