def parse(s):
    if s.isdigit():
        return int(s)
    return s


v = parse("12")
print(v)
w = parse("ab")
print(w)
