def read(o, name):
    return getattr(o, name)


class P:
    def __init__(self):
        self.x = 3


print(read(P(), "x"))
