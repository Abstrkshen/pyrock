# Imports a module that falls back, with every relative form.
from . import base
from .base import Shape
from .fast import scale


def total(n):
    s = Shape(w=n, h=n)
    return base.describe(s), sum(scale([1, 2, 3], 2))
