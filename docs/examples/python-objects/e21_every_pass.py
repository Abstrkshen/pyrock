import json


def score(text: str) -> int:
    rows = json.loads(text)
    best = 0
    for _ in range(50):
        total = 0
        for r in rows:
            total += int(r["n"]) * 3 % 7
        best = max(best, total)
    return best


text = json.dumps([{"n": i} for i in range(20000)])
print(score(text))
