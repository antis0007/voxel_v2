use super::smooth;
use glam::DVec3;

#[derive(Clone, Copy)]
pub(super) enum ReachStyle {
    Headwater,
    Gorge,
    Gravel,
    Wandering,
    Meandering,
    LakeApproach,
    Estuary,
}

#[derive(Clone, Copy)]
pub(super) struct CrossSection {
    pub width: f64,
    pub depth: f64,
    pub bank: f64,
    pub island: f64,
}

impl ReachStyle {
    pub fn classify(
        seed: u32, origin: DVec3, grade: f64, width: f64, load: f64,
        source: bool, coastal: bool, lake: bool,
    ) -> Self {
        let province = super::super::noise(seed, origin / 2_300.0, 336_101);
        if coastal { Self::Estuary }
        else if lake { Self::LakeApproach }
        else if grade > 0.029 + 0.016 * province { Self::Gorge }
        else if source && width < 7.0 { Self::Headwater }
        else if grade > 0.014 || width < 6.5 { Self::Gravel }
        else if width > 10.0 && (grade > 0.003 + 0.009 * province || (load > 0.0 && province < 0.36)) {
            Self::Wandering
        } else { Self::Meandering }
    }

    pub fn has_floodplain(self) -> bool {
        matches!(self, Self::Meandering | Self::Wandering)
    }

    pub fn valley_scale(self) -> f64 {
        match self {
            Self::Headwater => 0.68,
            Self::Gorge => 0.61,
            Self::Gravel | Self::LakeApproach => 0.94,
            Self::Wandering => 1.32,
            Self::Meandering => 1.57,
            Self::Estuary => 1.10,
        }
    }

    pub fn lateral_freedom(self) -> f64 {
        match self {
            Self::Gorge => 0.07,
            Self::Headwater | Self::Gravel => 0.22,
            Self::LakeApproach | Self::Estuary => 0.18,
            Self::Wandering => 0.58,
            Self::Meandering => 1.0,
        }
    }

    pub fn section(self, arc: f64, length: f64, width: f64, lateral: f64, footprint: f64) -> CrossSection {
        let (width_range, depth_range, bank) = match self {
            Self::Headwater => (0.16, 0.27, 2.0),
            Self::Gorge => (0.09, 0.15, 5.0),
            Self::Gravel => (0.19, 0.33, 2.4),
            Self::Wandering => (0.26, 0.22, 3.0),
            Self::Meandering => (0.16, 0.18, 3.2),
            Self::LakeApproach => (0.14, 0.08, 2.7),
            Self::Estuary => (0.22, 0.11, 3.6),
        };
        let transition = smooth(0.0, width * 4.0, arc.min(length - arc));
        let resolved = transition * (1.0 - smooth(width, width * 5.0, footprint));
        if resolved <= 0.0 || lateral.abs() > 1.4 * width {
            return CrossSection { width: 1.0, depth: 1.0, bank: 4.0, island: 0.0 };
        }
        let pool = arc / (width * 2.1);
        let uneven = (pool.sin() * 0.63 + (pool * 0.577 + 1.9).sin() * 0.37) * resolved;
        let island = if matches!(self, Self::Wandering) {
            // Tapered, staggered bars leave channels open on both sides.
            let station = arc / (9.5 * width);
            let side = (station.floor() * 2.399_963).sin() * 0.23;
            let along = (station.fract() - 0.5) / 0.37;
            let across = (lateral / width - side) / 0.33;
            resolved * (1.0 - smooth(0.47, 1.0, along * along + across * across))
        } else { 0.0 };
        CrossSection {
            width: 1.0 + uneven * width_range,
            depth: 1.0 + uneven * depth_range,
            bank: 4.0 + (bank - 4.0) * resolved,
            island,
        }
    }
}
