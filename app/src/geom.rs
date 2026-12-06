//! Geometry: triangle meshes (STL), 2D region distance fields, contour extraction
//! and height maps for 3-axis drop-cutter machining.

use crate::model::{Shape, ShapeKind, Tool};
use rayon::prelude::*;
use std::collections::HashMap;

#[derive(Default, Clone)]
pub struct Mesh {
    pub verts: Vec<[f32; 3]>,
    pub tris: Vec<[u32; 3]>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Mesh {
    pub fn compute_bounds(&mut self) {
        let mut mn = [f32::MAX; 3];
        let mut mx = [f32::MIN; 3];
        for v in &self.verts {
            for k in 0..3 {
                mn[k] = mn[k].min(v[k]);
                mx[k] = mx[k].max(v[k]);
            }
        }
        if self.verts.is_empty() {
            mn = [0.0; 3];
            mx = [0.0; 3];
        }
        self.min = mn;
        self.max = mx;
    }

    pub fn load_stl(bytes: &[u8]) -> Result<Mesh, String> {
        let mut m = Mesh::default();
        let ascii = bytes.len() >= 5 && &bytes[..5] == b"solid" && {
            let head = &bytes[..bytes.len().min(512)];
            head.windows(6).any(|w| w == b"facet ")
        };
        let mut map: HashMap<[u32; 3], u32> = HashMap::new();
        let mut push = |m: &mut Mesh, p: [f32; 3]| -> u32 {
            let key = [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
            *map.entry(key).or_insert_with(|| {
                m.verts.push(p);
                (m.verts.len() - 1) as u32
            })
        };
        if ascii {
            let text = String::from_utf8_lossy(bytes);
            let mut cur: Vec<u32> = vec![];
            for line in text.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("vertex") {
                    let v: Vec<f32> = rest.split_whitespace().filter_map(|s| s.parse().ok()).collect();
                    if v.len() == 3 {
                        let i = push(&mut m, [v[0], v[1], v[2]]);
                        cur.push(i);
                        if cur.len() == 3 {
                            m.tris.push([cur[0], cur[1], cur[2]]);
                            cur.clear();
                        }
                    }
                } else if t.starts_with("endfacet") {
                    cur.clear();
                }
            }
        } else {
            if bytes.len() < 84 {
                return Err("file is too short to be an STL".into());
            }
            let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
            if bytes.len() < 84 + n * 50 {
                return Err("STL file is truncated".into());
            }
            let f = |o: usize| f32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
            for t in 0..n {
                let o = 84 + t * 50 + 12;
                let mut ids = [0u32; 3];
                for (k, id) in ids.iter_mut().enumerate() {
                    let b = o + k * 12;
                    *id = push(&mut m, [f(b), f(b + 4), f(b + 8)]);
                }
                m.tris.push(ids);
            }
        }
        if m.tris.is_empty() {
            return Err("no triangles found".into());
        }
        m.compute_bounds();
        Ok(m)
    }
}

// ---------------------------------------------------------------------------
// 2D regions

fn rot(px: f64, py: f64, s: &Shape) -> (f64, f64) {
    let (dx, dy) = (px - s.cx, py - s.cy);
    let a = -s.angle.to_radians();
    (dx * a.cos() - dy * a.sin(), dx * a.sin() + dy * a.cos())
}

/// Signed distance to a shape outline: positive inside, negative outside.
pub fn shape_sdf(s: &Shape, px: f64, py: f64) -> f64 {
    let (x, y) = rot(px, py, s);
    match s.kind {
        ShapeKind::Circle { d } => d * 0.5 - (x * x + y * y).sqrt(),
        ShapeKind::Rect { w, h, r } => {
            let r = r.clamp(0.0, 0.5 * w.min(h));
            let qx = x.abs() - (w * 0.5 - r);
            let qy = y.abs() - (h * 0.5 - r);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let inside = qx.max(qy).min(0.0);
            -(outside + inside - r)
        }
        ShapeKind::Slot { len, w } => {
            let hl = (len * 0.5 - w * 0.5).max(0.0);
            let qx = (x.abs() - hl).max(0.0);
            w * 0.5 - (qx * qx + y * y).sqrt()
        }
        ShapeKind::Polygon { sides, d } => {
            let pts = polygon_points(sides.max(3), d * 0.5);
            poly_sdf(&pts, x, y)
        }
        ShapeKind::Polyline { closed } => {
            let pts: Vec<(f64, f64)> = s.pts.iter().map(|p| (p[0], p[1])).collect();
            if pts.len() < 2 {
                return f64::MIN / 4.0;
            }
            if closed && pts.len() >= 3 {
                poly_sdf(&pts, x, y)
            } else {
                -open_dist(&pts, x, y)
            }
        }
    }
}

fn polygon_points(n: u32, r: f64) -> Vec<(f64, f64)> {
    (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / n as f64 + std::f64::consts::FRAC_PI_2;
            (r * a.cos(), r * a.sin())
        })
        .collect()
}

fn open_dist(pts: &[(f64, f64)], x: f64, y: f64) -> f64 {
    let mut dmin = f64::MAX;
    for w in pts.windows(2) {
        let ((ax, ay), (bx, by)) = (w[0], w[1]);
        let (ex, ey) = (bx - ax, by - ay);
        let l2 = (ex * ex + ey * ey).max(1e-18);
        let t = (((x - ax) * ex + (y - ay) * ey) / l2).clamp(0.0, 1.0);
        dmin = dmin.min((x - ax - ex * t).powi(2) + (y - ay - ey * t).powi(2));
    }
    dmin.sqrt()
}

fn poly_sdf(pts: &[(f64, f64)], x: f64, y: f64) -> f64 {
    let mut dmin = f64::MAX;
    let mut inside = false;
    let n = pts.len();
    for i in 0..n {
        let (ax, ay) = pts[i];
        let (bx, by) = pts[(i + 1) % n];
        let (ex, ey) = (bx - ax, by - ay);
        let t = (((x - ax) * ex + (y - ay) * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
        let (dx, dy) = (x - ax - ex * t, y - ay - ey * t);
        dmin = dmin.min(dx * dx + dy * dy);
        if (ay > y) != (by > y) && x < ax + (y - ay) * ex / ey {
            inside = !inside;
        }
    }
    let d = dmin.sqrt();
    if inside {
        d
    } else {
        -d
    }
}

/// Outline of a shape as a closed polyline (for display).
pub fn shape_outline(s: &Shape) -> Vec<[f64; 2]> {
    let mut local: Vec<(f64, f64)> = vec![];
    let arc = |out: &mut Vec<(f64, f64)>, cx: f64, cy: f64, r: f64, a0: f64, a1: f64| {
        let n = 12;
        for k in 0..=n {
            let a = a0 + (a1 - a0) * k as f64 / n as f64;
            out.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    };
    use std::f64::consts::{FRAC_PI_2, PI};
    match s.kind {
        ShapeKind::Circle { d } => {
            for k in 0..64 {
                let a = std::f64::consts::TAU * k as f64 / 64.0;
                local.push((d * 0.5 * a.cos(), d * 0.5 * a.sin()));
            }
        }
        ShapeKind::Rect { w, h, r } => {
            let r = r.clamp(0.0, 0.5 * w.min(h));
            let (hx, hy) = (w * 0.5 - r, h * 0.5 - r);
            arc(&mut local, hx, -hy, r, -FRAC_PI_2, 0.0);
            arc(&mut local, hx, hy, r, 0.0, FRAC_PI_2);
            arc(&mut local, -hx, hy, r, FRAC_PI_2, PI);
            arc(&mut local, -hx, -hy, r, PI, 1.5 * PI);
        }
        ShapeKind::Slot { len, w } => {
            let hl = (len * 0.5 - w * 0.5).max(0.0);
            arc(&mut local, hl, 0.0, w * 0.5, -FRAC_PI_2, FRAC_PI_2);
            arc(&mut local, -hl, 0.0, w * 0.5, FRAC_PI_2, 1.5 * PI);
        }
        ShapeKind::Polygon { sides, d } => local = polygon_points(sides.max(3), d * 0.5),
        ShapeKind::Polyline { .. } => local = s.pts.iter().map(|p| (p[0], p[1])).collect(),
    }
    let a = s.angle.to_radians();
    local
        .into_iter()
        .map(|(x, y)| [s.cx + x * a.cos() - y * a.sin(), s.cy + x * a.sin() + y * a.cos()])
        .collect()
}

pub fn shape_bounds(s: &Shape) -> ([f64; 2], [f64; 2]) {
    let pts = shape_outline(s);
    let mut mn = [f64::MAX; 2];
    let mut mx = [f64::MIN; 2];
    for p in pts {
        for k in 0..2 {
            mn[k] = mn[k].min(p[k]);
            mx[k] = mx[k].max(p[k]);
        }
    }
    (mn, mx)
}

/// A regular grid of values over a rectangle.
#[derive(Clone)]
pub struct Grid {
    pub x0: f64,
    pub y0: f64,
    pub h: f64,
    pub nx: usize,
    pub ny: usize,
    pub v: Vec<f64>,
}

impl Grid {
    pub fn new(mn: [f64; 2], mx: [f64; 2], h: f64, fill: f64) -> Grid {
        let nx = (((mx[0] - mn[0]) / h).ceil() as usize + 1).max(2);
        let ny = (((mx[1] - mn[1]) / h).ceil() as usize + 1).max(2);
        Grid { x0: mn[0], y0: mn[1], h, nx, ny, v: vec![fill; nx * ny] }
    }
    #[inline]
    pub fn at(&self, i: usize, j: usize) -> f64 {
        self.v[j * self.nx + i]
    }
    #[inline]
    pub fn x(&self, i: usize) -> f64 {
        self.x0 + i as f64 * self.h
    }
    #[inline]
    pub fn y(&self, j: usize) -> f64 {
        self.y0 + j as f64 * self.h
    }
    pub fn fill_with(&mut self, f: impl Fn(f64, f64) -> f64 + Sync) {
        let (nx, x0, y0, h) = (self.nx, self.x0, self.y0, self.h);
        self.v.par_chunks_mut(nx).enumerate().for_each(|(j, row)| {
            let y = y0 + j as f64 * h;
            for (i, c) in row.iter_mut().enumerate() {
                *c = f(x0 + i as f64 * h, y);
            }
        });
    }
    /// Bilinear sample (clamped).
    pub fn sample(&self, x: f64, y: f64) -> f64 {
        let fx = ((x - self.x0) / self.h).clamp(0.0, (self.nx - 1) as f64);
        let fy = ((y - self.y0) / self.h).clamp(0.0, (self.ny - 1) as f64);
        let i = (fx as usize).min(self.nx - 2);
        let j = (fy as usize).min(self.ny - 2);
        let (tx, ty) = (fx - i as f64, fy - j as f64);
        let a = self.at(i, j) * (1.0 - tx) + self.at(i + 1, j) * tx;
        let b = self.at(i, j + 1) * (1.0 - tx) + self.at(i + 1, j + 1) * tx;
        a * (1.0 - ty) + b * ty
    }
}

/// Union distance field of several shapes.
pub fn region_field(shapes: &[&Shape], margin: f64, max_cells: usize) -> Option<Grid> {
    if shapes.is_empty() {
        return None;
    }
    let mut mn = [f64::MAX; 2];
    let mut mx = [f64::MIN; 2];
    for s in shapes {
        let (a, b) = shape_bounds(s);
        for k in 0..2 {
            mn[k] = mn[k].min(a[k] - margin);
            mx[k] = mx[k].max(b[k] + margin);
        }
    }
    let span = (mx[0] - mn[0]).max(mx[1] - mn[1]);
    let h = (span / max_cells as f64).max(0.02);
    let mut g = Grid::new(mn, mx, h, 0.0);
    g.fill_with(|x, y| shapes.iter().map(|s| shape_sdf(s, x, y)).fold(f64::MIN, f64::max));
    Some(g)
}

/// Closed contours of the region {value >= level}. Each loop keeps the region on its left
/// (counter-clockwise around islands of the region, clockwise around holes in it).
pub fn contours(g: &Grid, level: f64) -> Vec<Vec<[f64; 2]>> {
    // Edge ids: horizontal edge (i,j)-(i+1,j) => 2*(j*nx+i), vertical (i,j)-(i,j+1) => 2*(j*nx+i)+1
    let nx = g.nx;
    let val = |i: usize, j: usize| {
        let v = g.at(i, j) - level;
        if v == 0.0 {
            1e-12
        } else {
            v
        }
    };
    let point = |e: usize| -> [f64; 2] {
        let c = e / 2;
        let (i, j) = (c % nx, c / nx);
        let (i2, j2) = if e % 2 == 0 { (i + 1, j) } else { (i, j + 1) };
        let (a, b) = (val(i, j), val(i2, j2));
        let t = a / (a - b);
        [g.x(i) + (g.x(i2) - g.x(i)) * t, g.y(j) + (g.y(j2) - g.y(j)) * t]
    };
    let mut next: HashMap<usize, usize> = HashMap::new();
    for j in 0..g.ny - 1 {
        for i in 0..nx - 1 {
            let v0 = val(i, j) > 0.0; // bottom-left
            let v1 = val(i + 1, j) > 0.0; // bottom-right
            let v2 = val(i + 1, j + 1) > 0.0; // top-right
            let v3 = val(i, j + 1) > 0.0; // top-left
            let eb = 2 * (j * nx + i);
            let et = 2 * ((j + 1) * nx + i);
            let el = 2 * (j * nx + i) + 1;
            let er = 2 * (j * nx + i + 1) + 1;
            let case = (v0 as u8) | (v1 as u8) << 1 | (v2 as u8) << 2 | (v3 as u8) << 3;
            // Each segment goes from -> to with the inside on the left.
            let segs: &[(usize, usize)] = match case {
                0 | 15 => &[],
                1 => &[(el, eb)],
                2 => &[(eb, er)],
                3 => &[(el, er)],
                4 => &[(er, et)],
                5 => {
                    let c = (val(i, j) + val(i + 1, j) + val(i + 1, j + 1) + val(i, j + 1)) > 0.0;
                    if c {
                        &[(el, et), (er, eb)][..]
                    } else {
                        &[(el, eb), (er, et)][..]
                    }
                }
                6 => &[(eb, et)],
                7 => &[(el, et)],
                8 => &[(et, el)],
                9 => &[(et, eb)],
                10 => {
                    let c = (val(i, j) + val(i + 1, j) + val(i + 1, j + 1) + val(i, j + 1)) > 0.0;
                    if c {
                        &[(eb, el), (et, er)][..]
                    } else {
                        &[(eb, er), (et, el)][..]
                    }
                }
                11 => &[(et, er)],
                12 => &[(er, el)],
                13 => &[(er, eb)],
                14 => &[(eb, el)],
                _ => &[],
            };
            let fix = |from: usize, to: usize| (from, to);
            for &(a, b) in segs {
                let (a, b) = fix(a, b);
                next.insert(a, b);
            }
        }
    }
    let mut loops = vec![];
    // In grid order, so the same input always gives the same loops, starting at the same points.
    let mut keys: Vec<usize> = next.keys().copied().collect();
    keys.sort_unstable();
    let mut used: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for start in keys {
        if used.contains(&start) {
            continue;
        }
        let mut pts = vec![];
        let mut e = start;
        loop {
            if !used.insert(e) {
                break;
            }
            pts.push(point(e));
            match next.get(&e) {
                Some(&n) => e = n,
                None => break,
            }
            if e == start {
                break;
            }
        }
        if pts.len() >= 3 {
            let s = simplify_closed(&sharpen(&pts, g.h), g.h * 0.02);
            if s.len() >= 3 {
                loops.push(s);
            }
        }
    }
    // Orientation convention check: the marching table above produces inside-on-right
    // for this cell orientation, so flip to inside-on-left.
    for l in loops.iter_mut() {
        l.reverse();
    }
    loops
}

/// Gives a grid outline its sharp corners back. `pts`: the outline as the grid gives it, a point
/// on every cell edge it crosses. Where two straight sides meet inside a cell, the outline cuts
/// across that cell, and the one or two points on the cell's own edges are a little off as well
/// (the field has a ridge there). Those points are replaced by the point where the two sides
/// meet: the sides as the points before and after have them. Only truly straight sides that meet
/// at 30 degrees or more: arcs, and outlines of sampled surfaces, are left as they are.
fn sharpen(pts: &[[f64; 2]], h: f64) -> Vec<[f64; 2]> {
    let n = pts.len();
    if n < 12 {
        return pts.to_vec();
    }
    let at = |i: isize| pts[i.rem_euclid(n as isize) as usize];
    let tol = h * 1e-4;
    // The far end of a straight run of 3 cells that starts at point `i` and goes the way of `dir`.
    let run = |i: isize, dir: isize| -> Option<[f64; 2]> {
        let p0 = at(i);
        for m in 1..=n.min(48) as isize {
            let q = at(i + dir * m);
            if (q[0] - p0[0]).hypot(q[1] - p0[1]) >= 3.0 * h {
                return (1..m).all(|k| perp_dist(at(i + dir * k), p0, q) <= tol).then_some(q);
            }
        }
        None
    };
    let mut put: Vec<Option<[f64; 2]>> = vec![None; n];
    let mut gone = vec![false; n];
    for k in 0..n {
        // The points to replace: this one and the next, or this one alone.
        for w in [2usize, 1] {
            if (0..w).any(|m| gone[(k + m) % n] || put[(k + m) % n].is_some()) {
                continue;
            }
            let (ia, id) = (k as isize - 1, (k + w) as isize);
            let (a1, d0) = (at(ia), at(id));
            let (Some(a0), Some(d1)) = (run(ia, -1), run(id, 1)) else { continue };
            let (la, ld) = ((a1[0] - a0[0]).hypot(a1[1] - a0[1]), (d1[0] - d0[0]).hypot(d1[1] - d0[1]));
            let (u, v) = ([(a1[0] - a0[0]) / la, (a1[1] - a0[1]) / la], [(d1[0] - d0[0]) / ld, (d1[1] - d0[1]) / ld]);
            let cr = u[0] * v[1] - u[1] * v[0];
            if cr.abs() < 0.5 {
                continue;
            }
            // The first side carried on by `s` meets the second carried back by `t`.
            let e = [d0[0] - a1[0], d0[1] - a1[1]];
            let s = (e[0] * v[1] - e[1] * v[0]) / cr;
            let t = (u[0] * e[1] - u[1] * e[0]) / cr;
            if s < 0.0 || t < 0.0 || s > 2.5 * h || t > 2.5 * h {
                continue;
            }
            put[k] = Some([a1[0] + u[0] * s, a1[1] + u[1] * s]);
            for m in 1..w {
                gone[(k + m) % n] = true;
            }
            break;
        }
    }
    (0..n).filter(|&k| !gone[k]).map(|k| put[k].unwrap_or(pts[k])).collect()
}

pub fn signed_area(p: &[[f64; 2]]) -> f64 {
    let n = p.len();
    let mut a = 0.0;
    for i in 0..n {
        let (x0, y0) = (p[i][0], p[i][1]);
        let (x1, y1) = (p[(i + 1) % n][0], p[(i + 1) % n][1]);
        a += x0 * y1 - x1 * y0;
    }
    a * 0.5
}

fn perp_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
    let l2 = ex * ex + ey * ey;
    if l2 < 1e-18 {
        return ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    }
    let t = (((p[0] - a[0]) * ex + (p[1] - a[1]) * ey) / l2).clamp(0.0, 1.0);
    ((p[0] - a[0] - ex * t).powi(2) + (p[1] - a[1] - ey * t).powi(2)).sqrt()
}

pub fn simplify(pts: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let mut best = (0.0, 0usize);
        for k in a + 1..b {
            let d = perp_dist(pts[k], pts[a], pts[b]);
            if d > best.0 {
                best = (d, k);
            }
        }
        if best.0 > tol {
            keep[best.1] = true;
            stack.push((a, best.1));
            stack.push((best.1, b));
        }
    }
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

fn simplify_closed(pts: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    let mut open = pts.to_vec();
    open.push(pts[0]);
    let mut s = simplify(&open, tol);
    s.pop();
    s
}

// ---------------------------------------------------------------------------
// Height maps

/// Top surface of a mesh sampled on a grid (cells with no triangle get `empty`).
pub fn mesh_heightmap(mesh: &Mesh, mn: [f64; 2], mx: [f64; 2], h: f64, empty: f64) -> Grid {
    let mut g = Grid::new(mn, mx, h, empty);
    let (nx, ny) = (g.nx, g.ny);
    // Bin triangles by row band for parallel rasterisation.
    let bands = 64usize.min(ny);
    let band_h = ny.div_ceil(bands);
    let mut bins: Vec<Vec<u32>> = vec![vec![]; bands];
    for (t, tri) in mesh.tris.iter().enumerate() {
        let ys = tri.map(|k| mesh.verts[k as usize][1] as f64);
        let y_lo = ys.iter().cloned().fold(f64::MAX, f64::min);
        let y_hi = ys.iter().cloned().fold(f64::MIN, f64::max);
        let j0 = (((y_lo - g.y0) / h).floor().max(0.0) as usize).min(ny - 1);
        let j1 = (((y_hi - g.y0) / h).ceil().max(0.0) as usize).min(ny - 1);
        for b in j0 / band_h..=(j1 / band_h).min(bands - 1) {
            bins[b].push(t as u32);
        }
    }
    let (x0, y0) = (g.x0, g.y0);
    g.v.par_chunks_mut(nx * band_h).enumerate().for_each(|(b, chunk)| {
        let jbase = b * band_h;
        let rows = chunk.len() / nx;
        for &t in &bins[b.min(bands - 1)] {
            let tri = mesh.tris[t as usize];
            let p = tri.map(|k| {
                let v = mesh.verts[k as usize];
                [v[0] as f64, v[1] as f64, v[2] as f64]
            });
            let den = (p[1][1] - p[2][1]) * (p[0][0] - p[2][0]) + (p[2][0] - p[1][0]) * (p[0][1] - p[2][1]);
            if den.abs() < 1e-12 {
                continue;
            }
            let xl = p.iter().map(|q| q[0]).fold(f64::MAX, f64::min);
            let xh = p.iter().map(|q| q[0]).fold(f64::MIN, f64::max);
            let yl = p.iter().map(|q| q[1]).fold(f64::MAX, f64::min);
            let yh = p.iter().map(|q| q[1]).fold(f64::MIN, f64::max);
            let i0 = ((xl - x0) / h).ceil().max(0.0) as usize;
            let i1 = (((xh - x0) / h).floor().max(-1.0) as isize).min(nx as isize - 1);
            let j0 = (((yl - y0) / h).ceil().max(0.0) as usize).max(jbase);
            let j1 = ((((yh - y0) / h).floor() as isize).min((jbase + rows) as isize - 1)) as isize;
            if i1 < i0 as isize || j1 < j0 as isize {
                continue;
            }
            for j in j0..=j1 as usize {
                let y = y0 + j as f64 * h;
                for i in i0..=i1 as usize {
                    let x = x0 + i as f64 * h;
                    let l0 = ((p[1][1] - p[2][1]) * (x - p[2][0]) + (p[2][0] - p[1][0]) * (y - p[2][1])) / den;
                    let l1 = ((p[2][1] - p[0][1]) * (x - p[2][0]) + (p[0][0] - p[2][0]) * (y - p[2][1])) / den;
                    let l2 = 1.0 - l0 - l1;
                    if l0 >= -1e-9 && l1 >= -1e-9 && l2 >= -1e-9 {
                        let z = l0 * p[0][2] + l1 * p[1][2] + l2 * p[2][2];
                        let c = &mut chunk[(j - jbase) * nx + i];
                        if z > *c {
                            *c = z;
                        }
                    }
                }
            }
        }
    });
    g
}

/// What of a mesh stands above a height, seen from above: its triangles cut off at that height and
/// laid flat. Distances to it are exact (to the mesh's own edges, not to a sampling of it).
pub struct Above {
    polys: Vec<([[f64; 2]; 4], u8)>,
    x0: f64,
    y0: f64,
    bs: f64,
    nx: usize,
    ny: usize,
    bins: Vec<Vec<u32>>,
}

impl Above {
    /// The mesh above `z` within `reach` of the rectangle `mn`..`mx`.
    pub fn new(mesh: &Mesh, z: f64, mn: [f64; 2], mx: [f64; 2], reach: f64) -> Above {
        let (lo, hi) = ([mn[0] - reach, mn[1] - reach], [mx[0] + reach, mx[1] + reach]);
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
        let bs = (span / 128.0).max(reach / 3.0).max(1e-6);
        let nx = ((hi[0] - lo[0]) / bs).ceil().max(1.0) as usize;
        let ny = ((hi[1] - lo[1]) / bs).ceil().max(1.0) as usize;
        let mut a = Above { polys: vec![], x0: lo[0], y0: lo[1], bs, nx, ny, bins: vec![vec![]; nx * ny] };
        for tri in &mesh.tris {
            let v = tri.map(|k| mesh.verts[k as usize].map(|c| c as f64));
            if v.iter().all(|p| p[2] < z) {
                continue;
            }
            let mut p = [[0.0; 2]; 4];
            let mut n = 0usize;
            for i in 0..3 {
                let (s, e) = (v[i], v[(i + 1) % 3]);
                if s[2] >= z {
                    p[n] = [s[0], s[1]];
                    n += 1;
                }
                if (s[2] >= z) != (e[2] >= z) {
                    let t = (z - s[2]) / (e[2] - s[2]);
                    p[n] = [s[0] + (e[0] - s[0]) * t, s[1] + (e[1] - s[1]) * t];
                    n += 1;
                }
            }
            if n < 2 {
                continue;
            }
            let (mut bl, mut bh) = ([f64::MAX; 2], [f64::MIN; 2]);
            for q in &p[..n] {
                for k in 0..2 {
                    bl[k] = bl[k].min(q[k]);
                    bh[k] = bh[k].max(q[k]);
                }
            }
            if bh[0] < lo[0] || bh[1] < lo[1] || bl[0] > hi[0] || bl[1] > hi[1] {
                continue;
            }
            let id = a.polys.len() as u32;
            a.polys.push((p, n as u8));
            let (i0, i1) = (a.bin(bl[0], lo[0], nx), a.bin(bh[0], lo[0], nx));
            let (j0, j1) = (a.bin(bl[1], lo[1], ny), a.bin(bh[1], lo[1], ny));
            for j in j0..=j1 {
                for i in i0..=i1 {
                    a.bins[j * nx + i].push(id);
                }
            }
        }
        a
    }

    fn bin(&self, v: f64, o: f64, n: usize) -> usize {
        (((v - o) / self.bs).floor().max(0.0) as usize).min(n - 1)
    }

    /// Distance from a point to the nearest of it (0 on it); `far` when it is further than that.
    pub fn dist(&self, x: f64, y: f64, far: f64) -> f64 {
        let (bi, bj) = (self.bin(x, self.x0, self.nx) as isize, self.bin(y, self.y0, self.ny) as isize);
        let mut best = far * far;
        let mut k = 0isize;
        loop {
            // Everything in the bins of ring `k` is at least `k - 1` bins away.
            let near = (k - 1).max(0) as f64 * self.bs;
            if near * near >= best || k as usize > self.nx.max(self.ny) {
                break;
            }
            for j in bj - k..=bj + k {
                if j < 0 || j >= self.ny as isize {
                    continue;
                }
                let edge = j == bj - k || j == bj + k;
                let mut i = bi - k;
                while i <= bi + k {
                    if i >= 0 && i < self.nx as isize {
                        for &id in &self.bins[j as usize * self.nx + i as usize] {
                            let (p, n) = &self.polys[id as usize];
                            best = best.min(poly_dist2(&p[..*n as usize], x, y));
                        }
                    }
                    // Only the rim of the ring: its inside was done in the rings before.
                    i += if edge || k == 0 { 1 } else { 2 * k };
                }
            }
            if best == 0.0 {
                break;
            }
            k += 1;
        }
        best.sqrt()
    }
}

/// Squared distance from a point to a convex polygon (0 inside), or to a segment (two points).
fn poly_dist2(p: &[[f64; 2]], x: f64, y: f64) -> f64 {
    let n = p.len();
    let mut d2 = f64::MAX;
    let (mut pos, mut neg) = (false, false);
    for i in 0..n {
        let (a, b) = (p[i], p[(i + 1) % n]);
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let (wx, wy) = (x - a[0], y - a[1]);
        let c = ex * wy - ey * wx;
        pos |= c > 0.0;
        neg |= c < 0.0;
        let l2 = ex * ex + ey * ey;
        let t = if l2 > 0.0 { ((wx * ex + wy * ey) / l2).clamp(0.0, 1.0) } else { 0.0 };
        d2 = d2.min((wx - ex * t).powi(2) + (wy - ey * t).powi(2));
    }
    // Inside: on the same side of every edge. (A polygon squashed to a line has no inside.)
    if n >= 3 && pos != neg {
        0.0
    } else {
        d2
    }
}

/// Lowest tool-tip height at each cell that doesn't gouge the surface (drop cutter),
/// with `extra` stock left on the surface.
pub fn drop_cutter(surface: &Grid, tool: &Tool, extra: f64) -> Grid {
    let h = surface.h;
    let r = tool.radius() + extra;
    let n = (r / h).ceil() as isize;
    let mut kernel: Vec<(isize, isize, f64)> = vec![];
    for dj in -n..=n {
        for di in -n..=n {
            let d = ((di * di + dj * dj) as f64).sqrt() * h;
            if d <= r + 1e-9 {
                // Offset profile: cutter grown by `extra` in every direction.
                let lift = if extra > 0.0 {
                    let d2 = (d - extra).max(0.0);
                    tool.profile(d2.min(tool.radius())) - extra
                } else {
                    tool.profile(d)
                };
                kernel.push((di, dj, lift));
            }
        }
    }
    let (nx, ny) = (surface.nx as isize, surface.ny as isize);
    let mut out = Grid { x0: surface.x0, y0: surface.y0, h, nx: surface.nx, ny: surface.ny, v: vec![0.0; surface.v.len()] };
    out.v.par_chunks_mut(surface.nx).enumerate().for_each(|(j, row)| {
        let j = j as isize;
        for (i, c) in row.iter_mut().enumerate() {
            let i = i as isize;
            let mut best = f64::MIN;
            for &(di, dj, lift) in &kernel {
                let (a, b) = (i + di, j + dj);
                if a < 0 || b < 0 || a >= nx || b >= ny {
                    continue;
                }
                let z = surface.v[(b * nx + a) as usize] - lift;
                if z > best {
                    best = z;
                }
            }
            *c = best;
        }
    });
    out
}

/// Exact Euclidean distance (in grid units) from every cell to the nearest `true` cell
/// (Felzenszwalb & Huttenlocher two-pass lower envelope). Cells far from any are large.
pub fn distance_to(mask: &[bool], nx: usize, ny: usize) -> Vec<f64> {
    const INF: f64 = 1.0e12;
    let mut f: Vec<f64> = mask.iter().map(|&m| if m { 0.0 } else { INF }).collect();
    fn edt1(f: &[f64], out: &mut [f64]) {
        let n = f.len();
        let mut v = vec![0usize; n];
        let mut z = vec![0.0f64; n + 1];
        let mut k = 0usize;
        v[0] = 0;
        z[0] = f64::NEG_INFINITY;
        z[1] = f64::INFINITY;
        for q in 1..n {
            loop {
                let p = v[k];
                let s = ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * q as f64 - 2.0 * p as f64);
                if s <= z[k] && k > 0 {
                    k -= 1;
                    continue;
                }
                if s <= z[k] {
                    // k == 0: replace
                    v[0] = q;
                    z[0] = f64::NEG_INFINITY;
                    z[1] = f64::INFINITY;
                    break;
                }
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f64::INFINITY;
                break;
            }
        }
        k = 0;
        for (q, o) in out.iter_mut().enumerate() {
            while z[k + 1] < q as f64 {
                k += 1;
            }
            let p = v[k];
            *o = (q as f64 - p as f64).powi(2) + f[p];
        }
    }
    // Rows.
    f.par_chunks_mut(nx).for_each(|row| {
        let src = row.to_vec();
        edt1(&src, row);
    });
    // Columns.
    let cols: Vec<Vec<f64>> = (0..nx)
        .into_par_iter()
        .map(|i| {
            let col: Vec<f64> = (0..ny).map(|j| f[j * nx + i]).collect();
            let mut out = vec![0.0; ny];
            edt1(&col, &mut out);
            out
        })
        .collect();
    let mut d = vec![0.0; nx * ny];
    for (i, col) in cols.iter().enumerate() {
        for j in 0..ny {
            d[j * nx + i] = col[j].min(INF).sqrt();
        }
    }
    d
}

/// Surface slope in degrees at every cell of a height grid (central differences).
pub fn slope_deg(g: &Grid) -> Vec<f64> {
    let (nx, ny) = (g.nx, g.ny);
    let mut out = vec![0.0; nx * ny];
    out.par_chunks_mut(nx).enumerate().for_each(|(j, row)| {
        for (i, o) in row.iter_mut().enumerate() {
            let (i0, i1) = (i.saturating_sub(1), (i + 1).min(nx - 1));
            let (j0, j1) = (j.saturating_sub(1), (j + 1).min(ny - 1));
            let dx = (g.at(i1, j) - g.at(i0, j)) / (g.h * (i1 - i0).max(1) as f64);
            let dy = (g.at(i, j1) - g.at(i, j0)) / (g.h * (j1 - j0).max(1) as f64);
            *o = (dx * dx + dy * dy).sqrt().atan().to_degrees();
        }
    });
    out
}

/// Resample a closed polyline to `n` points evenly spaced by length.
pub fn resample_closed(pts: &[[f64; 2]], n: usize) -> Vec<[f64; 2]> {
    let m = pts.len();
    if m < 2 || n < 2 {
        return pts.to_vec();
    }
    let mut cum = vec![0.0];
    for i in 0..m {
        let (a, b) = (pts[i], pts[(i + 1) % m]);
        cum.push(cum[i] + ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt());
    }
    let total = cum[m];
    let mut out = Vec::with_capacity(n);
    let mut seg = 0;
    for k in 0..n {
        let t = total * k as f64 / n as f64;
        while seg + 1 < m && cum[seg + 1] < t {
            seg += 1;
        }
        let (a, b) = (pts[seg], pts[(seg + 1) % m]);
        let l = (cum[seg + 1] - cum[seg]).max(1e-12);
        let u = ((t - cum[seg]) / l).clamp(0.0, 1.0);
        out.push([a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]);
    }
    out
}
