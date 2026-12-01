# mode: native-only
# `and`/`or` whose value is only tested for truth compiles without boxing.
calls = []


class Flag:
    def __init__(self, name, value):
        self.name = name
        self.value = value

    def __bool__(self):
        calls.append(self.name)
        return self.value


def step(brake_force, vf, drive):
    # a float, a comparison and another comparison: float or bool
    if brake_force and abs(vf) < 0.4 and drive == 0:
        return "stop"
    return "go"


def pick(name):
    return None if name == "" else name


def describe(name):
    s = pick(name)
    if s and s.upper() == "A":
        return "a"
    return "other" if not (s or "") else "named " + s


def loop(n):
    total = 0.0
    i = 0
    while i < n and (total or i == 0):
        total += 0.5
        i += 1
    return total


print(step(1.5, 0.1, 0), step(0.0, 0.1, 0), step(2.0, 1.0, 0))
print(describe("a"), describe(""), describe("b"))
print(loop(4))

a, b, c = Flag("a", True), Flag("b", False), Flag("c", True)
if a and b or c:
    print("taken")
print(calls)
calls.clear()
print("yes" if (b or c) and a else "no", calls)
calls.clear()
assert a and c, "never"
print(not (b or b), calls)
try:
    assert 0.0 or "", "empty"
except AssertionError as e:
    print("AssertionError:", e)
