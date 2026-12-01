#!/bin/sh
# Build a statically linked, PGO+LTO-optimized CPython for pyrock to embed.
#
# A hybrid pyrock binary runs every bridged operation and every fallback module in the
# CPython it embeds. Distribution packages usually ship that CPython as a shared
# `libpython3.x.so` built without profile-guided optimization: Debian/Ubuntu's runs
# Python code about 35% slower than their own `python3`, which links the interpreter in
# statically. When `--python` (or `python =` in pyrock.toml) names an interpreter built by
# this script, pyrock links its `libpython3.x.a` into the binary instead, as `python3` is.
#
# Usage: scripts/build_static_python.sh SOURCE_DIR PREFIX [JOBS]
#   SOURCE_DIR  an unpacked, unbuilt CPython source tree (e.g. Python-3.12.16 from python.org)
#   PREFIX      where to install it; the interpreter is PREFIX/bin/python3
#
# Nothing is downloaded. Optional stdlib modules need their development headers at build
# time or are left out (Debian/Ubuntu: libffi-dev for ctypes, libbz2-dev, liblzma-dev,
# libsqlite3-dev, uuid-dev, libreadline-dev, libncurses-dev, libgdbm-dev, zlib1g-dev,
# libssl-dev, libexpat1-dev). The build prints which modules it could not build.
set -eu

if [ $# -lt 2 ]; then
    echo "usage: $0 SOURCE_DIR PREFIX [JOBS]" >&2
    exit 2
fi
src=$(cd "$1" && pwd)
prefix=$2
jobs=${3:-$(nproc 2>/dev/null || echo 4)}
if [ ! -x "$src/configure" ]; then
    echo "$src is not a CPython source tree (no configure script)" >&2
    exit 1
fi
if [ -e "$src/Makefile" ]; then
    echo "$src has been built in place; use a clean source tree (out-of-tree builds need one)" >&2
    exit 1
fi
mkdir -p "$prefix"
prefix=$(cd "$prefix" && pwd)
build="$prefix.build"
rm -rf "$build"
mkdir -p "$build"
cd "$build"

# The stdlib's C extension modules are compiled into libpython3.x.a (MODULE_BUILDTYPE=static)
# instead of being separate lib-dynload/*.so files, so a binary that links the archive needs
# no file of this installation for them: that is what `pyrock build --standalone` relies on.
# _tkinter is left out: built in, every binary would depend on Tk and X11.
mkdir -p Modules
printf '%s\n' '# pyrock: extension modules are built in; no Tk in embedded binaries' '*disabled*' '_tkinter' > Modules/Setup.local

# --disable-shared: libpython3.x.a only, linked into each binary like `python3` is.
# --enable-optimizations --with-lto: profile-guided and link-time optimization (GCC writes
#   fat LTO objects, so the archive also links without LTO).
MODULE_BUILDTYPE=static "$src/configure" \
    --prefix="$prefix" \
    --disable-shared \
    --enable-optimizations \
    --with-lto \
    --without-ensurepip \
    --disable-test-modules
make -j"$jobs"
# A previous install's extension modules would linger in lib-dynload (make install adds,
# never removes); they are built in now.
rm -rf "$prefix"/lib/python3.*/lib-dynload
make install
# Archives that built-in modules link besides libpython (libmpdec for decimal, HACL for
# hashlib, expat for xml): MODLIBS names them relative to this build folder, which is
# removed below, so they are kept next to libpython (LIBPL), where pyrock looks for them.
libpl=$("$prefix/bin/python3" -c 'import sysconfig; print(sysconfig.get_config_var("LIBPL"))')
find Modules -name '*.a' -exec cp {} "$libpl"/ \;
rm -rf "$build"
echo
echo "Static CPython installed: $prefix/bin/python3"
echo "Use it with pyrock:  pyrock run app.py --python $prefix/bin/python3"
echo "or in pyrock.toml:   python = \"$prefix/bin/python3\""
