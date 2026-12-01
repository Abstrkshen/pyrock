# Relative imports of modules that can't be compiled natively run through CPython
# under their absolute names, instead of failing the whole package.
import _relfall
from _relfall import slow
from _relfall.sub import deep

print(_relfall.VERSION)
print(_relfall.scale([1, 2, 3], 3))
print(slow.total(4))
print(deep.go())
print(_relfall.describe(_relfall.Shape(w=3, h=5)))
print(_relfall.typed.tail(1), _relfall.typed.double(21))
