//! Vector icons for every operation and explanatory diagrams for the settings,
//! drawn as vector shapes (no image files). The app draws them with the egui painter; the Rhino
//! plug-in gets the same shapes as a list (`op_icon_items`, `diagram_items`) and draws them itself.

use crate::model::*;
use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::f32::consts::{PI, TAU};

/// What the icons and diagrams draw on.
pub trait Canvas {
    fn add(&self, shape: Shape);
    fn rect_filled(&self, r: Rect, rounding: f32, c: Color32);
    fn circle_filled(&self, c: Pos2, r: f32, col: Color32);
    fn circle_stroke(&self, c: Pos2, r: f32, s: Stroke);
    fn line_segment(&self, pts: [Pos2; 2], s: Stroke);
    fn arrow(&self, origin: Pos2, v: Vec2, s: Stroke);
    fn text(&self, pos: Pos2, a: Align2, text: &str, font: FontId, c: Color32);
}

type Painter = dyn Canvas;

impl Canvas for egui::Painter {
    fn add(&self, shape: Shape) {
        egui::Painter::add(self, shape);
    }
    fn rect_filled(&self, r: Rect, rounding: f32, c: Color32) {
        egui::Painter::rect_filled(self, r, rounding, c);
    }
    fn circle_filled(&self, c: Pos2, r: f32, col: Color32) {
        egui::Painter::circle_filled(self, c, r, col);
    }
    fn circle_stroke(&self, c: Pos2, r: f32, s: Stroke) {
        egui::Painter::circle_stroke(self, c, r, s);
    }
    fn line_segment(&self, pts: [Pos2; 2], s: Stroke) {
        egui::Painter::line_segment(self, pts, s);
    }
    fn arrow(&self, origin: Pos2, v: Vec2, s: Stroke) {
        egui::Painter::arrow(self, origin, v, s);
    }
    fn text(&self, pos: Pos2, a: Align2, text: &str, font: FontId, c: Color32) {
        egui::Painter::text(self, pos, a, text, font, c);
    }
}

/// Lists the shapes instead of drawing them. Each item is an array:
/// `["path", [x, y, ...], closed, fill, stroke width, stroke colour]`,
/// `["rect", x0, y0, x1, y1, corner radius, fill]`, `["circle", cx, cy, r, fill, stroke width, stroke colour]`,
/// `["text", x, y, anchor x (0, 0.5, 1), anchor y, text, size, colour]`. Colours are 0xAARRGGBB, lengths in pixels.
#[derive(Default)]
#[allow(dead_code)]
struct Recorder {
    items: std::cell::RefCell<Vec<Value>>,
}

#[allow(dead_code)]
fn rgba(c: Color32) -> u32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

#[allow(dead_code)]
fn r2(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}

#[allow(dead_code)]
impl Recorder {
    fn path(&self, pts: &[Pos2], closed: bool, fill: Color32, width: f32, col: Color32) {
        let flat: Vec<f64> = pts.iter().flat_map(|p| [r2(p.x), r2(p.y)]).collect();
        self.items.borrow_mut().push(json!(["path", flat, closed, rgba(fill), r2(width), rgba(col)]));
    }
}

impl Canvas for Recorder {
    fn add(&self, shape: Shape) {
        match shape {
            Shape::Vec(v) => v.into_iter().for_each(|s| self.add(s)),
            Shape::Path(ps) => {
                let col = match ps.stroke.color {
                    egui::epaint::ColorMode::Solid(c) => c,
                    _ => Color32::TRANSPARENT,
                };
                self.path(&ps.points, ps.closed, ps.fill, ps.stroke.width, col);
            }
            Shape::LineSegment { points, stroke } => self.line_segment(points, stroke),
            _ => {}
        }
    }
    fn rect_filled(&self, r: Rect, rounding: f32, c: Color32) {
        self.items.borrow_mut().push(json!(["rect", r2(r.left()), r2(r.top()), r2(r.right()), r2(r.bottom()), r2(rounding), rgba(c)]));
    }
    fn circle_filled(&self, c: Pos2, r: f32, col: Color32) {
        self.items.borrow_mut().push(json!(["circle", r2(c.x), r2(c.y), r2(r), rgba(col), 0.0, 0]));
    }
    fn circle_stroke(&self, c: Pos2, r: f32, s: Stroke) {
        self.items.borrow_mut().push(json!(["circle", r2(c.x), r2(c.y), r2(r), 0, r2(s.width), rgba(s.color)]));
    }
    fn line_segment(&self, pts: [Pos2; 2], s: Stroke) {
        self.path(&pts, false, Color32::TRANSPARENT, s.width, s.color);
    }
    fn arrow(&self, origin: Pos2, v: Vec2, s: Stroke) {
        // Same shape as egui's arrow: a shaft and two barbs a quarter of its length.
        let tip = origin + v;
        let (dir, len) = (v.normalized(), v.length() / 4.0);
        let (sin, cos) = (TAU / 10.0).sin_cos();
        self.line_segment([origin, tip], s);
        self.line_segment([tip, tip - len * vec2(cos * dir.x - sin * dir.y, sin * dir.x + cos * dir.y)], s);
        self.line_segment([tip, tip - len * vec2(cos * dir.x + sin * dir.y, -sin * dir.x + cos * dir.y)], s);
    }
    fn text(&self, pos: Pos2, a: Align2, text: &str, font: FontId, c: Color32) {
        self.items.borrow_mut().push(json!(["text", r2(pos.x), r2(pos.y), a.x().to_factor(), a.y().to_factor(), text, font.size, rgba(c)]));
    }
}

/// The shapes of an operation's icon, in a square of `size` pixels.
#[allow(dead_code)]
pub fn op_icon_items(kind: OpKind, size: f32) -> Vec<Value> {
    let rec = Recorder::default();
    paint_op_icon(&rec, Rect::from_min_size(Pos2::ZERO, Vec2::splat(size)), kind);
    rec.items.into_inner()
}

/// The shapes of a diagram panel (background, title and drawing) of `w` x `h` pixels.
#[allow(dead_code)]
pub fn diagram_items(d: Diagram, v: &Values, w: f32, h: f32) -> Vec<Value> {
    let rec = Recorder::default();
    paint_panel(&rec, Rect::from_min_size(Pos2::ZERO, vec2(w, h)), d, v);
    rec.items.into_inner()
}

const STOCK: Color32 = Color32::from_rgb(255, 176, 64);
const STOCK_DARK: Color32 = Color32::from_rgb(196, 120, 20);
const PART: Color32 = Color32::from_rgb(150, 172, 200);
const PART_DARK: Color32 = Color32::from_rgb(84, 104, 132);
const PATH: Color32 = Color32::from_rgb(0, 150, 205);
const TOOL: Color32 = Color32::from_rgb(250, 200, 30);
const TOOL_DARK: Color32 = Color32::from_rgb(130, 96, 0);
const DIM: Color32 = Color32::from_rgb(200, 30, 60);
const INK: Color32 = Color32::from_rgb(55, 60, 70);
const HI: Color32 = Color32::from_rgb(230, 60, 160);

/// Maps unit coordinates (0..1, y down) into a rectangle.
struct Frame {
    r: Rect,
}

impl Frame {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.r.left() + x * self.r.width(), self.r.top() + y * self.r.height())
    }
    fn pts(&self, v: &[(f32, f32)]) -> Vec<Pos2> {
        v.iter().map(|&(x, y)| self.p(x, y)).collect()
    }
    fn s(&self, v: f32) -> f32 {
        v * self.r.width().min(self.r.height())
    }
    fn rect(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(self.p(x0, y0), self.p(x1, y1))
    }
}

fn poly(p: &Painter, f: &Frame, v: &[(f32, f32)], fill: Color32, stroke: Stroke) {
    p.add(Shape::convex_polygon(f.pts(v), fill, stroke));
}
fn line(p: &Painter, f: &Frame, v: &[(f32, f32)], w: f32, c: Color32) {
    p.add(Shape::line(f.pts(v), Stroke::new(w, c)));
}
fn closed(p: &Painter, f: &Frame, v: &[(f32, f32)], w: f32, c: Color32) {
    p.add(Shape::closed_line(f.pts(v), Stroke::new(w, c)));
}
fn rectf(p: &Painter, f: &Frame, x0: f32, y0: f32, x1: f32, y1: f32, c: Color32) {
    p.rect_filled(f.rect(x0, y0, x1, y1), 0.0, c);
}
fn circle(p: &Painter, f: &Frame, x: f32, y: f32, r: f32, w: f32, c: Color32) {
    p.circle_stroke(f.p(x, y), f.s(r), Stroke::new(w, c));
}
fn disc(p: &Painter, f: &Frame, x: f32, y: f32, r: f32, c: Color32) {
    p.circle_filled(f.p(x, y), f.s(r), c);
}
fn spiral(f: &Frame, cx: f32, cy: f32, r: f32, turns: f32) -> Vec<Pos2> {
    (0..=80)
        .map(|k| {
            let t = k as f32 / 80.0;
            let a = TAU * turns * t;
            f.p(cx + r * t * a.cos(), cy + r * t * a.sin())
        })
        .collect()
}
fn arc(f: &Frame, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    (0..=24)
        .map(|k| {
            let a = a0 + (a1 - a0) * k as f32 / 24.0;
            f.p(cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}
fn txt(p: &Painter, f: &Frame, x: f32, y: f32, a: Align2, s: &str, size: f32, c: Color32) {
    p.text(f.p(x, y), a, s, FontId::proportional(size), c);
}
/// A dimension line with arrow heads and a label.
fn dim(p: &Painter, f: &Frame, a: (f32, f32), b: (f32, f32), label: &str, side: Align2) {
    let (pa, pb) = (f.p(a.0, a.1), f.p(b.0, b.1));
    let st = Stroke::new(1.3, DIM);
    p.line_segment([pa, pb], st);
    let d = (pb - pa).normalized() * 6.0;
    let n = vec2(-d.y, d.x) * 0.5;
    p.add(Shape::convex_polygon(vec![pa, pa + d + n, pa + d - n], DIM, Stroke::NONE));
    p.add(Shape::convex_polygon(vec![pb, pb - d + n, pb - d - n], DIM, Stroke::NONE));
    if !label.is_empty() {
        let mid = pos2((pa.x + pb.x) * 0.5, (pa.y + pb.y) * 0.5);
        let off = match side {
            Align2::LEFT_CENTER => vec2(5.0, 0.0),
            Align2::RIGHT_CENTER => vec2(-5.0, 0.0),
            Align2::CENTER_BOTTOM => vec2(0.0, -3.0),
            _ => vec2(0.0, 3.0),
        };
        p.text(mid + off, side, label, FontId::proportional(11.5), DIM);
    }
}
fn arrow(p: &Painter, f: &Frame, a: (f32, f32), b: (f32, f32), c: Color32) {
    let (pa, pb) = (f.p(a.0, a.1), f.p(b.0, b.1));
    p.arrow(pa, pb - pa, Stroke::new(1.6, c));
}

/// Side view of an end mill standing with its tip at (x, y); `w` is the diameter (unit coords).
fn end_mill(p: &Painter, f: &Frame, x: f32, y: f32, w: f32, h: f32, kind: ToolKind) {
    let hw = w * 0.5;
    let st = Stroke::new(1.0, TOOL_DARK);
    match kind {
        ToolKind::Ball => {
            let r = hw;
            let ar = f.s(1.0);
            let _ = ar;
            let mut pts = vec![f.p(x - hw, y - h), f.p(x - hw, y - r)];
            for k in 0..=12 {
                let a = PI + PI * k as f32 / 12.0;
                pts.push(f.p(x + r * a.cos() * 1.0, y - r - r * a.sin() * (f.r.width() / f.r.height())));
            }
            pts.push(f.p(x + hw, y - h));
            p.add(Shape::convex_polygon(pts, TOOL, st));
        }
        ToolKind::VBit | ToolKind::Drill => {
            let tip = if kind == ToolKind::VBit { h * 0.45 } else { h * 0.15 };
            poly(p, f, &[(x, y), (x + hw, y - tip), (x + hw, y - h), (x - hw, y - h), (x - hw, y - tip)], TOOL, st);
        }
        _ => poly(p, f, &[(x - hw, y), (x + hw, y), (x + hw, y - h), (x - hw, y - h)], TOOL, st),
    }
    // Flutes.
    for k in 1..4 {
        let yy = y - h * (0.25 + 0.2 * k as f32);
        line(p, f, &[(x - hw, yy), (x + hw, yy - h * 0.08)], 1.0, TOOL_DARK);
    }
    // Shank / holder.
    poly(p, f, &[(x - hw * 0.9, y - h), (x + hw * 0.9, y - h), (x + hw * 0.9, y - h - 0.12), (x - hw * 0.9, y - h - 0.12)], Color32::from_gray(110), Stroke::NONE);
}

fn bg(p: &Painter, r: Rect) {
    p.rect_filled(r, 4.0, Color32::from_rgb(244, 246, 250));
    p.add(Shape::closed_line(vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()], Stroke::new(1.0, Color32::from_gray(200))));
}

// ------------------------------------------------------------------------------- icons

/// Allocate and draw the icon of an operation.
pub fn op_icon(ui: &mut Ui, kind: OpKind, size: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_op_icon(ui.painter(), r, kind);
    resp
}

pub fn paint_op_icon(p: &Painter, r: Rect, kind: OpKind) {
    use OpKind::*;
    let tint = match kind.group() {
        "Hole" => Color32::from_rgb(232, 240, 255),
        "3 Axis" => Color32::from_rgb(234, 248, 238),
        _ => Color32::from_rgb(255, 243, 228),
    };
    p.rect_filled(r, 3.0, tint);
    let f = Frame { r: r.shrink(r.width() * 0.08) };
    let w = (r.width() / 16.0).max(1.0);
    let path = |p: &Painter, v: &[(f32, f32)]| line(p, &f, v, w, PATH);
    match kind {
        Facing => {
            rectf(p, &f, 0.05, 0.45, 0.95, 0.95, STOCK);
            path(p, &[(0.05, 0.35), (0.95, 0.35), (0.95, 0.22), (0.05, 0.22), (0.05, 0.09), (0.95, 0.09)]);
        }
        Pocket => {
            rectf(p, &f, 0.05, 0.05, 0.95, 0.95, STOCK);
            rectf(p, &f, 0.2, 0.2, 0.8, 0.8, Color32::WHITE);
            closed(p, &f, &[(0.3, 0.3), (0.7, 0.3), (0.7, 0.7), (0.3, 0.7)], w, PATH);
            closed(p, &f, &[(0.42, 0.42), (0.58, 0.42), (0.58, 0.58), (0.42, 0.58)], w, PATH);
        }
        SpiralPocket => {
            rectf(p, &f, 0.05, 0.05, 0.95, 0.95, STOCK);
            rectf(p, &f, 0.2, 0.2, 0.8, 0.8, Color32::WHITE);
            // A square spiral that widens steadily, with no step from one turn to the next.
            let pts: Vec<(f32, f32)> = (0..=10)
                .map(|k| {
                    let d = 0.04 + 0.02 * k as f32;
                    let (sx, sy) = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)][k % 4];
                    (0.5 + sx * d, 0.5 + sy * d)
                })
                .collect();
            path(p, &pts);
        }
        Profile => {
            rectf(p, &f, 0.25, 0.25, 0.75, 0.75, PART);
            closed(p, &f, &[(0.1, 0.1), (0.9, 0.1), (0.9, 0.9), (0.1, 0.9)], w, PATH);
        }
        ReMachine2D => {
            rectf(p, &f, 0.05, 0.05, 0.95, 0.95, Color32::WHITE);
            closed(p, &f, &[(0.05, 0.05), (0.95, 0.05), (0.95, 0.95), (0.05, 0.95)], w, STOCK_DARK);
            for (x, y) in [(0.12, 0.12), (0.88, 0.12), (0.88, 0.88), (0.12, 0.88)] {
                disc(p, &f, x, y, 0.1, HI);
            }
            circle(p, &f, 0.5, 0.5, 0.3, w, PATH);
        }
        Chamfer => {
            poly(p, &f, &[(0.05, 0.45), (0.55, 0.45), (0.95, 0.85), (0.95, 0.95), (0.05, 0.95)], PART, Stroke::NONE);
            poly(p, &f, &[(0.55, 0.45), (0.95, 0.45), (0.95, 0.85)], Color32::WHITE, Stroke::new(w, HI));
            poly(p, &f, &[(0.75, 0.6), (0.98, 0.12), (0.52, 0.12)], TOOL, Stroke::new(1.0, TOOL_DARK));
        }
        Engrave => {
            rectf(p, &f, 0.05, 0.2, 0.95, 0.8, STOCK);
            path(p, &[(0.15, 0.65), (0.3, 0.3), (0.45, 0.6), (0.6, 0.35), (0.75, 0.62), (0.88, 0.32)]);
        }
        VCarve => {
            poly(p, &f, &[(0.05, 0.3), (0.95, 0.3), (0.95, 0.95), (0.05, 0.95)], STOCK, Stroke::NONE);
            poly(p, &f, &[(0.25, 0.3), (0.75, 0.3), (0.5, 0.8)], Color32::WHITE, Stroke::new(w, PATH));
        }
        Slot => {
            rectf(p, &f, 0.05, 0.05, 0.95, 0.95, STOCK);
            p.rect_filled(f.rect(0.1, 0.35, 0.9, 0.65), f.s(0.15), Color32::WHITE);
            path(p, &[(0.25, 0.5), (0.75, 0.5)]);
        }
        TSlot => {
            rectf(p, &f, 0.05, 0.05, 0.95, 0.95, STOCK);
            rectf(p, &f, 0.38, 0.05, 0.62, 0.6, Color32::WHITE);
            rectf(p, &f, 0.15, 0.55, 0.85, 0.8, Color32::WHITE);
            rectf(p, &f, 0.2, 0.6, 0.8, 0.75, TOOL);
        }
        Saw => {
            disc(p, &f, 0.5, 0.5, 0.36, Color32::from_gray(170));
            for k in 0..12 {
                let a = TAU * k as f32 / 12.0;
                let (c, s) = (a.cos(), a.sin());
                poly(p, &f, &[(0.5 + 0.36 * c, 0.5 + 0.36 * s), (0.5 + 0.48 * (a + 0.2).cos(), 0.5 + 0.48 * (a + 0.2).sin()), (0.5 + 0.36 * (a + 0.45).cos(), 0.5 + 0.36 * (a + 0.45).sin())], Color32::from_gray(120), Stroke::NONE);
            }
            disc(p, &f, 0.5, 0.5, 0.08, Color32::WHITE);
        }
        Drill | Tap => {
            rectf(p, &f, 0.05, 0.5, 0.95, 0.95, STOCK);
            rectf(p, &f, 0.36, 0.5, 0.64, 0.9, Color32::WHITE);
            poly(p, &f, &[(0.5, 0.82), (0.62, 0.72), (0.62, 0.05), (0.38, 0.05), (0.38, 0.72)], TOOL, Stroke::new(1.0, TOOL_DARK));
            if kind == Tap {
                for k in 0..5 {
                    let y = 0.2 + 0.1 * k as f32;
                    line(p, &f, &[(0.38, y), (0.62, y + 0.05)], w * 0.8, TOOL_DARK);
                }
            }
        }
        HoleProfile | HolePocket => {
            rectf(p, &f, 0.05, 0.05, 0.95, 0.95, STOCK);
            disc(p, &f, 0.5, 0.5, 0.4, Color32::WHITE);
            if kind == HolePocket {
                p.add(Shape::line(spiral(&f, 0.5, 0.5, 0.3, 2.5), Stroke::new(w, PATH)));
            } else {
                circle(p, &f, 0.5, 0.5, 0.3, w, PATH);
                circle(p, &f, 0.5, 0.5, 0.24, w * 0.6, PATH);
            }
        }
        ThreadMill => {
            rectf(p, &f, 0.05, 0.05, 0.3, 0.95, STOCK);
            rectf(p, &f, 0.7, 0.05, 0.95, 0.95, STOCK);
            let pts: Vec<(f32, f32)> = (0..=60).map(|k| (0.5 + 0.18 * (k as f32 * 0.5).sin(), 0.92 - 0.84 * k as f32 / 60.0)).collect();
            path(p, &pts);
        }
        HRough | HReRough => {
            poly(p, &f, &[(0.05, 0.95), (0.95, 0.95), (0.95, 0.75), (0.05, 0.75)], PART, Stroke::NONE);
            for (k, (x0, x1)) in [(0.3, 0.7), (0.38, 0.62), (0.45, 0.55)].iter().enumerate() {
                let y = 0.75 - 0.18 * (k as f32 + 1.0);
                rectf(p, &f, *x0, y, *x1, y + 0.18, PART);
                let c = if kind == HReRough && k == 0 { HI } else { PATH };
                line(p, &f, &[(0.05, y + 0.18), (*x0 - 0.04, y + 0.18)], w, c);
                line(p, &f, &[(*x1 + 0.04, y + 0.18), (0.95, y + 0.18)], w, c);
            }
        }
        PlungeRough | PlungeReRough => {
            p.add(Shape::line(f.pts(&[(0.05, 0.85), (0.3, 0.6), (0.5, 0.45), (0.7, 0.6), (0.95, 0.85)]), Stroke::new(w, PART_DARK)));
            for (k, (x, y)) in [(0.15, 0.75), (0.32, 0.58), (0.5, 0.45), (0.68, 0.58), (0.85, 0.75)].iter().enumerate() {
                if kind == PlungeReRough && k % 2 == 1 {
                    continue;
                }
                arrow(p, &f, (*x, 0.05), (*x, *y - 0.03), PATH);
            }
        }
        ParallelFinish => {
            for k in 0..5 {
                let y = 0.15 + 0.17 * k as f32;
                let pts: Vec<(f32, f32)> = (0..=20).map(|i| (0.05 + 0.9 * i as f32 / 20.0, y + 0.06 * (i as f32 * 0.6 + k as f32).sin())).collect();
                path(p, &pts);
            }
        }
        HFinish => {
            for k in 0..4 {
                let r = 0.12 + 0.11 * k as f32;
                circle(p, &f, 0.5, 0.5, r, w, if k == 0 { PART_DARK } else { PATH });
            }
        }
        Radial => {
            for k in 0..12 {
                let a = TAU * k as f32 / 12.0;
                path(p, &[(0.5, 0.5), (0.5 + 0.44 * a.cos(), 0.5 + 0.44 * a.sin())]);
            }
        }
        Spiral => {
            p.add(Shape::line(spiral(&f, 0.5, 0.5, 0.45, 3.5), Stroke::new(w, PATH)));
        }
        Pencil | Valley => {
            poly(p, &f, &[(0.05, 0.2), (0.5, 0.8), (0.5, 0.95), (0.05, 0.95)], PART, Stroke::NONE);
            poly(p, &f, &[(0.5, 0.8), (0.95, 0.2), (0.95, 0.95), (0.5, 0.95)], PART, Stroke::NONE);
            if kind == Pencil {
                disc(p, &f, 0.5, 0.66, 0.12, TOOL);
                disc(p, &f, 0.5, 0.78, 0.05, PATH);
            } else {
                disc(p, &f, 0.5, 0.55, 0.22, Color32::from_rgba_unmultiplied(250, 200, 30, 90));
                disc(p, &f, 0.5, 0.7, 0.08, TOOL);
            }
        }
        ClearFlats => {
            poly(p, &f, &[(0.05, 0.95), (0.95, 0.95), (0.95, 0.6), (0.05, 0.6)], PART, Stroke::NONE);
            rectf(p, &f, 0.35, 0.3, 0.65, 0.6, PART);
            line(p, &f, &[(0.05, 0.58), (0.33, 0.58)], w * 1.5, PATH);
            line(p, &f, &[(0.67, 0.58), (0.95, 0.58)], w * 1.5, PATH);
            line(p, &f, &[(0.35, 0.28), (0.65, 0.28)], w * 1.5, PATH);
        }
        CurveMachining => {
            poly(p, &f, &[(0.05, 0.95), (0.95, 0.95), (0.95, 0.55), (0.5, 0.35), (0.05, 0.55)], PART, Stroke::NONE);
            path(p, &[(0.1, 0.52), (0.3, 0.43), (0.5, 0.36), (0.7, 0.43), (0.9, 0.52)]);
        }
        Between2 => {
            line(p, &f, &[(0.1, 0.1), (0.4, 0.2), (0.9, 0.1)], w * 1.4, HI);
            line(p, &f, &[(0.1, 0.9), (0.6, 0.75), (0.9, 0.9)], w * 1.4, HI);
            for k in 1..4 {
                let t = k as f32 / 4.0;
                path(p, &[(0.1, 0.1 + 0.8 * t), (0.4 + 0.2 * t, 0.2 + 0.55 * t), (0.9, 0.1 + 0.8 * t)]);
            }
        }
        Offset3DPocket => {
            for k in 0..4 {
                let s = 0.42 - 0.1 * k as f32;
                closed(p, &f, &[(0.5 - s, 0.5 - s * 0.7), (0.5 + s * 0.8, 0.5 - s), (0.5 + s, 0.5 + s * 0.6), (0.5 - s * 0.7, 0.5 + s)], w, PATH);
            }
        }
        Offset3DProfile => {
            poly(p, &f, &[(0.35, 0.35), (0.65, 0.35), (0.65, 0.65), (0.35, 0.65)], PART, Stroke::NONE);
            for k in 0..3 {
                let s = 0.2 + 0.1 * k as f32;
                closed(p, &f, &[(0.5 - s, 0.5 - s), (0.5 + s, 0.5 - s), (0.5 + s, 0.5 + s), (0.5 - s, 0.5 + s)], w, PATH);
            }
        }
        ProjPocket => {
            p.circle_filled(f.p(0.5, 0.5), f.s(0.45), PART);
            for k in 0..6 {
                let y = 0.15 + 0.14 * k as f32;
                let hw = (0.45f32.powi(2) - (y - 0.5).powi(2)).max(0.0).sqrt() * 0.95;
                path(p, &[(0.5 - hw, y), (0.5 + hw, y)]);
            }
        }
    }
}

// ------------------------------------------------------------------------------- diagrams

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum Diagram {
    #[default]
    Overview,
    TopZ,
    Depth,
    LowestZ,
    StepDown,
    ZStep,
    HelixPitch,
    Stepover,
    LeaveStock,
    PassAngle,
    CutPattern,
    SlopeFlatter,
    SlopeSteeper,
    AngleStep,
    Passes,
    ChamferWidth,
    TSlotWidth,
    ThreadPitch,
    Side,
    Direction,
    Cycle,
    Peck,
    Dwell,
    MaxDepth,
    RefTool,
    Feeds,
    Clearance,
    Tool,
    Tabs,
    Entry,
    Lead,
}

/// Which diagram explains a setting label in the editors.
pub fn for_label(label: &str) -> Option<Diagram> {
    use Diagram::*;
    Some(match label {
        "Top Z" => TopZ,
        "Total depth" | "Slot depth below top" | "Thread length" => Depth,
        "Lowest Z" => LowestZ,
        "Max depth" => MaxDepth,
        "Step down" => StepDown,
        "Z step" => ZStep,
        "Helix pitch (per turn)" => HelixPitch,
        "Stepover" => Stepover,
        "Leave stock" => LeaveStock,
        "Pass angle" => PassAngle,
        "Cut pattern" => CutPattern,
        "Only areas flatter than" => SlopeFlatter,
        "Only areas steeper than" => SlopeSteeper,
        "Angle between passes" => AngleStep,
        "Number of passes" => Passes,
        "Chamfer width" => ChamferWidth,
        "Cut into wall by" => TSlotWidth,
        "Thread pitch" => ThreadPitch,
        "Side" => Side,
        "Direction" => Direction,
        "Cycle" => Cycle,
        "Peck step" => Peck,
        "Dwell" => Dwell,
        "Spindle speed" | "Cut feed" | "Plunge feed" => Feeds,
        "Clearance above stock" => Clearance,
        "Diameter" | "Corner radius" | "Flute length" | "Overall length" | "Included angle" | "Flutes" | "Type" => Tool,
        "Tabs" | "Tab placement" | "Tab spacing" | "Tabs per profile" | "Tab width" | "Tab height" | "Only on straight edges" | "Straight edges longer than" | "Min tabs per edge" | "Max tabs per edge" => Tabs,
        "Entry" | "Ramp angle" => Entry,
        "Lead in / out" | "Lead radius" => Lead,
        _ => return None,
    })
}

/// The values a diagram labels itself with.
pub struct Values<'a> {
    pub op: Option<&'a Operation>,
    pub tool: Option<&'a Tool>,
    pub units: Units,
    pub clearance: f64,
}

impl Values<'_> {
    fn len(&self, v: f64) -> String {
        format!("{}{}", crate::data::fmt_num(v / self.units.factor()), self.units.len_suffix())
    }
}

pub const ALL: [Diagram; 31] = {
    use Diagram::*;
    [
        Overview, TopZ, Depth, LowestZ, StepDown, ZStep, HelixPitch, Stepover, LeaveStock, PassAngle, CutPattern, SlopeFlatter, SlopeSteeper, AngleStep,
        Passes, ChamferWidth, TSlotWidth, ThreadPitch, Side, Direction, Cycle, Peck, Dwell, MaxDepth, RefTool, Feeds, Clearance, Tool, Tabs, Entry, Lead,
    ]
};

pub fn title(d: Diagram) -> &'static str {
    use Diagram::*;
    match d {
        Overview => "How this operation cuts",
        TopZ => "Top Z: where cutting starts",
        Depth => "Total depth below Top Z",
        LowestZ => "Lowest Z: the floor of the cut",
        StepDown => "Step down: depth of each cut level",
        ZStep => "Z step: height between waterline passes",
        HelixPitch => "Helix pitch: drop per turn",
        Stepover => "Stepover: distance between passes",
        LeaveStock => "Leave stock: material left for finishing",
        PassAngle => "Pass angle (top view)",
        CutPattern => "Cut pattern (top view)",
        SlopeFlatter => "Only areas flatter than the angle are cut",
        SlopeSteeper => "Only areas steeper than the angle are cut",
        AngleStep => "Angle between radial passes (top view)",
        Passes => "Number of offset passes",
        ChamferWidth => "Chamfer width (V-bit on the edge)",
        TSlotWidth => "T-slot: how far into the wall",
        ThreadPitch => "Thread pitch: rise per turn",
        Side => "Side: tool position vs. the curve",
        Direction => "Climb or conventional milling (top view)",
        Cycle => "Drill cycles",
        Peck => "Peck step: drill a bit, pull out, repeat",
        Dwell => "Dwell: pause at the bottom of the hole",
        MaxDepth => "V-carve depth, capped at max depth",
        RefTool => "Re-machining: only what the last tool missed",
        Feeds => "Spindle speed, cut feed and plunge feed",
        Clearance => "Clearance: safe height for moves",
        Tool => "Tool dimensions",
        Tabs => "Holding tabs: bridges left at the bottom of the cut",
        Entry => "Entry: how the tool gets down to depth",
        Lead => "Lead in / out: arcs tangent to the profile (top view)",
    }
}

/// The diagram for an operation's overview.
pub fn overview_for(kind: OpKind) -> Diagram {
    use OpKind::*;
    match kind {
        Drill | Tap => Diagram::Peck,
        HoleProfile => Diagram::HelixPitch,
        ThreadMill => Diagram::ThreadPitch,
        Chamfer => Diagram::ChamferWidth,
        VCarve => Diagram::MaxDepth,
        TSlot => Diagram::TSlotWidth,
        ReMachine2D | HReRough | PlungeReRough | Valley => Diagram::RefTool,
        HFinish => Diagram::ZStep,
        Radial => Diagram::AngleStep,
        Offset3DProfile => Diagram::Passes,
        ParallelFinish | Spiral | Pencil | ClearFlats | CurveMachining | Between2 | Offset3DPocket | ProjPocket => Diagram::Stepover,
        HRough | PlungeRough => Diagram::LowestZ,
        _ => Diagram::StepDown,
    }
}

/// Draw a diagram filling the width of `ui` (height `h`).
pub fn diagram(ui: &mut Ui, d: Diagram, v: &Values, h: f32) {
    let w = ui.available_width().min(360.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter_at(r);
    paint_panel(&p, r, d, v);
}

fn paint_panel(p: &Painter, r: Rect, d: Diagram, v: &Values) {
    bg(p, r);
    p.text(r.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, title(d), FontId::proportional(12.0), INK);
    let f = Frame { r: Rect::from_min_max(r.left_top() + vec2(10.0, 22.0), r.right_bottom() - vec2(10.0, 8.0)) };
    paint_diagram(p, &f, d, v);
}

fn section_block(p: &Painter, f: &Frame) {
    rectf(p, f, 0.0, 0.3, 1.0, 1.0, STOCK);
    line(p, f, &[(0.0, 0.3), (1.0, 0.3)], 1.0, STOCK_DARK);
}

fn paint_diagram(p: &Painter, f: &Frame, d: Diagram, v: &Values) {
    use Diagram::*;
    let op = v.op;
    let tk = v.tool.map(|t| t.kind).unwrap_or(ToolKind::Flat);
    let lbl = |x: Option<f64>| x.map(|x| v.len(x)).unwrap_or_default();
    match d {
        Overview | StepDown | Depth | TopZ => {
            section_block(p, f);
            // A pocket cut in levels.
            rectf(p, f, 0.3, 0.3, 0.62, 0.9, Color32::WHITE);
            for k in 1..4 {
                let y = 0.3 + 0.2 * k as f32;
                line(p, f, &[(0.3, y), (0.62, y)], 1.0, Color32::from_rgba_unmultiplied(0, 150, 205, 120));
                txt(p, f, 0.46, y - 0.02, Align2::CENTER_BOTTOM, &format!("level {}", k), 10.0, PATH);
            }
            end_mill(p, f, 0.46, 0.5, 0.12, 0.35, tk);
            match d {
                TopZ => {
                    line(p, f, &[(0.0, 0.3), (1.0, 0.3)], 2.0, HI);
                    txt(p, f, 0.99, 0.28, Align2::RIGHT_BOTTOM, &format!("Top Z {}", lbl(op.map(|o| o.top_z))), 11.5, HI);
                }
                Depth | Overview => dim(p, f, (0.66, 0.3), (0.66, 0.9), &format!("depth {}", lbl(op.map(|o| o.depth))), Align2::LEFT_CENTER),
                _ => dim(p, f, (0.66, 0.3), (0.66, 0.5), &format!("step down {}", lbl(op.map(|o| o.step_down))), Align2::LEFT_CENTER),
            }
        }
        LowestZ => {
            section_block(p, f);
            poly(p, f, &[(0.2, 0.95), (0.8, 0.95), (0.7, 0.55), (0.3, 0.55)], PART, Stroke::NONE);
            rectf(p, f, 0.0, 0.3, 0.2, 0.75, Color32::WHITE);
            rectf(p, f, 0.8, 0.3, 1.0, 0.75, Color32::WHITE);
            p.add(Shape::Vec(Shape::dashed_line(&f.pts(&[(0.0, 0.75), (1.0, 0.75)]), Stroke::new(1.5, HI), 6.0, 4.0)));
            txt(p, f, 0.02, 0.73, Align2::LEFT_BOTTOM, &format!("Lowest Z {}", lbl(op.map(|o| o.depth))), 11.5, HI);
        }
        ZStep => {
            poly(p, f, &[(0.1, 1.0), (0.9, 1.0), (0.75, 0.4), (0.5, 0.15), (0.25, 0.4)], PART, Stroke::NONE);
            for k in 0..4 {
                let y = 0.3 + 0.18 * k as f32;
                let hw = 0.14 + 0.13 * k as f32;
                disc(p, f, 0.5 - hw - 0.04, y, 0.03, PATH);
                disc(p, f, 0.5 + hw + 0.04, y, 0.03, PATH);
            }
            dim(p, f, (0.95, 0.48), (0.95, 0.66), &format!("Z step {}", lbl(op.map(|o| o.step_down))), Align2::RIGHT_CENTER);
        }
        HelixPitch | ThreadPitch => {
            rectf(p, f, 0.05, 0.0, 0.3, 1.0, STOCK);
            rectf(p, f, 0.7, 0.0, 0.95, 1.0, STOCK);
            let pts: Vec<(f32, f32)> = (0..=120).map(|k| (0.5 + 0.17 * (k as f32 * 0.21).sin(), 0.05 + 0.9 * k as f32 / 120.0)).collect();
            line(p, f, &pts, 1.5, PATH);
            let pitch = if d == ThreadPitch { op.map(|o| o.pitch) } else { op.map(|o| o.step_down) };
            let turn = 0.9 * (TAU / 0.21) / 120.0;
            dim(p, f, (0.98, 0.3), (0.98, 0.3 + turn), &lbl(pitch), Align2::RIGHT_CENTER);
            if d == ThreadPitch {
                for k in 0..8 {
                    let y = 0.08 + 0.12 * k as f32;
                    poly(p, f, &[(0.3, y), (0.36, y + 0.06), (0.3, y + 0.12)], STOCK_DARK, Stroke::NONE);
                    poly(p, f, &[(0.7, y), (0.64, y + 0.06), (0.7, y + 0.12)], STOCK_DARK, Stroke::NONE);
                }
            }
        }
        Stepover => {
            // Side view: tool positions next to each other with scallops between.
            section_block(p, f);
            let step = op.map(|o| o.stepover_pct as f32 / 100.0).unwrap_or(0.5).clamp(0.05, 0.95);
            let tw = 0.2;
            for k in 0..3 {
                let x = 0.25 + k as f32 * tw * step;
                end_mill(p, f, x, 0.62, tw, 0.32, tk);
            }
            dim(p, f, (0.25, 0.82), (0.25 + tw * step, 0.82), &format!("stepover {:.0}% of tool", step * 100.0), Align2::LEFT_TOP);
            dim(p, f, (0.25 - tw * 0.5, 0.18), (0.25 + tw * 0.5, 0.18), &format!("Ø {}", lbl(v.tool.map(|t| t.dia))), Align2::CENTER_BOTTOM);
        }
        LeaveStock => {
            rectf(p, f, 0.0, 0.0, 0.45, 1.0, PART);
            rectf(p, f, 0.45, 0.0, 0.55, 1.0, Color32::from_rgb(255, 215, 150));
            end_mill(p, f, 0.68, 0.85, 0.24, 0.6, tk);
            dim(p, f, (0.45, 0.93), (0.55, 0.93), "", Align2::CENTER_TOP);
            txt(p, f, 0.5, 0.97, Align2::CENTER_TOP, &format!("leave {}", lbl(op.map(|o| o.leave_stock))), 11.5, DIM);
            txt(p, f, 0.22, 0.5, Align2::CENTER_CENTER, "part", 12.0, PART_DARK);
        }
        PassAngle => {
            let a = op.map(|o| o.angle as f32).unwrap_or(0.0).to_radians();
            closed(p, f, &[(0.05, 0.05), (0.95, 0.05), (0.95, 0.95), (0.05, 0.95)], 1.0, STOCK_DARK);
            for k in -3..=3 {
                let o = k as f32 * 0.11;
                let (c, s) = (a.cos(), -a.sin());
                let (cx, cy) = (0.5 - s * o * 0.6, 0.5 + c * o);
                line(p, f, &[(cx - c * 0.3, cy - s * 0.42), (cx + c * 0.3, cy + s * 0.42)], 1.2, PATH);
            }
            p.add(Shape::line(arc(f, 0.5, 0.5, 0.2, 0.0, -a), Stroke::new(1.5, DIM)));
            line(p, f, &[(0.5, 0.5), (0.8, 0.5)], 1.0, DIM);
            txt(p, f, 0.75, 0.42, Align2::LEFT_BOTTOM, &format!("{}°", crate::data::fmt_num(a.to_degrees() as f64)), 12.0, DIM);
        }
        CutPattern => {
            let off = op.map(|o| o.offset_pattern).unwrap_or(false);
            for (x0, is_off) in [(0.0, false), (0.52, true)] {
                let c = if is_off == off { HI } else { Color32::from_gray(170) };
                closed(p, f, &[(x0, 0.05), (x0 + 0.46, 0.05), (x0 + 0.46, 0.85), (x0, 0.85)], if is_off == off { 2.0 } else { 1.0 }, c);
                if is_off {
                    for k in 0..4 {
                        let s = 0.04 + 0.08 * k as f32;
                        closed(p, f, &[(x0 + 0.23 - s * 0.7, 0.45 - s), (x0 + 0.23 + s * 0.7, 0.45 - s), (x0 + 0.23 + s * 0.7, 0.45 + s), (x0 + 0.23 - s * 0.7, 0.45 + s)], 1.2, PATH);
                    }
                } else {
                    let mut pts = vec![];
                    for k in 0..7 {
                        let y = 0.1 + 0.115 * k as f32;
                        let (a, b) = if k % 2 == 0 { (x0 + 0.04, x0 + 0.42) } else { (x0 + 0.42, x0 + 0.04) };
                        pts.push((a, y));
                        pts.push((b, y));
                    }
                    line(p, f, &pts, 1.2, PATH);
                }
                txt(p, f, x0 + 0.23, 0.98, Align2::CENTER_BOTTOM, if is_off { "Offset" } else { "Zig-zag" }, 11.5, c);
            }
        }
        SlopeFlatter | SlopeSteeper => {
            let lim = op.map(|o| if d == SlopeFlatter { o.slope_max } else { o.slope_min } as f32).unwrap_or(45.0);
            let surf: [(f32, f32); 6] = [(0.0, 0.85), (0.25, 0.8), (0.35, 0.35), (0.65, 0.3), (0.75, 0.8), (1.0, 0.85)];
            poly(p, f, &[(0.0, 1.0), (0.0, 0.85), (0.25, 0.8), (0.35, 0.35), (0.65, 0.3), (0.75, 0.8), (1.0, 0.85), (1.0, 1.0)][..], PART, Stroke::NONE);
            for w in surf.windows(2) {
                let (a, b) = (w[0], w[1]);
                let ang = ((b.1 - a.1).abs() * f.r.height()).atan2((b.0 - a.0).abs() * f.r.width()).to_degrees();
                let cut = if d == SlopeFlatter { ang <= lim } else { ang >= lim };
                line(p, f, &[(a.0, a.1 - 0.04), (b.0, b.1 - 0.04)], if cut { 3.0 } else { 1.0 }, if cut { PATH } else { Color32::from_gray(160) });
            }
            txt(p, f, 0.02, 0.05, Align2::LEFT_TOP, &format!("limit {}°  (blue = machined)", crate::data::fmt_num(lim as f64)), 11.5, DIM);
        }
        AngleStep => {
            let st = op.map(|o| o.angle_step as f32).unwrap_or(3.0).max(0.5);
            let n = (360.0 / st).round().clamp(4.0, 72.0) as usize;
            for k in 0..n {
                let a = TAU * k as f32 / n as f32;
                line(p, f, &[(0.5, 0.5), (0.5 + 0.45 * a.cos() * 0.6, 0.5 + 0.45 * a.sin())], 1.0, PATH);
            }
            p.add(Shape::line(arc(f, 0.5, 0.5, 0.35, 0.0, TAU / n as f32), Stroke::new(2.0, DIM)));
            txt(p, f, 0.8, 0.55, Align2::LEFT_CENTER, &format!("{}°", crate::data::fmt_num(st as f64)), 12.0, DIM);
        }
        Passes => {
            rectf(p, f, 0.38, 0.3, 0.62, 0.7, PART);
            let n = op.map(|o| o.passes).unwrap_or(3).clamp(1, 6);
            for k in 0..n {
                let s = 0.06 + 0.06 * k as f32;
                closed(p, f, &[(0.38 - s * 0.6, 0.3 - s), (0.62 + s * 0.6, 0.3 - s), (0.62 + s * 0.6, 0.7 + s), (0.38 - s * 0.6, 0.7 + s)], 1.3, PATH);
            }
            txt(p, f, 0.98, 0.95, Align2::RIGHT_BOTTOM, &format!("{} passes", n), 12.0, DIM);
        }
        ChamferWidth => {
            poly(p, f, &[(0.0, 0.3), (0.55, 0.3), (0.75, 0.5), (0.75, 1.0), (0.0, 1.0)], PART, Stroke::NONE);
            poly(p, f, &[(0.55, 0.3), (0.75, 0.3), (0.75, 0.5)], Color32::WHITE, Stroke::new(1.5, HI));
            end_mill(p, f, 0.75, 0.6, 0.36, 0.5, ToolKind::VBit);
            line(p, f, &[(0.55, 0.3), (0.55, 0.85)], 0.8, DIM);
            line(p, f, &[(0.75, 0.5), (0.75, 0.85)], 0.8, DIM);
            dim(p, f, (0.55, 0.82), (0.75, 0.82), "", Align2::CENTER_TOP);
            txt(p, f, 0.53, 0.82, Align2::RIGHT_CENTER, &format!("width {}", lbl(op.map(|o| o.width))), 11.5, DIM);
        }
        TSlotWidth => {
            rectf(p, f, 0.0, 0.0, 0.5, 1.0, PART);
            rectf(p, f, 0.38, 0.55, 0.5, 0.75, Color32::WHITE);
            rectf(p, f, 0.38, 0.57, 0.95, 0.73, TOOL);
            rectf(p, f, 0.86, 0.05, 0.93, 0.57, Color32::from_gray(120));
            dim(p, f, (0.38, 0.85), (0.5, 0.85), &format!("into wall {}", lbl(op.map(|o| o.width))), Align2::LEFT_TOP);
            dim(p, f, (0.6, 0.0), (0.6, 0.65), &format!("depth {}", lbl(op.map(|o| o.depth))), Align2::LEFT_CENTER);
        }
        Side => {
            let side = op.map(|o| o.side).unwrap_or(crate::model::Side::Outside);
            rectf(p, f, 0.0, 0.3, 0.5, 1.0, PART);
            txt(p, f, 0.25, 0.65, Align2::CENTER_CENTER, "inside", 11.5, PART_DARK);
            txt(p, f, 0.8, 0.95, Align2::CENTER_BOTTOM, "outside", 11.5, INK);
            for (x, s, name) in [(0.3, crate::model::Side::Inside, "Inside"), (0.5, crate::model::Side::On, "On"), (0.7, crate::model::Side::Outside, "Outside")] {
                let on = s == side;
                let c = if on { HI } else { Color32::from_gray(150) };
                p.circle_stroke(f.p(x, 0.2), f.s(0.08), Stroke::new(if on { 2.5 } else { 1.0 }, c));
                txt(p, f, x, 0.0, Align2::CENTER_TOP, name, 10.5, c);
            }
            line(p, f, &[(0.5, 0.3), (0.5, 1.0)], 2.0, PART_DARK);
        }
        Direction => {
            let climb = op.map(|o| o.climb).unwrap_or(true);
            rectf(p, f, 0.0, 0.0, 1.0, 0.4, PART);
            for (x, is_climb) in [(0.27, true), (0.73, false)] {
                let c = if is_climb == climb { HI } else { Color32::from_gray(150) };
                disc(p, f, x, 0.55, 0.13, TOOL);
                p.add(Shape::line(arc(f, x, 0.55, 0.17, -0.3, -2.9), Stroke::new(1.5, TOOL_DARK)));
                let dir = if is_climb { -1.0 } else { 1.0 };
                arrow(p, f, (x - 0.12 * dir, 0.85), (x + 0.12 * dir, 0.85), c);
                txt(p, f, x, 1.0, Align2::CENTER_BOTTOM, if is_climb { "Climb" } else { "Conventional" }, 11.5, c);
            }
            txt(p, f, 0.5, 0.2, Align2::CENTER_CENTER, "material", 11.5, PART_DARK);
        }
        Cycle | Peck | Dwell => {
            section_block(p, f);
            rectf(p, f, 0.42, 0.3, 0.58, 0.95, Color32::WHITE);
            let cyc = op.map(|o| o.cycle).unwrap_or_default();
            let peck = matches!(cyc, DrillCycle::Deep | DrillCycle::BreakChip) && d != Dwell;
            let mut pts = vec![(0.3, 0.16), (0.3, 0.3)];
            if peck {
                for k in 1..4 {
                    let y = 0.3 + 0.2 * k as f32;
                    pts.push((0.3, y));
                    pts.push((0.3, if cyc == DrillCycle::BreakChip { y - 0.06 } else { 0.25 }));
                }
                pts.push((0.3, 0.92));
            } else {
                pts.push((0.3, 0.92));
            }
            pts.push((0.3, 0.16));
            line(p, f, &pts, 1.5, PATH);
            end_mill(p, f, 0.5, 0.6, 0.12, 0.45, ToolKind::Drill);
            if peck {
                dim(p, f, (0.75, 0.3), (0.75, 0.5), &format!("peck {}", lbl(op.map(|o| o.peck))), Align2::LEFT_CENTER);
            } else {
                dim(p, f, (0.75, 0.3), (0.75, 0.92), &format!("depth {}", lbl(op.map(|o| o.depth))), Align2::LEFT_CENTER);
            }
            if cyc == DrillCycle::Countersink || d == Dwell {
                circle(p, f, 0.15, 0.85, 0.07, 1.5, DIM);
                line(p, f, &[(0.15, 0.85), (0.15, 0.8), (0.18, 0.85)], 1.5, DIM);
                txt(p, f, 0.15, 0.73, Align2::CENTER_BOTTOM, &format!("{} s", crate::data::fmt_num(op.map(|o| o.dwell).unwrap_or(0.0))), 11.0, DIM);
            }
            txt(p, f, 0.0, 0.0, Align2::LEFT_TOP, cyc.label(), 11.0, INK);
        }
        MaxDepth => {
            section_block(p, f);
            poly(p, f, &[(0.1, 0.3), (0.9, 0.3), (0.5, 1.2)], Color32::from_rgba_unmultiplied(255, 255, 255, 120), Stroke::NONE);
            poly(p, f, &[(0.1, 0.3), (0.9, 0.3), (0.72, 0.75), (0.28, 0.75)], Color32::WHITE, Stroke::new(1.5, PATH));
            p.add(Shape::Vec(Shape::dashed_line(&f.pts(&[(0.0, 0.75), (1.0, 0.75)]), Stroke::new(1.2, HI), 5.0, 4.0)));
            dim(p, f, (0.95, 0.3), (0.95, 0.75), &format!("max {}", lbl(op.map(|o| o.depth))), Align2::RIGHT_CENTER);
        }
        RefTool => {
            poly(p, f, &[(0.0, 1.0), (0.0, 0.1), (0.15, 0.1), (0.15, 0.85), (0.85, 0.85), (0.85, 0.1), (1.0, 0.1), (1.0, 1.0)], PART, Stroke::NONE);
            poly(p, f, &[(0.15, 0.85), (0.15, 0.65), (0.3, 0.85)], HI, Stroke::NONE);
            poly(p, f, &[(0.85, 0.85), (0.85, 0.65), (0.7, 0.85)], HI, Stroke::NONE);
            p.circle_stroke(f.p(0.5, 0.6), f.s(0.25), Stroke::new(1.5, Color32::from_gray(140)));
            disc(p, f, 0.22, 0.77, 0.07, TOOL);
            txt(p, f, 0.5, 0.6, Align2::CENTER_CENTER, "previous tool", 11.0, INK);
            txt(p, f, 0.5, 0.97, Align2::CENTER_BOTTOM, "pink = left over, cut by the smaller tool", 11.0, HI);
        }
        Feeds => {
            section_block(p, f);
            end_mill(p, f, 0.45, 0.45, 0.14, 0.4, tk);
            p.add(Shape::line(arc(f, 0.45, 0.12, 0.12, 0.3, 2.8), Stroke::new(1.5, DIM)));
            txt(p, f, 0.6, 0.06, Align2::LEFT_TOP, &format!("{} RPM", op.map(|o| o.spindle.round()).unwrap_or(0.0)), 11.5, DIM);
            arrow(p, f, (0.55, 0.5), (0.85, 0.5), PATH);
            txt(p, f, 0.86, 0.45, Align2::RIGHT_BOTTOM, &format!("cut {}", op.map(|o| crate::data::fmt_num((o.feed / v.units.factor()).round())).unwrap_or_default()), 11.5, PATH);
            arrow(p, f, (0.2, 0.05), (0.2, 0.4), PATH);
            txt(p, f, 0.22, 0.25, Align2::LEFT_CENTER, &format!("plunge {}", op.map(|o| crate::data::fmt_num((o.plunge_feed / v.units.factor()).round())).unwrap_or_default()), 11.5, PATH);
        }
        Clearance => {
            section_block(p, f);
            rectf(p, f, 0.3, 0.3, 0.6, 0.6, Color32::WHITE);
            p.add(Shape::Vec(Shape::dashed_line(&f.pts(&[(0.0, 0.08), (1.0, 0.08)]), Stroke::new(1.5, HI), 6.0, 4.0)));
            line(p, f, &[(0.2, 0.5), (0.2, 0.08), (0.75, 0.08), (0.75, 0.5)], 1.5, Color32::from_rgb(230, 0, 0));
            dim(p, f, (0.92, 0.08), (0.92, 0.3), &format!("clearance {}", v.len(v.clearance)), Align2::RIGHT_CENTER);
        }
        Entry => {
            // Side view along the profile: the tool path comes down a slope, or straight down.
            section_block(p, f);
            let ramp = op.map(|o| o.entry != EntryKind::Plunge).unwrap_or(true);
            let spiral = op.map(|o| o.entry == EntryKind::Spiral).unwrap_or(false);
            rectf(p, f, 0.0, 0.3, 1.0, 0.72, Color32::from_rgb(255, 222, 170));
            if ramp {
                poly(p, f, &[(0.12, 0.3), (0.62, 0.72), (0.12, 0.72)], STOCK, Stroke::NONE);
                line(p, f, &[(0.12, 0.3), (0.62, 0.72), (0.98, 0.72)], 2.0, PATH);
                p.add(Shape::line(arc(f, 0.12, 0.3, 0.22, 0.0, 0.62), Stroke::new(1.3, DIM)));
                line(p, f, &[(0.12, 0.3), (0.45, 0.3)], 1.0, DIM);
                txt(p, f, 0.47, 0.36, Align2::LEFT_CENTER, &format!("{}°", crate::data::fmt_num(op.map(|o| o.ramp_angle).unwrap_or(5.0))), 12.0, DIM);
                txt(p, f, 0.99, 0.68, Align2::RIGHT_BOTTOM, if spiral { "spirals down on a helix" } else { "ramps down along the path" }, 11.0, INK);
            } else {
                line(p, f, &[(0.12, 0.3), (0.12, 0.72), (0.98, 0.72)], 2.0, PATH);
                arrow(p, f, (0.2, 0.36), (0.2, 0.62), DIM);
                txt(p, f, 0.24, 0.5, Align2::LEFT_CENTER, "plunges straight down", 11.0, INK);
            }
            end_mill(p, f, 0.12, 0.3, 0.09, 0.15, tk);
        }
        Lead => {
            // Top view: the part, the tool path round it, and a quarter arc in and out.
            let arcs = op.map(|o| o.lead == LeadKind::Arc).unwrap_or(true);
            rectf(p, f, 0.3, 0.1, 0.95, 0.75, PART);
            txt(p, f, 0.62, 0.42, Align2::CENTER_CENTER, "part", 12.0, PART_DARK);
            closed(p, f, &[(0.24, 0.0), (1.0, 0.0), (1.0, 0.86), (0.24, 0.86)], 1.5, PATH);
            let aspect = f.r.height() / f.r.width();
            if arcs {
                // Centre left of the path's corner side; the same radius in pixels both ways.
                let (ry, rx) = (0.3, 0.3 * aspect);
                let pts = |a0: f32, a1: f32| -> Vec<Pos2> { (0..=16).map(|k| { let a = a0 + (a1 - a0) * k as f32 / 16.0; f.p(0.24 - rx + rx * a.cos(), 0.45 + ry * a.sin()) }).collect() };
                p.add(Shape::line(pts(PI / 2.0, 0.0), Stroke::new(2.0, HI)));
                p.add(Shape::line(pts(0.0, -PI / 2.0), Stroke::new(2.0, HI)));
                txt(p, f, 0.24 - rx, 0.78, Align2::CENTER_TOP, "in", 11.0, HI);
                txt(p, f, 0.24 - rx, 0.12, Align2::CENTER_BOTTOM, "out", 11.0, HI);
                dim(p, f, (0.24 - rx, 0.45), (0.24, 0.45), "", Align2::CENTER_BOTTOM);
                txt(p, f, 0.26, 0.97, Align2::LEFT_BOTTOM, &format!("radius {}", lbl(op.map(|o| o.lead_radius))), 11.5, DIM);
            } else {
                disc(p, f, 0.24, 0.45, 0.05, TOOL);
                txt(p, f, 0.2, 0.45, Align2::RIGHT_CENTER, "plunges on", 11.0, INK);
                txt(p, f, 0.2, 0.58, Align2::RIGHT_CENTER, "the profile", 11.0, INK);
            }
        }
        Tabs => {
            // Looking at the wall of the cut from the side: the slot is cut away except for the tabs.
            section_block(p, f);
            rectf(p, f, 0.0, 0.3, 1.0, 0.9, Color32::WHITE);
            let shape = op.map(|o| o.tab_shape).unwrap_or(TabShape::Rectangular);
            let tri = shape == TabShape::Triangular;
            for x in [0.22, 0.56] {
                if tri {
                    poly(p, f, &[(x - 0.1, 0.9), (x, 0.66), (x + 0.1, 0.9)], STOCK, Stroke::new(1.0, STOCK_DARK));
                } else if shape != TabShape::None {
                    poly(p, f, &[(x - 0.08, 0.9), (x - 0.08, 0.66), (x + 0.08, 0.66), (x + 0.08, 0.9)], STOCK, Stroke::new(1.0, STOCK_DARK));
                }
            }
            if shape == TabShape::None {
                txt(p, f, 0.5, 0.6, Align2::CENTER_CENTER, "no tabs: the part is cut free", 11.5, INK);
                return;
            }
            let w = if tri { 0.1 } else { 0.08 };
            dim(p, f, (0.22 - w, 0.97), (0.22 + w, 0.97), "", Align2::CENTER_TOP);
            txt(p, f, 0.22 + w + 0.02, 0.97, Align2::LEFT_CENTER, &format!("width {}", lbl(op.map(|o| o.tab_width))), 11.5, DIM);
            dim(p, f, (0.95, 0.66), (0.95, 0.9), &format!("height {}", lbl(op.map(|o| o.tab_height))), Align2::RIGHT_CENTER);
            if op.map(|o| o.tab_placement == TabPlacement::Spacing).unwrap_or(true) {
                dim(p, f, (0.22, 0.5), (0.56, 0.5), &format!("spacing {}", lbl(op.map(|o| o.tab_spacing))), Align2::CENTER_BOTTOM);
            } else {
                txt(p, f, 0.39, 0.5, Align2::CENTER_CENTER, &format!("{} per profile", op.map(|o| o.tab_count).unwrap_or(4)), 11.5, DIM);
            }
            txt(p, f, 0.01, 0.32, Align2::LEFT_TOP, if tri { "triangular" } else { "rectangular" }, 11.0, INK);
        }
        Tool => {
            let Some(t) = v.tool else { return };
            let x = 0.25;
            end_mill(p, f, x, 0.95, 0.22, 0.55, t.kind);
            dim(p, f, (x - 0.11, 0.99), (x + 0.11, 0.99), "", Align2::CENTER_TOP);
            dim(p, f, (0.06, 0.4), (0.06, 0.95), "", Align2::RIGHT_CENTER);
            dim(p, f, (0.44, 0.05), (0.44, 0.95), "", Align2::LEFT_CENTER);
            let mut rows = vec![
                format!("Diameter  {}", v.len(t.dia)),
                format!("Flute length  {}", v.len(t.flute_len)),
                format!("Overall length  {}", v.len(t.length)),
                format!("{} flutes", t.flutes),
            ];
            match t.kind {
                ToolKind::VBit => rows.push(format!("Included angle  {}°", crate::data::fmt_num(t.angle))),
                ToolKind::CornerRadius => rows.push(format!("Corner radius  {}", v.len(t.corner_r))),
                _ => {}
            }
            for (k, r) in rows.iter().enumerate() {
                txt(p, f, 0.52, 0.08 + 0.17 * k as f32, Align2::LEFT_CENTER, r, 11.5, if k < 3 { DIM } else { INK });
            }
        }
    }
}
