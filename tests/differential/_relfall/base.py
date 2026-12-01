# A class with a CPython base class: this module can't be compiled natively.
class Shape(dict):
    def area(self):
        return self["w"] * self["h"]


def describe(s):
    return "shape %d" % s.area()
