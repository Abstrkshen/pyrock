//! Test suites from design section 12:
//! - differential: CPython vs generated binary (stdout, exit status, exception line),
//!   for tests/differential and the playground's programs (examples/playground). A
//!   first line `# mode: native-only` selects that mode; a line
//!   `# expect: compile error (P301)` means `check` must reject it with that code
//! - golden: snapshot of generated Rust and the explain report
//! - diagnostics: snapshot of `pyrock check` output for rejected programs
//!   (a first line `# mode: native-only` selects that mode)
//! - interop: programs importing Rust/C modules (CPython cannot run them),
//!   checked against `expected.stdout` / `expected.stderr` (last line)
//!
//! Set `UPDATE_SNAPSHOTS=1` to (re)write golden and diagnostics snapshots.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn pyrock() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_pyrock"));
    c.env("PYROCK_TARGET_DIR", root().join("target/pyrock-tests/target"));
    c
}

fn python() -> String {
    std::env::var("PYROCK_TEST_PYTHON").unwrap_or_else(|_| "python3".into())
}

fn cases(dir: &str) -> Vec<PathBuf> {
    cases_in(&root().join("tests").join(dir))
}

fn cases_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "py"))
        // `_name.py` files are helper modules imported by other cases.
        .filter(|p| !p.file_name().unwrap().to_str().unwrap().starts_with('_'))
        .collect();
    v.sort();
    v
}

fn last_line(s: &[u8]) -> String {
    String::from_utf8_lossy(s).lines().last().unwrap_or("").to_string()
}

/// Generated code embeds the build machine's `sys.path` in `rt::py::init(...)`:
/// replaced by a placeholder so snapshots match on any machine.
fn machine_neutral(rs: &str) -> String {
    rs.lines()
        .map(|l| match (l.find("rt::py::init("), l.find(", &["), l.rfind("]);")) {
            (Some(_), Some(a), Some(b)) if a < b => format!("{}, &[/* sys.path of the build interpreter */]);", &l[..a]),
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + if rs.ends_with('\n') { "\n" } else { "" }
}

fn snapshot(path: PathBuf, actual: &str, failures: &mut Vec<String>) {
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    match std::fs::read_to_string(&path) {
        Ok(expected) if expected == actual => {}
        Ok(expected) => failures.push(format!("{}: snapshot differs\n--- expected\n{expected}\n--- actual\n{actual}", path.display())),
        Err(_) => failures.push(format!("{}: missing snapshot (run with UPDATE_SNAPSHOTS=1)", path.display())),
    }
}

#[test]
fn differential() {
    let mut failures = Vec::new();
    let playground = cases_in(&root().join("examples/playground"));
    for case in cases("differential").into_iter().chain(playground) {
        let in_playground = case.parent().is_some_and(|d| d.ends_with("examples/playground"));
        let name = format!("{}{}", if in_playground { "playground_" } else { "" }, case.file_stem().unwrap().to_str().unwrap());
        let src = std::fs::read_to_string(&case).unwrap();
        let native_only = src.starts_with("# mode: native-only");
        let mode: &[&str] = if native_only { &["--mode", "native-only"] } else { &[] };
        if let Some(code) = src.lines().take(3).find_map(|l| l.strip_prefix("# expect: compile error (")).and_then(|r| r.split(')').next()) {
            let check = pyrock().arg("check").arg(&case).args(mode).output().unwrap();
            let err = String::from_utf8_lossy(&check.stderr);
            if check.status.success() || !err.contains(&format!("  {code}  error")) {
                failures.push(format!("{name}: expected `check` to fail with {code}\n{err}"));
            }
            continue;
        }
        let out_dir = root().join("target/pyrock-tests").join(&name);
        let build = pyrock().arg("build").arg(&case).args(mode).arg("--out").arg(&out_dir).output().unwrap();
        if !build.status.success() {
            failures.push(format!("{name}: pyrock build failed\n{}", String::from_utf8_lossy(&build.stderr)));
            continue;
        }
        let exe = String::from_utf8_lossy(&build.stdout).trim().to_string();
        let native = Command::new(&exe).output().unwrap();
        let cpython = Command::new(python()).arg(&case).output().unwrap();
        if native.stdout != cpython.stdout {
            failures.push(format!(
                "{name}: stdout differs\n--- cpython\n{}--- native\n{}",
                String::from_utf8_lossy(&cpython.stdout),
                String::from_utf8_lossy(&native.stdout)
            ));
        }
        if native.status.code() != cpython.status.code() {
            failures.push(format!("{name}: exit status cpython={:?} native={:?}", cpython.status.code(), native.status.code()));
        }
        let (ne, ce) = (last_line(&native.stderr), last_line(&cpython.stderr));
        if ne != ce {
            failures.push(format!("{name}: exception differs\n  cpython: {ce}\n  native:  {ne}"));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

#[test]
fn golden() {
    let mut failures = Vec::new();
    for case in cases("golden") {
        let name = case.file_stem().unwrap().to_str().unwrap().to_string();
        let out_dir = root().join("target/pyrock-tests/golden").join(&name);
        let emit = pyrock().arg("emit").arg(&case).arg("--out").arg(&out_dir).output().unwrap();
        assert!(emit.status.success(), "{name}: emit failed: {}", String::from_utf8_lossy(&emit.stderr));
        let rs = std::fs::read_to_string(out_dir.join("src/main.rs")).unwrap();
        snapshot(case.with_extension("rs.golden"), &machine_neutral(&rs), &mut failures);
        let explain = pyrock().current_dir(root()).arg("explain").arg(case.strip_prefix(root()).unwrap()).output().unwrap();
        snapshot(case.with_extension("explain.golden"), &String::from_utf8_lossy(&explain.stdout), &mut failures);
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

#[test]
fn diagnostics() {
    let mut failures = Vec::new();
    for case in cases("diagnostics") {
        let rel = case.strip_prefix(root()).unwrap();
        let src = std::fs::read_to_string(&case).unwrap();
        let mut cmd = pyrock();
        cmd.current_dir(root()).arg("check").arg(rel);
        if src.starts_with("# mode: native-only") {
            cmd.args(["--mode", "native-only"]);
        }
        let out = cmd.output().unwrap();
        if out.status.success() {
            failures.push(format!("{}: expected `check` to fail", rel.display()));
        }
        snapshot(case.with_extension("stderr"), &String::from_utf8_lossy(&out.stderr), &mut failures);
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

#[test]
fn interop() {
    let mut failures = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root().join("tests/interop")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.join("main.py").exists()).collect();
    dirs.sort();
    for dir in dirs {
        let name = dir.file_name().unwrap().to_str().unwrap().to_string();
        let out_dir = root().join("target/pyrock-tests/interop").join(&name);
        let build = pyrock().arg("build").arg(dir.join("main.py")).arg("--out").arg(&out_dir).output().unwrap();
        if !build.status.success() {
            failures.push(format!("{name}: pyrock build failed\n{}", String::from_utf8_lossy(&build.stderr)));
            continue;
        }
        let exe = String::from_utf8_lossy(&build.stdout).trim().to_string();
        let run = Command::new(&exe).output().unwrap();
        let want = std::fs::read_to_string(dir.join("expected.stdout")).unwrap_or_default();
        if String::from_utf8_lossy(&run.stdout) != want {
            failures.push(format!("{name}: stdout differs\n--- expected\n{want}--- native\n{}", String::from_utf8_lossy(&run.stdout)));
        }
        let want_err = std::fs::read_to_string(dir.join("expected.stderr")).map(|s| s.trim().to_string()).unwrap_or_default();
        let got_err = last_line(&run.stderr);
        if got_err != want_err {
            failures.push(format!("{name}: last stderr line\n  expected: {want_err}\n  native:   {got_err}"));
        }
        let want_code = if want_err.is_empty() { 0 } else { 1 };
        if run.status.code() != Some(want_code) {
            failures.push(format!("{name}: exit status {:?}, expected {want_code}", run.status.code()));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

/// `pyrock lib`: a library crate with no PyO3 whose exports, called from another
/// Rust program, return what CPython computes; the descriptor says what was left out.
#[test]
fn lib_output() {
    let dir = root().join("target/pyrock-tests/lib");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("geo.py"),
        "import math\n\nORIGIN = (0.0, 0.0)\n\n\nclass Shape:\n    def __init__(self, n):\n        self.n = n\n\n\ndef path_length(points):\n    total = 0.0\n    for i in range(1, len(points)):\n        total += math.dist(points[i - 1], points[i])\n    return total\n\n\ndef scaled(xs, k):\n    return [x * k for x in xs]\n\n\ndef label(n):\n    return f\"{n} points from {ORIGIN}\"\n\n\ndef counts(words):\n    out = {}\n    for w in words:\n        out[w] = out.get(w, 0) + 1\n    return out\n\n\ndef shout(s):\n    print(s.upper())\n\n\ndef unused(x):\n    return x\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("main.py"),
        "import geo\n\npts = [(0.0, 0.0), (3.0, 4.0), (6.0, 8.0)]\nprint(repr(geo.path_length(pts)), repr(geo.scaled([1.5, -2.0], 3.0)), repr(geo.label(len(pts))), repr(geo.counts(['a', 'b', 'a'])))\ngeo.shout('hi')\nprint(geo.Shape(2).n)\n",
    )
    .unwrap();
    let out_dir = dir.join("geo-lib");
    let lib = pyrock().arg("lib").arg(dir.join("main.py")).arg("--export").arg("geo").arg("--out").arg(&out_dir).output().unwrap();
    assert!(lib.status.success(), "{}", String::from_utf8_lossy(&lib.stderr));
    let desc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out_dir.join("pyrock-lib.json")).unwrap()).unwrap();
    let names: Vec<&str> = desc["functions"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["path_length", "scaled", "label", "counts"]);
    let skipped: Vec<String> = desc["not_exported"].as_array().unwrap().iter().map(|x| format!("{}: {}", x["name"].as_str().unwrap(), x["reason"].as_str().unwrap())).collect();
    // Classes cross too (format 2): Shape, with its attribute and constructor.
    assert_eq!(desc["format"], 2);
    assert_eq!(desc["classes"][0]["name"], "Shape");
    assert_eq!(desc["classes"][0]["attributes"][0]["name"], "n");
    assert_eq!(desc["classes"][0]["constructors"].as_array().unwrap().len(), 1);
    for want in ["shout: ", "unused: never called"] {
        assert!(skipped.iter().any(|s| s.starts_with(want)), "missing `{want}` in {skipped:?}");
    }
    assert!(skipped.iter().any(|s| s.starts_with("shout") && s.contains("I/O")), "{skipped:?}");
    assert_eq!(desc["functions"][1]["params"][0]["type"], serde_json::json!({"kind": "list", "item": {"kind": "float"}}));

    // A separate Rust program links the library and calls the exports.
    let symbol = |n: &str| desc["functions"].as_array().unwrap().iter().find(|f| f["name"] == n).unwrap()["symbol"].as_str().unwrap().to_string();
    let crate_name = desc["crate"].as_str().unwrap();
    let harness = dir.join("harness");
    std::fs::create_dir_all(harness.join("src")).unwrap();
    std::fs::write(
        harness.join("Cargo.toml"),
        format!("[package]\nname = \"harness\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ngeo = {{ package = {crate_name:?}, path = {:?} }}\n\n[workspace]\n", out_dir.display().to_string()),
    )
    .unwrap();
    std::fs::write(
        harness.join("src/main.rs"),
        format!(
            "use geo::pyrock_runtime as rt;\nuse rt::conv::PyFmt;\n\nfn main() {{\n    let pts = rt::List::from_vec(vec![(0.0, 0.0), (3.0, 4.0), (6.0, 8.0)]);\n    let xs = rt::List::from_vec(vec![1.5, -2.0]);\n    let words = rt::List::from_vec(vec![rt::Str::from(\"a\"), rt::Str::from(\"b\"), rt::Str::from(\"a\")]);\n    println!(\"{{}} {{}} {{}} {{}}\", geo::{}(pts).unwrap().py_repr(), geo::{}(xs, 3.0).unwrap().py_repr(), geo::{}(3).unwrap().py_repr(), geo::{}(words).unwrap().py_repr());\n}}\n",
            symbol("path_length"),
            symbol("scaled"),
            symbol("label"),
            symbol("counts")
        ),
    )
    .unwrap();
    let target = root().join("target/pyrock-tests/target");
    let run = Command::new(env!("CARGO")).args(["run", "-q", "--manifest-path"]).arg(harness.join("Cargo.toml")).env("CARGO_TARGET_DIR", &target).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let cpython = Command::new(python()).arg(dir.join("main.py")).output().unwrap();
    let first_line = String::from_utf8_lossy(&cpython.stdout).lines().next().unwrap().to_string();
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim_end(), first_line);

    let tree = Command::new(env!("CARGO")).args(["tree", "-q", "--manifest-path"]).arg(harness.join("Cargo.toml")).output().unwrap();
    assert!(tree.status.success(), "{}", String::from_utf8_lossy(&tree.stderr));
    assert!(!String::from_utf8_lossy(&tree.stdout).contains("pyo3"), "the library must not depend on PyO3:\n{}", String::from_utf8_lossy(&tree.stdout));
}

/// `--fast-float`: `x ** 2` / `x ** 3` become multiplications. For a value where
/// glibc's pow and an exact multiply round differently, the default build prints
/// CPython's result and the fast build prints the multiply's; overflow raises in both.
#[test]
fn fast_float() {
    let dir = root().join("target/pyrock-tests/fast-float");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.py");
    std::fs::write(
        &main,
        "def sq(x):\n    return x ** 2\n\n\ndef cube(x):\n    return x ** 3\n\n\nprint(repr(sq(1.5648894858601659)), repr(sq(-0.0)), repr(cube(-2.0)), repr(sq(float('nan'))))\ntry:\n    print(sq(1e200))\nexcept OverflowError as e:\n    print('OverflowError:', e)\n",
    )
    .unwrap();
    let build = |fast: bool| {
        let out_dir = dir.join(if fast { "fast" } else { "exact" });
        let mut c = pyrock();
        c.arg("build").arg(&main).arg("--out").arg(&out_dir);
        if fast {
            c.arg("--fast-float");
        }
        let b = c.output().unwrap();
        assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
        let exe = String::from_utf8_lossy(&b.stdout).trim().to_string();
        let report = std::fs::read_to_string(out_dir.join("pyrock-report.json")).unwrap();
        (String::from_utf8_lossy(&Command::new(exe).output().unwrap().stdout).to_string(), report)
    };
    let cpython = String::from_utf8_lossy(&Command::new(python()).arg(&main).output().unwrap().stdout).to_string();
    let (exact, exact_report) = build(false);
    let (fast, fast_report) = build(true);
    assert_eq!(exact, cpython, "the default build matches CPython bit for bit");
    assert!(cpython.starts_with("2.4488791029556944 "), "CPython (glibc pow) result changed: {cpython}");
    assert!(fast.starts_with("2.448879102955694 0.0 -8.0 nan\n"), "fast build multiplies: {fast}");
    assert!(fast.ends_with("OverflowError: (34, 'Numerical result out of range')\n"), "{fast}");
    assert!(exact_report.contains("\"float_semantics\": \"cpython"));
    assert!(fast_report.contains("\"float_semantics\": \"fast"));
}

/// `pyrock run` compile cache: an unchanged program starts its last build without
/// Cargo (proved by `CARGO=false`); an edit or a new module next to it rebuilds;
/// `--no-wait` runs CPython at once and leaves a build for the next run.
#[test]
fn compile_cache() {
    let dir = root().join("target/pyrock-tests/cache");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.py");
    std::fs::write(dir.join("helper.py"), "def f(x):\n    return x * 2\n").unwrap();
    std::fs::write(&main, "from helper import f\n\nprint(f(21))\n").unwrap();
    let run = |cargo_ok: bool, extra: &[&str]| {
        let mut c = pyrock();
        c.arg("run").arg(&main).args(extra);
        if !cargo_ok {
            c.env("CARGO", "false");
        }
        c.output().unwrap()
    };
    let out = |o: &std::process::Output| String::from_utf8_lossy(&o.stdout).to_string();

    let first = run(true, &[]);
    assert!(first.status.success(), "first run: {}", String::from_utf8_lossy(&first.stderr));
    assert_eq!(out(&first), "42\n");

    let hit = run(false, &[]);
    assert!(hit.status.success(), "unchanged program must not need cargo: {}", String::from_utf8_lossy(&hit.stderr));
    assert_eq!(out(&hit), "42\n");

    std::fs::write(dir.join("helper.py"), "def f(x):\n    return x * 3\n").unwrap();
    let edited = run(false, &[]);
    assert!(!edited.status.success(), "an edited import must rebuild (cargo was disabled, so the build fails)");
    assert_eq!(out(&run(true, &[])), "63\n");

    std::fs::write(dir.join("unrelated.py"), "").unwrap();
    assert!(!run(false, &[]).status.success(), "a new module next to the sources must rebuild");
    assert!(run(true, &[]).status.success());

    // --no-wait: CPython output now, a background build for next time.
    std::fs::write(&main, "from helper import f\n\nprint(f(1))\n").unwrap();
    let now = run(true, &["--no-wait"]);
    assert!(now.status.success());
    assert_eq!(out(&now), "3\n");
    assert!(String::from_utf8_lossy(&now.stderr).contains("running it with CPython"), "{}", String::from_utf8_lossy(&now.stderr));
    let lock = dir.join(".pyrock/main/.pyrock-building");
    let start = std::time::Instant::now();
    while lock.exists() && start.elapsed() < std::time::Duration::from_secs(300) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(!lock.exists(), "background build did not finish");
    let after = run(false, &["--no-wait"]);
    assert!(after.status.success(), "the background build must be used: {}", String::from_utf8_lossy(&after.stderr));
    assert_eq!(out(&after), "3\n");
    assert!(after.stderr.is_empty(), "a cache hit prints nothing of its own");
}

/// `--python` given as a relative path must still reach PyO3's build script,
/// which cargo runs from another directory (regression: the README form
/// `--python ../.venv/bin/python` failed at `run`).
#[test]
fn relative_python_path() {
    let py = Command::new(python()).args(["-c", "import sys; print(sys.executable)"]).output().unwrap();
    let abs = String::from_utf8_lossy(&py.stdout).trim().to_string();
    let rel = abs.trim_start_matches('/');
    let case = root().join("tests/cli/fallback_imports/main.py");
    let out_dir = root().join("target/pyrock-tests/relative-python");
    let build = pyrock().current_dir("/").arg("build").arg(&case).arg("--python").arg(rel).arg("--out").arg(&out_dir).output().unwrap();
    assert!(build.status.success(), "build with --python {rel} from / failed:\n{}", String::from_utf8_lossy(&build.stderr));
    // Generated code must compile without warnings: `pyrock run` shows them above the program's output.
    let err = String::from_utf8_lossy(&build.stderr);
    assert!(!err.contains("warning"), "cargo warnings in generated code:\n{err}");
    let exe = String::from_utf8_lossy(&build.stdout).trim().to_string();
    let run = Command::new(&exe).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

/// `pyrock.toml` with `[run] compile = "auto"`: a program that would mostly call into CPython
/// runs in the interpreter (no Cargo), a native one is compiled, a command-line flag wins over
/// the file, and a misspelt key is an error.
#[test]
fn config_compile_auto() {
    let dir = root().join("target/pyrock-tests/config-auto");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pyrock.toml"), "[run]\ncompile = \"auto\"\n").unwrap();
    let bridged = dir.join("bridged.py");
    std::fs::write(&bridged, "import json\n\n\ndef total(n):\n    d = json.loads('{\"a\": 2}')\n    t = 0\n    for i in range(n):\n        t += d[\"a\"]\n    return t\n\n\nprint(total(1000))\n").unwrap();
    let native = dir.join("native.py");
    std::fs::write(&native, "def f(n):\n    s = 0\n    for i in range(n):\n        s += i * i\n    return s\n\n\nprint(f(100))\n").unwrap();
    let run = |file: &Path, cargo_ok: bool, extra: &[&str]| {
        let mut c = pyrock();
        c.arg("run").arg(file).args(extra);
        if !cargo_ok {
            c.env("CARGO", "false");
        }
        c.output().unwrap()
    };
    let text = |b: &[u8]| String::from_utf8_lossy(b).to_string();

    // Mostly bridged: runs in the interpreter, never calls Cargo, says why once.
    let first = run(&bridged, false, &[]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    assert_eq!(text(&first.stdout), "2000\n");
    assert!(text(&first.stderr).contains("compile natively, below min-native-share"), "{}", text(&first.stderr));
    assert!(!dir.join(".pyrock/bridged/bridged").exists(), "no executable is built");
    let again = run(&bridged, false, &[]);
    assert!(again.status.success());
    assert_eq!(text(&again.stdout), "2000\n");
    assert_eq!(text(&again.stderr), "", "the cached decision is silent");

    // The flag wins over the file: `--compile always` builds (Cargo disabled: the build fails).
    assert!(!run(&bridged, false, &["--compile", "always"]).status.success());

    // Native: compiled.
    let n = run(&native, true, &[]);
    assert!(n.status.success(), "{}", text(&n.stderr));
    assert_eq!(text(&n.stdout), "328350\n");
    assert!(dir.join(".pyrock/native/native").exists(), "a native program is compiled");

    // A misspelt key is reported, not ignored.
    std::fs::write(dir.join("pyrock.toml"), "[run]\ncompile = \"auto\"\nmin-native-shar = 0.5\n").unwrap();
    let bad = run(&native, true, &[]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(text(&bad.stderr).contains("unknown field `min-native-shar`"), "{}", text(&bad.stderr));
}

/// A static interpreter (`scripts/build_static_python.sh`) is linked into the binary: no
/// `libpython*.so` dependency, the same output as that interpreter, and the stdlib's
/// extension modules (`lib-dynload`, which need the exported C API) still import.
/// Runs only when `PYROCK_TEST_STATIC_PYTHON` names such an interpreter.
#[test]
fn static_python() {
    let Ok(py) = std::env::var("PYROCK_TEST_STATIC_PYTHON") else {
        eprintln!("skipped: set PYROCK_TEST_STATIC_PYTHON to a static CPython (scripts/build_static_python.sh)");
        return;
    };
    let dir = root().join("target/pyrock-tests/static-python");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.py");
    std::fs::write(
        &main,
        "import json\nimport math\nimport struct\nimport hashlib\n\n\ndef total(n):\n    s = 0.0\n    for i in range(n):\n        s += math.sqrt(i)\n    return s\n\n\ndata = json.loads('{\"n\": 1000}')\nprint(round(total(data[\"n\"]), 6), struct.pack(\"<i\", 7).hex(), hashlib.sha256(b\"x\").hexdigest()[:12])\n",
    )
    .unwrap();
    let build = pyrock().arg("build").arg(&main).arg("--python").arg(&py).output().unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    let exe = String::from_utf8_lossy(&build.stdout).trim().to_string();
    let ldd = Command::new("ldd").arg(&exe).output().unwrap();
    assert!(!String::from_utf8_lossy(&ldd.stdout).contains("libpython"), "linked statically:\n{}", String::from_utf8_lossy(&ldd.stdout));
    let native = Command::new(&exe).output().unwrap();
    let cpython = Command::new(&py).arg(&main).output().unwrap();
    assert!(native.status.success(), "{}", String::from_utf8_lossy(&native.stderr));
    assert_eq!(String::from_utf8_lossy(&native.stdout), String::from_utf8_lossy(&cpython.stdout));
}

/// `--standalone`: one file that runs with no Python on the machine. The binary is copied
/// alone to an empty folder and run with an empty environment; its `sys.path` is only itself,
/// it imports the stdlib (C modules built in) and a local module that runs in CPython, and its
/// output is the interpreter's. With a shared interpreter `--standalone` is refused.
/// Runs only when `PYROCK_TEST_STATIC_PYTHON` names a static interpreter with built-in modules.
#[test]
fn standalone() {
    let refused = pyrock().arg("build").arg(root().join("tests/cli/fallback_imports/main.py")).arg("--standalone").arg("--python").arg(python()).output().unwrap();
    let Ok(py) = std::env::var("PYROCK_TEST_STATIC_PYTHON") else {
        eprintln!("skipped: set PYROCK_TEST_STATIC_PYTHON to a static CPython (scripts/build_static_python.sh)");
        return;
    };
    assert!(!refused.status.success() && String::from_utf8_lossy(&refused.stderr).contains("--standalone needs"), "{}", String::from_utf8_lossy(&refused.stderr));
    let dir = root().join("target/pyrock-tests/standalone");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A class with a CPython base: this module runs in CPython, from the bundle.
    std::fs::write(dir.join("shapes.py"), "class Box(dict):\n    def area(self):\n        return self[\"w\"] * self[\"h\"]\n").unwrap();
    let main = dir.join("main.py");
    std::fs::write(
        &main,
        "import decimal\nimport hashlib\nimport json\nimport sqlite3\nimport sys\n\nfrom shapes import Box\n\n\ndef total(n):\n    s = 0\n    for i in range(n):\n        s += i * i\n    return s\n\n\ndb = sqlite3.connect(\":memory:\")\nprint(total(1000), Box(w=3, h=4).area(), json.dumps({\"a\": [1, 2]}), hashlib.sha256(b\"x\").hexdigest()[:8], decimal.Decimal(\"1.1\") + decimal.Decimal(\"2.2\"), db.execute(\"select 6 * 7\").fetchone()[0])\nprint(len(sys.path), sys.path[0] == sys.executable)\n",
    )
    .unwrap();
    let build = pyrock().arg("build").arg(&main).arg("--standalone").arg("--release").arg("--python").arg(&py).output().unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    let exe = PathBuf::from(String::from_utf8_lossy(&build.stdout).trim());
    let alone = dir.join("elsewhere");
    std::fs::create_dir_all(&alone).unwrap();
    let copy = alone.join("app");
    std::fs::copy(&exe, &copy).unwrap();
    let run = Command::new(&copy).current_dir(&alone).env_clear().output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let expected = Command::new(&py).arg(&main).output().unwrap();
    let got = String::from_utf8_lossy(&run.stdout).to_string();
    let first = |s: &str| s.lines().next().unwrap_or("").to_string();
    assert_eq!(first(&got), first(&String::from_utf8_lossy(&expected.stdout)));
    assert_eq!(got.lines().nth(1), Some("1 True"), "sys.path is only the binary: {got}");
    let ldd = String::from_utf8_lossy(&Command::new("ldd").arg(&copy).output().unwrap().stdout).to_string();
    assert!(!ldd.contains("libpython") && !ldd.contains("libssl") && !ldd.contains("libsqlite"), "{ldd}");
}
