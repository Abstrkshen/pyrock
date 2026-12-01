//! `pyrock` command-line driver: parse → infer → plan → emit → cargo.

use pyrock_analysis::explain::{self, mode_str};
use pyrock_analysis::{plan, Plan};
use pyrock_infer::{generic, specialize, Program};
use pyrock_ir::{Diagnostic, Mode, Severity};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

mod cache;
mod config;

use config::CompilePolicy;

const USAGE: &str = "\
pyrock — ahead-of-time Python → Rust compiler

USAGE:
  pyrock check   <file.py> [--mode hybrid|native-only]
  pyrock explain <file.py> [--format text|json] [--mode ...]
  pyrock emit    <file.py> [--out DIR] [--mode ...]
  pyrock build   <file.py> [--out DIR] [--release] [--mode ...] [--target T]
  pyrock run     <file.py> [--release] [--mode ...] [--no-wait] [-- ARGS...]
  pyrock bench   <file.py> [--runs N] [--min-speedup X] [--hardware]
  pyrock lib     <entry.py> (--export MOD[,MOD...] | --export-all) [--out DIR] [--fast-float]

OPTIONS:
  --mode M          hybrid (default): code that can't be compiled runs in CPython;
                    native-only: report it as an error instead
  --release         build with optimizations (bench always does)
  --fast-float      x ** 2 and x ** 3 on floats as multiplication instead of the C
                    library's pow: faster, but the last bit can differ from CPython
                    (on glibc for about 0.06% of squares). Overflow still raises.
  --export M,...    lib: the modules (imported by the entry file) whose top-level
                    functions the library exposes. The entry file only supplies the
                    calls types are inferred from. Library output is native-only and
                    has no PyO3 (see pyrock-lib.json in the output directory).
  --no-wait         run: if the program changed since its last build, start it in
                    CPython right away and build in the background (log:
                    .pyrock/<name>/build.log); the next run uses the new build.
                    Without it, run builds first. An unchanged program starts its
                    last build immediately either way.
  --out DIR         where the generated Cargo project goes (default: .pyrock/<name>)
  --target T        build: a Rust target triple, e.g. wasm32-wasip1 for WebAssembly
                    (native-only programs; run the .wasm with a WASI runtime)
  --standalone      build/run: one self-contained file that runs without any Python
                    installed: the Python code it needs is appended to the binary and
                    its embedded interpreter imports only from there. Needs a static
                    interpreter (--python; see scripts/build_static_python.sh)
  --compile P       run: `always` (default) compiles every program; `auto` runs a
                    program in the interpreter instead when compiling it wouldn't
                    help (less than --min-native-share of its functions native)
  --min-native-share X
                    run --compile auto: the share of functions (0 to 1) that must
                    compile natively (default: 0.5)
  --format F        explain output: text (default) or json
  --python PATH     interpreter used for parsing, embedding and the bench baseline
                    (default: python3)
  --runs N          bench: runs of each program (default: 5)
  --min-speedup X   bench: fail unless the native build is at least X times faster
  --hardware        bench: also print the CPU model
  -h, --help        print this help

CONFIG:
  pyrock.toml in the program's folder or a parent folder sets defaults for
  python, mode, fast-float, release and [run] compile / min-native-share;
  flags on the command line win. See the README.

  -V, --version     print the version

Docs: https://github.com/Abstrkshen/pyrock
";

struct Opts {
    cmd: String,
    file: String,
    out: Option<PathBuf>,
    format: String,
    release: bool,
    mode: Mode,
    python: String,
    runs: usize,
    min_speedup: Option<f64>,
    hardware: bool,
    target: Option<String>,
    no_wait: bool,
    fast_float: bool,
    export: Vec<String>,
    export_all: bool,
    passthrough: Vec<String>,
    compile: CompilePolicy,
    min_native_share: f64,
    /// build/run: one self-contained file (Python code appended, interpreter isolated).
    standalone: bool,
    /// The `pyrock.toml` that was applied, if any.
    config: Option<PathBuf>,
}

fn parse_args() -> Result<Opts, String> {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().ok_or(USAGE)?;
    if cmd == "-h" || cmd == "--help" || cmd == "help" {
        print!("{USAGE}");
        std::process::exit(0);
    }
    if cmd == "-V" || cmd == "--version" || cmd == "version" {
        println!("pyrock {}", env!("CARGO_PKG_VERSION"));
        std::process::exit(0);
    }
    if !matches!(cmd.as_str(), "check" | "explain" | "emit" | "build" | "run" | "bench" | "lib") {
        return Err(format!("unknown command `{cmd}`\n\n{USAGE}"));
    }
    let mut o = Opts {
        cmd,
        file: String::new(),
        out: None,
        format: "text".into(),
        release: false,
        mode: Mode::Hybrid,
        python: "python3".into(),
        runs: 5,
        min_speedup: None,
        hardware: false,
        target: None,
        no_wait: false,
        fast_float: false,
        export: vec![],
        export_all: false,
        passthrough: vec![],
        compile: CompilePolicy::Always,
        min_native_share: 0.5,
        standalone: false,
        config: None,
    };
    // Flags given on the command line; `pyrock.toml` fills in the others.
    let mut given: Vec<&'static str> = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => o.out = Some(args.next().ok_or("--out needs a value")?.into()),
            "--format" => o.format = args.next().ok_or("--format needs a value")?,
            "--release" => {
                o.release = true;
                given.push("release");
            }
            "--python" => {
                o.python = args.next().ok_or("--python needs a value")?;
                given.push("python");
            }
            "--compile" => {
                o.compile = config::parse_policy(&args.next().ok_or("--compile needs a value")?)?;
                given.push("compile");
            }
            "--min-native-share" => {
                let v: f64 = args.next().ok_or("--min-native-share needs a value")?.parse().map_err(|_| "--min-native-share needs a number")?;
                o.min_native_share = config::parse_share(v)?;
                given.push("min-native-share");
            }
            "--runs" => o.runs = args.next().ok_or("--runs needs a value")?.parse().ok().filter(|&n| n > 0).ok_or("--runs needs a positive number")?,
            "--min-speedup" => o.min_speedup = Some(args.next().ok_or("--min-speedup needs a value")?.parse().map_err(|_| "--min-speedup needs a number")?),
            "--hardware" => o.hardware = true,
            "--no-wait" => o.no_wait = true,
            "--fast-float" => {
                o.fast_float = true;
                given.push("fast-float");
            }
            "--standalone" => {
                o.standalone = true;
                given.push("standalone");
            }
            "--export-all" => o.export_all = true,
            "--export" => o.export.extend(args.next().ok_or("--export needs a value")?.split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty())),
            "--target" => o.target = Some(args.next().ok_or("--target needs a value")?),
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--baseline" => {
                let b = args.next().ok_or("--baseline needs a value")?;
                if b != "python" {
                    return Err(format!("unknown baseline `{b}` (only `python` is supported)"));
                }
            }
            "--mode" => {
                o.mode = match args.next().as_deref() {
                    Some("hybrid") => Mode::Hybrid,
                    Some("native-only") => Mode::NativeOnly,
                    other => return Err(format!("unknown mode {other:?}")),
                };
                given.push("mode");
            }
            "--" => o.passthrough.extend(args.by_ref()),
            s if s.starts_with('-') => return Err(format!("unknown option `{s}`\n\n{USAGE}")),
            s => {
                if !o.file.is_empty() {
                    return Err(format!("unexpected argument `{s}`"));
                }
                o.file = s.to_string();
            }
        }
    }
    if o.file.is_empty() {
        return Err(format!("missing input file\n\n{USAGE}"));
    }
    if let Some(path) = config::find(Path::new(&o.file)) {
        let c = config::load(&path)?;
        if let (Some(p), false) = (c.python, given.contains(&"python")) {
            o.python = p;
        }
        if let (Some(m), false) = (c.mode, given.contains(&"mode")) {
            o.mode = if m == "native-only" { Mode::NativeOnly } else { Mode::Hybrid };
        }
        if let (Some(f), false) = (c.fast_float, given.contains(&"fast-float")) {
            o.fast_float = f;
        }
        if let (Some(r), false) = (c.release, given.contains(&"release")) {
            o.release = r;
        }
        if let (Some(v), false) = (c.standalone, given.contains(&"standalone")) {
            o.standalone = v;
        }
        if let (Some(p), false) = (c.run.compile, given.contains(&"compile")) {
            o.compile = config::parse_policy(&p)?;
        }
        if let (Some(v), false) = (c.run.min_native_share, given.contains(&"min-native-share")) {
            o.min_native_share = v;
        }
        o.config = Some(path);
    }
    if o.cmd == "lib" {
        if o.export.is_empty() && !o.export_all {
            return Err("lib needs --export MOD[,MOD...]: the modules whose functions the library exposes".into());
        }
        // Inference runs in hybrid mode: what would need CPython is reported and left
        // out of the library (which never links Python), instead of failing it.
    }
    // A relative interpreter path (`../.venv/bin/python`) must survive cargo running
    // PyO3's build script from another directory. `absolute`, not `canonicalize`:
    // resolving the venv symlink would lose the venv's site-packages.
    if o.python.contains('/') {
        if let Ok(p) = std::path::absolute(&o.python) {
            o.python = p.display().to_string();
        }
    }
    Ok(o)
}

fn main() -> ExitCode {
    let o = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let result = run(&o);
    // A background build started by `run --no-wait` frees its slot when done.
    if let Some(lock) = std::env::var_os("PYROCK_BUILD_LOCK") {
        let _ = std::fs::remove_file(lock);
    }
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("pyrock: {e}");
            ExitCode::from(1)
        }
    }
}

fn cache_settings(o: &Opts) -> cache::Settings<'_> {
    cache::Settings { release: o.release, native_only: o.mode == Mode::NativeOnly, fast_float: o.fast_float, python: &o.python, standalone: o.standalone }
}

/// Replace this process with `program`, so signals (`kill %1`, a service
/// manager's SIGTERM) and the exit status reach it directly instead of leaving
/// it running behind a dead `pyrock`.
fn exec(program: &Path, args: &[String]) -> Result<ExitCode, String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(program).args(args).exec();
        Err(format!("failed to run {}: {err}", program.display()))
    }
    #[cfg(not(unix))]
    {
        let status = Command::new(program).args(args).status().map_err(|e| format!("failed to run {}: {e}", program.display()))?;
        Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
    }
}

/// `run --no-wait` on a changed program: build in the background (one build per
/// output directory at a time) and run the source with CPython meanwhile.
fn run_while_building(o: &Opts, out_dir: &Path) -> Result<ExitCode, String> {
    let log = out_dir.join("build.log");
    if let Some(lock) = cache::BuildLock::acquire(out_dir) {
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(me);
        cmd.arg("build").arg(&o.file).arg("--out").arg(out_dir).arg("--python").arg(&o.python);
        if o.release {
            cmd.arg("--release");
        }
        if o.mode == Mode::NativeOnly {
            cmd.args(["--mode", "native-only"]);
        }
        if o.fast_float {
            cmd.arg("--fast-float");
        }
        let log_file = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let err_file = log_file.try_clone().map_err(|e| e.to_string())?;
        cmd.env("PYROCK_BUILD_LOCK", lock.path()).stdin(std::process::Stdio::null()).stdout(log_file).stderr(err_file);
        // Its own process group: Ctrl-C in the terminal stops the program, not the build.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        match cmd.spawn() {
            Ok(child) => lock.set_owner(child.id()),
            Err(e) => {
                let _ = std::fs::remove_file(lock.path());
                return Err(format!("cannot start the background build: {e}"));
            }
        }
        eprintln!("pyrock: {} changed since its last build; running it with CPython while it builds (log: {})", o.file, explain::display_path(&log.display().to_string()));
    } else {
        eprintln!("pyrock: a build of {} is already running; running it with CPython meanwhile", o.file);
    }
    let mut args = vec![o.file.clone()];
    args.extend(o.passthrough.iter().cloned());
    // `exec` looks a bare `python3` up on PATH, as running it from a shell would.
    exec(Path::new(&o.python), &args)
}

struct Compiled<'m> {
    prog: Program<'m>,
    plan: Plan,
    diagnostics: Vec<Diagnostic>,
}

fn has_errors(d: &[Diagnostic]) -> bool {
    d.iter().any(|d| d.severity == Severity::Error)
}

fn print_diags(files: &[String], d: &[Diagnostic]) {
    for x in d {
        eprintln!("{}", x.render_in(files));
    }
}

fn run(o: &Opts) -> Result<ExitCode, String> {
    let file_name = Path::new(&o.file).file_name().and_then(|s| s.to_str()).unwrap_or("main.py").to_string();
    // An unchanged program starts its last build without parsing anything.
    if o.cmd == "run" && o.target.is_none() {
        let out_dir = o.out.clone().unwrap_or_else(|| default_out(&o.file));
        if o.compile == CompilePolicy::Auto {
            let key = verdict_key(o);
            // Decided before and nothing changed: straight to the interpreter.
            if cache::lookup_python(&out_dir, &cache_settings(o), &key) {
                return run_in_python(o);
            }
            if cache::lookup(&out_dir, &cache_settings(o)).is_none() {
                if let Some(v) = analyze(o, &[])? {
                    if !v.worth_compiling(o.min_native_share) {
                        cache::store_python(&out_dir, &cache_settings(o), &key, &v.sources);
                        eprintln!(
                            "pyrock: running {} in {}: {} of {} functions compile natively, below min-native-share = {} ({})",
                            o.file,
                            o.python,
                            v.native,
                            v.native + v.bridged,
                            o.min_native_share,
                            o.config.as_ref().map(|c| format!("[run] compile = \"auto\" in {}", c.display())).unwrap_or_else(|| "--compile auto".into())
                        );
                        return run_in_python(o);
                    }
                }
            }
        }
        if let Some(exe) = cache::lookup(&out_dir, &cache_settings(o)) {
            return exec(&exe, &o.passthrough);
        }
        if o.no_wait {
            return run_while_building(o, &out_dir);
        }
    }
    run_forced(o, &file_name, &[])
}

/// The interpreter's file identity (path, size, modification time), as `PATH` resolves it.
fn interpreter_signature(python: &str) -> String {
    let path = if python.contains('/') {
        Some(PathBuf::from(python))
    } else {
        std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(python)).find(|p| p.is_file()))
    };
    let Some(path) = path.and_then(|p| p.canonicalize().ok()) else { return python.to_string() };
    match std::fs::metadata(&path) {
        Ok(m) => {
            let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            format!("{}:{}:{mtime}", path.display(), m.len())
        }
        Err(_) => path.display().to_string(),
    }
}

/// `--standalone` needs an interpreter whose libpython is a static archive with the stdlib's
/// C modules built in: the binary then reads nothing of the installation at run time.
fn check_standalone_python(python: &str) -> Result<(), String> {
    // Extension modules only available as lib-dynload/*.so (built-in ones win over a leftover
    // file; CPython's xxlimited examples and test modules don't count).
    const QUERY: &str = "import os, sys, sysconfig as s\nd = s.get_config_var('DESTSHARED') or ''\nprint(s.get_config_var('Py_ENABLE_SHARED') or 0)\nnames = [n.split('.')[0] for n in (os.listdir(d) if os.path.isdir(d) else []) if n.endswith('.so')]\nprint(sum(1 for n in names if n not in sys.builtin_module_names and not n.startswith(('xx', '_test', '_ctypes_test'))))";
    let out = Command::new(python).args(["-I", "-c", QUERY]).output().map_err(|e| format!("{python}: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines = text.lines().map(str::trim);
    let shared = lines.next() == Some("1");
    let dynload: usize = lines.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    let how = "build one with scripts/build_static_python.sh SOURCE PREFIX and pass --python PREFIX/bin/python3 (or set python = in pyrock.toml)";
    if shared {
        return Err(format!("--standalone needs a statically linked interpreter, and {python} uses a shared libpython: {how}"));
    }
    if dynload > 0 {
        return Err(format!("--standalone needs an interpreter with the stdlib's C modules built in, and {python} loads {dynload} of them from lib-dynload/*.so: {how}"));
    }
    Ok(())
}

/// Bundle the Python code the program needs (`bundle_python.py`, run by the build
/// interpreter) and append the zip to `exe`. Returns the bundled files outside the stdlib,
/// for the compile cache.
fn append_python_bundle(o: &Opts, root: &str, out_dir: &Path, exe: &Path) -> Result<Vec<PathBuf>, String> {
    let script = out_dir.join("bundle_python.py");
    std::fs::write(&script, include_str!("bundle_python.py")).map_err(|e| format!("{}: {e}", script.display()))?;
    let zip = out_dir.join("python-bundle.zip");
    let out = Command::new(&o.python).arg("-I").arg(&script).arg(&o.file).arg(root).arg(&zip).output().map_err(|e| format!("{}: {e}", o.python))?;
    if !out.status.success() {
        return Err(format!("bundling the Python code failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("bundle report: {e}"))?;
    let list = |k: &str| -> Vec<String> { report[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect() };
    let native = list("native");
    if !native.is_empty() {
        return Err(format!(
            "--standalone can't bundle packages with native extension modules (they can't be imported from inside the binary):\n  {}",
            native.join("\n  ")
        ));
    }
    let bytes = std::fs::read(&zip).map_err(|e| format!("{}: {e}", zip.display()))?;
    let mut f = std::fs::OpenOptions::new().append(true).open(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    std::io::Write::write_all(&mut f, &bytes).map_err(|e| format!("{}: {e}", exe.display()))?;
    let _ = std::fs::remove_file(&zip);
    eprintln!("pyrock: standalone: {} Python modules appended ({} KB)", report["modules"], bytes.len() / 1024);
    Ok(list("files").into_iter().map(PathBuf::from).collect())
}

/// What `--compile auto` decides from: how much of the program compiles natively.
struct Verdict {
    /// Functions (module bodies excluded) compiled to native code with no CPython calls.
    native: usize,
    /// Functions that call into CPython.
    bridged: usize,
    uses_python: bool,
    /// Files the decision depends on (for the cache).
    sources: Vec<PathBuf>,
}

impl Verdict {
    fn worth_compiling(&self, min_share: f64) -> bool {
        if !self.uses_python {
            return true;
        }
        let total = self.native + self.bridged;
        self.native > 0 && self.native as f64 >= min_share * total as f64
    }
}

/// The settings a cached `--compile auto` decision depends on beyond the build's own.
fn verdict_key(o: &Opts) -> String {
    format!("compile=auto min-native-share={}", o.min_native_share)
}

/// Parse and type the program (no Cargo) and count native and bridged functions, with the
/// same fallback of modules with inference errors as `run_forced`. `None` when the program
/// has errors (the normal path reports them).
fn analyze(o: &Opts, forced: &[(String, String)]) -> Result<Option<Verdict>, String> {
    let parsed = pyrock_frontend::parse_file_with(&o.file, &o.python, o.mode, forced)?;
    let Some(module) = parsed.module else { return Ok(None) };
    if has_errors(&parsed.diagnostics) {
        return Ok(None);
    }
    let prog = specialize(&module, o.mode);
    let (plan, plan_diags) = plan(&prog);
    let mut diags = prog.diagnostics.clone();
    diags.extend(plan_diags);
    if has_errors(&diags) {
        if o.mode == Mode::Hybrid && forced.len() < 200 {
            let mut more = forced.to_vec();
            for d in diags.iter().filter(|d| d.severity == Severity::Error && d.span.unit != 0) {
                let Some(unit) = module.units.get(d.span.unit as usize) else { continue };
                if more.iter().all(|(p, _)| *p != unit.path) {
                    more.push((unit.path.clone(), d.render(&unit.path)));
                }
            }
            if more.len() > forced.len() {
                return analyze(o, &more);
            }
        }
        return Ok(None);
    }
    let (mut native, mut bridged) = (0, 0);
    for e in plan.entries.iter().skip(1).filter(|e| !e.function.starts_with("<module")) {
        if e.tier == pyrock_analysis::Tier::Native {
            native += 1;
        } else {
            bridged += 1;
        }
    }
    let mut sources: Vec<PathBuf> = module.files().into_iter().map(PathBuf::from).collect();
    sources.extend(forced.iter().map(|(p, _)| PathBuf::from(p)));
    for x in &module.externs {
        sources.push(PathBuf::from(&x.path));
        sources.extend(x.header.iter().map(PathBuf::from));
    }
    Ok(Some(Verdict { native, bridged, uses_python: plan.uses_python, sources }))
}

/// `python file.py args...`, replacing this process.
fn run_in_python(o: &Opts) -> Result<ExitCode, String> {
    let mut args = vec![o.file.clone()];
    args.extend(o.passthrough.iter().cloned());
    exec(Path::new(&o.python), &args)
}

/// The pipeline for `run`/`check`/...: `forced` are modules (file, reason) that run through
/// CPython. Hybrid: a module whose code can't be typed natively (an error found by inference,
/// not by the frontend) must not fail the program, so its errors force it into CPython and the
/// program is compiled again.
fn run_forced(o: &Opts, file_name: &str, forced: &[(String, String)]) -> Result<ExitCode, String> {
    let parsed = pyrock_frontend::parse_file_with(&o.file, &o.python, o.mode, forced)?;
    let Some(module) = parsed.module else {
        print_diags(&[o.file.clone()], &parsed.diagnostics);
        return Ok(ExitCode::from(1));
    };
    let files = explain::display_files(&module);
    if o.cmd == "bench" {
        return bench(o, file_name);
    }
    let mut diagnostics = parsed.diagnostics;
    // Inference needs a well-formed HIR; stop early on frontend errors.
    let compiled = if has_errors(&diagnostics) {
        None
    } else {
        let prog = specialize(&module, o.mode);
        diagnostics.extend(prog.diagnostics.iter().cloned());
        let (plan, plan_diags) = plan(&prog);
        diagnostics.extend(plan_diags);
        Some(Compiled { prog, plan, diagnostics: diagnostics.clone() })
    };
    if o.mode == Mode::Hybrid && has_errors(&diagnostics) && forced.len() < 200 {
        let mut more = forced.to_vec();
        for d in diagnostics.iter().filter(|d| d.severity == Severity::Error && d.span.unit != 0) {
            let Some(unit) = module.units.get(d.span.unit as usize) else { continue };
            if more.iter().all(|(p, _)| *p != unit.path) {
                more.push((unit.path.clone(), d.render(&unit.path)));
            }
        }
        if more.len() > forced.len() {
            drop(compiled);
            return run_forced(o, file_name, &more);
        }
    }

    match o.cmd.as_str() {
        "check" => {
            print_diags(&files, &diagnostics);
            if has_errors(&diagnostics) {
                return Ok(ExitCode::from(1));
            }
            let c = compiled.unwrap();
            let (n, b) = c.plan.counts();
            println!(
                "{}: ok ({}) — {n} native and {b} bridged specialization(s), {} CPython boundary site(s), {} linked Rust/C module(s)",
                o.file,
                mode_str(o.mode),
                c.plan.boundaries.len(),
                c.plan.externs_used.len()
            );
            Ok(ExitCode::SUCCESS)
        }
        "explain" => {
            let schemes = generic::infer_schemes(&module);
            if o.format == "json" {
                println!("{}", serde_json::to_string_pretty(&report_json(o, &parsed.python_version, &module, &schemes, compiled.as_ref(), &diagnostics)).unwrap());
            } else {
                explain_text(o, &parsed.python_version, &module, &schemes, compiled.as_ref(), &diagnostics);
            }
            Ok(if has_errors(&diagnostics) { ExitCode::from(1) } else { ExitCode::SUCCESS })
        }
        "emit" | "build" | "run" => {
            if has_errors(&diagnostics) {
                print_diags(&files, &diagnostics);
                return Ok(ExitCode::from(1));
            }
            let c = compiled.unwrap();
            if let Some(t) = &o.target {
                if o.cmd == "run" {
                    return Err(format!("`run` can't start a program built for {t}: use `pyrock build --target {t}` and run the result with a matching runtime"));
                }
                if t.starts_with("wasm") && c.plan.uses_python {
                    print_diags(&files, &diagnostics);
                    return Err(format!("a {t} build can't embed CPython, and this program crosses into it ({} boundary site(s), see `pyrock explain`): make it pass `--mode native-only`", c.plan.boundaries.len()));
                }
            }
            let out_dir = o.out.clone().unwrap_or_else(|| default_out(&o.file));
            // A native-only program is self-contained already: `--standalone` changes nothing.
            let bundle = o.standalone && c.plan.uses_python && o.target.is_none();
            if bundle {
                check_standalone_python(&o.python)?;
            }
            write_project(o, &parsed.python_version, &module, &c, &out_dir, file_name)?;
            if o.cmd == "emit" {
                println!("wrote {}", out_dir.display());
                return Ok(ExitCode::SUCCESS);
            }
            let exe = cargo_build(&out_dir, o.release, true, &o.python, o.target.as_deref())?;
            let bundled = if bundle { append_python_bundle(o, &module.root_dir, &out_dir, &exe)? } else { vec![] };
            if o.target.is_none() {
                let mut sources: Vec<PathBuf> = module.files().into_iter().map(PathBuf::from).collect();
                sources.extend(bundled);
                for x in &module.externs {
                    sources.push(PathBuf::from(&x.path));
                    sources.extend(x.header.iter().map(PathBuf::from));
                }
                cache::store(&out_dir, &cache_settings(o), &sources, &exe);
            }
            if o.cmd == "build" {
                println!("{}", exe.display());
                return Ok(ExitCode::SUCCESS);
            }
            exec(&exe, &o.passthrough)
        }
        "lib" => {
            if has_errors(&diagnostics) {
                print_diags(&files, &diagnostics);
                eprintln!("pyrock: the program has errors pyrock can't work around; fix them or leave those modules in Python");
                return Ok(ExitCode::from(1));
            }
            let c = compiled.unwrap();
            lib(o, &module, &c, file_name)
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    }
}

/// `pyrock lib`: a Rust library crate (no PyO3) exposing the exported modules'
/// top-level functions, and `pyrock-lib.json` describing them for a host that
/// generates its own Python bindings (PRDK).
fn lib(o: &Opts, module: &pyrock_ir::Module, c: &Compiled, file_name: &str) -> Result<ExitCode, String> {
    let mut units = Vec::new();
    let all: Vec<String> = module.units.iter().skip(1).map(|u| u.name.clone()).collect();
    for name in if o.export_all { &all } else { &o.export } {
        match module.units.iter().position(|u| &u.name == name) {
            Some(0) => return Err(format!("`{name}` is the entry file; export the modules it imports")),
            Some(u) => units.push(u),
            None => {
                let known: Vec<&str> = module.units.iter().skip(1).map(|u| u.name.as_str()).collect();
                return Err(format!("--export {name}: not a module the entry file compiles natively (compiled modules: {})", if known.is_empty() { "none".into() } else { known.join(", ") }));
            }
        }
    }
    let out = o.out.clone().unwrap_or_else(|| {
        let p = Path::new(&o.file);
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("main");
        p.parent().unwrap_or(Path::new(".")).join(".pyrock").join(format!("{stem}-lib"))
    });
    let opts = pyrock_codegen_rust::EmitOptions { fast_float: o.fast_float, interrupt_checks: true, standalone: false };
    let (emitted, exports, skipped) = pyrock_codegen_rust::emit_lib(&c.prog, &c.plan, file_name, &units, opts);
    std::fs::create_dir_all(out.join("src")).map_err(|e| e.to_string())?;
    let rt = runtime_path()?;
    // Named by the output directory only: renaming the entry file doesn't rename
    // the crate, so a host's lock file stays valid.
    let name = crate_name("lib", &out);
    let build_deps = if emitted.build_rs.is_some() { "\n[build-dependencies]\ncc = \"1\"\n" } else { "" };
    let cargo = format!(
        "# Generated by pyrock lib. Do not edit.\n[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n[lib]\npath = \"src/lib.rs\"\n\n[dependencies]\npyrock-runtime = {{ path = {:?} }}\n{build_deps}\n[workspace]\n",
        rt.display().to_string()
    );
    write_if_changed(&out.join("Cargo.toml"), &cargo)?;
    write_if_changed(&out.join("src/lib.rs"), &emitted.main_rs)?;
    match &emitted.build_rs {
        Some(b) => write_if_changed(&out.join("build.rs"), b)?,
        None => {
            let _ = std::fs::remove_file(out.join("build.rs"));
        }
    }
    let mut sources: Vec<String> = module.files().into_iter().map(|f| std::path::absolute(&f).map(|p| p.display().to_string()).unwrap_or(f)).collect();
    for x in &module.externs {
        sources.push(x.path.clone());
        sources.extend(x.header.iter().cloned());
    }
    use pyrock_codegen_rust::ExportKind as K;
    let tj = |t: pyrock_ir::Ty| ty_json(module, t);
    let entry_json = |e: &pyrock_codegen_rust::Export, skip_self: bool| {
        serde_json::json!({
            "name": e.name, "symbol": e.symbol, "line": e.line,
            "kind": match e.kind { K::Function => "function", K::Constructor => "constructor", K::Method => "method", K::Property => "property", K::Getter => "get", K::Setter => "set" },
            "params": e.params.iter().skip(usize::from(skip_self)).map(|(n, t)| serde_json::json!({"name": n, "type": tj(*t)})).collect::<Vec<_>>(),
            "returns": tj(e.ret),
            "effects": e.effects,
        })
    };
    let mut classes: Vec<serde_json::Value> = Vec::new();
    for e in exports.iter().filter(|e| e.class.is_some()) {
        let (m, c) = (&e.module, e.class.as_deref().unwrap());
        let idx = match classes.iter().position(|x| x["module"] == m.as_str() && x["name"] == c) {
            Some(i) => i,
            None => {
                let cd = module.classes.iter().find(|cd| cd.name.rsplit('.').next() == Some(c) && module.units[cd.unit].name == *m).unwrap();
                classes.push(serde_json::json!({"module": m, "name": c, "rust": cd.rust, "constructors": [], "methods": [], "attributes": []}));
                classes.len() - 1
            }
        };
        let x = &mut classes[idx];
        match e.kind {
            K::Constructor => x["constructors"].as_array_mut().unwrap().push(entry_json(e, false)),
            K::Method | K::Property => x["methods"].as_array_mut().unwrap().push(entry_json(e, true)),
            K::Getter => x["attributes"].as_array_mut().unwrap().push(serde_json::json!({"name": e.name, "type": tj(e.ret), "get": e.symbol})),
            K::Setter => {
                if let Some(a) = x["attributes"].as_array_mut().unwrap().iter_mut().find(|a| a["name"] == e.name.as_str()) {
                    a["set"] = serde_json::json!(e.symbol);
                }
            }
            K::Function => {}
        }
    }
    let desc = serde_json::json!({
        "format": 2,
        "pyrock_version": env!("CARGO_PKG_VERSION"),
        "entry": o.file,
        "crate": name,
        "runtime": rt.display().to_string(),
        "float_semantics": if o.fast_float { "fast" } else { "cpython" },
        "int_semantics": "i64-checked",
        "interrupt": "rt::set_interrupt_check (polled every 1024 loop iterations)",
        "sources": sources,
        "modules": units.iter().map(|&u| serde_json::json!({
            "name": module.units[u].name,
            "path": std::path::absolute(&module.units[u].path).map(|p| p.display().to_string()).unwrap_or_else(|_| module.units[u].path.clone()),
        })).collect::<Vec<_>>(),
        "functions": exports.iter().filter(|e| e.kind == K::Function).map(|e| {
            let mut j = entry_json(e, false);
            j["module"] = serde_json::json!(e.module);
            j
        }).collect::<Vec<_>>(),
        "classes": classes,
        "not_exported": skipped.iter().map(|x| serde_json::json!({"module": x.module, "name": x.name, "reason": x.reason})).collect::<Vec<_>>(),
    });
    write_if_changed(&out.join("pyrock-lib.json"), &serde_json::to_string_pretty(&desc).unwrap())?;
    // Build it once, so a pyrock code generation bug shows up here, not in the host.
    let st = Command::new(cargo_bin())
        .args(["build", "-q", "--manifest-path"])
        .arg(out.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target_dir())
        .status()
        .map_err(|e| format!("failed to run cargo: {e}"))?;
    if !st.success() {
        return Err("cargo build of the generated library failed (this is a pyrock bug)".into());
    }
    for x in &skipped {
        eprintln!("pyrock: not exported: {}.{}: {}", x.module, x.name, x.reason);
    }
    let names: Vec<&str> = units.iter().map(|&u| module.units[u].name.as_str()).collect();
    println!("{}: {} function(s) exported from {}", out.display(), exports.len(), names.join(", "));
    Ok(ExitCode::SUCCESS)
}

/// A boundary type as structured JSON (`{"kind": "list", "item": {"kind": "float"}}`,
/// `{"kind": "class", "module": "car", "name": "Car", "rust": "car_Car"}`).
fn ty_json(module: &pyrock_ir::Module, t: pyrock_ir::Ty) -> serde_json::Value {
    use pyrock_ir::{Comp, Ty};
    let kind = |k: &str| serde_json::json!({"kind": k});
    match t {
        Ty::Int => kind("int"),
        Ty::Float => kind("float"),
        Ty::Bool => kind("bool"),
        Ty::Str => kind("str"),
        Ty::None => kind("none"),
        _ if t.union_members().is_none() && t.class_id().is_some() => {
            let cd = module.class(t.class_id().unwrap());
            serde_json::json!({"kind": "class", "module": module.units[cd.unit].name, "name": cd.name.rsplit('.').next().unwrap_or(&cd.name), "rust": cd.rust})
        }
        _ => match t.as_comp() {
            Some(Comp::List(e)) => serde_json::json!({"kind": "list", "item": ty_json(module, e)}),
            Some(Comp::TupleVar(e)) => serde_json::json!({"kind": "tuple", "item": ty_json(module, e)}),
            Some(Comp::Tuple(items)) => serde_json::json!({"kind": "tuple", "items": items.iter().map(|x| ty_json(module, *x)).collect::<Vec<_>>()}),
            Some(Comp::Dict(k, v)) => serde_json::json!({"kind": "dict", "key": ty_json(module, k), "value": ty_json(module, v)}),
            Some(Comp::Opt(e)) => serde_json::json!({"kind": "optional", "item": ty_json(module, e)}),
            _ => serde_json::json!({"kind": "unsupported", "py": t.py_name()}),
        },
    }
}

fn default_out(file: &str) -> PathBuf {
    let p = Path::new(file);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("main");
    p.parent().unwrap_or(Path::new(".")).join(".pyrock").join(stem)
}

/// Cargo package name: the script stem plus a hash of the absolute output
/// directory, so projects never collide in the shared build cache (e.g.
/// many different `main.py` programs).
fn crate_name(file_name: &str, out: &Path) -> String {
    let stem = file_name.trim_end_matches(".py");
    let s: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    let abs = std::path::absolute(out).unwrap_or_else(|_| out.to_path_buf());
    let mut h: u32 = 2166136261; // FNV-1a: stable across Rust versions
    for b in abs.to_string_lossy().bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    format!("pyrock_{s}_{h:08x}")
}

/// Shared Cargo target dir: `$PYROCK_TARGET_DIR`, else `$XDG_CACHE_HOME/pyrock/target`,
/// else `~/.cache/pyrock/target`. Keeps the runtime and PyO3 compiled once.
fn target_dir() -> PathBuf {
    if let Ok(p) = std::env::var("PYROCK_TARGET_DIR") {
        return PathBuf::from(p);
    }
    let cache = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".cache"));
    cache.join("pyrock").join("target")
}

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/runtime_files.rs"));
}

/// The runtime crate generated projects depend on: `$PYROCK_RUNTIME`, else
/// the copy embedded in this binary, extracted once per content hash into
/// `<cache>/pyrock/runtime/<hash>` (so the binary works from anywhere).
fn runtime_path() -> Result<PathBuf, String> {
    if let Ok(p) = std::env::var("PYROCK_RUNTIME") {
        return Ok(PathBuf::from(p));
    }
    let base = target_dir().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("runtime").join(embedded::RUNTIME_HASH);
    if dir.join("Cargo.toml").is_file() {
        return Ok(dir);
    }
    // Write to a fresh directory, then rename: concurrent builds never see a
    // half-written crate.
    let tmp = base.join("runtime").join(format!(".{}-{}", embedded::RUNTIME_HASH, std::process::id()));
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(tmp.join("src"))?;
        for (path, text) in embedded::RUNTIME_FILES {
            let text = if *path == "Cargo.toml" { standalone_manifest(text) } else { text.to_string() };
            std::fs::write(tmp.join(path), text)?;
        }
        Ok(())
    };
    write().map_err(|e| format!("cannot extract the pyrock runtime into {}: {e}", tmp.display()))?;
    if std::fs::rename(&tmp, &dir).is_err() {
        // Another process won the race.
        let _ = std::fs::remove_dir_all(&tmp);
    }
    Ok(dir)
}

/// The runtime's manifest without workspace inheritance.
fn standalone_manifest(text: &str) -> String {
    text.replace("version.workspace = true", &format!("version = {:?}", env!("CARGO_PKG_VERSION")))
        .replace("edition.workspace = true", "edition = \"2021\"")
}

/// The build interpreter's module search path, embedded into the binary so
/// runtime imports see the same packages (venvs included).
fn python_paths(python: &str, root_dir: &str) -> Vec<String> {
    let out = Command::new(python).args(["-c", "import sys, json; print(json.dumps(sys.path))"]).output();
    let mut paths = vec![root_dir.to_string()];
    if let Ok(o) = out {
        if let Ok(v) = serde_json::from_slice::<Vec<String>>(&o.stdout) {
            paths.extend(v.into_iter().filter(|p| !p.is_empty()));
        }
    }
    paths.dedup();
    paths
}

/// `PYTHONFRAMEWORKPREFIX` of a macOS framework build of Python (the folder
/// holding `Python3.framework`), or None.
fn python_framework_prefix(python: &str) -> Option<String> {
    let out = Command::new(python).args(["-c", "import sysconfig; print(sysconfig.get_config_var('PYTHONFRAMEWORKPREFIX') or '')"]).output().ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!p.is_empty()).then_some(p)
}

/// Libraries of the C library itself: always linked dynamically (a static glibc can't load
/// anything and warns on `dlopen`/NSS use).
const GLIBC_LIBS: &[&str] = &["c", "m", "dl", "pthread", "rt", "util"];
/// Where a standalone build looks for system libraries' static archives (`libssl.a`, ...).
const STATIC_LIB_DIRS: &[&str] = &["/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/lib", "/usr/local/lib"];

/// `build.rs` lines that link the build interpreter's libpython the way that interpreter
/// itself is linked (Linux):
///
/// * a static interpreter (`Py_ENABLE_SHARED = 0`, with its `libpython3.x.a`, such as one made
///   by `scripts/build_static_python.sh`): the archive is linked into the binary, as `python3`
///   is built. Distribution `libpython3.x.so` builds are usually not PGO-optimized (Debian's
///   runs Python code ~35% slower than its own static `python3`). The binary is linked as a
///   non-PIE executable (CPython's static objects aren't position-independent, as in `python3`)
///   and exports the C API, so the stdlib's extension modules (`lib-dynload/*.so`) load.
/// * a shared libpython outside the system folders (uv, python-build-standalone, pyenv,
///   conda): an rpath to it. Without one the binary, compiled against that interpreter, would
///   load the system's `libpython3.x.so` at run time: another build, maybe another release.
fn python_link_lines(python: &str, standalone: bool) -> Vec<String> {
    const QUERY: &str = "import sysconfig as s\nfor k in ('Py_ENABLE_SHARED', 'LIBDIR', 'LIBPL', 'LIBRARY', 'LIBS', 'SYSLIBS', 'MODLIBS'):\n    print(s.get_config_var(k) or '')";
    let Ok(out) = Command::new(python).args(["-c", QUERY]).output() else { return vec![] };
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let v: Vec<&str> = text.lines().map(str::trim).collect();
    let [shared, libdir, libpl, library, libs, syslibs, modlibs] = v[..] else { return vec![] };
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    if shared != "1" {
        let archive = [libdir, libpl].iter().map(|d| Path::new(d).join(library)).find(|p| library.ends_with(".a") && p.is_file());
        let Some(archive) = archive else { return vec![] };
        let dir = archive.parent().unwrap().display().to_string();
        let mut lines = vec![
            format!("cargo:rustc-link-search=native={}", quote(&dir)),
            "cargo:rustc-link-arg-bins=-no-pie".to_string(),
            "cargo:rustc-link-arg-bins=-Wl,--export-dynamic".to_string(),
        ];
        // The libraries of the extension modules built into the archive (MODLIBS: OpenSSL,
        // libffi, zlib, ...), then the interpreter's own (LIBS, SYSLIBS).
        let flags: Vec<&str> = modlibs.split_whitespace().chain(libs.split_whitespace()).chain(syslibs.split_whitespace()).collect();
        for flag in &flags {
            if let Some(dir) = flag.strip_prefix("-L") {
                lines.push(format!("cargo:rustc-link-search=native={}", quote(dir)));
            }
        }
        // Archives of built-in modules (`Modules/_decimal/libmpdec/libmpdec.a`, relative to the
        // interpreter's build folder): installed next to libpython by build_static_python.sh.
        for flag in flags.iter().filter(|f| f.ends_with(".a")) {
            let p = Path::new(flag);
            let found = if p.is_absolute() && p.is_file() {
                Some(p.to_path_buf())
            } else {
                p.file_name().and_then(|n| [libpl, libdir].iter().map(|d| Path::new(d).join(n)).find(|q| q.is_file()))
            };
            if let Some(a) = found {
                lines.push(format!("cargo:rustc-link-arg-bins={}", quote(&a.display().to_string())));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for flag in flags.iter().filter(|f| f.starts_with("-l")) {
            if !seen.insert(*flag) {
                continue;
            }
            // Standalone: link a library's static archive when there is one, so the binary
            // needs nothing but the C library on the machine it runs on.
            let lib = &flag[2..];
            let static_archive = standalone && !GLIBC_LIBS.contains(&lib) && STATIC_LIB_DIRS.iter().any(|d| Path::new(d).join(format!("lib{lib}.a")).is_file());
            let flag = if static_archive { format!("-l:lib{lib}.a") } else { flag.to_string() };
            lines.push(format!("cargo:rustc-link-arg-bins={}", quote(&flag)));
        }
        return lines;
    }
    let system = ["/usr/lib", "/lib", "/usr/lib64", "/lib64"].iter().any(|d| libdir == *d || libdir.starts_with(&format!("{d}/")));
    if !libdir.is_empty() && !system && Path::new(libdir).is_dir() {
        return vec![format!("cargo:rustc-link-arg=-Wl,-rpath,{}", quote(libdir))];
    }
    vec![]
}

fn write_project(o: &Opts, py: &str, module: &pyrock_ir::Module, c: &Compiled, out: &Path, file_name: &str) -> Result<(), String> {
    let py_paths = if c.plan.uses_python { python_paths(&o.python, &module.root_dir) } else { vec![] };
    let emitted = pyrock_codegen_rust::emit_with(&c.prog, &c.plan, file_name, &py_paths, pyrock_codegen_rust::EmitOptions { fast_float: o.fast_float, standalone: o.standalone, ..Default::default() });
    std::fs::create_dir_all(out.join("src")).map_err(|e| e.to_string())?;
    let rt = runtime_path()?;
    let features = if c.plan.uses_python { ", features = [\"python\"]" } else { "" };
    // macOS framework Pythons (Xcode's /usr/bin/python3) are linked as
    // `@rpath/Python3.framework/...`: the binary needs an rpath to the folder
    // that holds the framework.
    let link_lines: Vec<String> = if !c.plan.uses_python {
        vec![]
    } else if cfg!(target_os = "macos") {
        python_framework_prefix(&o.python).map(|p| format!("cargo:rustc-link-arg=-Wl,-rpath,{}", p.replace('\\', "\\\\").replace('"', "\\\""))).into_iter().collect()
    } else if cfg!(target_os = "linux") {
        python_link_lines(&o.python, o.standalone)
    } else {
        vec![]
    };
    let mut build_rs = emitted.build_rs.clone();
    if !link_lines.is_empty() {
        let lines: String = link_lines.iter().map(|l| format!("    println!(\"{l}\");\n")).collect();
        build_rs = Some(match build_rs {
            Some(b) => b.replacen("fn main() {\n", &format!("fn main() {{\n{lines}"), 1),
            None => format!("// Generated by pyrock: links the build interpreter's libpython as that interpreter is linked.\nfn main() {{\n{lines}}}\n"),
        });
    }
    let build_deps = if emitted.build_rs.is_some() { "\n[build-dependencies]\ncc = \"1\"\n" } else { "" };
    // Cargo dependencies declared by linked Rust modules (`// pyrock: dep regex = "1"`).
    let mut rust_deps = String::new();
    for (i, x) in module.externs.iter().enumerate() {
        if c.plan.externs_used.contains(&i) {
            for d in &x.deps {
                if !rust_deps.contains(d.as_str()) {
                    rust_deps.push_str(d);
                    rust_deps.push('\n');
                }
            }
        }
    }
    let cargo = format!(
        "# Generated by pyrock. Do not edit.\n[package]\nname = \"{}\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n[dependencies]\npyrock-runtime = {{ path = {:?}{features} }}\n{rust_deps}{build_deps}\n[profile.release]\ncodegen-units = 1\npanic = \"abort\"\n\n[workspace]\n",
        crate_name(file_name, out),
        rt.display().to_string()
    );
    write_if_changed(&out.join("Cargo.toml"), &cargo)?;
    write_if_changed(&out.join("src/main.rs"), &emitted.main_rs)?;
    match &build_rs {
        Some(b) => write_if_changed(&out.join("build.rs"), b)?,
        None => {
            let _ = std::fs::remove_file(out.join("build.rs"));
        }
    }
    let files = module.files();
    let smap: Vec<_> = emitted
        .source_map
        .iter()
        .map(|(f, s)| serde_json::json!({"rust_fn": f, "python": {"file": files.get(s.unit as usize), "line": s.line, "col": s.col}}))
        .collect();
    write_if_changed(&out.join("pyrock.sourcemap.json"), &serde_json::to_string_pretty(&serde_json::json!({"file": file_name, "functions": smap})).unwrap())?;
    let schemes = generic::infer_schemes(module);
    let report = report_json(o, py, module, &schemes, Some(c), &c.diagnostics);
    write_if_changed(&out.join("pyrock-report.json"), &serde_json::to_string_pretty(&report).unwrap())?;
    Ok(())
}

/// Avoid touching mtimes so cargo's incremental cache stays warm.
fn write_if_changed(p: &Path, content: &str) -> Result<(), String> {
    if std::fs::read_to_string(p).ok().as_deref() == Some(content) {
        return Ok(());
    }
    std::fs::write(p, content).map_err(|e| format!("{}: {e}", p.display()))
}

fn cargo_bin() -> String {
    if let Ok(c) = std::env::var("CARGO") {
        return c;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let p = Path::new(&home).join(".cargo/bin/cargo");
    if p.exists() {
        p.display().to_string()
    } else {
        "cargo".into()
    }
}

/// Build the generated project; returns the executable path.
fn cargo_build(out: &Path, release: bool, quiet: bool, python: &str, triple: Option<&str>) -> Result<PathBuf, String> {
    let target = target_dir();
    let mut cmd = Command::new(cargo_bin());
    // PyO3 links against the same interpreter that parsed the program.
    cmd.arg("build").arg("--manifest-path").arg(out.join("Cargo.toml")).env("CARGO_TARGET_DIR", &target).env("PYO3_PYTHON", python);
    // PyO3 copies a static interpreter's libpython3.x.a into its own compiled crate. Its
    // build script reruns when this changes, so an interpreter rebuilt in place (same path,
    // new libpython) is relinked instead of a stale archive kept in Cargo's cache.
    cmd.env("PYO3_ENVIRONMENT_SIGNATURE", interpreter_signature(python));
    // Source paths compiled into the binary (panic locations in the runtime,
    // the standard library and dependencies) show the home directory as `~`,
    // so a shared binary doesn't carry the user name. Cargo appends this to
    // any `build.rustflags` already configured.
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        let flag = format!("--remap-path-prefix={}=~", home.to_string_lossy());
        cmd.arg("--config").arg(format!("build.rustflags=[{}]", serde_json::to_string(&flag).unwrap()));
    }
    if release {
        cmd.arg("--release");
    }
    if quiet {
        cmd.arg("-q");
    }
    if let Some(t) = triple {
        cmd.arg("--target").arg(t);
    }
    let st = cmd.status().map_err(|e| format!("failed to run cargo: {e}"))?;
    if !st.success() {
        return Err("cargo build of the generated project failed (if the error is inside an imported .rs/.c file, fix it there; otherwise this is a pyrock bug)".into());
    }
    let cargo_toml = std::fs::read_to_string(out.join("Cargo.toml")).map_err(|e| e.to_string())?;
    let name = cargo_toml.lines().find_map(|l| l.strip_prefix("name = \"")).and_then(|l| l.strip_suffix('"')).unwrap_or("main");
    let profile = if release { "release" } else { "debug" };
    let ext = match triple {
        Some(t) if t.starts_with("wasm") => ".wasm",
        Some(t) if t.contains("windows") => ".exe",
        None if cfg!(windows) => ".exe",
        _ => "",
    };
    let built = match triple {
        Some(t) => target.join(t).join(profile).join(format!("{name}{ext}")),
        None => target.join(profile).join(name),
    };
    // Stable location next to the generated project: .pyrock/<stem>/<stem>
    let stem = name.strip_prefix("pyrock_").and_then(|n| n.rsplit_once('_')).map(|(s, _)| s).unwrap_or(name);
    let exe = out.join(format!("{stem}{ext}"));
    // Copy next to it, then rename over it: replacing works even while the
    // previous build is still running ("Text file busy" when copying onto it).
    let tmp = exe.with_extension(format!("tmp{}", std::process::id()));
    std::fs::copy(&built, &tmp).map_err(|e| format!("copying {} to {}: {e}", built.display(), tmp.display()))?;
    std::fs::rename(&tmp, &exe).map_err(|e| format!("replacing {}: {e}", exe.display()))?;
    Ok(exe)
}

fn explain_text(o: &Opts, py: &str, module: &pyrock_ir::Module, schemes: &generic::Schemes, c: Option<&Compiled>, diags: &[Diagnostic]) {
    print!("{}", explain::explain_text(&o.file, o.mode, py, module, schemes, c.map(|c| &c.plan), diags));
}

fn report_json(o: &Opts, py: &str, module: &pyrock_ir::Module, schemes: &generic::Schemes, c: Option<&Compiled>, diags: &[Diagnostic]) -> serde_json::Value {
    let generics: Vec<_> = schemes.by_func.iter().map(|(fid, s)| generic::render(&module.funcs[*fid].name, s)).collect();
    let (specs, unreachable, boundaries) = match c {
        Some(c) => (
            serde_json::to_value(&c.plan.entries[1..]).unwrap(),
            serde_json::to_value(&c.plan.unreachable).unwrap(),
            serde_json::to_value(&c.plan.boundaries).unwrap(),
        ),
        None => (serde_json::json!([]), serde_json::json!([]), serde_json::json!([])),
    };
    let (native, bridge) = c.map(|c| c.plan.counts()).unwrap_or((0, 0));
    let externs: Vec<_> = module
        .externs
        .iter()
        .map(|x| {
            serde_json::json!({
                "name": x.name, "lang": x.lang, "path": x.path, "header": x.header,
                "functions": x.funcs.iter().map(|f| serde_json::json!({
                    "name": f.name,
                    "params": f.params.iter().map(|p| p.rust()).collect::<Vec<_>>(),
                    "ret": f.ret.rust(),
                    "fallible": f.fallible,
                })).collect::<Vec<_>>(),
                "skipped": x.skipped,
            })
        })
        .collect();
    serde_json::json!({
        "pyrock_version": env!("CARGO_PKG_VERSION"),
        "file": o.file,
        "files": module.files(),
        "mode": o.mode,
        "parser": {"protocol": pyrock_frontend::PROTOCOL, "cpython": py},
        "int_semantics": "i64-checked",
        "float_semantics": if o.fast_float { "fast (x**2, x**3 as multiplication)" } else { "cpython (C library pow)" },
        "imports": module.imports,
        "externs": externs,
        "generic_signatures": generics,
        "specializations": specs,
        "unreachable_functions": unreachable,
        "boundaries": boundaries,
        "counts": {"native": native, "bridge": bridge},
        "diagnostics": diags,
        "runtime_requirements": {
            "cpython": c.map(|c| c.plan.uses_python).unwrap_or(false),
            "c_compiler": module.externs.iter().any(|x| x.lang == pyrock_ir::Lang::C),
        },
    })
}

fn bench(o: &Opts, file_name: &str) -> Result<ExitCode, String> {
    let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
    let out_dir = o.out.clone().unwrap_or_else(|| default_out(&o.file));
    // Reuse the normal build path in release mode.
    let st = Command::new(&exe_path)
        .args(["build", &o.file, "--release", "--python", &o.python, "--out"])
        .arg(&out_dir)
        .args(if o.fast_float { &["--fast-float"][..] } else { &[] })
        .stdout(std::process::Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if !st.status.success() {
        eprint!("{}", String::from_utf8_lossy(&st.stderr));
        return Ok(ExitCode::from(1));
    }
    let exe = String::from_utf8_lossy(&st.stdout).trim().to_string();
    struct Run {
        time: Duration,
        out: std::process::Output,
    }
    let time = |cmd: &mut Command| -> Result<Run, String> {
        let t = Instant::now();
        let out = cmd.output().map_err(|e| e.to_string())?;
        Ok(Run { time: t.elapsed(), out })
    };
    // A failed run has no meaningful time: report it and stop.
    let failed = |who: &str, cmd: &str, r: &Run| {
        let err = String::from_utf8_lossy(&r.out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
        eprintln!("pyrock bench: the {who} run failed ({}), so there is nothing to compare: {cmd}", exit_desc(&r.out.status));
        for l in tail {
            eprintln!("  | {l}");
        }
    };
    let shown_exe = explain::display_path(&exe);
    let py_cmd = format!("{} {}", o.python, o.file);
    let mut native = Vec::new();
    let mut python = Vec::new();
    for _ in 0..o.runs {
        let n = time(&mut Command::new(&exe))?;
        let p = time(Command::new(&o.python).arg(&o.file))?;
        if !p.out.status.success() {
            failed("CPython", &py_cmd, &p);
            return Ok(ExitCode::from(1));
        }
        if !n.out.status.success() {
            failed("native", &shown_exe, &n);
            return Ok(ExitCode::from(1));
        }
        if n.out.stdout != p.out.stdout {
            eprintln!("pyrock bench: stdout differs between CPython and the native build, so the times are not comparable");
            eprintln!("  first difference at line {}", first_diff_line(&p.out.stdout, &n.out.stdout));
            return Ok(ExitCode::from(1));
        }
        native.push(n.time);
        python.push(p.time);
    }
    let stats = |v: &mut Vec<Duration>| {
        v.sort();
        (v[v.len() / 2], v[0], v[v.len() - 1])
    };
    let (nm, nmin, nmax) = stats(&mut native);
    let (pm, pmin, pmax) = stats(&mut python);
    let cargo = cargo_bin();
    let rustc_path = Path::new(&cargo).parent().map(|d| d.join("rustc")).filter(|p| p.exists()).unwrap_or_else(|| "rustc".into());
    let rustc = Command::new(rustc_path).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let pyv = Command::new(&o.python).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let speedup = pm.as_secs_f64() / nm.as_secs_f64();
    println!("pyrock bench {file_name}  ({} runs each, wall clock incl. process startup)", o.runs);
    if o.hardware {
        let cpu = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|s| s.lines().find(|l| l.starts_with("model name")).map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string()))
            .or_else(|| Command::new("sysctl").args(["-n", "machdep.cpu.brand_string"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "unknown".into());
        println!("  hardware : {cpu}");
    }
    println!("  versions : {pyv}; {rustc}; pyrock {}", env!("CARGO_PKG_VERSION"));
    println!("  command  : {py_cmd} | {shown_exe}");
    println!("  python   : median {:>9.3} ms   (min {:.3}, max {:.3})", ms(pm), ms(pmin), ms(pmax));
    println!("  native   : median {:>9.3} ms   (min {:.3}, max {:.3})", ms(nm), ms(nmin), ms(nmax));
    println!("  speedup  : {speedup:.2}x (median python / median native)");
    println!("  output   : both exit 0, stdout identical in every run");
    if let Some(min) = o.min_speedup {
        if speedup < min {
            eprintln!("pyrock bench: speedup {speedup:.2}x is below --min-speedup {min}");
            return Ok(ExitCode::from(1));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn exit_desc(st: &std::process::ExitStatus) -> String {
    match st.code() {
        Some(c) => format!("exit status {c}"),
        None => "killed by a signal".into(),
    }
}

/// 1-based line number of the first difference between two outputs.
fn first_diff_line(a: &[u8], b: &[u8]) -> usize {
    let (a, b) = (String::from_utf8_lossy(a), String::from_utf8_lossy(b));
    let mut al = a.lines();
    let mut bl = b.lines();
    let mut n = 1;
    loop {
        match (al.next(), bl.next()) {
            (Some(x), Some(y)) if x == y => n += 1,
            (None, None) => return n,
            _ => return n,
        }
    }
}


fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
