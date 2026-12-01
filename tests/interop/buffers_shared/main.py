from array import array

import kern

# In place: another reference to the same memory sees the change, nothing is written back.
a = array("d", [1.0, 2.0, 3.0])
view = memoryview(a)
kern.scale_all(a, 2.0)
print(view.tolist(), a.tolist(), kern.total(a))

# A memoryview and a bytearray directly; bytearray changes in place.
ba = bytearray(b"abc")
kern.inc_u8(ba)
print(ba, kern.checksum(memoryview(ba)), kern.checksum(b"abc"))

# Element types: matching buffers are shared, others fall back to copying.
print(kern.sum_i32(array("i", [1, 2, 3])), kern.sum_i32(array("l", [4, 5, 6])), kern.sum_f32(array("f", [0.5, 1.5])))

# Lists and tuples are copied (a mutated list is written back); so is a non-contiguous view.
xs = [1.0, 2.0]
kern.scale_all(xs, 3.0)
print(xs, kern.total((1.5, 2.5)), kern.total(memoryview(a)[::2]))

# `Vec<T>` by value and `&mut Vec<T>` (can't be shared: it may be resized).
print(kern.doubled(array("q", [1, 2, 3])), kern.doubled([4, 5]))
fv = array("d", [1.0, 2.0])
kern.fill(fv, 9.0)
print(fv.tolist())

# A read-only buffer where a mutable one is needed raises, as with any sequence.
try:
    kern.inc_u8(b"abc")
except TypeError as e:
    print("TypeError")
