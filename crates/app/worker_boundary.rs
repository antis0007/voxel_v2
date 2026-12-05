//! Build-time isolation check for swarm workers (ENG-ARCH-18).
use std::path::{Path, PathBuf};

pub const MARKER: &str = ".axiom-shared-root";
pub const TREE_ENV: &str = "AXIOM_WORKER_TREE";
pub const WORKER_ENV: &str = "AXIOM_WORKER";

/// Facts about the worker's launch, supplied by the supervisor on the command line.
#[derive(Debug, Clone, Default)]
pub struct BoundaryInputs {
    pub worker_tree: Option<PathBuf>,
    pub manifest: PathBuf,
    pub shared_root: Option<PathBuf>,
    pub offline: bool,
    pub proxies: Vec<String>,
}

/// Returns the shared-root marker path if it exists above the manifest dir.
pub fn find_marker(manifest: &Path) -> Option<PathBuf> {
    let p = manifest.join("../..").join(MARKER);
    p.exists().then_some(p)
}

/// No-op unless `env_worker` is set. A worker must not build in the shared tree,
/// must have its tree env prefix the manifest dir, and must have no proxy vars.
pub fn check(i: &BoundaryInputs) -> Result<(), String> {
    let Some(tree) = &i.worker_tree else {
        return Ok(());
    };
    if i.shared_root.is_some() {
        return Err("shared tree".to_string());
    }
    let tree = tree.canonicalize().map_err(|e| format!("worker tree: {e}"))?;
    let man = i.manifest.canonicalize().map_err(|e| format!("manifest: {e}"))?;
    if !man.starts_with(&tree) {
        return Err("manifest outside worker tree".to_string());
    }
    if let Some(name) = i.proxies.first() {
        return Err(format!("proxy variable {name} set"));
    }
    if !i.offline {
        return Err("network allowed".to_string());
    }
    Ok(())
}
