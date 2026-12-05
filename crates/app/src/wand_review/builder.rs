//! Rendered Builder Wand acceptance through the normal aim, input and history paths.
use super::*;
use crate::{
    creative::builder_wand::Spread,
    world::edit_history::{Direction, EditHistory},
};

const CENTER_Y: i32 = 15;
const MATERIAL: B = B::CopperBlock;

#[derive(PartialEq, Eq)]
enum Stage {
    Ready,
    Aim,
    Preview,
    Click,
    Settle,
    Placed,
    Undo,
    Restored,
}

pub(super) struct Review {
    mode: usize,
    stage: Stage,
    since: Instant,
    scope: Vec<IVec3>,
    commit_ms: Option<f64>,
    failures: usize,
    done: bool,
}

impl Review {
    pub(super) fn new() -> Self {
        Self {
            mode: 0,
            stage: Stage::Ready,
            since: Instant::now(),
            scope: Vec::new(),
            commit_ms: None,
            failures: 0,
            done: false,
        }
    }

    pub(super) fn install(&mut self, w: &mut World, p: &mut Player, c: &mut CreativeState) {
        assert_eq!(
            w.voxel_scale.meters(),
            0.25,
            "Builder review requires a 25 cm world"
        );
        let mut edits = Vec::new();
        for z in -5..=21 {
            for y in CENTER_Y - 11..=CENTER_Y + 9 {
                for x in -12_i32..=12 {
                    let block = if y <= CENTER_Y - 8 {
                        B::OchreSandstone
                    } else if z == 0 && x.abs() <= 7 && (y - CENTER_Y).abs() <= 4 {
                        B::StoneBricks
                    } else if (-2..=0).contains(&z) && x.abs() <= 9 && (y - CENTER_Y).abs() <= 6 {
                        B::CarvedSandstone
                    } else {
                        B::Air
                    };
                    let cell = IVec3::new(x, y, z);
                    edits.push((cell, block));
                    if block == B::Air
                        && (1..=8).contains(&z)
                        && (y - CENTER_Y).abs() <= 6
                        && x.abs() <= 9
                    {
                        self.scope.push(cell);
                    }
                }
            }
        }
        w.set_many(&edits);
        c.close_panels();
        c.sync_world_scale(w.voxel_scale.meters());
        c.placement_distance = 7.0;
        c.size_in_metres = false;
        c.wand_max_blocks = 192;
        c.tool = ToolKind::BuildersWand;
        c.assign_hotbar_slot(0, MATERIAL);
        p.flying = true;
        p.fly_mode = FlyMode::Noclip;
        p.yaw = 0.30;
        p.pitch = -0.10;
        p.vel = Vec3::ZERO;
        let eye = Vec3::new(0.5, CENTER_Y as f32 + 0.5, 1.0) - p.forward_dir() * 19.0;
        p.pos += eye - p.eye(w.voxel_scale);
        p.precise_pos = p.pos.as_dvec3();
        self.since = Instant::now();
        println!("[builder-review] installed scale=0.25");
    }

    pub(super) fn input(&mut self, c: &mut CreativeState, input: &mut Input) {
        input.clear();
        if self.done {
            return;
        }
        c.builder_wand.spread = Spread::ALL[self.mode];
        if self.stage == Stage::Click {
            input.place_pressed = true;
            self.advance(Stage::Settle);
        }
        // A deliberate hold spans several former auto-repeat periods, through undo.
        input.place_block = matches!(
            self.stage,
            Stage::Settle | Stage::Placed | Stage::Undo | Stage::Restored
        );
    }

    fn expected(&self, p: IVec3) -> bool {
        p.z == 1
            && p.x.abs() <= 7
            && (p.y - CENTER_Y).abs() <= 4
            && match Spread::ALL[self.mode] {
                Spread::Face => true,
                Spread::Row => p.y == CENTER_Y,
                Spread::Column => p.x == 0,
            }
    }

    fn advance(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
    }

    pub(super) fn observe(
        &mut self,
        w: &World,
        c: &CreativeState,
        preview: &creative::PreviewResult,
        history: &mut EditHistory,
    ) -> Option<String> {
        if self.done {
            return None;
        }
        let seconds = self.since.elapsed().as_secs_f64();
        let mode = Spread::ALL[self.mode].label();
        let expected = [135, 15, 9][self.mode];
        let shot = match self.stage {
            Stage::Ready => {
                self.advance(Stage::Aim);
                return None;
            }
            Stage::Aim if seconds > if self.mode == 0 { 3.0 } else { 1.0 } => {
                let unique = preview.blocks.iter().copied().collect::<HashSet<_>>();
                let pass = preview.total_cells == expected
                    && unique.len() == expected
                    && unique.iter().all(|&cell| self.expected(cell))
                    && !preview.segments.is_empty();
                self.failures += usize::from(!pass);
                println!(
                    "[builder-review] {mode} preview pass={pass} expected={expected} cells={} edges={}",
                    preview.total_cells,
                    preview.segments.len()
                );
                self.advance(Stage::Preview);
                "preview"
            }
            Stage::Preview if seconds > 0.75 => {
                self.advance(Stage::Click);
                return None;
            }
            Stage::Settle => {
                if self.commit_ms.is_none() && c.pending_cells() == 0 && history.depth() == (1, 0) {
                    self.commit_ms = Some(seconds * 1000.0);
                }
                if seconds < 1.4 || (c.pending_cells() != 0 && seconds < 8.0) {
                    return None;
                }
                let mismatch = self
                    .scope
                    .iter()
                    .filter(|&&cell| {
                        w.get(cell)
                            != if self.expected(cell) {
                                MATERIAL
                            } else {
                                B::Air
                            }
                    })
                    .count();
                let pass = mismatch == 0 && history.depth() == (1, 0) && c.pending_cells() == 0;
                self.failures += usize::from(!pass);
                println!(
                    "[builder-review] {mode} placed pass={pass} cells={expected} errors={mismatch} history={:?} commit_ms={:.3}",
                    history.depth(),
                    self.commit_ms.unwrap_or(-1.0)
                );
                self.advance(Stage::Placed);
                "placed"
            }
            Stage::Placed if seconds > 0.85 => {
                assert!(history.request(Direction::Undo));
                self.advance(Stage::Undo);
                return None;
            }
            Stage::Undo if seconds > 1.25 => {
                let remaining = self
                    .scope
                    .iter()
                    .filter(|&&cell| w.get(cell) != B::Air)
                    .count();
                let pass = remaining == 0 && history.depth() == (0, 1);
                self.failures += usize::from(!pass);
                println!(
                    "[builder-review] {mode} undo pass={pass} remaining={remaining} history={:?}",
                    history.depth()
                );
                self.advance(Stage::Restored);
                "undo"
            }
            Stage::Restored if seconds > 0.7 && w.expedition.message_seconds <= 0.0 => {
                history.reset();
                self.mode += 1;
                self.commit_ms = None;
                self.done = self.mode == Spread::ALL.len();
                if self.done {
                    println!("[builder-review] COMPLETE failures={}", self.failures);
                }
                self.advance(Stage::Aim);
                return None;
            }
            _ => return None,
        };
        Some(format!("{}-{}.png", mode.to_ascii_lowercase(), shot))
    }
}
