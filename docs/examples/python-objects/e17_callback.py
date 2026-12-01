import re


def shout(m):
    return m.group(0).upper()


print(re.sub(r"[aeiou]", shout, "pyrock rocks"))
