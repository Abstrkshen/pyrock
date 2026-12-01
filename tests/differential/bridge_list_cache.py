# A native list given to CPython repeatedly is converted once and reused while it is
# unchanged; any native change between calls must produce a fresh, correct copy.
import statistics


def means():
    xs = [float(i % 7) for i in range(50)]
    out = []
    for k in range(6):
        out.append(statistics.fmean(xs))
        if k == 2:
            xs[3] = 100.0
        if k == 3:
            xs.append(-5.0)
        if k == 4:
            xs.pop()
            xs.pop()
    return out


def strings():
    words = ["b", "a", "c"]
    seen = []
    for k in range(4):
        seen.append(" ".join(sorted(words)))
        seen.append(statistics.mode(words))
        if k == 1:
            words[0] = "z"
            words.append("a")
    return seen


def many_lists():
    # More lists than cache slots, used in turn.
    lists = [[float(j + i) for j in range(5)] for i in range(40)]
    total = 0.0
    for _ in range(3):
        for xs in lists:
            total += statistics.fmean(xs)
    lists[7][0] = 1000.0
    for xs in lists:
        total += statistics.fmean(xs)
    return total


def ints_and_bools():
    ns = [3, 1, 2]
    fs = [True, False, True]
    r = []
    for k in range(3):
        r.append(statistics.median(ns))
        r.append(statistics.fmean(fs))
        ns.append(k * 10)
        fs[0] = not fs[0]
    return r


print(means())
print(strings())
print(many_lists())
print(ints_and_bools())
