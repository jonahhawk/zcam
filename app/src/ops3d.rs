//! 3 axis operations on the part height map (beyond horizontal roughing and parallel finishing).

use crate::geom::{self, Grid};
use crate::model::*;
use crate::toolpath::{levels, runs_on_row, simplify3, stock_rows, surface_row, tip_grid, Builder, MoveKind, Toolpath};
use rayon::prelude::*;
use std::f64::consts::TAU;

/// Value of a per-cell array at the cell nearest (x, y).
#[inline]
pub(crate) fn cell(g: &Grid, v: &[f64], x: f64, y: f64) -> f64 {
    let i = (((x - g.x0) / g.h).round().max(0.0) as usize).min(g.nx - 1);
    let j = (((y - g.y0) / g.h).round().max(0.0) as usize).min(g.ny - 1);
    v[j * g.nx + i]
}

fn in_stock(job: &Job, x: f64, y: f64) -> bool {
    let s = &job.stock;
    x >= s.min[0] - 1e-6 && y >= s.min[1] - 1e-6 && x <= s.min[0] + s.size[0] + 1e-6 && y <= s.min[1] + s.size[1] + 1e-6
}

/// Project a 2D polyline onto the surface (densified, simplified).
fn project(xy: &[[f64; 2]], closed: bool, tip: &Grid, top: f64) -> Vec<[f64; 3]> {
    let mut pts = vec![];
    let n = xy.len();
    if n == 0 {
        return pts;
    }
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let (a, c) = (xy[i], xy[(i + 1) % n]);
        let len = (a[0] - c[0]).hypot(a[1] - c[1]);
        let m = (len / (tip.h * 0.5)).ceil().max(1.0) as usize;
        for k in 0..m {
            let t = k as f64 / m as f64;
            let (x, y) = (a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t);
            pts.push([x, y, tip.sample(x, y).min(top)]);
        }
    }
    let last = if closed { xy[0] } else { xy[n - 1] };
    pts.push([last[0], last[1], tip.sample(last[0], last[1]).min(top)]);
    simplify3(&pts, 0.005)
}

/// Split a 3D path into the stretches where `keep` holds.
fn split3(pts: &[[f64; 3]], keep: &dyn Fn(f64, f64) -> bool) -> Vec<Vec<[f64; 3]>> {
    let mut out = vec![];
    let mut cur: Vec<[f64; 3]> = vec![];
    for p in pts {
        if keep(p[0], p[1]) {
            cur.push(*p);
        } else if !cur.is_empty() {
            if cur.len() > 1 {
                out.push(std::mem::take(&mut cur));
            }
            cur.clear();
        }
    }
    if cur.len() > 1 {
        out.push(cur);
    }
    out
}

/// Densify a polyline (so `split3` can cut it finely).
fn densify(xy: &[[f64; 2]], closed: bool, h: f64) -> Vec<[f64; 2]> {
    let n = xy.len();
    let mut out = vec![];
    if n == 0 {
        return out;
    }
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let (a, c) = (xy[i], xy[(i + 1) % n]);
        let m = ((a[0] - c[0]).hypot(a[1] - c[1]) / h).ceil().max(1.0) as usize;
        for k in 0..m {
            let t = k as f64 / m as f64;
            out.push([a[0] + (c[0] - a[0]) * t, a[1] + (c[1] - a[1]) * t]);
        }
    }
    out.push(if closed { xy[0] } else { xy[n - 1] });
    out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn generate(
    b: &mut Builder,
    tp: &mut Toolpath,
    job: &Job,
    map: &Grid,
    tool: &Tool,
    ref_tool: Option<&Tool>,
    op: &Operation,
    step: f64,
    tip: &Grid,
    regions: &[&Shape],
) {
    let top = op.top_z;
    let hop = step * 3.0;
    match op.kind {
        OpKind::PlungeRough | OpKind::PlungeReRough => {
            let rtip = if op.kind == OpKind::PlungeReRough { ref_tool.map(|rt| tip_grid(map, rt, op.leave_stock, op.depth)) } else { None };
            let rows = stock_rows(job, step, op.angle);
            let above = job.stock.top() + 1.0;
            for (ri, row) in rows.iter().enumerate() {
                let len = (row[0][0] - row[1][0]).hypot(row[0][1] - row[1][1]);
                let n = (len / step).floor() as usize;
                let mut pts: Vec<[f64; 2]> = (0..=n)
                    .map(|k| {
                        let t = if n == 0 { 0.5 } else { k as f64 / n as f64 };
                        [row[0][0] + (row[1][0] - row[0][0]) * t, row[0][1] + (row[1][1] - row[0][1]) * t]
                    })
                    .collect();
                if ri % 2 == 1 {
                    pts.reverse();
                }
                for p in pts {
                    let z = tip.sample(p[0], p[1]).min(top);
                    if z >= top - 1e-6 {
                        continue;
                    }
                    if let Some(r) = &rtip {
                        if r.sample(p[0], p[1]) <= z + 0.05 {
                            continue;
                        }
                    }
                    b.enter(p[0], p[1], z, above);
                    b.push(MoveKind::Retract, [p[0], p[1], above]);
                }
            }
        }
        OpKind::HFinish => {
            let slope = geom::slope_deg(tip);
            let mut g = Grid { x0: tip.x0, y0: tip.y0, h: tip.h, nx: tip.nx, ny: tip.ny, v: vec![0.0; tip.v.len()] };
            let hi = tip.v.iter().cloned().fold(f64::MIN, f64::max).min(top);
            let keep = |x: f64, y: f64| in_stock(job, x, y) && cell(tip, &slope, x, y) >= op.slope_min;
            for z in levels(hi, op.depth + 0.01, op.step_down) {
                for (k, v) in g.v.iter_mut().enumerate() {
                    let (i, j) = (k % tip.nx, k / tip.nx);
                    *v = if i == 0 || j == 0 || i == tip.nx - 1 || j == tip.ny - 1 { -1.0 } else { z - tip.v[k] };
                }
                for mut l in geom::contours(&g, 0.0) {
                    if !op.climb {
                        l.reverse();
                    }
                    let d = densify(&l, true, tip.h);
                    let pts: Vec<[f64; 3]> = d.iter().map(|p| [p[0], p[1], z]).collect();
                    for run in split3(&pts, &keep) {
                        b.follow(tip, &simplify3(&run, 0.005), 1.0, hop);
                    }
                }
            }
        }
        OpKind::Radial => {
            let s = &job.stock;
            let c = regions.first().map(|r| [r.cx, r.cy]).unwrap_or([s.min[0] + s.size[0] * 0.5, s.min[1] + s.size[1] * 0.5]);
            let rmax = s.size[0].hypot(s.size[1]);
            let n = (360.0 / op.angle_step.max(0.2)).round().max(4.0) as usize;
            for k in 0..n {
                let a = TAU * k as f64 / n as f64;
                let far = [c[0] + rmax * a.cos(), c[1] + rmax * a.sin()];
                let (p, q) = if k % 2 == 0 { (c, far) } else { (far, c) };
                for r in runs_on_row(p, q, tip.h, &|x, y| in_stock(job, x, y)) {
                    b.follow(tip, &surface_row(r[0], r[1], tip, top), 2.0, hop);
                }
            }
        }
        OpKind::Spiral => {
            let s = &job.stock;
            let c = regions.first().map(|r| [r.cx, r.cy]).unwrap_or([s.min[0] + s.size[0] * 0.5, s.min[1] + s.size[1] * 0.5]);
            let rmax = 0.5 * s.size[0].hypot(s.size[1]) + step;
            let mut xy = vec![];
            let mut a: f64 = 0.0;
            loop {
                let r = step * a / TAU;
                if r > rmax {
                    break;
                }
                xy.push([c[0] + r * a.cos(), c[1] + r * a.sin()]);
                a += (tip.h * 0.5) / r.max(tip.h);
            }
            let pts: Vec<[f64; 3]> = xy.iter().map(|p| [p[0], p[1], tip.sample(p[0], p[1]).min(top)]).collect();
            for run in split3(&pts, &|x, y| in_stock(job, x, y)) {
                b.follow(tip, &simplify3(&run, 0.005), 2.0, hop);
            }
        }
        OpKind::Pencil => {
            // Valleys: where the tool touches two walls the tip surface folds sharply.
            let (nx, ny, h) = (tip.nx, tip.ny, tip.h);
            let fold: Vec<f64> = (0..nx * ny)
                .into_par_iter()
                .map(|k| {
                    let (i, j) = (k % nx, k / nx);
                    if i < 2 || j < 2 || i + 2 >= nx || j + 2 >= ny || tip.v[k] <= op.depth + 0.01 {
                        return 0.0;
                    }
                    let c = tip.v[k];
                    let mut best: f64 = 0.0;
                    for (di, dj, s) in [(2isize, 0isize, 2.0), (0, 2, 2.0), (2, 2, 2.0 * 2f64.sqrt()), (2, -2, 2.0 * 2f64.sqrt())] {
                        let a = tip.v[((j as isize + dj) as usize) * nx + (i as isize + di) as usize];
                        let bb = tip.v[((j as isize - dj) as usize) * nx + (i as isize - di) as usize];
                        best = best.max((a + bb - 2.0 * c) / (s * h));
                    }
                    best
                })
                .collect();
            let thr = (PENCIL_ANGLE_DEG.to_radians()).tan();
            let g = Grid { x0: tip.x0, y0: tip.y0, h, nx, ny, v: fold.iter().map(|&f| if f > thr { 1.0 } else { 0.0 }).collect() };
            let mut count = 0;
            for l in geom::contours(&g, 0.5) {
                if l.len() < 4 {
                    continue;
                }
                let pts = project(&l, true, tip, top);
                for run in split3(&pts, &|x, y| in_stock(job, x, y)) {
                    b.follow(tip, &run, 2.0, hop);
                    count += 1;
                }
            }
            if count == 0 {
                tp.warnings.push("No valleys found for this tool".into());
            }
        }
        OpKind::Valley => {
            let Some(rt) = ref_tool else { return };
            let rtip = tip_grid(map, rt, op.leave_stock, op.depth);
            // Lowest point of the larger tool's envelope at each cell, compared with the part.
            let (nx, ny, h) = (tip.nx, tip.ny, tip.h);
            let n = (rt.radius() / h).ceil() as isize;
            let mut ker = vec![];
            for dj in -n..=n {
                for di in -n..=n {
                    let d = ((di * di + dj * dj) as f64).sqrt() * h;
                    if d <= rt.radius() {
                        ker.push((di, dj, rt.profile(d)));
                    }
                }
            }
            let rest: Vec<bool> = (0..nx * ny)
                .into_par_iter()
                .map(|k| {
                    let (i, j) = ((k % nx) as isize, (k / nx) as isize);
                    let part = map.v[k].max(op.depth);
                    if part <= op.depth + 0.01 {
                        return false;
                    }
                    let mut env = f64::MAX;
                    for &(di, dj, lift) in &ker {
                        let (a, c) = (i + di, j + dj);
                        if a < 0 || c < 0 || a >= nx as isize || c >= ny as isize {
                            continue;
                        }
                        env = env.min(rtip.v[(c as usize) * nx + a as usize] + lift);
                    }
                    env - part - op.leave_stock > VALLEY_TOL
                })
                .collect();
            if !rest.iter().any(|&r| r) {
                tp.warnings.push("The previous tool left no valleys".into());
                return;
            }
            let d = geom::distance_to(&rest, nx, ny);
            let r_s = tool.radius();
            let keep = |x: f64, y: f64| in_stock(job, x, y) && cell(tip, &d, x, y) * h <= r_s;
            for (ri, row) in stock_rows(job, step, op.angle).iter().enumerate() {
                let (mut a, mut c) = (row[0], row[1]);
                if ri % 2 == 1 {
                    std::mem::swap(&mut a, &mut c);
                }
                for r in runs_on_row(a, c, h, &keep) {
                    b.follow(tip, &surface_row(r[0], r[1], tip, top), 2.0, hop);
                }
            }
        }
        OpKind::ClearFlats => {
            let slope = geom::slope_deg(tip);
            let mut hist: std::collections::BTreeMap<i64, usize> = Default::default();
            for (k, &z) in tip.v.iter().enumerate() {
                let (i, j) = (k % tip.nx, k / tip.nx);
                let (x, y) = (tip.x(i), tip.y(j));
                if slope[k] < 0.5 && z < top - 0.01 && in_stock(job, x, y) {
                    *hist.entry((z * 100.0).round() as i64).or_default() += 1;
                }
            }
            let min_cells = ((std::f64::consts::PI * tool.radius().powi(2)) / (tip.h * tip.h)).max(4.0) as usize;
            let flats: Vec<f64> = hist.iter().rev().filter(|(_, &c)| c >= min_cells).map(|(&z, _)| z as f64 / 100.0).collect();
            if flats.is_empty() {
                tp.warnings.push("No flat areas found".into());
            }
            for z in flats {
                let ok = |x: f64, y: f64| in_stock(job, x, y) && (tip.sample(x, y) - z).abs() <= 0.02;
                for (ri, row) in stock_rows(job, step, op.angle).iter().enumerate() {
                    let (mut a, mut c) = (row[0], row[1]);
                    if ri % 2 == 1 {
                        std::mem::swap(&mut a, &mut c);
                    }
                    for r in runs_on_row(a, c, tip.h, &ok) {
                        b.hop(tip, [r[0][0], r[0][1], z], 2.0, hop);
                        b.cut(r[1][0], r[1][1], z);
                    }
                }
            }
        }
        OpKind::CurveMachining => {
            for s in regions {
                let pts = project(&geom::shape_outline(s), s.closed(), tip, top);
                b.follow(tip, &pts, 2.0, hop);
            }
        }
        OpKind::Between2 => {
            if regions.len() < 2 {
                tp.warnings.push("Pick two regions (curves)".into());
                return;
            }
            let n = 256;
            let mut a = geom::resample_closed(&geom::shape_outline(regions[0]), n);
            let mut c = geom::resample_closed(&geom::shape_outline(regions[1]), n);
            if geom::signed_area(&a) < 0.0 {
                a.reverse();
            }
            if geom::signed_area(&c) < 0.0 {
                c.reverse();
            }
            let k0 = (0..n).min_by(|&i, &j| {
                let di = (c[i][0] - a[0][0]).hypot(c[i][1] - a[0][1]);
                let dj = (c[j][0] - a[0][0]).hypot(c[j][1] - a[0][1]);
                di.partial_cmp(&dj).unwrap()
            });
            c.rotate_left(k0.unwrap_or(0));
            let gap = (0..n).map(|i| (a[i][0] - c[i][0]).hypot(a[i][1] - c[i][1])).fold(0.0, f64::max);
            let passes = (gap / step).ceil().max(1.0) as usize;
            for k in 0..=passes {
                let t = k as f64 / passes as f64;
                let l: Vec<[f64; 2]> = (0..n).map(|i| [a[i][0] + (c[i][0] - a[i][0]) * t, a[i][1] + (c[i][1] - a[i][1]) * t]).collect();
                let mut pts = project(&l, true, tip, top);
                if !op.climb {
                    pts.reverse();
                }
                b.follow(tip, &pts, 2.0, hop);
            }
        }
        OpKind::Offset3DPocket | OpKind::Offset3DProfile | OpKind::ProjPocket => {
            let Some(f) = geom::region_field(regions, step * op.passes.max(1) as f64 + tool.dia + 4.0, 700) else { return };
            match op.kind {
                OpKind::Offset3DPocket => {
                    let mut off: f64 = 0.0;
                    for _ in 0..4000 {
                        let ls = geom::contours(&f, off.max(f.h * 0.1));
                        if ls.is_empty() {
                            break;
                        }
                        for mut l in ls {
                            if !op.climb {
                                l.reverse();
                            }
                            b.follow(tip, &project(&l, true, tip, top), 2.0, hop);
                        }
                        off += step;
                    }
                }
                OpKind::Offset3DProfile => {
                    // Passes outside the curves working in to them, or inside them working out to them.
                    let neg = crate::toolpath::negated(&f);
                    let field = if op.side == crate::model::Side::Inside { &f } else { &neg };
                    for k in (0..op.passes.max(1)).rev() {
                        for mut l in geom::contours(field, (k as f64 * step).max(f.h * 0.1)) {
                            if !op.climb {
                                l.reverse();
                            }
                            b.follow(tip, &project(&l, true, tip, top), 2.0, hop);
                        }
                    }
                }
                _ => {
                    let inside = |x: f64, y: f64| f.sample(x, y) >= 0.0;
                    for (ri, row) in stock_rows(job, step, op.angle).iter().enumerate() {
                        let (mut a, mut c) = (row[0], row[1]);
                        if ri % 2 == 1 {
                            std::mem::swap(&mut a, &mut c);
                        }
                        for r in runs_on_row(a, c, f.h.min(tip.h), &inside) {
                            b.follow(tip, &surface_row(r[0], r[1], tip, top), 2.0, hop);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// Slope change that counts as a valley for pencil tracing (estimated).
pub const PENCIL_ANGLE_DEG: f64 = 25.0;
/// Material the previous tool must have left for valley re-machining (estimated, mm).
pub const VALLEY_TOL: f64 = 0.02;

/// Horizontal roughing with an offset (concentric) pattern: rings around the part at each level,
/// cut from the inside out.
pub(crate) fn rough_offset(b: &mut Builder, job: &Job, op: &Operation, step: f64, tip: &Grid, rest: Option<&Grid>) {
    let (nx, ny, h) = (tip.nx, tip.ny, tip.h);
    for z in levels(op.top_z, op.depth, op.step_down) {
        let allowed: Vec<bool> = (0..nx * ny)
            .map(|k| {
                let (x, y) = (tip.x(k % nx), tip.y(k / nx));
                in_stock(job, x, y) && tip.v[k] <= z + 1e-6 && rest.map(|r| r.v[k] > z + 0.01).unwrap_or(true)
            })
            .collect();
        let blocked: Vec<bool> = allowed.iter().map(|a| !a).collect();
        let d = geom::distance_to(&blocked, nx, ny);
        let g = Grid { x0: tip.x0, y0: tip.y0, h, nx, ny, v: d.iter().map(|v| v * h).collect() };
        let mut rings = vec![];
        let mut off = h * 0.6;
        for _ in 0..4000 {
            let ls = geom::contours(&g, off);
            if ls.is_empty() {
                break;
            }
            rings.push(ls);
            off += step;
        }
        rings.reverse();
        if !op.climb {
            rings.iter_mut().flatten().for_each(|l| l.reverse());
        }
        // Rings that lie one around the other are joined by spiral turns, so the tool widens the
        // cut steadily instead of stepping across from one ring to the next. Between them the
        // tool stays where it may be at this level.
        let ok = |x: f64, y: f64| g.sample(x, y) >= h * 0.55;
        let mut chains = crate::toolpath::spiral_chains(&rings, step, h * 0.5, &ok);
        while !chains.is_empty() {
            // Of the chains that start at the same level, the one nearest the tool first; each
            // path starts on its first ring where the tool is nearest.
            let group = chains.iter().take_while(|c| c.0 == chains[0].0).count();
            let far = |c: &(usize, Vec<Vec<[f64; 2]>>), q: [f64; 3]| {
                let p = c.1[0][crate::toolpath::nearest_vertex(&c.1[0], [q[0], q[1]])];
                (p[0] - q[0]).hypot(p[1] - q[1])
            };
            let pick = b.pos().and_then(|q| (0..group).min_by(|&i, &j| far(&chains[i], q).total_cmp(&far(&chains[j], q)))).unwrap_or(0);
            let (_, chain) = chains.remove(pick);
            let route = crate::toolpath::spiral_route(&chain, b.pos().map(|q| [q[0], q[1]]), h * 0.5, &ok);
            b.hop_into(tip, &route, z, op.step_down + 1.0, step * 1.6, (z + op.step_down).min(op.top_z));
            for p in &route[1..] {
                b.cut(p[0], p[1], z);
            }
        }
    }
}
