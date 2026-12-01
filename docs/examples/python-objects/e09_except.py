import json


def load(s):
    try:
        return json.loads(s)
    except json.JSONDecodeError:
        return None


print(load("{"), load("[1]"))
