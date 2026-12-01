import threading


def work(n):
    s = 0
    for i in range(n):
        s = (s + i * i) % 1000003
    return s


out = []
ts = [threading.Thread(target=lambda: out.append(work(40000000))) for _ in range(4)]
for t in ts:
    t.start()
for t in ts:
    t.join()
print(len(out), out[0])
