//! CPython bridge (design section 8), built on PyO3.
//!
//! * One interpreter per process, initialised by `init` with an explicit
//!   `sys.path` captured at build time.
//! * `Obj` owns a `Py<PyAny>`; every operation attaches to the interpreter
//!   only for its own duration, so long native loops never hold it.
//! * Python exceptions become `Exc` with CPython's qualified type name.
//! * Native stdout is flushed before every bridge call and the embedded
//!   interpreter runs unbuffered, so output from both sides stays ordered.

use crate::exc::{Exc, PyResult};
use crate::Str;
use pyo3::basic::CompareOp;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString, PyTuple};
use std::cell::RefCell;
use std::sync::Mutex;

/// An owned reference to a CPython object.
pub struct Obj(Py<PyAny>);

impl Clone for Obj {
    fn clone(&self) -> Self {
        Python::attach(|py| Obj(self.0.clone_ref(py)))
    }
}

fn to_exc(py: Python<'_>, e: PyErr) -> Exc {
    let ty = e.get_type(py);
    let name = ty.qualname().map(|s| s.to_string()).unwrap_or_else(|_| "Exception".into());
    let module = ty.module().map(|s| s.to_string()).unwrap_or_default();
    let kind = if module.is_empty() || module == "builtins" { name } else { format!("{module}.{name}") };
    let msg = e.value(py).str().map(|s| s.to_string()).unwrap_or_default();
    let mut x = Exc::new(kind, msg);
    x.origin = Some(std::rc::Rc::new(Obj(e.value(py).clone().into_any().unbind())));
    x
}

/// The Python exception object carried by `e`, if it came from CPython.
fn origin(e: &Exc) -> Option<&Obj> {
    e.origin.as_ref().and_then(|o| o.downcast_ref::<Obj>())
}

/// `except <builtin name>` for an exception that came from CPython:
/// decided by `isinstance` (None when `e` is native or `base` is not a builtin).
pub(crate) fn exc_matches_builtin(e: &Exc, base: &str) -> Option<bool> {
    let o = origin(e)?;
    Python::attach(|py| {
        let cls = py.import("builtins").ok()?.getattr(base).ok()?;
        o.bind(py).is_instance(&cls).ok()
    })
}

/// Python exception instance for `e` (the original object, or a new
/// instance of the builtin class named by `e.kind`).
pub fn exc_obj(e: &Exc) -> PyResult<Obj> {
    if let Some(o) = origin(e) {
        return Ok(o.clone());
    }
    with(|py| {
        let builtins = py.import("builtins")?;
        let cls = match builtins.getattr(e.name()) {
            Ok(c) if crate::exc::is_builtin(e.name()) => c,
            _ => builtins.getattr("Exception")?,
        };
        if e.msg.is_empty() {
            return cls.call0().map(own);
        }
        // KeyError's message is the key's repr: recover the key itself.
        if e.name() == "KeyError" {
            if let Ok(k) = py.import("ast")?.getattr("literal_eval")?.call1((e.msg.as_str(),)) {
                return cls.call1((k,)).map(own);
            }
        }
        cls.call1((e.msg.as_str(),)).map(own)
    })
}

/// `except <python class or tuple>` (e.g. `json.JSONDecodeError`).
pub fn exc_matches(e: &Exc, cls: &Obj) -> PyResult<bool> {
    let o = exc_obj(e)?;
    with(|py| o.bind(py).is_instance(cls.bind(py)))
}

/// `raise <python object>`: an exception instance or class.
pub fn raise(o: &Obj) -> Exc {
    Python::attach(|py| to_exc(py, PyErr::from_value(o.bind(py).clone())))
}

/// `with` statement: `type(cm).__enter__(cm)`.
pub fn enter(cm: &Obj) -> PyResult<Obj> {
    with(|py| {
        let b = cm.bind(py);
        b.get_type().getattr("__enter__")?.call1((b,)).map(own)
    })
}

/// `with` statement exit. `err` is the exception leaving the body, if any;
/// returns whether `__exit__` suppressed it.
pub fn exit(cm: &Obj, err: Option<&Exc>) -> PyResult<bool> {
    let r = exit_call(cm, "__exit__", err)?;
    with(|py| r.bind(py).is_truthy())
}

/// `type(cm).__aenter__(cm)` (the awaitable).
pub fn aenter_call(cm: &Obj) -> PyResult<Obj> {
    with(|py| {
        let b = cm.bind(py);
        call_special(b, "__aenter__", vec![]).map(own)
    })
}

/// Call `__exit__` / `__aexit__` with the exception leaving the body.
pub fn exit_call(cm: &Obj, method: &str, err: Option<&Exc>) -> PyResult<Obj> {
    let exc = match err {
        Some(e) => Some(exc_obj(e)?),
        None => None,
    };
    with(|py| {
        let b = cm.bind(py);
        let r = match exc {
            None => call_special(b, method, vec![py.None().into_bound(py), py.None().into_bound(py), py.None().into_bound(py)])?,
            Some(x) => {
                let v = x.bind(py);
                call_special(b, method, vec![v.get_type().into_any(), v.clone(), v.getattr("__traceback__")?])?
            }
        };
        Ok(own(r))
    })
}

/// `bool(o)` for a Python object.
pub fn is_true(o: &Obj) -> PyResult<bool> {
    with(|py| o.bind(py).is_truthy())
}

/// Run `f` attached to the interpreter, mapping Python errors to `Exc`.
#[inline]
fn with<R>(f: impl FnOnce(Python<'_>) -> pyo3::PyResult<R>) -> PyResult<R> {
    crate::io::flush();
    Python::attach(|py| f(py).map_err(|e| to_exc(py, e)))
}

impl Obj {
    fn bind<'py>(&self, py: Python<'py>) -> &Bound<'py, PyAny> {
        self.0.bind(py)
    }
}

fn own(b: Bound<'_, PyAny>) -> Obj {
    Obj(b.unbind())
}

/// Start the embedded interpreter. `paths` are prepended to `sys.path`
/// (entry directory first, then the build interpreter's search path).
pub fn init(script: &str, paths: &[&str]) {
    // SAFETY: called once at program start, before any other thread exists.
    unsafe { std::env::set_var("PYTHONUNBUFFERED", "1") };
    Python::initialize();
    let r = with(|py| {
        let sys = py.import("sys")?;
        let sys_path = sys.getattr("path")?;
        // The build interpreter's `sys.path` (its stdlib, its virtualenv's
        // site-packages, the source folder), unless PYROCK_SYS_PATH replaces
        // it: the binary then runs with another installation of the same
        // Python version.
        let over = std::env::var("PYROCK_SYS_PATH").ok();
        let sep = if cfg!(windows) { ';' } else { ':' };
        let paths: Vec<&str> = match &over {
            Some(v) => v.split(sep).filter(|p| !p.is_empty()).collect(),
            None => paths.to_vec(),
        };
        for (i, p) in paths.iter().enumerate() {
            if !sys_path.contains(*p)? {
                sys_path.call_method1("insert", (i, *p))?;
            }
        }
        let argv: Vec<String> = std::iter::once(script.to_string()).chain(std::env::args().skip(1)).collect();
        sys.setattr("argv", argv)?;
        Ok(())
    });
    if let Err(e) = r {
        eprintln!("pyrock: failed to initialise embedded CPython: {e}");
        std::process::exit(1);
    }
}

/// Start the embedded interpreter of a standalone binary (`pyrock build --standalone`): isolated
/// from any Python on the machine (no `PYTHONHOME`/`PYTHONPATH`, no user or system
/// site-packages), with `sys.path` holding only the zip of Python code appended to this
/// executable, which `zipimport` reads in place. The stdlib's C modules are compiled into the
/// statically linked libpython, so nothing is read from outside the binary.
pub fn init_standalone(script: &str) {
    use pyo3::ffi;
    use std::os::unix::ffi::OsStrExt;
    let Some(exe) = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()) else {
        eprintln!("pyrock: can't locate this executable, which holds its Python code");
        std::process::exit(1);
    };
    let exe_c = std::ffi::CString::new(exe.as_os_str().as_bytes()).expect("executable path has no NUL byte");
    // SAFETY: called once at program start, before any other thread exists and before the
    // interpreter. `config` is initialised by PyConfig_InitIsolatedConfig before any field is
    // set, released by PyConfig_Clear, and every PyStatus is checked (Py_ExitStatusException
    // reports it and exits). The wide string from Py_DecodeLocale is copied by
    // PyWideStringList_Append and then freed with the allocator it came from.
    unsafe {
        let mut config = std::mem::MaybeUninit::<ffi::PyConfig>::zeroed();
        let c = config.as_mut_ptr();
        ffi::PyConfig_InitIsolatedConfig(c);
        let check = move |st: ffi::PyStatus| {
            if ffi::PyStatus_Exception(st) != 0 {
                ffi::PyConfig_Clear(c);
                ffi::Py_ExitStatusException(st);
            }
        };
        (*c).pathconfig_warnings = 0;
        (*c).write_bytecode = 0;
        // The environment is ignored here, so PYTHONUNBUFFERED (see `init`) can't do this.
        (*c).buffered_stdio = 0;
        (*c).install_signal_handlers = 0;
        (*c).module_search_paths_set = 1;
        let w = ffi::Py_DecodeLocale(exe_c.as_ptr(), std::ptr::null_mut());
        if w.is_null() {
            eprintln!("pyrock: can't decode the executable path {}", exe.display());
            std::process::exit(1);
        }
        let st = ffi::PyWideStringList_Append(std::ptr::addr_of_mut!((*c).module_search_paths), w);
        ffi::PyMem_RawFree(w.cast());
        check(st);
        check(ffi::PyConfig_SetBytesString(c, std::ptr::addr_of_mut!((*c).executable), exe_c.as_ptr()));
        // The prefix is the executable itself (a file, so no `lib/.../site-packages` under it):
        // otherwise `site` would derive the build interpreter's prefix, compiled into
        // libpython, and add its site-packages when that exists on this machine.
        check(ffi::PyConfig_SetBytesString(c, std::ptr::addr_of_mut!((*c).home), exe_c.as_ptr()));
        check(ffi::Py_InitializeFromConfig(c));
        ffi::PyConfig_Clear(c);
        // As `Python::initialize` leaves it: initialised, with the GIL released.
        ffi::PyEval_SaveThread();
    }
    let r = with(|py| {
        let argv: Vec<String> = std::iter::once(script.to_string()).chain(std::env::args().skip(1)).collect();
        py.import("sys")?.setattr("argv", argv)?;
        Ok(())
    });
    if let Err(e) = r {
        eprintln!("pyrock: failed to initialise embedded CPython: {e}");
        std::process::exit(1);
    }
}

/// Run the program attached to the interpreter (holding the GIL): every
/// bridge operation then only bumps PyO3's attach counter, and dropped
/// objects are released at once instead of being queued for later. Python
/// code that blocks (I/O, `time.sleep`, the asyncio selector) releases the
/// GIL itself, as in CPython.
pub fn attached<R>(f: impl FnOnce() -> R) -> R {
    Python::attach(|_| f())
}

// ---- boxing native values ----

/// A Python string constant, created (interned) on first use.
pub struct Interned {
    text: &'static str,
    cell: std::sync::OnceLock<Py<PyAny>>,
}

impl Interned {
    pub const fn new(text: &'static str) -> Interned {
        Interned { text, cell: std::sync::OnceLock::new() }
    }

    #[inline]
    pub fn get(&self) -> Obj {
        Python::attach(|py| Obj(self.cell.get_or_init(|| pyo3::types::PyString::intern(py, self.text).clone().into_any().unbind()).clone_ref(py)))
    }
}

pub fn int(v: i64) -> Obj {
    Python::attach(|py| own(v.into_pyobject(py).unwrap().into_any()))
}

pub fn float(v: f64) -> Obj {
    Python::attach(|py| own(v.into_pyobject(py).unwrap().into_any()))
}

pub fn bool_(v: bool) -> Obj {
    Python::attach(|py| own(v.into_pyobject(py).unwrap().to_owned().into_any()))
}

pub fn str_(v: &str) -> Obj {
    Python::attach(|py| own(v.into_pyobject(py).unwrap().into_any()))
}

pub fn none() -> Obj {
    Python::attach(|py| Obj(py.None()))
}

// ---- unboxing ----

/// `int`-typed parameter (uses `__index__`, like CPython's C API).
pub fn to_i64(o: &Obj) -> PyResult<i64> {
    with(|py| o.bind(py).extract::<i64>())
}

pub fn to_f64(o: &Obj) -> PyResult<f64> {
    with(|py| o.bind(py).extract::<f64>())
}

/// Exact `bool` required (for `bool` parameters of Rust/C functions).
pub fn to_bool(o: &Obj) -> PyResult<bool> {
    with(|py| o.bind(py).extract::<bool>())
}

/// Exact `str` required (for string parameters of Rust/C functions).
pub fn to_str(o: &Obj) -> PyResult<Str> {
    with(|py| o.bind(py).extract::<String>().map(Str::from))
}

/// Unbox a value flowing into an annotated slot. The object must be
/// exactly the annotated type (`bool` is rejected for `int`), so the native
/// value prints and behaves exactly like the original object.
pub fn unbox_annotated<T: Unboxable>(o: &Obj, ann: &str) -> PyResult<T> {
    with(|py| {
        let b = o.bind(py);
        let ok = match ann {
            "int" => b.is_exact_instance_of::<pyo3::types::PyInt>(),
            "str" => b.is_instance_of::<pyo3::types::PyString>(),
            _ => b.is_exact_instance_of::<pyo3::types::PyBool>(),
        };
        if !ok {
            let got = b.get_type().qualname().map(|s| s.to_string()).unwrap_or_default();
            return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                "annotation `{ann}` expects {ann}, got {got} (pyrock enforces annotations where it unboxes Python objects)"
            )));
        }
        T::unbox(b)
    })
}

pub trait Unboxable: Sized {
    fn unbox(b: &Bound<'_, PyAny>) -> pyo3::PyResult<Self>;
}

impl Unboxable for i64 {
    fn unbox(b: &Bound<'_, PyAny>) -> pyo3::PyResult<Self> {
        b.extract::<i64>().map_err(|_| pyo3::exceptions::PyOverflowError::new_err("int does not fit in the 64-bit int subset"))
    }
}

impl Unboxable for Str {
    fn unbox(b: &Bound<'_, PyAny>) -> pyo3::PyResult<Self> {
        b.extract::<String>().map(Str::from)
    }
}

impl Unboxable for bool {
    fn unbox(b: &Bound<'_, PyAny>) -> pyo3::PyResult<Self> {
        b.extract::<bool>()
    }
}

/// `str(o)`
pub fn str_of(o: &Obj) -> PyResult<Str> {
    with(|py| Ok(Str::from(o.bind(py).str()?.to_cow()?.as_ref())))
}

/// `int(o)` (within the i64 subset)
pub fn int_of(o: &Obj) -> PyResult<i64> {
    with(|py| {
        let v = py.get_type::<pyo3::types::PyInt>().call1((o.bind(py),))?;
        v.extract::<i64>()
    })
}

/// `float(o)`
pub fn float_of(o: &Obj) -> PyResult<f64> {
    with(|py| py.get_type::<pyo3::types::PyFloat>().call1((o.bind(py),))?.extract::<f64>())
}

pub fn truthy(o: &Obj) -> PyResult<bool> {
    with(|py| o.bind(py).is_truthy())
}

pub fn len(o: &Obj) -> PyResult<i64> {
    with(|py| Ok(o.bind(py).len()? as i64))
}

// ---- object protocol ----

/// The Python string for an attribute name, interned once per call site: building a
/// new `str` for every `getattr` costs more than the lookup (~100 ns of ~160). Names are
/// the literals of the generated code, so (address, length) identifies one; a direct-mapped
/// cache keeps the check to a few instructions.
fn name_obj<'py>(py: Python<'py>, name: &'static str) -> Bound<'py, PyString> {
    thread_local! {
        static NAMES: RefCell<Vec<Option<(usize, usize, Py<PyString>)>>> = RefCell::new((0..128).map(|_| None).collect());
    }
    let (addr, len) = (name.as_ptr() as usize, name.len());
    NAMES.with(|c| {
        let mut c = c.borrow_mut();
        let slot = &mut c[((addr >> 3) ^ (addr >> 10) ^ len) & 127];
        match slot {
            Some((a, l, s)) if *a == addr && *l == len => s.bind(py).clone(),
            _ => {
                let s = PyString::intern(py, name);
                *slot = Some((addr, len, s.clone().unbind()));
                s
            }
        }
    })
}

pub fn getattr(o: &Obj, name: &'static str) -> PyResult<Obj> {
    with(|py| o.bind(py).getattr(name_obj(py, name)).map(own))
}

pub fn setattr(o: &Obj, name: &'static str, v: Obj) -> PyResult<()> {
    with(|py| o.bind(py).setattr(name_obj(py, name), v.0))
}

pub fn getitem(o: &Obj, k: Obj) -> PyResult<Obj> {
    with(|py| o.bind(py).get_item(k.0).map(own))
}

pub fn setitem(o: &Obj, k: Obj, v: Obj) -> PyResult<()> {
    with(|py| o.bind(py).set_item(k.0, v.0))
}

/// `f(*args, **kwargs)`
/// `f(*args)` with positional arguments only: vectorcall from a stack array (no argument
/// vector or tuple allocated).
pub fn call_fast<const N: usize>(f: &Obj, args: [Obj; N]) -> PyResult<Obj> {
    if N > 8 {
        return call(f, args.into_iter().collect(), vec![]);
    }
    with(|py| {
        let mut ptrs = [std::ptr::null_mut(); 8];
        for (p, a) in ptrs.iter_mut().zip(&args) {
            *p = a.0.as_ptr();
        }
        // SAFETY: as in `call`.
        let r = unsafe { pyo3::ffi::PyObject_Vectorcall(f.0.as_ptr(), ptrs.as_ptr(), N, std::ptr::null_mut()) };
        // SAFETY: `r` is a new reference, or null (then the error is fetched).
        unsafe { Bound::from_owned_ptr_or_err(py, r) }.map(own)
    })
}

pub fn call(f: &Obj, args: Vec<Obj>, kwargs: Vec<(&str, Obj)>) -> PyResult<Obj> {
    with(|py| {
        if kwargs.is_empty() && args.len() <= 8 {
            // Vectorcall: the arguments go as a plain array, with no argument tuple built
            // and taken apart again (about a third of a call's cost).
            let mut ptrs = [std::ptr::null_mut(); 8];
            for (p, a) in ptrs.iter_mut().zip(&args) {
                *p = a.0.as_ptr();
            }
            // SAFETY: `f` and every argument are live references held by `f` and `args`
            // for the whole call, the thread is attached, and the result is a new
            // reference or null with the Python error set.
            let r = unsafe { pyo3::ffi::PyObject_Vectorcall(f.0.as_ptr(), ptrs.as_ptr(), args.len(), std::ptr::null_mut()) };
            // SAFETY: `r` is a new reference, or null (then the error is fetched).
            return unsafe { Bound::from_owned_ptr_or_err(py, r) }.map(own);
        }
        let args = PyTuple::new(py, args.into_iter().map(|a| a.0))?;
        if kwargs.is_empty() {
            return f.bind(py).call1(args).map(own);
        }
        let kw = PyDict::new(py);
        for (k, v) in kwargs {
            kw.set_item(k, v.0)?;
        }
        f.bind(py).call(args, Some(&kw)).map(own)
    })
}

/// `o.name(*args)`: CPython's method call (`PyObject_VectorcallMethod`), which skips the
/// bound method object `getattr` + call would build. Same lookup and same errors.
pub fn call_method_fast<const N: usize>(o: &Obj, name: &'static str, args: [Obj; N]) -> PyResult<Obj> {
    with(|py| {
        if N > 8 {
            let f = o.bind(py).getattr(name_obj(py, name))?;
            return f.call1(PyTuple::new(py, args.into_iter().map(|a| a.0))?).map(own);
        }
        let mut ptrs = [std::ptr::null_mut(); 9];
        ptrs[0] = o.0.as_ptr();
        for (p, a) in ptrs[1..].iter_mut().zip(&args) {
            *p = a.0.as_ptr();
        }
        let n = name_obj(py, name);
        // SAFETY: the receiver, the name and every argument are live references held for the
        // whole call; the thread is attached; the result is a new reference or null with the
        // Python error set.
        let r = unsafe { pyo3::ffi::PyObject_VectorcallMethod(n.as_ptr(), ptrs.as_ptr(), N + 1, std::ptr::null_mut()) };
        // SAFETY: `r` is a new reference, or null (then the error is fetched).
        unsafe { Bound::from_owned_ptr_or_err(py, r) }.map(own)
    })
}

pub fn builtin(name: &str) -> PyResult<Obj> {
    with(|py| py.import("builtins")?.getattr(name).map(own))
}

pub fn list(items: Vec<Obj>) -> PyResult<Obj> {
    with(|py| PyList::new(py, items.into_iter().map(|a| a.0)).map(|l| own(l.into_any())))
}

pub fn tuple(items: Vec<Obj>) -> PyResult<Obj> {
    with(|py| PyTuple::new(py, items.into_iter().map(|a| a.0)).map(|l| own(l.into_any())))
}

pub fn dict(items: Vec<(Obj, Obj)>) -> PyResult<Obj> {
    with(|py| {
        let d = PyDict::new(py);
        for (k, v) in items {
            d.set_item(k.0, v.0)?;
        }
        Ok(own(d.into_any()))
    })
}

/// Binary operator by Python name: `add`, `sub`, `mul`, `truediv`,
/// `floordiv`, `mod`, `pow`, `and_`, `or_`, `xor`, `lshift`, `rshift`,
/// `matmul` or an in-place variant (`iadd`, ...).
pub fn binop(op: &str, a: Obj, b: Obj) -> PyResult<Obj> {
    with(|py| {
        use pyo3::ffi;
        let (pa, pb) = (a.0.as_ptr(), b.0.as_ptr());
        // Each operator is the C API function that `operator.<op>` itself calls, without the
        // import, attribute lookup and Python-level call of `operator.<op>(a, b)`: that cost
        // about 1 us for `iadd`, six times the rest of a bridge call.
        // SAFETY: `a` and `b` own live references and the thread is attached; each function
        // returns a new reference, or null with the Python error set.
        let r = unsafe {
            match op {
                "add" => ffi::PyNumber_Add(pa, pb),
                "sub" => ffi::PyNumber_Subtract(pa, pb),
                "mul" => ffi::PyNumber_Multiply(pa, pb),
                "truediv" => ffi::PyNumber_TrueDivide(pa, pb),
                "floordiv" => ffi::PyNumber_FloorDivide(pa, pb),
                "mod" => ffi::PyNumber_Remainder(pa, pb),
                "pow" => ffi::PyNumber_Power(pa, pb, ffi::Py_None()),
                "and_" => ffi::PyNumber_And(pa, pb),
                "or_" => ffi::PyNumber_Or(pa, pb),
                "xor" => ffi::PyNumber_Xor(pa, pb),
                "lshift" => ffi::PyNumber_Lshift(pa, pb),
                "rshift" => ffi::PyNumber_Rshift(pa, pb),
                "matmul" => ffi::PyNumber_MatrixMultiply(pa, pb),
                "iadd" => ffi::PyNumber_InPlaceAdd(pa, pb),
                "isub" => ffi::PyNumber_InPlaceSubtract(pa, pb),
                "imul" => ffi::PyNumber_InPlaceMultiply(pa, pb),
                "itruediv" => ffi::PyNumber_InPlaceTrueDivide(pa, pb),
                "ifloordiv" => ffi::PyNumber_InPlaceFloorDivide(pa, pb),
                "imod" => ffi::PyNumber_InPlaceRemainder(pa, pb),
                "ipow" => ffi::PyNumber_InPlacePower(pa, pb, ffi::Py_None()),
                "iand" => ffi::PyNumber_InPlaceAnd(pa, pb),
                "ior" => ffi::PyNumber_InPlaceOr(pa, pb),
                "ixor" => ffi::PyNumber_InPlaceXor(pa, pb),
                "ilshift" => ffi::PyNumber_InPlaceLshift(pa, pb),
                "irshift" => ffi::PyNumber_InPlaceRshift(pa, pb),
                "imatmul" => ffi::PyNumber_InPlaceMatrixMultiply(pa, pb),
                other => return py.import("operator")?.getattr(other)?.call1((a.0.bind(py), b.0.bind(py))).map(own),
            }
        };
        // SAFETY: `r` is a new reference, or null (then the error is fetched).
        unsafe { Bound::from_owned_ptr_or_err(py, r) }.map(own)
    })
}

/// Unary operator (`neg`, `pos`, `invert`, `abs`) through the C API.
pub fn unary(op: &str, a: Obj) -> PyResult<Obj> {
    with(|py| {
        use pyo3::ffi;
        let pa = a.0.as_ptr();
        // SAFETY: as in `binop`.
        let r = unsafe {
            match op {
                "neg" => ffi::PyNumber_Negative(pa),
                "pos" => ffi::PyNumber_Positive(pa),
                "invert" => ffi::PyNumber_Invert(pa),
                "abs" => ffi::PyNumber_Absolute(pa),
                other => return py.import("operator")?.getattr(other)?.call1((a.0.bind(py),)).map(own),
            }
        };
        // SAFETY: a new reference, or null with the error set.
        unsafe { Bound::from_owned_ptr_or_err(py, r) }.map(own)
    })
}

fn cmp_op(op: &str) -> CompareOp {
    match op {
        "lt" => CompareOp::Lt,
        "le" => CompareOp::Le,
        "gt" => CompareOp::Gt,
        "ge" => CompareOp::Ge,
        "ne" => CompareOp::Ne,
        _ => CompareOp::Eq,
    }
}

/// Rich comparison returning whatever the object returns.
pub fn compare(op: &str, a: Obj, b: Obj) -> PyResult<Obj> {
    with(|py| a.0.bind(py).rich_compare(b.0, cmp_op(op)).map(own))
}

/// Rich comparison reduced to a bool (chained comparisons, `if`).
pub fn compare_bool(op: &str, a: Obj, b: Obj) -> PyResult<bool> {
    with(|py| a.0.bind(py).rich_compare(b.0, cmp_op(op))?.is_truthy())
}

/// `item in container`
pub fn contains(item: Obj, container: Obj) -> PyResult<bool> {
    with(|py| container.0.bind(py).contains(item.0))
}

/// `a is b`
pub fn is(a: &Obj, b: &Obj) -> bool {
    Python::attach(|py| a.bind(py).is(b.bind(py)))
}

/// Iterator over a Python iterable.
pub struct Iter(Py<PyAny>);

pub fn iter(o: &Obj) -> PyResult<Iter> {
    with(|py| Ok(Iter(o.bind(py).try_iter()?.into_any().unbind())))
}

impl Iter {
    pub fn next(&mut self) -> PyResult<Option<Obj>> {
        with(|py| {
            let it = self.0.bind(py).cast::<pyo3::types::PyIterator>().map_err(PyErr::from)?.clone();
            match it.into_iter().next() {
                None => Ok(None),
                Some(v) => v.map(|v| Some(own(v))),
            }
        })
    }
}

/// A module-level name bound by a CPython import, filled when the import
/// statement executes (preserving import order and side effects).
pub struct Slot {
    binding: &'static str,
    cell: Mutex<Option<Obj>>,
}

impl Slot {
    pub const fn new(binding: &'static str) -> Slot {
        Slot { binding, cell: Mutex::new(None) }
    }

    /// `import a.b` (binds `a`, `bind_top`) or `import a.b as x` (binds `a.b`).
    pub fn import(&self, module: &str, bind_top: bool) -> PyResult<()> {
        let m = with(|py| {
            let m = py.import(module)?;
            if bind_top && module.contains('.') {
                let top = module.split('.').next().unwrap();
                return py.import(top).map(|t| own(t.into_any()));
            }
            Ok(own(m.into_any()))
        })?;
        *self.cell.lock().unwrap() = Some(m);
        Ok(())
    }

    /// `from module import attr`
    pub fn import_from(&self, module: &str, attr: &str) -> PyResult<()> {
        let v = with(|py| {
            let m = py.import(module)?;
            match m.getattr(attr) {
                Ok(v) => Ok(own(v)),
                // `from pkg import submodule`
                Err(_) => match py.import(format!("{module}.{attr}").as_str()) {
                    Ok(s) => Ok(own(s.into_any())),
                    // CPython's message: the module's file, if it has one.
                    Err(e) if e.is_instance_of::<pyo3::exceptions::PyModuleNotFoundError>(py) => {
                        let loc = m
                            .getattr("__file__")
                            .ok()
                            .filter(|f| !f.is_none())
                            .and_then(|f| f.str().ok().map(|s| s.to_string()))
                            .unwrap_or_else(|| "unknown location".to_string());
                        Err(pyo3::exceptions::PyImportError::new_err(format!("cannot import name '{attr}' from '{module}' ({loc})")))
                    }
                    Err(e) => Err(e),
                },
            }
        })
        .map_err(|e| if e.kind == "AttributeError" { Exc::new("ImportError", format!("cannot import name '{attr}' from '{module}'")) } else { e })?;
        *self.cell.lock().unwrap() = Some(v);
        Ok(())
    }

    pub fn get(&self) -> PyResult<Obj> {
        match &*self.cell.lock().unwrap() {
            Some(o) => Ok(o.clone()),
            None => Err(Exc::new("NameError", format!("name '{}' is not defined", self.binding))),
        }
    }
}

impl crate::conv::PyFmt for Obj {
    fn py_repr(&self) -> Str {
        Python::attach(|py| self.bind(py).repr().map(|s| Str::from(s.to_string())).unwrap_or_else(|_| Str::from("<repr failed>")))
    }
    fn py_str(&self) -> Str {
        Python::attach(|py| self.bind(py).str().map(|s| Str::from(s.to_string())).unwrap_or_else(|_| Str::from("<str failed>")))
    }
}

impl crate::Truthy for Obj {
    fn truthy(&self) -> bool {
        Python::attach(|py| self.bind(py).is_truthy().unwrap_or(true))
    }
}

/// Native value -> Python object (a copy: a native list becomes a new Python list).
pub trait ToPy {
    fn to_py(&self) -> PyResult<Obj>;

    /// For values whose Python object is immutable (int, float, bool, str): whether
    /// `self` boxes to an equal object as `other`, so a cached Python list of them can be
    /// reused (see `ToPy for List`). `None`: not cacheable.
    fn cache_same(&self, _other: &Self) -> Option<bool>
    where
        Self: Sized,
    {
        None
    }
}

/// Box a native value as a Python object.
pub fn to_py<T: ToPy + ?Sized>(v: &T) -> PyResult<Obj> {
    v.to_py()
}

impl ToPy for Obj {
    fn to_py(&self) -> PyResult<Obj> {
        Ok(self.clone())
    }
}
impl ToPy for i64 {
    fn to_py(&self) -> PyResult<Obj> {
        Ok(int(*self))
    }
    fn cache_same(&self, other: &Self) -> Option<bool> {
        Some(self == other)
    }
}
impl ToPy for f64 {
    fn to_py(&self) -> PyResult<Obj> {
        Ok(float(*self))
    }
    fn cache_same(&self, other: &Self) -> Option<bool> {
        Some(self.to_bits() == other.to_bits())
    }
}
impl ToPy for bool {
    fn to_py(&self) -> PyResult<Obj> {
        Ok(bool_(*self))
    }
    fn cache_same(&self, other: &Self) -> Option<bool> {
        Some(self == other)
    }
}
impl ToPy for Str {
    fn to_py(&self) -> PyResult<Obj> {
        Ok(str_(self))
    }
    fn cache_same(&self, other: &Self) -> Option<bool> {
        Some(self == other)
    }
}
impl ToPy for () {
    fn to_py(&self) -> PyResult<Obj> {
        Ok(none())
    }
}
impl<T: ToPy> ToPy for Option<T> {
    fn to_py(&self) -> PyResult<Obj> {
        match self {
            Some(v) => v.to_py(),
            None => Ok(none()),
        }
    }
}
impl ToPy for Exc {
    fn to_py(&self) -> PyResult<Obj> {
        exc_obj(self)
    }
}

// ---- collections <-> Python (copies: escape analysis keeps shared
// mutable containers that reach Python boxed from creation) ----

/// A new Python list of `items`, built in place (one attach, no intermediate vectors).
fn build_list<T: ToPy>(py: Python<'_>, items: &[T]) -> PyResult<Py<PyAny>> {
    use pyo3::ffi;
    // SAFETY: PyList_New returns a new list of `len` NULL slots (or null with the error set);
    // each slot is filled exactly once with a new reference, which PyList_SET_ITEM steals.
    // If boxing an item fails, the partly filled list is dropped: NULL slots are allowed then.
    unsafe {
        let l = ffi::PyList_New(items.len() as ffi::Py_ssize_t);
        let list: Bound<'_, PyAny> = Bound::from_owned_ptr_or_err(py, l).map_err(|e| to_exc(py, e))?;
        for (i, v) in items.iter().enumerate() {
            let o = v.to_py()?;
            ffi::PyList_SET_ITEM(l, i as ffi::Py_ssize_t, o.0.into_ptr());
        }
        Ok(list.unbind())
    }
}

/// The Python list a native list was last converted to, kept so that passing the same
/// unchanged list to CPython again (a call in a loop) costs a comparison, not a copy.
struct ListCacheEntry {
    addr: usize,
    /// The native items it was built from (a `Vec<T>`).
    snapshot: Box<dyn std::any::Any>,
    list: Py<PyAny>,
    /// The item objects put into `list`.
    items: Vec<usize>,
}

thread_local! {
    static LIST_CACHE: RefCell<Vec<Option<ListCacheEntry>>> = RefCell::new((0..16).map(|_| None).collect());
}

impl<T: ToPy + Clone + 'static> ToPy for crate::List<T> {
    /// A native list given to CPython is a copy. When the same list is converted again, the
    /// previous copy is reused if it is indistinguishable from a new one: the native items are
    /// unchanged, nothing but this cache holds the Python list (the callee kept no reference),
    /// and it still holds the same item objects (the callee didn't change it). Items must be
    /// immutable Python objects (int, float, bool, str), so equal objects are as good as new.
    fn to_py(&self) -> PyResult<Obj> {
        let addr = self.addr();
        self.with_items(|items| {
            with(|py| {
                let cacheable = items.first().is_some_and(|v| v.cache_same(v).is_some());
                if !cacheable {
                    return build_list(py, items).map(Obj).map_err(to_pyerr);
                }
                let reused = LIST_CACHE.with(|c| {
                    let c = c.borrow();
                    let e = c[(addr >> 4) & 15].as_ref()?;
                    if e.addr != addr || e.items.len() != items.len() {
                        return None;
                    }
                    let snap = e.snapshot.downcast_ref::<Vec<T>>()?;
                    if !snap.iter().zip(items).all(|(a, b)| a.cache_same(b) == Some(true)) {
                        return None;
                    }
                    let p = e.list.as_ptr();
                    // SAFETY: `p` is a live list owned by the cache; reading its refcount, size
                    // and item pointers doesn't change it.
                    let untouched = unsafe {
                        pyo3::ffi::Py_REFCNT(p) == 1
                            && pyo3::ffi::PyList_GET_SIZE(p) as usize == e.items.len()
                            && e.items.iter().enumerate().all(|(i, &it)| pyo3::ffi::PyList_GET_ITEM(p, i as pyo3::ffi::Py_ssize_t) as usize == it)
                    };
                    untouched.then(|| Obj(e.list.clone_ref(py)))
                });
                if let Some(o) = reused {
                    return Ok(o);
                }
                let list = build_list(py, items).map_err(to_pyerr)?;
                let p = list.as_ptr();
                // SAFETY: a list just built with `items.len()` slots, all filled.
                let item_ptrs: Vec<usize> = (0..items.len()).map(|i| unsafe { pyo3::ffi::PyList_GET_ITEM(p, i as pyo3::ffi::Py_ssize_t) as usize }).collect();
                let out = Obj(list.clone_ref(py));
                LIST_CACHE.with(|c| {
                    c.borrow_mut()[(addr >> 4) & 15] = Some(ListCacheEntry { addr, snapshot: Box::new(items.to_vec()), list, items: item_ptrs });
                });
                Ok(out)
            })
        })
    }
}

impl<T: ToPy + Clone> ToPy for crate::Tup<T> {
    fn to_py(&self) -> PyResult<Obj> {
        let items: Vec<Obj> = self.to_vec().iter().map(|v| v.to_py()).collect::<PyResult<_>>()?;
        tuple(items)
    }
}

impl ToPy for crate::Tuple0 {
    fn to_py(&self) -> PyResult<Obj> {
        tuple(vec![])
    }
}

impl ToPy for crate::Never {
    fn to_py(&self) -> PyResult<Obj> {
        unreachable!("a value of an empty container's element type")
    }
}

impl<K: ToPy + Clone + Eq + std::hash::Hash, V: ToPy + Clone> ToPy for crate::Dict<K, V> {
    fn to_py(&self) -> PyResult<Obj> {
        let mut items = Vec::new();
        for (k, v) in self.items_vec() {
            items.push((k.to_py()?, v.to_py()?));
        }
        dict(items)
    }
}

impl<T: ToPy + Clone + Eq + std::hash::Hash> ToPy for crate::Set<T> {
    fn to_py(&self) -> PyResult<Obj> {
        let items: Vec<Obj> = self.to_vec().iter().map(|v| v.to_py()).collect::<PyResult<_>>()?;
        let l = list(items)?;
        call(&builtin("set")?, vec![l], vec![])
    }
}

macro_rules! tuple_to_py {
    ($($n:tt $T:ident),+) => {
        impl<$($T: ToPy),+> ToPy for ($($T,)+) {
            fn to_py(&self) -> PyResult<Obj> {
                tuple(vec![$(self.$n.to_py()?),+])
            }
        }
    };
}
tuple_to_py!(0 A);
tuple_to_py!(0 A, 1 B);
tuple_to_py!(0 A, 1 B, 2 C);
tuple_to_py!(0 A, 1 B, 2 C, 3 D);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H, 8 I);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H, 8 I, 9 J);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H, 8 I, 9 J, 10 K);
tuple_to_py!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H, 8 I, 9 J, 10 K, 11 L);

impl crate::coll::PyEq for Obj {
    fn py_eq(&self, o: &Self) -> bool {
        Python::attach(|py| self.bind(py).eq(o.bind(py)).unwrap_or(false))
    }
}

impl crate::coll::PyOrd for Obj {
    fn py_cmp(&self, o: &Self) -> PyResult<std::cmp::Ordering> {
        with(|py| {
            let (a, b) = (self.bind(py), o.bind(py));
            if a.lt(b)? {
                Ok(std::cmp::Ordering::Less)
            } else if b.lt(a)? {
                Ok(std::cmp::Ordering::Greater)
            } else {
                Ok(std::cmp::Ordering::Equal)
            }
        })
    }
}

/// Elements of a Python iterable (for `list(obj)`, `sorted(obj)`, ...).
pub fn to_vec(o: &Obj) -> PyResult<Vec<Obj>> {
    let mut it = iter(o)?;
    let mut out = Vec::new();
    while let Some(v) = it.next()? {
        out.push(v);
    }
    Ok(out)
}

/// Unpack exactly `n` items from a Python iterable (`a, b = obj`).
pub fn unpack(o: &Obj, n: usize) -> PyResult<Vec<Obj>> {
    let v = to_vec(o)?;
    if v.len() != n {
        let msg = if v.len() > n {
            format!("too many values to unpack (expected {n})")
        } else {
            format!("not enough values to unpack (expected {n}, got {})", v.len())
        };
        return Err(Exc::new("ValueError", msg));
    }
    Ok(v)
}

/// `slice(lo, hi, step)` for a Python receiver.
pub fn slice(lo: Obj, hi: Obj, step: Obj) -> PyResult<Obj> {
    with(|py| Ok(own(pyo3::types::PySlice::full(py).get_type().call1((lo.0, hi.0, step.0))?)))
}

/// A Python object used as a slice bound of a native sequence (`None` or an int).
pub fn opt_index(o: &Obj) -> PyResult<Option<i64>> {
    with(|py| {
        let b = o.bind(py);
        if b.is_none() {
            Ok(None)
        } else {
            b.extract::<i64>().map(Some)
        }
    })
}

pub fn delitem(o: &Obj, k: Obj) -> PyResult<()> {
    with(|py| o.bind(py).del_item(k.0))
}

pub fn delattr(o: &Obj, name: &str) -> PyResult<()> {
    with(|py| o.bind(py).delattr(name))
}

macro_rules! view_to_py {
    ($name:ident) => {
        impl<K: ToPy + Clone + Eq + std::hash::Hash, V: ToPy + Clone> ToPy for crate::coll::$name<K, V> {
            fn to_py(&self) -> PyResult<Obj> {
                let d = self.0.to_py()?;
                let m = match stringify!($name) {
                    "Keys" => "keys",
                    "Values" => "values",
                    _ => "items",
                };
                call(&getattr(&d, m)?, vec![], vec![])
            }
        }
    };
}
view_to_py!(Keys);
view_to_py!(Values);
view_to_py!(Items);

/// `format(obj, spec)` through CPython.
pub fn format(o: &Obj, spec: &str) -> PyResult<Str> {
    with(|py| {
        let r = py.import("builtins")?.getattr("format")?.call1((o.bind(py), spec))?;
        Ok(Str::from(r.extract::<String>()?))
    })
}

/// `f(*args, **kwargs)` with keyword names known only at run time.
pub fn call_dyn(f: &Obj, args: Vec<Obj>, kwargs: Vec<(String, Obj)>) -> PyResult<Obj> {
    with(|py| {
        let args = PyTuple::new(py, args.into_iter().map(|a| a.0))?;
        let kw = PyDict::new(py);
        for (k, v) in kwargs {
            if kw.contains(&k)? {
                return Err(pyo3::exceptions::PyTypeError::new_err(format!("got multiple values for keyword argument '{k}'")));
            }
            kw.set_item(k, v.0)?;
        }
        f.bind(py).call(args, Some(&kw)).map(own)
    })
}

/// The items of a `**mapping` argument.
pub fn kw_items(o: &Obj) -> PyResult<Vec<(String, Obj)>> {
    with(|py| {
        let b = o.bind(py);
        let mut out = Vec::new();
        for k in b.call_method0("keys")?.try_iter()? {
            let k = k?;
            let v = b.get_item(&k)?;
            out.push((k.extract::<String>()?, own(v)));
        }
        Ok(out)
    })
}

// ---- native functions callable from Python ----

/// A native function value exposed to CPython (callbacks, decorators,
/// `RunnableLambda(lambda x: ...)`). Single-threaded: CPython calls it while
/// holding the GIL on the thread that created it.
#[pyclass(name = "native_function")]
pub struct NativeFn {
    name: String,
    #[allow(clippy::type_complexity)]
    f: Box<dyn Fn(Vec<Obj>, Vec<(String, Obj)>) -> PyResult<Obj>>,
}

/// A native exception as a `PyErr` (the original object if it came from Python).
pub fn to_pyerr(e: Exc) -> PyErr {
    match exc_obj(&e) {
        Ok(o) => Python::attach(|py| PyErr::from_value(o.bind(py).clone())),
        Err(_) => pyo3::exceptions::PyRuntimeError::new_err(e.to_string()),
    }
}

#[pymethods]
impl NativeFn {
    #[pyo3(signature = (*args, **kwargs))]
    fn __call__(&self, args: &Bound<'_, PyTuple>, kwargs: Option<&Bound<'_, PyDict>>) -> pyo3::PyResult<Py<PyAny>> {
        let a: Vec<Obj> = args.iter().map(own).collect();
        let mut k = Vec::new();
        if let Some(d) = kwargs {
            for (key, v) in d.iter() {
                k.push((key.extract::<String>()?, own(v)));
            }
        }
        match (self.f)(a, k) {
            Ok(o) => Ok(o.0),
            Err(e) => Err(to_pyerr(e)),
        }
    }

    fn __repr__(&self) -> String {
        format!("<native function {}>", self.name)
    }

    #[getter]
    fn __name__(&self) -> String {
        self.name.clone()
    }
}

/// Wrap a native function value as a Python callable.
pub fn native_fn(name: &str, f: impl Fn(Vec<Obj>, Vec<(String, Obj)>) -> PyResult<Obj> + 'static) -> Obj {
    Python::attach(|py| {
        let o = Py::new(py, NativeFn { name: name.to_string(), f: Box::new(f) }).expect("native function object");
        Obj(o.into_any())
    })
}

/// Bind a Python call's arguments to `params` (positional then keyword);
/// `None` marks a parameter left to its default.
pub fn bind_py_args(fname: &str, params: &[&str], args: Vec<Obj>, kwargs: Vec<(String, Obj)>) -> PyResult<Vec<Option<Obj>>> {
    if args.len() > params.len() {
        return Err(Exc::new("TypeError", format!("{fname}() takes {} positional argument(s) but {} were given", params.len(), args.len())));
    }
    let mut out: Vec<Option<Obj>> = vec![None; params.len()];
    for (i, a) in args.into_iter().enumerate() {
        out[i] = Some(a);
    }
    for (k, v) in kwargs {
        let Some(i) = params.iter().position(|p| *p == k) else {
            return Err(Exc::new("TypeError", format!("{fname}() got an unexpected keyword argument '{k}'")));
        };
        if out[i].is_some() {
            return Err(Exc::new("TypeError", format!("{fname}() got multiple values for argument '{k}'")));
        }
        out[i] = Some(v);
    }
    Ok(out)
}

/// A missing required argument (CPython's TypeError).
pub fn missing_arg(fname: &str, param: &str) -> Exc {
    Exc::new("TypeError", format!("{fname}() missing 1 required positional argument: '{param}'"))
}

// ---- native class instances seen from Python ----

/// What CPython can do with a native class instance (generated per class).
pub trait NativeObject: 'static {
    fn class_name(&self) -> &'static str;
    /// Attribute read: a field (boxed), a property, or a bound method.
    fn get(&self, name: &str) -> PyResult<Obj>;
    /// Attribute write (scalar fields).
    fn set(&self, name: &str, v: Obj) -> PyResult<()>;
    fn repr(&self) -> Str;
    fn str_(&self) -> Str;
    fn eq_obj(&self, other: &NativeObj) -> bool;
    fn hash(&self) -> i64;
    fn as_any(&self) -> &dyn std::any::Any;
}

#[pyclass(weakref, name = "native_object")]
pub struct NativeObj {
    pub inner: Box<dyn NativeObject>,
}

// SAFETY: native functions and objects may be called from any CPython thread
// (`threading`, thread pools): CPython calls them holding the GIL, which
// serialises every run of compiled code (see `rt::Shared`), so their `Rc`
// state is never touched by two threads at once.
unsafe impl Send for NativeFn {}
unsafe impl Sync for NativeFn {}
unsafe impl Send for NativeObj {}
unsafe impl Sync for NativeObj {}

#[pymethods]
impl NativeObj {
    fn __getattr__(&self, name: &str) -> pyo3::PyResult<Py<PyAny>> {
        self.inner.get(name).map(|o| o.0).map_err(to_pyerr)
    }

    fn __setattr__(&self, name: &str, v: Bound<'_, PyAny>) -> pyo3::PyResult<()> {
        self.inner.set(name, own(v)).map_err(to_pyerr)
    }

    fn __repr__(&self) -> String {
        self.inner.repr().to_string()
    }

    fn __str__(&self) -> String {
        self.inner.str_().to_string()
    }

    fn __eq__(&self, other: Bound<'_, PyAny>) -> bool {
        match other.cast::<NativeObj>() {
            Ok(o) => self.inner.eq_obj(&o.borrow()),
            Err(_) => false,
        }
    }

    fn __hash__(&self) -> i64 {
        self.inner.hash()
    }
}

/// The Python object for a native instance (cached: identity is preserved
/// while the Python side holds it).
pub fn native_obj<T: NativeObject + Clone>(v: &T, cache: &crate::PyCache) -> PyResult<Obj> {
    Python::attach(|py| {
        if let Some(w) = cache.borrow().as_ref() {
            if let Some(o) = w.bind(py).upgrade() {
                return Ok(own(o));
            }
        }
        let o = Py::new(py, NativeObj { inner: Box::new(v.clone()) }).map_err(|e| to_exc(py, e))?;
        let w = pyo3::types::PyWeakrefReference::new(o.bind(py).as_any()).map_err(|e| to_exc(py, e))?;
        *cache.borrow_mut() = Some(w.unbind());
        Ok(Obj(o.into_any()))
    })
}

/// A Python value back to a native scalar (attribute writes from Python).
pub trait FromPy: Sized {
    fn from_py(o: &Obj) -> PyResult<Self>;
}
impl FromPy for i64 {
    fn from_py(o: &Obj) -> PyResult<Self> {
        unbox_annotated::<i64>(o, "int")
    }
}
impl FromPy for bool {
    fn from_py(o: &Obj) -> PyResult<Self> {
        unbox_annotated::<bool>(o, "bool")
    }
}
impl FromPy for Str {
    fn from_py(o: &Obj) -> PyResult<Self> {
        unbox_annotated::<Str>(o, "str")
    }
}
impl FromPy for f64 {
    fn from_py(o: &Obj) -> PyResult<Self> {
        with(|py| {
            let b = o.bind(py);
            if b.is_instance_of::<pyo3::types::PyFloat>() {
                b.extract::<f64>()
            } else {
                Err(pyo3::exceptions::PyTypeError::new_err("expected a float"))
            }
        })
    }
}
impl FromPy for Obj {
    fn from_py(o: &Obj) -> PyResult<Self> {
        Ok(o.clone())
    }
}
impl<T: FromPy> FromPy for Option<T> {
    fn from_py(o: &Obj) -> PyResult<Self> {
        if Python::attach(|py| o.bind(py).is_none()) {
            Ok(None)
        } else {
            T::from_py(o).map(Some)
        }
    }
}

pub fn from_py<T: FromPy>(o: &Obj) -> PyResult<T> {
    T::from_py(o)
}

/// `o[i] = items[i]` for every item (write-back into a Python sequence such as
/// a numpy array or `array.array`).
pub fn set_all(o: &Obj, items: Vec<Obj>) -> PyResult<()> {
    with(|py| {
        // Item by item: `array.array` only accepts arrays for slice assignment.
        let b = o.bind(py);
        for (i, a) in items.into_iter().enumerate() {
            b.set_item(i, a.0)?;
        }
        Ok(())
    })
}

/// A Python `bytes` object.
pub fn bytes(v: &[u8]) -> Obj {
    Python::attach(|py| own(pyo3::types::PyBytes::new(py, v).into_any()))
}

impl Obj {
    /// Take ownership of a PyO3 object.
    pub fn from_py(o: Py<PyAny>) -> Obj {
        Obj(o)
    }

    /// The PyO3 object.
    pub fn into_py(self) -> Py<PyAny> {
        self.0
    }
}

/// Run Python source as a module and return one of its attributes.
pub fn run_module_attr(src: &std::ffi::CStr, file: &std::ffi::CStr, module: &std::ffi::CStr, attr: &str) -> PyResult<Obj> {
    with(|py| PyModule::from_code(py, src, file, module)?.getattr(attr).map(own))
}

/// Placeholder for not-yet-assigned locals captured by closures (`None`).
impl Default for Obj {
    fn default() -> Obj {
        none()
    }
}

/// `type(o).name(o, *args)` (special-method lookup, as CPython's protocols do).
pub fn call_method(o: &Obj, name: &str, args: Vec<Obj>) -> PyResult<Obj> {
    with(|py| {
        let b = o.bind(py);
        call_special(b, name, args.into_iter().map(|a| a.0.into_bound(py)).collect()).map(own)
    })
}

/// `type(o).name(o, *args)`, or `o.name(*args)` when the type has no such
/// attribute (a compiled class instance answers through `__getattr__`).
fn call_special<'py>(b: &Bound<'py, PyAny>, name: &str, args: Vec<Bound<'py, PyAny>>) -> pyo3::PyResult<Bound<'py, PyAny>> {
    let py = b.py();
    match b.get_type().getattr(name) {
        Ok(f) => {
            let mut all = vec![b.clone()];
            all.extend(args);
            f.call1(PyTuple::new(py, all)?)
        }
        Err(_) => b.getattr(name)?.call1(PyTuple::new(py, args)?),
    }
}

/// `o is None`
pub fn is_none(o: &Obj) -> bool {
    Python::attach(|py| o.bind(py).is_none())
}

// ---- shared memory: Python buffers as native slices ----

/// An element type a Python buffer can hold: the struct-module format codes it accepts.
pub trait BufElem: Copy + 'static {
    /// Whether a buffer with this format code and item size holds `Self`.
    fn accepts(code: u8, itemsize: usize) -> bool;
}

macro_rules! buf_elem {
    ($t:ty, $($code:literal)|+) => {
        impl BufElem for $t {
            fn accepts(code: u8, itemsize: usize) -> bool {
                itemsize == std::mem::size_of::<$t>() && matches!(code, $($code)|+)
            }
        }
    };
}
buf_elem!(f64, b'd');
buf_elem!(f32, b'f');
buf_elem!(i8, b'b');
buf_elem!(u8, b'B');
buf_elem!(i16, b'h');
buf_elem!(u16, b'H');
buf_elem!(i32, b'i' | b'l');
buf_elem!(u32, b'I' | b'L');
buf_elem!(i64, b'q' | b'l');
buf_elem!(u64, b'Q' | b'L');
buf_elem!(isize, b'q' | b'l');
buf_elem!(usize, b'Q' | b'L');

/// The memory of a Python object that exports the buffer protocol (`array.array`, numpy
/// arrays, `bytes`, `bytearray`, `memoryview`), borrowed as a native slice without
/// copying. Native code then reads and writes the object's own memory, as a C extension
/// would: changes are visible to Python at once and nothing is written back.
pub struct PyBuf<T: BufElem> {
    view: Box<pyo3::ffi::Py_buffer>,
    _t: std::marker::PhantomData<T>,
}

impl<T: BufElem> PyBuf<T> {
    /// Borrow `o`'s buffer as `[T]`: `None` unless it exports one that is C-contiguous, has
    /// a matching element format, is aligned for `T` and (with `writable`) can be written.
    pub fn new(o: &Obj, writable: bool) -> Option<PyBuf<T>> {
        use pyo3::ffi;
        Python::attach(|_| {
            let mut view: Box<ffi::Py_buffer> = Box::new(unsafe { std::mem::zeroed() });
            let flags = ffi::PyBUF_FORMAT | ffi::PyBUF_C_CONTIGUOUS | if writable { ffi::PyBUF_WRITABLE } else { 0 };
            // SAFETY: `o` is a live object and the thread is attached; on failure the view is
            // left unset and the Python error is cleared (the caller falls back to copying).
            if unsafe { ffi::PyObject_GetBuffer(o.0.as_ptr(), &mut *view, flags) } != 0 {
                unsafe { ffi::PyErr_Clear() };
                return None;
            }
            // SAFETY: a successful GetBuffer sets `format` (requested above) to a NUL-terminated string.
            let code = unsafe {
                let f = view.format;
                if f.is_null() {
                    b'B'
                } else {
                    // Native or little-endian, standard-size prefixes only.
                    let mut p = f;
                    while matches!(*p as u8, b'@' | b'=' | b'<') {
                        p = p.add(1);
                    }
                    if *p.add(1) != 0 { 0 } else { *p as u8 }
                }
            };
            let aligned = (view.buf as usize) % std::mem::align_of::<T>() == 0;
            let sized = view.itemsize > 0 && view.len >= 0 && (view.len as usize) % (view.itemsize as usize) == 0;
            if code == 0 || !aligned || !sized || !T::accepts(code, view.itemsize as usize) {
                // SAFETY: the view was filled by the successful GetBuffer above.
                unsafe { ffi::PyBuffer_Release(&mut *view) };
                return None;
            }
            Some(PyBuf { view, _t: std::marker::PhantomData })
        })
    }

    pub fn len(&self) -> usize {
        self.view.len as usize / self.view.itemsize as usize
    }

    pub fn as_slice(&self) -> &[T] {
        // SAFETY: `buf` holds `len()` aligned elements of `T` for as long as the view is held
        // (checked in `new`); a buffer's owner can't resize it while exported.
        unsafe { std::slice::from_raw_parts(self.view.buf as *const T, self.len()) }
    }

    /// Only for a buffer requested `writable`.
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        // SAFETY: as in `as_slice`; `new(.., writable = true)` got a writable view.
        unsafe { std::slice::from_raw_parts_mut(self.view.buf as *mut T, self.len()) }
    }
}

impl<T: BufElem> Drop for PyBuf<T> {
    fn drop(&mut self) {
        // SAFETY: the view came from a successful GetBuffer and is released once.
        Python::attach(|_| unsafe { pyo3::ffi::PyBuffer_Release(&mut *self.view) });
    }
}

/// A native function's slice argument built from a Python object: the object's own memory
/// when it exports a matching buffer, else a copy (a list, a tuple, ...: the caller writes
/// a mutated copy back).
pub enum SliceArg<T: BufElem> {
    Buf(PyBuf<T>),
    Copy(Vec<T>),
}

impl<T: BufElem> SliceArg<T> {
    pub fn as_slice(&self) -> &[T] {
        match self {
            SliceArg::Buf(b) => b.as_slice(),
            SliceArg::Copy(v) => v,
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        match self {
            SliceArg::Buf(b) => b.as_mut_slice(),
            SliceArg::Copy(v) => v,
        }
    }

    /// An owned vector (for a `Vec<T>` argument): a plain memory copy for a buffer.
    pub fn into_vec(self) -> Vec<T> {
        match self {
            SliceArg::Buf(b) => b.as_slice().to_vec(),
            SliceArg::Copy(v) => v,
        }
    }
}

/// `o` as a slice argument: its buffer when it has one that fits, else `copy()`.
pub fn slice_arg<T: BufElem>(o: &Obj, writable: bool, copy: impl FnOnce() -> PyResult<Vec<T>>) -> PyResult<SliceArg<T>> {
    match PyBuf::new(o, writable) {
        Some(b) => Ok(SliceArg::Buf(b)),
        None => copy().map(SliceArg::Copy),
    }
}
