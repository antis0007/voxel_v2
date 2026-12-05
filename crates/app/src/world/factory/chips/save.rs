//! Save 34+ block: library, installed parts, lab inventory and powered work as
//! length-prefixed RON text packed into little-endian words.
use super::{Bay, Installed, Key, session};
use anyhow::{Result, ensure};
use engine_chip::library::Library;
use serde::{Deserialize, Serialize};
use std::collections::BinaryHeap;
use std::sync::Arc;

const MAX_TEXT: usize = 1 << 24;

#[derive(Serialize, Deserialize)]
pub(super) struct Saved {
    #[serde(default)]
    production: super::production::Production,
    library: Library,
    installed: Vec<(Key, Installed)>,
    now: u64,
}

impl Bay {
    /// Infallible wrapper: on a serialization failure it writes a zero-length
    /// block, so loading fails visibly instead of yielding an empty library.
    pub fn encode(&self, bytes: &mut Vec<u8>) {
        if self.try_encode(bytes).is_err() {
            bytes.extend_from_slice(&0u32.to_le_bytes());
        }
    }

    pub fn try_encode(&self, bytes: &mut Vec<u8>) -> Result<()> {
        let saved = Saved {
            production: (*self.production).clone(),
            library: (*self.library).clone(),
            installed: self.installed.iter().map(|(k, c)| (*k, c.clone())).collect(),
            now: self.now,
        };
        // This is plain serializable data. Never replace a failed serialization
        // with an empty library: that would discard paid stock and installed parts.
        let text = ron::to_string(&saved)
            .map_err(|e| anyhow::anyhow!("Chip state failed to serialize: {e}"))?
            .into_bytes();
        bytes.extend_from_slice(&(text.len() as u32).to_le_bytes());
        for chunk in text.chunks(4) {
            let mut w = [0u8; 4];
            w[..chunk.len()].copy_from_slice(chunk);
            bytes.extend_from_slice(&w);
        }
        Ok(())
    }

    pub fn decode(next: &mut impl FnMut() -> Result<u32>) -> Result<Self> {
        let len = next()? as usize;
        ensure!(len <= MAX_TEXT, "Chip library too large");
        let mut text = Vec::with_capacity(len.next_multiple_of(4));
        for _ in 0..len.div_ceil(4) {
            text.extend_from_slice(&next()?.to_le_bytes());
        }
        text.truncate(len);
        let saved: Saved = ron::from_str(std::str::from_utf8(&text)?)?;
        saved.library.validate().map_err(anyhow::Error::msg)?;
        saved.production.validate(&saved.library, saved.now, saved.installed.len()).map_err(anyhow::Error::msg)?;
        let mut serials: Vec<u32> = saved.library.stock.iter().map(|p| p.serial).collect();
        for (_, c) in &saved.installed {
            ensure!(saved.library.serial_issued(c.package.serial), "Installed chip with an unissued serial");
            ensure!(saved.library.revision(c.package.revision).is_some(), "Installed chip without a revision");
            serials.push(c.package.serial);
        }
        let count = serials.len();
        serials.sort();
        serials.dedup();
        ensure!(serials.len() == count, "Chip package present twice");
        let mut library = saved.library;
        library.session = session();
        let mut bay = Self { production: Arc::new(saved.production), jobs: std::collections::BTreeMap::new(), library: Arc::new(library), installed: saved.installed.into_iter().collect(), now: saved.now, queue: BinaryHeap::new() };
        let keys: Vec<Key> = bay.installed.keys().copied().collect();
        for k in keys {
            bay.schedule(k);
        }
        Ok(bay)
    }

}
