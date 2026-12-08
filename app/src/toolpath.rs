//! Toolpath generation: shared types, the move builder and the dispatch to each operation.

use crate::geom::{self, Grid, Mesh};
use crate::model::*;
use rayon::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MoveKind {
    Rapid,
    Plunge,
    Cut,
    Retract,
    /// A feed move across a hole in the faces an operation is limited to: the path carried from
    /// one edge of the hole to the other as though the hole were not there. Nothing is cut.
    Span,
}

#[derive(Clone, Copy, Debug)]
pub struct Move {
    pub kind: MoveKind,
    pub p: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct DrillHole {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Default)]
pub struct Toolpath {
    pub moves: Vec<Move>,
    pub holes: Vec<DrillHole>,
    pub warnings: Vec<String>,
    pub cut_len: f64,
    pub rapid_len: f64,
    pub seconds: f64,
}

/// Rapid traverse rate used for the time estimate (estimated, mm/min).
pub const RAPID_RATE: f64 = 5000.0;

pub(crate) struct Builder {
    pub moves: Vec<Move>,
    pub safe_z: f64,
    pub stock_top: f64,
    /// How the tool goes down into material: straight, ramping along the path, or on a helix.
    pub entry: EntryKind,
    /// Slope of ramps and helixes (tan of the ramp angle) and the helix radius.
    pub ramp_tan: f64,
    pub helix_r: f64,
    /// Link cuts without lifting where the way is known to be clear. Off for re-machining: what
    /// the previous tool left in the way is not known here.
    pub stay_down: bool,
}

/// May the tool tip be at (x, y, z)? Used to find room for a helix.
pub(crate) type Room<'a> = Option<&'a dyn Fn(f64, f64, f64) -> bool>;

impl Builder {
    pub fn pos(&self) -> Option<[f64; 3]> {
        self.moves.last().map(|m| m.p)
    }
    pub fn push(&mut self, kind: MoveKind, p: [f64; 3]) {
        if let Some(q) = self.pos() {
            if (q[0] - p[0]).abs() < 1e-9 && (q[1] - p[1]).abs() < 1e-9 && (q[2] - p[2]).abs() < 1e-9 {
                return;
            }
        }
        self.moves.push(Move { kind, p });
    }
    /// Go to (x, y) at safe height, rapid down to `approach_z`, then plunge to z.
    pub fn enter(&mut self, x: f64, y: f64, z: f64, approach_z: f64) {
        match self.pos() {
            None => self.push(MoveKind::Rapid, [x, y, self.safe_z]),
            Some(q) => {
                if q[2] < self.safe_z - 1e-9 {
                    self.push(MoveKind::Retract, [q[0], q[1], self.safe_z]);
                }
                self.push(MoveKind::Rapid, [x, y, self.safe_z]);
            }
        }
        if approach_z < self.safe_z && approach_z > z {
            self.push(MoveKind::Rapid, [x, y, approach_z]);
        }
        self.push(MoveKind::Plunge, [x, y, z]);
    }
    pub fn cut(&mut self, x: f64, y: f64, z: f64) {
        self.push(MoveKind::Cut, [x, y, z]);
    }
    pub fn cut3(&mut self, p: [f64; 3]) {
        self.push(MoveKind::Cut, p);
    }
    pub fn finish(&mut self) {
        if let Some(q) = self.pos() {
            if q[2] < self.safe_z - 1e-9 {
                self.push(MoveKind::Retract, [q[0], q[1], self.safe_z]);
            }
        }
    }
    /// Stay down: feed straight to (x, y) at the present height instead of lifting. Only when the
    /// tool is down, not below `z` (where it is going next), and `clear` holds all along the way
    /// (sampled every `ds`). Says whether it did; the caller then goes down to `z` from there.
    pub fn link_down(&mut self, x: f64, y: f64, z: f64, ds: f64, clear: &dyn Fn(f64, f64) -> bool) -> bool {
        let Some(q) = self.pos() else { return false };
        if !self.stay_down || q[2] >= self.safe_z - 1e-9 || q[2] < z - 1e-9 {
            return false;
        }
        let len = (x - q[0]).hypot(y - q[1]);
        let n = (len / ds.max(1e-6)).ceil() as usize;
        if (1..n).any(|k| {
            let t = k as f64 / n as f64;
            !clear(q[0] + (x - q[0]) * t, q[1] + (y - q[1]) * t)
        }) {
            return false;
        }
        self.cut(x, y, q[2]);
        true
    }
    /// Go down from `from` to `z` at the start of `path`; the tool is at `path[0]`, at height
    /// `from`, and ends at `path[0]`, at `z`. Spiral: a helix beside the start point, wherever
    /// `room` allows one. Ramp (and Spiral without room): back and forth along the start of the path.
    pub fn descend(&mut self, path: &[[f64; 2]], from: f64, z: f64, room: Room) {
        use std::f64::consts::{PI, TAU};
        let (x, y) = (path[0][0], path[0][1]);
        if self.entry == EntryKind::Plunge || from - z < 1e-9 || self.ramp_tan <= 0.0 {
            self.push(MoveKind::Plunge, [x, y, z]);
            return;
        }
        if let (EntryKind::Spiral, Some(room)) = (self.entry, room) {
            for scale in [1.0, 0.5] {
                let rho = self.helix_r * scale;
                if rho < 0.05 {
                    break;
                }
                for k in 0..8 {
                    let a = TAU * k as f64 / 8.0;
                    let c = [x + rho * a.cos(), y + rho * a.sin()];
                    if !(0..16).all(|i| {
                        let t = TAU * i as f64 / 16.0;
                        room(c[0] + rho * t.cos(), c[1] + rho * t.sin(), z)
                    }) {
                        continue;
                    }
                    // The helix ends on the start point, which is at angle a + 180 degrees.
                    let turns = (from - z) / (TAU * rho * self.ramp_tan);
                    let n = ((turns * 24.0).ceil() as usize).max(8);
                    for i in 0..=n {
                        let t = i as f64 / n as f64;
                        let th = a + PI - TAU * turns * (1.0 - t);
                        self.cut(c[0] + rho * th.cos(), c[1] + rho * th.sin(), from + (z - from) * t);
                    }
                    return;
                }
            }
        }
        // The start of the path, up to a few tool diameters long.
        let reach = (self.helix_r * 8.0).max(2.0);
        let mut leg: Vec<[f64; 2]> = vec![path[0]];
        let mut len = 0.0;
        for w in path.windows(2) {
            let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            if len + d >= reach {
                let t = (reach - len) / d.max(1e-12);
                leg.push([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t]);
                len = reach;
                break;
            }
            len += d;
            leg.push(w[1]);
        }
        if len < 1e-6 {
            self.push(MoveKind::Plunge, [x, y, z]);
            return;
        }
        let mut zc = from;
        for _ in 0..100_000 {
            for forward in [true, false] {
                let pts: Vec<[f64; 2]> = if forward { leg.clone() } else { leg.iter().rev().cloned().collect() };
                for w in pts.windows(2) {
                    zc = (zc - (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) * self.ramp_tan).max(z);
                    self.cut(w[1][0], w[1][1], zc);
                }
            }
            if zc <= z + 1e-9 {
                break;
            }
        }
    }
    /// Like `enter`, but the last stretch, from the top of the material (`from`) down to `z`,
    /// is a ramp or a helix when the operation asks for one.
    pub fn enter_path(&mut self, path: &[[f64; 2]], z: f64, approach_z: f64, from: f64, room: Room) {
        let from = from.min(approach_z).max(z);
        if self.entry == EntryKind::Plunge || from - z < 1e-9 {
            self.enter(path[0][0], path[0][1], z, approach_z);
            return;
        }
        self.enter(path[0][0], path[0][1], from, approach_z);
        self.descend(path, from, z, room);
    }
    /// Like `hop` to the start of `path` at depth `z`, with the plunge replaced by the entry move.
    pub fn hop_into(&mut self, tip: &Grid, path: &[[f64; 2]], z: f64, extra: f64, max_low_hop: f64, from: f64) {
        let t = [path[0][0], path[0][1], z];
        if self.entry == EntryKind::Plunge {
            self.hop(tip, t, extra, max_low_hop);
            return;
        }
        let room = |x: f64, y: f64, zz: f64| tip.sample(x, y) <= zz + 1e-6;
        let approach = (z + extra).min(self.safe_z);
        let Some(q) = self.pos() else {
            self.enter_path(path, z, approach, from, Some(&room));
            return;
        };
        let len = ((q[0] - t[0]).powi(2) + (q[1] - t[1]).powi(2)).sqrt();
        let n = (len / (tip.h * 0.5)).ceil().max(1.0) as usize;
        let top = (0..=n).map(|k| k as f64 / n as f64).map(|u| tip.sample(q[0] + (t[0] - q[0]) * u, q[1] + (t[1] - q[1]) * u)).fold(f64::MIN, f64::max);
        if q[2] <= z + 1e-9 && len <= tip.h * 3.0 && top <= q[2].min(t[2]) + 0.02 {
            self.cut3(t);
            return;
        }
        // Stay down: across at the present height (the level just cut, when this is the first cut
        // of a new one) wherever the part is not in the way, then down by the entry move.
        if self.link_down(t[0], t[1], z, tip.h * 0.5, &|x, y| tip.sample(x, y) <= q[2] + 0.02) {
            self.descend(path, q[2], z, Some(&room));
            return;
        }
        if len > max_low_hop {
            self.enter_path(path, z, approach, from, Some(&room));
            return;
        }
        let hz = (top + extra).max(q[2].max(t[2]) + 0.5).min(self.safe_z);
        let kind = if hz >= self.stock_top { MoveKind::Rapid } else { MoveKind::Cut };
        self.push(MoveKind::Retract, [q[0], q[1], hz]);
        self.push(kind, [t[0], t[1], hz]);
        let from = from.min(hz).max(z);
        self.push(MoveKind::Plunge, [t[0], t[1], from]);
        self.descend(path, from, z, Some(&room));
    }
    /// Move to `t` over a 3D surface: feed straight across when nothing is in the way, otherwise
    /// lift just over the highest tool position on the way (plus `extra`), cross, and plunge.
    /// Long hops go up to the clearance height.
    pub fn hop(&mut self, tip: &Grid, t: [f64; 3], extra: f64, max_low_hop: f64) {
        let Some(q) = self.pos() else {
            self.enter(t[0], t[1], t[2], (t[2] + extra).min(self.safe_z));
            return;
        };
        let len = ((q[0] - t[0]).powi(2) + (q[1] - t[1]).powi(2)).sqrt();
        let n = (len / (tip.h * 0.5)).ceil().max(1.0) as usize;
        let mut top = f64::MIN;
        for k in 0..=n {
            let u = k as f64 / n as f64;
            top = top.max(tip.sample(q[0] + (t[0] - q[0]) * u, q[1] + (t[1] - q[1]) * u));
        }
        let lo = q[2].min(t[2]);
        if len <= tip.h * 3.0 && top <= lo + 0.02 && q[2] - t[2] <= len + 1e-6 {
            self.cut3(t);
            return;
        }
        // Stay down: across at the present height when the part is not in the way, then down.
        if self.link_down(t[0], t[1], t[2], tip.h * 0.5, &|x, y| tip.sample(x, y) <= q[2] + 0.02) {
            self.push(MoveKind::Plunge, t);
            return;
        }
        if len > max_low_hop {
            self.enter(t[0], t[1], t[2], (t[2] + extra).min(self.safe_z));
            return;
        }
        let hz = (top + extra).max(q[2].max(t[2]) + 0.5).min(self.safe_z);
        let kind = if hz >= self.stock_top { MoveKind::Rapid } else { MoveKind::Cut };
        self.push(MoveKind::Retract, [q[0], q[1], hz]);
        self.push(kind, [t[0], t[1], hz]);
        self.push(MoveKind::Plunge, t);
    }
    /// Follow a 3D polyline, hopping to its start.
    pub fn follow(&mut self, tip: &Grid, pts: &[[f64; 3]], extra: f64, max_low_hop: f64) {
        if pts.is_empty() {
            return;
        }
        self.hop(tip, pts[0], extra, max_low_hop);
        for p in &pts[1..] {
            self.cut3(*p);
        }
    }
}

/// Shared inputs for generation.
pub struct Context<'a> {
    pub job: &'a Job,
    /// Part top-surface height map over the stock (with cells off the part at -inf).
    pub part_map: Option<&'a Grid>,
    /// The part itself, for a finer look at it where that matters (depth from the model).
    pub part_mesh: Option<&'a Mesh>,
}

/// Sampling of the part height map: cells across the longest stock side.
pub const PART_MAP_CELLS: f64 = 450.0;

pub fn part_map(job: &Job, part: &Mesh) -> Grid {
    let s = &job.stock;
    let span = s.size[0].max(s.size[1]);
    let h = (span / PART_MAP_CELLS).max(0.05);
    let pad = 20.0;
    geom::mesh_heightmap(
        part,
        [s.min[0] - pad, s.min[1] - pad],
        [s.min[0] + s.size[0] + pad, s.min[1] + s.size[1] + pad],
        h,
        -1.0e9,
    )
}

/// A finer height map of the part for a tool of radius `r`: as fine as keeps the work of dropping
/// the tool on every cell within reason (the wider the tool, the more cells it covers).
pub fn fine_part_map(job: &Job, part: &Mesh, r: f64) -> Grid {
    let s = &job.stock;
    let span = s.size[0].max(s.size[1]);
    let coarse = (span / PART_MAP_CELLS).max(0.05);
    let h = (span / 1400.0).max(r / 18.0).max(0.05).min(coarse);
    let pad = 20.0;
    geom::mesh_heightmap(part, [s.min[0] - pad, s.min[1] - pad], [s.min[0] + s.size[0] + pad, s.min[1] + s.size[1] + pad], h, -1.0e9)
}

/// Lowest tool-tip heights over the part (never below `floor`), leaving `leave` on the surface.
pub fn tip_grid(map: &Grid, tool: &Tool, leave: f64, floor: f64) -> Grid {
    let mut tip = geom::drop_cutter(map, tool, leave.max(0.0));
    let shift = leave.min(0.0);
    for v in tip.v.iter_mut() {
        *v = (*v + shift).max(floor);
    }
    tip
}

pub fn levels(top: f64, bottom: f64, sd: f64) -> Vec<f64> {
    let mut v = vec![];
    if bottom >= top {
        return v;
    }
    let sd = sd.max(0.01);
    let n = ((top - bottom) / sd - 1e-9).ceil().max(1.0) as usize;
    for k in 1..=n {
        v.push((top - sd * k as f64).max(bottom));
    }
    v
}

pub fn generate(ctx: &Context, op: &Operation) -> Toolpath {
    generate_limited(ctx, op, None, None)
}

/// Where an operation may cut: inside its closed containment regions and, when drive faces are
/// given, where the tool's centre is over those faces (seen from above).
pub struct Limit {
    field: Option<Grid>,
    faces: Option<(Grid, f64)>,
    /// The top of the stock: below it a move between cuts goes through material.
    stock_top: f64,
    /// The cells of `faces` that are in a hole: off the faces, with faces all the way round.
    holes: Vec<bool>,
    /// Avoided areas: the lowest the tool tip may be at each cell (minus infinity where it is free,
    /// plus infinity over avoided curves).
    avoid: Option<Grid>,
}

impl Limit {
    /// The keep-out map of the operation's avoided curves and objects: the tool stays `avoid_xy`
    /// away from them sideways (measured from its edge) and `avoid_z` above the objects.
    fn avoid_map(job: &Job, op: &Operation, tool: &Tool, mesh: Option<&Mesh>) -> Option<Grid> {
        let shapes: Vec<&Shape> = op.avoid.iter().filter_map(|&i| job.regions.get(i)).collect();
        let mesh = mesh.filter(|m| !m.tris.is_empty());
        if shapes.is_empty() && mesh.is_none() {
            return None;
        }
        let reach = tool.radius() + op.avoid_xy.max(0.0);
        let (mut mn, mut mx) = ([job.stock.min[0], job.stock.min[1]], [job.stock.max()[0], job.stock.max()[1]]);
        for s in &shapes {
            let (a, b) = geom::shape_bounds(s);
            for k in 0..2 {
                mn[k] = mn[k].min(a[k]);
                mx[k] = mx[k].max(b[k]);
            }
        }
        if let Some(m) = mesh {
            for v in &m.verts {
                for k in 0..2 {
                    mn[k] = mn[k].min(v[k] as f64);
                    mx[k] = mx[k].max(v[k] as f64);
                }
            }
        }
        for k in 0..2 {
            mn[k] -= reach + 2.0;
            mx[k] += reach + 2.0;
        }
        let h = ((mx[0] - mn[0]).max(mx[1] - mn[1]) / 500.0).max(0.05);
        let mut g = Grid::new(mn, mx, h, f64::NEG_INFINITY);
        if let Some(m) = mesh {
            // The object's top, spread sideways by the reach, plus the clearance above it.
            let top = geom::mesh_heightmap(m, mn, mx, h, f64::NEG_INFINITY);
            let n = (reach / h).ceil() as usize;
            let (nx, ny) = (top.nx, top.ny);
            let mut rows = vec![f64::NEG_INFINITY; nx * ny];
            for j in 0..ny {
                for i in 0..nx {
                    rows[j * nx + i] = (i.saturating_sub(n)..=(i + n).min(nx - 1)).map(|k| top.v[j * nx + k]).fold(f64::NEG_INFINITY, f64::max);
                }
            }
            for j in 0..ny {
                for i in 0..nx {
                    let t = (j.saturating_sub(n)..=(j + n).min(ny - 1)).map(|k| rows[k * nx + i]).fold(f64::NEG_INFINITY, f64::max);
                    if t > f64::NEG_INFINITY {
                        g.v[j * nx + i] = t + op.avoid_z.max(0.0);
                    }
                }
            }
        }
        if !shapes.is_empty() {
            // Curves have no height of their own: the tool crosses them `avoid_z` above the top of
            // the stock (or of the operation, if that starts higher). Zero is right at that top.
            let over = job.stock.top().max(op.top_z) + op.avoid_z.max(0.0);
            let mut near = Grid::new(mn, mx, h, 0.0);
            near.fill_with(|x, y| shapes.iter().map(|s| geom::shape_sdf(s, x, y)).fold(f64::MIN, f64::max));
            for (c, d) in g.v.iter_mut().zip(&near.v) {
                if *d >= -reach {
                    *c = c.max(over);
                }
            }
        }
        Some(g)
    }

    /// The lowest the tool tip may be over an avoided area here (minus infinity where it is free).
    fn avoid_at(&self, x: f64, y: f64) -> f64 {
        let Some(g) = &self.avoid else { return f64::NEG_INFINITY };
        let i = (((x - g.x0) / g.h).round().max(0.0) as usize).min(g.nx - 1);
        let j = (((y - g.y0) / g.h).round().max(0.0) as usize).min(g.ny - 1);
        g.v[j * g.nx + i]
    }

    /// The highest avoided object plus its clearance (rapids must pass above it).
    pub fn avoid_top(&self) -> Option<f64> {
        let top = self.avoid.as_ref()?.v.iter().cloned().filter(|v| v.is_finite()).fold(f64::NEG_INFINITY, f64::max);
        top.is_finite().then_some(top)
    }

    pub fn build(job: &Job, op: &Operation, tool: &Tool, drive: Option<&Mesh>, avoid_mesh: Option<&Mesh>) -> (Option<Limit>, Vec<String>) {
        let mut warnings = vec![];
        let shapes: Vec<&Shape> = op.containment.iter().filter_map(|&i| job.regions.get(i)).collect();
        let closed: Vec<&Shape> = shapes.iter().copied().filter(|s| s.closed()).collect();
        if closed.len() < shapes.len() {
            warnings.push("Open curves can't limit an operation; only closed ones are used".into());
        }
        let field = if closed.is_empty() { None } else { geom::region_field(&closed, 2.0, 900) };
        let faces = drive.filter(|m| !m.tris.is_empty()).map(|m| {
            let g = part_map(job, m);
            let mask: Vec<bool> = g.v.iter().map(|&v| v > -1.0e8).collect();
            let d = geom::distance_to(&mask, g.nx, g.ny);
            // The tool's centre stays over the faces: it stops at their edge instead of going a tool
            // radius past it and dropping down whatever wall is there.
            let reach = g.h * 0.5;
            (Grid { v: d.iter().map(|v| v * g.h).collect(), ..g }, reach)
        });
        let avoid = Limit::avoid_map(job, op, tool, avoid_mesh);
        if field.is_none() && faces.is_none() && avoid.is_none() {
            return (None, warnings);
        }
        // Holes: what is off the faces and cannot be reached from the edge of the map.
        let mut holes = vec![];
        if let Some((g, reach)) = &faces {
            let (nx, ny) = (g.nx, g.ny);
            let mut outside = vec![false; nx * ny];
            let mut stack: Vec<usize> = (0..nx * ny).filter(|&k| (k % nx == 0 || k % nx == nx - 1 || k / nx == 0 || k / nx == ny - 1) && g.v[k] > *reach).collect();
            for &k in &stack {
                outside[k] = true;
            }
            while let Some(k) = stack.pop() {
                let (i, j) = (k % nx, k / nx);
                for (a, b) in [(i.wrapping_sub(1), j), (i + 1, j), (i, j.wrapping_sub(1)), (i, j + 1)] {
                    if a < nx && b < ny && !outside[b * nx + a] && g.v[b * nx + a] > *reach {
                        outside[b * nx + a] = true;
                        stack.push(b * nx + a);
                    }
                }
            }
            holes = (0..nx * ny).map(|k| g.v[k] > *reach && !outside[k]).collect();
            if !holes.iter().any(|&h| h) {
                holes.clear();
            }
        }
        (Some(Limit { field, faces, stock_top: job.stock.top(), holes, avoid }), warnings)
    }

    /// Do the faces the operation is limited to have holes in them?
    pub fn has_holes(&self) -> bool {
        !self.holes.is_empty()
    }

    /// Is the tool over a hole in the faces here, with nothing else against its being there
    /// (inside the containment curves, clear of what is avoided)?
    pub fn over_hole(&self, x: f64, y: f64, z: f64) -> bool {
        let (Some((g, _)), false) = (&self.faces, self.holes.is_empty()) else { return false };
        let i = (((x - g.x0) / g.h).round().max(0.0) as usize).min(g.nx - 1);
        let j = (((y - g.y0) / g.h).round().max(0.0) as usize).min(g.ny - 1);
        if !self.holes[j * g.nx + i] || self.field.as_ref().map(|f| f.sample(x, y) < 0.0).unwrap_or(false) {
            return false;
        }
        match &self.avoid {
            Some(a) => {
                let i = (((x - a.x0) / a.h).round().max(0.0) as usize).min(a.nx - 1);
                let j = (((y - a.y0) / a.h).round().max(0.0) as usize).min(a.ny - 1);
                z >= a.v[j * a.nx + i] - 1e-6
            }
            None => true,
        }
    }

    /// May the tool tip be at this point?
    pub fn allows3(&self, x: f64, y: f64, z: f64) -> bool {
        if let Some(g) = &self.avoid {
            let i = (((x - g.x0) / g.h).round().max(0.0) as usize).min(g.nx - 1);
            let j = (((y - g.y0) / g.h).round().max(0.0) as usize).min(g.ny - 1);
            if z < g.v[j * g.nx + i] - 1e-6 {
                return false;
            }
        }
        self.allows(x, y)
    }

    pub fn allows(&self, x: f64, y: f64) -> bool {
        if let Some(f) = &self.field {
            if f.sample(x, y) < 0.0 {
                return false;
            }
        }
        if let Some((g, reach)) = &self.faces {
            let i = (((x - g.x0) / g.h).round().max(0.0) as usize).min(g.nx - 1);
            let j = (((y - g.y0) / g.h).round().max(0.0) as usize).min(g.ny - 1);
            if g.v[j * g.nx + i] > *reach {
                return false;
            }
        }
        true
    }

    fn step(&self) -> f64 {
        let a = self.field.as_ref().map(|g| g.h).unwrap_or(f64::MAX);
        let b = self.faces.as_ref().map(|(g, _)| g.h).unwrap_or(f64::MAX);
        let c = self.avoid.as_ref().map(|g| g.h).unwrap_or(f64::MAX);
        a.min(b).min(c).clamp(0.05, 1.0)
    }
}

/// Keep only the parts of a path inside the limit: leaving it lifts to the clearance height,
/// coming back moves across up there and plunges.
///
/// Holes in the faces it is limited to are spanned instead: where the path runs off the faces
/// into a hole and comes back onto them, it is kept, as `Span` moves, at the height of a straight
/// line from the one edge to the other (or the path's own height where that is higher, so
/// anything standing in the hole is still cleared). `tip`: the lowest the tool tip may be over the
/// part, for paths that were not made against the part; a span that would go below it is not made.
pub fn clip(moves: &[Move], limit: &Limit, safe_z: f64, tip: Option<&Grid>) -> Vec<Move> {
    let ok = |p: [f64; 3]| p[2] >= safe_z - 1e-6 || limit.allows3(p[0], p[1], p[2]);
    let step = limit.step();
    let mut out: Vec<Move> = vec![];
    let push = |out: &mut Vec<Move>, kind: MoveKind, p: [f64; 3]| {
        if let Some(q) = out.last() {
            if (q.p[0] - p[0]).abs() < 1e-9 && (q.p[1] - p[1]).abs() < 1e-9 && (q.p[2] - p[2]).abs() < 1e-9 {
                return;
            }
        }
        out.push(Move { kind, p });
    };
    let Some(first) = moves.first() else { return out };
    let mut prev_ok = ok(first.p);
    if prev_ok {
        push(&mut out, first.kind, first.p);
    }
    let down = |p: [f64; 3]| p[2] < safe_z - 1e-6;
    // The points of the path over a hole, since it left the faces at the last point of `out`.
    let mut span: Option<Vec<[f64; 3]>> = None;
    // The lift (its place in `out`) that began a stretch left out for an avoided area alone, and
    // the highest that area asks the tool to be along it.
    let mut hop: Option<(usize, f64)> = None;
    for w in moves.windows(2) {
        let (a, b) = (w[0].p, w[1]);
        let len = (a[0] - b.p[0]).hypot(a[1] - b.p[1]);
        let n = (len / step).ceil().max(1.0) as usize;
        let mut last = a;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let p = [a[0] + (b.p[0] - a[0]) * t, a[1] + (b.p[1] - a[1]) * t, a[2] + (b.p[2] - a[2]) * t];
            let now = ok(p);
            if let Some(mut pts) = span.take() {
                if !now && limit.over_hole(p[0], p[1], p[2]) {
                    pts.push(p);
                    span = Some(pts);
                    last = p;
                    continue;
                }
                let from = out.last().map(|m| m.p).unwrap_or(p);
                let bridge = if now && down(p) { span_moves(from, &pts, p, tip) } else { None };
                match bridge {
                    Some(bridge) => {
                        for q in bridge {
                            push(&mut out, MoveKind::Span, q);
                        }
                        prev_ok = true;
                    }
                    // It did not come back onto the faces (or something is in the way): lift
                    // where it left them, as for any other way out.
                    None => push(&mut out, MoveKind::Retract, [from[0], from[1], safe_z]),
                }
            }
            if prev_ok && !now && down(last) && down(p) && limit.over_hole(p[0], p[1], p[2]) {
                push(&mut out, b.kind, last);
                span = Some(vec![p]);
                prev_ok = false;
                last = p;
                continue;
            }
            if prev_ok && !now {
                push(&mut out, b.kind, last);
                push(&mut out, MoveKind::Retract, [last[0], last[1], safe_z]);
                // Kept out by an avoided area only (still inside the regions and faces)? Then the
                // way over it need be no higher than that area asks.
                let lifted = out.len() >= 2 && out[out.len() - 1].kind == MoveKind::Retract && down(out[out.len() - 2].p);
                hop = (lifted && limit.allows(p[0], p[1])).then(|| (out.len() - 1, limit.avoid_at(p[0], p[1])));
            } else if !prev_ok && !now {
                hop = hop.filter(|_| limit.allows(p[0], p[1])).map(|(k, top)| (k, top.max(limit.avoid_at(p[0], p[1]))));
            } else if !prev_ok && now {
                let mut over = safe_z;
                if let (Some((k, top)), true) = (hop, down(p)) {
                    // Straight across from where the tool went up: over the highest avoided thing
                    // on that line and along the path that was left out, never through the stock.
                    let from = out[k].p;
                    let n = ((from[0] - p[0]).hypot(from[1] - p[1]) / step).ceil().max(1.0) as usize;
                    let line = (0..=n).map(|i| i as f64 / n as f64).map(|t| limit.avoid_at(from[0] + (p[0] - from[0]) * t, from[1] + (p[1] - from[1]) * t)).fold(top, f64::max);
                    let h = line.max(limit.stock_top).max(out[k - 1].p[2]).max(p[2]);
                    if h < safe_z - 1e-6 {
                        over = h;
                        out[k].p[2] = h;
                    }
                }
                hop = None;
                push(&mut out, MoveKind::Rapid, [p[0], p[1], over]);
                push(&mut out, MoveKind::Plunge, p);
            }
            prev_ok = now;
            last = p;
        }
        if prev_ok {
            push(&mut out, b.kind, b.p);
        }
    }
    // The path ended over a hole.
    if span.is_some() {
        if let Some(q) = out.last().map(|m| m.p) {
            push(&mut out, MoveKind::Retract, [q[0], q[1], safe_z]);
        }
    }
    // What was cut away leaves the tool visiting places at the clearance height for nothing,
    // outside the limit too.
    tidy_lifts(&out, safe_z)
}

/// The way across a hole: from `from` (on the faces) over `pts` (the path over the hole) to `to`
/// (back on the faces), at the height of the straight line between the two ends, or the path's
/// own height where that is higher. None when the tool would go below `tip` on the way.
fn span_moves(from: [f64; 3], pts: &[[f64; 3]], to: [f64; 3], tip: Option<&Grid>) -> Option<Vec<[f64; 3]>> {
    let mut all = Vec::with_capacity(pts.len() + 2);
    all.push(from);
    all.extend_from_slice(pts);
    all.push(to);
    let mut cum = vec![0.0; all.len()];
    for i in 1..all.len() {
        cum[i] = cum[i - 1] + (all[i][0] - all[i - 1][0]).hypot(all[i][1] - all[i - 1][1]);
    }
    let total = cum[all.len() - 1].max(1e-9);
    for (p, s) in all.iter_mut().zip(&cum) {
        p[2] = p[2].max(from[2] + (to[2] - from[2]) * s / total);
        if tip.map(|g| g.sample(p[0], p[1]) > p[2] + 0.02).unwrap_or(false) {
            return None;
        }
    }
    Some(simplify3(&all, 0.005)[1..].to_vec())
}

/// The part's height map with its holes closed over, and which cells were closed: what the tool
/// spans instead of going down into. A hole is an opening with no surface under it that the part
/// encloses (any size), or a pit, with or without a bottom, narrower than one and a half tool
/// diameters and with higher ground all round it (a drilled hole; a tool that barely fits has no
/// business in it). Each closed cell takes the height of the nearest cell of the hole's rim.
pub fn close_holes(map: &Grid, tool_dia: f64) -> (Grid, Vec<bool>) {
    let (nx, ny) = (map.nx, map.ny);
    let empty = |k: usize| map.v[k] < -1.0e8;
    let around = |k: usize| {
        let (i, j) = (k % nx, k / nx);
        [(i.wrapping_sub(1), j), (i + 1, j), (i, j.wrapping_sub(1)), (i, j + 1)].into_iter().filter(move |&(a, b)| a < nx && b < ny).map(move |(a, b)| b * nx + a)
    };
    // Off the part altogether: empty cells that reach the edge of the map.
    let mut outside = vec![false; nx * ny];
    let mut stack: Vec<usize> = (0..nx * ny).filter(|&k| (k % nx == 0 || k % nx == nx - 1 || k / nx == 0 || k / nx == ny - 1) && empty(k)).collect();
    for &k in &stack {
        outside[k] = true;
    }
    while let Some(k) = stack.pop() {
        for n in around(k) {
            if empty(n) && !outside[n] {
                outside[n] = true;
                stack.push(n);
            }
        }
    }
    let mut hole: Vec<bool> = (0..nx * ny).map(|k| empty(k) && !outside[k]).collect();
    // Pits: what closing the map over with a window of the tool's size fills in, where it is a
    // hollow of its own (not just the corner of a wider floor, which lies level with that floor).
    let n = ((tool_dia * 0.75) / map.h).ceil().max(1.0) as usize;
    let up = dilate(&map.v, nx, ny, n);
    let neg: Vec<f64> = up.iter().map(|v| -v).collect();
    let closed: Vec<f64> = dilate(&neg, nx, ny, n).iter().map(|v| -v).collect();
    let cand: Vec<bool> = (0..nx * ny).map(|k| !outside[k] && !hole[k] && closed[k] - map.v[k] > 0.05).collect();
    let mut seen = vec![false; nx * ny];
    for s in 0..nx * ny {
        if !cand[s] || seen[s] {
            continue;
        }
        let mut cells = vec![s];
        seen[s] = true;
        let mut at = 0;
        let mut low = f64::INFINITY;
        let mut rim = f64::INFINITY;
        while at < cells.len() {
            let k = cells[at];
            at += 1;
            low = low.min(map.v[k]);
            for m in around(k) {
                if cand[m] {
                    if !seen[m] {
                        seen[m] = true;
                        cells.push(m);
                    }
                } else if !hole[m] {
                    rim = rim.min(if outside[m] { f64::NEG_INFINITY } else { map.v[m] });
                }
            }
        }
        if rim > low + 0.05 {
            for k in cells {
                hole[k] = true;
            }
        }
    }
    // Close them over from their rims inwards.
    let mut out = map.clone();
    let mut queue: std::collections::VecDeque<usize> = (0..nx * ny).filter(|&k| !hole[k] && !outside[k] && around(k).any(|m| hole[m])).collect();
    let mut done: Vec<bool> = hole.iter().map(|h| !h).collect();
    while let Some(k) = queue.pop_front() {
        for m in around(k) {
            if !done[m] {
                done[m] = true;
                out.v[m] = out.v[k];
                queue.push_back(m);
            }
        }
    }
    (out, hole)
}

/// A pocket (or inside profile) cut down to the model, shaped by the model: at every level the
/// area is what lies inside the curves and clear of everything in the model that stands above
/// that level, so each floor is cleared right up to its own outline and the passes follow that
/// outline. The levels are the step-downs from the top, with a level exactly on every flat floor.
///
/// `map` is the model's height map. A wall is only known to within a cell of it: the walls on
/// the curves themselves are taken from the curves (exactly), and from any other wall the tool
/// keeps up to a cell too far rather than cut into it.
#[allow(clippy::too_many_arguments)]
fn model_levels(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, step: f64, regions: &[&Shape], map: &Grid, bottom: f64, mesh: Option<&Mesh>, holes: Option<&[bool]>) {
    let Some(curves) = geom::region_field(regions, tool.dia + 4.0, 900) else { return };
    let (nx, ny, h) = (map.nx, map.ny, map.h);
    let top = op.top_z;
    let low = bottom.min(top);
    // The model inside the curves, off their own walls: its height, or nothing.
    let mut inside = vec![false; nx * ny];
    let mut height = vec![0.0f64; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            let k = j * nx + i;
            inside[k] = curves.sample(map.x0 + i as f64 * h, map.y0 + j as f64 * h) > h * 1.5 + curves.h * 0.5;
            height[k] = map.v[k].clamp(low, top);
        }
    }
    if !inside.iter().any(|&v| v) {
        return;
    }
    // Flat floors: heights that many level cells share. Each gets a level of its own.
    let mut seen: std::collections::BTreeMap<i64, usize> = std::collections::BTreeMap::new();
    let mut lowest = top;
    for j in 1..ny.saturating_sub(1) {
        for i in 1..nx - 1 {
            let k = j * nx + i;
            if !inside[k] {
                continue;
            }
            let v = height[k];
            lowest = lowest.min(v);
            if [k - 1, k + 1, k - nx, k + nx].iter().all(|&n| (height[n] - v).abs() < 0.01) {
                *seen.entry((v * 100.0).round() as i64).or_default() += 1;
            }
        }
    }
    let enough = (0.2 * (tool.dia / h).powi(2)).max(30.0) as usize;
    let mut floors: Vec<f64> = vec![];
    let mut group: Option<(i64, i64, usize)> = None;
    let close = |g: Option<(i64, i64, usize)>, floors: &mut Vec<f64>| {
        if let Some((_, hi, n)) = g {
            if n >= enough {
                floors.push(hi as f64 / 100.0);
            }
        }
    };
    for (&key, &n) in &seen {
        group = match group {
            Some((lo, hi, m)) if key - hi <= 2 => Some((lo, key, m + n)),
            g => {
                close(g, &mut floors);
                Some((key, key, n))
            }
        };
    }
    close(group, &mut floors);
    floors.push(lowest);
    floors.retain(|&f| f < top - 0.01 && f >= lowest - 1e-9);
    floors.sort_by(|a, b| b.total_cmp(a));
    floors.dedup_by(|a, b| (*a - *b).abs() < 0.02);
    let mut zs: Vec<f64> = vec![];
    let mut above = top;
    for f in floors {
        zs.extend(levels(above, f, op.step_down));
        above = f;
    }
    let last = zs.len().saturating_sub(1);
    let mut above = top;
    let cut_levels = zs.clone();
    for (lv, z) in zs.into_iter().enumerate() {
        // Everything of the model that stands above this level, and how far each point is from it.
        // With the mesh at hand that is only a first look (at all of the model: what is outside
        // the curves does no harm), and the walls themselves are taken from the mesh.
        let grid_of = |high: &[bool]| -> Grid {
            let v = if high.iter().any(|&v| v) {
                // Distances are to cell centres, which lie up to a cell beyond the wall itself.
                geom::distance_to(high, nx, ny).iter().map(|d| d * h - h).collect()
            } else {
                vec![1.0e9; nx * ny]
            };
            Grid { x0: map.x0, y0: map.y0, h, nx, ny, v }
        };
        let high: Vec<bool> = (0..nx * ny).map(|k| (mesh.is_some() || inside[k]) && height[k] > z + 0.02).collect();
        let wall = grid_of(&high);
        let reach = tool.dia + op.leave_stock.abs() + 6.0 * h + 2.0;
        let pad = tool.dia * 2.0 + op.leave_stock.abs() + op.lead_radius.max(0.0) + 10.0;
        let (lo, hi) = ([curves.x0 - pad, curves.y0 - pad], [curves.x(curves.nx - 1) + pad, curves.y(curves.ny - 1) + pad]);
        let exact = mesh.map(|m| geom::Above::new(m, z + 0.02, lo, hi, reach));
        // Holes closed over in the model are not in the mesh: they stand as the grid has them.
        let closed = holes.filter(|_| mesh.is_some()).map(|hs| (0..nx * ny).map(|k| hs[k] && high[k]).collect::<Vec<bool>>()).filter(|v| v.iter().any(|&c| c)).map(|v| grid_of(&v));
        let mut slice = Operation { top_z: above, depth: above - z, ..op.clone() };
        // Holding tabs belong to the bottom of the cut only.
        if lv != last {
            slice.tab_shape = TabShape::None;
        }
        contour_op(b, tp, tool, &slice, step, regions, Some(&ModelCut { wall: &wall, exact: exact.as_ref(), closed: closed.as_ref(), level: lv }));
        above = z;
    }
    // The levels leave steps on a floor that is not level (sloping, curved, doubly curved): a
    // last pass takes those down onto the model's own surface.
    if matches!(op.kind, OpKind::Pocket | OpKind::SpiralPocket) {
        surface_pass(b, tool, op, step, regions, map, low, &cut_levels);
    }
}

/// The last pass of a pocket cut down to the model: the pocket's rings, riding on the model's
/// surface (the drop-cutter heights of the tool, so nothing is gouged), wherever the level cuts
/// (`zs`) left something above it. Level floors were finished by their own level and are left
/// out, so a pocket with level floors only gets no such pass.
///
/// The tool is taken two cells fatter (as in `follow_model`): beside an upright wall it stays
/// up at the wall's height rather than cut into a wall the grid has a cell out of place. Stock to
/// leave is left on walls and slopes sideways, not on level ground (as on the level floors).
#[allow(clippy::too_many_arguments)]
fn surface_pass(b: &mut Builder, tool: &Tool, op: &Operation, step: f64, regions: &[&Shape], map: &Grid, low: f64, zs: &[f64]) {
    let top = op.top_z;
    let r = tool.radius();
    let leave = op.leave_stock.max(0.0);
    let slack = (map.h * 4.0).min(tool.dia * 0.6);
    let mut tip = geom::drop_cutter(map, &Tool { dia: tool.dia + slack, ..tool.clone() }, leave);
    tip.v.par_iter_mut().for_each(|v| *v = (*v - leave).max(low));
    // Where the surface lies below the level that was cut there (the lowest level not below it).
    let tol = 0.05;
    let need: Vec<bool> = tip
        .v
        .par_iter()
        .map(|&t| {
            if t >= top - tol {
                return false;
            }
            let cut = zs.iter().copied().filter(|&z| z >= t - tol).fold(top, f64::min);
            cut - t > tol
        })
        .collect();
    if !need.iter().any(|&n| n) {
        return;
    }
    let wanted = |p: &[f64; 3]| {
        let i = (((p[0] - map.x0) / map.h).round().max(0.0) as usize).min(map.nx - 1);
        let j = (((p[1] - map.y0) / map.h).round().max(0.0) as usize).min(map.ny - 1);
        need[j * map.nx + i]
    };
    let Some(field) = geom::region_field(regions, r * 2.0 + op.leave_stock + 4.0, 700) else { return };
    let mut rings: Vec<Vec<Vec<[f64; 2]>>> = vec![];
    let mut off = r + op.leave_stock;
    for _ in 0..2000 {
        let l = geom::contours(&field, off);
        if l.is_empty() {
            break;
        }
        rings.push(l);
        off += step;
    }
    // From the middle outwards, as the levels are cut.
    rings.reverse();
    let hop = step * 3.0;
    for mut l in rings.into_iter().flatten() {
        if l.len() < 2 {
            continue;
        }
        if !op.climb {
            l.reverse();
        }
        // The ring on the surface, point by point.
        let n = l.len();
        let mut pts: Vec<[f64; 3]> = vec![];
        for i in 0..n {
            let (a, c) = (l[i], l[(i + 1) % n]);
            let m = ((a[0] - c[0]).hypot(a[1] - c[1]) / (tip.h * 0.5)).ceil().max(1.0) as usize;
            for k in 0..m {
                let t = k as f64 / m as f64;
                let (x, y) = (a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t);
                pts.push([x, y, tip.sample(x, y).min(top)]);
            }
        }
        pts.push(pts[0]);
        // The stretches of it that have something to cut.
        let mut runs: Vec<Vec<[f64; 3]>> = vec![];
        let mut cur: Vec<[f64; 3]> = vec![];
        for p in &pts {
            if wanted(p) {
                cur.push(*p);
            } else {
                if cur.len() > 1 {
                    runs.push(std::mem::take(&mut cur));
                }
                cur.clear();
            }
        }
        if cur.len() > 1 {
            runs.push(cur);
        }
        // A stretch that crosses the ring's seam is one stretch.
        if runs.len() > 1 && wanted(&pts[0]) && runs[0][0] == pts[0] && runs[runs.len() - 1].last() == Some(&pts[0]) {
            let first = runs.remove(0);
            runs.last_mut().unwrap().extend(first.into_iter().skip(1));
        }
        for run in runs {
            let len: f64 = run.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
            // Not for a speck.
            if len < tool.dia * 0.25 {
                continue;
            }
            b.follow(&tip, &simplify3(&run, 0.005), 2.0, hop);
        }
    }
}

/// Cutting moves that ride on a hole closed over in the model (`holes`: the closed cells of
/// `map`) become `Span` moves; a move that is only partly over a hole is cut in pieces.
fn mark_spans(moves: &[Move], map: &Grid, holes: &[bool]) -> Vec<Move> {
    let over = |p: [f64; 3]| {
        let i = (((p[0] - map.x0) / map.h).round().max(0.0) as usize).min(map.nx - 1);
        let j = (((p[1] - map.y0) / map.h).round().max(0.0) as usize).min(map.ny - 1);
        holes[j * map.nx + i] && p[2] <= map.v[j * map.nx + i] + 0.05
    };
    let mut out: Vec<Move> = Vec::with_capacity(moves.len());
    for (i, m) in moves.iter().enumerate() {
        if i == 0 || m.kind != MoveKind::Cut {
            out.push(*m);
            continue;
        }
        let a = moves[i - 1].p;
        let len = (m.p[0] - a[0]).hypot(m.p[1] - a[1]);
        let n = (len / (map.h * 0.5).max(0.02)).ceil().max(1.0) as usize;
        let at = |k: usize| {
            let t = k as f64 / n as f64;
            [a[0] + (m.p[0] - a[0]) * t, a[1] + (m.p[1] - a[1]) * t, a[2] + (m.p[2] - a[2]) * t]
        };
        // Each short step is a span when its middle is over a hole; steps of one kind are joined.
        let mid = |k: usize| {
            let (p, q) = (at(k), at(k + 1));
            over([(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5, (p[2] + q[2]) * 0.5])
        };
        let mut k = 0;
        while k < n {
            let span = mid(k);
            let mut e = k + 1;
            while e < n && mid(e) == span {
                e += 1;
            }
            out.push(Move { kind: if span { MoveKind::Span } else { MoveKind::Cut }, p: if e == n { m.p } else { at(e) } });
            k = e;
        }
    }
    out
}

/// Take a 2½ axis path down to the part instead of to a set depth. The path was made in levels
/// (`zs`, below `top`) right down to the bottom of the stock. Every cutting move is held up at the
/// part's surface. A stretch of a level that has nothing left to cut (the level before already
/// reached the surface all along it) is left out, so each area is cut down to its own surface and
/// no further. Moves over cells of `spanned` (holes closed over) that ride on the closed surface
/// become `Span` moves.
///
/// The part is only known on a grid, so an upright wall is only known to within a cell or two.
/// `tip_s` is the lowest the tip of a slightly thinner tool may be and `tip_g` that of a slightly
/// fatter one: where they differ there is a wall about a tool radius away, and it cannot be told
/// whether the tool just touches it or is a little into it. `near` says where the tool is
/// beside the curves it is cutting to. There it is taken to touch (that wall is the one being
/// cut, and the tool stays at its level instead of climbing it); where the path goes on over a
/// step, it rises to the step's height a little early. Everywhere else a wall is a step in the
/// part and the tool keeps clear of it.
#[allow(clippy::too_many_arguments)]
fn follow_model(moves: &[Move], tip_s: &Grid, tip_g: &Grid, near: &dyn Fn(f64, f64) -> bool, spanned: Option<&[bool]>, zs: &[f64], top: f64, safe_z: f64) -> Vec<Move> {
    let tip = tip_s;
    let air = |m: &Move| matches!(m.kind, MoveKind::Rapid | MoveKind::Retract);
    // The level a height belongs to (how many levels lie above it), and the level before's height.
    let level = |z: f64| zs.iter().filter(|&&l| l > z + 1e-6).count();
    let before = |z: f64| match level(z) {
        0 => top,
        k => zs[k - 1],
    };
    let step = (tip.h * 0.5).max(0.02);
    let samples = |a: [f64; 3], b: [f64; 3]| -> Vec<[f64; 3]> {
        let n = ((a[0] - b[0]).hypot(a[1] - b[1]) / step).ceil().max(1.0) as usize;
        (1..=n).map(|k| k as f64 / n as f64).map(|t| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]).collect()
    };
    let over_hole = |p: [f64; 3]| {
        spanned.map(|s| {
            let i = (((p[0] - tip.x0) / tip.h).round().max(0.0) as usize).min(tip.nx - 1);
            let j = (((p[1] - tip.y0) / tip.h).round().max(0.0) as usize).min(tip.ny - 1);
            s[j * tip.nx + i]
        }).unwrap_or(false)
    };
    // The part under a point where nothing is known of the path around it.
    let at = |x: f64, y: f64| -> f64 {
        let s = tip_s.sample(x, y);
        if near(x, y) {
            s
        } else {
            tip_g.sample(x, y).max(s)
        }
    };
    // Every cutting move in short steps: the point, the thin and the fat tool's height there,
    // whether it is beside the curves, and which unbroken run of cutting it is in.
    struct Smp {
        p: [f64; 3],
        s: f64,
        g: f64,
        near: bool,
        run: usize,
    }
    let mut smp: Vec<Smp> = vec![];
    let mut first = vec![0usize; moves.len() + 1];
    let mut run = 0usize;
    for i in 1..moves.len() {
        first[i] = smp.len();
        if air(&moves[i]) {
            run += 1;
            continue;
        }
        for p in samples(moves[i - 1].p, moves[i].p) {
            let s = tip_s.sample(p[0], p[1]);
            smp.push(Smp { p, s, g: tip_g.sample(p[0], p[1]).max(s), near: near(p[0], p[1]), run });
        }
    }
    first[moves.len()] = smp.len();
    // The height the tool is held at.
    let reach = tip.h * 6.0;
    let surface: Vec<f64> = (0..smp.len())
        .map(|k| {
            let q = &smp[k];
            if q.g - q.s < 1e-3 || !q.near {
                return q.g;
            }
            // Beside the curve the tool is taken to touch the wall, not to be into it: it stays
            // at the thin tool's height. But where the path goes on over a step, it is up at the
            // step's height from a little before the thin tool gets there.
            let mut lift = q.s;
            for dir in [-1isize, 1] {
                let (mut j, mut d) = (k, 0.0);
                loop {
                    let n = j as isize + dir;
                    if n < 0 || n as usize >= smp.len() || smp[n as usize].run != q.run {
                        break;
                    }
                    let n = n as usize;
                    d += (smp[n].p[0] - smp[j].p[0]).hypot(smp[n].p[1] - smp[j].p[1]);
                    if d > reach {
                        break;
                    }
                    lift = lift.max(smp[n].s);
                    j = n;
                }
            }
            lift.min(q.g)
        })
        .collect();
    // Stretches: cutting moves that follow one another on one level. Does each cut anything new?
    let mut stretch = vec![usize::MAX; moves.len()];
    let mut fresh: Vec<bool> = vec![];
    for i in 1..moves.len() {
        if air(&moves[i]) {
            continue;
        }
        let (a, b) = (moves[i - 1].p, moves[i].p);
        let lv = level(a[2].min(b[2]));
        let same = stretch[i - 1] != usize::MAX && !air(&moves[i - 1]) && level(moves[i - 2].p[2].min(a[2])) == lv;
        let id = if same {
            stretch[i - 1]
        } else {
            fresh.push(false);
            fresh.len() - 1
        };
        stretch[i] = id;
        if !fresh[id] {
            fresh[id] = (first[i]..first[i + 1]).any(|k| smp[k].p[2] < safe_z - 1e-6 && surface[k] < before(smp[k].p[2]) - 1e-3);
        }
    }
    let mut out: Vec<Move> = vec![];
    let push = |out: &mut Vec<Move>, kind: MoveKind, p: [f64; 3]| {
        if out.last().map(|q| (q.p[0] - p[0]).abs() < 1e-9 && (q.p[1] - p[1]).abs() < 1e-9 && (q.p[2] - p[2]).abs() < 1e-9).unwrap_or(false) {
            return;
        }
        out.push(Move { kind, p });
    };
    let held = |p: [f64; 3], surface: f64| if p[2] >= safe_z - 1e-6 { p } else { [p[0], p[1], p[2].max(surface)] };
    let apart = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).abs() > 1e-6 || (a[1] - b[1]).abs() > 1e-6 || (a[2] - b[2]).abs() > 1e-6;
    let Some(start) = moves.first() else { return out };
    push(&mut out, start.kind, start.p);
    for i in 1..moves.len() {
        let (a, b) = (moves[i - 1].p, moves[i]);
        let cur = out.last().map(|m| m.p).unwrap_or(a);
        // Where this move starts: the end of the cut before it, or a point come to through the air.
        let from = held(a, if i >= 2 && !air(&moves[i - 1]) && first[i] > first[i - 1] { surface[first[i] - 1] } else { at(a[0], a[1]) });
        if air(&b) {
            // The tool is not where this move starts (what came before was left out): go by the top.
            if apart(cur, from) {
                if cur[2] < safe_z - 1e-6 {
                    push(&mut out, MoveKind::Retract, [cur[0], cur[1], safe_z]);
                }
                push(&mut out, MoveKind::Rapid, [b.p[0], b.p[1], safe_z]);
            }
            push(&mut out, b.kind, held(b.p, at(b.p[0], b.p[1])));
            continue;
        }
        if !fresh[stretch[i]] {
            continue;
        }
        if apart(cur, from) {
            if cur[2] < safe_z - 1e-6 {
                push(&mut out, MoveKind::Retract, [cur[0], cur[1], safe_z]);
            }
            push(&mut out, MoveKind::Rapid, [from[0], from[1], safe_z]);
            push(&mut out, MoveKind::Plunge, from);
        }
        let mut last = a;
        for k in first[i]..first[i + 1] {
            let p = smp[k].p;
            let q = held(p, surface[k]);
            let mid = [(last[0] + p[0]) * 0.5, (last[1] + p[1]) * 0.5, 0.0];
            let kind = if q[2] > p[2] + 1e-6 && over_hole(mid) && over_hole(p) { MoveKind::Span } else { b.kind };
            push(&mut out, kind, q);
            last = p;
        }
    }
    // Straight runs of one kind as single moves.
    let mut slim: Vec<Move> = Vec::with_capacity(out.len() / 4 + 4);
    let mut i = 0;
    while i < out.len() {
        let mut j = i + 1;
        while j < out.len() && out[j].kind == out[i].kind && !air(&out[i]) {
            j += 1;
        }
        if j - i < 2 || i == 0 {
            slim.extend_from_slice(&out[i..j]);
        } else {
            let mut run = vec![out[i - 1].p];
            run.extend(out[i..j].iter().map(|m| m.p));
            slim.extend(simplify3(&run, 0.003)[1..].iter().map(|&p| Move { kind: out[i].kind, p }));
        }
        i = j;
    }
    tidy_lifts(&slim, safe_z)
}

/// Take out visits to the clearance height that lead nowhere: go straight from above the end of
/// one cut to above the next, start above the first cut and end above the last.
fn tidy_lifts(out: &[Move], safe_z: f64) -> Vec<Move> {
    let up = |m: &Move| m.p[2] >= safe_z - 1e-6;
    let mut tidy: Vec<Move> = Vec::with_capacity(out.len());
    let mut i = 0;
    while i < out.len() {
        if !up(&out[i]) {
            tidy.push(out[i]);
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < out.len() && up(&out[j + 1]) {
            j += 1;
        }
        if i > 0 {
            tidy.push(out[i]);
        }
        if j + 1 < out.len() && (j > i || i == 0) {
            tidy.push(out[j]);
        }
        i = j + 1;
    }
    tidy
}

/// The largest value within `n` cells of each cell (a square window), for a row-by-row grid.
fn dilate(v: &[f64], nx: usize, ny: usize, n: usize) -> Vec<f64> {
    let mut rows = vec![f64::NEG_INFINITY; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            rows[j * nx + i] = (i.saturating_sub(n)..=(i + n).min(nx - 1)).map(|k| v[j * nx + k]).fold(f64::NEG_INFINITY, f64::max);
        }
    }
    let mut out = vec![f64::NEG_INFINITY; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            out[j * nx + i] = (j.saturating_sub(n)..=(j + n).min(ny - 1)).map(|k| rows[k * nx + i]).fold(f64::NEG_INFINITY, f64::max);
        }
    }
    out
}

/// Let the tool travel just above what has been machined so far.
///
/// `paths` are the toolpaths in machining order. A stock height map (as in the simulation) is cut
/// move by move; whenever the tool goes from one cut to the next (lift to the clearance height,
/// cross, come down), that link is rewritten against the stock as it is at that moment, so it
/// counts the earlier operations and the earlier levels of the same operation:
///  * nothing on the way reaches up to the tool (it crosses a pocket or feature that is already
///    deeper than where it is cutting): no lift, straight across;
///  * otherwise: the highest stock or part surface anywhere under the tool on the way, plus the
///    job's clearance.
/// Operations with avoid areas (`skip`), the first and last move of every operation, and anything
/// off the stock keep the full clearance height.
pub fn lower_links(job: &Job, part: Option<&Grid>, paths: &mut [(usize, Toolpath)], skip: &dyn Fn(usize) -> bool) {
    if !job.stock_aware {
        return;
    }
    let mut stock = crate::sim::ZMap::with_quality(job, crate::sim::Quality::Standard);
    for (i, tp) in paths.iter_mut() {
        let (Some(op), true) = (job.ops.get(*i), tp.moves.len() > 1) else { continue };
        let Some(tool) = job.tools.get(op.tool) else { continue };
        if !skip(*i) && op.avoid.is_empty() {
            relink(job, tool, tp, &mut stock, part);
            stats(tp, op);
        } else {
            for w in tp.moves.windows(2) {
                if matches!(w[1].kind, MoveKind::Cut | MoveKind::Plunge | MoveKind::Span) {
                    stock.sweep(tool, w[0].p, w[1].p);
                }
            }
        }
    }
}

/// The highest stock the tool (radius `r`) could meet on the way from `a` to `b`, seen from above.
/// Everything under the tool counts. A safety `margin` beyond its radius counts too, but only
/// beside the way itself, not around its two ends: at the start the tool is already standing
/// there, right against whatever wall it has just cut, and the end is where the operation was
/// going to come down anyway. Off the stock nothing is known about what is there: infinitely high.
fn stock_max(s: &crate::sim::ZMap, a: [f64; 3], b: [f64; 3], r: f64, margin: f64) -> f64 {
    let reach = r + margin;
    let (xl, xh) = (s.x0 - s.h * 0.5, s.x0 + (s.nx as f64 - 0.5) * s.h);
    let (yl, yh) = (s.y0 - s.h * 0.5, s.y0 + (s.ny as f64 - 0.5) * s.h);
    for p in [a, b] {
        if p[0] < xl - 1e-9 || p[0] > xh + 1e-9 || p[1] < yl - 1e-9 || p[1] > yh + 1e-9 {
            return f64::INFINITY;
        }
    }
    let cell = |v: f64, o: f64, n: usize| (((v - o) / s.h).round().max(0.0) as usize).min(n - 1);
    let (i0, i1) = (cell(a[0].min(b[0]) - reach, s.x0, s.nx), cell(a[0].max(b[0]) + reach, s.x0, s.nx));
    let (j0, j1) = (cell(a[1].min(b[1]) - reach, s.y0, s.ny), cell(a[1].max(b[1]) + reach, s.y0, s.ny));
    let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
    let e2 = ex * ex + ey * ey;
    let mut top = f64::NEG_INFINITY;
    for j in j0..=j1 {
        let y = s.y0 + j as f64 * s.h;
        for i in i0..=i1 {
            let x = s.x0 + i as f64 * s.h;
            let t = if e2 > 0.0 { (((x - a[0]) * ex + (y - a[1]) * ey) / e2).clamp(0.0, 1.0) } else { 0.0 };
            let (dx, dy) = (a[0] + ex * t - x, a[1] + ey * t - y);
            let d2 = dx * dx + dy * dy;
            if d2 <= r * r || (d2 <= reach * reach && t > 0.0 && t < 1.0) {
                top = top.max(s.z[j * s.nx + i] as f64);
            }
        }
    }
    top
}

fn relink(job: &Job, tool: &Tool, tp: &mut Toolpath, stock: &mut crate::sim::ZMap, part: Option<&Grid>) {
    let m = std::mem::take(&mut tp.moves);
    let safe = m[0].p[2];
    // Beyond the tool's radius: a cell of the stock map and a little more, for what the map cannot show.
    let (r, margin) = (tool.radius(), stock.h + 0.25);
    // The lowest this operation cuts. Stock that is already below that is a pocket or feature the
    // operation has nothing to do with: it can cross it without lifting.
    let bottom = m.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Cut | MoveKind::Plunge)).map(|w| w[1].p[2]).fold(f64::INFINITY, f64::min);
    let part_high = part.map(|g| (g, dilate(&g.v, g.nx, g.ny, ((tool.radius() + 2.0 * g.h + 0.5) / g.h).ceil() as usize)));
    // The highest part surface under the tool on the way from a to b.
    let part_max = |a: [f64; 3], b: [f64; 3]| -> f64 {
        let Some((g, high)) = &part_high else { return f64::NEG_INFINITY };
        let n = ((a[0] - b[0]).hypot(a[1] - b[1]) / (g.h * 0.5)).ceil().max(1.0) as usize;
        let mut top = f64::NEG_INFINITY;
        for k in 0..=n {
            let t = k as f64 / n as f64;
            let (pi, pj) = (((a[0] + (b[0] - a[0]) * t - g.x0) / g.h).round(), ((a[1] + (b[1] - a[1]) * t - g.y0) / g.h).round());
            if pi >= 0.0 && pj >= 0.0 && pi < g.nx as f64 && pj < g.ny as f64 {
                top = top.max(high[pj as usize * g.nx + pi as usize]);
            }
        }
        top
    };
    let air = |mv: &Move| matches!(mv.kind, MoveKind::Rapid | MoveKind::Retract);
    let same_xy = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9;
    let clearance = job.clearance.max(0.0);
    let mut out: Vec<Move> = Vec::with_capacity(m.len());
    let push = |out: &mut Vec<Move>, kind: MoveKind, p: [f64; 3]| {
        if out.last().map(|q| same_xy(q.p, p) && (q.p[2] - p[2]).abs() < 1e-9).unwrap_or(false) {
            return;
        }
        out.push(Move { kind, p });
    };
    let mut i = 0;
    while i < m.len() {
        if i == 0 || !air(&m[i]) {
            // A cutting move: it takes its material off the stock.
            if let Some(q) = out.last() {
                stock.sweep(tool, q.p, m[i].p);
            }
            out.push(m[i]);
            i += 1;
            continue;
        }
        // A run of moves through the air, from the end of one cut (p0) to above the next (q).
        let mut j = i;
        while j < m.len() && air(&m[j]) {
            j += 1;
        }
        let (p0, q) = (m[i - 1].p, m[j - 1].p);
        // Only the usual link is rewritten: straight up to the clearance height, across, down.
        let plain = j < m.len()
            && m[i..j].iter().all(|mv| same_xy(mv.p, p0) || same_xy(mv.p, q))
            && (m[i..j].iter().map(|mv| mv.p[2]).fold(f64::MIN, f64::max) - safe).abs() < 1e-6;
        let mut hz = safe;
        if plain {
            // The tool is at least this high at both ends of the link.
            let base = p0[2].max(m[j].p[2]);
            let high = stock_max(stock, p0, q, r, margin).max(part_max(p0, q));
            hz = if high <= bottom - 0.01 { base } else { (high + clearance).max(base) }.min(safe);
        }
        if hz >= safe - 1e-6 {
            out.extend_from_slice(&m[i..j]);
        } else {
            push(&mut out, MoveKind::Retract, [p0[0], p0[1], hz]);
            push(&mut out, MoveKind::Rapid, [q[0], q[1], hz]);
            // Come down quickly to just above what is left here (or the operation's own approach height).
            let here = stock_max(stock, q, q, r, margin).max(part_max(q, q)) + 1.0;
            let near = if q[2] < safe - 1e-6 { q[2].min(here) } else { here }.max(m[j].p[2]);
            if near < hz - 1e-6 {
                push(&mut out, MoveKind::Rapid, [q[0], q[1], near]);
            }
        }
        i = j;
    }
    tp.moves = out;
}
/// The features in the order the operation asks for. A feature's place is the middle of its bounds.
fn sort_features(regions: Vec<&Shape>, sort: FeatureSort) -> Vec<&Shape> {
    if sort == FeatureSort::AsPicked || regions.len() < 2 {
        return regions;
    }
    let at: Vec<[f64; 2]> = regions
        .iter()
        .map(|s| {
            let (a, b) = geom::shape_bounds(s);
            [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
        })
        .collect();
    let n = at.len();
    let mid = [at.iter().map(|p| p[0]).sum::<f64>() / n as f64, at.iter().map(|p| p[1]).sum::<f64>() / n as f64];
    let mut idx: Vec<usize> = (0..n).collect();
    if sort == FeatureSort::Shortest {
        // Nearest neighbour, starting at the lower left.
        let mut left: Vec<usize> = idx.clone();
        let first = (0..n).min_by(|&a, &b| (at[a][0] + at[a][1]).total_cmp(&(at[b][0] + at[b][1]))).unwrap_or(0);
        left.retain(|&k| k != first);
        idx = vec![first];
        while !left.is_empty() {
            let q = at[*idx.last().unwrap()];
            let (pos, _) = left.iter().enumerate().min_by(|a, b| (at[*a.1][0] - q[0]).hypot(at[*a.1][1] - q[1]).total_cmp(&(at[*b.1][0] - q[0]).hypot(at[*b.1][1] - q[1]))).unwrap();
            idx.push(left.remove(pos));
        }
        // Then untangle it: turn stretches of the route around while that makes it shorter (2-opt).
        let d = |a: usize, b: usize| (at[a][0] - at[b][0]).hypot(at[a][1] - at[b][1]);
        let mut improved = true;
        let mut rounds = 0;
        while improved && rounds < 50 {
            improved = false;
            rounds += 1;
            for i in 1..n {
                for j in i + 1..n {
                    // Reversing idx[i..=j] changes the hop into i and the hop out of j.
                    let before = d(idx[i - 1], idx[i]) + if j + 1 < n { d(idx[j], idx[j + 1]) } else { 0.0 };
                    let after = d(idx[i - 1], idx[j]) + if j + 1 < n { d(idx[i], idx[j + 1]) } else { 0.0 };
                    if after < before - 1e-9 {
                        idx[i..=j].reverse();
                        improved = true;
                    }
                }
            }
        }
    } else {
        // A main key and a second one to order features that tie on the first.
        let key = |k: usize| -> (f64, f64) {
            let [x, y] = at[k];
            let round = |v: f64| (v * 1e4).round() / 1e4;
            let (a, b) = match sort {
                FeatureSort::LowerLeft => (x + y, x),
                FeatureSort::UpperRight => (-(x + y), -x),
                FeatureSort::LowerRight => (y - x, -x),
                FeatureSort::UpperLeft => (x - y, x),
                FeatureSort::CenterOut => ((x - mid[0]).hypot(y - mid[1]), (y - mid[1]).atan2(x - mid[0])),
                FeatureSort::OutsideIn => (-(x - mid[0]).hypot(y - mid[1]), (y - mid[1]).atan2(x - mid[0])),
                FeatureSort::LeftToRight => (x, y),
                FeatureSort::RightToLeft => (-x, y),
                FeatureSort::TopToBottom => (-y, x),
                FeatureSort::BottomToTop => (y, x),
                FeatureSort::AsPicked | FeatureSort::Shortest => (0.0, 0.0),
            };
            (round(a), round(b))
        };
        idx.sort_by(|&a, &b| key(a).0.total_cmp(&key(b).0).then(key(a).1.total_cmp(&key(b).1)));
    }
    idx.into_iter().map(|k| regions[k]).collect()
}

/// Work down to a surface-following path in depth levels: the path is repeated, each time held
/// one step lower, and from the second level on only where it still has further down to go.
fn in_levels(moves: &[Move], top: f64, step: f64, safe_z: f64) -> Vec<Move> {
    let cutting = |m: &Move| matches!(m.kind, MoveKind::Cut | MoveKind::Plunge);
    let low = moves.iter().filter(|m| cutting(m)).map(|m| m.p[2]).fold(f64::INFINITY, f64::min);
    if !low.is_finite() || low >= top - 1e-9 {
        return moves.to_vec();
    }
    let zs = levels(top, low, step);
    if zs.len() < 2 {
        return moves.to_vec();
    }
    let mut out: Vec<Move> = vec![];
    let push = |out: &mut Vec<Move>, kind: MoveKind, p: [f64; 3]| {
        if out.last().map(|q| (q.p[0] - p[0]).abs() < 1e-9 && (q.p[1] - p[1]).abs() < 1e-9 && (q.p[2] - p[2]).abs() < 1e-9).unwrap_or(false) {
            return;
        }
        out.push(Move { kind, p });
    };
    for (k, &level) in zs.iter().enumerate() {
        let above = if k == 0 { f64::INFINITY } else { zs[k - 1] };
        let mut down = false;
        for w in moves.windows(2) {
            let (a, c) = (w[0], w[1]);
            // Worth cutting at this level: a cutting move that goes below the level before.
            if !cutting(&c) || a.p[2].min(c.p[2]) >= above - 1e-6 {
                down = false;
                continue;
            }
            let from = [a.p[0], a.p[1], a.p[2].max(level)];
            if !down {
                if let Some(q) = out.last().copied() {
                    if q.p[2] < safe_z - 1e-9 {
                        push(&mut out, MoveKind::Retract, [q.p[0], q.p[1], safe_z]);
                    }
                }
                push(&mut out, MoveKind::Rapid, [from[0], from[1], safe_z]);
                push(&mut out, MoveKind::Plunge, from);
                down = true;
            }
            push(&mut out, c.kind, [c.p[0], c.p[1], c.p[2].max(level)]);
        }
        if let Some(q) = out.last().copied() {
            if q.p[2] < safe_z - 1e-9 {
                push(&mut out, MoveKind::Retract, [q.p[0], q.p[1], safe_z]);
            }
        }
    }
    out
}

/// Generate one operation, limited to its containment regions and (optionally) drive faces.
pub fn generate_limited(ctx: &Context, op: &Operation, drive: Option<&Mesh>, avoid: Option<&Mesh>) -> Toolpath {
    let job = ctx.job;
    let mut tp = Toolpath::default();
    let Some(tool) = job.tools.get(op.tool) else {
        tp.warnings.push("No tool selected".into());
        return tp;
    };
    let (mut limit, notes) = Limit::build(job, op, tool, drive, avoid);
    tp.warnings.extend(notes);
    // Holes in the faces it is limited to are only spanned when the operation says so.
    if !op.span_holes {
        if let Some(l) = limit.as_mut() {
            l.holes.clear();
        }
    }
    // Depth from the model: the path is made right down to the bottom of the stock, then held up
    // at the part's surface (below).
    let follow = op.use_model && op.kind.can_use_model();
    // The model to go down to: the part, or without one the surfaces the operation is limited to.
    let faces = drive.filter(|m| !m.tris.is_empty());
    let has_model = ctx.part_map.is_some() || ctx.part_mesh.is_some() || faces.is_some();
    let mut own = op.clone();
    // Spiral pocketing is pocketing with the spiral option.
    if own.kind == OpKind::Pocket && own.spiral {
        own.kind = OpKind::SpiralPocket;
    }
    if follow && has_model {
        own.depth = (op.top_z - job.stock.min[2]).max(0.0);
    } else if follow {
        tp.warnings.push("\"Use model\" has no model to go down to: pick the part in the Job tab, or boundary surfaces for this operation. The depth that is set is used.".into());
    }
    let follow = follow && has_model;
    let op = &own;
    // Moves between cuts go over everything that is avoided.
    let safe_z = (job.stock.top().max(op.top_z) + job.clearance).max(limit.as_ref().and_then(|l| l.avoid_top()).unwrap_or(f64::MIN));
    // Profiling ramps along the whole profile itself; the builder only does its spiral.
    let entry = match (op.kind, op.entry) {
        (k, _) if !k.uses_entry() => EntryKind::Plunge,
        (OpKind::Profile, EntryKind::Ramp) => EntryKind::Plunge,
        (_, e) => e,
    };
    let mut b = Builder {
        moves: vec![],
        safe_z,
        stock_top: job.stock.top(),
        entry,
        ramp_tan: op.ramp_angle.clamp(0.5, 45.0).to_radians().tan(),
        helix_r: tool.radius() * 0.9,
        stay_down: !op.kind.uses_ref_tool(),
    };
    let step = (tool.dia * op.stepover_pct / 100.0).max(0.01);
    let regions: Vec<&Shape> = op.regions.iter().filter_map(|&i| job.regions.get(i)).collect();
    let regions = if op.kind.uses_sort() { sort_features(regions, op.sort) } else { regions };
    if op.kind.uses_regions() && regions.is_empty() {
        tp.warnings.push("Pick at least one region".into());
        return tp;
    }
    let ref_tool = job.tools.get(op.ref_tool);
    if op.kind.uses_ref_tool() {
        match ref_tool {
            Some(rt) if rt.dia > tool.dia + 1e-6 => {}
            _ => tp.warnings.push("Pick a previous tool that is larger than this one".into()),
        }
    }
    // Was the path made against the part model (so it clears the part wherever it goes)?
    let mut on_part = false;
    // Depth from the model: a finer look at the model than the one the 3 axis operations share
    // (upright walls and the steps between floors are placed to within a cell), with its holes
    // closed over where they are to be spanned.
    let model_mesh = ctx.part_mesh.or(if ctx.part_map.is_none() { faces } else { None });
    let model: Option<(Grid, Option<Vec<bool>>)> = follow.then(|| {
        let fine = model_mesh.map(|m| fine_part_map(job, m, tool.radius()));
        let map = match (fine, ctx.part_map) {
            (Some(f), _) => f,
            (None, Some(m)) => m.clone(),
            (None, None) => unreachable!("use model without a model"),
        };
        if op.span_holes {
            let (closed, holes) = close_holes(&map, tool.dia);
            (closed, holes.iter().any(|&h| h).then_some(holes))
        } else {
            (map, None)
        }
    });
    // Pockets and inside profiles take their shape from the model too: at every level the area
    // is bounded by the model's own walls (see `model_levels`).
    let shaped = match (&model, op.kind) {
        (Some(_), OpKind::Pocket | OpKind::SpiralPocket) => true,
        (Some(_), OpKind::Profile) => op.side == Side::Inside,
        _ => false,
    };
    match op.kind {
        OpKind::Profile | OpKind::Pocket | OpKind::SpiralPocket if shaped => {
            let (map, spanned) = model.as_ref().unwrap();
            let bottom = job.stock.min[2];
            if op.order == CutOrder::DepthFirst && regions.len() > 1 {
                for r in &regions {
                    model_levels(&mut b, &mut tp, tool, op, step, &[*r], map, bottom, model_mesh, spanned.as_deref());
                }
            } else {
                model_levels(&mut b, &mut tp, tool, op, step, &regions, map, bottom, model_mesh, spanned.as_deref());
            }
            tp.warnings.dedup();
            if let Some(holes) = spanned {
                b.moves = mark_spans(&b.moves, map, holes);
            }
        }
        OpKind::Facing => facing(&mut b, job, tool, op, step),
        // Depth first: every curve is machined to full depth on its own, one after the other.
        OpKind::Profile | OpKind::Pocket | OpKind::SpiralPocket if op.order == CutOrder::DepthFirst && regions.len() > 1 => {
            for r in &regions {
                contour_op(&mut b, &mut tp, tool, op, step, &[*r], None);
            }
            tp.warnings.dedup();
        }
        // Level first for operations that work feature by feature: one depth level at a time,
        // each as an operation of its own that is a single level deep.
        OpKind::Slot | OpKind::Saw | OpKind::HolePocket if op.order == CutOrder::LevelFirst && regions.len() > 1 => {
            let mut above = op.top_z;
            for z in levels(op.top_z, op.top_z - op.depth, op.step_down) {
                let slice = Operation { top_z: above, depth: above - z, ..op.clone() };
                crate::ops2d::generate(&mut b, &mut tp, tool, ref_tool, &slice, step, &regions);
                above = z;
            }
            tp.warnings.dedup();
        }
        OpKind::Profile | OpKind::Engrave | OpKind::Pocket | OpKind::SpiralPocket => contour_op(&mut b, &mut tp, tool, op, step, &regions, None),
        OpKind::ReMachine2D
        | OpKind::Chamfer
        | OpKind::VCarve
        | OpKind::Slot
        | OpKind::TSlot
        | OpKind::Saw
        | OpKind::Drill
        | OpKind::Tap
        | OpKind::HoleProfile
        | OpKind::HolePocket
        | OpKind::ThreadMill => crate::ops2d::generate(&mut b, &mut tp, tool, ref_tool, op, step, &regions),
        _ => match ctx.part_map {
            None => tp.warnings.push("Load a part model first".into()),
            Some(map) => {
                let tip = tip_grid(map, tool, op.leave_stock, op.depth);
                match op.kind {
                    OpKind::HRough | OpKind::HReRough => {
                        let rtip = if op.kind == OpKind::HReRough { ref_tool.map(|rt| tip_grid(map, rt, op.leave_stock, op.depth)) } else { None };
                        if op.offset_pattern {
                            crate::ops3d::rough_offset(&mut b, job, op, step, &tip, rtip.as_ref());
                        } else {
                            rough(&mut b, job, op, step, &tip, rtip.as_ref());
                        }
                    }
                    OpKind::ParallelFinish => parallel(&mut b, job, op, step, &tip, map),
                    _ => crate::ops3d::generate(&mut b, &mut tp, job, map, tool, ref_tool, op, step, &tip, &regions),
                }
                on_part = true;
            }
        },
    }
    b.finish();
    tp.moves = b.moves;
    if shaped {
        tp.holes.clear();
        on_part = true;
        if !tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Cut | MoveKind::Plunge)) {
            tp.warnings.push("The model leaves nothing to cut below the top Z here".into());
        }
    } else if let Some((map, spanned)) = &model {
        let r = tool.radius();
        // A tool two cells thinner and one two cells fatter (see `follow_model`).
        let slack = (map.h * 4.0).min(tool.dia * 0.6);
        let sized = |d: f64| tip_grid(map, &Tool { dia: d.max(0.02), ..tool.clone() }, 0.0, job.stock.min[2]);
        let (tip_s, tip_g) = (sized(tool.dia - slack), sized(tool.dia + slack));
        // Beside the curves it cuts to: the tool's centre within a tool radius (and what it leaves) of them.
        let curves = geom::region_field(&regions, tool.dia + 4.0, 900);
        let beside = r + op.leave_stock.max(0.0) + map.h * 3.0;
        let near = |x: f64, y: f64| curves.as_ref().map(|f| f.sample(x, y).abs() <= beside + f.h * 0.5).unwrap_or(false);
        let zs = levels(op.top_z, op.top_z - op.depth, op.step_down);
        tp.moves = follow_model(&tp.moves, &tip_s, &tip_g, &near, spanned.as_deref(), &zs, op.top_z, safe_z);
        tp.holes.clear();
        on_part = true;
        if !tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Cut | MoveKind::Plunge)) {
            tp.warnings.push("The model leaves nothing to cut below the top Z here".into());
        }
    }
    if op.multi_pass && op.kind.can_multi_pass() {
        tp.moves = in_levels(&tp.moves, op.top_z, op.step_down, safe_z);
    }
    if let Some(limit) = limit {
        // Spanning a hole in the faces must not run the tool into something standing in the hole.
        let guard = match ctx.part_map {
            Some(map) if !on_part && limit.has_holes() => Some(tip_grid(map, tool, 0.0, -1.0e9)),
            _ => None,
        };
        tp.moves = clip(&tp.moves, &limit, safe_z, guard.as_ref());
        let bottom = op.top_z - op.depth;
        tp.holes.retain(|h| limit.allows3(h.x, h.y, bottom));
        if !tp.moves.iter().any(|m| matches!(m.kind, MoveKind::Cut | MoveKind::Plunge)) {
            tp.warnings.push("Nothing to cut inside the limits".into());
        }
    }
    // Every operation starts and ends at its clearance height, whatever was clipped away, so the
    // tool is always lifted before it travels to the next operation.
    if let Some(f) = tp.moves.first().copied() {
        if f.p[2] < safe_z - 1e-9 {
            tp.moves.insert(0, Move { kind: MoveKind::Rapid, p: [f.p[0], f.p[1], safe_z] });
        }
    }
    if let Some(l) = tp.moves.last().copied() {
        if l.p[2] < safe_z - 1e-9 {
            tp.moves.push(Move { kind: MoveKind::Retract, p: [l.p[0], l.p[1], safe_z] });
        }
    }
    stats(&mut tp, op);
    tp
}

fn stats(tp: &mut Toolpath, op: &Operation) {
    let mut cut = 0.0;
    let mut rapid = 0.0;
    let mut secs = 0.0;
    for w in tp.moves.windows(2) {
        let (a, b) = (w[0].p, w[1].p);
        let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        match w[1].kind {
            MoveKind::Rapid | MoveKind::Retract => {
                rapid += d;
                secs += d / RAPID_RATE * 60.0;
            }
            MoveKind::Plunge => {
                cut += d;
                secs += d / op.plunge_feed.max(1.0) * 60.0;
            }
            MoveKind::Cut | MoveKind::Span => {
                cut += d;
                secs += d / op.feed.max(1.0) * 60.0;
            }
        }
    }
    tp.cut_len = cut;
    tp.rapid_len = rapid;
    tp.seconds = secs + op.dwell * tp.holes.len() as f64;
}

fn facing(b: &mut Builder, job: &Job, tool: &Tool, op: &Operation, step: f64) {
    let s = &job.stock;
    let r = tool.radius();
    let (x0, x1) = (s.min[0] - r * 0.5, s.min[0] + s.size[0] + r * 0.5);
    let (y0, y1) = (s.min[1] - r * 0.25, s.min[1] + s.size[1] + r * 0.25);
    let start_x = x0 - r - 1.0;
    let end_x = x1 + r + 1.0;
    let top = op.top_z;
    let n = ((y1 - y0) / step).ceil().max(1.0) as usize;
    let mut pts: Vec<[f64; 2]> = vec![];
    for k in 0..=n {
        let y = (y0 + k as f64 * step).min(y1);
        let (a, c) = if k % 2 == 0 { (start_x, end_x) } else { (end_x, start_x) };
        pts.push([a, y]);
        pts.push([c, y]);
    }
    for (li, z) in levels(top, top - op.depth, op.step_down).into_iter().enumerate() {
        if li == 0 {
            b.enter(pts[0][0], pts[0][1], z, top + 1.0);
        } else {
            // Stay down: every row ends off the stock, so the tool steps down where it stands and
            // goes back the way it came.
            pts.reverse();
            b.push(MoveKind::Plunge, [pts[0][0], pts[0][1], z]);
        }
        for p in &pts[1..] {
            b.cut(p[0], p[1], z);
        }
    }
}

/// Field values negated (to contour the outside of regions).
pub(crate) fn negated(g: &Grid) -> Grid {
    Grid { x0: g.x0, y0: g.y0, h: g.h, nx: g.nx, ny: g.ny, v: g.v.iter().map(|v| -v).collect() }
}

/// Loops for an offset `off` from the region outlines on one side, in climb direction.
pub(crate) fn side_loops(field: &Grid, side: Side, off: f64) -> Vec<Vec<[f64; 2]>> {
    match side {
        Side::Outside => geom::contours(&negated(field), off),
        Side::Inside => geom::contours(field, off),
        Side::On => geom::contours(field, 0.0),
    }
}

// ------------------------------------------------------------------------------- holding tabs

/// Arc length from the start of `path` to each of its points.
fn cumulative(path: &[[f64; 2]]) -> Vec<f64> {
    let mut cum = vec![0.0; path.len()];
    for k in 1..path.len() {
        cum[k] = cum[k - 1] + ((path[k][0] - path[k - 1][0]).powi(2) + (path[k][1] - path[k - 1][1]).powi(2)).sqrt();
    }
    cum
}

/// A closed path (ending on its first point) started instead at arc length `s` along it.
fn rotate_closed(path: &[[f64; 2]], s: f64) -> Vec<[f64; 2]> {
    let cum = cumulative(path);
    let m = path.len() - 1;
    if s <= 1e-9 || s >= cum[m] - 1e-9 {
        return path.to_vec();
    }
    let k = (0..m).find(|&k| cum[k + 1] > s).unwrap_or(m - 1);
    let t = if cum[k + 1] - cum[k] > 1e-12 { (s - cum[k]) / (cum[k + 1] - cum[k]) } else { 0.0 };
    let p = [path[k][0] + (path[k + 1][0] - path[k][0]) * t, path[k][1] + (path[k + 1][1] - path[k][1]) * t];
    let mut out = vec![p];
    out.extend_from_slice(&path[k + 1..m]);
    out.extend_from_slice(&path[..=k]);
    out.push(p);
    out
}

// ------------------------------------------------------------------------------- spiral pocket

/// The point of the closed loop `a` closest to `p`, and its segment. Looks at a spread of
/// segments all round the loop, then at every one near the best of those and near `hint`.
fn nearest_on_loop(a: &[[f64; 2]], p: [f64; 2], hint: usize) -> ([f64; 2], usize) {
    let n = a.len();
    let seg = |k: usize| -> ([f64; 2], f64) {
        let (s, e) = (a[k % n], a[(k + 1) % n]);
        let (dx, dy) = (e[0] - s[0], e[1] - s[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 { (((p[0] - s[0]) * dx + (p[1] - s[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        let q = [s[0] + dx * t, s[1] + dy * t];
        (q, (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2))
    };
    let stride = (n / 96).max(1);
    let mut best = (a[hint % n], f64::INFINITY, hint % n);
    for k in (0..n).step_by(stride) {
        let (q, d) = seg(k);
        if d < best.1 {
            best = (q, d, k);
        }
    }
    let w = stride + 8;
    for c in [best.2, hint % n] {
        for i in 0..=2 * w {
            let k = (c + i + n * (w / n + 1) - w) % n;
            let (q, d) = seg(k);
            if d < best.1 {
                best = (q, d, k);
            }
        }
    }
    (best.0, best.2)
}

/// One turn of a spiral pocket, from the closed ring `a` out to the ring `b` around it: every
/// point of `b`, pulled back towards the nearest point of `a` by how much of the turn is still to
/// come. It starts on `a` beside `b`'s first point and ends on that point, a full stepover
/// further out, without ever stepping sideways. None when `ok` turns down part of the way.
fn spiral_turn(a: &[[f64; 2]], b: &[[f64; 2]], ds: f64, ok: &dyn Fn(f64, f64) -> bool) -> Option<Vec<[f64; 2]>> {
    if a.len() < 3 || b.len() < 3 {
        return None;
    }
    let mut closed = b.to_vec();
    closed.push(b[0]);
    let cum = cumulative(&closed);
    let total = cum[cum.len() - 1];
    if total < 1e-9 {
        return None;
    }
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(closed.len());
    let mut hint = 0;
    for (i, p) in closed.iter().enumerate() {
        let w = cum[i] / total;
        let (q, k) = nearest_on_loop(a, *p, hint);
        hint = k;
        let x = [q[0] + (p[0] - q[0]) * w, q[1] + (p[1] - q[1]) * w];
        let from = out.last().copied().unwrap_or(x);
        let n = ((x[0] - from[0]).hypot(x[1] - from[1]) / ds.max(1e-6)).ceil().max(1.0) as usize;
        for j in 1..=n {
            let t = j as f64 / n as f64;
            if !ok(from[0] + (x[0] - from[0]) * t, from[1] + (x[1] - from[1]) * t) {
                return None;
            }
        }
        out.push(x);
    }
    Some(out)
}

/// The spirals of a pocket. `levels` are the pocket's offset rings, innermost level first.
/// Wherever one ring lies around exactly one ring of the level before, the two can be joined by
/// a spiral turn; a run of rings joined like that is a chain, cut as one path by `spiral_route`.
/// Rings that cannot be joined (a pocket that splits into lobes, the far side of an island) start
/// a chain of their own. Chains come out in cutting order: those that start further in first.
/// Each is the level it starts at and its rings, innermost first.
pub(crate) fn spiral_chains(levels: &[Vec<Vec<[f64; 2]>>], step: f64, ds: f64, ok: &dyn Fn(f64, f64) -> bool) -> Vec<(usize, Vec<Vec<[f64; 2]>>)> {
    let dist = |l: &[[f64; 2]], p: [f64; 2]| -> f64 {
        (0..l.len())
            .map(|k| {
                let (s, e) = (l[k], l[(k + 1) % l.len()]);
                let (dx, dy) = (e[0] - s[0], e[1] - s[1]);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 0.0 { (((p[0] - s[0]) * dx + (p[1] - s[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                (s[0] + dx * t - p[0]).hypot(s[1] + dy * t - p[1])
            })
            .fold(f64::INFINITY, f64::min)
    };
    // Each chain's rings, the last of them turned to start where its turn ends.
    let mut chains: Vec<(Vec<Vec<[f64; 2]>>, Vec<[f64; 2]>, usize)> = vec![];
    // The chain each loop of the level before ended up in.
    let mut inner: Vec<usize> = vec![];
    for (i, loops) in levels.iter().enumerate() {
        // The loops of the level before that each loop lies around: the nearest one that runs the
        // same way round (a loop round an island runs the other way).
        let mut kids: Vec<Vec<usize>> = vec![vec![]; loops.len()];
        if i > 0 {
            for (c, kid) in levels[i - 1].iter().enumerate() {
                if kid.len() < 3 {
                    continue;
                }
                let way = geom::signed_area(kid) >= 0.0;
                let near = loops
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.len() >= 3 && (geom::signed_area(l) >= 0.0) == way)
                    .map(|(j, l)| (j, dist(l, kid[0])))
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                if let Some((j, d)) = near {
                    if d <= step * 1.5 + ds {
                        kids[j].push(c);
                    }
                }
            }
        }
        let mut now = Vec::with_capacity(loops.len());
        for (j, l) in loops.iter().enumerate() {
            let mut joined = None;
            if kids[j].len() == 1 && l.len() >= 3 {
                let c = inner[kids[j][0]];
                let mut ring = l.clone();
                ring.rotate_left(nearest_vertex(l, chains[c].1[0]));
                if spiral_turn(&chains[c].1, &ring, ds, ok).is_some() {
                    chains[c].0.push(l.clone());
                    chains[c].1 = ring;
                    joined = Some(c);
                }
            }
            now.push(joined.unwrap_or_else(|| {
                chains.push((vec![l.clone()], l.clone(), i));
                chains.len() - 1
            }));
        }
        inner = now;
    }
    chains.into_iter().map(|c| (c.2, c.0)).filter(|c| c.1[0].len() > 1).collect()
}

pub(crate) fn nearest_vertex(l: &[[f64; 2]], s: [f64; 2]) -> usize {
    (0..l.len()).min_by(|&a, &b| (l[a][0] - s[0]).hypot(l[a][1] - s[1]).total_cmp(&(l[b][0] - s[0]).hypot(l[b][1] - s[1]))).unwrap_or(0)
}

/// The path that cuts one chain of `spiral_chains`: once round its innermost ring, a spiral turn
/// out to each ring after it, and once round the last. It starts on the first ring at the point
/// nearest `near` (where the tool is), when that is given.
pub(crate) fn spiral_route(rings: &[Vec<[f64; 2]>], near: Option<[f64; 2]>, ds: f64, ok: &dyn Fn(f64, f64) -> bool) -> Vec<[f64; 2]> {
    // Plenty of points on every ring, so a turn drifts outwards evenly all the way round.
    let rings: Vec<Vec<[f64; 2]>> = rings.iter().map(|l| if l.len() >= 3 { subdivide(l, ds * 4.0) } else { l.clone() }).collect();
    let mut last = rings[0].clone();
    if let Some(s) = near {
        last.rotate_left(nearest_vertex(&rings[0], s));
    }
    let mut route = last.clone();
    route.push(last[0]);
    let mut turned = false;
    for l in &rings[1..] {
        let mut ring = l.clone();
        ring.rotate_left(nearest_vertex(l, last[0]));
        match spiral_turn(&last, &ring, ds, ok) {
            Some(turn) => {
                route.extend(turn);
                turned = true;
            }
            // Started somewhere else, the turn does not fit after all: round the ring it is on,
            // and step across to the next.
            None => {
                if turned {
                    route.extend_from_slice(&last[1..]);
                    route.push(last[0]);
                }
                route.push(ring[0]);
                turned = true;
            }
        }
        last = ring;
    }
    if turned {
        route.extend_from_slice(&last[1..]);
        route.push(last[0]);
    }
    route
}

// ------------------------------------------------------------------------------- morphing spiral

/// A closed loop with points added so none are further apart than `ds` (its own points stay).
fn subdivide(l: &[[f64; 2]], ds: f64) -> Vec<[f64; 2]> {
    let n = l.len();
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        let (a, b) = (l[i], l[(i + 1) % n]);
        let k = ((b[0] - a[0]).hypot(b[1] - a[1]) / ds.max(1e-6)).ceil().max(1.0) as usize;
        for j in 0..k {
            let t = j as f64 / k as f64;
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    out
}

/// Calls `f(i, j)` for every node of the grid inside a closed loop.
fn nodes_inside(g: &Grid, l: &[[f64; 2]], mut f: impl FnMut(usize, usize)) {
    let (lo, hi) = l.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    if !lo.is_finite() || g.nx == 0 || g.ny == 0 {
        return;
    }
    let j0 = ((lo - g.y0) / g.h).ceil().max(0.0) as usize;
    let j1 = ((hi - g.y0) / g.h).floor().min(g.ny as f64 - 1.0);
    if j1 < j0 as f64 {
        return;
    }
    let mut xs: Vec<f64> = vec![];
    for j in j0..=j1 as usize {
        let y = g.y(j);
        xs.clear();
        for i in 0..l.len() {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            if (a[1] > y) != (b[1] > y) {
                xs.push(a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]));
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.chunks_exact(2) {
            let i0 = ((pair[0] - g.x0) / g.h).ceil().max(0.0) as usize;
            let i1 = ((pair[1] - g.x0) / g.h).floor().min(g.nx as f64 - 1.0);
            if i1 < i0 as f64 {
                continue;
            }
            for i in i0..=i1 as usize {
                f(i, j);
            }
        }
    }
}

/// Is `p` inside the closed loop?
fn inside_loop(p: [f64; 2], l: &[[f64; 2]]) -> bool {
    let mut c = false;
    for i in 0..l.len() {
        let (a, b) = (l[i], l[(i + 1) % l.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) {
            c = !c;
        }
    }
    c
}

/// How far the points of one loop are from another loop, at most.
fn reach(from: &[[f64; 2]], to: &[[f64; 2]]) -> f64 {
    let mut hint = 0;
    let mut worst: f64 = 0.0;
    for p in from {
        let (q, k) = nearest_on_loop(to, *p, hint);
        hint = k;
        worst = worst.max((q[0] - p[0]).hypot(q[1] - p[1]));
    }
    worst
}

/// What a spiral, or a lobe of one, starts from.
enum Core {
    /// A middle point.
    Point([f64; 2]),
    /// A loop thin enough to be cleared by going round it once.
    Ring(Vec<[f64; 2]>),
    /// Further in, the pocket is in separate lobes (their outlines, at this height).
    Split(Vec<Vec<[f64; 2]>>, f64),
}

/// What a turn of a spiral leaves from.
enum Inner {
    Point([f64; 2]),
    Loops(Vec<Vec<[f64; 2]>>),
}

/// A "hill" over the pockets whose level lines the turns of a spiral follow: heights above `base`
/// of a grid, zero at the wall and rising inwards.
struct Hill<'a> {
    g: &'a Grid,
    base: f64,
    /// Smooth, with round level lines about its tops (else: the depth inside the wall, whose
    /// level lines are the wall's offsets and whose tops are ridges).
    round: bool,
    step: f64,
    far: f64,
    ds: f64,
    climb: bool,
}

impl Hill<'_> {
    /// A level line made ready to follow: points close together, going the cutting way round.
    fn dress(&self, l: &[[f64; 2]]) -> Vec<[f64; 2]> {
        let mut v = subdivide(l, self.ds);
        if !self.climb {
            v.reverse();
        }
        v
    }

    /// The level lines at a height that lie inside the loop `within`. None when one of them goes
    /// round an island.
    fn loops(&self, c: f64, within: &[[f64; 2]]) -> Option<Vec<Vec<[f64; 2]>>> {
        let mut out = vec![];
        for l in geom::contours(self.g, self.base + c) {
            let n = l.len();
            if n < 3 || [0, n / 3, 2 * n / 3].iter().filter(|&&k| inside_loop(l[k], within)).count() < 2 {
                continue;
            }
            if geom::signed_area(&l) <= 0.0 {
                return None;
            }
            out.push(l);
        }
        Some(out)
    }

    /// The spiral inside the level line `cur` (at `height`): the paths of lobes that are finished
    /// on their own, and the path that ends at the start of `cur`, having turned onto it.
    fn branch(&self, cur: Vec<[f64; 2]>, mut height: f64, depth: usize) -> Option<(Vec<Vec<[f64; 2]>>, Vec<[f64; 2]>)> {
        if depth > 8 {
            return None;
        }
        let mut peak: Option<(f64, [f64; 2])> = None;
        nodes_inside(self.g, &cur, |i, j| {
            let v = self.g.v[j * self.g.nx + i] - self.base;
            if peak.map(|p| v > p.0).unwrap_or(true) {
                peak = Some((v, [self.g.x(i), self.g.y(j)]));
            }
        });
        // Too small to hold a node of the grid, or nothing higher inside: just the line itself.
        let Some((top, centre)) = peak.filter(|p| p.0 > height) else { return Some((vec![], vec![cur[0]])) };
        let eps = top.abs().max(1e-9);
        let mut lines: Vec<Vec<[f64; 2]>> = vec![cur];
        // From the outside inwards: each next line as far in as a stepover allows.
        let core = loop {
            let cur = lines.last().unwrap();
            let (near, away) = cur.iter().map(|p| (p[0] - centre[0]).hypot(p[1] - centre[1])).fold((f64::INFINITY, 0.0f64), |(a, b), d| (a.min(d), b.max(d)));
            if away <= self.step {
                break Core::Point(centre);
            }
            // Nothing inside this line is further from it than half a stepover: once round clears it.
            let thin = if self.round { lines.len() > 1 && near <= self.step * 0.5 } else { top - height <= self.step * 0.5 };
            if thin {
                break Core::Ring(lines.pop().unwrap());
            }
            if lines.len() > 600 {
                return None;
            }
            // Not right up to the top, where the level line is a speck or a sliver.
            let ceil = if self.round { height + (top - height) * 0.985 } else { top - self.step * 0.35 };
            let (mut lo, mut hi) = (height, ceil);
            let mut best: Option<Vec<[f64; 2]>> = None;
            let mut many = false;
            if hi > lo + eps * 1e-9 {
                for _ in 0..16 {
                    let mid = (lo + hi) * 0.5;
                    let found = self.loops(mid, cur)?;
                    let line = if found.len() == 1 { Some(self.dress(&found[0])) } else { None };
                    match line {
                        Some(l) if reach(cur, &l) <= self.far && reach(&l, cur) <= self.step => {
                            lo = mid;
                            best = Some(l);
                        }
                        _ => {
                            hi = mid;
                            many = found.len() > 1;
                        }
                    }
                }
            }
            match best {
                Some(mut l) if lo > height + eps * 1e-6 && l.len() >= 6 => {
                    height = lo;
                    let k = nearest_vertex(&l, cur[0]);
                    l.rotate_left(k);
                    lines.push(l);
                }
                // Just above this line the pocket parts into lobes.
                _ if many => {
                    let kids = self.loops(hi, cur)?;
                    if kids.len() < 2 {
                        return None;
                    }
                    break Core::Split(kids, hi);
                }
                // No room for another line: the one we are on is the middle.
                _ => break Core::Ring(lines.pop().unwrap()),
            }
        };
        let closed = |l: &[[f64; 2]]| {
            let mut v = l.to_vec();
            v.push(l[0]);
            v
        };
        let mut routes: Vec<Vec<[f64; 2]>> = vec![];
        let mut tail: Vec<[f64; 2]>;
        let mut inner = match core {
            Core::Point(c) => {
                tail = vec![c];
                Inner::Point(c)
            }
            Core::Ring(l) => {
                tail = if lines.is_empty() { vec![l[0]] } else { closed(&l) };
                Inner::Loops(vec![l])
            }
            Core::Split(mut kids, at) => {
                // Each lobe is spiralled out on its own, the small ones first. The one nearest to
                // where the spiral carries on outwards comes last, and the path goes on from it.
                let anchor = lines.last().unwrap()[0];
                let gap = |l: &Vec<[f64; 2]>| {
                    let q = l[nearest_vertex(l, anchor)];
                    (q[0] - anchor[0]).hypot(q[1] - anchor[1])
                };
                kids.sort_by(|a, b| geom::signed_area(a).total_cmp(&geom::signed_area(b)));
                let last = (0..kids.len()).min_by(|&a, &b| gap(&kids[a]).total_cmp(&gap(&kids[b]))).unwrap_or(0);
                let carry = kids.remove(last);
                kids.push(carry);
                tail = vec![];
                let mut loops = vec![];
                for i in 0..kids.len() {
                    let mut k = self.dress(&kids[i]);
                    let toward = if i + 1 < kids.len() { kids[i + 1][0] } else { anchor };
                    let s = nearest_vertex(&k, toward);
                    k.rotate_left(s);
                    let (done, path) = self.branch(k.clone(), at, depth + 1)?;
                    routes.extend(done);
                    if i + 1 < kids.len() {
                        routes.push(path);
                    } else {
                        tail = path;
                    }
                    loops.push(k);
                }
                Inner::Loops(loops)
            }
        };
        // From the middle outwards: each turn slides from one line to the next over one lap.
        for outer in lines.into_iter().rev() {
            let lap = closed(&outer);
            let cum = cumulative(&lap);
            let total = cum[cum.len() - 1].max(1e-9);
            let mut hints = vec![0usize; if let Inner::Loops(ls) = &inner { ls.len() } else { 0 }];
            // The tool is already where the lap starts (the end of the turn before).
            for (i, p) in lap.iter().enumerate().skip(1) {
                let f = cum[i] / total;
                let q = match &inner {
                    Inner::Point(c) => *c,
                    Inner::Loops(ls) => {
                        let mut best = (f64::INFINITY, *p);
                        for (l, hint) in ls.iter().zip(hints.iter_mut()) {
                            let (q, k) = nearest_on_loop(l, *p, *hint);
                            *hint = k;
                            let d = (q[0] - p[0]).hypot(q[1] - p[1]);
                            if d < best.0 {
                                best = (d, q);
                            }
                        }
                        best.1
                    }
                };
                tail.push([q[0] + (p[0] - q[0]) * f, q[1] + (p[1] - q[1]) * f]);
            }
            inner = Inner::Loops(vec![outer]);
        }
        Some((routes, tail))
    }

    /// The whole spiral of the pocket with this wall: out from the middle (of each lobe), then
    /// once round the wall.
    fn spiral(&self, wall: &[[f64; 2]], ok: &dyn Fn(f64, f64) -> bool) -> Option<Vec<Vec<[f64; 2]>>> {
        let (mut routes, mut tail) = self.branch(wall.to_vec(), 0.0, 0)?;
        tail.extend_from_slice(&wall[1..]);
        tail.push(wall[0]);
        routes.push(tail);
        for r in routes.iter_mut() {
            r.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9);
        }
        routes.retain(|r| r.len() >= 2);
        if routes.iter().flatten().any(|p| !ok(p[0], p[1])) {
            return None;
        }
        Some(routes)
    }
}

/// The smooth hill over the pockets of `field` (where it is above `off`): zero at the wall,
/// highest in the middle: the solution of Poisson's equation, as in Bieterman and Sandstrom's
/// curvilinear spiral. Near a top its level lines are round; near the wall they take its shape.
fn smooth_hill(field: &Grid, off: f64) -> Option<Grid> {
    // The hill is smooth: a coarser grid than the outlines' is plenty.
    let span = ((field.nx - 1).max(field.ny - 1)) as f64 * field.h;
    let h = field.h.max(span / 220.0);
    let mut u = Grid::new([field.x0, field.y0], [field.x0 + (field.nx - 1) as f64 * field.h, field.y0 + (field.ny - 1) as f64 * field.h], h, 0.0);
    let (nx, ny) = (u.nx, u.ny);
    let d: Vec<f64> = (0..nx * ny).map(|k| field.sample(u.x(k % nx), u.y(k / nx)) - off).collect();
    let inside: Vec<usize> = (0..nx * ny).filter(|&k| d[k] > 0.0 && k % nx > 0 && k % nx < nx - 1 && k / nx > 0 && k / nx < ny - 1).collect();
    if inside.is_empty() {
        return None;
    }
    // Distance from each inside node to its four neighbours, or to the wall where that is nearer
    // (west, east, south, north), so the hill meets the wall where the wall really is.
    let arm = |k: usize, n: usize| -> (f32, bool) {
        if d[n] > 0.0 {
            (h as f32, true)
        } else {
            ((h * (d[k] / (d[k] - d[n])).clamp(0.05, 1.0)) as f32, false)
        }
    };
    let arms: Vec<[(f32, bool); 4]> = inside.iter().map(|&k| [arm(k, k - 1), arm(k, k + 1), arm(k, k - nx), arm(k, k + nx)]).collect();
    let omega = 2.0 / (1.0 + (std::f64::consts::PI / nx.max(ny) as f64).sin());
    for it in 0..(8 * nx.max(ny)).max(200) {
        let mut change: f64 = 0.0;
        let mut top: f64 = 0.0;
        for (&k, a) in inside.iter().zip(&arms) {
            let val = |n: usize, (len, live): (f32, bool)| if live { u.v[n] / len as f64 } else { 0.0 };
            let (aw, ae, as_, an) = (a[0].0 as f64, a[1].0 as f64, a[2].0 as f64, a[3].0 as f64);
            let num = 2.0 / (aw + ae) * (val(k - 1, a[0]) + val(k + 1, a[1])) + 2.0 / (as_ + an) * (val(k - nx, a[2]) + val(k + nx, a[3])) + 1.0;
            let new = num / (2.0 / (aw * ae) + 2.0 / (as_ * an));
            let v = u.v[k] + omega * (new - u.v[k]);
            change = change.max((v - u.v[k]).abs());
            top = top.max(v);
            u.v[k] = v;
        }
        if it > 20 && change < top * 1e-7 {
            break;
        }
    }
    Some(u)
}

/// Does a tool of radius `r` that follows the routes reach all of the pocket inside `wall`
/// (everywhere its centre may be: where `field` is above `off`)?
fn spiral_covers(field: &Grid, off: f64, r: f64, wall: &[[f64; 2]], routes: &[Vec<[f64; 2]>]) -> bool {
    let h = field.h;
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in wall {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let cell = |v: f64, o: f64, n: usize| (((v - o) / h).round().max(0.0) as usize).min(n - 1);
    let (i0, i1) = (cell(lo[0] - h, field.x0, field.nx), cell(hi[0] + h, field.x0, field.nx));
    let (j0, j1) = (cell(lo[1] - h, field.y0, field.ny), cell(hi[1] + h, field.y0, field.ny));
    let (nx, ny) = (i1 - i0 + 1, j1 - j0 + 1);
    let mut on = vec![false; nx * ny];
    for route in routes {
        for w in route.windows(2) {
            let n = ((w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) / (h * 0.5)).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let (i, j) = (cell(w[0][0] + (w[1][0] - w[0][0]) * t, field.x0, field.nx), cell(w[0][1] + (w[1][1] - w[0][1]) * t, field.y0, field.ny));
                if i >= i0 && i <= i1 && j >= j0 && j <= j1 {
                    on[(j - j0) * nx + (i - i0)] = true;
                }
            }
        }
    }
    let dist = geom::distance_to(&on, nx, ny);
    let mut all = true;
    nodes_inside(field, wall, |i, j| {
        if i >= i0 && i <= i1 && j >= j0 && j <= j1 && field.v[j * field.nx + i] >= off + h && dist[(j - j0) * nx + (i - i0)] * h > r + h * 0.5 {
            all = false;
        }
    });
    all
}

/// True spirals for pockets without islands: each starts in the middle of its pocket and widens
/// turn by turn, without a sideways step, until it runs along the wall, then goes once round the
/// wall. `off`: how far the tool's centre (radius `r`) stays from the outlines of `field`. Turns
/// are at most `step` apart, but for where the outer one turns a corner the inner one rounds off:
/// there up to `far` (as rings offset from a sharp corner are). None with an island.
///
/// Two kinds, per pocket. The round spiral starts as a small circle and changes shape turn by turn
/// into the wall's (its turns are the level lines of a smooth hill over the pocket). The offset
/// spiral starts as a thin loop round the pocket's middle line and its turns keep the wall's shape
/// (the level lines of the depth inside the wall). The round one suits compact pockets; in one
/// with arms it would creep along each arm a stepover a turn, so the offset one is used when the
/// round one is more than 1.3 times as long.
///
/// Where a pocket narrows so that its level lines part (two rooms joined by a neck), each lobe is
/// spiralled out on its own, as a path of its own, and the last one carries on round them all.
pub(crate) fn morph_spirals(field: &Grid, off: f64, r: f64, step: f64, far: f64, climb: bool, ok: &dyn Fn(f64, f64) -> bool) -> Option<Vec<Vec<[f64; 2]>>> {
    let walls = geom::contours(field, off);
    if walls.is_empty() || walls.iter().any(|w| geom::signed_area(w) < 0.0) || step <= 1e-6 {
        return None;
    }
    let smooth = smooth_hill(field, off);
    let round = smooth.as_ref().map(|u| Hill { g: u, base: 0.0, round: true, step, far, ds: u.h.max(step * 0.08), climb });
    let flat = Hill { g: field, base: off, round: false, step, far, ds: field.h.max(step * 0.08), climb };
    let length = |v: &Vec<Vec<[f64; 2]>>| v.iter().map(|l| cumulative(l).last().copied().unwrap_or(0.0)).sum::<f64>();
    let mut routes = vec![];
    for w in &walls {
        // Every turn starts beside the middle of the wall's longest straight side, away from corners.
        let mut start = w.clone();
        start_mid_edge(&mut start, (field.h * 0.75).max(0.02));
        let make = |hill: &Hill| hill.spiral(&hill.dress(&start), ok).filter(|m| spiral_covers(field, off, r, w, m));
        let a = round.as_ref().and_then(|hill| make(hill));
        let b = make(&flat);
        routes.extend(match (a, b) {
            (Some(a), Some(b)) => {
                if length(&a) <= length(&b) * 1.3 {
                    a
                } else {
                    b
                }
            }
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => return None,
        });
    }
    Some(routes)
}

/// Index of the last point of the straight run that starts at `i` (all points within `tol` of its chord).
fn straight_end(path: &[[f64; 2]], i: usize, tol: f64) -> usize {
    let mut j = i + 1;
    while j + 1 < path.len() && (i + 1..=j).all(|k| perp2(path[k], path[i], path[j + 1]) <= tol) {
        j += 1;
    }
    j
}

fn perp2(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = (dx * dx + dy * dy).sqrt();
    if l < 1e-12 {
        ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt()
    } else {
        ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / l
    }
}

/// Start a closed loop at a corner, so that no straight edge runs across its start point.
fn start_at_corner(l: &mut Vec<[f64; 2]>, tol: f64) {
    if l.len() < 4 {
        return;
    }
    let mut path = l.clone();
    path.push(l[0]);
    let j = straight_end(&path, 0, tol);
    if j < l.len() {
        l.rotate_left(j);
    }
}

/// Start a closed loop half-way along its longest straight edge: the best place to enter and
/// leave a profile (not on a corner, and with room for a lead or the start of a ramp).
fn start_mid_edge(l: &mut Vec<[f64; 2]>, tol: f64) {
    start_at_corner(l, tol);
    if l.len() < 3 {
        return;
    }
    let mut path = l.clone();
    path.push(l[0]);
    let cum = cumulative(&path);
    let (mut best, mut i) = ((0usize, 0usize, 0.0f64), 0);
    while i + 1 < path.len() {
        let j = straight_end(&path, i, tol);
        if cum[j] - cum[i] > best.2 {
            best = (i, j, cum[j] - cum[i]);
        }
        i = j;
    }
    let (i, j, len) = best;
    if len <= tol * 4.0 {
        return;
    }
    // The point half-way along the run, between vertices k and k + 1.
    let mid = cum[i] + len * 0.5;
    let k = (i..j).find(|&k| cum[k + 1] >= mid).unwrap_or(i);
    let t = if cum[k + 1] - cum[k] > 1e-12 { (mid - cum[k]) / (cum[k + 1] - cum[k]) } else { 0.0 };
    let p = [path[k][0] + (path[k + 1][0] - path[k][0]) * t, path[k][1] + (path[k + 1][1] - path[k][1]) * t];
    let mut out = vec![p];
    out.extend_from_slice(&path[k + 1..path.len() - 1]);
    out.extend_from_slice(&path[..=k]);
    *l = out;
}

/// Where the tabs of a profile go: the arc length of each tab's centre along `path` (the tool
/// path as travelled, closed loops ending on their first point). `span` is how far the tool
/// stays raised for one tab (tab width plus the tool diameter).
fn tab_positions(path: &[[f64; 2]], op: &Operation, span: f64, tol: f64) -> Vec<f64> {
    if op.tab_shape == TabShape::None || path.len() < 2 {
        return vec![];
    }
    let cum = cumulative(path);
    let total = cum[cum.len() - 1];
    // Tabs need some cutting between them.
    let fit = |len: f64| (len / (span * 1.25)).floor() as usize;
    let mut out = vec![];
    if !op.tab_straight_only {
        let want = match op.tab_placement {
            TabPlacement::Count => op.tab_count as usize,
            TabPlacement::Spacing => ((total / op.tab_spacing.max(1e-6)).round() as usize).max(1),
        };
        let n = want.min(fit(total));
        out.extend((0..n).map(|k| total * (k as f64 + 0.5) / n as f64));
        return out;
    }
    // Straight edges that are long enough, as (start, length) along the path.
    let mut edges: Vec<(f64, f64)> = vec![];
    let mut i = 0;
    while i + 1 < path.len() {
        let j = straight_end(path, i, tol);
        let len = cum[j] - cum[i];
        if len >= op.tab_min_straight.max(span * 1.25) {
            edges.push((cum[i], len));
        }
        i = j;
    }
    let sum: f64 = edges.iter().map(|e| e.1).sum();
    let (lo, hi) = (op.tab_edge_min as usize, (op.tab_edge_max.max(op.tab_edge_min)) as usize);
    for (s0, len) in edges {
        let want = match op.tab_placement {
            TabPlacement::Count => (op.tab_count as f64 * len / sum).round() as usize,
            TabPlacement::Spacing => (len / op.tab_spacing.max(1e-6)).floor() as usize,
        };
        let n = want.clamp(lo, hi).min(fit(len));
        out.extend((0..n).map(|k| s0 + len * (k as f64 + 0.5) / n as f64));
    }
    out
}

/// The tabs a profile pass rises over.
struct Tabs<'a> {
    /// Arc length of each tab's centre along the profile, and half the length the tool stays raised.
    at: &'a [f64],
    half: f64,
    z_tab: f64,
    triangular: bool,
}

/// Cut along `path` down to depth `z`; the tool is already at its first point, at `z_from`.
///
/// With `ramp` > 0 (closed paths, which end on their first point) the tool descends from `z_from`
/// to `z` over that length along the path, goes once round at `z`, and then over the ramped
/// stretch again to clear it. Tabs: straight up to `z_tab`, across and straight down
/// (rectangular), or a ramp up to `z_tab` at the tab's centre and back down (triangular).
/// Returns where the cut ends and the direction of travel there.
fn cut_route(b: &mut Builder, path: &[[f64; 2]], ramp: f64, z_from: f64, z: f64, tabs: &Tabs) -> ([f64; 2], [f64; 2]) {
    let length = cumulative(path)[path.len() - 1];
    let ramp = if length > 1e-9 { ramp.max(0.0) } else { 0.0 };
    // The stretch actually travelled: ramp + one lap + the ramp's length again.
    let mut ext: Vec<[f64; 2]> = vec![path[0]];
    if ramp > 0.0 {
        let total = length + 2.0 * ramp;
        let mut splits = [ramp, total].into_iter().peekable();
        let (mut s, mut k, mut cur) = (0.0, 1usize, path[0]);
        while let Some(&split) = splits.peek() {
            let next = path[k];
            let len = ((next[0] - cur[0]).powi(2) + (next[1] - cur[1]).powi(2)).sqrt();
            if s + len >= split - 1e-12 {
                let t = if len > 1e-12 { ((split - s) / len).clamp(0.0, 1.0) } else { 0.0 };
                cur = [cur[0] + (next[0] - cur[0]) * t, cur[1] + (next[1] - cur[1]) * t];
                s = split;
                ext.push(cur);
                splits.next();
            } else {
                s += len;
                cur = next;
                ext.push(cur);
                k = if k + 1 >= path.len() { 1 } else { k + 1 };
            }
        }
    } else {
        ext.extend_from_slice(&path[1..]);
    }
    let cum = cumulative(&ext);
    let total = cum[cum.len() - 1];
    let base = |s: f64| if ramp > 0.0 && s < ramp { z_from + (z - z_from) * s / ramp } else { z };
    // Tab centres along the travelled stretch (every lap passes each tab again).
    // A tab across the start point (a loop that starts where a ramped level ended) is met twice.
    let mut centres: Vec<f64> = vec![];
    if z < tabs.z_tab - 1e-9 && length > 1e-9 {
        for &c in tabs.at {
            let mut s = c - length;
            while s < total + tabs.half {
                if s > -tabs.half {
                    centres.push(s);
                }
                s += length;
            }
        }
    }
    let (half, z_tab, tri) = (tabs.half, tabs.z_tab, tabs.triangular);
    // Height of the tool at arc length s: never lower than the ramp, never lower than a tab.
    let height = |s: f64| -> f64 {
        match centres.iter().find(|&&c| (s - c).abs() < half) {
            Some(&c) if tri => base(s).max(z + (z_tab - z) * (1.0 - (s - c).abs() / half)),
            Some(_) => base(s).max(z_tab),
            None => base(s),
        }
    };
    // Where the height changes: start (0), centre (1) and end (2) of each tab.
    let mut marks: Vec<(f64, u8)> = centres.iter().flat_map(|&c| [(c - half, 0u8), (c, 1), (c + half, 2)]).collect();
    marks.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Down to where this level starts, when the tool stayed down after the level before.
    b.push(MoveKind::Plunge, [ext[0][0], ext[0][1], height(0.0)]);
    let mut m = 0;
    let mut dir = [1.0, 0.0];
    for k in 1..ext.len() {
        let (sa, sb) = (cum[k - 1], cum[k]);
        if sb - sa > 1e-9 {
            dir = [(ext[k][0] - ext[k - 1][0]) / (sb - sa), (ext[k][1] - ext[k - 1][1]) / (sb - sa)];
        }
        while m < marks.len() && marks[m].0 <= sb {
            let (s, what) = marks[m];
            m += 1;
            if s < sa || sb - sa < 1e-12 {
                continue;
            }
            let t = (s - sa) / (sb - sa);
            let (x, y) = (ext[k - 1][0] + (ext[k][0] - ext[k - 1][0]) * t, ext[k - 1][1] + (ext[k][1] - ext[k - 1][1]) * t);
            match (what, tri) {
                (0, false) => {
                    b.cut(x, y, base(s));
                    b.cut(x, y, base(s).max(z_tab));
                }
                (2, false) => {
                    b.cut(x, y, base(s).max(z_tab));
                    b.push(MoveKind::Plunge, [x, y, base(s)]);
                }
                (1, false) => {}
                (0, true) | (2, true) => b.cut(x, y, base(s)),
                _ => b.cut(x, y, base(s).max(z_tab)),
            }
        }
        b.cut(ext[k][0], ext[k][1], height(sb));
    }
    (ext[ext.len() - 1], dir)
}

/// A quarter-circle lead that meets the profile tangentially at `p`, where the tool travels in
/// direction `d`: `into` ends at `p`, otherwise it starts there. It bends to whichever side `ok`
/// allows (away from the part), with a smaller radius when the full one does not fit.
fn lead_arc(p: [f64; 2], d: [f64; 2], radius: f64, into: bool, ok: &dyn Fn(f64, f64) -> bool) -> Option<Vec<[f64; 2]>> {
    const STEPS: usize = 12;
    for scale in [1.0, 0.5, 0.25] {
        let r = radius * scale;
        if r < 1e-6 {
            break;
        }
        for n in [[-d[1], d[0]], [d[1], -d[0]]] {
            let c = [p[0] + n[0] * r, p[1] + n[1] * r];
            let sign = if into { -1.0 } else { 1.0 };
            let mut pts: Vec<[f64; 2]> = (0..=STEPS)
                .map(|k| {
                    let a = std::f64::consts::FRAC_PI_2 * k as f64 / STEPS as f64;
                    [c[0] + r * (-n[0] * a.cos() + sign * d[0] * a.sin()), c[1] + r * (-n[1] * a.cos() + sign * d[1] * a.sin())]
                })
                .collect();
            if pts[1..].iter().all(|q| ok(q[0], q[1])) {
                if into {
                    pts.reverse();
                }
                return Some(pts);
            }
        }
    }
    None
}

/// Direction of travel at the start of a path.
fn start_dir(path: &[[f64; 2]]) -> [f64; 2] {
    for k in 1..path.len() {
        let (dx, dy) = (path[k][0] - path[0][0], path[k][1] - path[0][1]);
        let l = (dx * dx + dy * dy).sqrt();
        if l > 1e-9 {
            return [dx / l, dy / l];
        }
    }
    [1.0, 0.0]
}
/// The model's walls at one level of a pocket or inside profile cut down to the model.
pub(crate) struct ModelCut<'a> {
    /// How far each point is from the nearest part of the model that stands above this level (mm),
    /// to within a cell, and never more than it really is.
    pub wall: &'a Grid,
    /// The model above this level itself, for the true distance where it matters: near the walls.
    pub exact: Option<&'a geom::Above>,
    /// The same as `wall` for the holes closed over in the model (which the mesh does not have).
    pub closed: Option<&'a Grid>,
    /// Which level this is (0: the first).
    pub level: usize,
}

impl ModelCut<'_> {
    /// How far the tool's centre may be said to be from the model's walls at a point where it is
    /// `v` inside the curves. `near`: up to this distance the answer has to be true.
    fn wall_at(&self, x: f64, y: f64, v: f64, near: f64) -> f64 {
        let e = self.wall.sample(x, y);
        let Some(a) = self.exact else { return e.min(v) };
        if v <= 0.0 {
            return v;
        }
        let hm = self.wall.h;
        // Far from any wall the grid's distance will do (it is half a cell short on average).
        let (r1, r2) = (near + 2.0 * hm, near + 4.0 * hm);
        let rough = e + hm * 0.5;
        let mut w = if e >= r2 {
            rough
        } else {
            let t = a.dist(x, y, e.max(0.0) + 3.0 * hm);
            let k = ((e - r1) / (r2 - r1)).clamp(0.0, 1.0);
            t + (rough.max(t) - t) * k
        };
        // A wall that is the curve itself, but for the mesh's own tolerance: the curve is the truer.
        if w >= v - 0.05 {
            w = v;
        }
        match self.closed {
            Some(c) => w.min(c.sample(x, y)),
            None => w,
        }
    }
}

fn contour_op(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, step: f64, regions: &[&Shape], model: Option<&ModelCut>) {
    // Holding tabs (profiling only): the tool stays `tab_height` above the bottom for the tab's
    // width plus its own diameter, so a tab of the full width is left standing.
    let tabbed = op.kind == OpKind::Profile && op.tab_shape != TabShape::None;
    let z_tab = op.top_z - op.depth + op.tab_height.max(0.0);
    let span = op.tab_width.max(0.0) + tool.dia;
    let triangular = op.tab_shape == TabShape::Triangular;
    let mut tab_total = 0usize;
    // Profiling can ramp down along the profile instead of plunging, and lead in and out on arcs.
    let ramp_tan = if op.kind == OpKind::Profile && op.entry == EntryKind::Ramp { op.ramp_angle.clamp(0.5, 45.0).to_radians().tan() } else { 0.0 };
    let lead_r = if op.kind == OpKind::Profile && op.lead == LeadKind::Arc && op.side != Side::On { op.lead_radius.max(0.0) } else { 0.0 };
    // Engraving and "on" profiles follow the curves exactly (open or closed).
    if op.kind == OpKind::Engrave || (op.kind == OpKind::Profile && op.side == Side::On) {
        let top = op.top_z;
        let mut outlines: Vec<Vec<[f64; 2]>> = vec![];
        for s in regions {
            let mut o = geom::shape_outline(s);
            if o.len() < 2 {
                continue;
            }
            if s.closed() {
                if tabbed && op.tab_straight_only {
                    start_at_corner(&mut o, 0.02);
                }
                o.push(o[0]);
            }
            outlines.push(o);
        }
        let tabs: Vec<Vec<f64>> = outlines.iter().map(|o| if tabbed { tab_positions(o, op, span, 0.02) } else { vec![] }).collect();
        tab_total = tabs.iter().map(|t| t.len()).sum();
        // Each curve to full depth in turn, or each depth on every curve: (curve, level) pairs.
        let zs = levels(top, top - op.depth, op.step_down);
        let visits: Vec<(usize, usize)> = if op.order == CutOrder::DepthFirst {
            (0..outlines.len()).flat_map(|o| (0..zs.len()).map(move |l| (o, l))).collect()
        } else {
            (0..zs.len()).flat_map(|l| (0..outlines.len()).map(move |o| (o, l))).collect()
        };
        // Where each closed curve's next level starts: a ramped level ends further along.
        let mut phase = vec![0.0f64; outlines.len()];
        for (oi, li) in visits {
            let (base, t, z) = (&outlines[oi], &tabs[oi], zs[li]);
            let z_prev = if li == 0 { top } else { zs[li - 1] };
            // Only closed curves can be ramped into (the tool goes round again to clear the ramp).
            let closed = base.len() > 2 && base[0] == base[base.len() - 1];
            let length = cumulative(base)[base.len() - 1];
            let ramp = if closed && ramp_tan > 0.0 && (li == 0 || op.entry_each_level) { (z_prev - z) / ramp_tan } else { 0.0 };
            let z_from = if ramp > 0.0 { z_prev } else { z };
            let down = b.pos().filter(|q| b.stay_down && q[2] < b.safe_z - 1e-9 && q[2] >= z_from - 1e-9);
            let at = |q: &[f64; 3], p: [f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]) < 1e-6;
            // Stay down: a closed curve carries on from where its last level ended, an open one
            // is cut back the other way.
            let ph = if closed && down.map(|q| at(&q, rotate_closed(base, phase[oi])[0])).unwrap_or(false) { phase[oi] } else { 0.0 };
            let (o, t): (Vec<[f64; 2]>, Vec<f64>) = if closed {
                (rotate_closed(base, ph), t.iter().map(|c| (c - ph).rem_euclid(length.max(1e-9))).collect())
            } else if down.map(|q| at(&q, base[base.len() - 1]) && !at(&q, base[0])).unwrap_or(false) {
                (base.iter().rev().cloned().collect(), t.iter().map(|c| length - c).collect())
            } else {
                (base.clone(), t.clone())
            };
            if !down.map(|q| at(&q, o[0])).unwrap_or(false) {
                b.enter(o[0][0], o[0][1], z_from, top + 1.0);
            }
            cut_route(b, &o, ramp, z_from, z, &Tabs { at: &t, half: span * 0.5, z_tab, triangular });
            if closed && length > 1e-9 {
                phase[oi] = (ph + 2.0 * ramp).rem_euclid(length);
            }
        }
        if tabbed && tab_total == 0 {
            tp.warnings.push("No tabs fit: the curves are too short, or have no straight edge that is long enough".into());
        }
        return;
    }
    let r = tool.radius();
    let margin = r * 2.0 + op.leave_stock + 4.0 + lead_r;
    let Some(mut field) = geom::region_field(regions, margin, 700) else { return };
    // Cut down to the model: the tool's centre stays as far from the model's walls at this level
    // as from the curves, so the area cut is bounded by both.
    if let Some(m) = model {
        let (nx, x0, y0, h) = (field.nx, field.x0, field.y0, field.h);
        let near = r + op.leave_stock.max(0.0) + 2.0 * h;
        field.v.par_chunks_mut(nx).enumerate().for_each(|(j, row)| {
            for (i, v) in row.iter_mut().enumerate() {
                *v = m.wall_at(x0 + i as f64 * h, y0 + j as f64 * h, *v, near);
            }
        });
    }
    let level0 = model.map(|m| m.level).unwrap_or(0);
    let mut passes: Vec<Vec<Vec<[f64; 2]>>> = vec![];
    match op.kind {
        OpKind::Engrave => passes.push(geom::contours(&field, 0.0)),
        OpKind::Profile => passes.push(side_loops(&field, op.side, r + op.leave_stock)),
        OpKind::Pocket | OpKind::SpiralPocket => {
            let mut off = r + op.leave_stock;
            for _ in 0..2000 {
                let l = geom::contours(&field, off);
                if l.is_empty() {
                    break;
                }
                passes.push(l);
                off += step;
            }
            passes.reverse();
            if passes.is_empty() && model.is_none() {
                tp.warnings.push("The tool is too big for this pocket".into());
            }
        }
        _ => {}
    }
    let follow_climb = !matches!(op.kind, OpKind::Engrave) && !(op.kind == OpKind::Profile && op.side == Side::On);
    // Straight edges of an offset outline wobble by a fraction of a field cell.
    let tab_tol = (field.h * 0.75).max(0.02);
    for p in passes.iter_mut() {
        for l in p.iter_mut() {
            if follow_climb && !op.climb {
                l.reverse();
            }
            if tabbed && op.tab_straight_only {
                // Tabs sit in the middle of straight edges: start at a corner instead.
                start_at_corner(l, tab_tol);
            } else if op.kind == OpKind::Profile {
                start_mid_edge(l, tab_tol);
            }
        }
    }
    let top = op.top_z;
    // A lead may only go where the profile itself could: at least the tool radius off the part.
    let clear = r + op.leave_stock - field.h;
    let lead_ok = |x: f64, y: f64| match op.side {
        Side::Inside => field.sample(x, y) >= clear,
        _ => -field.sample(x, y) >= clear,
    };
    let mut lead_missing = false;
    let mut z_prev = top;
    // The loops in cutting order. With several pockets, each pocket's rings stay together, so the
    // tool clears one pocket at a level before it lifts and goes to the next.
    // A loop belongs to the curve it is closest to (or inside); curves are in the chosen order.
    let region_of = |q: Option<&[f64; 2]>| -> usize {
        q.and_then(|q| (0..regions.len()).max_by(|&a, &b| geom::shape_sdf(regions[a], q[0], q[1]).total_cmp(&geom::shape_sdf(regions[b], q[0], q[1])))).unwrap_or(usize::MAX)
    };
    let mut ordered: Vec<&Vec<[f64; 2]>> = if op.kind == OpKind::Profile { passes.iter().flatten().filter(|l| !l.is_empty()).collect() } else { vec![] };
    if regions.len() > 1 {
        ordered.sort_by_key(|l| region_of(l.first()));
    }
    // Where a pocket's tool centre may be: room for a helix, and for a move that stays down.
    let pocket_room = |x: f64, y: f64, _z: f64| field.sample(x, y) >= r + op.leave_stock - field.h;
    let pocket_clear = |x: f64, y: f64| field.sample(x, y) >= r + op.leave_stock - field.h * 0.3;
    let profile_room = |x: f64, y: f64, _z: f64| lead_ok(x, y);
    // What a pocket cuts at each level, as paths to follow from end to end: its rings (each
    // closed), or its spirals.
    let mut routes: Vec<Vec<[f64; 2]>> = match op.kind {
        // A true spiral where the pocket allows one; else its rings joined turn to turn.
        OpKind::SpiralPocket => {
            match morph_spirals(&field, r + op.leave_stock, r, step, (step * 2.5).min(r * 1.9), op.climb, &pocket_clear) {
                Some(m) => m,
                // Round an island: the rings, joined turn to turn where they can be.
                None => spiral_chains(&passes, step, field.h * 0.5, &pocket_clear).iter().map(|c| spiral_route(&c.1, None, field.h * 0.5, &pocket_clear)).collect(),
            }
        }
        OpKind::Pocket => passes
            .iter()
            .flatten()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let mut v = l.clone();
                v.push(l[0]);
                v
            })
            .collect(),
        _ => vec![],
    };
    if regions.len() > 1 {
        routes.sort_by_key(|l| region_of(l.first()));
    }
    // Where each profile's next level starts: a ramped level ends further along.
    let mut phase = vec![0.0f64; ordered.len()];
    let entry = b.entry;
    // A spiral is cut out from the centre on one level and back in on the next, so the tool is
    // where the next level starts when it gets there.
    let back: Vec<Vec<[f64; 2]>> = if op.kind == OpKind::SpiralPocket { routes.iter().rev().map(|r| r.iter().rev().cloned().collect()).collect() } else { vec![] };
    for (lv, z) in levels(top, top - op.depth, op.step_down).into_iter().enumerate() {
        let z_before = std::mem::replace(&mut z_prev, z);
        // The entry method into every level, or only into the first.
        let lv = lv + level0;
        let enters = lv == 0 || op.entry_each_level;
        b.entry = if enters { entry } else { EntryKind::Plunge };
        let ramp_tan = if enters { ramp_tan } else { 0.0 };
        let routes = if lv % 2 == 1 && !back.is_empty() { &back } else { &routes };
        for (li, &l) in ordered.iter().enumerate() {
            let mut base = l.clone();
            base.push(l[0]);
            let length = cumulative(&base)[base.len() - 1];
            let ramp = if ramp_tan > 0.0 { (z_before - z) / ramp_tan } else { 0.0 };
            let z_from = if ramp > 0.0 { z_before } else { z };
            // Stay down: a ramped level carries on from where the last one ended. Not with leads,
            // which want the start that was picked for them.
            let ph = if lead_r > 0.0 { 0.0 } else { phase[li] };
            let there = rotate_closed(&base, ph)[0];
            let ph = if b.pos().map(|q| b.stay_down && q[2] < b.safe_z - 1e-9 && (q[0] - there[0]).hypot(q[1] - there[1]) < 1e-6).unwrap_or(false) { ph } else { 0.0 };
            let path = rotate_closed(&base, ph);
            let tabs: Vec<f64> = if tabbed { tab_positions(&base, op, span, tab_tol).iter().map(|c| (c - ph).rem_euclid(length.max(1e-9))).collect() } else { vec![] };
            tab_total += tabs.len();
            let lead_in = if lead_r > 0.0 { lead_arc(path[0], start_dir(&path), lead_r, true, &lead_ok) } else { None };
            lead_missing |= lead_r > 0.0 && lead_in.is_none();
            let first = lead_in.as_ref().map(|a| a[0]).unwrap_or(path[0]);
            // A helix goes beside the point where the tool comes in.
            let ahead = lead_in.clone().unwrap_or_else(|| path.clone());
            // The tool is where this level starts, or a short cut beside the profile away from it
            // (from the end of the lead out to the start of the lead in).
            let from = b.pos().filter(|q| (q[0] - first[0]).hypot(q[1] - first[1]) <= lead_r * 2.5 + 1e-6);
            match from {
                Some(q) if b.link_down(first[0], first[1], z_from, field.h * 0.5, &lead_ok) => {
                    // A ramp starts from where the tool is; `cut_route` takes it from there.
                    if ramp <= 0.0 || lead_in.is_some() {
                        b.descend(&ahead, q[2], z_from, Some(&profile_room));
                    }
                }
                _ if op.entry == EntryKind::Spiral => b.enter_path(&ahead, z_from, top + 1.0, z_before, Some(&profile_room)),
                _ => b.enter(first[0], first[1], z_from, top + 1.0),
            }
            for q in lead_in.iter().flatten().skip(1) {
                b.cut(q[0], q[1], z_from);
            }
            let (end, dir) = cut_route(b, &path, ramp, z_from, z, &Tabs { at: &tabs, half: span * 0.5, z_tab, triangular });
            if lead_r > 0.0 {
                match lead_arc(end, dir, lead_r, false, &lead_ok) {
                    Some(out) => out.iter().skip(1).for_each(|q| b.cut(q[0], q[1], z)),
                    None => lead_missing = true,
                }
            } else if length > 1e-9 {
                phase[li] = (ph + 2.0 * ramp).rem_euclid(length);
            }
        }
        for route in routes {
            // Stay down: straight across the pocket to the next path where the way is clear (at
            // the level just cut, when this is the first path of a new one), then down.
            match b.pos() {
                Some(q) if b.link_down(route[0][0], route[0][1], z, field.h * 0.5, &pocket_clear) => b.descend(route, q[2], z, Some(&pocket_room)),
                _ => b.enter_path(route, z, top + 1.0, z_before, Some(&pocket_room)),
            }
            for pt in &route[1..] {
                b.cut(pt[0], pt[1], z);
            }
        }
    }
    b.entry = entry;
    if lead_missing {
        tp.warnings.push("There is no room for a lead arc somewhere: the tool goes straight in or out there".into());
    }
    if tabbed && tab_total == 0 && !passes.iter().all(|p| p.is_empty()) {
        tp.warnings.push("No tabs fit: the profile is too short, or has no straight edge that is long enough".into());
    }
}

/// Parallel rows across the stock at `angle_deg`, each clipped to the stock outline.
pub(crate) fn stock_rows(job: &Job, step: f64, angle_deg: f64) -> Vec<[[f64; 2]; 2]> {
    let s = &job.stock;
    let (cx, cy) = (s.min[0] + s.size[0] * 0.5, s.min[1] + s.size[1] * 0.5);
    let a = angle_deg.to_radians();
    let (ca, sa) = (a.cos(), a.sin());
    let half = 0.5 * (s.size[0].hypot(s.size[1]));
    let n = ((2.0 * half) / step).ceil() as usize;
    let mut rows = vec![];
    for k in 0..=n {
        let v = -half + k as f64 * step;
        let mut u0 = f64::MIN;
        let mut u1 = f64::MAX;
        for (d, o, lo, hi) in [
            (ca, cx - sa * v, s.min[0], s.min[0] + s.size[0]),
            (sa, cy + ca * v, s.min[1], s.min[1] + s.size[1]),
        ] {
            if d.abs() < 1e-12 {
                if o < lo || o > hi {
                    u0 = 1.0;
                    u1 = 0.0;
                }
            } else {
                let (t0, t1) = ((lo - o) / d, (hi - o) / d);
                u0 = u0.max(t0.min(t1));
                u1 = u1.min(t0.max(t1));
            }
        }
        if u1 > u0 {
            rows.push([[cx + ca * u0 - sa * v, cy + sa * u0 + ca * v], [cx + ca * u1 - sa * v, cy + sa * u1 + ca * v]]);
        }
    }
    rows
}

/// Split a sampled row into runs where `ok` holds.
pub(crate) fn runs_on_row(a: [f64; 2], c: [f64; 2], h: f64, ok: &dyn Fn(f64, f64) -> bool) -> Vec<[[f64; 2]; 2]> {
    let len = ((c[0] - a[0]).powi(2) + (c[1] - a[1]).powi(2)).sqrt();
    let n = (len / (h * 0.7)).ceil().max(1.0) as usize;
    let mut runs = vec![];
    let mut start: Option<[f64; 2]> = None;
    let mut last = a;
    for k in 0..=n {
        let t = k as f64 / n as f64;
        let p = [a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t];
        match (ok(p[0], p[1]), start) {
            (true, None) => start = Some(p),
            (false, Some(s0)) => {
                runs.push([s0, last]);
                start = None;
            }
            _ => {}
        }
        last = p;
    }
    if let Some(s0) = start {
        runs.push([s0, last]);
    }
    runs
}

fn rough(b: &mut Builder, job: &Job, op: &Operation, step: f64, tip: &Grid, rest: Option<&Grid>) {
    let h = tip.h;
    let rows = stock_rows(job, step, op.angle);
    let zs = levels(op.top_z, op.depth, op.step_down);
    let per_level: Vec<Vec<[[f64; 2]; 2]>> = zs
        .par_iter()
        .map(|&z| {
            let ok = |x: f64, y: f64| tip.sample(x, y) <= z + 1e-6 && rest.map(|r| r.sample(x, y) > z + 0.01).unwrap_or(true);
            let mut all = vec![];
            for (ri, row) in rows.iter().enumerate() {
                let mut runs = runs_on_row(row[0], row[1], h, &ok);
                if ri % 2 == 1 {
                    runs.reverse();
                    for r in runs.iter_mut() {
                        r.swap(0, 1);
                    }
                }
                all.extend(runs.into_iter().filter(|r| rest.is_none() || ((r[0][0] - r[1][0]).hypot(r[0][1] - r[1][1]) > h)));
            }
            all
        })
        .collect();
    // May the tool go straight from `a` to `c` at height `zz`?
    let clear = |a: [f64; 3], c: [f64; 2], zz: f64| -> bool {
        let n = ((a[0] - c[0]).hypot(a[1] - c[1]) / (h * 0.5)).ceil().max(1.0) as usize;
        (0..=n).map(|k| k as f64 / n as f64).all(|t| tip.sample(a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t) <= zz + 0.02)
    };
    // How the tool can get from `q` to `t` at its present height: straight (no corner), or in two
    // legs, one along the rows and one across them, turning at the corner given.
    let (ua, va) = (op.angle.to_radians().cos(), op.angle.to_radians().sin());
    let way = |q: [f64; 3], t: [f64; 2]| -> Option<Option<[f64; 2]>> {
        if clear(q, t, q[2]) {
            return Some(None);
        }
        let along = (t[0] - q[0]) * ua + (t[1] - q[1]) * va;
        let across = -(t[0] - q[0]) * va + (t[1] - q[1]) * ua;
        [[q[0] + ua * along, q[1] + va * along], [q[0] - va * across, q[1] + ua * across]].into_iter().find(|v| clear(q, *v, q[2]) && clear([v[0], v[1], q[2]], t, q[2])).map(Some)
    };
    for (li, z) in zs.iter().enumerate() {
        let z = *z;
        // Stay down: after each run, the nearest end of a run still to cut that the tool can reach
        // without lifting (of the few nearest), cut from that end. So it works its way along one
        // side of the part row by row instead of hopping over the part on every row, and a new
        // level starts near where the last one ended.
        let mut left: Vec<[[f64; 2]; 2]> = per_level[li].clone();
        while !left.is_empty() {
            let (i, flip) = match b.pos() {
                None => (0, false),
                Some(q) => {
                    let mut ends: Vec<(f64, usize, bool)> = left.iter().enumerate().flat_map(|(i, r)| [((q[0] - r[0][0]).hypot(q[1] - r[0][1]), i, false), ((q[0] - r[1][0]).hypot(q[1] - r[1][1]), i, true)]).collect();
                    ends.sort_by(|a, c| a.0.total_cmp(&c.0));
                    let reach = ends.iter().take(8).find(|e| q[2] < b.safe_z - 1e-9 && q[2] >= z - 1e-9 && way(q, left[e.1][e.2 as usize]).is_some());
                    reach.map(|e| (e.1, e.2)).unwrap_or((ends[0].1, ends[0].2))
                }
            };
            let run = left.remove(i);
            let (s0, s1) = if flip { (run[1], run[0]) } else { (run[0], run[1]) };
            // Round a corner of the part: along the rows first, or across them first.
            if let Some(q) = b.pos().filter(|q| b.stay_down && q[2] < b.safe_z - 1e-9 && q[2] >= z - 1e-9) {
                if let Some(Some(v)) = way(q, s0) {
                    b.cut(v[0], v[1], q[2]);
                }
            }
            b.hop_into(tip, &[s0, s1], z, op.step_down + 1.0, step * 2.5, (z + op.step_down).min(op.top_z));
            b.cut(s1[0], s1[1], z);
        }
    }
}

/// Points along a row following the surface, simplified.
pub(crate) fn surface_row(a: [f64; 2], c: [f64; 2], tip: &Grid, top: f64) -> Vec<[f64; 3]> {
    let len = ((c[0] - a[0]).powi(2) + (c[1] - a[1]).powi(2)).sqrt();
    let n = (len / (tip.h * 0.5)).ceil().max(1.0) as usize;
    let pts: Vec<[f64; 3]> = (0..=n)
        .map(|k| {
            let t = k as f64 / n as f64;
            let x = a[0] + (c[0] - a[0]) * t;
            let y = a[1] + (c[1] - a[1]) * t;
            [x, y, tip.sample(x, y).min(top)]
        })
        .collect();
    simplify3(&pts, 0.005)
}

fn parallel(b: &mut Builder, job: &Job, op: &Operation, step: f64, tip: &Grid, map: &Grid) {
    let rows = stock_rows(job, step, op.angle);
    let slope = if op.slope_max < 89.9 { Some(geom::slope_deg(tip)) } else { None };
    // Passes start and end on the part: the tool's centre stays over it (seen from above) instead
    // of running on to the edge of the stock. With limit regions, those say where to cut.
    let on_part = |x: f64, y: f64| !op.containment.is_empty() || crate::ops3d::cell(map, &map.v, x, y) > -1.0e8;
    let keep = |x: f64, y: f64| {
        on_part(x, y)
            && match &slope {
                None => true,
                Some(s) => crate::ops3d::cell(tip, s, x, y) <= op.slope_max,
            }
    };
    let paths: Vec<Vec<Vec<[f64; 3]>>> = rows
        .par_iter()
        .enumerate()
        .map(|(ri, row)| {
            let (mut a, mut c) = (row[0], row[1]);
            if ri % 2 == 1 {
                std::mem::swap(&mut a, &mut c);
            }
            runs_on_row(a, c, tip.h, &keep).into_iter().map(|r| surface_row(r[0], r[1], tip, op.top_z)).collect()
        })
        .collect();
    for runs in &paths {
        for p in runs {
            b.follow(tip, p, 2.0, step * 3.0);
        }
    }
}

pub(crate) fn simplify3(pts: &[[f64; 3]], tol: f64) -> Vec<[f64; 3]> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = vec![pts[0]];
    let mut anchor = 0;
    for i in 2..pts.len() {
        let a = pts[anchor];
        let c = pts[i];
        let ok = i - anchor < 64 && (anchor + 1..i).all(|k| dist_line3(pts[k], a, c) <= tol);
        if !ok {
            out.push(pts[i - 1]);
            anchor = i - 1;
        }
    }
    out.push(*pts.last().unwrap());
    out
}

fn dist_line3(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let e = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let l2 = e[0] * e[0] + e[1] * e[1] + e[2] * e[2];
    if l2 < 1e-18 {
        return 0.0;
    }
    let t = (((p[0] - a[0]) * e[0] + (p[1] - a[1]) * e[1] + (p[2] - a[2]) * e[2]) / l2).clamp(0.0, 1.0);
    let d = [p[0] - a[0] - e[0] * t, p[1] - a[1] - e[1] * t, p[2] - a[2] - e[2] * t];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data;

    fn cutting(m: &Move) -> bool {
        matches!(m.kind, MoveKind::Cut | MoveKind::Plunge)
    }

    /// Points every 0.2 mm along the moves that cut.
    fn cut_points(moves: &[Move]) -> Vec<[f64; 3]> {
        let mut pts = vec![];
        for w in moves.windows(2).filter(|w| cutting(&w[1])) {
            let (a, c) = (w[0].p, w[1].p);
            let n = (((a[0] - c[0]).hypot(a[1] - c[1]) / 0.2).ceil() as usize).max(1);
            pts.extend((0..=n).map(|k| k as f64 / n as f64).map(|t| [a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t, a[2] + (c[2] - a[2]) * t]));
        }
        pts
    }

    /// Draws the spiral of a few pockets to PNG files (set ZSPIRAL_OUT to a folder).
    #[test]
    fn spiral_pictures() {
        let Ok(dir) = std::env::var("ZSPIRAL_OUT") else { return };
        let mut job = data::sample_job();
        job.regions.clear();
        job.regions.push(Shape { name: "R".into(), kind: ShapeKind::Rect { w: 60.0, h: 40.0, r: 0.0 }, cx: 0.0, cy: 0.0, angle: 20.0, pts: vec![] });
        let l = vec![[-30.0, -25.0], [30.0, -25.0], [30.0, -5.0], [-8.0, -5.0], [-8.0, 25.0], [-30.0, 25.0]];
        job.regions.push(Shape { name: "L".into(), kind: ShapeKind::Polyline { closed: true }, cx: 0.0, cy: 0.0, angle: 0.0, pts: l });
        job.regions.push(Shape { name: "C".into(), kind: ShapeKind::Circle { d: 50.0 }, cx: 0.0, cy: 0.0, angle: 0.0, pts: vec![] });
        job.regions.push(Shape { name: "S".into(), kind: ShapeKind::Rect { w: 90.0, h: 22.0, r: 6.0 }, cx: 0.0, cy: 0.0, angle: 0.0, pts: vec![] });
        let tri = vec![[-35.0, -25.0], [35.0, -25.0], [-10.0, 30.0]];
        job.regions.push(Shape { name: "T".into(), kind: ShapeKind::Polyline { closed: true }, cx: 0.0, cy: 0.0, angle: 0.0, pts: tri });
        // Two rooms that overlap at a corner (a Z), and a room with a small side room.
        let z = vec![[-45.0, -30.0], [10.0, -30.0], [10.0, -20.0], [45.0, -20.0], [45.0, 30.0], [-10.0, 30.0], [-10.0, 10.0], [-45.0, 10.0]];
        job.regions.push(Shape { name: "Z".into(), kind: ShapeKind::Polyline { closed: true }, cx: 0.0, cy: 0.0, angle: 0.0, pts: z });
        let k = vec![[-45.0, -30.0], [5.0, -30.0], [5.0, -8.0], [15.0, -8.0], [15.0, -25.0], [45.0, -25.0], [45.0, 20.0], [15.0, 20.0], [15.0, 6.0], [5.0, 6.0], [5.0, 30.0], [-45.0, 30.0]];
        job.regions.push(Shape { name: "K".into(), kind: ShapeKind::Polyline { closed: true }, cx: 0.0, cy: 0.0, angle: 0.0, pts: k });
        let ctx = Context { job: &job, part_map: None, part_mesh: None };
        for region in 0..job.regions.len() {
            let mut op = data::default_op(OpKind::SpiralPocket, &job);
            op.regions = vec![region];
            op.depth = 2.0;
            op.step_down = 2.0;
            let t0 = std::time::Instant::now();
            let tp = generate(&ctx, &op);
            let ms = t0.elapsed().as_millis();
            let z = op.top_z - op.depth;
            let pts: Vec<[f64; 3]> = tp.moves.iter().filter(|m| m.kind == MoveKind::Cut && (m.p[2] - z).abs() < 1e-6).map(|m| m.p).collect();
            let len: f64 = pts.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
            println!("{}: {} points, {:.0} mm, {} ms, {:?}", job.regions[region].name, pts.len(), len, ms, tp.warnings);
            let (k, w, h) = (8.0, 800usize, 560usize);
            let mut img = vec![255u8; w * h * 3];
            let mut dot = |x: f64, y: f64, c: [u8; 3]| {
                let (i, j) = ((x * k + w as f64 / 2.0) as isize, (h as f64 / 2.0 - y * k) as isize);
                if i >= 0 && j >= 0 && (i as usize) < w && (j as usize) < h {
                    img[(j as usize * w + i as usize) * 3..][..3].copy_from_slice(&c);
                }
            };
            let o = geom::shape_outline(&job.regions[region]);
            for i in 0..o.len() {
                let (a, b) = (o[i], o[(i + 1) % o.len()]);
                for s in 0..=400 {
                    let t = s as f64 / 400.0;
                    dot(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, [220, 120, 0]);
                }
            }
            for wd in pts.windows(2) {
                let n = ((wd[1][0] - wd[0][0]).hypot(wd[1][1] - wd[0][1]) * k * 2.0).ceil().max(1.0) as usize;
                for s in 0..=n {
                    let t = s as f64 / n as f64;
                    dot(wd[0][0] + (wd[1][0] - wd[0][0]) * t, wd[0][1] + (wd[1][1] - wd[0][1]) * t, [0, 90, 200]);
                }
            }
            image::save_buffer(format!("{dir}/spiral_{}.png", job.regions[region].name), &img, w as u32, h as u32, image::ColorType::Rgb8).unwrap();
        }
    }

    /// A block (top at 30) with a pocket `w` by `h` about the origin, its floor at 20, and with
    /// `island` a 20 x 20 island in the middle. Faces are made of squares about `cell` wide.
    fn pocketed_block(w: f64, h: f64, island: bool, cell: f64) -> Mesh {
        let mut m = Mesh::default();
        let mut quad = |x0: f64, y0: f64, x1: f64, y1: f64, z: f64| {
            let (nx, ny) = ((((x1 - x0) / cell).ceil() as usize).max(1), (((y1 - y0) / cell).ceil() as usize).max(1));
            for j in 0..ny {
                for i in 0..nx {
                    let n = m.verts.len() as u32;
                    let (xa, xb) = (x0 + (x1 - x0) * i as f64 / nx as f64, x0 + (x1 - x0) * (i + 1) as f64 / nx as f64);
                    let (ya, yb) = (y0 + (y1 - y0) * j as f64 / ny as f64, y0 + (y1 - y0) * (j + 1) as f64 / ny as f64);
                    for (x, y) in [(xa, ya), (xb, ya), (xb, yb), (xa, yb)] {
                        m.verts.push([x as f32, y as f32, z as f32]);
                    }
                    m.tris.push([n, n + 1, n + 2]);
                    m.tris.push([n, n + 2, n + 3]);
                }
            }
        };
        let (a, b) = (w * 0.5, h * 0.5);
        quad(-55.0, -40.0, 55.0, -b, 30.0);
        quad(-55.0, b, 55.0, 40.0, 30.0);
        quad(-55.0, -b, -a, b, 30.0);
        quad(a, -b, 55.0, b, 30.0);
        quad(-a, -b, a, b, 20.0);
        if island {
            quad(-10.0, -10.0, 10.0, 10.0, 30.0);
        }
        m.compute_bounds();
        m
    }

    /// Pockets come out the size they are drawn or modelled, with square corners: the tool's
    /// centre goes right into each inside corner and stays a radius off an island all round.
    #[test]
    fn pockets_are_true_to_size() {
        let cases = [
            // name, use model, pocket, curve, island, stock, tool, spiral, mesh cell
            ("curves", false, [60.0, 19.05], [60.0, 19.05], false, 110.0, 6.35, false, 1.0e9),
            ("curves, spiral", false, [60.0, 19.05], [60.0, 19.05], false, 110.0, 6.35, true, 1.0e9),
            ("model, curve on the wall", true, [60.0, 19.05], [60.0, 19.05], false, 110.0, 6.35, false, 1.0e9),
            ("model, curve outside the wall", true, [60.0, 19.05], [64.0, 23.05], false, 110.0, 6.35, false, 1.0e9),
            ("model, spiral", true, [60.0, 19.05], [64.0, 23.05], false, 110.0, 6.35, true, 1.0e9),
            ("model, island", true, [80.0, 50.0], [90.0, 60.0], true, 110.0, 6.35, false, 1.0e9),
            ("model, island, big tool", true, [80.0, 50.0], [90.0, 60.0], true, 110.0, 12.7, false, 1.0e9),
            ("model, island, big stock", true, [80.0, 50.0], [90.0, 60.0], true, 400.0, 6.35, false, 1.0e9),
            ("model, island, big stock, big tool", true, [80.0, 50.0], [90.0, 60.0], true, 400.0, 12.7, false, 1.0e9),
            ("model, island, fine mesh", true, [80.0, 50.0], [90.0, 60.0], true, 110.0, 6.35, false, 0.25),
        ];
        for (name, use_model, [w, h], [cw, ch], island, stock, dia, spiral, cell) in cases {
            let mesh = pocketed_block(w, h, island, cell);
            let mut job = data::sample_job();
            job.stock.min = [-stock * 0.5, -stock * 0.5, 0.0];
            job.stock.size = [stock, stock, 30.0];
            job.tools[0].dia = dia;
            job.regions.clear();
            job.regions.push(Shape { name: "P".into(), kind: ShapeKind::Rect { w: cw, h: ch, r: 0.0 }, cx: 0.0, cy: 0.0, angle: 0.0, pts: vec![] });
            let map = part_map(&job, &mesh);
            let ctx = Context { job: &job, part_map: Some(&map), part_mesh: Some(&mesh) };
            let mut op = data::default_op(OpKind::Pocket, &job);
            op.tool = 0;
            op.regions = vec![0];
            op.top_z = 30.0;
            op.depth = 10.0;
            op.step_down = 5.0;
            op.use_model = use_model;
            op.spiral = spiral;
            let r = dia * 0.5;
            let t0 = std::time::Instant::now();
            let tp = generate(&ctx, &op);
            let ms = t0.elapsed().as_millis();
            assert!(tp.warnings.is_empty(), "{name}: {:?}", tp.warnings);
            let pts: Vec<[f64; 3]> = cut_points(&tp.moves).into_iter().filter(|p| p[2] < 20.0 + 1e-6).collect();
            let ext = |k: usize| pts.iter().map(|p| p[k]).fold(f64::MIN, f64::max) - pts.iter().map(|p| p[k]).fold(f64::MAX, f64::min) + 2.0 * r;
            let near = |x: f64, y: f64| pts.iter().map(|p| (p[0] - x).hypot(p[1] - y)).fold(f64::MAX, f64::min);
            let corner = near(w * 0.5 - r, h * 0.5 - r);
            println!("{name:<36} {} triangles, {ms} ms: cut {:.4} x {:.4} (drawn {w} x {h}), {corner:.4} short of the corner", mesh.tris.len(), ext(0), ext(1));
            assert!((ext(0) - w).abs() < 0.005 && (ext(1) - h).abs() < 0.005, "{name}: cut {} x {}, not {w} x {h}", ext(0), ext(1));
            assert!(corner < 0.005, "{name}: the corner is rounded off by {corner}");
            // Never into a wall.
            for p in &pts {
                assert!(p[0].abs() <= w * 0.5 - r + 0.005 && p[1].abs() <= h * 0.5 - r + 0.005, "{name}: into the wall at {p:?}");
            }
            if island {
                // The island keeps its size and its square corners: the tool's centre is a radius
                // off its sides and goes round its corners a radius off them.
                let off = pts.iter().map(|p| (p[0].abs() - 10.0).max(p[1].abs() - 10.0).max(0.0).hypot(0.0).max(((p[0].abs() - 10.0).max(0.0)).hypot((p[1].abs() - 10.0).max(0.0)))).fold(f64::MAX, f64::min);
                let side = pts.iter().filter(|p| p[1].abs() < 5.0 && p[0] > 0.0).map(|p| p[0] - 10.0).fold(f64::MAX, f64::min);
                println!("{:<36} island: nearest {:.4}, at a side {:.4}, at a corner {:.4} (tool radius {r})", "", off, side, near(10.0, 10.0));
                assert!((off - r).abs() < 0.012 && (side - r).abs() < 0.012 && (near(10.0, 10.0) - r).abs() < 0.012, "{name}: island {off} {side} {}", near(10.0, 10.0));
            }
        }
    }

    /// "Use model" on a pocket whose floor is doubly curved (a bowl): the levels alone would leave
    /// steps a step-down high; the last pass rides the surface, so the tool gets down onto it
    /// everywhere, and never into it.
    #[test]
    fn pocket_follows_a_curved_floor() {
        let floor = |x: f64, y: f64| 20.0 + 0.004 * (x * x + y * y);
        let mut mesh = Mesh::default();
        let mut quad = |x0: f64, y0: f64, x1: f64, y1: f64, z: &dyn Fn(f64, f64) -> f64, cell: f64| {
            let (nx, ny) = ((((x1 - x0) / cell).ceil() as usize).max(1), (((y1 - y0) / cell).ceil() as usize).max(1));
            for j in 0..ny {
                for i in 0..nx {
                    let n = mesh.verts.len() as u32;
                    let (xa, xb) = (x0 + (x1 - x0) * i as f64 / nx as f64, x0 + (x1 - x0) * (i + 1) as f64 / nx as f64);
                    let (ya, yb) = (y0 + (y1 - y0) * j as f64 / ny as f64, y0 + (y1 - y0) * (j + 1) as f64 / ny as f64);
                    for (x, y) in [(xa, ya), (xb, ya), (xb, yb), (xa, yb)] {
                        mesh.verts.push([x as f32, y as f32, z(x, y) as f32]);
                    }
                    mesh.tris.push([n, n + 1, n + 2]);
                    mesh.tris.push([n, n + 2, n + 3]);
                }
            }
        };
        let flat = |_: f64, _: f64| 30.0;
        quad(-55.0, -40.0, 55.0, -20.0, &flat, 1.0e9);
        quad(-55.0, 20.0, 55.0, 40.0, &flat, 1.0e9);
        quad(-55.0, -20.0, -30.0, 20.0, &flat, 1.0e9);
        quad(30.0, -20.0, 55.0, 20.0, &flat, 1.0e9);
        quad(-30.0, -20.0, 30.0, 20.0, &floor, 0.5);
        mesh.compute_bounds();
        for spiral in [false, true] {
            let mut job = data::sample_job();
            job.stock.min = [-55.0, -55.0, 0.0];
            job.stock.size = [110.0, 110.0, 30.0];
            job.tools[0].dia = 6.35;
            job.regions.clear();
            job.regions.push(Shape { name: "P".into(), kind: ShapeKind::Rect { w: 60.0, h: 40.0, r: 0.0 }, cx: 0.0, cy: 0.0, angle: 0.0, pts: vec![] });
            let map = part_map(&job, &mesh);
            let ctx = Context { job: &job, part_map: Some(&map), part_mesh: Some(&mesh) };
            let mut op = data::default_op(OpKind::Pocket, &job);
            op.tool = 0;
            op.regions = vec![0];
            op.top_z = 30.0;
            op.step_down = 3.0;
            op.use_model = true;
            op.spiral = spiral;
            let tp = generate(&ctx, &op);
            assert!(tp.warnings.is_empty(), "{:?}", tp.warnings);
            let r = 6.35 * 0.5;
            let pts = cut_points(&tp.moves);
            // Never into the floor: a flat tool touches first at its rim (the part of it over the floor).
            for p in &pts {
                let high = (0..64)
                    .map(|k| std::f64::consts::TAU * k as f64 / 64.0)
                    .map(|a| (p[0] + r * a.cos(), p[1] + r * a.sin()))
                    .filter(|(x, y)| x.abs() <= 30.0 && y.abs() <= 20.0)
                    .map(|(x, y)| floor(x, y))
                    .fold(floor(p[0], p[1]), f64::max);
                // (The levels themselves take the model 0.02 above a level as not in the way.)
                assert!(p[2] >= high - 0.06, "spiral {spiral}: into the floor at {p:?} (floor {high})");
            }
            // Down onto it all over (the levels alone stop up to 3 above it).
            let mut worst: f64 = 0.0;
            for q in [[0.0, 0.0], [15.0, 8.0], [-20.0, -10.0], [22.0, -12.0], [-8.0, 14.0], [24.0, 14.0]] {
                let d = (q[0] as f64).hypot(q[1]) + 2.0 + r + 0.5;
                let low = pts.iter().filter(|p| (p[0] - q[0]).hypot(p[1] - q[1]) <= 2.0).map(|p| p[2]).fold(f64::MAX, f64::min);
                worst = worst.max(low - (20.0 + 0.004 * d * d));
                assert!(low <= 20.0 + 0.004 * d * d + 0.1, "spiral {spiral}: {low} at {q:?}, the surface is not reached");
            }
            println!("spiral {spiral}: {} moves, worst {worst:.3} above the reachable surface", tp.moves.len());
        }
    }

    /// Polyline pockets with a set depth, several in one operation spread over a sheet (so the
    /// grid their outlines are made on is coarse): each is still cut to its drawn width, and the
    /// tool's centre goes right into its corners, wherever the pocket lies on the grid.
    #[test]
    fn pockets_far_apart_keep_their_size_and_corners() {
        let rect = |cx: f64, cy: f64, w: f64, h: f64| -> Shape {
            let (a, b) = (w * 0.5, h * 0.5);
            Shape { name: "P".into(), kind: ShapeKind::Polyline { closed: true }, cx: 0.0, cy: 0.0, angle: 0.0, pts: vec![[cx - a, cy - b], [cx + a, cy - b], [cx + a, cy + b], [cx - a, cy + b]] }
        };
        for apart in [0.0, 600.0] {
            for dia in [6.35, 12.7] {
                for k in 0..5 {
                    let (cx, cy) = (k as f64 * 0.137, k as f64 * 0.171);
                    let mut job = data::sample_job();
                    job.tools[0].dia = dia;
                    job.regions = vec![rect(cx, cy, 76.2, 19.05)];
                    if apart > 0.0 {
                        job.regions.push(rect(apart, apart * 0.5, 19.05, 76.2));
                    }
                    let ctx = Context { job: &job, part_map: None, part_mesh: None };
                    let mut op = data::default_op(OpKind::Pocket, &job);
                    op.tool = 0;
                    op.regions = (0..job.regions.len()).collect();
                    op.depth = 3.0;
                    op.step_down = 3.0;
                    let tp = generate(&ctx, &op);
                    let z = op.top_z - op.depth;
                    let pts: Vec<[f64; 3]> = cut_points(&tp.moves).into_iter().filter(|p| (p[2] - z).abs() < 1e-6 && p[0] < 100.0).collect();
                    let w = pts.iter().map(|p| p[1]).fold(f64::MIN, f64::max) - pts.iter().map(|p| p[1]).fold(f64::MAX, f64::min) + dia;
                    let c = [cx + 38.1 - dia * 0.5, cy + 9.525 - dia * 0.5];
                    let corner = pts.iter().map(|p| (p[0] - c[0]).hypot(p[1] - c[1])).fold(f64::MAX, f64::min);
                    assert!((w - 19.05).abs() < 0.005, "{apart} apart, tool {dia}: cut {w} wide, not 19.05");
                    assert!(corner < 0.005, "{apart} apart, tool {dia}: the corner is cut off by {corner}");
                }
            }
        }
    }

    #[test]
    fn spiral_pocket_and_staying_down() {
        let mut job = data::sample_job();
        job.regions.clear();
        job.regions.push(Shape { name: "R".into(), kind: ShapeKind::Rect { w: 60.0, h: 40.0, r: 0.0 }, cx: 0.0, cy: 0.0, angle: 20.0, pts: vec![] });
        let l = vec![[-30.0, -25.0], [30.0, -25.0], [30.0, -5.0], [-8.0, -5.0], [-8.0, 25.0], [-30.0, 25.0]];
        job.regions.push(Shape { name: "L".into(), kind: ShapeKind::Polyline { closed: true }, cx: 0.0, cy: 0.0, angle: 0.0, pts: l });
        job.regions.push(Shape { name: "C".into(), kind: ShapeKind::Circle { d: 50.0 }, cx: 0.0, cy: 0.0, angle: 0.0, pts: vec![] });
        let ctx = Context { job: &job, part_map: None, part_mesh: None };
        for kind in [OpKind::SpiralPocket, OpKind::Pocket] {
            for region in 0..3 {
                for entry in [EntryKind::Plunge, EntryKind::Ramp, EntryKind::Spiral] {
                    let mut op = data::default_op(kind, &job);
                    op.regions = vec![region];
                    op.depth = 6.0;
                    op.step_down = 2.0;
                    op.entry = entry;
                    let tool = &job.tools[op.tool];
                    let r = tool.radius();
                    let tp = generate(&ctx, &op);
                    assert!(tp.warnings.is_empty(), "{:?}", tp.warnings);
                    let shape = &job.regions[region];
                    // The tool never leaves the pocket, and goes down to all three levels.
                    let pts = cut_points(&tp.moves);
                    for p in &pts {
                        assert!(geom::shape_sdf(shape, p[0], p[1]) >= r - 0.15, "{kind:?} {region}: gouged at {p:?}");
                    }
                    for z in levels(op.top_z, op.top_z - op.depth, op.step_down) {
                        // Every place the tool's centre may be is within its radius of the path at this level.
                        let at: Vec<&[f64; 3]> = pts.iter().filter(|p| (p[2] - z).abs() < 1e-6).collect();
                        let (lo, hi) = geom::shape_bounds(shape);
                        let mut y = lo[1];
                        while y <= hi[1] {
                            let mut x = lo[0];
                            while x <= hi[0] {
                                if geom::shape_sdf(shape, x, y) >= r + 0.3 {
                                    let d = at.iter().map(|p| (p[0] - x).hypot(p[1] - y)).fold(f64::INFINITY, f64::min);
                                    assert!(d <= r + 0.02, "{kind:?} {region} {entry:?}: nothing cut near ({x}, {y}) at {z}: {d}");
                                }
                                x += 1.0;
                            }
                            y += 1.0;
                        }
                    }
                    // Stay down: one way in at the top and one lift at the end, whatever the entry.
                    assert_eq!(tp.moves.iter().filter(|m| m.kind == MoveKind::Retract).count(), 1, "{kind:?} {region} {entry:?} lifts between levels");
                    if kind == OpKind::SpiralPocket && entry == EntryKind::Plunge && region != 1 {
                        // The rectangle and the circle get the round spiral: one unbroken path
                        // from the middle that never steps sideways from one turn to the next. A
                        // step would show as a sharp change of heading; the spiral only turns
                        // gently, but for its tight start and where it nears the wall's corners.
                        let z = op.top_z - op.depth;
                        let m: Vec<[f64; 3]> = tp.moves.iter().filter(|m| m.kind == MoveKind::Cut && (m.p[2] - z).abs() < 1e-6).map(|m| m.p).collect();
                        let mut along = vec![0.0];
                        for j in 1..m.len() {
                            along.push(along[j - 1] + (m[j][0] - m[j - 1][0]).hypot(m[j][1] - m[j - 1][1]));
                        }
                        let total = along[m.len() - 1];
                        let first = m[0];
                        assert!(geom::shape_sdf(shape, first[0], first[1]) > 14.0, "{region}: starts in the middle, not at {first:?}");
                        let mut sharpest: f64 = 0.0;
                        let mut i = 0;
                        for j in 2..m.len() {
                            // Near the wall the path takes the wall's own corners.
                            if along[j] < 30.0 || geom::shape_sdf(shape, m[j][0], m[j][1]) < r + tool.dia * op.stepover_pct / 100.0 + 1.0 {
                                continue;
                            }
                            while along[j] - along[i + 1] >= 1.5 {
                                i += 1;
                            }
                            let a = (m[i + 1][1] - m[i][1]).atan2(m[i + 1][0] - m[i][0]);
                            let b = (m[j][1] - m[j - 1][1]).atan2(m[j][0] - m[j - 1][0]);
                            let mut d = (b - a).abs();
                            if d > std::f64::consts::PI {
                                d = std::f64::consts::TAU - d;
                            }
                            sharpest = sharpest.max(d.to_degrees());
                        }
                        assert!(sharpest < 75.0, "{region}: the spiral turns {sharpest:.0} degrees within 1.5 mm");
                        // Turns are about a stepover apart: the path is not much longer than rings would be.
                        let step = tool.dia * op.stepover_pct / 100.0;
                        let area = if region == 0 { 50.0 * 30.0 } else { std::f64::consts::PI * 20.0 * 20.0 };
                        assert!(total < area / step * 2.2, "{region}: {total:.0} mm of path");
                    }
                }
            }
        }
    }

    #[test]
    fn roughing_stays_down_without_gouging() {
        // Stock with room all round the part, so that what is cut at each level is in one piece.
        let mut job = data::sample_job();
        for k in 0..2 {
            job.stock.min[k] -= 25.0;
            job.stock.size[k] += 50.0;
        }
        let map = part_map(&job, &data::sample_mesh());
        let ctx = Context { job: &job, part_map: Some(&map), part_mesh: None };
        for (kind, offset) in [(OpKind::HRough, false), (OpKind::HRough, true), (OpKind::HFinish, false), (OpKind::Facing, false)] {
            for entry in [EntryKind::Plunge, EntryKind::Ramp, EntryKind::Spiral] {
                let mut op = data::default_op(kind, &job);
                op.offset_pattern = offset;
                op.entry = entry;
                if kind == OpKind::Facing {
                    op.depth = 1.5;
                }
                let tool = &job.tools[op.tool];
                let tp = generate(&ctx, &op);
                let zs: std::collections::BTreeSet<i64> = tp.moves.iter().filter(|m| m.kind == MoveKind::Cut).map(|m| (m.p[2] * 1000.0).round() as i64).collect();
                let lifts = tp.moves.iter().filter(|m| m.kind == MoveKind::Retract && (m.p[2] - tp.moves[0].p[2]).abs() < 1e-6).count();
                println!("{:<22} offset {offset:<5} {entry:?}: {} moves, {} heights, {lifts} lifts to the clearance height", kind.label(), tp.moves.len(), zs.len());
                if kind == OpKind::Facing {
                    assert_eq!(lifts, 1, "facing lifts between levels");
                    continue;
                }
                // Nothing that cuts, links included, goes below where the tool may be.
                // (The offset pattern's rings and the waterlines run along the walls, a fraction of
                // a cell from them: for those, a point counts as clear when a cell next to it is.
                // That is a third of a millimetre sideways, inside the stock left on the walls.)
                let tip = tip_grid(&map, tool, op.leave_stock, op.depth);
                let may = |p: &[f64; 3]| -> f64 {
                    if !offset && kind != OpKind::HFinish {
                        return tip.sample(p[0], p[1]);
                    }
                    let mut low = f64::INFINITY;
                    for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (0.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)] {
                        low = low.min(crate::ops3d::cell(&tip, &tip.v, p[0] + dx * tip.h, p[1] + dy * tip.h));
                    }
                    low
                };
                for p in cut_points(&tp.moves) {
                    assert!(p[2] >= may(&p) - 0.05, "{kind:?} offset {offset} {entry:?}: gouged at {p:?} (may be at {})", may(&p));
                }
                // Fewer lifts than levels: the tool does not come up after each one.
                if kind == OpKind::HRough {
                    let n = levels(op.top_z, op.depth, op.step_down).len();
                    assert!(n >= 3 && lifts <= if offset { n / 2 } else { 2 }, "{kind:?} offset {offset} {entry:?}: {lifts} lifts for {n} levels");
                }
            }
        }
    }

    #[test]
    fn parallel_passes_start_and_end_on_the_part() {
        let job = data::sample_job();
        let map = part_map(&job, &data::sample_mesh());
        let ctx = Context { job: &job, part_map: Some(&map), part_mesh: None };
        let op = data::default_op(OpKind::ParallelFinish, &job);
        let tp = generate(&ctx, &op);
        let on_part = |p: [f64; 3]| crate::ops3d::cell(&map, &map.v, p[0], p[1]) > -1.0e8;
        let cuts = tp.moves.iter().filter(|m| cutting(m)).count();
        assert!(cuts > 100);
        for m in &tp.moves {
            assert!(on_part(m.p), "the tool is off the part at {:?} ({:?})", m.p, m.kind);
        }
        // Limited to a region: the tool is never outside it, at the clearance height either.
        let mut job = job.clone();
        job.regions.push(Shape { name: "B".into(), kind: ShapeKind::Rect { w: 30.0, h: 20.0, r: 0.0 }, cx: 0.0, cy: 0.0, angle: 0.0, pts: vec![] });
        let mut op = op.clone();
        op.containment = vec![job.regions.len() - 1];
        let ctx = Context { job: &job, part_map: Some(&map), part_mesh: None };
        let tp = generate(&ctx, &op);
        assert!(tp.moves.iter().filter(|m| cutting(m)).count() > 50);
        for m in &tp.moves {
            assert!(m.p[0].abs() <= 15.0 + 0.3 && m.p[1].abs() <= 10.0 + 0.3, "outside the boundary at {:?} ({:?})", m.p, m.kind);
        }
    }

    #[test]
    fn mach3_goes_to_the_start_at_the_top_of_its_travel() {
        let mut job = data::sample_job();
        job.post = PostKind::Mach3;
        let ctx = Context { job: &job, part_map: None, part_mesh: None };
        let op = data::default_op(OpKind::Facing, &job);
        let tp = generate(&ctx, &op);
        let first = tp.moves[0].p;
        job.ops = vec![op];
        let g = crate::post::post(&job, &[(0, tp)]);
        let lines: Vec<&str> = g.lines().collect();
        let i = lines.iter().position(|l| l.starts_with("G53")).expect("a machine-coordinate move");
        let k = 1.0 / job.units.factor();
        assert_eq!(lines[i], "G53 G00 Z-0.5");
        assert!(lines[i + 1].starts_with("G00 X") && !lines[i + 1].contains('Z'), "{}", lines[i + 1]);
        assert!(lines[i + 2].starts_with("G00 Z") && (lines[i + 2][5..].parse::<f64>().unwrap() - first[2] * k).abs() < 1e-3, "{}", lines[i + 2]);
        // Nothing moves before it.
        assert!(lines[..i].iter().all(|l| !l.contains('X') && !l.contains('Z')), "{:?}", &lines[..i]);
    }

    #[test]
    fn every_operation_makes_a_path() {
        let mut job = data::sample_job();
        job.regions.push(Shape { name: "P".into(), kind: ShapeKind::Rect { w: 40.0, h: 30.0, r: 0.0 }, cx: 0.0, cy: 0.0, angle: 15.0, pts: vec![] });
        job.regions.push(Shape { name: "S".into(), kind: ShapeKind::Slot { len: 30.0, w: 8.0 }, cx: 0.0, cy: -20.0, angle: 0.0, pts: vec![] });
        let map = part_map(&job, &data::sample_mesh());
        let ctx = Context { job: &job, part_map: Some(&map), part_mesh: None };
        let n = job.regions.len();
        for kind in OpKind::ALL {
            let mut op = data::default_op(kind, &job);
            if kind.uses_regions() {
                op.regions = match kind {
                    OpKind::Drill | OpKind::Tap | OpKind::HoleProfile | OpKind::HolePocket | OpKind::ThreadMill => vec![1, 2],
                    OpKind::Between2 => vec![0, n - 2],
                    OpKind::Slot => vec![n - 1],
                    _ => vec![n - 2],
                };
            }
            let t0 = std::time::Instant::now();
            let tp = generate(&ctx, &op);
            let cuts = tp.moves.iter().filter(|m| m.kind == MoveKind::Cut || m.kind == MoveKind::Plunge).count();
            println!("{:<28} {:>7} moves {:>6.0} ms {:?}", kind.label(), tp.moves.len(), t0.elapsed().as_secs_f64() * 1000.0, tp.warnings);
            assert!(cuts > 0, "{:?} produced no cutting moves: {:?}", kind, tp.warnings);
            for m in &tp.moves {
                assert!(m.p.iter().all(|v| v.is_finite()), "{:?} produced a bad point", kind);
            }
        }
    }
}
