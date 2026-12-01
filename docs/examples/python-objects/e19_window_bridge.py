import statistics


def smooth(xs, k):
    out = []
    for i in range(len(xs) - k):
        out.append(statistics.fmean(xs[i:i + k]))
    return out


xs = [float(i % 97) for i in range(20000)]
r = smooth(xs, 200)
print(len(r), round(r[0], 3), round(r[-1], 3))
