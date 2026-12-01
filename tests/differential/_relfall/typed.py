# Compiles in the frontend but can't be typed natively (a heterogeneous tuple sliced by a
# variable): the whole module runs through CPython instead of failing the program.
def tail(i):
    t = (1, 2, "x", 4.5)
    return t[i:]


def double(x):
    return x * 2
