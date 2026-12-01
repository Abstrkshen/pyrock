import statistics


def run(n):
    xs = [float(i % 100) for i in range(1000)]
    t = 0.0
    for _ in range(n):
        t += statistics.fmean(xs)
    return t


print(run(30000))
