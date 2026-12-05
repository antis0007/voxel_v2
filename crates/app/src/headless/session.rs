use super::{Session, WorldSimulation};
use std::{collections::HashSet, path::Path};

impl Session {
    pub(super) fn load_exact(directory: &Path) -> Result<Self, String> {
        let mut restored = crate::world::storage::session::load(directory).map_err(|e| format!("{e:#}"))?;
        let mut sim = WorldSimulation::new();
        sim.reset_for_world(restored.saved.world.voxel_scale);
        sim.player_tick = engine_core::time::TickId(restored.player_tick);
        let mut dirty_blocks = HashSet::new();
        let mut dirty_chunks = HashSet::new();
        restored.saved.world.publish_ca_view(restored.region.published.clone(), &mut dirty_blocks, &mut dirty_chunks);
        restored.region.publish_reservations(&mut restored.saved.world);
        sim.cpu_region = Some(restored.region);
        if let Some(note) = &restored.saved.recovery_notice { eprintln!("[ca-session] {note}"); }
        Ok(Self { world: restored.saved.world, player: restored.saved.player,
            day_night: restored.saved.day_night, sim, input: restored.input,
            ticks: restored.player_tick, dirty_blocks, dirty_chunks,
            mesh_rings: Vec::new(), latest_fine_mesh: None, latest_coarse_mesh: None, mesh_ring_memory: Vec::new(), checkpoint_json: None, edit_fanout_json: None, travel_json: None, save_json: None, machine_json: None, surface_json: None, chunk_memory: None, generate: None, save: None, edit_fanout: None, step_time: None, trace: super::HashTrace::default(), shark: None, controller: Vec::new(), frame_steps: 1, frame_budget_counts: [0; 3] })
    }

    /// `--capture-lighting-probe`: read-only shadow and ice-edge stats for a before/after PNG pair.
    /// Uses `lighting_before.png`/`lighting_after.png` from the saved session folder when both exist
    /// (fixed-pose captures from a windowed run), then the same names in the engine captures
    /// folder (`source` "saved_capture"); otherwise writes the fixed reference patterns
    /// (base and `edge_speckled`, plus the `iced`/`ice_speckled` pair under `ice_reference`) as PNGs
    /// and measures those. Headless has no renderer, so nothing is
    /// drawn here and no shader or look changes. Each file is decoded twice to prove repeatability.
    pub(super) fn capture_lighting_probe(session_dir: Option<&Path>) -> serde_json::Value {
        // Second choice: the engine `capture` op folder, so windowed fixed-pose captures named
        // `lighting_before` / `lighting_after` are measured without copying them by hand.
        let pair = |d: &Path| Some((d.join("lighting_before.png"), d.join("lighting_after.png")))
            .filter(|(b, a)| b.is_file() && a.is_file());
        let captures = crate::world::storage::output_directory("captures");
        let saved = session_dir.and_then(pair).map(|p| ("saved_scene", p))
            .or_else(|| pair(&captures).map(|p| ("saved_capture", p)));
        let (source, before, after) = match saved {
            Some((source, (b, a))) => (source, b, a),
            None => {
                let dir = Path::new("target").join("axiom-dev").join("lighting_probe");
                let (b, a) = (dir.join("before.png"), dir.join("after.png"));
                let written = crate::render::write_reference_png(None, &b)
                    .and_then(|()| crate::render::write_reference_png(Some("edge_speckled"), &a));
                if let Err(error) = written {
                    return serde_json::json!({"error": error});
                }
                ("reference", b, a)
            }
        };
        // `--capture-lighting-rect`: same fixed region for both frames (absent = whole frame).
        let rect = match super::options::capture_lighting_rect() {
            Ok(rect) => rect,
            Err(error) => return serde_json::json!({"source": source, "error": error}),
        };
        let probe_dir = Path::new("target").join("axiom-dev").join("lighting_probe");
        let mut report = Self::lighting_pair(&before, &after, rect, &probe_dir.join("diff.png"));
        if let Some(map) = report.as_object_mut() {
            map.insert("source".into(), source.into());
            // Reference fallback only: the shadow pair has no ice, so also write and measure the
            // ice-border pair (`iced` clean, `ice_speckled` with two white border pixels) whole-frame,
            // giving a non-zero `ice_edge_gradient_energy` delta to check the metric against.
            if source == "reference" {
                let dir = Path::new("target").join("axiom-dev").join("lighting_probe");
                let (b, a) = (dir.join("ice_before.png"), dir.join("ice_after.png"));
                let ice = crate::render::write_reference_png(Some("iced"), &b)
                    .and_then(|()| crate::render::write_reference_png(Some("ice_speckled"), &a))
                    .map_or_else(|error| serde_json::json!({"error": error}), |()| Self::lighting_pair(&b, &a, None, &dir.join("ice_diff.png")));
                map.insert("ice_reference".into(), ice);
            }
        }
        report
    }

    /// Before/after stats for one PNG pair; each file is decoded twice to prove repeatability.
    /// `mask` receives the diff-mask PNG (always under the probe output folder, never the save).
    fn lighting_pair(before: &Path, after: &Path, rect: Option<[u32; 4]>, mask: &Path) -> serde_json::Value {
        let stats = |p: &Path| crate::render::capture_stats(p, rect);
        match (stats(before), stats(after)) {
            (Ok(sb), Ok(sa)) => {
                let repeatable = stats(before).map(|s| s.to_json()).ok() == Some(sb.to_json())
                    && stats(after).map(|s| s.to_json()).ok() == Some(sa.to_json());
                serde_json::json!({"rect": rect, "before_png": before.display().to_string(),
                    "after_png": after.display().to_string(), "before": sb.to_json(), "after": sa.to_json(),
                    "delta": sb.delta_json(&sa), "repeatable": repeatable,
                    // Whole-frame pixel diff: a fixed-pose pair should change only where the fix applies.
                    "pixel_diff": crate::render::capture_pixel_diff(before, after, rect, Some(mask))
                        .unwrap_or_else(|error| serde_json::json!({"error": error}))})
            }
            (Err(error), _) | (_, Err(error)) => serde_json::json!({"error": error}),
        }
    }
}
