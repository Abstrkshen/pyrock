import random


def build(n):
    xs = []
    for i in range(n):
        xs.append(float(i))
    random.shuffle(xs)
    total = 0.0
    for x in xs:
        total += x * 0.5
    return total


random.seed(1)
print(build(100000))
