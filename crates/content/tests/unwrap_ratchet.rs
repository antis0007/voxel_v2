use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct UnwrapRatchet {
    crates: BTreeMap<String, u32>,
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn count_crate(dir: &Path) -> u32 {
    let mut files = Vec::new();
    rust_files(&dir.join("src"), &mut files);
    files.sort();
    let mut total = 0u32;
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        for line in text.lines() {
            if line.starts_with("#[cfg(test)]") {
                break;
            }
            if line.trim_start().starts_with("//") {
                continue;
            }
            total += (line.matches(".unwrap()").count() + line.matches(".expect(").count()) as u32;
        }
    }
    total
}

#[test]
fn unwrap_count_cannot_rise() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let Ok(text) = std::fs::read_to_string(root.join("assets/unwrap_ratchet.ron")) else {
        panic!("assets/unwrap_ratchet.ron missing");
    };
    let table: UnwrapRatchet = match ron::from_str(&text) {
        Ok(t) => t,
        Err(e) => panic!("unwrap_ratchet.ron: {e}"),
    };
    let mut names: Vec<String> = Vec::new();
    if let Ok(read) = std::fs::read_dir(root.join("crates")) {
        for entry in read.flatten() {
            if entry.path().is_dir() {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    names.sort();
    let mut failures = Vec::new();
    for name in names {
        let count = count_crate(&root.join("crates").join(&name));
        match table.crates.get(&name) {
            None => failures.push(format!("crate {name}: no entry, measured {count}")),
            Some(&limit) if count > limit => {
                failures.push(format!("crate {name}: {count} unwrap/expect, limit {limit}"))
            }
            Some(&limit) if count < limit => println!("lower {name} to {count}"),
            _ => {}
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}
