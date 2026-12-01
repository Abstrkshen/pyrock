import operator


def total(n):
    acc = 0
    for i in range(n):
        acc = operator.add(acc, i)
    return acc


print(total(1000000))
