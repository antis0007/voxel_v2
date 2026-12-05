//! Transient unmodified 8m parent, only for a published immutable World.
use super::{Key, Stage, Tile, World, WorldSampleConfig};
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub(super) struct Pending(Mutex<State>);

#[derive(Default)]
struct State {
    closed: bool,
    entry: Option<Entry>,
}

struct Entry {
    world: Weak<()>,
    cfg: WorldSampleConfig,
    key: Key,
    stage: Stage,
}

fn tile(stage: Stage, evolved: bool) -> Tile {
    let Stage { grid, rock_delta, soil, base } = stage;
    Tile::new(grid, rock_delta, soil, base, evolved)
}

impl Pending {
    // Called only inside detail initialization. The transformed Tile cannot be
    // used as a parent because Tile::new adds soil and clamps rock_delta.
    pub(super) fn finish_detail(&self, world: &World, cfg: &WorldSampleConfig,
        key: Key, stage: Stage, evolved: bool) -> Tile
    {
        let Some(token) = world.slope_tiles.publication.as_ref()
            .filter(|_| cfg.generator_version == 287) else { return tile(stage, evolved); };
        if self.0.lock().unwrap_or_else(|e| e.into_inner()).closed {
            return tile(stage, evolved);
        }
        // Clone outside the mutex. A racing fine initializer can close the
        // slot; then the original Stage is dropped instead of retained.
        let result = Tile::new(stage.grid, stage.rock_delta.clone(),
            stage.soil.clone(), stage.base.clone(), evolved);
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !state.closed {
            state.entry = Some(Entry { world: Arc::downgrade(token), cfg: *cfg, key, stage });
        }
        result
    }

    // Close before any solve/publication. Late detail completion cannot leave
    // memory behind, even if the two independent OnceLocks initialize together.
    pub(super) fn begin_fine(&self, world: &World, cfg: &WorldSampleConfig, key: Key) -> Option<Stage> {
        let entry = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            state.closed = true;
            state.entry.take()
        }?;
        let token = world.slope_tiles.publication.as_ref()?;
        let matches = entry.cfg == *cfg && entry.key == key
            && entry.world.upgrade().is_some_and(|old| Arc::ptr_eq(&old, token));
        matches.then_some(entry.stage)
    }
}

#[cfg(test)]
mod tests;
