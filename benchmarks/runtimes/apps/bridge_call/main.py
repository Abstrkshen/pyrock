import operator


def run(n):
    t = 0
    for i in range(n):
        t += operator.add(i, 1)
    return t


print(run(3000000))
