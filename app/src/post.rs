//! G-code output (post-processing) for Haas, Fanuc, GRBL and Mach3 controllers.
//! Formats follow the original's post files in Posts/MILL/SPM (Haas-MM, GRBL-MM, Mach3-MM).

use crate::model::*;
use crate::toolpath::{MoveKind, Toolpath};
use std::fmt::Write;

struct Out {
    text: String,
    seq: Option<u32>,
}

impl Out {
    fn line(&mut self, s: &str) {
        if let Some(n) = self.seq.as_mut() {
            let _ = writeln!(self.text, "N{} {}", n, s);
            *n += 1;
        } else {
            let _ = writeln!(self.text, "{}", s);
        }
    }
    fn raw(&mut self, s: &str) {
        let _ = writeln!(self.text, "{}", s);
    }
}

fn num(v: f64, places: usize) -> String {
    let s = format!("{:.*}", places, v);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

/// Mach3: the machine Z (G53, in the program's units) the tool goes up to before it travels to
/// where the program, or a new tool, starts.
pub const MACH3_TRAVEL_Z: f64 = -0.5;

/// How one controller family writes its program.
struct Style {
    /// Fanuc/Haas: O number, N numbers, G43 length offsets, canned cycles without spaces.
    fanuc: bool,
    /// Supports canned drilling cycles.
    cycles: bool,
    sep: &'static str,
    rapid: &'static str,
    linear: &'static str,
    places: usize,
    /// Rapids are written as a Z move and an XY move (Mach3).
    split_rapids: bool,
}

fn style(post: PostKind, units: Units) -> Style {
    match post {
        PostKind::Haas | PostKind::Fanuc => Style {
            fanuc: true,
            cycles: true,
            sep: "",
            rapid: "G0",
            linear: "G1",
            places: if units == Units::Inch { 4 } else { 3 },
            split_rapids: false,
        },
        PostKind::Grbl => Style { fanuc: false, cycles: false, sep: " ", rapid: "G0", linear: "G1", places: if units == Units::Inch { 4 } else { 3 }, split_rapids: false },
        // Mach3-MM.spm / Mach3-Inch.spm: G00/G01, 4 decimals, no sequence numbers, rapid Z then XY.
        PostKind::Mach3 => Style { fanuc: false, cycles: true, sep: " ", rapid: "G00", linear: "G01", places: 4, split_rapids: true },
    }
}

/// Every setup's operations as one program, setup after setup.
pub fn post(job: &Job, paths: &[(usize, Toolpath)]) -> String {
    post_setups(job, paths, None)
}

/// The program of one setup (`only`), or of all of them in setup order. Each setup is written
/// from its own work zero, in its own work offset; between two setups the spindle stops, the tool
/// lifts and the program waits (M0) for the part to be set up again.
pub fn post_setups(job: &Job, paths: &[(usize, Toolpath)], only: Option<usize>) -> String {
    let u = job.units;
    let k = 1.0 / u.factor();
    let st = style(job.post, u);
    let fp = 1;
    let mut o = Out { text: String::new(), seq: None };
    let units_code = if u == Units::Inch { "G20" } else { "G21" };
    match job.post {
        PostKind::Haas | PostKind::Fanuc => {
            o.raw("%");
            o.raw("O0001");
            o.seq = Some(1);
            o.line("G40G49G80");
        }
        PostKind::Grbl => {
            o.raw("%");
            o.line(units_code);
            o.line("G90");
        }
        PostKind::Mach3 => {
            o.line("G00 G49 G40.1 G17 G80 G50 G90");
            o.line(units_code);
        }
    }
    let sep = st.sep;
    let mut cur_tool: Option<usize> = None;
    // Where the previous operation left the tool.
    let mut at: Option<[f64; 3]> = None;
    // A length or a position in the program's units. Positions are in the setup's own
    // coordinates (`Setup::to_work`): measured from its work zero, along its axes.
    let c = |v: f64| num(v * k, st.places);
    let (at_x, at_y, at_z) = (c, c, c);
    let setups = job.setup_list();
    // Setup after setup; inside a setup, in the order given.
    let mut order: Vec<&(usize, Toolpath)> =
        paths.iter().filter(|(oi, tp)| !tp.moves.is_empty() && job.ops.get(*oi).is_some_and(|op| only.is_none_or(|s| job.setup_index(op) == s))).collect();
    order.sort_by_key(|(oi, _)| job.setup_index(&job.ops[*oi]));
    // Work offsets are named once any setup uses another than G54 (Haas and Fanuc always name theirs).
    let say_wcs = setups.iter().any(|s| s.wcs != 54);
    let mut cur_setup: Option<usize> = None;
    for (oi, tp) in order {
        let op = &job.ops[*oi];
        let Some(tool) = job.tools.get(op.tool) else { continue };
        let si = job.setup_index(op);
        let setup = &setups[si];
        if cur_setup != Some(si) {
            if cur_setup.is_some() {
                // The next setup: everything stops until the operator has set the part up again.
                o.line("M5");
                match job.post {
                    PostKind::Haas | PostKind::Fanuc => {
                        o.line("G91G28Z0");
                        o.line("G90");
                    }
                    PostKind::Mach3 => o.line(&format!("G53 G00 Z{}", num(MACH3_TRAVEL_Z, 4))),
                    PostKind::Grbl => {}
                }
                o.line("M0");
                cur_tool = None;
                at = None;
            }
            if setups.len() > 1 {
                o.line(&format!("(Setup {}: {})", si + 1, setup.name.replace(['(', ')'], "")));
            }
            if say_wcs && !st.fanuc {
                o.line(&setup.wcs_code());
            }
            cur_setup = Some(si);
        }
        let w = |p: [f64; 3]| setup.to_work(p);
        o.line(&format!("({})", op.name.replace(['(', ')'], "")));
        let rpm = op.spindle.min(if job.max_spindle > 0.0 { job.max_spindle } else { f64::MAX }).round();
        let first = w(tp.moves[0].p);
        if cur_tool != Some(op.tool) {
            if cur_tool.is_some() {
                o.line("M5");
                if st.fanuc {
                    o.line("G91G28Z0");
                    o.line("G90");
                }
            }
            match job.post {
                PostKind::Haas | PostKind::Fanuc => {
                    o.line(&format!("(Tool Diameter = {} Length = {} )", c(tool.dia), c(tool.length)));
                    o.line(&format!("{}T{}M6", units_code, tool.number));
                    o.line(&setup.wcs_code());
                    o.line(&format!("S{}M3", rpm));
                    o.line(&format!("G90G0X{}Y{}", at_x(first[0]), at_y(first[1])));
                    o.line(&format!("G43Z{}H{}", at_z(first[2]), tool.number));
                }
                PostKind::Grbl => {
                    o.line(&format!("M6T{}", tool.number));
                    o.line(&format!("M3 S{}", rpm));
                    o.line(&format!("G0 X{} Y{}", at_x(first[0]), at_y(first[1])));
                    o.line(&format!("G0 Z{}", at_z(first[2])));
                }
                PostKind::Mach3 => {
                    o.line(&format!("M6 T{}", tool.number));
                    o.line(&format!("M03 S{}", rpm));
                    o.line("G04 P5.0");
                    // Wherever the machine was parked (a routine at the end of a program moves it
                    // out of the way): up to just below the top of the Z travel, in machine
                    // coordinates, across to the start, and only then down to the clearance height.
                    o.line(&format!("G53 G00 Z{}", num(MACH3_TRAVEL_Z, 4)));
                    o.line(&format!("G00 X{} Y{}", at_x(first[0]), at_y(first[1])));
                    o.line(&format!("G00 Z{}", at_z(first[2])));
                }
            }
            cur_tool = Some(op.tool);
        } else {
            o.line(&if st.fanuc { format!("S{}M3", rpm) } else { format!("M03 S{}", rpm) });
            // Same tool as the operation before: lift to the higher of the two clearance heights,
            // rapid across to where this one starts, then come down to its own clearance height.
            let up = at.map(|p| p[2]).unwrap_or(first[2]).max(first[2]);
            o.line(&format!("{}{}Z{}", st.rapid, sep, at_z(up)));
            o.line(&format!("{}{}X{}{}Y{}", st.rapid, sep, at_x(first[0]), sep, at_y(first[1])));
            if up > first[2] + 1e-9 {
                o.line(&format!("{}{}Z{}", st.rapid, sep, at_z(first[2])));
            }
        }
        let mut last = first;
        let mut last_g = 0i32;
        let mut last_f = f64::NAN;
        if matches!(op.kind, OpKind::Drill | OpKind::Tap) && st.cycles && !tp.holes.is_empty() {
            // Canned cycles: G81 drill, G82 dwell, G83 peck, G73 chip break, G84 tap, G85 bore.
            let zero = setup.origin[2];
            let bottom = op.top_z - op.depth - zero;
            let r = op.top_z + 2.0 - zero;
            let safe = job.stock.top().max(op.top_z) + job.clearance - zero;
            let f = num(op.feed * k, fp);
            let peck_ok = op.peck > 0.0 && op.peck < op.depth;
            let dwell = if job.post == PostKind::Fanuc { format!("{}", (op.dwell * 1000.0).round()) } else { num(op.dwell, 3) };
            o.line(&format!("{}{}Z{}", st.rapid, sep, at_z(safe)));
            // G98: after each hole, back up to the height the cycle started from (the clearance
            // height just above), not only to the R plane. Said outright for every controller, so
            // one left in G99 mode does not drag the tool from hole to hole just above the stock.
            let ret = "G98";
            for (i, h) in tp.holes.iter().enumerate() {
                let hp = w([h.x, h.y, 0.0]);
                let xy = format!("X{}{}Y{}", at_x(hp[0]), sep, at_y(hp[1]));
                if i == 0 {
                    let zr = format!("Z{}{}R{}", at_z(bottom), sep, at_z(r));
                    let (code, extra) = match (op.kind, op.cycle) {
                        (OpKind::Tap, _) => ("G84", String::new()),
                        (_, DrillCycle::Deep) if peck_ok => ("G83", format!("Q{}", c(op.peck))),
                        (_, DrillCycle::BreakChip) if peck_ok => ("G73", format!("Q{}", c(op.peck))),
                        (_, DrillCycle::Countersink) => ("G82", format!("P{}", dwell)),
                        (_, DrillCycle::Bore) => ("G85", String::new()),
                        _ => ("G81", String::new()),
                    };
                    let mut words: Vec<String> = vec![];
                    if !ret.is_empty() {
                        words.push(ret.into());
                    }
                    words.extend([code.to_string(), xy, zr]);
                    if !extra.is_empty() {
                        words.push(extra);
                    }
                    words.push(format!("F{}", f));
                    o.line(&words.join(sep));
                } else {
                    o.line(&xy);
                }
            }
            o.line("G80");
            // The cycle returns to the height it started from.
            if let Some(h) = tp.holes.last() {
                let hp = w([h.x, h.y, 0.0]);
                at = Some([hp[0], hp[1], safe]);
            }
            continue;
        }
        let emit = |o: &mut Out, g: i32, p: [f64; 3], last: &mut [f64; 3], last_g: &mut i32, last_f: &mut f64, f: f64, axes: &[usize]| {
            let mut s = String::new();
            if g != *last_g {
                s.push_str(if g == 0 { st.rapid } else { st.linear });
            }
            for &i in axes {
                let place = |v: f64| num(v * k, st.places);
                let v = place(p[i]);
                if last[i].is_nan() || place(last[i]) != v {
                    if !s.is_empty() {
                        s.push_str(sep);
                    }
                    s.push_str(["X", "Y", "Z"][i]);
                    s.push_str(&v);
                    last[i] = p[i];
                }
            }
            if g == 1 && f != *last_f {
                if !s.is_empty() {
                    s.push_str(sep);
                }
                s.push('F');
                s.push_str(&num(f * k, fp));
                *last_f = f;
            }
            if g == 0 {
                *last_f = f64::NAN;
            }
            if s.is_empty() || s == st.rapid || s == st.linear {
                return;
            }
            *last_g = g;
            o.line(&s);
        };
        for m in &tp.moves {
            let (g, f) = match m.kind {
                MoveKind::Rapid | MoveKind::Retract => (0, f64::NAN),
                MoveKind::Plunge => (1, op.plunge_feed),
                MoveKind::Cut | MoveKind::Span => (1, op.feed),
            };
            let p = w(m.p);
            if g == 0 && st.split_rapids {
                // Up first when rising, across first when going down.
                if p[2] >= last[2] {
                    emit(&mut o, 0, p, &mut last, &mut last_g, &mut last_f, f, &[2]);
                    emit(&mut o, 0, p, &mut last, &mut last_g, &mut last_f, f, &[0, 1]);
                } else {
                    emit(&mut o, 0, p, &mut last, &mut last_g, &mut last_f, f, &[0, 1]);
                    emit(&mut o, 0, p, &mut last, &mut last_g, &mut last_f, f, &[2]);
                }
            } else {
                emit(&mut o, g, p, &mut last, &mut last_g, &mut last_f, f, &[0, 1, 2]);
            }
        }
        // Every operation ends with the tool lifted clear.
        if last[2] < first[2] - 1e-9 {
            o.line(&format!("{}{}Z{}", st.rapid, sep, at_z(first[2])));
            last[2] = first[2];
        }
        at = Some(last);
    }
    match job.post {
        PostKind::Haas | PostKind::Fanuc => {
            o.line("M5");
            o.line("G91G28Z0");
            o.line("G90");
            o.line("M30");
            o.raw("%");
        }
        PostKind::Grbl => {
            o.line("M5");
            o.line("G0 X0.0000 Y0.0000");
            o.line("M30");
        }
        PostKind::Mach3 => {
            o.line("M5 M9");
            o.line("M30");
        }
    }
    o.text
}
