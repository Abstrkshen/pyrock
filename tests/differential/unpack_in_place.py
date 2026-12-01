# Unpacking a list or a variable-length tuple reads the items in place (no copy).
# Same results and the same length errors as CPython.


def make_points(n):
    # tuple(...) of a generator: a tuple[float, ...] as far as the compiler knows
    return [tuple(float(i * k) for k in (1, 2)) for i in range(n)]


points = make_points(4)
total = 0.0
for k in range(len(points)):
    px, pz = points[k]
    total += px * 10 + pz
print(total)

row = [1, 2, 3]
a, b, c = row
print(a + b * c)

for bad in ([1, 2, 3], [1]):
    try:
        x, y = bad
        print(x, y)
    except ValueError as e:
        print("ValueError:", e)

try:
    u, v, w = points[1]
except ValueError as e:
    print("ValueError:", e)
