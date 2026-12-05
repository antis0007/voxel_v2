//! State owned by simulation subsystems and projected into gameplay frames.
//! Each entry binds its wire tag, cadence, existing codec and publication.
use super::*;

pub(in crate::multiplayer) type Update =
    Box<dyn FnOnce(&mut World, &mut HashSet<IVec3>, &mut HashSet<IVec3>)>;

#[derive(Clone, Copy)]
struct DecodeContext<'a> {
    world: &'a World,
    inventory: &'a world::inventory::SurvivalInventory,
    image: Image,
}

#[derive(Clone, Copy)]
enum Image {
    Snapshot,
    Frame,
}

#[derive(Clone, Copy)]
enum Cadence {
    EveryFrame,
    Bulk,
}

struct Component {
    tag: u8,
    cadence: Cadence,
    capture: fn(&World, Image, &mut Vec<u8>),
    prepare: fn(&[u8], DecodeContext<'_>) -> Result<Update>,
}

fn replace<T: 'static>(value: T, publish: impl FnOnce(&mut World, T) + 'static) -> Update {
    Box::new(move |world, _, _| publish(world, value))
}

const FIRST_COMPONENT: u8 = FACTORY + 1;
const STORAGE: u8 = 13;
const CACHES: u8 = 14;
const FARMING: u8 = 15;
const TRAVEL: u8 = 16;
const SNAPSHOT_PARTS: usize = (STORAGE - FIRST_COMPONENT) as usize;
const BEFORE_WATER: usize = (WATER - FIRST_COMPONENT) as usize;

// Keep existing tags stable. Add new components after INDUSTRY so the reader
// and writer pick them up from this table without changing existing sections.
const COMPONENTS: &[Component] = &[
    Component {
        tag: 6,
        cadence: Cadence::EveryFrame,
        capture: |w, _, out| w.factory.chips.encode(out),
        prepare: |bytes, _| {
            let bay = words(bytes, |mut read| {
                world::factory::chips::Bay::decode(&mut read)
            })?;
            Ok(replace(bay, |w, value| w.factory.chips = value))
        },
    },
    Component {
        tag: 7,
        cadence: Cadence::EveryFrame,
        capture: |w, _, out| w.undercrown.encode(out),
        prepare: |bytes, _| {
            let state = words(bytes, |mut read| {
                world::undercrown::State::decode(&mut read)
            })?;
            Ok(replace(state, |w, value| w.undercrown = value))
        },
    },
    Component {
        tag: 8,
        cadence: Cadence::Bulk,
        capture: |w, image, out| match image {
            Image::Snapshot => w.sandbox.encode(out),
            Image::Frame => w.sandbox.encode_thermal_image(out),
        },
        prepare: |bytes, context| {
            let thermal = words(bytes, |mut read| {
                crate::simulation::sandbox::Sandbox::decode(&mut read)
            })?;
            let image = context.image;
            Ok(replace(thermal, move |w, mut value| {
                if matches!(image, Image::Frame) {
                    value.bodies = std::mem::take(&mut w.sandbox.bodies);
                }
                w.sandbox = value;
            }))
        },
    },
    Component {
        tag: 9,
        cadence: Cadence::Bulk,
        capture: |w, _, out| w.orbital.encode(out, world::storage::SAVE_VERSION),
        prepare: |bytes, _| {
            let state = words(bytes, |mut read| {
                world::orbital::State::decode(&mut read, world::storage::SAVE_VERSION)
            })?;
            Ok(replace(state, |w, value| w.orbital = value))
        },
    },
    Component {
        tag: 10,
        cadence: Cadence::Bulk,
        capture: |w, _, out| {
            w.habitats
                .encode_versioned(out, world::storage::SAVE_VERSION)
        },
        prepare: |bytes, _| {
            let state = words(bytes, |mut read| {
                world::habitats::State::decode(&mut read, world::storage::SAVE_VERSION)
            })?;
            Ok(replace(state, |w, value| w.habitats = value))
        },
    },
    Component {
        tag: 11,
        cadence: Cadence::EveryFrame,
        // Carry exact water volumes beside the coarse water update.
        capture: |w, _, out| w.environment.encode(out),
        prepare: |bytes, context| {
            let state = words(bytes, |mut read| {
                world::environment::State::decode(&mut read, context.world.voxel_scale)
            })?;
            Ok(Box::new(move |w, blocks, chunks| {
                for (key, _) in state
                    .water_deficit
                    .iter()
                    .chain(w.environment.water_deficit.iter())
                {
                    if state.water_deficit.get(key) != w.environment.water_deficit.get(key) {
                        let cell = IVec3::new(key.0, key.1, key.2);
                        blocks.insert(cell);
                        world::mark_chunk_and_neighbors_dirty(chunks, cell);
                    }
                }
                w.environment = state;
            }))
        },
    },
    Component {
        tag: 12,
        cadence: Cadence::Bulk,
        capture: |w, _, out| w.activity.snapshot().encode(out),
        prepare: |bytes, _| {
            let state = words(bytes, |mut read| {
                world::activity::Activity::decode(&mut read, true)
            })?;
            Ok(replace(state, |w, value| w.activity = value))
        },
    },
    Component {
        tag: STORAGE,
        cadence: Cadence::EveryFrame,
        capture: |w, _, out| *out = world::block_data::sidecar::encode(&w.block_data),
        prepare: |bytes, context| {
            let storage = world::block_data::sidecar::decode(bytes)?;
            let image = context.image;
            Ok(replace(storage, move |w, mut value| {
                if matches!(image, Image::Frame) {
                    value.storage_revision = w.block_data.storage_revision.wrapping_add(1);
                }
                w.block_data = value;
            }))
        },
    },
    Component {
        tag: CACHES,
        cadence: Cadence::EveryFrame,
        capture: |w, _, out| world::containers::encode(&w.caches, out),
        prepare: |bytes, context| {
            let caches = words(bytes, |mut read| {
                world::containers::decode(&mut read, context.inventory)
            })?;
            Ok(replace(caches, |w, value| w.caches = value))
        },
    },
    Component {
        tag: FARMING,
        cadence: Cadence::EveryFrame,
        capture: |w, _, out| *out = world::farming::sidecar::encode(w),
        prepare: |bytes, _| {
            let (state, _) = world::farming::sidecar::decode(bytes)?;
            Ok(replace(state, |w, value| w.farming = value))
        },
    },
    Component {
        tag: TRAVEL,
        cadence: Cadence::EveryFrame,
        capture: |w, _, out| *out = world::travel::sidecar::encode(&w.travel),
        prepare: |bytes, context| {
            let travel = world::travel::sidecar::decode(bytes)?;
            let image = context.image;
            Ok(replace(travel, move |w, mut value| {
                if matches!(image, Image::Frame) {
                    value.riding = w.travel.riding;
                    value.cast = w.travel.cast;
                    value.last_colour = w.travel.last_colour;
                    value.following = w.travel.following;
                }
                w.travel = value;
            }))
        },
    },
];

const _: () = {
    assert!(COMPONENTS.len() >= BEFORE_WATER);
    let mut index = 0;
    while index < COMPONENTS.len() {
        let expected_tag = if index < BEFORE_WATER {
            FIRST_COMPONENT as usize + index
        } else {
            INDUSTRY as usize + 1 + index - BEFORE_WATER
        };
        assert!(COMPONENTS[index].tag as usize == expected_tag);
        index += 1;
    }
};

/// Last tag a component owns; the per-player sections follow it.
pub(super) const LAST_COMPONENT_TAG: u8 = if COMPONENTS.len() > BEFORE_WATER {
    COMPONENTS[COMPONENTS.len() - 1].tag
} else {
    INDUSTRY
};
pub(super) const LAST_FRAME_TAG: u8 = PLAYER_GOALS;
const SNAPSHOT_MAX_PARTS: usize = SNAPSHOT_PARTS + COMPONENTS.len() - BEFORE_WATER;

pub(super) fn capture_before_water(
    out: &mut Vec<u8>,
    mirror: &mut Mirror,
    w: &World,
    now: Instant,
) -> bool {
    let bulk_due = mirror.bulk_due.is_none_or(|due| now >= due);
    if bulk_due {
        mirror.bulk_due = Some(now + Duration::from_secs(1));
    }
    capture_frame(&COMPONENTS[..BEFORE_WATER], out, mirror, w, bulk_due);
    bulk_due
}

pub(super) fn capture_after_industry(
    out: &mut Vec<u8>,
    mirror: &mut Mirror,
    w: &World,
    bulk_due: bool,
) {
    capture_frame(&COMPONENTS[BEFORE_WATER..], out, mirror, w, bulk_due);
}

fn capture_frame(
    components: &[Component],
    out: &mut Vec<u8>,
    mirror: &mut Mirror,
    w: &World,
    bulk_due: bool,
) {
    let mut bytes = Vec::new();
    for component in components {
        if matches!(component.cadence, Cadence::Bulk) && !bulk_due {
            continue;
        }
        bytes.clear();
        (component.capture)(w, Image::Frame, &mut bytes);
        write_changed(out, &mut mirror.sent, component.tag, &bytes, fnv(&bytes));
    }
}

pub(super) fn prepare(
    bodies: &[Option<&[u8]>],
    world: &World,
    inventory: Option<&world::inventory::SurvivalInventory>,
) -> Result<Vec<Update>> {
    prepare_components(
        DecodeContext {
            world,
            inventory: inventory.unwrap_or(&world.inventory),
            image: Image::Frame,
        },
        |tag| bodies[usize::from(tag)],
    )
}

fn prepare_components<'a>(
    context: DecodeContext<'_>,
    section_bytes: impl Fn(u8) -> Option<&'a [u8]>,
) -> Result<Vec<Update>> {
    COMPONENTS
        .iter()
        .filter_map(|component| {
            let bytes = section_bytes(component.tag)?;
            Some((component.prepare)(bytes, context))
        })
        .collect()
}

/// Adapter for the positional parts and named byte fields of snapshot version 1.
pub(in crate::multiplayer) struct SnapshotSections {
    pub parts: Vec<Vec<u8>>,
    pub block_data: Vec<u8>,
    pub caches: Vec<u8>,
    pub farming: Vec<u8>,
    pub travel: Vec<u8>,
}

pub(in crate::multiplayer) fn capture_snapshot(w: &World) -> SnapshotSections {
    let mut snapshot = SnapshotSections {
        parts: Vec::with_capacity(SNAPSHOT_MAX_PARTS),
        block_data: Vec::new(),
        caches: Vec::new(),
        farming: Vec::new(),
        travel: Vec::new(),
    };
    for component in COMPONENTS {
        let mut bytes = Vec::new();
        (component.capture)(w, Image::Snapshot, &mut bytes);
        match component.tag {
            STORAGE => snapshot.block_data = bytes,
            CACHES => snapshot.caches = bytes,
            FARMING => snapshot.farming = bytes,
            TRAVEL => snapshot.travel = bytes,
            _ => snapshot.parts.push(bytes),
        }
    }
    snapshot
}

pub(in crate::multiplayer) fn prepare_snapshot(
    snapshot: &SnapshotSections,
    world: &World,
    inventory: &world::inventory::SurvivalInventory,
) -> Result<Vec<Update>> {
    ensure!(
        (SNAPSHOT_PARTS..=SNAPSHOT_MAX_PARTS).contains(&snapshot.parts.len()),
        "invalid snapshot component count"
    );
    prepare_components(
        DecodeContext {
            world,
            inventory,
            image: Image::Snapshot,
        },
        |tag| {
            let optional = match tag {
                STORAGE => &snapshot.block_data,
                CACHES => &snapshot.caches,
                FARMING => &snapshot.farming,
                TRAVEL => &snapshot.travel,
                tag if tag > INDUSTRY => {
                    let index = SNAPSHOT_PARTS + usize::from(tag - INDUSTRY - 1);
                    return snapshot.parts.get(index).map(Vec::as_slice);
                }
                _ => return Some(snapshot.parts[usize::from(tag - FIRST_COMPONENT)].as_slice()),
            };
            (!optional.is_empty()).then_some(optional.as_slice())
        },
    )
}
