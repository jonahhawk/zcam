//! 2½ axis and hole-making operations beyond facing, pocketing, profiling and engraving.

use crate::geom::{self, Grid};
use crate::model::*;
use crate::toolpath::{levels, side_loops, Builder, DrillHole, MoveKind, Toolpath};
use std::f64::consts::TAU;

pub(crate) fn generate(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, ref_tool: Option<&Tool>, op: &Operation, step: f64, regions: &[&Shape]) {
    match op.kind {
        OpKind::ReMachine2D => remachine(b, tp, tool, ref_tool, op, step, regions),
        OpKind::Chamfer => chamfer(b, tp, tool, op, regions),
        OpKind::VCarve => vcarve(b, tp, tool, op, step, regions),
        OpKind::Slot => slot(b, op, regions),
        OpKind::TSlot => tslot(b, tp, tool, op, step, regions),
        OpKind::Saw => saw(b, tp, tool, op, regions),
        OpKind::Drill | OpKind::Tap => drill(b, tp, op, regions),
        OpKind::HoleProfile => hole_profile(b, tp, tool, op, regions),
        OpKind::HolePocket => hole_pocket(b, tp, tool, op, step, regions),
        OpKind::ThreadMill => thread_mill(b, tp, tool, op, regions),
        _ => {}
    }
}

fn field_for(regions: &[&Shape], margin: f64) -> Option<Grid> {
    geom::region_field(regions, margin, 700)
}

#[inline]
fn cell_index(g: &Grid, x: f64, y: f64) -> usize {
    let i = (((x - g.x0) / g.h).round().max(0.0) as usize).min(g.nx - 1);
    let j = (((y - g.y0) / g.h).round().max(0.0) as usize).min(g.ny - 1);
    j * g.nx + i
}

/// Cut a closed loop at height z, entering from above.
fn loop_at(b: &mut Builder, l: &[[f64; 2]], z: f64, approach: f64) {
    if l.is_empty() {
        return;
    }
    // Stay down when the tool is already there (the same loop, one level further down).
    if b.link_down(l[0][0], l[0][1], z, 1e-6, &|_, _| false) {
        b.push(MoveKind::Plunge, [l[0][0], l[0][1], z]);
    } else {
        b.enter(l[0][0], l[0][1], z, approach);
    }
    for p in &l[1..] {
        b.cut(p[0], p[1], z);
    }
    b.cut(l[0][0], l[0][1], z);
}

/// Rest machining: pocket with the smaller tool only where the larger previous tool could not reach.
fn remachine(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, ref_tool: Option<&Tool>, op: &Operation, step: f64, regions: &[&Shape]) {
    let Some(rt) = ref_tool else { return };
    let r_s = tool.radius() + op.leave_stock;
    let r_b = rt.radius() + op.leave_stock;
    let Some(f) = field_for(regions, r_b * 2.0 + 4.0) else { return };
    let (nx, ny, h) = (f.nx, f.ny, f.h);
    let centres: Vec<bool> = f.v.iter().map(|&v| v >= r_b).collect();
    let d_big = geom::distance_to(&centres, nx, ny);
    let rest: Vec<bool> = (0..nx * ny).map(|k| f.v[k] >= 0.0 && d_big[k] * h > r_b + 0.5 * h).collect();
    if !rest.iter().any(|&r| r) {
        tp.warnings.push("The previous tool already reached everything".into());
        return;
    }
    let d_rest = geom::distance_to(&rest, nx, ny);
    let near = |x: f64, y: f64| d_rest[cell_index(&f, x, y)] * h <= r_s + h;
    let mut passes = vec![];
    let mut off = r_s;
    for _ in 0..2000 {
        let l = geom::contours(&f, off);
        if l.is_empty() {
            break;
        }
        passes.push(l);
        off += step;
    }
    passes.reverse();
    let top = op.top_z;
    for z in levels(top, top - op.depth, op.step_down) {
        for p in &passes {
            for l in p {
                // Split each ring into the stretches that touch leftover material.
                let n = l.len();
                let mut k0 = (0..n).find(|&k| !near(l[k][0], l[k][1]));
                if k0.is_none() {
                    loop_at(b, l, z, top + 1.0);
                    continue;
                }
                let s = k0.take().unwrap();
                let mut run: Vec<[f64; 2]> = vec![];
                for t in 1..=n {
                    let p = l[(s + t) % n];
                    if near(p[0], p[1]) {
                        run.push(p);
                    } else if !run.is_empty() {
                        emit_run(b, &run, z, top);
                        run.clear();
                    }
                }
                if !run.is_empty() {
                    emit_run(b, &run, z, top);
                }
            }
        }
    }
}

fn emit_run(b: &mut Builder, run: &[[f64; 2]], z: f64, top: f64) {
    b.enter(run[0][0], run[0][1], z, top + 1.0);
    for p in &run[1..] {
        b.cut(p[0], p[1], z);
    }
}

/// Chamfer the region edges with a V-bit: tip on the edge, deep enough for the chamfer width.
fn chamfer(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, regions: &[&Shape]) {
    if tool.kind != ToolKind::VBit {
        tp.warnings.push("Chamfering expects a V-bit / chamfer mill (a 90° cutter is assumed)".into());
    }
    let ht = if tool.kind == ToolKind::VBit { tool.half_tan() } else { 1.0 };
    let depth = op.width / ht;
    let Some(f) = field_for(regions, 4.0) else { return };
    let side = if op.side == Side::On { Side::Outside } else { op.side };
    let mut loops = side_loops(&f, side, 0.0);
    if !op.climb {
        loops.iter_mut().for_each(|l| l.reverse());
    }
    let top = op.top_z;
    let zs = levels(top, top - depth, op.step_down.max(0.01));
    if op.order == CutOrder::DepthFirst {
        for l in &loops {
            for &z in &zs {
                loop_at(b, l, z, top + 1.0);
            }
        }
    } else {
        for &z in &zs {
            for l in &loops {
                loop_at(b, l, z, top + 1.0);
            }
        }
    }
}

/// V-carving: the deeper the further the cutter centre is from the outline.
fn vcarve(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, step: f64, regions: &[&Shape]) {
    if tool.kind != ToolKind::VBit {
        tp.warnings.push("V-carving needs a V-bit tool".into());
        return;
    }
    let ht = tool.half_tan();
    let Some(f) = field_for(regions, 4.0) else { return };
    let top = op.top_z;
    let step = step.max(f.h);
    let mut d = step * 0.5;
    let mut rings: Vec<(f64, Vec<Vec<[f64; 2]>>)> = vec![];
    for _ in 0..4000 {
        let l = geom::contours(&f, d);
        if l.is_empty() {
            break;
        }
        let z = top - (d / ht).min(op.depth);
        rings.push((z, l));
        d += step;
    }
    // Deepest first, then outwards.
    rings.reverse();
    for (z, ls) in &rings {
        for l in ls {
            loop_at(b, l, *z, top + 1.0);
        }
    }
}

/// Slots: along the centre line of slot shapes (or the outline of other shapes), ramping
/// down a step at each end.
fn slot(b: &mut Builder, op: &Operation, regions: &[&Shape]) {
    let top = op.top_z;
    for s in regions {
        let path: Vec<[f64; 2]> = match s.kind {
            ShapeKind::Slot { len, w } => {
                let hl = (len * 0.5 - w * 0.5).max(0.0);
                let a = s.angle.to_radians();
                vec![[s.cx - hl * a.cos(), s.cy - hl * a.sin()], [s.cx + hl * a.cos(), s.cy + hl * a.sin()]]
            }
            _ => {
                let mut o = geom::shape_outline(s);
                if s.closed() && !o.is_empty() {
                    o.push(o[0]);
                }
                o
            }
        };
        if path.len() < 2 {
            continue;
        }
        let closed = !matches!(s.kind, ShapeKind::Slot { .. }) && s.closed();
        let mut forward = true;
        let mut first = true;
        let mut above = top;
        for z in levels(top, top - op.depth, op.step_down) {
            let seq: Vec<[f64; 2]> = if forward || closed { path.clone() } else { path.iter().rev().cloned().collect() };
            // Down to this level: a plunge, or a ramp back and forth along the slot.
            if first {
                b.enter_path(&seq, z, top + 1.0, top, None);
                first = false;
            } else {
                b.descend(&seq, above, z, None);
            }
            above = z;
            for p in &seq[1..] {
                b.cut(p[0], p[1], z);
            }
            if !closed {
                forward = !forward;
            }
        }
        b.finish();
    }
}

/// T-slots: side passes at the slot depth, stepping into the wall by the slot width.
fn tslot(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, step: f64, regions: &[&Shape]) {
    let r = tool.radius();
    let Some(f) = field_for(regions, r * 2.0 + 4.0) else { return };
    let side = if op.side == Side::On { Side::Outside } else { op.side };
    let z = op.top_z - op.depth;
    let mut off = r + op.leave_stock;
    let last = r + op.leave_stock - op.width;
    let mut any = false;
    loop {
        let mut loops = side_loops(&f, side, off);
        if !op.climb {
            loops.iter_mut().for_each(|l| l.reverse());
        }
        for l in &loops {
            loop_at(b, l, z, op.top_z + 1.0);
            any = true;
        }
        if off <= last + 1e-9 {
            break;
        }
        off = (off - step).max(last);
    }
    if !any {
        tp.warnings.push("Nothing to cut: check the side and width".into());
    }
}

/// Saw cuts along the straight edges of the regions.
fn saw(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, regions: &[&Shape]) {
    let mut lines: Vec<([f64; 2], [f64; 2])> = vec![];
    for s in regions {
        let o = geom::shape_outline(s);
        let n = o.len();
        let segs = if s.closed() { n } else { n.saturating_sub(1) };
        for i in 0..segs {
            let (a, c) = (o[i], o[(i + 1) % n]);
            if (a[0] - c[0]).hypot(a[1] - c[1]) >= tool.radius().max(2.0) {
                lines.push((a, c));
            }
        }
    }
    if lines.is_empty() {
        tp.warnings.push("Saw cuts need straight edges (rectangles, polygons, slots)".into());
        return;
    }
    let top = op.top_z;
    for (a, c) in lines {
        let mut fwd = true;
        let mut first = true;
        for z in levels(top, top - op.depth, op.step_down) {
            let (p, q) = if fwd { (a, c) } else { (c, a) };
            if first {
                b.enter(p[0], p[1], z, top + 1.0);
                first = false;
            } else {
                b.push(MoveKind::Plunge, [p[0], p[1], z]);
            }
            b.cut(q[0], q[1], z);
            fwd = !fwd;
        }
        b.finish();
    }
}

fn drill(b: &mut Builder, tp: &mut Toolpath, op: &Operation, regions: &[&Shape]) {
    for s in regions {
        tp.holes.push(DrillHole { x: s.cx, y: s.cy });
    }
    let bottom = op.top_z - op.depth;
    let r_plane = op.top_z + 2.0;
    let peck = match (op.kind, op.cycle) {
        (OpKind::Drill, DrillCycle::Deep | DrillCycle::BreakChip) if op.peck > 0.0 => op.peck,
        _ => op.depth,
    };
    for h in tp.holes.clone() {
        b.enter(h.x, h.y, r_plane, r_plane);
        let mut z = op.top_z;
        while z > bottom + 1e-9 {
            z = (z - peck).max(bottom);
            b.push(MoveKind::Plunge, [h.x, h.y, z]);
            let back = if op.cycle == DrillCycle::BreakChip && z > bottom + 1e-9 { (z + 0.5).min(r_plane) } else { r_plane };
            // Taps and bores come back out at the feed rate.
            let kind = if op.kind == OpKind::Tap || op.cycle == DrillCycle::Bore { MoveKind::Cut } else { MoveKind::Retract };
            if z <= bottom + 1e-9 || back >= r_plane {
                b.push(kind, [h.x, h.y, r_plane]);
            } else {
                b.push(MoveKind::Retract, [h.x, h.y, back]);
            }
        }
    }
}

fn circles<'a>(tp: &mut Toolpath, regions: &[&'a Shape]) -> Vec<(f64, f64, f64)> {
    let mut out = vec![];
    for s in regions {
        match s.kind {
            ShapeKind::Circle { d } => out.push((s.cx, s.cy, d * 0.5)),
            _ => tp.warnings.push(format!("{} is not a circle — skipped", s.name)),
        }
    }
    out
}

/// Helix down the hole wall, a full circle at the bottom, back to the centre.
fn hole_profile(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, regions: &[&Shape]) {
    let top = op.top_z;
    let bottom = top - op.depth;
    let pitch = op.step_down.max(0.05);
    let dir = if op.climb { 1.0 } else { -1.0 };
    for (cx, cy, hr) in circles(tp, regions) {
        if op.hole_side == Side::Outside {
            // Round the outside of the circle (a boss): down beside it, and straight up when done.
            // Climb milling goes the other way round out here.
            let rc = hr + tool.radius() + op.leave_stock;
            b.enter(cx + rc, cy, top + 1.0, top + 1.0);
            b.cut(cx + rc, cy, top);
            helix(b, cx, cy, rc, top, bottom, pitch, -dir, 0.0);
            b.finish();
            continue;
        }
        let rc = hr - tool.radius() - op.leave_stock;
        if rc < 0.01 {
            tp.warnings.push("The tool is too big for this hole".into());
            continue;
        }
        b.enter(cx, cy, top + 1.0, top + 1.0);
        b.cut(cx + rc, cy, top);
        helix(b, cx, cy, rc, top, bottom, pitch, dir, 0.0);
        b.cut(cx, cy, bottom);
        b.finish();
    }
}

/// Helical move around (cx, cy) from z0 to z1 at `pitch` per turn, then one flat turn at z1.
#[allow(clippy::too_many_arguments)]
fn helix(b: &mut Builder, cx: f64, cy: f64, r: f64, z0: f64, z1: f64, pitch: f64, dir: f64, a0: f64) {
    let turns = ((z0 - z1).abs() / pitch).max(0.0);
    let seg = 72.0;
    let n = (turns * seg).ceil() as usize;
    for k in 1..=n {
        let t = k as f64 / n as f64;
        let a = a0 + dir * TAU * turns * t;
        b.cut(cx + r * a.cos(), cy + r * a.sin(), z0 + (z1 - z0) * t);
    }
    let a_end = a0 + dir * TAU * turns;
    for k in 1..=seg as usize {
        let a = a_end + dir * TAU * k as f64 / seg;
        b.cut(cx + r * a.cos(), cy + r * a.sin(), z1);
    }
}

/// Spiral out from the centre at each level, finishing with a full circle at the wall.
fn hole_pocket(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, step: f64, regions: &[&Shape]) {
    let top = op.top_z;
    let dir = if op.climb { 1.0 } else { -1.0 };
    for (cx, cy, hr) in circles(tp, regions) {
        let rc = hr - tool.radius() - op.leave_stock;
        if rc < 0.0 {
            tp.warnings.push("The tool is too big for this hole".into());
            continue;
        }
        let mut first = true;
        let mut above = top;
        // A helix has room anywhere the tool centre stays inside the hole.
        let room = |x: f64, y: f64, _z: f64| (x - cx).hypot(y - cy) <= rc + 1e-9;
        let ahead = [[cx, cy], [cx + rc, cy]];
        for z in levels(top, top - op.depth, op.step_down) {
            if first {
                b.enter_path(&ahead, z, top + 1.0, top, Some(&room));
                first = false;
            } else {
                b.cut(cx, cy, above);
                b.descend(&ahead, above, z, Some(&room));
            }
            above = z;
            if rc > 0.01 {
                let turns = rc / step.max(0.01);
                let n = (turns * 72.0).ceil().max(8.0) as usize;
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let a = dir * TAU * turns * t;
                    let r = rc * t;
                    b.cut(cx + r * a.cos(), cy + r * a.sin(), z);
                }
                let a_end = dir * TAU * turns;
                for k in 1..=72 {
                    let a = a_end + dir * TAU * k as f64 / 72.0;
                    b.cut(cx + rc * a.cos(), cy + rc * a.sin(), z);
                }
            }
        }
        b.finish();
    }
}

/// Internal thread: start at the bottom, arc out to the major diameter, climb up one pitch per turn.
fn thread_mill(b: &mut Builder, tp: &mut Toolpath, tool: &Tool, op: &Operation, regions: &[&Shape]) {
    let top = op.top_z;
    let bottom = top - op.depth;
    for (cx, cy, hr) in circles(tp, regions) {
        let rc = hr - tool.radius();
        if rc < 0.01 {
            tp.warnings.push("The tool is too big for this hole".into());
            continue;
        }
        b.enter(cx, cy, bottom, top + 1.0);
        b.cut(cx + rc, cy, bottom);
        let turns = (top - bottom) / op.pitch.max(0.05);
        let n = (turns * 72.0).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            let a = TAU * turns * t;
            b.cut(cx + rc * a.cos(), cy + rc * a.sin(), bottom + (top - bottom) * t);
        }
        b.cut(cx, cy, top);
        b.finish();
    }
}
