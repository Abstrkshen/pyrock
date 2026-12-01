import json


def count(text: str) -> int:
    data: list[dict[str, int]] = json.loads(text)
    total = 0
    for row in data:
        total += row["n"]
    return total


print(count('[{"n": 1}, {"n": 2}]'))
