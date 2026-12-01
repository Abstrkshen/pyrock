# min/max/sum of a generator expression fold item by item (no list is built).
# The results must match CPython exactly, including which of equal items wins,
# compensated float summation and the empty-sequence error.


class Profile:
    def __init__(self, n):
        self.count = n
        self.speeds = [float((k * 37) % 11) + 0.5 for k in range(n)]

    def slowest_ahead(self, index, reach):
        return min(self.speeds[(index + j) % self.count] for j in range(0, reach + 1, 2))


p = Profile(20)
print([p.slowest_ahead(i, 6) for i in range(0, 20, 3)])

print(min(x for x in [0.0, -0.0]), max(x for x in [-0.0, 0.0]))
print(min(x * 2 for x in [3, 1, 2]), max(len(w) for w in "a bb ccc".split()))
print(min(w for w in ["pear", "apple", "fig"]), max(w.upper() for w in ["b", "a"]))
print(max(x > 2 for x in [1, 2, 3]), min(x > 0 for x in [1, 2]))
print(sum(0.1 for _ in range(10)), sum(0.1 for _ in range(10)) == 1.0)
print(sum([1e100, 1.0, -1e100, 1.0][i] for i in range(4)))
print(sum(i * j for i in range(5) for j in range(i) if (i + j) % 2))
print(sum(float(i) / 7 for i in range(-3, 4)))

try:
    print(min(x for x in [1, 2] if x > 5))
except ValueError as e:
    print("ValueError:", e)
try:
    print(max(x * 1.5 for x in [1.0, 2.0] if x > 5))
except ValueError as e:
    print("ValueError:", e)

print(min(x for x in range(5)) + max(x for x in range(5)))
