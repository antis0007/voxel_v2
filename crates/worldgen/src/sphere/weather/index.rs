//! Storm bucket index: 6 cube faces x 8 x 8 cells, each listing (ascending) the
//! storms whose template reach (`r2 <= 16`) can touch the cell, conservatively.

use super::storms::Storm;
use glam::DVec3;

const N: usize = 8;

pub struct StormIndex {
    cells: Vec<Vec<u16>>,
}

fn face_dir(face: usize, u: f64, v: f64) -> DVec3 {
    let axis = face / 2;
    let sign = if face % 2 == 0 { 1.0 } else { -1.0 };
    let mut c = [0.0; 3];
    c[axis] = sign;
    c[(axis + 1) % 3] = u;
    c[(axis + 2) % 3] = v;
    DVec3::from_array(c).normalize()
}

fn cell_of(p: DVec3) -> usize {
    let a = p.to_array();
    let mut axis = 0;
    for i in 1..3 {
        if a[i].abs() > a[axis].abs() {
            axis = i;
        }
    }
    let m = a[axis];
    let face = axis * 2 + usize::from(m < 0.0);
    let q = |x: f64| (((x / m.abs() + 1.0) * 0.5 * N as f64).floor().max(0.0) as usize).min(N - 1);
    let (i, j) = (q(a[(axis + 1) % 3]), q(a[(axis + 2) % 3]));
    (face * N + j) * N + i
}

impl StormIndex {
    pub fn build(storms: &[Storm]) -> Self {
        let mut cells = vec![Vec::new(); 6 * N * N];
        for face in 0..6 {
            for j in 0..N {
                for i in 0..N {
                    let f = |k: usize| -1.0 + 2.0 * k as f64 / N as f64;
                    let centre = face_dir(face, (f(i) + f(i + 1)) * 0.5, (f(j) + f(j + 1)) * 0.5);
                    let mut rho = 0.0f64;
                    for (du, dv) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        rho = rho.max(centre.dot(face_dir(face, f(i + du), f(j + dv))).clamp(-1.0, 1.0).acos());
                    }
                    let list = &mut cells[(face * N + j) * N + i];
                    for (k, s) in storms.iter().enumerate() {
                        // r2 <= 16 with r = tan(theta) / radius, so theta <= atan(4 radius); local() needs d > 0.2.
                        let reach = (4.0 * s.radius).atan().min(0.2f64.acos());
                        let ang = centre.dot(s.centre).clamp(-1.0, 1.0).acos();
                        if ang <= reach + rho + 1e-6 {
                            list.push(k as u16);
                        }
                    }
                }
            }
        }
        Self { cells }
    }

    /// Read-only bucket stats: (cells, non-empty cells, longest list, total entries).
    pub fn stats(&self) -> (usize, usize, usize, usize) {
        let used = self.cells.iter().filter(|c| !c.is_empty()).count();
        let longest = self.cells.iter().map(Vec::len).max().unwrap_or(0);
        (self.cells.len(), used, longest, self.cells.iter().map(Vec::len).sum())
    }

    /// Indices into the storm list that can reach `p`, ascending.
    pub fn near(&self, p: DVec3) -> &[u16] {
        &self.cells[cell_of(p)]
    }
}
