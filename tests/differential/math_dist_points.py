# math.dist on points that inference only learns step by step (a list filled by
# append, variables reused for points of another tuple shape): stays native.
import math


def resample(control, step):
    dense = []
    n = len(control)
    for i in range(n):
        p, q = control[i], control[(i + 1) % n]
        for j in range(4):
            t = j / 4
            dense.append(tuple(a + (b - a) * t for a, b in zip(p, q)))
    total = sum(math.dist(dense[i], dense[(i + 1) % len(dense)]) for i in range(len(dense)))
    pts, acc, i, goal = [dense[0]], 0.0, 0, step
    while len(pts) < int(total / step):
        a, b = dense[i % len(dense)], dense[(i + 1) % len(dense)]
        seg = math.dist(a, b)
        if acc + seg >= goal:
            t = (goal - acc) / seg
            pts.append((a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t))
            goal += step
        else:
            acc += seg
            i += 1
    a, b = pts[0], pts[1]
    return len(pts), math.atan2(b[1] - a[1], b[0] - a[0])


print(resample([(0, 0), (10, 0), (10, 10), (0, 10)], 1.5))
