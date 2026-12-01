import json


def count(text):
    data = json.loads(text)
    total = 0
    for row in data:
        total += row["n"]
    return total


print(count('[{"n": 1}, {"n": 2}]'))
