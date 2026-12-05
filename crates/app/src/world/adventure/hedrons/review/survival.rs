//! Exercises Survival's real placement transaction, fixed-step dose and recovery.
use super::{Facility, chamber, exposure};
use crate::{
    player::Player,
    world::{
        BlockId as B, World, fittings,
        inventory::{Item, ItemStack},
        rules::GameMode,
    },
};
use glam::{IVec3, Vec3};
use std::{collections::HashSet, time::Instant};

#[derive(Default, Debug, PartialEq, Eq)]
enum Phase {
    #[default]
    Place,
    Sealed,
    Exposed,
    Recovering,
    Done,
}

#[derive(Default)]
pub(super) struct Run {
    phase: Phase,
    started: Option<Instant>,
    core: IVec3,
    door: IVec3,
    health: f32,
    recovery: f32,
    dose: f32,
}

impl Run {
    pub(super) fn install(
        &mut self,
        world: &mut World,
        player: &mut Player,
        core: IVec3,
        radius: i32,
    ) {
        self.core = core;
        self.door = core + IVec3::new(0, -1, radius);
        let mut edits = vec![(self.door, B::Air), (self.door + IVec3::Y, B::Air)];
        for x in -2..=2 {
            for z in 1..=3 {
                edits.push((self.door + IVec3::new(x, -1, z), B::Concrete));
            }
        }
        world.set_many(&edits);
        for (cell, block) in edits {
            assert_eq!(world.get(cell), block, "Survival fixture cell {cell:?}");
        }
        world.rules.mode = GameMode::Survival;
        world.inventory.hotbar[0] = Some(ItemStack::new(Item::Block(B::ShieldDoor), 1));
        world.sync_from_inventory();
        let feet = self.door.as_vec3() + Vec3::new(0.5, 0.0, 1.6);
        let target = self.door.as_vec3() + Vec3::new(0.5, 0.68, 0.5);
        let eye = feet
            + Vec3::Y * crate::world::player_eye_height_blocks(world.voxel_scale, player.scale);
        Facility::look(world, player, target, eye - target);
        player.flying = false;
        self.started = Some(Instant::now());
        println!(
            "[hedron-survival] staged mode=Survival door={:?} supply=1",
            self.door
        );
    }

    fn door_is(&self, world: &World, open: bool) -> bool {
        (0..=1).all(|y| {
            engine_content::fittings::state(world.get(self.door + IVec3::Y * y))
                .is_some_and(|s| s.door && s.shielded && s.open == open && s.upper == (y == 1))
        })
    }

    pub(super) fn frame(
        &mut self,
        world: &mut World,
        player: &Player,
        blocks: &mut HashSet<IVec3>,
        chunks: &mut HashSet<IVec3>,
    ) -> Option<String> {
        if self.phase == Phase::Done {
            return None;
        }
        let view = world.adventure.view();
        assert_eq!(world.rules.mode, GameMode::Survival);
        let Some(started) = self.started else {
            println!("[hedron-survival] not started");
            return None;
        };
        assert!(
            started.elapsed().as_secs_f32() < 85.0,
            "Survival phase {:?} timed out: health={} exposure={} dose={} status={:?}",
            self.phase,
            view.health,
            view.hedron_exposure,
            view.hedron_poisoning,
            chamber::status(world, self.core).extraction_fault()
        );
        match self.phase {
            Phase::Place if !world.adventure.creative => {
                assert!(fittings::place(
                    world,
                    self.door,
                    B::ShieldDoor,
                    player,
                    Some(0),
                    blocks,
                    chunks
                ));
                assert!(
                    self.door_is(world, false),
                    "Survival placement left an incomplete door"
                );
                assert!(
                    world.inventory.hotbar[0].is_none(),
                    "placement must consume one item"
                );
                chamber::request(world, self.core);
                println!(
                    "[hedron-survival] placed lower={:?} upper={:?} consumed=1",
                    world.get(self.door),
                    world.get(self.door + IVec3::Y)
                );
                self.phase = Phase::Sealed;
                return Some("01-survival-door.png".into());
            }
            Phase::Sealed
                if matches!(chamber::status(world, self.core), chamber::Status::Sealed)
                    && view.hedron_exposure <= 0.005
                    && view.hedron_poisoning == 0.0 =>
            {
                self.health = view.health;
                self.recovery = view.mana_recovery;
                assert!(fittings::interact(world, self.door, player, blocks, chunks));
                assert!(self.door_is(world, true), "both door halves must open");
                let reading = exposure(world, player.eye(world.voxel_scale));
                assert!(
                    reading > super::super::POISONING_THRESHOLD,
                    "open door exposure {reading}"
                );
                println!(
                    "[hedron-survival] opened baseline_health={:.4} baseline_recovery={:.4} exposure={reading:.4}",
                    self.health, self.recovery
                );
                self.phase = Phase::Exposed;
            }
            Phase::Exposed
                if view.hedron_poisoning >= 0.56 && view.health <= self.health - 0.14 =>
            {
                assert!(view.mana_recovery < self.recovery * 0.91);
                self.dose = view.hedron_poisoning;
                println!(
                    "[hedron-survival] poisoned exposure={:.4} dose={:.4} health={:.4} recovery={:.4}",
                    view.hedron_exposure, self.dose, view.health, view.mana_recovery
                );
                assert!(fittings::interact(world, self.door, player, blocks, chunks));
                assert!(self.door_is(world, false), "both door halves must close");
                let protected = exposure(world, player.eye(world.voxel_scale));
                assert!(protected <= 0.005, "closed door leaked {protected}");
                println!("[hedron-survival] closed exposure={protected:.4}");
                self.phase = Phase::Recovering;
                return Some("02-survival-dose.png".into());
            }
            Phase::Recovering
                if matches!(chamber::status(world, self.core), chamber::Status::Sealed)
                    && view.hedron_exposure <= 0.005
                    && view.hedron_poisoning == 0.0 =>
            {
                assert!(view.mana_recovery >= self.recovery * 0.97);
                println!(
                    "[hedron-survival] PASS recovered exposure={:.4} dose={:.4} health={:.4} recovery={:.4}",
                    view.hedron_exposure, view.hedron_poisoning, view.health, view.mana_recovery
                );
                self.phase = Phase::Done;
                return Some("03-survival-recovered.png".into());
            }
            _ => {}
        }
        None
    }
}
