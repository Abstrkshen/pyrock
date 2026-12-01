import re


def words(text):
    n = 0
    for m in re.finditer(r"\w+", text):
        n += len(m.group(0))
    return n


print(words("one two three"))
