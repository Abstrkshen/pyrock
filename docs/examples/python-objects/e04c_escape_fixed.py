import random


def build(n):
    xs = []
    for i in range(n):
        xs.append(float(i))
    total = 0.0
    for x in xs:
        total += x * 0.5
    ys = list(xs)            # only this copy goes to CPython
    random.shuffle(ys)
    return total, ys[0]


random.seed(1)
print(build(100000))
