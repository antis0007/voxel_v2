//! Small folded root collars attached to the authored stem, in plant units.
//! Only the world model gets them; inventory and selection bounds stay unchanged.
use super::{B, Part, Vec3, hash, shoot_direction, unit};
use glam::{IVec3, Vec3Swizzles};

pub(super) fn append(out: &mut Vec<Part>, block: B, p: IVec3, support: B) {
    if !matches!(support, B::Grass | B::Dirt | B::Mud | B::Clay | B::Sand
        | B::FungalSoil | B::GroveMoss)
    { return; }
    let woody = matches!(block, B::Sapling | B::BerryBush | B::SweetBerries | B::Cactus);
    if !woody && !matches!(block, B::Lavender | B::Agave | B::Orchid | B::IronFern
        | B::Tomato | B::Potato | B::Onion | B::Cabbage | B::CarrotCrop | B::BeetCrop
        | B::CropShoot | B::WheatCrop | B::GourdVine | B::BambooShoot
        | B::Sugarcane | B::SugarcaneShoot | B::SeaOats | B::Cattail | B::RiceCrop)
    { return; }
    // Read the stem's actual foot instead of inventing a second centre that
    // drifts away from the plant's species-specific hash or growth model.
    let Some(stem) = out.iter().filter(|part| part.leaf.is_none()
        && part.lo.y <= 0.02 && part.hi.y > 0.025)
        .min_by(|a, b| {
            let centre = Vec3::new(0.5, 0.0, 0.5);
            ((a.lo + a.hi) * 0.5 - centre).xz().length_squared()
                .total_cmp(&((b.lo + b.hi) * 0.5 - centre).xz().length_squared())
        })
    else { return; };
    let base = Vec3::new((stem.lo.x + stem.hi.x) * 0.5, 0.035,
        (stem.lo.z + stem.hi.z) * 0.5);
    let color = if woody { [0.34, 0.25, 0.15] } else { [0.44, 0.35, 0.22] };
    let seed = hash(p, 0x7007);
    let count = if woody { 4 } else { 3 };
    for i in 0..count {
        let ray = shoot_direction(seed, i as f32 * std::f32::consts::TAU / count as f32);
        let reach = if woody { 0.22 } else { 0.14 } + unit(hash(p, 0x7010 + i), 8) * 0.045;
        let knee = base + ray * reach * 0.53 - Vec3::Y * 0.018;
        let tip = base + ray * reach - Vec3::Y * 0.13;
        root(out, base, knee, tip, if woody { 0.047 } else { 0.023 }, color);
        if woody {
            let fork = knee + (ray + Vec3::Y.cross(ray) * 0.65) * reach * 0.46
                - Vec3::Y * 0.15;
            root(out, knee, knee.lerp(fork, 0.45), fork, 0.022,
                color.map(|channel| channel * 0.88));
        }
    }
}

fn root(out: &mut Vec<Part>, base: Vec3, knee: Vec3, tip: Vec3, width: f32, color: [f32; 3]) {
    let side = Vec3::Y.cross(tip - base).normalize_or(Vec3::X) * width;
    let points = [base, knee - side, knee + Vec3::Y * width * 0.7, knee + side, tip];
    let (lo, hi) = points.iter().fold((base, base), |(lo, hi), &p| (lo.min(p), hi.max(p)));
    // The tiny buried tip belongs to the supported plant. Soil naturally
    // occludes it; removing the plant removes all of its attachments.
    out.push(Part { lo, hi, color: Some(color), leaf: Some(points), canopy: false });
}

