//! Compile cache for `pyrock run`.
//!
//! After every successful `build`/`run`, a stamp next to the generated project
//! (`.pyrock/<stem>/pyrock-cache-<profile>.json`) records what the executable was
//! built from. The next `pyrock run` checks the stamp *before* parsing anything:
//! if nothing it depends on has changed, the executable starts immediately (no
//! CPython parse, no inference, no Cargo).
//!
//! The stamp covers:
//! * every compiled `.py` unit and every linked `.rs` / `.c` / `.h` file (content hash);
//! * the names in each directory holding one of those files, so a new or removed
//!   module that would change import resolution forces a rebuild;
//! * the build settings: pyrock binary (version and file identity, so a rebuilt
//!   compiler never reuses old output), mode, profile, `--python` and the
//!   interpreter's file identity, `PYROCK_RUNTIME`;
//! * the executable's own size and modification time, so an executable replaced
//!   by another build (another mode, a hand edit) is never taken as current.
//!
//! Not covered: system libraries a C file links (`pkg-config`) and Cargo
//! dependencies' registry contents. Change detection, not security: hashes are
//! 64-bit FNV-1a.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Input {
    path: String,
    len: u64,
    hash: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Dir {
    path: String,
    names: String,
}

#[derive(Serialize, Deserialize, Debug)]
struct Stamp {
    /// Stamp format; bumped when its meaning changes.
    format: u32,
    settings: String,
    inputs: Vec<Input>,
    dirs: Vec<Dir>,
    exe: String,
    exe_len: u64,
    exe_mtime_ns: u128,
}

const FORMAT: u32 = 1;

/// Build settings that change the generated program.
pub struct Settings<'a> {
    pub release: bool,
    pub native_only: bool,
    pub fast_float: bool,
    pub python: &'a str,
    pub standalone: bool,
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    h
}

fn stamp_path(out: &Path, release: bool) -> PathBuf {
    out.join(if release { "pyrock-cache-release.json" } else { "pyrock-cache-debug.json" })
}

fn identity(p: &Path) -> String {
    match std::fs::metadata(p) {
        Ok(m) => format!("{}:{}", m.len(), mtime_ns(&m)),
        Err(_) => "missing".into(),
    }
}

fn mtime_ns(m: &std::fs::Metadata) -> u128 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0)
}

/// `python3` → the file `PATH` resolves it to (no subprocess: this runs on every cache hit).
fn resolve_program(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Some(PathBuf::from(name));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

fn settings_key(s: &Settings) -> String {
    let me = std::env::current_exe().map(|p| identity(&p)).unwrap_or_default();
    let py = resolve_program(s.python).and_then(|p| p.canonicalize().ok()).map(|p| format!("{}={}", p.display(), identity(&p))).unwrap_or_else(|| s.python.to_string());
    let text = format!(
        "pyrock {} [{me}] release={} native_only={} fast_float={} standalone={} python={} runtime={}",
        env!("CARGO_PKG_VERSION"),
        s.release,
        s.native_only,
        s.fast_float,
        s.standalone,
        py,
        std::env::var("PYROCK_RUNTIME").unwrap_or_default()
    );
    format!("{:016x}", fnv(text.as_bytes()))
}

fn input(path: &Path) -> Option<Input> {
    let bytes = std::fs::read(path).ok()?;
    Some(Input { path: path.display().to_string(), len: bytes.len() as u64, hash: format!("{:016x}", fnv(&bytes)) })
}

fn dir(path: &Path) -> Option<Dir> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != ".pyrock" && n != "__pycache__")
        .collect();
    names.sort();
    Some(Dir { path: path.display().to_string(), names: format!("{:016x}", fnv(names.join("\n").as_bytes())) })
}

/// The executable recorded for `out`, if everything it was built from is unchanged.
pub fn lookup(out: &Path, s: &Settings) -> Option<PathBuf> {
    let text = std::fs::read_to_string(stamp_path(out, s.release)).ok()?;
    let st: Stamp = serde_json::from_str(&text).ok()?;
    if st.format != FORMAT || st.settings != settings_key(s) {
        return None;
    }
    let exe = PathBuf::from(&st.exe);
    let m = std::fs::metadata(&exe).ok()?;
    if m.len() != st.exe_len || mtime_ns(&m) != st.exe_mtime_ns {
        return None;
    }
    unchanged(&st).then_some(exe)
}

/// Every recorded input and directory listing is as it was.
fn unchanged(st: &Stamp) -> bool {
    for i in &st.inputs {
        // Size first: a changed length needs no read.
        let same_len = std::fs::metadata(&i.path).map(|m| m.len() == i.len).unwrap_or(false);
        if !same_len || input(Path::new(&i.path)).as_ref() != Some(i) {
            return false;
        }
    }
    st.dirs.iter().all(|d| dir(Path::new(&d.path)).as_ref() == Some(d))
}

const PYTHON_STAMP: &str = "pyrock-cache-python.json";

fn python_key(s: &Settings, key: &str) -> String {
    format!("{:016x}", fnv(format!("{} {key}", settings_key(s)).as_bytes()))
}

/// `--compile auto` decided to run the program in the interpreter (stamp
/// `pyrock-cache-python.json`), and nothing that decision depends on has changed.
pub fn lookup_python(out: &Path, s: &Settings, key: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(out.join(PYTHON_STAMP)) else { return false };
    let Ok(st) = serde_json::from_str::<Stamp>(&text) else { return false };
    st.format == FORMAT && st.settings == python_key(s, key) && unchanged(&st)
}

/// Record a decision to run the program in the interpreter. A later build doesn't need to
/// remove it: once the program or the settings change, its inputs or key no longer match.
pub fn store_python(out: &Path, s: &Settings, key: &str, sources: &[PathBuf]) {
    let _ = try_store_stamp(&out.join(PYTHON_STAMP), python_key(s, key), sources, None);
}

/// Record what `exe` was built from. `sources` are the compiled and linked files.
/// Failure to write the stamp only costs a rebuild next time, so it is ignored.
pub fn store(out: &Path, s: &Settings, sources: &[PathBuf], exe: &Path) {
    let _ = try_store(out, s, sources, exe);
}

fn try_store(out: &Path, s: &Settings, sources: &[PathBuf], exe: &Path) -> Option<()> {
    try_store_stamp(&stamp_path(out, s.release), settings_key(s), sources, Some(exe))
}

fn try_store_stamp(path: &Path, settings: String, sources: &[PathBuf], exe: Option<&Path>) -> Option<()> {
    let mut inputs = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for p in sources {
        let p = p.canonicalize().ok()?;
        inputs.push(input(&p)?);
        let d = p.parent()?.to_path_buf();
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    let (exe, exe_len, exe_mtime_ns) = match exe {
        Some(exe) => {
            let exe = exe.canonicalize().ok()?;
            let m = std::fs::metadata(&exe).ok()?;
            (exe.display().to_string(), m.len(), mtime_ns(&m))
        }
        // A decision to run in the interpreter: no executable.
        None => (String::new(), 0, 0),
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let st = Stamp { format: FORMAT, settings, inputs, dirs: dirs.iter().map(|d| dir(d)).collect::<Option<Vec<_>>>()?, exe, exe_len, exe_mtime_ns };
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&st).ok()?).ok()?;
    std::fs::rename(&tmp, path).ok()
}

/// Background builds: at most one per output directory at a time.
pub struct BuildLock(PathBuf);

impl BuildLock {
    /// Takes the lock unless a build that is still alive holds it.
    pub fn acquire(out: &Path) -> Option<BuildLock> {
        std::fs::create_dir_all(out).ok()?;
        let path = out.join(".pyrock-building");
        for _ in 0..2 {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Some(BuildLock(path)),
                Err(_) if Self::stale(&path) => {
                    let _ = std::fs::remove_file(&path);
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// Records the pid of the process doing the build.
    pub fn set_owner(&self, pid: u32) {
        let _ = std::fs::write(&self.0, pid.to_string());
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The owner exited (Linux: no `/proc/<pid>`), or the lock is over 30 minutes old.
    fn stale(path: &Path) -> bool {
        let old = std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_none_or(|e| e.as_secs() > 1800);
        if old {
            return true;
        }
        if cfg!(target_os = "linux") {
            if let Some(pid) = std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
                return !Path::new(&format!("/proc/{pid}")).exists();
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pyrock-cache-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn settings() -> Settings<'static> {
        Settings { release: false, native_only: false, fast_float: false, python: "python3", standalone: false }
    }

    #[test]
    fn hit_then_miss_on_each_kind_of_change() {
        let d = scratch("changes");
        let src = d.join("main.py");
        let helper = d.join("helper.py");
        let exe = d.join("main");
        std::fs::write(&src, "print(1)\n").unwrap();
        std::fs::write(&helper, "X = 1\n").unwrap();
        std::fs::write(&exe, "binary").unwrap();
        let out = d.join(".pyrock");
        std::fs::create_dir_all(&out).unwrap();
        let sources = [src.clone(), helper.clone()];

        store(&out, &settings(), &sources, &exe);
        assert!(lookup(&out, &settings()).is_some(), "unchanged: hit");
        assert!(lookup(&out, &Settings { release: true, ..settings() }).is_none(), "other profile: no stamp");
        assert!(lookup(&out, &Settings { native_only: true, ..settings() }).is_none(), "other mode: miss");
        assert!(lookup(&out, &Settings { fast_float: true, ..settings() }).is_none(), "fast-float build is not an exact one");
        assert!(lookup(&out, &Settings { standalone: true, ..settings() }).is_none(), "a standalone build is another binary");

        // same length, different content
        std::fs::write(&helper, "X = 2\n").unwrap();
        assert!(lookup(&out, &settings()).is_none(), "edited import: miss");
        store(&out, &settings(), &sources, &exe);
        assert!(lookup(&out, &settings()).is_some());

        // a new module next to the sources can change what `import x` resolves to
        std::fs::write(d.join("json.py"), "").unwrap();
        assert!(lookup(&out, &settings()).is_none(), "new file in a source directory: miss");
        store(&out, &settings(), &sources, &exe);
        // __pycache__ (CPython writing bytecode) does not count
        std::fs::create_dir_all(d.join("__pycache__")).unwrap();
        assert!(lookup(&out, &settings()).is_some(), "__pycache__ ignored");

        // the executable replaced by another build
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&exe, "other binary!").unwrap();
        assert!(lookup(&out, &settings()).is_none(), "replaced executable: miss");
        store(&out, &settings(), &sources, &exe);

        std::fs::remove_file(&helper).unwrap();
        assert!(lookup(&out, &settings()).is_none(), "deleted source: miss");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_or_foreign_stamp_is_a_miss() {
        let d = scratch("corrupt");
        std::fs::write(stamp_path(&d, false), "{ not json").unwrap();
        assert!(lookup(&d, &settings()).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn one_build_lock_at_a_time() {
        let d = scratch("lock");
        let a = BuildLock::acquire(&d).expect("first");
        a.set_owner(std::process::id());
        assert!(BuildLock::acquire(&d).is_none(), "held by a live process");
        if cfg!(target_os = "linux") {
            a.set_owner(u32::MAX - 1); // no such process
            assert!(BuildLock::acquire(&d).is_some(), "stale lock is taken over");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
