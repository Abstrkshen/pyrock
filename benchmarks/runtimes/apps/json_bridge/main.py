import json


def build(n):
    rows = []
    for i in range(n):
        rows.append({"id": i, "name": "item" + str(i), "score": i * 0.5})
    return rows


total = 0
for round in range(400):
    text = json.dumps(build(2000))
    back = json.loads(text)
    total += len(text) + len(back)
print(total)
