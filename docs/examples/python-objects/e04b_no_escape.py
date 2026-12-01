import json


def dump(n):
    rows = []
    for i in range(n):
        rows.append({"id": i, "score": i * 0.5})
    return json.dumps(rows)


print(len(dump(1000)))
