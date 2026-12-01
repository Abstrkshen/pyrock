# `..` imports of a native module and of one that falls back.
from ..fast import scale
from ..base import Shape
from .. import base


def go():
    return scale([1.5, 2.5], 2), Shape(w=2, h=3).area(), base.describe(Shape(w=1, h=1))
