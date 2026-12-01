# math.hypot and math.dist match CPython 3.12's vector_norm bit for bit (a scaled,
# compensated sum with a correction step), across magnitudes from subnormal to near
# overflow, and its NaN/infinity rules. A plain sqrt of squares differs in the last bit.
import math

SCALES = [1.0, 7.0, 0.001, 1e-300, 1e300, 1e154, 1e-154, 1e-310, 3e-320, 1e307, 2.0 ** -1022, 123456.789]


def run(n):
    r = 12345
    out = []
    for i in range(n):
        vals = []
        for k in range(4):
            r = (r * 1103515245 + 12345) % 2147483648
            m = (r % 1000003) / 1000003.0 - 0.5
            r = (r * 1103515245 + 12345) % 2147483648
            vals.append(m * SCALES[r % len(SCALES)])
        a, b, c, d = vals
        out.append(repr(math.hypot(a, b)) + " " + repr(math.hypot(a, b, c)) + " " + repr(math.hypot(a, b, c, d))
                   + " " + repr(math.dist((a, b), (c, d))) + " " + repr(math.dist([a, b, c], [d, c, a])))
    return out


for line in run(2000):
    print(line)
inf = float("inf")
nan = float("nan")
print(math.hypot(nan), math.hypot(nan, inf), math.hypot(3.0, nan), math.hypot(-inf, 2.0), math.hypot(), math.hypot(-4.0))
print(math.dist((1, 2), (4, 6)), math.dist((0.0,), (-5.0,)), math.dist([nan, 1.0], [0.0, inf]))
try:
    math.dist((1.0, 2.0), (1.0, 2.0, 3.0))
except ValueError as e:
    print("ValueError:", e)
