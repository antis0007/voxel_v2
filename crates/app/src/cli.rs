//! Command-line arguments parsed once at the top of `main()`.

use std::str::FromStr;

pub struct Cli {
    raw: Vec<String>,
    asked: std::cell::RefCell<Vec<String>>,
}

/// With VOXEL_WARN_UNKNOWN_FLAGS=1, `--flags` never queried through Cli are
/// listed on exit (flags read by other scans appear too until migrated).
impl Drop for Cli {
    fn drop(&mut self) {
        if std::env::var_os("VOXEL_WARN_UNKNOWN_FLAGS").is_none() {
            return;
        }
        let asked = self.asked.borrow();
        for a in self.raw.iter().filter(|a| a.starts_with("--")) {
            let name = a.split('=').next().unwrap_or(a);
            if !asked.iter().any(|k| k == name) {
                eprintln!("warning: flag {name} not read through Cli");
            }
        }
    }
}

impl Cli {
    pub fn parse_from(args: impl Iterator<Item = String>) -> Cli {
        Cli { raw: args.collect(), asked: Default::default() }
    }

    fn note(&self, key: &str) {
        if let Ok(mut asked) = self.asked.try_borrow_mut() {
            if !asked.iter().any(|k| k == key) {
                asked.push(key.to_string());
            }
        }
    }

    pub fn has(&self, flag: &str) -> bool {
        self.note(flag);
        self.raw.iter().any(|a| a == flag)
    }

    pub fn any_prefix(&self, prefixes: &[&str]) -> bool {
        for p in prefixes {
            self.note(p);
        }
        self.raw.iter().any(|a| prefixes.iter().any(|p| a.starts_with(p)))
    }

    /// Value of `--key=value` (pass `key` as `--key`).
    pub fn value(&self, key: &str) -> Option<&str> {
        self.note(key);
        self.raw
            .iter()
            .find_map(|a| a.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
    }

    pub fn parsed<T: FromStr>(&self, key: &str) -> Option<T> {
        self.value(key).and_then(|v| v.parse().ok())
    }

    pub fn path(&self, key: &str) -> Option<std::path::PathBuf> {
        self.value(key).map(std::path::PathBuf::from)
    }
}
