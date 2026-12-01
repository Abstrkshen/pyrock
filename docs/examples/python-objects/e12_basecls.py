import json


class Enc(json.JSONEncoder):
    def default(self, o):
        return str(o)


print(Enc().encode({"a": 1}))
