# `range(self.x)` in a comprehension: the bound is a block expression in the generated
# `for` header and must be parenthesized (found compiling a racing game's track code).


class Track:
    def __init__(self, count):
        self.count = count
        self.heading = [k * 0.5 for k in range(self.count)]
        raw = self.heading[:]
        self.smooth = [sum(raw[(k + j) % self.count] for j in range(-1, 2)) / 3 for k in range(self.count)]
        self.pairs = {k: k * k for k in range(self.count)}
        self.odd = {k for k in range(self.count) if k % 2}


t = Track(5)
print(t.heading)
print(t.smooth)
print(t.pairs)
print(sorted(t.odd))
