import statistics


def spread(xs):
    return statistics.pstdev(xs)


print(spread([1.0, 2.0, 4.0, 8.0]))
