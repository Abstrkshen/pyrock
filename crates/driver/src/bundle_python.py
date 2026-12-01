"""Bundle the Python code a standalone pyrock binary runs into one zip.

Run by the build interpreter (`pyrock build --standalone`):

    python -I bundle_python.py ENTRY ROOT OUT_ZIP

The zip is appended to the executable, whose embedded interpreter imports only from it
(`zipimport` reads it in place). It holds:

* the standard library (minus tests, IDLE, tkinter, turtledemo, lib2to3, ensurepip and
  `site-packages`), as unchecked-hash `.pyc` files;
* every package or module outside the standard library that the program imports (found by
  `modulefinder` from ENTRY, with ROOT and the interpreter's `sys.path` searched), whole: all
  of a package's modules (so a dynamic import inside it still works) as `.py` + `.pyc`, and its
  data files, for `importlib.resources`.

A package with native extension files (`.so`) can't be imported from a zip: it is reported and
nothing is written. Prints JSON: {"files": [bundled files outside the stdlib], "native": [...],
"modules": count, "skipped": [stdlib files that don't compile], "bytes": size}.
"""

import importlib._bootstrap_external as bootstrap
import importlib.util
import json
import modulefinder
import os
import sys
import sysconfig
import zipfile

STDLIB_SKIP = {"test", "idlelib", "tkinter", "turtledemo", "lib2to3", "ensurepip", "site-packages", "lib-dynload", "__pycache__", "venv"}
NATIVE_SUFFIXES = (".so", ".pyd", ".dylib")


def pyc(source: bytes, filename: str) -> bytes:
    code = compile(source, filename, "exec", dont_inherit=True, optimize=0)
    return bootstrap._code_to_hash_pyc(code, importlib.util.source_hash(source), checked=False)


def stdlib_entries(stdlib, skipped):
    for dirpath, dirnames, filenames in os.walk(stdlib):
        rel_dir = os.path.relpath(dirpath, stdlib)
        if rel_dir == ".":
            dirnames[:] = sorted(d for d in dirnames if d not in STDLIB_SKIP and not d.startswith("config-"))
        else:
            dirnames[:] = sorted(d for d in dirnames if d != "__pycache__" and d not in ("test", "tests", "idle_test"))
        for name in sorted(filenames):
            if not name.endswith(".py"):
                continue
            path = os.path.join(dirpath, name)
            rel = os.path.relpath(path, stdlib)
            with open(path, "rb") as f:
                source = f.read()
            try:
                yield rel[:-3] + ".pyc", pyc(source, rel)
            except SyntaxError:
                skipped.append(rel)


def top_level_roots(entry, root, stdlib):
    """The files and package folders outside the stdlib that the program imports."""
    path = [root] + [p for p in sys.path if p and os.path.abspath(p) != os.path.abspath(stdlib)]
    finder = modulefinder.ModuleFinder(path=path)
    finder.run_script(entry)
    entry_abs = os.path.abspath(entry)
    stdlib_abs = os.path.abspath(stdlib) + os.sep
    roots = {}
    for name, mod in finder.modules.items():
        file = getattr(mod, "__file__", None)
        if not file or name == "__main__":
            continue
        file = os.path.abspath(file)
        if file == entry_abs or file.startswith(stdlib_abs):
            continue
        top = name.split(".")[0]
        top_mod = finder.modules.get(top)
        top_file = os.path.abspath(top_mod.__file__) if top_mod is not None and getattr(top_mod, "__file__", None) else file
        if top_mod is not None and top_mod.__path__:
            roots[top] = ("package", os.path.dirname(top_file))
        else:
            roots.setdefault(top, ("module", top_file))
    return roots


def main():
    entry, root, out = sys.argv[1], sys.argv[2], sys.argv[3]
    stdlib = sysconfig.get_paths()["stdlib"]
    skipped, files, native = [], [], []
    entries = []
    for top, (kind, path) in sorted(top_level_roots(entry, root, stdlib).items()):
        if kind == "module":
            if path.endswith(NATIVE_SUFFIXES):
                native.append(path)
                continue
            with open(path, "rb") as f:
                source = f.read()
            name = os.path.basename(path)
            entries.append((name, source))
            entries.append((name[:-3] + ".pyc", pyc(source, path)))
            files.append(path)
            continue
        base = os.path.dirname(path)
        for dirpath, dirnames, filenames in os.walk(path):
            dirnames[:] = sorted(d for d in dirnames if d != "__pycache__")
            for name in sorted(filenames):
                full = os.path.join(dirpath, name)
                rel = os.path.relpath(full, base)
                if name.endswith(NATIVE_SUFFIXES):
                    native.append(full)
                    continue
                if name.endswith((".pyc", ".pyo")):
                    continue
                with open(full, "rb") as f:
                    data = f.read()
                entries.append((rel, data))
                files.append(full)
                if name.endswith(".py"):
                    try:
                        entries.append((rel[:-3] + ".pyc", pyc(data, full)))
                    except SyntaxError:
                        pass
    if native:
        print(json.dumps({"files": files, "native": native, "modules": 0, "skipped": skipped, "bytes": 0}))
        return
    count = 0
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as z:
        for name, data in stdlib_entries(stdlib, skipped):
            z.writestr(zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0)), data, compress_type=zipfile.ZIP_DEFLATED)
            count += 1
        for name, data in entries:
            z.writestr(zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0)), data, compress_type=zipfile.ZIP_DEFLATED)
            count += name.endswith(".pyc")
    print(json.dumps({"files": files, "native": [], "modules": count, "skipped": skipped, "bytes": os.path.getsize(out)}))


if __name__ == "__main__":
    main()
