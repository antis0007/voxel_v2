//! Frozen V13 Levels::sample: only type name and method visibility differ.
use super::*;
#[derive(Default)]
pub(super) struct FrozenLevels {
    pub(super) coarse: OnceLock<Stage>,
    pub(super) cover: OnceLock<Tile>,
    pub(super) detail: OnceLock<Tile>,
    pub(super) rift_detail: OnceLock<Tile>,
}

impl FrozenLevels {
    pub(super) fn sample(&self, world: &World, cfg: &WorldSampleConfig, key: Key, p: DVec2, coarse_weight: f64, footprint: f32) -> (f64, DVec2, f64, DVec2) {
        let connected = super::connected_relief(cfg.generator_version);
        let evolved = super::evolved_watersheds(cfg.generator_version);
        let sample = |tile: &Tile| {
            if connected { tile.sample_smooth(p) } else { tile.sample(p.x, p.y) }
        };
        let distant = coarse_weight >= 1.0;
        let coarse = self.coarse.get_or_init(|| persistence::solve_cached(world, cfg, key, 32.0, 8, None, distant));
        let cover = || {
            let tile = self.cover.get_or_init(|| {
                Tile::new(coarse.grid, coarse.rock_delta.clone(), coarse.soil.clone(), coarse.base.clone(), evolved)
            });
            let (height, gradient, talus, base) = sample(tile);
            let height = if cfg.generator_version == super::WATERSHED_EROSION_GENERATOR {
                tile.filtered_height(p.x, p.y).unwrap_or(height)
            } else {
                height
            };
            (height, gradient, talus, base)
        };
        if coarse_weight >= 1.0 {
            return cover();
        }
        let solve_detail = || {
            let middle = persistence::solve_cached(world, cfg, key, 16.0, 7, Some(coarse), false);
            persistence::solve_cached(world, cfg, key, CELL_M, 8, Some(&middle), false)
        };
        let fine_weight = if connected || super::rifted_margins(cfg.generator_version) {
            1.0 - smooth(3.0, 8.0, f64::from(footprint))
        } else { 0.0 };
        if fine_weight > 0.0 {
            let near = sample(self.rift_detail.get_or_init(|| {
                let parent = solve_detail();
                let fine = persistence::solve_cached(world, cfg, key, 4.0, 5, Some(&parent), false);
                let _ = self.detail.set(Tile::new(parent.grid, parent.rock_delta, parent.soil, parent.base, evolved));
                Tile::new(fine.grid, fine.rock_delta, fine.soil, fine.base, evolved)
            }));
            if fine_weight >= 1.0 { return near; }
            let mid = sample(self.detail.get().expect("fine detail publishes its parent"));
            return (mid.0 + (near.0 - mid.0) * fine_weight, mid.1.lerp(near.1, fine_weight),
                mid.2 + (near.2 - mid.2) * fine_weight, mid.3.lerp(near.3, fine_weight));
        }
        let (height, gradient, talus, base) = sample(self.detail.get_or_init(|| {
            let fine = solve_detail();
            Tile::new(fine.grid, fine.rock_delta, fine.soil, fine.base, evolved)
        }));
        if coarse_weight <= 0.0 {
            return (height, gradient, talus, base);
        }
        let (coarse_height, coarse_gradient, coarse_talus, coarse_base) = cover();
        (height + coarse_weight * (coarse_height - height),
            gradient.lerp(coarse_gradient, coarse_weight),
            talus + coarse_weight * (coarse_talus - talus),
            base.lerp(coarse_base, coarse_weight))
    }
}

