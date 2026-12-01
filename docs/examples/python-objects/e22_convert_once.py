import json


def score(text: str) -> int:
    rows = json.loads(text)
    ns: list[int] = []
    for r in rows:
        ns.append(int(r["n"]))
    best = 0
    for _ in range(50):
        total = 0
        for n in ns:
            total += n * 3 % 7
        best = max(best, total)
    return best


text = json.dumps([{"n": i} for i in range(20000)])
print(score(text))
