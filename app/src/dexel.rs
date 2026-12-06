//! Material-removal simulation on a tri-dexel model: three grids of rays (along X, Y and Z)
//! through the stock, each ray holding the stretches of it that are still material. Unlike the
//! Z-map it keeps undercuts (T-slot cutters) and shows holes that go right through.
//!
//! Each end of a stretch remembers the surface normal of the cutter that made it, so the surface
//! drawn from the model (`take_meshes`, by dual contouring) keeps its sharp edges and smooth curves.

use crate::model::{Holder, Job, Tool, ToolKind};
use crate::sim::Quality;
use rayon::prelude::*;

/// A stretch of material on a ray, from `a` to `b`, with the outward normals at both ends and
/// what made each end: 0 the uncut stock, else the operation that cut it (its place in the job
/// plus one), with `RUB` added where the shank or the holder touched it, not the flutes.
#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub a: f32,
    pub b: f32,
    pub na: [f32; 3],
    pub nb: [f32; 3],
    pub ta: u16,
    pub tb: u16,
}

/// Added to a tag: the surface was made or touched by the shank or the holder.
pub const RUB: u16 = 0x8000;
/// A cut surface whose operation is not known.
pub const CUT: u16 = 0x7fff;

/// What part of the tool a piece is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Zone {
    Flute,
    Shank,
    Holder,
}

/// One convex piece of a cutter, measured up from its tip.
#[derive(Clone, Copy, Debug)]
enum Part {
    /// A disc or shaft of radius `r` from height `z0` to `z1`.
    Cyl { r: f64, z0: f64, z1: f64 },
    /// The ball of a ball-nose cutter (centre at height `r`).
    Ball { r: f64 },
    /// The point of a V-bit: radius grows by `t` per unit of height, up to `r`.
    Cone { r: f64, t: f64 },
    /// The rounded corner of a corner-radius cutter.
    Torus { r: f64, rc: f64 },
}

impl Part {
    fn is_profile(&self) -> bool {
        matches!(self, Part::Cone { .. } | Part::Torus { .. })
    }
}

/// A cutter as the pieces it is made of: flutes, shank and holder.
#[derive(Clone, Debug)]
pub struct Cutter {
    parts: Vec<(Part, Zone)>,
    /// Widest radius of the flutes and shank, and the height of the holder's nose above the tip.
    r: f64,
    top: f64,
    /// The holder's widest radius and how high it ends above the tip (0 without a holder).
    holder_r: f64,
    holder_top: f64,
}

impl Cutter {
    pub fn new(tool: &Tool, holder: Option<&Holder>) -> Cutter {
        let r = tool.radius().max(1e-3);
        let rs = tool.shank_radius().max(1e-3);
        let len = tool.stickout();
        // Flutes up to `fl`; without a flute length the whole tool cuts.
        let fl = if tool.flute_len > 0.0 { tool.flute_len.min(len) } else { len };
        let mut parts = vec![];
        let mut top = len;
        // A straight body from `z0`: flutes up to the flute length, shank above.
        let body = |parts: &mut Vec<(Part, Zone)>, z0: f64, top: f64| {
            let f = fl.clamp(z0, top);
            if f > z0 + 1e-9 {
                parts.push((Part::Cyl { r, z0, z1: f }, Zone::Flute));
            }
            if top > f + 1e-9 {
                parts.push((Part::Cyl { r: rs, z0: f, z1: top }, Zone::Shank));
            }
        };
        match tool.kind {
            ToolKind::Flat | ToolKind::Drill => body(&mut parts, 0.0, len),
            ToolKind::TSlot => {
                let t = if tool.flute_len > 0.0 { tool.flute_len.min(len) } else { r * 0.5 };
                parts.push((Part::Cyl { r, z0: 0.0, z1: t }, Zone::Flute));
                top = len.max(t + 1.0);
                parts.push((Part::Cyl { r: rs, z0: t, z1: top }, Zone::Shank));
            }
            ToolKind::VBit => {
                let t = tool.half_tan();
                let hp = r / t;
                top = len.max(hp + 1.0);
                parts.push((Part::Cone { r, t }, Zone::Flute));
                body(&mut parts, hp, top);
            }
            ToolKind::Ball | ToolKind::CornerRadius => {
                let rc = tool.eff_corner();
                if rc < 1e-9 {
                    body(&mut parts, 0.0, len);
                } else {
                    top = len.max(rc + 1.0);
                    if rc >= r - 1e-9 {
                        parts.push((Part::Ball { r }, Zone::Flute));
                    } else {
                        parts.push((Part::Torus { r, rc }, Zone::Flute));
                    }
                    body(&mut parts, rc.min(r), top);
                }
            }
        }
        // The holder: its taper as a few steps (each as wide as the taper gets in it), then its body.
        let (mut holder_r, mut holder_top) = (0.0f64, 0.0);
        if let Some(h) = holder.filter(|h| h.height() > 1e-6 && h.nose_dia.max(h.body_dia) > 1e-6) {
            let mut z = top;
            if h.nose_len > 1e-6 {
                const STEPS: usize = 6;
                for k in 0..STEPS {
                    let (z0, z1) = (h.nose_len * k as f64 / STEPS as f64, h.nose_len * (k + 1) as f64 / STEPS as f64);
                    let pr = h.radius_at(z0).max(h.radius_at(z1 - 1e-9));
                    if pr > 1e-6 {
                        parts.push((Part::Cyl { r: pr, z0: top + z0, z1: top + z1 }, Zone::Holder));
                        holder_r = holder_r.max(pr);
                    }
                }
                z += h.nose_len;
            }
            if h.body_len > 1e-6 && h.body_dia > 1e-6 {
                parts.push((Part::Cyl { r: h.body_dia * 0.5, z0: z, z1: z + h.body_len }, Zone::Holder));
                holder_r = holder_r.max(h.body_dia * 0.5);
                z += h.body_len;
            }
            holder_top = z;
        }
        Cutter { parts, r: r.max(rs), top, holder_r, holder_top }
    }
}

/// A straight move of a cutter's tip from `a` to `b`.
#[derive(Clone, Copy, Debug)]
pub struct CutMove {
    /// Index into the cutters handed to `cut`.
    pub cutter: usize,
    pub a: [f64; 3],
    pub b: [f64; 3],
    /// What the surfaces it leaves are tagged with: the operation's place in the job plus one.
    pub tag: u16,
}

/// A stretch of a ray inside the swept cutter, with the normals of the surfaces it leaves.
struct Hit {
    lo: f64,
    hi: f64,
    nlo: [f64; 3],
    nhi: [f64; 3],
    /// The tag of the surfaces it leaves (see `Seg`).
    tag: u16,
}

fn unit(v: [f64; 3], fallback: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-12 {
        fallback
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

/// Nearest point of the segment p0-p1 to `p`, and how far along it is (0..1).
fn near2(p: [f64; 2], p0: [f64; 2], p1: [f64; 2]) -> ([f64; 2], f64) {
    let g = [p1[0] - p0[0], p1[1] - p0[1]];
    let g2 = g[0] * g[0] + g[1] * g[1];
    if g2 < 1e-24 {
        return (p0, 0.0);
    }
    let s = (((p[0] - p0[0]) * g[0] + (p[1] - p0[1]) * g[1]) / g2).clamp(0.0, 1.0);
    ([p0[0] + g[0] * s, p0[1] + g[1] * s], s)
}

/// Narrow (t0, t1) to where lo <= k*t + c <= hi.
fn clip(k: f64, c: f64, lo: f64, hi: f64, t: &mut (f64, f64)) {
    if k.abs() < 1e-12 {
        if c < lo || c > hi {
            *t = (1.0, 0.0);
        }
    } else {
        let (ta, tb) = ((lo - c) / k, (hi - c) / k);
        t.0 = t.0.max(ta.min(tb));
        t.1 = t.1.min(ta.max(tb));
    }
}

/// Where a level ray (along axis `ax` = 0 or 1, at `q` on the other level axis) is within `r`
/// of the segment p0-p1.
fn capsule(ax: usize, q: f64, p0: [f64; 2], p1: [f64; 2], r: f64) -> Option<(f64, f64)> {
    let o = 1 - ax;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in [p0, p1] {
        let w = q - p[o];
        let h2 = r * r - w * w;
        if h2 >= 0.0 {
            let h = h2.sqrt();
            lo = lo.min(p[ax] - h);
            hi = hi.max(p[ax] + h);
        }
    }
    let g = [p1[0] - p0[0], p1[1] - p0[1]];
    let lg = (g[0] * g[0] + g[1] * g[1]).sqrt();
    if lg > 1e-12 {
        let gh = [g[0] / lg, g[1] / lg];
        let nn = [-gh[1], gh[0]];
        let w = q - p0[o];
        let mut t = (f64::NEG_INFINITY, f64::INFINITY);
        clip(gh[ax], gh[o] * w, 0.0, lg, &mut t);
        clip(nn[ax], nn[o] * w, -r, r, &mut t);
        if t.0 <= t.1 {
            lo = lo.min(t.0 + p0[ax]);
            hi = hi.max(t.1 + p0[ax]);
        }
    }
    (lo < hi).then_some((lo, hi))
}

/// The normal of the surface swept by the rim of a disc (at `u` from its centre) moving along `d`.
fn rim_normal(u: [f64; 2], d: [f64; 3], up: bool) -> [f64; 3] {
    let n = [u[0] * d[2], u[1] * d[2], -(u[0] * d[0] + u[1] * d[1])];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if l < 1e-12 || (n[2] / l).abs() < 1e-6 {
        return [-u[0], -u[1], 0.0];
    }
    let k = if (n[2] > 0.0) == up { 1.0 / l } else { -1.0 / l };
    [n[0] * k, n[1] * k, n[2] * k]
}

/// A move with what is needed over and over worked out once.
struct Sweep<'a> {
    cutter: &'a Cutter,
    a: [f64; 3],
    b: [f64; 3],
    e: [f64; 2],
    e2: f64,
    dz: f64,
    /// Which pieces of the cutter this sweep is of.
    class: Class,
    /// The operation's tag.
    tag: u16,
}

/// The pieces of a cutter one sweep takes: its straight flutes and shank, its profile parts
/// (cone, rounded corner), or its holder.
#[derive(Clone, Copy, PartialEq)]
enum Class {
    Body,
    Profile,
    Holder,
}

impl Sweep<'_> {
    fn at(&self, s: f64) -> [f64; 2] {
        [self.a[0] + self.e[0] * s, self.a[1] + self.e[1] * s]
    }

    /// Stretches of the ray along `ax` through `p` (its own coordinate is ignored) that the move removes.
    fn hits(&self, ax: usize, p: [f64; 3], out: &mut Vec<Hit>) {
        for (part, zone) in &self.cutter.parts {
            let class = if *zone == Zone::Holder {
                Class::Holder
            } else if part.is_profile() {
                Class::Profile
            } else {
                Class::Body
            };
            if class != self.class {
                continue;
            }
            let h = match *part {
                Part::Cyl { r, z0, z1 } => {
                    if ax == 2 {
                        self.cyl_z(r, z0, z1, p)
                    } else {
                        self.cyl_level(ax, r, z0, z1, p)
                    }
                }
                Part::Ball { r } => self.ball(ax, r, p),
                Part::Cone { .. } | Part::Torus { .. } => {
                    if ax == 2 {
                        self.profile_z(part, p)
                    } else {
                        self.profile_level(ax, part, p)
                    }
                }
            };
            if let Some(mut h) = h {
                if h.hi > h.lo {
                    h.tag = if *zone == Zone::Flute { self.tag } else { self.tag | RUB };
                    out.push(h);
                }
            }
        }
    }

    fn cyl_z(&self, r: f64, z0: f64, z1: f64, p: [f64; 3]) -> Option<Hit> {
        let w = [p[0] - self.a[0], p[1] - self.a[1]];
        // The part of the move during which the disc is over the ray.
        let (sa, sb, free_a, free_b) = if self.e2 < 1e-18 {
            if w[0] * w[0] + w[1] * w[1] > r * r {
                return None;
            }
            (0.0, 1.0, false, false)
        } else {
            let t0 = (w[0] * self.e[0] + w[1] * self.e[1]) / self.e2;
            let perp2 = w[0] * w[0] + w[1] * w[1] - t0 * t0 * self.e2;
            if perp2 > r * r {
                return None;
            }
            let half = ((r * r - perp2) / self.e2).sqrt();
            let (ta, tb) = (t0 - half, t0 + half);
            if tb < 0.0 || ta > 1.0 {
                return None;
            }
            (ta.max(0.0), tb.min(1.0), ta > 0.0, tb < 1.0)
        };
        let (za, zb) = (self.a[2] + self.dz * sa, self.a[2] + self.dz * sb);
        let d = [self.e[0], self.e[1], self.dz];
        let rim = |s: f64, free: bool, up: bool| -> [f64; 3] {
            let flat = [0.0, 0.0, if up { 1.0 } else { -1.0 }];
            if !free || self.dz.abs() < 1e-12 {
                return flat;
            }
            let c = self.at(s);
            rim_normal([(p[0] - c[0]) / r, (p[1] - c[1]) / r], d, up)
        };
        // The lowest the disc's underside gets over the ray, and the highest its top gets.
        let (lo_s, lo_free, hi_s, hi_free) = if za <= zb { (sa, free_a, sb, free_b) } else { (sb, free_b, sa, free_a) };
        Some(Hit { tag: 0, lo: za.min(zb) + z0, hi: za.max(zb) + z1, nlo: rim(lo_s, lo_free, true), nhi: rim(hi_s, hi_free, false) })
    }

    fn cyl_level(&self, ax: usize, r: f64, z0: f64, z1: f64, p: [f64; 3]) -> Option<Hit> {
        let z = p[2];
        // The part of the move during which the disc spans this height; `rim`: an end of that
        // part where the disc's underside (true) or top (false) passes the height.
        let (s0, s1, rim0, rim1) = if self.dz.abs() < 1e-12 {
            if z < self.a[2] + z0 || z > self.a[2] + z1 {
                return None;
            }
            (0.0, 1.0, None, None)
        } else {
            let s_top = (z - z1 - self.a[2]) / self.dz;
            let s_bot = (z - z0 - self.a[2]) / self.dz;
            let (lo, lo_bottom, hi) = if s_top < s_bot { (s_top, false, s_bot) } else { (s_bot, true, s_top) };
            if hi < 0.0 || lo > 1.0 {
                return None;
            }
            (lo.max(0.0), hi.min(1.0), (lo > 0.0).then_some(lo_bottom), (hi < 1.0).then_some(!lo_bottom))
        };
        let (p0, p1) = (self.at(s0), self.at(s1));
        let o = 1 - ax;
        let (lo, hi) = capsule(ax, p[o], p0, p1, r)?;
        let d = [self.e[0], self.e[1], self.dz];
        let normal = |t: f64| -> [f64; 3] {
            let mut q = [0.0; 2];
            q[ax] = t;
            q[o] = p[o];
            let (c, s) = near2(q, p0, p1);
            let u = [(q[0] - c[0]) / r, (q[1] - c[1]) / r];
            let rim = if s <= 1e-9 && rim0.is_some() {
                rim0
            } else if s >= 1.0 - 1e-9 && rim1.is_some() {
                rim1
            } else {
                None
            };
            match rim {
                Some(up) => rim_normal(u, d, up),
                None => unit([-u[0], -u[1], 0.0], [0.0, 0.0, 1.0]),
            }
        };
        Some(Hit { tag: 0, lo, hi, nlo: normal(lo), nhi: normal(hi) })
    }

    /// A ball of radius `r` whose lowest point follows the move: a capsule.
    fn ball(&self, ax: usize, r: f64, p: [f64; 3]) -> Option<Hit> {
        let ca = [self.a[0], self.a[1], self.a[2] + r];
        let ba = [self.e[0], self.e[1], self.dz];
        let cb = [ca[0] + ba[0], ca[1] + ba[1], ca[2] + ba[2]];
        let (o1, o2) = ((ax + 1) % 3, (ax + 2) % 3);
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for c in [ca, cb] {
            let h2 = r * r - (p[o1] - c[o1]).powi(2) - (p[o2] - c[o2]).powi(2);
            if h2 >= 0.0 {
                let h = h2.sqrt();
                lo = lo.min(c[ax] - h);
                hi = hi.max(c[ax] + h);
            }
        }
        let baba = ba[0] * ba[0] + ba[1] * ba[1] + ba[2] * ba[2];
        if baba > 1e-18 {
            // The ray starts where its own coordinate is zero.
            let mut oa = [0.0; 3];
            oa[o1] = p[o1] - ca[o1];
            oa[o2] = p[o2] - ca[o2];
            oa[ax] = -ca[ax];
            let bard = ba[ax];
            let baoa = ba[0] * oa[0] + ba[1] * oa[1] + ba[2] * oa[2];
            let rdoa = oa[ax];
            let oaoa = oa[0] * oa[0] + oa[1] * oa[1] + oa[2] * oa[2];
            let qa = baba - bard * bard;
            let qb = baba * rdoa - baoa * bard;
            let qc = baba * oaoa - baoa * baoa - r * r * baba;
            let mut t = (f64::NEG_INFINITY, f64::INFINITY);
            if qa > 1e-12 * baba {
                let h = qb * qb - qa * qc;
                if h >= 0.0 {
                    let h = h.sqrt();
                    t = ((-qb - h) / qa, (-qb + h) / qa);
                } else {
                    t = (1.0, 0.0);
                }
            } else if qc > 0.0 {
                t = (1.0, 0.0);
            }
            // Only between the two ends of the move.
            clip(bard, baoa, 0.0, baba, &mut t);
            if t.0 <= t.1 {
                lo = lo.min(t.0);
                hi = hi.max(t.1);
            }
        }
        if lo >= hi {
            return None;
        }
        let normal = |t: f64| -> [f64; 3] {
            let mut q = p;
            q[ax] = t;
            let s = if baba > 1e-18 { (((q[0] - ca[0]) * ba[0] + (q[1] - ca[1]) * ba[1] + (q[2] - ca[2]) * ba[2]) / baba).clamp(0.0, 1.0) } else { 0.0 };
            unit([ca[0] + ba[0] * s - q[0], ca[1] + ba[1] * s - q[1], ca[2] + ba[2] * s - q[2]], [0.0, 0.0, 1.0])
        };
        Some(Hit { tag: 0, lo, hi, nlo: normal(lo), nhi: normal(hi) })
    }

    /// Profile parts are only swept along level moves (sloped ones are cut into level pieces).
    fn profile_z(&self, part: &Part, p: [f64; 3]) -> Option<Hit> {
        let (c, _) = near2([p[0], p[1]], [self.a[0], self.a[1]], [self.b[0], self.b[1]]);
        let w = [p[0] - c[0], p[1] - c[1]];
        let d = (w[0] * w[0] + w[1] * w[1]).sqrt();
        let (z, hp, nr, nz) = match *part {
            Part::Cone { r, t } => {
                if d > r {
                    return None;
                }
                let l = (1.0 + t * t).sqrt();
                (d / t, r / t, 1.0 / l, t / l)
            }
            Part::Torus { r, rc } => {
                if d > r {
                    return None;
                }
                let e = (d - (r - rc)).max(0.0);
                let s = (rc * rc - e * e).max(0.0).sqrt();
                (rc - s, rc, e / rc, s / rc)
            }
            _ => return None,
        };
        let u = if d > 1e-12 { [w[0] / d, w[1] / d] } else { [0.0, 0.0] };
        let zt = self.a[2];
        Some(Hit { tag: 0, lo: zt + z, hi: zt + hp, nlo: unit([-nr * u[0], -nr * u[1], nz], [0.0, 0.0, 1.0]), nhi: [0.0, 0.0, -1.0] })
    }

    fn profile_level(&self, ax: usize, part: &Part, p: [f64; 3]) -> Option<Hit> {
        let zr = p[2] - self.a[2];
        // The cutter's radius at this height, and the slope of its surface there.
        let (rho, nr, nz) = match *part {
            Part::Cone { r, t } => {
                if zr < 0.0 || zr > r / t {
                    return None;
                }
                let l = (1.0 + t * t).sqrt();
                (zr * t, 1.0 / l, t / l)
            }
            Part::Torus { r, rc } => {
                if zr < 0.0 || zr > rc {
                    return None;
                }
                let e = (rc * rc - (rc - zr) * (rc - zr)).max(0.0).sqrt();
                (r - rc + e, e / rc, (rc - zr) / rc)
            }
            _ => return None,
        };
        if rho < 1e-9 {
            return None;
        }
        let (p0, p1) = ([self.a[0], self.a[1]], [self.b[0], self.b[1]]);
        let o = 1 - ax;
        let (lo, hi) = capsule(ax, p[o], p0, p1, rho)?;
        let normal = |t: f64| -> [f64; 3] {
            let mut q = [0.0; 2];
            q[ax] = t;
            q[o] = p[o];
            let (c, _) = near2(q, p0, p1);
            let u = [(q[0] - c[0]) / rho, (q[1] - c[1]) / rho];
            unit([-nr * u[0], -nr * u[1], nz], [0.0, 0.0, 1.0])
        };
        Some(Hit { tag: 0, lo, hi, nlo: normal(lo), nhi: normal(hi) })
    }
}

fn n32(n: [f64; 3]) -> [f32; 3] {
    [n[0] as f32, n[1] as f32, n[2] as f32]
}

/// Take `h` out of the material on a ray. Says whether anything changed. `touch`: a surface the
/// shank or holder only slides along (a wall the flutes cut on an earlier, shallower pass) is
/// marked as rubbed.
fn subtract(segs: &mut Vec<Seg>, h: &Hit, touch: bool) -> bool {
    const THIN: f32 = 2e-5;
    const TOUCH: f32 = 0.01;
    let (lo, hi) = (h.lo as f32, h.hi as f32);
    let mut changed = false;
    let mut i = 0;
    while i < segs.len() {
        let s = segs[i];
        if hi <= s.a || lo >= s.b {
            if touch && h.tag & RUB != 0 {
                if (s.b - lo).abs() <= TOUCH && s.tb != 0 && s.tb & RUB == 0 {
                    segs[i].tb |= RUB;
                    changed = true;
                }
                if (s.a - hi).abs() <= TOUCH && s.ta != 0 && s.ta & RUB == 0 {
                    segs[i].ta |= RUB;
                    changed = true;
                }
            }
            i += 1;
            continue;
        }
        changed = true;
        // A sliver shaved off a wall that was already there keeps the operation that cut the wall.
        let keep = |old: u16, gone: f32| if h.tag & RUB != 0 && old != 0 && gone <= TOUCH { old | RUB } else { h.tag };
        let left = (lo - s.a > THIN).then(|| Seg { b: lo, nb: n32(h.nlo), tb: keep(s.tb, s.b - lo), ..s });
        let right = (s.b - hi > THIN).then(|| Seg { a: hi, na: n32(h.nhi), ta: keep(s.ta, hi - s.a), ..s });
        match (left, right) {
            (Some(l), Some(r)) => {
                segs[i] = l;
                segs.insert(i + 1, r);
                i += 2;
            }
            (Some(k), None) | (None, Some(k)) => {
                segs[i] = k;
                i += 1;
            }
            (None, None) => {
                segs.remove(i);
            }
        }
    }
    changed
}

/// The rays along one axis, row by row.
struct Grid {
    nu: usize,
    nv: usize,
    rays: Vec<Vec<Seg>>,
}

/// Vertices of one block of the surface: triangles, 7 numbers a corner
/// (x, y, z, normal x, y, z, and the tag: 0 for the stock's own faces, else see `Seg`).
pub struct ChunkMesh {
    pub id: usize,
    pub verts: Vec<f32>,
}

pub const VERTEX_FLOATS: usize = 7;

/// Cells along the side of a block of the surface that is redrawn as one piece.
const CHUNK: usize = 24;

pub struct TriDexel {
    /// Tells one simulation's stock from the next one's.
    pub id: u64,
    pub min: [f64; 3],
    pub max: [f64; 3],
    /// Ray spacing and number of rays along each axis.
    pub h: [f64; 3],
    pub n: [usize; 3],
    /// Rays along X (indexed by y, z), along Y (by x, z) and along Z (by x, y).
    grids: [Grid; 3],
    chunks: [usize; 3],
    dirty: Vec<bool>,
}

/// Which two axes index the rays that run along `ax`.
fn others(ax: usize) -> (usize, usize) {
    match ax {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

impl TriDexel {
    pub fn new(job: &Job, quality: Quality) -> TriDexel {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let s = &job.stock;
        let cells = match quality {
            Quality::Standard => 200.0,
            Quality::Medium => 320.0,
            Quality::Fine => 480.0,
            Quality::SuperFine => 720.0,
        };
        let span = s.size[0].max(s.size[1]).max(1e-6);
        let h = (span / cells).max(0.01);
        let mut n = [0usize; 3];
        let mut hh = [0.0; 3];
        for a in 0..3 {
            // At least a few layers through a thin sheet.
            let least = if a == 2 { 6.0 } else { 2.0 };
            n[a] = (s.size[a] / h).round().max(least) as usize;
            hh[a] = s.size[a].max(1e-6) / n[a] as f64;
        }
        let max = s.max();
        let grids = [0, 1, 2].map(|ax| {
            let (o1, o2) = others(ax);
            let mut na = [0.0f32; 3];
            let mut nb = [0.0f32; 3];
            na[ax] = -1.0;
            nb[ax] = 1.0;
            let seg = Seg { a: s.min[ax] as f32, b: max[ax] as f32, na, nb, ta: 0, tb: 0 };
            Grid { nu: n[o1], nv: n[o2], rays: vec![vec![seg]; n[o1] * n[o2]] }
        });
        let chunks = [0, 1, 2].map(|a| (n[a] + 1).div_ceil(CHUNK));
        TriDexel {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            min: s.min,
            max,
            h: hh,
            n,
            grids,
            chunks,
            dirty: vec![true; chunks[0] * chunks[1] * chunks[2]],
        }
    }

    /// Where ray or node `i` is along an axis (they sit in the middle of their cells).
    #[inline]
    fn pos(&self, ax: usize, i: isize) -> f64 {
        self.min[ax] + (i as f64 + 0.5) * self.h[ax]
    }

    /// Rays or nodes of an axis that lie between two coordinates.
    fn span(&self, ax: usize, lo: f64, hi: f64) -> Option<(usize, usize)> {
        let i0 = ((lo - self.min[ax]) / self.h[ax] - 0.5).ceil().max(0.0);
        let i1 = ((hi - self.min[ax]) / self.h[ax] - 0.5).floor().min(self.n[ax] as f64 - 1.0);
        (i0 <= i1).then_some((i0 as usize, i1 as usize))
    }

    /// The material left on the ray along `ax` through nodes `idx` (its own entry is ignored).
    pub fn ray(&self, ax: usize, idx: [usize; 3]) -> &[Seg] {
        let (o1, o2) = others(ax);
        &self.grids[ax].rays[idx[o2] * self.grids[ax].nu + idx[o1]]
    }

    /// The material on the vertical ray nearest to (x, y).
    #[allow(dead_code)]
    pub fn column(&self, x: f64, y: f64) -> &[Seg] {
        let i = (((x - self.min[0]) / self.h[0]).floor().max(0.0) as usize).min(self.n[0] - 1);
        let j = (((y - self.min[1]) / self.h[1]).floor().max(0.0) as usize).min(self.n[1] - 1);
        self.ray(2, [i, j, 0])
    }

    /// Volume of the material left.
    #[allow(dead_code)]
    pub fn volume(&self) -> f64 {
        let cell = self.h[0] * self.h[1];
        self.grids[2].rays.par_iter().map(|r| r.iter().map(|s| (s.b - s.a) as f64).sum::<f64>()).sum::<f64>() * cell
    }

    #[allow(dead_code)]
    pub fn chunk_count(&self) -> usize {
        self.dirty.len()
    }

    /// Remove what the cutters sweep along the moves, in order.
    pub fn cut(&mut self, cutters: &[Cutter], moves: &[CutMove]) {
        // Profile parts (cone, rounded corner) are swept exactly along level moves only: a sloped
        // move is cut into level pieces for them, each within a quarter of a cell of the truth.
        let hmin = self.h[0].min(self.h[1]).min(self.h[2]);
        let mut sweeps: Vec<Sweep> = Vec::with_capacity(moves.len());
        for m in moves {
            let Some(cutter) = cutters.get(m.cutter) else { continue };
            if m.a[2].min(m.b[2]) >= self.max[2] {
                continue;
            }
            let e = [m.b[0] - m.a[0], m.b[1] - m.a[1]];
            let (e2, dz) = (e[0] * e[0] + e[1] * e[1], m.b[2] - m.a[2]);
            let has = |c: Class| cutter.parts.iter().any(|(p, z)| match c {
                Class::Holder => *z == Zone::Holder,
                Class::Profile => *z != Zone::Holder && p.is_profile(),
                Class::Body => *z != Zone::Holder && !p.is_profile(),
            });
            if has(Class::Body) {
                sweeps.push(Sweep { cutter, a: m.a, b: m.b, e, e2, dz, class: Class::Body, tag: m.tag });
            }
            // The holder only matters when it comes down into the stock.
            if has(Class::Holder) && m.a[2].min(m.b[2]) + cutter.top < self.max[2] {
                sweeps.push(Sweep { cutter, a: m.a, b: m.b, e, e2, dz, class: Class::Holder, tag: m.tag });
            }
            if has(Class::Profile) {
                let (class, tag) = (Class::Profile, m.tag);
                if dz.abs() < 1e-9 {
                    sweeps.push(Sweep { cutter, a: m.a, b: m.b, e, e2, dz: 0.0, class, tag });
                } else if e2 < 1e-18 {
                    let low = if m.a[2] < m.b[2] { m.a } else { m.b };
                    sweeps.push(Sweep { cutter, a: low, b: low, e: [0.0; 2], e2: 0.0, dz: 0.0, class, tag });
                } else {
                    let pieces = ((dz.abs() / (hmin * 0.5)).ceil() as usize).clamp(1, 400);
                    for k in 0..pieces {
                        let (s0, s1) = (k as f64 / pieces as f64, (k + 1) as f64 / pieces as f64);
                        let z = m.a[2] + dz * (s0 + s1) * 0.5;
                        let a = [m.a[0] + e[0] * s0, m.a[1] + e[1] * s0, z];
                        let b = [m.a[0] + e[0] * s1, m.a[1] + e[1] * s1, z];
                        let pe = [b[0] - a[0], b[1] - a[1]];
                        sweeps.push(Sweep { cutter, a, b, e: pe, e2: pe[0] * pe[0] + pe[1] * pe[1], dz: 0.0, class, tag });
                    }
                }
            }
        }
        if sweeps.is_empty() {
            return;
        }
        // The box each sweep can reach.
        let boxes: Vec<([f64; 3], [f64; 3])> = sweeps
            .iter()
            .map(|s| {
                let (r, z0, z1) = if s.class == Class::Holder { (s.cutter.holder_r, s.cutter.top, s.cutter.holder_top) } else { (s.cutter.r, 0.0, s.cutter.top) };
                (
                    [s.a[0].min(s.b[0]) - r, s.a[1].min(s.b[1]) - r, s.a[2].min(s.b[2]) + z0],
                    [s.a[0].max(s.b[0]) + r, s.a[1].max(s.b[1]) + r, s.a[2].max(s.b[2]) + z1],
                )
            })
            .collect();
        for (lo, hi) in &boxes {
            self.mark(*lo, *hi);
        }
        for ax in 0..3 {
            let (o1, o2) = others(ax);
            // Rays each sweep can reach: (u0, u1, v0, v1).
            let reach: Vec<Option<(usize, usize, usize, usize)>> = boxes
                .iter()
                .map(|(lo, hi)| {
                    if lo[ax] >= self.max[ax] || hi[ax] <= self.min[ax] {
                        return None;
                    }
                    let (u0, u1) = self.span(o1, lo[o1], hi[o1])?;
                    let (v0, v1) = self.span(o2, lo[o2], hi[o2])?;
                    Some((u0, u1, v0, v1))
                })
                .collect();
            let (nu, nv) = (self.grids[ax].nu, self.grids[ax].nv);
            let band = (nv / (rayon::current_num_threads() * 4).max(1)).max(1);
            let (pu, pv): (Vec<f64>, Vec<f64>) = ((0..nu).map(|i| self.pos(o1, i as isize)).collect(), (0..nv).map(|i| self.pos(o2, i as isize)).collect());
            let work = |(bi, rows): (usize, &mut [Vec<Seg>])| {
                let (b0, b1) = (bi * band, bi * band + rows.len() / nu - 1);
                let mut hits: Vec<Hit> = Vec::with_capacity(4);
                for (s, r) in sweeps.iter().zip(&reach) {
                    let Some((u0, u1, v0, v1)) = *r else { continue };
                    if v1 < b0 || v0 > b1 {
                        continue;
                    }
                    for v in v0.max(b0)..=v1.min(b1) {
                        for u in u0..=u1 {
                            let mut p = [0.0; 3];
                            p[o1] = pu[u];
                            p[o2] = pv[v];
                            hits.clear();
                            s.hits(ax, p, &mut hits);
                            if hits.is_empty() {
                                continue;
                            }
                            let ray = &mut rows[(v - b0) * nu + u];
                            for h in &hits {
                                subtract(ray, h, ax != 2);
                            }
                        }
                    }
                }
            };
            if sweeps.len() < 4 {
                self.grids[ax].rays.chunks_mut(nu * band).enumerate().for_each(work);
            } else {
                self.grids[ax].rays.par_chunks_mut(nu * band).enumerate().for_each(work);
            }
        }
    }

    /// Mark the blocks of the surface a box touches for redrawing.
    fn mark(&mut self, lo: [f64; 3], hi: [f64; 3]) {
        let mut r = [(0usize, 0usize); 3];
        for a in 0..3 {
            if hi[a] < self.min[a] - self.h[a] || lo[a] > self.max[a] + self.h[a] {
                return;
            }
            // Cell indices (one more than node indices), with a cell to spare on each side.
            let c0 = ((lo[a] - self.min[a]) / self.h[a] - 0.5).floor() - 1.0;
            let c1 = ((hi[a] - self.min[a]) / self.h[a] - 0.5).ceil() + 4.0;
            let top = self.chunks[a] as f64 - 1.0;
            r[a] = ((c0 / CHUNK as f64).floor().clamp(0.0, top) as usize, (c1 / CHUNK as f64).floor().clamp(0.0, top) as usize);
        }
        for cz in r[2].0..=r[2].1 {
            for cy in r[1].0..=r[1].1 {
                for cx in r[0].0..=r[0].1 {
                    self.dirty[(cz * self.chunks[1] + cy) * self.chunks[0] + cx] = true;
                }
            }
        }
    }

    /// The surface of every block that changed since the last call.
    pub fn take_meshes(&mut self) -> Vec<ChunkMesh> {
        let ids: Vec<usize> = self.dirty.iter().enumerate().filter(|(_, d)| **d).map(|(i, _)| i).collect();
        self.dirty.iter_mut().for_each(|d| *d = false);
        let this = &*self;
        ids.par_iter().map(|&id| ChunkMesh { id, verts: this.mesh_chunk(id) }).collect()
    }

    /// Where the surface crosses the grid edge that runs along `ax` up from node `e`
    /// (nodes are numbered from 1; 0 and n+1 are outside the stock).
    fn crossing(&self, ax: usize, e: [usize; 3], lower_inside: bool) -> ([f64; 3], [f32; 3], u16) {
        let idx = [e[0].wrapping_sub(1), e[1].wrapping_sub(1), e[2].wrapping_sub(1)];
        let (lo, hi) = (self.pos(ax, e[ax] as isize - 1), self.pos(ax, e[ax] as isize));
        let (o1, o2) = others(ax);
        let mut p = [0.0; 3];
        p[o1] = self.pos(o1, idx[o1] as isize);
        p[o2] = self.pos(o2, idx[o2] as isize);
        let eps = self.h[ax] * 1e-3;
        let mut found: Option<(f64, [f32; 3], u16)> = None;
        if idx[o1] < self.n[o1] && idx[o2] < self.n[o2] {
            for s in self.ray(ax, idx) {
                let (v, n, t) = if lower_inside { (s.b as f64, s.nb, s.tb) } else { (s.a as f64, s.na, s.ta) };
                if v >= lo - eps && v <= hi + eps {
                    found = Some((v.clamp(lo, hi), n, t));
                    if lower_inside {
                        break;
                    }
                }
            }
        }
        let (v, n, t) = found.unwrap_or_else(|| {
            let mut n = [0.0f32; 3];
            n[ax] = if lower_inside { 1.0 } else { -1.0 };
            ((lo + hi) * 0.5, n, CUT)
        });
        p[ax] = v;
        (p, n, t)
    }

    fn mesh_chunk(&self, id: usize) -> Vec<f32> {
        let c = [id % self.chunks[0], (id / self.chunks[0]) % self.chunks[1], id / (self.chunks[0] * self.chunks[1])];
        // Cells lo..hi of this block; cell i lies between nodes i and i+1.
        let lo = [c[0] * CHUNK, c[1] * CHUNK, c[2] * CHUNK];
        let hi = [0, 1, 2].map(|a| (lo[a] + CHUNK).min(self.n[a] + 1));
        // Nodes lo-1..=hi are looked at.
        let base = [lo[0] as isize - 1, lo[1] as isize - 1, lo[2] as isize - 1];
        let size = [0, 1, 2].map(|a| hi[a] - lo[a] + 2);
        let at = |l: [usize; 3]| (l[2] * size[1] + l[1]) * size[0] + l[0];
        let mut occ = vec![false; size[0] * size[1] * size[2]];
        let mut inside = 0usize;
        for lj in 0..size[1] {
            let j = base[1] + lj as isize - 1;
            if j < 0 || j >= self.n[1] as isize {
                continue;
            }
            for li in 0..size[0] {
                let i = base[0] + li as isize - 1;
                if i < 0 || i >= self.n[0] as isize {
                    continue;
                }
                for s in self.ray(2, [i as usize, j as usize, 0]) {
                    let k0 = ((s.a as f64 - self.min[2]) / self.h[2] - 0.5 - 1e-6).ceil() as isize;
                    let k1 = ((s.b as f64 - self.min[2]) / self.h[2] - 0.5 + 1e-6).floor() as isize;
                    let l0 = (k0.max(0) + 1 - base[2]).max(0);
                    let l1 = (k1.min(self.n[2] as isize - 1) + 1 - base[2]).min(size[2] as isize - 1);
                    for lk in l0..=l1 {
                        occ[at([li, lj, lk as usize])] = true;
                        inside += 1;
                    }
                }
            }
        }
        if inside == 0 || inside == occ.len() {
            return vec![];
        }
        let local = |e: [usize; 3]| [(e[0] as isize - base[0]) as usize, (e[1] as isize - base[1]) as usize, (e[2] as isize - base[2]) as usize];
        let filled = |e: [usize; 3]| occ[at(local(e))];
        // One point for each cell the surface passes through, found from the crossings on the
        // cell's edges and their normals; with it, the average normal.
        let csize = [size[0] - 1, size[1] - 1, size[2] - 1];
        let mut cells: Vec<Option<([f32; 3], [f32; 3])>> = vec![None; csize[0] * csize[1] * csize[2]];
        // Cells are counted from the one below this block's first (cell lo-1 is 0), like the nodes.
        let mut cell_point = |ln: [usize; 3]| -> ([f32; 3], [f32; 3]) {
            let slot = (ln[2] * csize[1] + ln[1]) * csize[0] + ln[0];
            if let Some(v) = cells[slot] {
                return v;
            }
            let mut pts: Vec<([f64; 3], [f32; 3])> = Vec::with_capacity(6);
            for ax in 0..3 {
                let (o1, o2) = others(ax);
                for (d1, d2) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let mut a = ln;
                    a[o1] += d1;
                    a[o2] += d2;
                    let mut b = a;
                    b[ax] += 1;
                    let (fa, fb) = (occ[at(a)], occ[at(b)]);
                    if fa != fb {
                        // Back to node numbers (never negative where the surface crosses).
                        let e = [(a[0] as isize + base[0]) as usize, (a[1] as isize + base[1]) as usize, (a[2] as isize + base[2]) as usize];
                        let (p, n, _) = self.crossing(ax, e, fa);
                        pts.push((p, n));
                    }
                }
            }
            let mut m = [0.0f64; 3];
            let mut nm = [0.0f64; 3];
            for (p, n) in &pts {
                for k in 0..3 {
                    m[k] += p[k];
                    nm[k] += n[k] as f64;
                }
            }
            let cnt = pts.len().max(1) as f64;
            m = [m[0] / cnt, m[1] / cnt, m[2] / cnt];
            // Least squares: the point closest to all the crossings' tangent planes, held near
            // their average so flat areas stay put.
            let lam = 0.08;
            let mut ata = [[lam, 0.0, 0.0], [0.0, lam, 0.0], [0.0, 0.0, lam]];
            let mut atb = [0.0f64; 3];
            for (p, n) in &pts {
                let n = [n[0] as f64, n[1] as f64, n[2] as f64];
                let d = n[0] * (p[0] - m[0]) + n[1] * (p[1] - m[1]) + n[2] * (p[2] - m[2]);
                for r in 0..3 {
                    atb[r] += n[r] * d;
                    for q in 0..3 {
                        ata[r][q] += n[r] * n[q];
                    }
                }
            }
            let det = |a: &[[f64; 3]; 3]| a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
            let d0 = det(&ata);
            let mut x = m;
            if d0.abs() > 1e-12 {
                for k in 0..3 {
                    let mut a = ata;
                    for r in 0..3 {
                        a[r][k] = atb[r];
                    }
                    x[k] = m[k] + det(&a) / d0;
                }
            }
            // Keep it in its cell.
            for k in 0..3 {
                let node = ln[k] as isize + base[k];
                let (c0, c1) = (self.pos(k, node - 1), self.pos(k, node));
                x[k] = x[k].clamp(c0, c1);
            }
            let v = ([x[0] as f32, x[1] as f32, x[2] as f32], n32(unit(nm, [0.0, 0.0, 1.0])));
            cells[slot] = Some(v);
            v
        };
        let mut out: Vec<f32> = vec![];
        for ek in lo[2]..hi[2] {
            for ej in lo[1]..hi[1] {
                for ei in lo[0]..hi[0] {
                    let e = [ei, ej, ek];
                    let fa = filled(e);
                    for ax in 0..3 {
                        let mut up = e;
                        up[ax] += 1;
                        if filled(up) == fa {
                            continue;
                        }
                        let (_, n, tag) = self.crossing(ax, e, fa);
                        let (o1, o2) = others(ax);
                        // The four cells round this edge.
                        let le = local(e);
                        let mut quad = [([0.0f32; 3], [0.0f32; 3]); 4];
                        for (q, (d1, d2)) in [(0usize, 0usize), (1, 0), (1, 1), (0, 1)].into_iter().enumerate() {
                            let mut lc = le;
                            lc[o1] = lc[o1] + d1 - 1;
                            lc[o2] = lc[o2] + d2 - 1;
                            quad[q] = cell_point(lc);
                        }
                        for q in [0, 1, 2, 0, 2, 3] {
                            let (p, mean) = quad[q];
                            // Smooth where the surface is smooth, crisp at an edge.
                            let dot = mean[0] * n[0] + mean[1] * n[1] + mean[2] * n[2];
                            let nn = if dot > 0.9 { mean } else { n };
                            out.extend_from_slice(&[p[0], p[1], p[2], nn[0], nn[1], nn[2], tag as f32]);
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::sample_job;

    fn tool(kind: ToolKind, dia: f64) -> Tool {
        let job = sample_job();
        Tool { kind, dia, corner_r: 1.0, flute_len: 20.0, length: 60.0, ..job.tools[0].clone() }
    }

    fn block() -> (Job, TriDexel) {
        let mut job = sample_job();
        job.stock.min = [0.0, 0.0, 0.0];
        job.stock.size = [60.0, 40.0, 20.0];
        let d = TriDexel::new(&job, Quality::Standard);
        (job, d)
    }

    #[test]
    fn a_drilled_hole_goes_right_through() {
        let (_, mut d) = block();
        let full = d.volume();
        assert!((full - 60.0 * 40.0 * 20.0).abs() < 1.0);
        let c = [Cutter::new(&tool(ToolKind::Drill, 6.0), None)];
        d.cut(&c, &[CutMove { cutter: 0, a: [30.0, 20.0, 25.0], b: [30.0, 20.0, -1.0], tag: 1 }]);
        assert!(d.column(30.0, 20.0).is_empty(), "the hole is open top to bottom");
        assert_eq!(d.column(40.0, 20.0).len(), 1);
        let gone = full - d.volume();
        let want = std::f64::consts::PI * 9.0 * 20.0;
        assert!((gone - want).abs() < want * 0.05, "removed {gone:.1}, a 6 mm hole is {want:.1}");
        // A hole that stops short leaves a floor.
        d.cut(&c, &[CutMove { cutter: 0, a: [10.0, 20.0, 25.0], b: [10.0, 20.0, 5.0], tag: 1 }]);
        let col = d.column(10.0, 20.0);
        assert_eq!(col.len(), 1);
        assert!((col[0].b - 5.0).abs() < 1e-4);
    }

    #[test]
    fn a_t_slot_cutter_leaves_an_overhang() {
        let (_, mut d) = block();
        let mut t = tool(ToolKind::TSlot, 20.0);
        t.flute_len = 4.0;
        t.neck_dia = 6.0;
        let c = [Cutter::new(&t, None)];
        // Along X through the middle, the disc 8..12 mm up.
        d.cut(&c, &[CutMove { cutter: 0, a: [-20.0, 20.0, 8.0], b: [80.0, 20.0, 8.0], tag: 1 }]);
        // Under the neck: open from the disc's underside up.
        let mid = d.column(30.0, 20.0);
        assert_eq!(mid.len(), 1);
        assert!((mid[0].b - 8.0).abs() < 1e-4);
        // Beside the neck, under the disc: material below and above the slot.
        let side = d.column(30.0, 26.0);
        assert_eq!(side.len(), 2, "{side:?}");
        assert!((side[0].b - 8.0).abs() < 1e-4 && (side[1].a - 12.0).abs() < 1e-4);
        assert!(side[1].na[2] < -0.9, "the overhang faces down");
        // The surface drawn from it has faces that look down, inside the stock.
        let meshes = d.take_meshes();
        let mut under = 0;
        for m in &meshes {
            for v in m.verts.chunks(VERTEX_FLOATS) {
                assert!(v[..6].iter().all(|x| x.is_finite()));
                if v[5] < -0.9 && v[2] > 11.0 && v[2] < 13.0 {
                    under += 1;
                }
            }
        }
        assert!(under > 100, "{under} corners on the underside of the overhang");
        assert!(d.take_meshes().is_empty(), "nothing changed since");
    }

    #[test]
    fn playing_step_by_step_redraws_every_block_that_changed() {
        // Blocks collected move by move must end up the same as the whole surface drawn at the end.
        let cutters = [Cutter::new(&tool(ToolKind::Flat, 6.0), None), Cutter::new(&tool(ToolKind::Ball, 8.0), None), Cutter::new(&tool(ToolKind::CornerRadius, 8.0), None)];
        let mut moves = vec![];
        let mut p = [3.0, 3.0, 14.0];
        for k in 0..60 {
            let t = k as f64;
            let q = [30.0 + 27.0 * (t * 0.7).cos(), 20.0 + 17.0 * (t * 1.3).sin(), 9.0 + 6.0 * (t * 0.9).sin()];
            moves.push(CutMove { cutter: k % 3, a: p, b: q, tag: 1 });
            p = q;
        }
        let (_, mut stepped) = block();
        let mut shown: std::collections::HashMap<usize, Vec<f32>> = stepped.take_meshes().into_iter().map(|m| (m.id, m.verts)).collect();
        for m in &moves {
            stepped.cut(&cutters, std::slice::from_ref(m));
            for c in stepped.take_meshes() {
                shown.insert(c.id, c.verts);
            }
        }
        let (_, mut whole) = block();
        whole.cut(&cutters, &moves);
        assert!((whole.volume() - stepped.volume()).abs() < 1e-6);
        let all = whole.take_meshes();
        assert_eq!(all.len(), whole.chunk_count());
        let mut triangles = 0;
        for c in &all {
            assert!(shown[&c.id] == c.verts, "block {} is out of date", c.id);
            triangles += c.verts.len() / (3 * VERTEX_FLOATS);
        }
        assert!(triangles > 10_000);
    }

    #[test]
    fn sloped_and_level_cuts_remove_the_right_amount() {
        // A flat end mill ramping down, then a level slot: against the exact volumes.
        let (_, mut d) = block();
        let full = d.volume();
        let c = [Cutter::new(&tool(ToolKind::Flat, 10.0), None), Cutter::new(&tool(ToolKind::Ball, 10.0), None), Cutter::new(&tool(ToolKind::VBit, 10.0), None)];
        d.cut(&c, &[CutMove { cutter: 0, a: [-10.0, 10.0, 15.0], b: [70.0, 10.0, 15.0], tag: 1 }]);
        let slot = full - d.volume();
        assert!((slot - 10.0 * 5.0 * 60.0).abs() < 3000.0 * 0.03, "{slot}");
        // A ball along a level line, well inside: half a cylinder's worth and the box above it.
        let before = d.volume();
        d.cut(&c, &[CutMove { cutter: 1, a: [-10.0, 30.0, 12.0], b: [70.0, 30.0, 12.0], tag: 1 }]);
        let ball = before - d.volume();
        let want = 60.0 * (std::f64::consts::PI * 25.0 / 2.0 + 10.0 * 3.0);
        assert!((ball - want).abs() < want * 0.03, "{ball} against {want}");
        // The same ball going down a slope leaves the same groove at the low end as a level
        // pass there would: the bottom under the end point is at the tip.
        d.cut(&c, &[CutMove { cutter: 1, a: [10.0, 30.0, 12.0], b: [50.0, 30.0, 4.0], tag: 1 }]);
        let col = d.column(50.0, 30.0);
        assert!((col[0].b - 4.0).abs() < 0.05, "{col:?}");
        let half = d.column(30.0, 30.0);
        // Under the middle of a slope the ball cuts a little below its tip's height.
        assert!(half[0].b < 8.0 && half[0].b > 7.5, "{half:?}");
        // A V-bit on a slope (cut in level pieces) ends at its tip height too.
        d.cut(&c, &[CutMove { cutter: 2, a: [10.0, 20.0, 20.0], b: [50.0, 20.0, 17.0], tag: 1 }]);
        let v = d.column(50.0, 20.0);
        assert!((v.last().unwrap().b - 17.0).abs() < 0.1, "{v:?}");
    }

    /// The wall of the slot at (30, 17): the end of the material on the ray along Y at height z.
    fn wall_tag(d: &TriDexel, z: f64) -> u16 {
        let i = ((30.0 - d.min[0]) / d.h[0] - 0.5).round() as usize;
        let k = ((z - d.min[2]) / d.h[2] - 0.5).round() as usize;
        let ray = d.ray(1, [i, 0, k]);
        assert!(ray.len() == 2 && (ray[0].b - 17.0).abs() < 0.01, "{ray:?}");
        ray[0].tb
    }

    #[test]
    fn the_shank_marks_the_wall_it_rubs() {
        let (_, mut d) = block();
        // 5 mm of flutes on a 6 mm cutter.
        let short = Tool { flute_len: 5.0, ..tool(ToolKind::Flat, 6.0) };
        let c = [Cutter::new(&short, None)];
        // A slot 5 deep by one operation: all flutes.
        d.cut(&c, &[CutMove { cutter: 0, a: [-10.0, 20.0, 15.0], b: [70.0, 20.0, 15.0], tag: 1 }]);
        assert_eq!(wall_tag(&d, 18.0), 1);
        // The next operation takes it to 12 deep: the flutes reach up to 13, the shank slides
        // along the wall above that. The wall keeps the operation that cut it.
        d.cut(&c, &[CutMove { cutter: 0, a: [-10.0, 20.0, 8.0], b: [70.0, 20.0, 8.0], tag: 2 }]);
        assert_eq!(wall_tag(&d, 10.0), 2);
        assert_eq!(wall_tag(&d, 18.0), 1 | RUB);
        // The floor is the second operation's, cut by the flutes.
        let col = d.column(30.0, 20.0);
        assert!((col[0].b - 8.0).abs() < 1e-3 && col[0].tb == 2, "{col:?}");
        // In one pass, the shank cuts the top of the wall itself.
        let (_, mut d) = block();
        d.cut(&c, &[CutMove { cutter: 0, a: [-10.0, 20.0, 8.0], b: [70.0, 20.0, 8.0], tag: 3 }]);
        assert_eq!(wall_tag(&d, 10.0), 3);
        assert_eq!(wall_tag(&d, 18.0), 3 | RUB);
    }

    #[test]
    fn a_holder_that_reaches_the_stock_cuts_and_is_marked() {
        let (_, mut d) = block();
        // The tip 12 below the top with only 10 of tool out of a 20 mm wide holder.
        let stub = Tool { flute_len: 10.0, length: 10.0, ..tool(ToolKind::Flat, 6.0) };
        let holder = Holder { name: "h".into(), nose_dia: 20.0, body_dia: 20.0, nose_len: 0.0, body_len: 30.0 };
        let c = [Cutter::new(&stub, Some(&holder)), Cutter::new(&stub, None)];
        d.cut(&c, &[CutMove { cutter: 0, a: [30.0, 20.0, 8.0], b: [30.0, 20.0, 8.0], tag: 1 }]);
        // 8 mm from the axis: outside the cutter, under the holder's nose (at 18).
        let col = d.column(38.0, 20.0);
        assert!((col[0].b - 18.0).abs() < 1e-3 && col[0].tb == 1 | RUB, "{col:?}");
        // Without a holder nothing happens there.
        let (_, mut d) = block();
        d.cut(&c, &[CutMove { cutter: 1, a: [30.0, 20.0, 8.0], b: [30.0, 20.0, 8.0], tag: 1 }]);
        let col = d.column(38.0, 20.0);
        assert!((col[0].b - 20.0).abs() < 1e-3 && col[0].tb == 0, "{col:?}");
    }
}
