//! `pyrock.toml`: project defaults for the command line.
//!
//! pyrock looks for `pyrock.toml` in the program's folder, then in each parent folder,
//! and uses the first one it finds (as Cargo finds `Cargo.toml`). A flag given on the
//! command line always wins over the file. Unknown keys are errors, so a typo is
//! reported instead of silently ignored.
//!
//! ```toml
//! python = "../.venv/bin/python"   # --python (a relative path is relative to this file)
//! mode = "hybrid"                  # --mode: "hybrid" or "native-only"
//! fast-float = false               # --fast-float
//! release = true                   # --release for build/run/emit
//! standalone = true                # --standalone: one file, no Python needed to run it
//!
//! [run]
//! # What `pyrock run` does with a program that compiling wouldn't speed up:
//! # "always" (the default) compiles every program; "auto" runs a program in the
//! # interpreter instead when less than `min-native-share` of its functions compile
//! # natively (the rest would call into CPython, which costs more than it saves).
//! compile = "auto"
//! min-native-share = 0.5
//! ```

use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "pyrock.toml";

#[derive(Deserialize, Default, Debug)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub python: Option<String>,
    pub mode: Option<String>,
    pub fast_float: Option<bool>,
    pub release: Option<bool>,
    pub standalone: Option<bool>,
    #[serde(default)]
    pub run: RunConfig,
}

#[derive(Deserialize, Default, Debug)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RunConfig {
    pub compile: Option<String>,
    pub min_native_share: Option<f64>,
}

/// When `pyrock run` compiles a program.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CompilePolicy {
    /// Every program (the default).
    Always,
    /// Only a program with at least the given share of its functions native; any other
    /// runs in the interpreter.
    Auto,
}

pub fn parse_policy(s: &str) -> Result<CompilePolicy, String> {
    match s {
        "always" => Ok(CompilePolicy::Always),
        "auto" => Ok(CompilePolicy::Auto),
        other => Err(format!("unknown compile policy `{other}` (expected \"always\" or \"auto\")")),
    }
}

pub fn parse_share(v: f64) -> Result<f64, String> {
    if (0.0..=1.0).contains(&v) {
        Ok(v)
    } else {
        Err(format!("min-native-share must be between 0 and 1, got {v}"))
    }
}

/// The `pyrock.toml` that applies to `program`: in its folder or the nearest parent.
pub fn find(program: &Path) -> Option<PathBuf> {
    let start = std::path::absolute(program).ok()?;
    let mut dir = start.parent();
    while let Some(d) = dir {
        let candidate = d.join(FILE_NAME);
        if candidate.is_file() {
            return Some(candidate);
        }
        dir = d.parent();
    }
    None
}

/// Read and check `path`. A relative `python` path is made relative to the file's folder.
pub fn load(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut c: Config = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(p) = &c.python {
        if p.contains('/') && !Path::new(p).is_absolute() {
            let base = path.parent().unwrap_or(Path::new("."));
            c.python = Some(base.join(p).display().to_string());
        }
    }
    if let Some(m) = &c.mode {
        if m != "hybrid" && m != "native-only" {
            return Err(format!("{}: unknown mode `{m}` (expected \"hybrid\" or \"native-only\")", path.display()));
        }
    }
    if let Some(p) = &c.run.compile {
        parse_policy(p).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if let Some(v) = c.run.min_native_share {
        parse_share(v).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, String> {
        let dir = std::env::temp_dir().join(format!("pyrock-config-test-{}-{}", std::process::id(), text.len()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(FILE_NAME);
        std::fs::write(&p, text).unwrap();
        let r = load(&p);
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    #[test]
    fn reads_every_key() {
        let c = parse("python = \"/usr/bin/python3\"\nmode = \"native-only\"\nfast-float = true\nrelease = true\nstandalone = true\n[run]\ncompile = \"auto\"\nmin-native-share = 0.25\n").unwrap();
        assert_eq!(c.python.as_deref(), Some("/usr/bin/python3"));
        assert_eq!(c.mode.as_deref(), Some("native-only"));
        assert_eq!((c.fast_float, c.release, c.standalone), (Some(true), Some(true), Some(true)));
        assert_eq!(c.run.compile.as_deref(), Some("auto"));
        assert_eq!(c.run.min_native_share, Some(0.25));
    }

    #[test]
    fn rejects_typos_and_bad_values() {
        assert!(parse("pyhton = \"python3\"\n").unwrap_err().contains("unknown field"));
        assert!(parse("[run]\ncompile = \"sometimes\"\n").unwrap_err().contains("unknown compile policy"));
        assert!(parse("[run]\nmin-native-share = 2.0\n").unwrap_err().contains("between 0 and 1"));
        assert!(parse("mode = \"fast\"\n").unwrap_err().contains("unknown mode"));
    }

    #[test]
    fn relative_python_is_relative_to_the_file() {
        let c = parse("python = \"venv/bin/python\"\n").unwrap();
        let p = c.python.unwrap();
        assert!(p.ends_with("venv/bin/python") && Path::new(&p).is_absolute(), "{p}");
    }
}
