//! Material-removal simulation on a Z-map (a height per grid cell of the stock), and the
//! player that runs it at a chosen pace: real cutting time, a number of moves, or a distance.

use crate::dexel::{CutMove, Cutter, TriDexel, RUB};
use crate::model::{Job, OpKind, Tool};
use crate::toolpath::{MoveKind, Toolpath, RAPID_RATE};
use serde::{Deserialize, Serialize};

/// How fine the simulated stock is: grid cells across its longest side.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Quality {
    #[default]
    Standard,
    Medium,
    Fine,
    SuperFine,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Quality::Standard, Quality::Medium, Quality::Fine, Quality::SuperFine];
    pub fn cells(self) -> f64 {
        match self {
            Quality::Standard => 320.0,
            Quality::Medium => 640.0,
            Quality::Fine => 1100.0,
            Quality::SuperFine => 2200.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Quality::Standard => "Standard",
            Quality::Medium => "Medium",
            Quality::Fine => "Fine",
            Quality::SuperFine => "Super fine",
        }
    }
}

/// How the stock is held while it is cut.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Model {
    /// One height per grid cell: quick, but blind to undercuts and to what is under a floor.
    #[default]
    ZMap,
    /// Rays through the stock along X, Y and Z: undercuts, through holes, crisp walls.
    TriDexel,
}

impl Model {
    pub fn label(self) -> &'static str {
        match self {
            Model::ZMap => "Height map",
            Model::TriDexel => "Solid (tri-dexel)",
        }
    }
}

pub struct ZMap {
    pub x0: f64,
    pub y0: f64,
    pub h: f64,
    pub nx: usize,
    pub ny: usize,
    pub top: f64,
    pub bottom: f64,
    pub z: Vec<f32>,
    /// What cut each cell last: 0 nothing, else the operation's place in the job plus one, with
    /// `RUB` added where the shank went through material or along the top of a wall.
    pub tag: Vec<u16>,
    pub version: u64,
    /// Cells changed since `take_dirty` (i0, j0, i1, j1, inclusive).
    dirty: Option<(usize, usize, usize, usize)>,
}

impl ZMap {
    pub fn with_quality(job: &Job, quality: Quality) -> ZMap {
        let s = &job.stock;
        let span = s.size[0].max(s.size[1]);
        let h = (span / quality.cells()).max(0.02);
        let nx = (s.size[0] / h).round().max(2.0) as usize;
        let ny = (s.size[1] / h).round().max(2.0) as usize;
        let hx = s.size[0] / nx as f64;
        let hy = s.size[1] / ny as f64;
        let h = hx.max(hy);
        ZMap {
            x0: s.min[0] + hx * 0.5,
            y0: s.min[1] + hy * 0.5,
            h,
            nx,
            ny,
            top: s.top(),
            bottom: s.min[2],
            z: vec![s.top() as f32; nx * ny],
            tag: vec![0; nx * ny],
            version: 0,
            dirty: None,
        }
    }

    /// The cells changed since the last call (i0, j0, i1, j1, inclusive), if any.
    #[allow(dead_code)]
    pub fn take_dirty(&mut self) -> Option<(usize, usize, usize, usize)> {
        self.dirty.take()
    }

    /// Remove material swept by the tool from `a` to `b` (tool tip positions).
    pub fn sweep(&mut self, tool: &Tool, a: [f64; 3], b: [f64; 3]) {
        self.sweep_tagged(tool, a, b, 1)
    }

    /// `sweep`, marking the cells it cuts with `tag` (the operation's place in the job plus one).
    pub fn sweep_tagged(&mut self, tool: &Tool, a: [f64; 3], b: [f64; 3], tag: u16) {
        // Quick reject: whole move above the stock.
        if a[2].min(b[2]) >= self.top {
            return;
        }
        let r = tool.radius();
        // Above this height over the tip the tool is shank, which rubs instead of cutting.
        let shank_from = if tool.flute_len > 0.0 && tool.flute_len < tool.stickout() - 1e-9 { tool.flute_len } else { f64::INFINITY };
        // A shank as wide as the cutter slides along the wall the flutes cut: the cells just
        // outside the cut, where they stand higher than the flutes reach, are the top of that wall.
        let ring = if shank_from.is_finite() && tool.shank_radius() >= r - 1e-9 { self.h * 1.5 } else { 0.0 };
        let reach = r + ring;
        let len2 = (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
        // The cutter's shape, taken out of the loops: height above the tip at distance d from the axis.
        let (rc, vbit, vt) = (tool.eff_corner(), tool.kind == crate::model::ToolKind::VBit, tool.half_tan());
        let flat = r - rc;
        let ball = !vbit && rc > 0.0 && flat < 1e-9;
        let profile = |d: f64| -> f64 {
            if vbit {
                d / vt
            } else if d <= flat {
                0.0
            } else {
                let e = (d - flat).min(rc);
                rc - (rc * rc - e * e).max(0.0).sqrt()
            }
        };
        // Each cell takes the cutter height at the nearest point of the move, which is exact for a
        // level move. A sloped move is cut into pieces that each drop at most half a cell; a
        // straight plunge only matters at its lowest point.
        let (a, b, pieces) = if len2 < 1e-18 {
            let low = if a[2] < b[2] { a } else { b };
            (low, low, 1)
        } else if ball {
            // A ball on a sloped move is worked out exactly, in one piece (below).
            (a, b, 1)
        } else {
            (a, b, (((a[2] - b[2]).abs() / (self.h * 0.5)).ceil() as usize).max(1))
        };
        let mut changed: Option<(usize, usize, usize, usize)> = None;
        let lerp = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
        for k in 0..pieces {
            let (p, q) = (lerp(k as f64 / pieces as f64), lerp((k + 1) as f64 / pieces as f64));
            if p[2].min(q[2]) >= self.top {
                continue;
            }
            let (ex, ey, ez) = (q[0] - p[0], q[1] - p[1], q[2] - p[2]);
            let e2 = ex * ex + ey * ey;
            let h = self.h;
            let cell_of = move |v: f64, o: f64| (v - o) / h;
            let i0 = (cell_of(p[0].min(q[0]) - reach, self.x0).floor().max(0.0)) as usize;
            let j0 = (cell_of(p[1].min(q[1]) - reach, self.y0).floor().max(0.0)) as usize;
            let i1 = (cell_of(p[0].max(q[0]) + reach, self.x0).ceil()).min(self.nx as f64 - 1.0);
            let j1 = (cell_of(p[1].max(q[1]) + reach, self.y0).ceil()).min(self.ny as f64 - 1.0);
            if i1 < i0 as f64 || j1 < j0 as f64 {
                continue;
            }
            let (i1, j1) = (i1 as usize, j1 as usize);
            let floor = self.bottom as f32 - 0.001;
            for j in j0..=j1 {
                let y = self.y0 + j as f64 * self.h;
                let row = j * self.nx;
                for i in i0..=i1 {
                    let x = self.x0 + i as f64 * self.h;
                    // Where the tip is when it is nearest to this cell, and how far off that is.
                    let t = if e2 > 0.0 { (((x - p[0]) * ex + (y - p[1]) * ey) / e2).clamp(0.0, 1.0) } else { 0.0 };
                    let (cx, cy) = (p[0] + ex * t - x, p[1] + ey * t - y);
                    let d2 = cx * cx + cy * cy;
                    let tip = p[2] + ez * t;
                    let mut mark = |i: usize, j: usize| {
                        changed = Some(match changed {
                            Some((a0, b0, a1, b1)) => (a0.min(i), b0.min(j), a1.max(i), b1.max(j)),
                            None => (i, j, i, j),
                        });
                    };
                    if d2 > r * r {
                        if ring > 0.0 && d2 <= reach * reach && self.z[row + i] as f64 > tip + shank_from + 1e-6 && self.tag[row + i] & RUB == 0 {
                            self.tag[row + i] |= RUB;
                            mark(i, j);
                        }
                        continue;
                    }
                    let zc = if ball && e2 > 0.0 && ez != 0.0 {
                        // A ball of radius r going down a slope: along the move (u, from 0 to its
                        // length) the ball's surface over this cell is lowest where the slope of
                        // the move and the slope of the ball cancel. w: the cell's distance from
                        // the line of the move; uc: where along the line the cell is.
                        let len = e2.sqrt();
                        let (ox, oy) = (x - p[0], y - p[1]);
                        let uc = (ox * ex + oy * ey) / len;
                        let w2 = (ox * ox + oy * oy - uc * uc).max(0.0);
                        let rho2 = r * r - w2;
                        if rho2 <= 0.0 {
                            continue;
                        }
                        let s = ez / len;
                        let u = (uc - s * (rho2 / (1.0 + s * s)).sqrt()).clamp(0.0, len);
                        let under = rho2 - (u - uc) * (u - uc);
                        if under < 0.0 {
                            continue;
                        }
                        (p[2] + s * u + r - under.sqrt()) as f32
                    } else {
                        (tip + profile(d2.sqrt())) as f32
                    };
                    let cell = &mut self.z[row + i];
                    if zc < *cell {
                        // Material above the flutes went too: the shank ploughed through it.
                        let rubbed = *cell as f64 > tip + shank_from + 1e-6;
                        *cell = zc.max(floor);
                        self.tag[row + i] = if rubbed { tag | RUB } else { tag };
                        mark(i, j);
                    }
                }
            }
        }
        if let Some((i0, j0, i1, j1)) = changed {
            self.dirty = Some(match self.dirty {
                Some((a0, b0, a1, b1)) => (a0.min(i0), b0.min(j0), a1.max(i1), b1.max(j1)),
                None => (i0, j0, i1, j1),
            });
        }
        self.version += 1;
    }


    pub fn is_cut(&self, i: usize, j: usize) -> bool {
        (self.z[j * self.nx + i] as f64) < self.top - 1e-3
    }
}

/// How far one simulation step goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Machine time in seconds, at the programmed feeds (rapids at the rapid rate).
    Seconds(f64),
    /// A number of toolpath moves.
    Moves(f64),
    /// Tool travel in mm.
    Distance(f64),
    /// Everything that is left.
    ToEnd,
}

/// Runs the operations' toolpaths through a Z-map, stopping anywhere, even part-way along a move.
pub struct Player {
    /// The height map (left uncut when the solid model is in use).
    pub zmap: ZMap,
    /// The solid model, when that is what the simulation runs on.
    pub dexel: Option<TriDexel>,
    /// Position in the list of toolpaths given to `advance`.
    pub op_i: usize,
    /// The move being travelled (its end point index) and how far along it (0..1).
    pub mv_i: usize,
    pub frac: f64,
    /// Machine time and tool travel so far.
    pub elapsed: f64,
    pub travelled: f64,
    /// Where the tool tip is.
    pub pos: Option<[f64; 3]>,
    pub done: bool,
}

impl Player {
    pub fn with_model(job: &Job, quality: Quality, model: Model) -> Player {
        let (zmap, dexel) = match model {
            Model::ZMap => (ZMap::with_quality(job, quality), None),
            Model::TriDexel => (ZMap::with_quality(job, Quality::Standard), Some(TriDexel::new(job, quality))),
        };
        Player { zmap, dexel, op_i: 0, mv_i: 1, frac: 0.0, elapsed: 0.0, travelled: 0.0, pos: None, done: false }
    }

    /// Advance through `paths` (operation index and toolpath, in machining order).
    pub fn advance(&mut self, job: &Job, paths: &[(usize, &Toolpath)], step: Step) {
        // The solid model takes its moves in one go at the end, spread over the processor's cores.
        let mut cuts: Vec<CutMove> = vec![];
        self.travel(job, paths, step, &mut cuts);
        if let Some(d) = self.dexel.as_mut() {
            if !cuts.is_empty() {
                let cutters: Vec<Cutter> = job.tools.iter().map(|t| Cutter::new(t, job.holder_of(t))).collect();
                d.cut(&cutters, &cuts);
            }
        }
    }

    fn travel(&mut self, job: &Job, paths: &[(usize, &Toolpath)], step: Step, cuts: &mut Vec<CutMove>) {
        let mut budget = match step {
            Step::Seconds(v) | Step::Moves(v) | Step::Distance(v) => v.max(0.0),
            Step::ToEnd => f64::INFINITY,
        };
        while self.op_i < paths.len() {
            let (oi, tp) = paths[self.op_i];
            let (Some(op), true) = (job.ops.get(oi), self.mv_i < tp.moves.len()) else {
                self.next_op();
                continue;
            };
            let Some(tool) = job.tools.get(op.tool) else {
                self.next_op();
                continue;
            };
            if budget <= 0.0 {
                return;
            }
            let (a, b) = (tp.moves[self.mv_i - 1].p, tp.moves[self.mv_i].p);
            let kind = tp.moves[self.mv_i].kind;
            let len = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            let rate = match kind {
                MoveKind::Rapid | MoveKind::Retract => RAPID_RATE,
                MoveKind::Plunge => op.plunge_feed.max(1.0),
                MoveKind::Cut | MoveKind::Span => op.feed.max(1.0),
            };
            let secs = len / rate * 60.0;
            let left = 1.0 - self.frac;
            // What the rest of this move costs, in the step's own unit.
            let cost = match step {
                Step::Seconds(_) => secs * left,
                Step::Moves(_) => left,
                Step::Distance(_) => len * left,
                Step::ToEnd => 0.0,
            };
            let go = if cost <= budget || cost <= 0.0 { left } else { left * budget / cost };
            budget -= cost.min(budget);
            let lerp = |t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
            let (from, to) = (lerp(self.frac), lerp(self.frac + go));
            if !(kind == MoveKind::Rapid && a[2].min(b[2]) >= self.zmap.top) {
                let tag = (oi + 1).min(0x7ffe) as u16;
                if self.dexel.is_some() {
                    cuts.push(CutMove { cutter: op.tool, a: from, b: to, tag });
                } else {
                    self.zmap.sweep_tagged(tool, from, to, tag);
                }
            }
            self.elapsed += secs * go;
            self.travelled += len * go;
            self.pos = Some(to);
            self.frac += go;
            if self.frac >= 1.0 - 1e-12 {
                self.mv_i += 1;
                self.frac = 0.0;
                if self.mv_i >= tp.moves.len() {
                    // Dwell at the bottom of drilled holes counts as machining time.
                    if op.kind == OpKind::Drill {
                        self.elapsed += op.dwell * tp.holes.len() as f64;
                    }
                    self.next_op();
                }
            }
        }
        self.done = true;
    }

    fn next_op(&mut self) {
        self.op_i += 1;
        self.mv_i = 1;
        self.frac = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::sample_job;

    #[test]
    fn the_height_map_remembers_who_cut_and_where_the_shank_rubbed() {
        let mut job = sample_job();
        job.stock.min = [0.0, 0.0, 0.0];
        job.stock.size = [60.0, 40.0, 20.0];
        let tool = Tool { dia: 6.0, flute_len: 5.0, length: 60.0, ..job.tools[0].clone() };
        let mut z = ZMap::with_quality(&job, Quality::Standard);
        let at = |z: &ZMap, x: f64, y: f64| {
            let (i, j) = (((x - z.x0) / z.h).round() as usize, ((y - z.y0) / z.h).round() as usize);
            (z.z[j * z.nx + i], z.tag[j * z.nx + i])
        };
        // 5 deep with 5 of flutes: operation 1's floor, nothing rubbed.
        z.sweep_tagged(&tool, [-10.0, 20.0, 15.0], [70.0, 20.0, 15.0], 1);
        assert_eq!(at(&z, 30.0, 20.0).1, 1);
        assert_eq!(at(&z, 30.0, 23.0 + z.h).1, 0);
        // Down to 10 deep: operation 2's floor; the top of the wall beside it was rubbed.
        z.sweep_tagged(&tool, [-10.0, 20.0, 10.0], [70.0, 20.0, 10.0], 2);
        assert_eq!(at(&z, 30.0, 20.0), (10.0, 2));
        assert_eq!(at(&z, 30.0, 23.0 + z.h).1, RUB);
        assert_eq!(at(&z, 30.0, 23.0 + 4.0 * z.h).1, 0);
        // All 12 in one pass somewhere else: the shank went through material.
        z.sweep_tagged(&tool, [30.0, 5.0, 8.0], [30.0, 5.0, 8.0], 3);
        assert_eq!(at(&z, 30.0, 5.0).1, 3 | RUB);
    }
}
