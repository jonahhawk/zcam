//! A lightweight 3D viewport drawn with egui meshes (orthographic, painter's algorithm).

use crate::geom::Mesh;
use crate::model::{Job, Tool};
use crate::sim::ZMap;
use crate::toolpath::{MoveKind, Toolpath};
use egui::{epaint, Color32, Pos2, Rect, Vec2};

#[derive(Clone, Copy, PartialEq)]
pub struct Camera {
    pub yaw: f64,
    pub pitch: f64,
    pub zoom: f64,
    pub target: [f64; 3],
}

impl Camera {
    pub fn iso() -> Camera {
        Camera { yaw: -0.55, pitch: 0.62, zoom: 4.0, target: [0.0, 0.0, 10.0] }
    }
    pub fn fit(&mut self, mn: [f64; 3], mx: [f64; 3], rect: Rect) {
        self.target = [(mn[0] + mx[0]) * 0.5, (mn[1] + mx[1]) * 0.5, (mn[2] + mx[2]) * 0.5];
        let span = ((mx[0] - mn[0]).powi(2) + (mx[1] - mn[1]).powi(2) + (mx[2] - mn[2]).powi(2)).sqrt().max(1.0);
        self.zoom = (rect.width().min(rect.height()) as f64 * 0.85 / span).max(0.01);
    }
}

pub struct Projector {
    cy: f64,
    sy: f64,
    cp: f64,
    sp: f64,
    zoom: f64,
    t: [f64; 3],
    center: Pos2,
}

impl Projector {
    pub fn new(cam: &Camera, rect: Rect) -> Projector {
        Projector {
            cy: cam.yaw.cos(),
            sy: cam.yaw.sin(),
            cp: cam.pitch.cos(),
            sp: cam.pitch.sin(),
            zoom: cam.zoom,
            t: cam.target,
            center: rect.center(),
        }
    }
    /// Screen position and depth (larger = nearer the viewer).
    #[inline]
    pub fn project(&self, p: [f64; 3]) -> (Pos2, f64) {
        let v = [p[0] - self.t[0], p[1] - self.t[1], p[2] - self.t[2]];
        let x1 = v[0] * self.cy - v[1] * self.sy;
        let y1 = v[0] * self.sy + v[1] * self.cy;
        let up = y1 * self.sp + v[2] * self.cp;
        let depth = v[2] * self.sp - y1 * self.cp;
        (
            Pos2::new(self.center.x + (x1 * self.zoom) as f32, self.center.y - (up * self.zoom) as f32),
            depth,
        )
    }
    /// Brightness for a surface normal (light comes from the viewer, upper left).
    pub fn shade(&self, n: [f64; 3]) -> f32 {
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
        let n = [n[0] / l, n[1] / l, n[2] / l];
        let x1 = n[0] * self.cy - n[1] * self.sy;
        let y1 = n[0] * self.sy + n[1] * self.cy;
        let up = y1 * self.sp + n[2] * self.cp;
        let toward = n[2] * self.sp - y1 * self.cp;
        let light = [-0.35, 0.55, 0.76];
        let d = (x1 * light[0] + up * light[1] + toward * light[2]).abs();
        (0.32 + 0.68 * d) as f32
    }
}

fn tint(c: Color32, k: f32) -> Color32 {
    Color32::from_rgb(
        (c.r() as f32 * k).min(255.0) as u8,
        (c.g() as f32 * k).min(255.0) as u8,
        (c.b() as f32 * k).min(255.0) as u8,
    )
}

/// Collects triangles, sorts them back to front and turns them into one egui mesh.
#[derive(Default)]
pub struct TriBatch {
    tris: Vec<(f64, [Pos2; 3], Color32)>,
}

impl TriBatch {
    pub fn add(&mut self, pr: &Projector, p: [[f64; 3]; 3], base: Color32) {
        let a = pr.project(p[0]);
        let b = pr.project(p[1]);
        let c = pr.project(p[2]);
        let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
        let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
        let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let col = tint(base, pr.shade(n));
        self.tris.push(((a.1 + b.1 + c.1) / 3.0, [a.0, b.0, c.0], col));
    }
    pub fn into_shapes(mut self) -> Vec<egui::Shape> {
        self.tris.sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut out = vec![];
        for chunk in self.tris.chunks(60000) {
            let mut m = epaint::Mesh::default();
            m.vertices.reserve(chunk.len() * 3);
            m.indices.reserve(chunk.len() * 3);
            for (_, p, c) in chunk {
                let base = m.vertices.len() as u32;
                for q in p {
                    m.vertices.push(epaint::Vertex { pos: *q, uv: epaint::WHITE_UV, color: *c });
                }
                m.indices.extend_from_slice(&[base, base + 1, base + 2]);
            }
            out.push(egui::Shape::mesh(m));
        }
        out
    }
}

/// Thin lines batched into one mesh (much faster than one shape per segment).
#[derive(Default)]
pub struct LineBatch {
    mesh: epaint::Mesh,
}

impl LineBatch {
    pub fn seg(&mut self, a: Pos2, b: Pos2, w: f32, c: Color32) {
        let d = b - a;
        let len = d.length();
        if len < 0.05 {
            return;
        }
        let n = Vec2::new(-d.y, d.x) / len * (w * 0.5);
        let base = self.mesh.vertices.len() as u32;
        for p in [a + n, a - n, b - n, b + n] {
            self.mesh.vertices.push(epaint::Vertex { pos: p, uv: epaint::WHITE_UV, color: c });
        }
        self.mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    pub fn into_shape(self) -> egui::Shape {
        egui::Shape::mesh(self.mesh)
    }
}

pub const STOCK_COLOR: Color32 = Color32::from_rgb(255, 155, 0);
pub const CUT_STOCK_COLOR: Color32 = Color32::from_rgb(200, 200, 200);
pub const PART_COLOR: Color32 = Color32::from_rgb(150, 175, 205);

pub fn move_color(k: MoveKind) -> Color32 {
    match k {
        MoveKind::Rapid => Color32::from_rgb(255, 0, 0),
        MoveKind::Plunge => Color32::from_rgb(255, 255, 0),
        MoveKind::Cut => Color32::from_rgb(0, 255, 255),
        MoveKind::Retract => Color32::from_rgb(255, 0, 255),
        MoveKind::Span => Color32::from_rgb(130, 255, 0),
    }
}

pub fn part_shapes(pr: &Projector, mesh: &Mesh) -> Vec<egui::Shape> {
    let mut tb = TriBatch::default();
    tb.tris.reserve(mesh.tris.len());
    for t in &mesh.tris {
        let p = t.map(|i| {
            let v = mesh.verts[i as usize];
            [v[0] as f64, v[1] as f64, v[2] as f64]
        });
        tb.add(pr, p, PART_COLOR);
    }
    tb.into_shapes()
}

/// The simulated stock: top surface plus side walls.
pub fn zmap_shapes(pr: &Projector, z: &ZMap, detail: f64) -> Vec<egui::Shape> {
    // detail: the most cells drawn across the longest side.
    let stride = ((z.nx.max(z.ny) as f64 / detail).ceil() as usize).max(1);
    let mut tb = TriBatch::default();
    let ni = (z.nx - 1) / stride;
    let nj = (z.ny - 1) / stride;
    let at = |i: usize, j: usize| -> [f64; 3] {
        let (ii, jj) = ((i * stride).min(z.nx - 1), (j * stride).min(z.ny - 1));
        [z.x0 + ii as f64 * z.h, z.y0 + jj as f64 * z.h, z.z[jj * z.nx + ii] as f64]
    };
    for j in 0..nj {
        for i in 0..ni {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            let cut = z.is_cut(i * stride, j * stride) || z.is_cut(((i + 1) * stride).min(z.nx - 1), ((j + 1) * stride).min(z.ny - 1));
            let col = if cut { CUT_STOCK_COLOR } else { STOCK_COLOR };
            tb.add(pr, [a, b, c], col);
            tb.add(pr, [a, c, d], col);
        }
    }
    let bot = z.bottom;
    let mut wall = |p: [f64; 3], q: [f64; 3]| {
        if p[2] <= bot + 1e-6 && q[2] <= bot + 1e-6 {
            return;
        }
        tb.add(pr, [p, [p[0], p[1], bot], [q[0], q[1], bot]], STOCK_COLOR);
        tb.add(pr, [p, [q[0], q[1], bot], q], STOCK_COLOR);
    };
    for i in 0..ni {
        wall(at(i, 0), at(i + 1, 0));
        wall(at(i + 1, nj), at(i, nj));
    }
    for j in 0..nj {
        wall(at(ni, j), at(ni, j + 1));
        wall(at(0, j + 1), at(0, j));
    }
    tb.into_shapes()
}

pub fn box_lines(lb: &mut LineBatch, pr: &Projector, mn: [f64; 3], mx: [f64; 3], c: Color32) {
    let p = |x: usize, y: usize, z: usize| {
        pr.project([if x == 0 { mn[0] } else { mx[0] }, if y == 0 { mn[1] } else { mx[1] }, if z == 0 { mn[2] } else { mx[2] }]).0
    };
    for (a, b) in [
        ((0, 0, 0), (1, 0, 0)),
        ((1, 0, 0), (1, 1, 0)),
        ((1, 1, 0), (0, 1, 0)),
        ((0, 1, 0), (0, 0, 0)),
        ((0, 0, 1), (1, 0, 1)),
        ((1, 0, 1), (1, 1, 1)),
        ((1, 1, 1), (0, 1, 1)),
        ((0, 1, 1), (0, 0, 1)),
        ((0, 0, 0), (0, 0, 1)),
        ((1, 0, 0), (1, 0, 1)),
        ((1, 1, 0), (1, 1, 1)),
        ((0, 1, 0), (0, 1, 1)),
    ] {
        lb.seg(p(a.0, a.1, a.2), p(b.0, b.1, b.2), 1.2, c);
    }
}

pub fn toolpath_lines(lb: &mut LineBatch, pr: &Projector, tp: &Toolpath, upto: Option<usize>, faded: bool) {
    let n = upto.unwrap_or(tp.moves.len()).min(tp.moves.len());
    if n < 2 {
        return;
    }
    let mut prev = pr.project(tp.moves[0].p).0;
    for m in &tp.moves[1..n] {
        let q = pr.project(m.p).0;
        let mut c = move_color(m.kind);
        if faded {
            c = c.gamma_multiply(0.35);
        }
        let w = if m.kind == MoveKind::Rapid { 0.8 } else { 1.0 };
        lb.seg(prev, q, w, c);
        prev = q;
    }
}

pub fn tool_shape(pr: &Projector, tool: &Tool, tip: [f64; 3]) -> Vec<egui::Shape> {
    let r = tool.radius();
    let tslot = tool.kind == crate::model::ToolKind::TSlot;
    // A T-slot cutter: its disc, with the neck drawn as the "holder" above it.
    let flute_top = tip[2] + if tslot { tool.flute_len.max(0.2) } else { tool.flute_len.max(tool.dia) };
    let holder_top = tip[2] + tool.length.max(tool.flute_len * 1.5);
    let ring = |z: f64, rr: f64| -> Vec<Pos2> {
        (0..32)
            .map(|k| {
                let a = std::f64::consts::TAU * k as f64 / 32.0;
                pr.project([tip[0] + rr * a.cos(), tip[1] + rr * a.sin(), z]).0
            })
            .collect()
    };
    let mut out = vec![];
    let hull_of = |mut pts: Vec<Pos2>| -> Vec<Pos2> {
        pts.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap().then(a.y.partial_cmp(&b.y).unwrap()));
        let cross = |o: Pos2, a: Pos2, b: Pos2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
        let mut lower: Vec<Pos2> = vec![];
        for p in &pts {
            while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], *p) <= 0.0 {
                lower.pop();
            }
            lower.push(*p);
        }
        let mut upper: Vec<Pos2> = vec![];
        for p in pts.iter().rev() {
            while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], *p) <= 0.0 {
                upper.pop();
            }
            upper.push(*p);
        }
        lower.pop();
        upper.pop();
        lower.extend(upper);
        lower
    };
    let hr = if tslot { tool.neck_radius() } else { r.max(tool.dia * 0.8) };
    let mut holder = ring(flute_top, if tslot { hr } else { hr * 0.9 });
    holder.extend(ring(holder_top, hr));
    out.push(egui::Shape::convex_polygon(hull_of(holder), Color32::from_rgb(60, 60, 66), egui::Stroke::NONE));
    let lowest = tip[2] + tool.eff_corner();
    let mut fl = ring(lowest, r);
    fl.extend(ring(flute_top, r));
    if tool.eff_corner() > 0.0 {
        fl.push(pr.project(tip).0);
    }
    out.push(egui::Shape::convex_polygon(hull_of(fl), Color32::from_rgb(255, 204, 0), egui::Stroke::new(1.0, Color32::from_rgb(120, 90, 0))));
    out.push(egui::Shape::closed_line(ring(flute_top, r), egui::Stroke::new(1.0, Color32::from_rgb(120, 90, 0))));
    out
}

pub fn axes(lb: &mut LineBatch, pr: &Projector, len: f64) {
    let o = pr.project([0.0, 0.0, 0.0]).0;
    lb.seg(o, pr.project([len, 0.0, 0.0]).0, 2.0, Color32::from_rgb(220, 60, 60));
    lb.seg(o, pr.project([0.0, len, 0.0]).0, 2.0, Color32::from_rgb(60, 190, 60));
    lb.seg(o, pr.project([0.0, 0.0, len]).0, 2.0, Color32::from_rgb(70, 110, 230));
}

pub fn table_grid(lb: &mut LineBatch, pr: &Projector, job: &Job) {
    let s = &job.stock;
    let ext = s.size[0].max(s.size[1]) * 0.9;
    let step = 10.0;
    let n = (ext / step).ceil() as i32;
    let (cx, cy) = ((s.min[0] + s.size[0] * 0.5 / 1.0).round(), (s.min[1] + s.size[1] * 0.5).round());
    let z = s.min[2];
    let c = Color32::from_rgba_unmultiplied(255, 255, 255, 22);
    for k in -n..=n {
        let v = k as f64 * step;
        lb.seg(pr.project([cx + v, cy - ext, z]).0, pr.project([cx + v, cy + ext, z]).0, 1.0, c);
        lb.seg(pr.project([cx - ext, cy + v, z]).0, pr.project([cx + ext, cy + v, z]).0, 1.0, c);
    }
}
