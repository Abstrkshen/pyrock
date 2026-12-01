import tempfile


def write():
    with tempfile.TemporaryDirectory() as d:
        return len(d) > 0


print(write())
