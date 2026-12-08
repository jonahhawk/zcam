//! C interface for the Rhino plugin: one JSON request in, one JSON answer out.
//!
//! `scam_call(request)` returns a UTF-8 JSON string that must be released with `scam_free`.
//! Requests: `{"cmd": "catalog"}`, `{"cmd": "new_job", "units": "Mm"|"Inch"}`,
//! `{"cmd": "set_units", "job": {...}, "units": "Mm"|"Inch"}`,
//! `{"cmd": "default_op", "kind": "Pocket", "job": {...}}`, `{"cmd": "fields", "kind": "Pocket"}`,
//! `{"cmd": "refresh_feeds", "job": {...}, "op": 0}`,
//! `{"cmd": "generate", "job": {...}, "mesh": {"verts": [[x,y,z]...], "tris": [[a,b,c]...]},
//!   "simulate": true, "quality": "Standard"|"Medium"|"Fine", "post": true}`,
//! `{"cmd": "sim_start", ...as generate}`, `{"cmd": "sim_step", "mode": "time"|"moves"|"distance"|"end",
//! "amount": 0.5}`, `{"cmd": "sim_restart"}`, `{"cmd": "op_icon", ...}`, `{"cmd": "diagram", ...}`.
//! Errors come back as `{"error": "..."}`.

use crate::data;
use crate::geom::Mesh;
use crate::icons;
use crate::model::*;
use crate::sim::{Model, Player, Quality, Step, ZMap};
use crate::toolpath::{self, Context, MoveKind, Toolpath};
use serde_json::{json, Value};
use std::ffi::{c_char, CStr, CString};

/// Handle one request and return a newly allocated JSON string.
///
/// # Safety
/// `request` must be a valid, NUL-terminated UTF-8 string (or null).
#[no_mangle]
pub unsafe extern "C" fn scam_call(request: *const c_char) -> *mut c_char {
    let text = if request.is_null() { String::new() } else { CStr::from_ptr(request).to_string_lossy().into_owned() };
    let answer = std::panic::catch_unwind(|| handle(&text)).unwrap_or_else(|_| json!({"error": "the engine stopped unexpectedly"}));
    let s = serde_json::to_string(&answer).unwrap_or_else(|_| "{\"error\":\"could not encode the answer\"}".into());
    CString::new(s.replace('\0', " ")).unwrap_or_default().into_raw()
}

/// Release a string returned by `scam_call`.
///
/// # Safety
/// `s` must come from `scam_call` and be freed only once.
#[no_mangle]
pub unsafe extern "C" fn scam_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

/// Same as `scam_call`, for Rust callers and tests.
pub fn call(request: &str) -> String {
    let answer = std::panic::catch_unwind(|| handle(request)).unwrap_or_else(|_| json!({"error": "the engine stopped unexpectedly"}));
    answer.to_string()
}

fn err(msg: impl Into<String>) -> Value {
    json!({"error": msg.into()})
}

fn handle(text: &str) -> Value {
    let req: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return err(format!("bad request: {e}")),
    };
    let cmd = req["cmd"].as_str().unwrap_or("");
    let job = || -> Result<Job, String> { serde_json::from_value(req["job"].clone()).map_err(|e| format!("bad job: {e}")) };
    let kind = || -> Result<OpKind, String> { serde_json::from_value(req["kind"].clone()).map_err(|e| format!("bad kind: {e}")) };
    match cmd {
        "catalog" => catalog(),
        "new_job" => {
            // Inches unless millimetres are asked for.
            let units = if req["units"].as_str() == Some("Mm") { Units::Mm } else { Units::Inch };
            let mut j = data::starter_job(units);
            j.regions.clear();
            j.ops.clear();
            j.part_path = None;
            serde_json::to_value(j).unwrap_or(Value::Null)
        }
        // Switch a job between metric and imperial: tools, clearance and feeds follow.
        "set_units" => match job() {
            Ok(mut j) => {
                let units = if req["units"].as_str() == Some("Inch") { Units::Inch } else { Units::Mm };
                data::set_units(&mut j, units);
                serde_json::to_value(j).unwrap_or(Value::Null)
            }
            Err(e) => err(e),
        },
        "default_op" => match (job(), kind()) {
            (Ok(j), Ok(k)) => serde_json::to_value(data::default_op(k, &j)).unwrap_or(Value::Null),
            (Err(e), _) | (_, Err(e)) => err(e),
        },
        "fields" => match kind() {
            // With the operation itself, settings that do not apply to it are left out.
            Ok(k) => Value::Array(fields(k, serde_json::from_value::<Operation>(req["op"].clone()).ok().as_ref())),
            Err(e) => err(e),
        },
        "refresh_feeds" => match job() {
            Ok(j) => {
                let i = req["op"].as_u64().unwrap_or(0) as usize;
                match j.ops.get(i) {
                    Some(op) => {
                        let mut op = op.clone();
                        data::refresh_feeds(&mut op, &j);
                        serde_json::to_value(op).unwrap_or(Value::Null)
                    }
                    None => err("no such operation"),
                }
            }
            Err(e) => err(e),
        },
        // The app's icons and diagrams as shape lists (see `icons::Recorder`) for the plug-in to draw.
        "op_icon" => match kind() {
            Ok(k) => json!({"items": icons::op_icon_items(k, req["size"].as_f64().unwrap_or(32.0) as f32)}),
            Err(e) => err(e),
        },
        "diagram" => match job() {
            Ok(j) => {
                let op = req["op"].as_u64().and_then(|i| j.ops.get(i as usize));
                let tool = req["tool"].as_u64().and_then(|i| j.tools.get(i as usize)).or_else(|| op.and_then(|o| j.tools.get(o.tool)));
                // Without a (known) diagram name: the overview of the operation.
                let d: icons::Diagram =
                    serde_json::from_value(req["diagram"].clone()).ok().unwrap_or_else(|| op.map(|o| icons::overview_for(o.kind)).unwrap_or_default());
                let v = icons::Values { op, tool, units: j.units, clearance: j.clearance };
                let (w, h) = (req["w"].as_f64().unwrap_or(320.0) as f32, req["h"].as_f64().unwrap_or(130.0) as f32);
                json!({"diagram": d, "title": icons::title(d), "items": icons::diagram_items(d, &v, w, h)})
            }
            Err(e) => err(e),
        },
        "generate" => match job() {
            Ok(j) => generate(&j, &req),
            Err(e) => err(e),
        },
        "sim_start" => match job() {
            Ok(j) => sim_start(j, &req),
            Err(e) => err(e),
        },
        "sim_step" => sim_step(&req),
        "sim_restart" => sim_restart(),
        _ => err(format!("unknown command '{cmd}'")),
    }
}

fn catalog() -> Value {
    let ops: Vec<Value> = OpKind::ALL
        .iter()
        .map(|k| {
            json!({
                "kind": k, "label": k.label(), "group": k.group(),
                "uses_regions": k.uses_regions(), "uses_part": k.uses_part(), "uses_ref_tool": k.uses_ref_tool(),
            })
        })
        .collect();
    // Grouped by category, each from the smallest to the largest.
    let lib = |u: Units| -> Vec<Value> {
        let mut tools: Vec<Tool> = data::library(u).iter().map(|l| data::tool_from_lib(l, 0, u)).collect();
        let rank = |t: &Tool| TOOL_CATEGORIES.iter().position(|c| *c == t.category()).unwrap_or(TOOL_CATEGORIES.len());
        tools.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.dia.total_cmp(&b.dia)).then(b.angle.total_cmp(&a.angle)).then(a.corner_r.total_cmp(&b.corner_r)).then(a.flute_len.total_cmp(&b.flute_len)));
        tools.iter().map(|t| serde_json::to_value(t).unwrap_or(Value::Null)).collect()
    };
    let (library, library_inch) = (lib(Units::Mm), lib(Units::Inch));
    json!({
        "ops": ops,
        "materials": data::MATERIALS.iter().map(|m| m.name).collect::<Vec<_>>(),
        "posts": PostKind::ALL.iter().map(|p| json!({"id": p, "label": p.label()})).collect::<Vec<_>>(),
        "cycles": DrillCycle::ALL.iter().map(|c| json!({"id": c, "label": c.label()})).collect::<Vec<_>>(),
        "tool_kinds": ToolKind::ALL.iter().map(|t| json!({"id": t, "label": t.label()})).collect::<Vec<_>>(),
        "tool_categories": TOOL_CATEGORIES,
        "library": library,
        "library_inch": library_inch,
    })
}

/// The settings an operation shows, in order, with how to edit them.
/// `type`: len (a length), deg, pct, rpm, feed, count (from 1), count0 (from 0), sec, bool, side
/// (outside, inside or on), side2 (outside or inside), cycle, tool,
/// choice (with `options`: id and label). `refresh`: the list of settings depends on this one.
fn fields(kind: OpKind, op: Option<&Operation>) -> Vec<Value> {
    use OpKind::*;
    let mut f: Vec<Value> = vec![];
    // `diagram`: the picture that explains the setting (null when there is none).
    let mut add = |field: &str, label: &str, ty: &str| {
        let diagram = icons::for_label(label).or(match field {
            "stepover_pct" => Some(icons::Diagram::Stepover),
            "offset_pattern" => Some(icons::Diagram::CutPattern),
            "climb" => Some(icons::Diagram::Direction),
            "ref_tool" => Some(icons::Diagram::RefTool),
            _ => None,
        });
        f.push(json!({"field": field, "label": label, "type": ty, "diagram": diagram, "refresh": field == "use_model"}))
    };
    add("tool", "Tool", "tool");
    add("containment", "Limit to regions", "limit");
    if kind.uses_ref_tool() {
        add("ref_tool", "Previous (larger) tool", "tool");
    }
    add("spindle", "Spindle speed", "rpm");
    add("feed", "Cut feed", "feed");
    add("plunge_feed", "Plunge feed", "feed");
    add("top_z", "Top Z", "len");
    // 2½ axis: the depth can come from the part model.
    let use_model = kind.can_use_model() && op.map(|o| o.use_model).unwrap_or(false);
    if kind.can_use_model() {
        add("use_model", "Use model (cut down to its surfaces)", "bool");
    }
    if kind.uses_part() {
        add("depth", "Lowest Z", "len");
    } else if !use_model {
        match kind {
            Chamfer => {}
            VCarve => add("depth", "Max depth", "len"),
            TSlot => add("depth", "Slot depth below top", "len"),
            ThreadMill | Tap => add("depth", "Thread length", "len"),
            _ => add("depth", "Total depth", "len"),
        }
    }
    match kind {
        HoleProfile => add("step_down", "Helix pitch (per turn)", "len"),
        HFinish => add("step_down", "Z step", "len"),
        Facing | Pocket | SpiralPocket | Profile | ReMachine2D | Engrave | Slot | Saw | HolePocket | HRough | HReRough | Chamfer => add("step_down", "Step down", "len"),
        _ => {}
    }
    if !matches!(kind, Profile | Engrave | Chamfer | Slot | Saw | Drill | Tap | HoleProfile | ThreadMill | CurveMachining | Pencil | Radial | HFinish) {
        add("stepover_pct", "Stepover (% of tool)", "pct");
    }
    if matches!(kind, Profile | Pocket | SpiralPocket | ReMachine2D | TSlot | HoleProfile | HolePocket) || kind.uses_part() {
        add("leave_stock", "Leave stock", "len");
    }
    if matches!(kind, HRough | HReRough | PlungeRough | PlungeReRough | ParallelFinish | Valley | ClearFlats | ProjPocket) {
        add("angle", "Pass angle", "deg");
    }
    if matches!(kind, HRough | HReRough) {
        add("offset_pattern", "Offset cut pattern (instead of zig-zag)", "bool");
    }
    match kind {
        ParallelFinish => add("slope_max", "Only areas flatter than", "deg"),
        HFinish => add("slope_min", "Only areas steeper than", "deg"),
        Radial => add("angle_step", "Angle between passes", "deg"),
        Offset3DProfile => add("passes", "Number of passes", "count"),
        Chamfer => add("width", "Chamfer width", "len"),
        TSlot => add("width", "Cut into wall by", "len"),
        _ => {}
    }
    if matches!(kind, Tap | ThreadMill) {
        add("pitch", "Thread pitch", "len");
    }
    // Which side of the selected curves the tool runs on. Only 2½ axis profiling can also run on them.
    match kind {
        Profile => add("side", "Side", "side"),
        Chamfer | TSlot | Offset3DProfile => add("side", "Side", "side2"),
        HoleProfile => add("hole_side", "Side", "side2"),
        _ => {}
    }
    if matches!(kind, Profile | Pocket | SpiralPocket | Chamfer | TSlot | HoleProfile | HolePocket | HFinish | Between2 | Offset3DPocket | Offset3DProfile | HRough | HReRough) {
        add("climb", "Climb milling (off = conventional)", "bool");
    }
    if kind == Drill {
        add("cycle", "Cycle", "cycle");
        add("peck", "Peck step", "len");
        add("dwell", "Dwell", "sec");
    }
    if !matches!(kind, Drill | Tap | ThreadMill) {
        add("span_holes", "Span holes (in boundary faces, and in the model with Use model)", "bool");
    }
    if kind.uses_sort() {
        let mut o = json!({"field": "sort", "label": "Feature order", "type": "choice", "diagram": Value::Null});
        o["options"] = FeatureSort::ALL.iter().map(|s| json!({"id": s, "label": s.label()})).collect();
        f.push(o);
    }
    if kind.uses_order() {
        let mut o = json!({"field": "order", "label": "Cut order", "type": "choice", "diagram": Value::Null});
        o["options"] = CutOrder::ALL.iter().map(|s| json!({"id": s, "label": s.label()})).collect();
        f.push(o);
    }
    if kind.can_multi_pass() {
        // Surface-following operations can work down in depth levels.
        f.push(json!({"field": "multi_pass", "label": "Cut in depth levels", "type": "bool", "diagram": icons::Diagram::StepDown, "refresh": true}));
        if op.map(|o| o.multi_pass).unwrap_or(true) {
            f.push(json!({"field": "step_down", "label": "Step down", "type": "len", "diagram": icons::Diagram::StepDown}));
        }
    }
    if kind == Pocket {
        f.push(json!({"field": "spiral", "label": "Spiral (out from the centre, back in on the next level)", "type": "bool", "diagram": icons::Diagram::Entry}));
    }
    if kind.uses_entry() {
        // Entry and leads.
        let field = |field: &str, label: &str, ty: &str, d: icons::Diagram| json!({"field": field, "label": label, "type": ty, "diagram": d});
        if matches!(kind, Pocket | SpiralPocket | Profile) {
            f.push(field("entry_each_level", "Entry at every level (off: first level only)", "bool", icons::Diagram::Entry));
        }
        let mut e = field("entry", "Entry", "choice", icons::Diagram::Entry);
        e["options"] = EntryKind::ALL.iter().map(|s| json!({"id": s, "label": s.label()})).collect();
        e["refresh"] = json!(true);
        f.push(e);
        if op.map(|o| o.entry != EntryKind::Plunge).unwrap_or(true) {
            f.push(field("ramp_angle", "Ramp angle", "deg", icons::Diagram::Entry));
        }
        if kind == Profile && op.map(|o| o.side != Side::On).unwrap_or(true) {
            let mut l = field("lead", "Lead in / out", "choice", icons::Diagram::Lead);
            l["options"] = LeadKind::ALL.iter().map(|s| json!({"id": s, "label": s.label()})).collect();
            l["refresh"] = json!(true);
            f.push(l);
            if op.map(|o| o.lead == LeadKind::Arc).unwrap_or(true) {
                f.push(field("lead_radius", "Lead radius", "len", icons::Diagram::Lead));
            }
        }
    }
    if kind == Profile {
        // Holding tabs. Only the settings of the chosen method are listed.
        let tabs = |field: &str, label: &str, ty: &str| json!({"field": field, "label": label, "type": ty, "diagram": icons::Diagram::Tabs});
        let (shape, placement, straight) = match op {
            Some(o) => (o.tab_shape, Some(o.tab_placement), o.tab_straight_only),
            None => (TabShape::Rectangular, None, true),
        };
        let mut t = tabs("tab_shape", "Tabs", "choice");
        t["options"] = TabShape::ALL.iter().map(|s| json!({"id": s, "label": s.label()})).collect();
        t["refresh"] = json!(true);
        f.push(t);
        if shape != TabShape::None {
            let mut t = tabs("tab_placement", "Tab placement", "choice");
            t["options"] = TabPlacement::ALL.iter().map(|s| json!({"id": s, "label": s.label()})).collect();
            t["refresh"] = json!(true);
            f.push(t);
            if placement != Some(TabPlacement::Count) {
                f.push(tabs("tab_spacing", "Tab spacing", "len"));
            }
            if placement != Some(TabPlacement::Spacing) {
                f.push(tabs("tab_count", "Tabs per profile", "count"));
            }
            f.push(tabs("tab_width", "Tab width", "len"));
            f.push(tabs("tab_height", "Tab height", "len"));
            let mut t = tabs("tab_straight_only", "Only on straight edges", "bool");
            t["refresh"] = json!(true);
            f.push(t);
            if straight {
                f.push(tabs("tab_min_straight", "Straight edges longer than", "len"));
                f.push(tabs("tab_edge_min", "Min tabs per edge", "count0"));
                f.push(tabs("tab_edge_max", "Max tabs per edge", "count"));
            }
        }
    }
    f
}

fn mesh_from_json(m: &Value) -> Mesh {
    let mut mesh = Mesh::default();
    if let Some(vs) = m["verts"].as_array() {
        for v in vs {
            let a: Vec<f32> = v.as_array().map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()).unwrap_or_default();
            if a.len() == 3 {
                mesh.verts.push([a[0], a[1], a[2]]);
            }
        }
    }
    let n = mesh.verts.len() as u64;
    if let Some(ts) = m["tris"].as_array() {
        for t in ts {
            let a: Vec<u64> = t.as_array().map(|a| a.iter().map(|x| x.as_u64().unwrap_or(u64::MAX)).collect()).unwrap_or_default();
            if a.len() == 3 && a.iter().all(|&i| i < n) {
                mesh.tris.push([a[0] as u32, a[1] as u32, a[2] as u32]);
            }
        }
    }
    mesh.compute_bounds();
    mesh
}

fn kind_code(k: MoveKind) -> u8 {
    match k {
        MoveKind::Rapid => 0,
        MoveKind::Plunge => 1,
        MoveKind::Cut => 2,
        MoveKind::Retract => 3,
        MoveKind::Span => 4,
    }
}

/// The toolpaths of every enabled operation (or only `req.only`), in machining order.
fn compute(job: &Job, req: &Value) -> Vec<(usize, Toolpath)> {
    let mesh = req.get("mesh").filter(|m| !m.is_null()).map(mesh_from_json);
    // Faces picked for single operations ("limit to selected faces").
    let mut drive: std::collections::HashMap<usize, Mesh> = Default::default();
    if let Some(list) = req["drive_meshes"].as_array() {
        for d in list {
            if let Some(i) = d["op"].as_u64() {
                let m = mesh_from_json(&d["mesh"]);
                if !m.tris.is_empty() {
                    drive.insert(i as usize, m);
                }
            }
        }
    }
    // Objects single operations must keep away from.
    let mut avoid: std::collections::HashMap<usize, Mesh> = Default::default();
    if let Some(list) = req["avoid_meshes"].as_array() {
        for d in list {
            if let Some(i) = d["op"].as_u64() {
                let m = mesh_from_json(&d["mesh"]);
                if !m.tris.is_empty() {
                    avoid.insert(i as usize, m);
                }
            }
        }
    }
    // Without a whole part, the picked faces are what gets machined.
    let mesh = mesh.filter(|m| !m.tris.is_empty()).or_else(|| {
        let mut all = Mesh::default();
        for m in drive.values() {
            let base = all.verts.len() as u32;
            all.verts.extend_from_slice(&m.verts);
            all.tris.extend(m.tris.iter().map(|t| [t[0] + base, t[1] + base, t[2] + base]));
        }
        all.compute_bounds();
        if all.tris.is_empty() {
            None
        } else {
            Some(all)
        }
    });
    let map = mesh.as_ref().filter(|m| !m.tris.is_empty()).map(|m| toolpath::part_map(job, m));
    let ctx = Context { job, part_map: map.as_ref(), part_mesh: mesh.as_ref().filter(|m| !m.tris.is_empty()) };
    let only: Option<usize> = req["only"].as_u64().map(|v| v as usize);
    use rayon::prelude::*;
    let idx: Vec<usize> = (0..job.ops.len()).filter(|&i| job.ops[i].enabled && only.map(|o| o == i).unwrap_or(true)).collect();
    let mut results: Vec<(usize, Toolpath)> = idx.par_iter().map(|&i| (i, toolpath::generate_limited(&ctx, &job.ops[i], drive.get(&i), avoid.get(&i)))).collect();
    // With every operation there, each one can travel low over what the earlier ones machined away.
    if only.is_none() {
        toolpath::lower_links(job, map.as_ref(), &mut results, &|i| avoid.contains_key(&i));
    }
    results
}

fn paths_json(results: &[(usize, Toolpath)]) -> Value {
    results
        .iter()
        .map(|(i, tp)| {
            let moves: Vec<Value> = tp.moves.iter().map(|m| json!([kind_code(m.kind), m.p[0], m.p[1], m.p[2]])).collect();
            json!({"op": i, "moves": moves, "warnings": tp.warnings, "seconds": tp.seconds, "cut_length": tp.cut_len})
        })
        .collect()
}

fn quality(req: &Value) -> Quality {
    serde_json::from_value(req["quality"].clone()).unwrap_or_default()
}

/// `"model": "TriDexel"` in a request asks for the solid stock model instead of the height map.
fn model(req: &Value) -> Model {
    serde_json::from_value(req["model"].clone()).unwrap_or_default()
}

/// The blocks of the solid stock's surface that changed since they were last asked for:
/// triangles, 7 numbers a corner (x, y, z, normal x, y, z, tag), packed like heights. The tag
/// is 0 on the stock's own faces, else the cutting operation's place in the job plus one
/// (32767: not known), plus 32768 where the shank or the holder rubbed.
/// A block with no `vb` has no surface left.
fn solid_json(d: &mut crate::dexel::TriDexel) -> Value {
    let chunks: Vec<Value> = d
        .take_meshes()
        .iter()
        .map(|m| if m.verts.is_empty() { json!({"id": m.id}) } else { json!({"id": m.id, "vb": pack(&m.verts)}) })
        .collect();
    json!({"solid": true, "min": d.min, "max": d.max, "rays": [d.n[0], d.n[1], d.n[2]], "chunks": chunks})
}

/// The simulated stock as it stands: the solid model's surface, or the height map.
fn stock_json(player: &mut Player, how: Heights) -> Value {
    match player.dexel.as_mut() {
        Some(d) => solid_json(d),
        None => zmap_json(&player.zmap, how),
    }
}

fn mm3(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

/// Heights packed for a fast hand-over of big grids: 32-bit floats, little-endian, as base64 text.
fn pack(values: &[f32]) -> String {
    pack_bytes(&values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>())
}

/// Cell tags packed: 16-bit numbers, little-endian, as base64 text.
fn pack_tags(values: &[u16]) -> String {
    pack_bytes(&values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>())
}

fn pack_bytes(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(ABC[(n >> 18) as usize & 63] as char);
        out.push(ABC[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { ABC[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { ABC[n as usize & 63] as char } else { '=' });
    }
    out
}

/// How the stock's heights are handed over.
#[derive(Clone, Copy, PartialEq)]
enum Heights {
    /// A list of numbers, `z`.
    List,
    /// Packed, `zb` (see `pack`).
    Packed,
    /// Left out: the stock is uncut, every height is `top` (`flat`: true).
    Flat,
}

/// The whole simulated stock: a grid of heights (row by row from the low Y side).
fn zmap_json(z: &ZMap, how: Heights) -> Value {
    let mut out = json!({"nx": z.nx, "ny": z.ny, "x0": z.x0, "y0": z.y0, "h": z.h, "top": z.top, "bottom": z.bottom});
    match how {
        Heights::List => {
            out["z"] = json!(z.z.iter().map(|&v| mm3(v)).collect::<Vec<f64>>());
            out["tag"] = json!(z.tag);
        }
        Heights::Packed => {
            out["zb"] = json!(pack(&z.z));
            out["tagb"] = json!(pack_tags(&z.tag));
        }
        Heights::Flat => out["flat"] = json!(true),
    }
    out
}

/// The part of the stock that changed since the last step (null when nothing did).
fn patch_json(z: &mut ZMap, packed: bool) -> Value {
    match z.take_dirty() {
        Some((i0, j0, i1, j1)) => {
            let (ni, nj) = (i1 - i0 + 1, j1 - j0 + 1);
            let mut vals: Vec<f32> = Vec::with_capacity(ni * nj);
            let mut tags: Vec<u16> = Vec::with_capacity(ni * nj);
            for j in j0..=j1 {
                vals.extend_from_slice(&z.z[j * z.nx + i0..=j * z.nx + i1]);
                tags.extend_from_slice(&z.tag[j * z.nx + i0..=j * z.nx + i1]);
            }
            let mut out = json!({"i0": i0, "j0": j0, "ni": ni, "nj": nj});
            if packed {
                out["zb"] = json!(pack(&vals));
                out["tagb"] = json!(pack_tags(&tags));
            } else {
                out["z"] = json!(vals.iter().map(|&v| mm3(v)).collect::<Vec<f64>>());
                out["tag"] = json!(tags);
            }
            out
        }
        None => Value::Null,
    }
}

/// `"binary": true` in a request asks for packed heights.
fn packed(req: &Value) -> bool {
    req["binary"].as_bool().unwrap_or(false)
}

fn generate(job: &Job, req: &Value) -> Value {
    let t0 = std::time::Instant::now();
    let results = compute(job, req);
    let mut out = json!({"paths": paths_json(&results)});
    if req["post"].as_bool().unwrap_or(false) {
        out["gcode"] = Value::String(crate::post::post(job, &results));
        // Each setup's own program, for one file per setup (setups with nothing to cut are left out).
        let setups = job.setup_list();
        out["gcode_setups"] = (0..setups.len())
            .filter(|&si| results.iter().any(|(oi, tp)| job.setup_index(&job.ops[*oi]) == si && !tp.moves.is_empty()))
            .map(|si| json!({"setup": si, "name": setups[si].name, "gcode": crate::post::post_setups(job, &results, Some(si))}))
            .collect();
    }
    if req["simulate"].as_bool().unwrap_or(false) {
        let refs: Vec<(usize, &Toolpath)> = results.iter().map(|(i, tp)| (*i, tp)).collect();
        let mut player = Player::with_model(job, quality(req), model(req));
        player.advance(job, &refs, Step::ToEnd);
        out["sim"] = stock_json(&mut player, if packed(req) { Heights::Packed } else { Heights::List });
    }
    out["millis"] = json!(t0.elapsed().as_millis() as u64);
    out
}

/// A simulation being played step by step (one at a time, for the plug-in's Simulate tab).
struct Session {
    job: Job,
    paths: Vec<(usize, Toolpath)>,
    player: Player,
    quality: Quality,
    model: Model,
    packed: bool,
}

static SESSION: std::sync::Mutex<Option<Session>> = std::sync::Mutex::new(None);

fn session() -> std::sync::MutexGuard<'static, Option<Session>> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// Generate the toolpaths and get ready to play the simulation: answers with the paths and the uncut stock.
fn sim_start(job: Job, req: &Value) -> Value {
    let t0 = std::time::Instant::now();
    let paths = compute(&job, req);
    let quality = quality(req);
    let model = model(req);
    let mut player = Player::with_model(&job, quality, model);
    let out = json!({
        "paths": paths_json(&paths),
        "sim": stock_json(&mut player, if packed(req) { Heights::Flat } else { Heights::List }),
        "total_seconds": paths.iter().map(|(_, tp)| tp.seconds).sum::<f64>(),
        "total_moves": paths.iter().map(|(_, tp)| tp.moves.len()).sum::<usize>(),
        "millis": t0.elapsed().as_millis() as u64,
    });
    *session() = Some(Session { job, paths, player, quality, model, packed: packed(req) });
    out
}

/// Advance the running simulation. `mode`: "time" (`amount` seconds of machining at the programmed
/// feeds), "moves", "distance" (mm of tool travel) or "end". Answers with where the tool is and the
/// part of the stock that changed.
fn sim_step(req: &Value) -> Value {
    let mut guard = session();
    let Some(s) = guard.as_mut() else { return err("no simulation is running") };
    let amount = req["amount"].as_f64().unwrap_or(0.0);
    let step = match req["mode"].as_str().unwrap_or("time") {
        "moves" => Step::Moves(amount),
        "distance" => Step::Distance(amount),
        "end" => Step::ToEnd,
        _ => Step::Seconds(amount),
    };
    let refs: Vec<(usize, &Toolpath)> = s.paths.iter().map(|(i, tp)| (*i, tp)).collect();
    s.player.advance(&s.job, &refs, step);
    let op = refs.get(s.player.op_i).map(|(i, _)| *i);
    json!({
        "done": s.player.done,
        "op": op,
        "tool": op.and_then(|i| s.job.ops.get(i)).map(|o| o.tool),
        "pos": s.player.pos,
        "elapsed": s.player.elapsed,
        "travelled": s.player.travelled,
        "patch": match s.player.dexel.as_mut() {
            Some(d) => solid_json(d),
            None => patch_json(&mut s.player.zmap, s.packed),
        },
    })
}

/// Back to the uncut stock, keeping the toolpaths.
fn sim_restart() -> Value {
    let mut guard = session();
    let Some(s) = guard.as_mut() else { return err("no simulation is running") };
    s.player = Player::with_model(&s.job, s.quality, s.model);
    let how = if s.packed { Heights::Flat } else { Heights::List };
    json!({"sim": stock_json(&mut s.player, how)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiling_inside_or_outside_the_curves() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        job["regions"] = json!([
            {"name": "Circle", "kind": {"Circle": {"d": 20.0}}, "cx": 0.0, "cy": 0.0, "angle": 0.0},
            {"name": "Square", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0,
             "pts": [[-15.0, -15.0], [15.0, -15.0], [15.0, 15.0], [-15.0, 15.0]]}
        ]);
        let new_op = |kind: &str, region: usize| -> Value {
            let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": kind, "job": job}).to_string())).unwrap();
            op["regions"] = json!([region]);
            op
        };
        // Tool centre positions of the cutting moves, and the tool's radius.
        let cuts = |op: &Value| -> (Vec<[f64; 2]>, f64) {
            let mut j = job.clone();
            j["ops"] = json!([op]);
            // A sloping plate as the part, for the 3 axis operation to lie on.
            let part = json!({"verts": [[-50.0, -35.0, 10.0], [50.0, -35.0, 12.0], [50.0, 35.0, 20.0], [-50.0, 35.0, 15.0]], "tris": [[0, 1, 2], [0, 2, 3]]});
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j, "mesh": part}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            let pts = ans["paths"][0]["moves"].as_array().unwrap().iter().filter(|m| m[0] == 2).map(|m| [m[1].as_f64().unwrap(), m[2].as_f64().unwrap()]).collect();
            (pts, job["tools"][op["tool"].as_u64().unwrap() as usize]["dia"].as_f64().unwrap() / 2.0)
        };
        let field = |kind: &str, key: &str| -> bool { serde_json::from_str::<Value>(&call(&json!({"cmd": "fields", "kind": kind}).to_string())).unwrap().as_array().unwrap().iter().any(|f| f["field"] == key && f["type"].as_str().unwrap().starts_with("side")) };
        assert!(field("Profile", "side") && field("Chamfer", "side") && field("TSlot", "side") && field("Offset3DProfile", "side") && field("HoleProfile", "hole_side"));

        // Hole profiling: inside unless told otherwise (as before there was a choice).
        let mut hole = new_op("HoleProfile", 0);
        assert_eq!(hole["hole_side"], "Inside");
        let (pts, r) = cuts(&hole);
        let far = pts.iter().map(|p| p[0].hypot(p[1])).fold(0.0, f64::max);
        assert!((far - (10.0 - r)).abs() < 1e-6, "{far}");
        hole["hole_side"] = json!("Outside");
        let (pts, r) = cuts(&hole);
        assert!(!pts.is_empty() && pts.iter().all(|p| (p[0].hypot(p[1]) - (10.0 + r)).abs() < 1e-6), "round the outside, a tool radius off");

        // 3D offset profiling: outside the square, or inside it.
        let mut off = new_op("Offset3DProfile", 1);
        let (pts, _) = cuts(&off);
        assert!(!pts.is_empty() && pts.iter().all(|p| p[0].abs().max(p[1].abs()) > 15.0 - 0.6), "outside");
        off["side"] = json!("Inside");
        let (pts, _) = cuts(&off);
        assert!(!pts.is_empty() && pts.iter().all(|p| p[0].abs().max(p[1].abs()) < 15.0 + 0.6), "inside");
        assert!(pts.iter().any(|p| p[0].abs().max(p[1].abs()) < 15.0 - 0.6) || off["passes"].as_u64().unwrap_or(1) <= 1);
    }

    #[test]
    fn use_model_beside_vertical_walls() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Inch"}"#)).unwrap();
        job["stock"] = json!({"min": [-40.0, -30.0, 0.0], "size": [80.0, 60.0, 25.0]});
        job["regions"] = json!([{"name": "Pocket", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-30.0, -20.0], [30.0, -20.0], [30.0, 20.0], [-30.0, 20.0]]}]);
        // A block 25 high with a pocket on the curve: its floor is 20 high on the left, 8 on the right.
        // The walls are upright and exactly on the curve.
        let verts = json!([[-40.0,-30.0,25.0],[40.0,-30.0,25.0],[40.0,30.0,25.0],[-40.0,30.0,25.0],[-30.0,-20.0,25.0],[30.0,-20.0,25.0],[30.0,20.0,25.0],[-30.0,20.0,25.0],
            [-30.0,-20.0,20.0],[0.0,-20.0,20.0],[0.0,20.0,20.0],[-30.0,20.0,20.0],[0.0,-20.0,8.0],[30.0,-20.0,8.0],[30.0,20.0,8.0],[0.0,20.0,8.0]]);
        let tris = json!([[0,1,5],[0,5,4],[1,2,6],[1,6,5],[2,3,7],[2,7,6],[3,0,4],[3,4,7],[8,9,10],[8,10,11],[12,13,14],[12,14,15]]);
        let part = json!({"verts": verts, "tris": tris});
        for (kind, spiral) in [("Pocket", false), ("Pocket", true), ("Profile", false)] {
            for (depth, entry) in [(1.0, "Plunge"), (6.0, "Spiral"), (30.0, "Ramp")] {
                let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": kind, "job": job}).to_string())).unwrap();
                op["regions"] = json!([0]);
                op["top_z"] = json!(25.0);
                op["depth"] = json!(depth);
                op["step_down"] = json!(3.0);
                op["use_model"] = json!(true);
                op["entry"] = json!(entry);
                op["spiral"] = json!(spiral);
                if kind == "Profile" {
                    op["side"] = json!("Inside");
                }
                let r = job["tools"][op["tool"].as_u64().unwrap() as usize]["dia"].as_f64().unwrap() / 2.0;
                let mut j = job.clone();
                j["ops"] = json!([op]);
                let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j, "mesh": part}).to_string())).unwrap();
                assert!(ans.get("error").is_none(), "{ans}");
                assert_eq!(ans["paths"][0]["warnings"], json!([]), "{kind} {entry}");
                let m: Vec<(u64, [f64; 3])> = ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| (m[0].as_u64().unwrap(), [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()])).collect();
                let cuts: Vec<[f64; 3]> = m.iter().filter(|(k, _)| *k == 2).map(|(_, p)| *p).collect();
                let what = format!("{kind} spiral {spiral} depth {depth} {entry}");
                // Whatever the depth setting says, each side is cut down to its own floor.
                let low = |f: &dyn Fn(&[f64; 3]) -> bool| cuts.iter().filter(|p| f(p)).map(|p| p[2]).fold(f64::INFINITY, f64::min);
                assert!((low(&|p| p[0] < -r - 1.0) - 20.0).abs() < 0.02, "{what}: left floor");
                assert!((low(&|p| p[0] > r + 1.0) - 8.0).abs() < 0.02, "{what}: right floor");
                // The pass along the pocket's own walls is cut at the floor, not lifted up the wall:
                // away from the step, a cut along the wall is never above the level it was made at.
                // Levels: 3 at a time down to the higher floor (22, 20), and on from there (17 … 8).
                let levels: Vec<f64> = vec![22.0, 20.0, 17.0, 14.0, 11.0, 8.0];
                let on_level = |z: f64, floor: f64| (z - floor).abs() < 0.02 || levels.iter().any(|l| (z - l).abs() < 0.02 && *l > floor);
                let mut along = 0;
                for w in m.windows(2).filter(|w| w[1].0 == 2 && w[0].1[2] == w[1].1[2]) {
                    let p = w[1].1;
                    let wall = (20.0 - p[1].abs() - r).abs() < 0.05 || (30.0 - p[0].abs() - r).abs() < 0.05;
                    if wall && p[0].abs() > r + 2.0 {
                        along += 1;
                        assert!(on_level(p[2], if p[0] < 0.0 { 20.0 } else { 8.0 }), "{what}: climbing the wall at {p:?}");
                    }
                }
                assert!(along > 4, "{what}: {along} cuts along the walls");
                // The lower floor is cleared right up to the step, with a pass that follows the step:
                // the tool's centre a tool radius off it (and no more than a cell or so further).
                let by_step = m.windows(2).filter(|w| w[1].0 == 2 && (w[1].1[2] - 8.0).abs() < 0.02 && (w[0].1[2] - 8.0).abs() < 0.02
                    && w[0].1[0] >= r - 1e-6 && w[0].1[0] < r + 0.45 && w[1].1[0] >= r - 1e-6 && w[1].1[0] < r + 0.45).map(|w| (w[1].1[1] - w[0].1[1]).abs()).sum::<f64>();
                assert!(by_step > 2.0 * (20.0 - r) - 3.0, "{what}: {by_step} of cutting along the step");
                // And the higher floor is not cut into at the step.
                for w in m.windows(2).filter(|w| w[1].0 != 0 && w[1].0 != 3) {
                    for k in 0..=20 {
                        let t = k as f64 / 20.0;
                        let q = [w[0].1[0] + (w[1].1[0] - w[0].1[0]) * t, w[0].1[2] + (w[1].1[2] - w[0].1[2]) * t];
                        assert!(q[0] >= r - 1e-6 || q[1] > 20.0 - 0.01, "{what}: into the higher floor at x {} z {} move {:?} -> {:?}", q[0], q[1], w[0], w[1]);
                    }
                }
            }
        }
    }

    #[test]
    fn spiral_pockets_go_out_then_in() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        job["regions"] = json!([{"name": "Pocket", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-30.0, -20.0], [30.0, -20.0], [30.0, 20.0], [-30.0, 20.0]]}]);
        // Spiral pocketing is no longer offered on its own: it is an option of pocketing.
        let cat: Value = serde_json::from_str(&call(r#"{"cmd":"catalog"}"#)).unwrap();
        assert!(cat["ops"].as_array().unwrap().iter().all(|o| o["kind"] != "SpiralPocket"));
        let f: Value = serde_json::from_str(&call(r#"{"cmd":"fields","kind":"Pocket"}"#)).unwrap();
        let names: Vec<&str> = f.as_array().unwrap().iter().map(|x| x["field"].as_str().unwrap()).collect();
        assert!(names.contains(&"spiral") && names.contains(&"entry_each_level"), "{names:?}");
        let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Pocket", "job": job}).to_string())).unwrap();
        assert_eq!(op["spiral"], false);
        assert_eq!(op["entry_each_level"], true);
        op["regions"] = json!([0]);
        op["depth"] = json!(6.0);
        op["step_down"] = json!(2.0);
        op["spiral"] = json!(true);
        let top = op["top_z"].as_f64().unwrap();
        let r = job["tools"][op["tool"].as_u64().unwrap() as usize]["dia"].as_f64().unwrap() / 2.0;
        let run = |op: &Value| -> Vec<(u64, [f64; 3])> {
            let mut j = job.clone();
            j["ops"] = json!([op]);
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| (m[0].as_u64().unwrap(), [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()])).collect()
        };
        // How far from the pocket's wall the first and the last level cut of each level are.
        let ends = |m: &[(u64, [f64; 3])], level: usize| -> (f64, f64) {
            let z = top - 2.0 * (level + 1) as f64;
            let flat: Vec<[f64; 3]> = m.windows(2).filter(|w| w[1].0 == 2 && (w[0].1[2] - z).abs() < 1e-6 && (w[1].1[2] - z).abs() < 1e-6).map(|w| w[1].1).collect();
            let off = |p: &[f64; 3]| (30.0 - p[0].abs()).min(20.0 - p[1].abs());
            (off(&flat[0]), off(&flat[flat.len() - 1]))
        };
        for entry in ["Plunge", "Ramp", "Spiral"] {
            op["entry"] = json!(entry);
            op["entry_each_level"] = json!(true);
            let m = run(&op);
            // Once down, the tool stays down to the end.
            let lifts = m.iter().filter(|(k, _)| *k == 3).count();
            assert_eq!(lifts, 1, "{entry}: {lifts} lifts");
            let (a0, b0) = ends(&m, 0);
            let (a1, b1) = ends(&m, 1);
            let (a2, b2) = ends(&m, 2);
            // From the middle to the wall, back to the middle, and out again (a helix into the
            // next level starts beside where the level ended).
            assert!(a0 > b0 + 5.0 && b0 < r * 3.0, "{entry}: out on the first level ({a0} to {b0})");
            assert!(a1 + 5.0 < b1 && a1 < r * 3.0, "{entry}: in on the second ({a1} to {b1})");
            assert!(a2 > b2 + 5.0 && b2 < r * 3.0, "{entry}: out again on the third ({a2} to {b2})");
            // Going down between levels on a slope, or straight down when that is asked for.
            let sloped = |m: &[(u64, [f64; 3])]| m.windows(2).filter(|w| w[1].0 == 2 && w[1].1[2] < w[0].1[2] - 1e-9 && w[0].1[2] < top - 2.0 + 1e-6).count();
            let straight = |m: &[(u64, [f64; 3])]| m.windows(2).filter(|w| w[1].0 == 1 && w[1].1[2] < w[0].1[2] - 1e-9 && w[0].1[2] < top - 2.0 + 1e-6).count();
            if entry == "Plunge" {
                assert!(sloped(&m) == 0 && straight(&m) == 2, "{entry}");
            } else {
                assert!(sloped(&m) >= 2 && straight(&m) == 0, "{entry}: {} sloped, {} straight", sloped(&m), straight(&m));
                op["entry_each_level"] = json!(false);
                let once = run(&op);
                assert!(sloped(&once) == 0 && straight(&once) == 2, "{entry}, first level only: {} sloped, {} straight", sloped(&once), straight(&once));
            }
        }
        // A spiral pocket saved before the option existed is still cut the same way.
        op["entry_each_level"] = json!(true);
        let mut old = op.clone();
        old["kind"] = json!("SpiralPocket");
        old["spiral"] = json!(false);
        assert!(run(&old) == run(&op), "the old kind and the option give the same path");
    }

    #[test]
    fn rhino_style_request_round_trip() {
        let cat: Value = serde_json::from_str(&call(r#"{"cmd":"catalog"}"#)).unwrap();
        assert_eq!(cat["ops"].as_array().unwrap().len(), OpKind::ALL.len());
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        // A closed curve and a circle, as the plugin sends them.
        job["regions"] = json!([
            {"name": "Curve 1", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0,
             "pts": [[-20.0, -10.0], [20.0, -10.0], [25.0, 10.0], [-20.0, 12.0]]},
            {"name": "Open", "kind": {"Polyline": {"closed": false}}, "cx": 0.0, "cy": 0.0, "angle": 0.0,
             "pts": [[-30.0, -30.0], [0.0, -25.0], [30.0, -30.0]]},
            {"name": "Circle", "kind": {"Circle": {"d": 8.0}}, "cx": 30.0, "cy": 20.0, "angle": 0.0}
        ]);
        let mut ops = vec![];
        for (k, regions) in [("Pocket", vec![0]), ("Engrave", vec![1]), ("Drill", vec![2]), ("ParallelFinish", vec![]), ("CurveMachining", vec![1])] {
            let req = json!({"cmd": "default_op", "kind": k, "job": job});
            let mut op: Value = serde_json::from_str(&call(&req.to_string())).unwrap();
            assert!(op.get("error").is_none(), "{op}");
            op["regions"] = json!(regions);
            ops.push(op);
        }
        job["ops"] = Value::Array(ops);
        // A tilted square "surface" mesh.
        let mesh = json!({"verts": [[-50.0, -35.0, 10.0], [50.0, -35.0, 12.0], [50.0, 35.0, 20.0], [-50.0, 35.0, 15.0]], "tris": [[0, 1, 2], [0, 2, 3]]});
        let req = json!({"cmd": "generate", "job": job, "mesh": mesh, "simulate": true, "post": true});
        let ans: Value = serde_json::from_str(&call(&req.to_string())).unwrap();
        assert!(ans.get("error").is_none(), "{ans}");
        let paths = ans["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 5);
        for p in paths {
            assert!(!p["moves"].as_array().unwrap().is_empty(), "{}", p["warnings"]);
        }
        assert!(ans["gcode"].as_str().unwrap().contains("M30"));
        assert!(ans["sim"]["z"].as_array().unwrap().len() > 100);
        let f: Value = serde_json::from_str(&call(r#"{"cmd":"fields","kind":"Drill"}"#)).unwrap();
        assert!(f.as_array().unwrap().iter().any(|x| x["field"] == "cycle"));
    }

    #[test]
    fn icons_and_diagrams_for_the_plugin() {
        for k in OpKind::ALL {
            let a: Value = serde_json::from_str(&call(&json!({"cmd": "op_icon", "kind": k, "size": 36}).to_string())).unwrap();
            assert!(a["items"].as_array().unwrap().len() >= 2, "{k:?}");
        }
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Inch"}"#)).unwrap();
        let op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Drill", "job": job}).to_string())).unwrap();
        job["ops"] = json!([op]);
        for d in icons::ALL {
            let a: Value = serde_json::from_str(&call(&json!({"cmd": "diagram", "job": job, "op": 0, "diagram": d, "w": 300, "h": 130}).to_string())).unwrap();
            let items = a["items"].as_array().unwrap();
            assert!(items.len() >= 4, "{d:?}");
            assert!(items.iter().any(|i| i[0] == "text" && i[5] == icons::title(d)), "{d:?} has its title");
        }
        // No name: the operation's overview, labelled with the job's units.
        let a: Value = serde_json::from_str(&call(&json!({"cmd": "diagram", "job": job, "op": 0, "w": 300, "h": 130}).to_string())).unwrap();
        assert_eq!(a["diagram"], "Peck");
        assert!(a["items"].as_array().unwrap().iter().any(|i| i[0] == "text" && i[5].as_str().unwrap().ends_with(" in")), "{a}");
        // Every setting says which diagram explains it.
        let f: Value = serde_json::from_str(&call(r#"{"cmd":"fields","kind":"Pocket"}"#)).unwrap();
        let diag = |field: &str| f.as_array().unwrap().iter().find(|x| x["field"] == field).unwrap()["diagram"].clone();
        assert_eq!(diag("step_down"), "StepDown");
        assert_eq!(diag("stepover_pct"), "Stepover");
        assert_eq!(diag("climb"), "Direction");
    }

    #[test]
    fn simulation_plays_at_cut_speed() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job"}"#)).unwrap();
        assert_eq!(job["units"], "Inch", "new jobs are in inches");
        assert_eq!(job["post"], "Mach3");
        let names: Vec<&str> = job["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        for n in ["1/8\" End Mill", "1/4\" End Mill", "3/8\" End Mill", "1/2\" End Mill", "1/2\" 90° V-Bit", "1/4\" 60° V-Bit", "1/8\" 30° Engraving Bit"] {
            assert!(names.contains(&n), "{n} missing from {names:?}");
        }
        let facing: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Facing", "job": job}).to_string())).unwrap();
        let feed = facing["feed"].as_f64().unwrap();
        job["ops"] = json!([facing]);
        let start: Value = serde_json::from_str(&call(&json!({"cmd": "sim_start", "job": job, "quality": "Standard"}).to_string())).unwrap();
        assert!(start.get("error").is_none(), "{start}");
        let total = start["total_seconds"].as_f64().unwrap();
        let cells = start["sim"]["z"].as_array().unwrap().len();
        assert!(total > 1.0 && cells > 1000);
        // Two seconds of real cutting time: the tool is part-way, some stock is gone, the rest is not.
        let mut cut = 0usize;
        let mut last = json!(null);
        for _ in 0..4 {
            last = serde_json::from_str(&call(r#"{"cmd":"sim_step","mode":"time","amount":0.5}"#)).unwrap();
            cut += last["patch"]["z"].as_array().map(|z| z.len()).unwrap_or(0);
        }
        assert_eq!(last["done"], false);
        assert!((last["elapsed"].as_f64().unwrap() - 2.0).abs() < 1e-6, "{}", last["elapsed"]);
        assert!(last["travelled"].as_f64().unwrap() <= toolpath::RAPID_RATE.max(feed) / 60.0 * 2.0 + 1e-6);
        assert!(last["pos"].as_array().is_some());
        // By moves and by distance, then to the end.
        let m: Value = serde_json::from_str(&call(r#"{"cmd":"sim_step","mode":"moves","amount":3}"#)).unwrap();
        let d: Value = serde_json::from_str(&call(r#"{"cmd":"sim_step","mode":"distance","amount":10}"#)).unwrap();
        assert!((d["travelled"].as_f64().unwrap() - m["travelled"].as_f64().unwrap() - 10.0).abs() < 1e-6);
        let end: Value = serde_json::from_str(&call(r#"{"cmd":"sim_step","mode":"end"}"#)).unwrap();
        assert_eq!(end["done"], true);
        assert!((end["elapsed"].as_f64().unwrap() - total).abs() < 0.01 * total, "{} vs {total}", end["elapsed"]);
        assert!(cut > 0 && cut < cells);
        // Packed heights say the same as the list: 4 bytes a cell, as base64.
        let listed: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "simulate": true}).to_string())).unwrap();
        let bin: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "simulate": true, "binary": true}).to_string())).unwrap();
        assert!(bin["sim"].get("z").is_none());
        let text = bin["sim"]["zb"].as_str().unwrap();
        // Who cut each cell comes with the heights: two bytes a cell, some of them cut.
        let cells_all = listed["sim"]["z"].as_array().unwrap().len();
        assert_eq!(bin["sim"]["tagb"].as_str().unwrap().len(), (cells_all * 2).div_ceil(3) * 4);
        let tags = listed["sim"]["tag"].as_array().unwrap();
        assert!(tags.len() == cells_all && tags.iter().any(|t| t.as_u64().unwrap() > 0));
        assert_eq!(text.len(), (cells * 4).div_ceil(3) * 4);
        let value = |ch: u8| -> u32 { b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|c| *c == ch).unwrap_or(0) as u32 };
        let mut bytes = vec![];
        for c in text.as_bytes().chunks(4) {
            let n = value(c[0]) << 18 | value(c[1]) << 12 | value(c[2]) << 6 | value(c[3]);
            bytes.extend([(n >> 16) as u8, (n >> 8) as u8, n as u8]);
        }
        for (k, v) in listed["sim"]["z"].as_array().unwrap().iter().enumerate() {
            let f = f32::from_le_bytes([bytes[4 * k], bytes[4 * k + 1], bytes[4 * k + 2], bytes[4 * k + 3]]);
            assert!((f as f64 - v.as_f64().unwrap()).abs() < 1e-3, "cell {k}");
        }
        let super_fine: Value = serde_json::from_str(&call(&json!({"cmd": "sim_start", "job": job, "quality": "SuperFine", "binary": true}).to_string())).unwrap();
        assert_eq!(super_fine["sim"]["flat"], true);
        assert!(super_fine["sim"]["nx"].as_u64().unwrap() >= 2000);
        let step: Value = serde_json::from_str(&call(r#"{"cmd":"sim_step","mode":"time","amount":1.0}"#)).unwrap();
        assert!(step["patch"]["zb"].as_str().is_some());
        call(&json!({"cmd": "sim_start", "job": job, "quality": "Standard"}).to_string());
        // A finer model has more cells; restarting gives the uncut stock back.
        let fine: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "simulate": true, "quality": "Medium"}).to_string())).unwrap();
        assert!(fine["sim"]["z"].as_array().unwrap().len() > 3 * cells);
        let again: Value = serde_json::from_str(&call(r#"{"cmd":"sim_restart"}"#)).unwrap();
        let top = again["sim"]["top"].as_f64().unwrap();
        assert!(again["sim"]["z"].as_array().unwrap().iter().all(|v| (v.as_f64().unwrap() - top).abs() < 1e-3));
        // The solid model instead of the height map: blocks of triangles, and only the changed ones after a step.
        let solid: Value = serde_json::from_str(&call(&json!({"cmd": "sim_start", "job": job, "quality": "Standard", "model": "TriDexel"}).to_string())).unwrap();
        assert_eq!(solid["sim"]["solid"], true);
        let blocks = solid["sim"]["chunks"].as_array().unwrap();
        let with_surface = blocks.iter().filter(|b| b["vb"].is_string()).count();
        assert!(with_surface > 4, "the uncut stock has six faces over {with_surface} blocks");
        // 7 numbers of 4 bytes a corner, 3 corners a triangle.
        let len = blocks.iter().find_map(|b| b["vb"].as_str()).unwrap().len() / 4 * 3;
        assert!(len >= 84 && (len - len % 84) > 0);
        let step: Value = serde_json::from_str(&call(r#"{"cmd":"sim_step","mode":"time","amount":2.0}"#)).unwrap();
        let changed = step["patch"]["chunks"].as_array().unwrap().len();
        assert!(changed > 0 && changed < blocks.len(), "{changed} of {} blocks changed", blocks.len());
        let back: Value = serde_json::from_str(&call(r#"{"cmd":"sim_restart"}"#)).unwrap();
        assert_eq!(back["sim"]["chunks"].as_array().unwrap().len(), blocks.len());
        let whole: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "simulate": true, "model": "TriDexel"}).to_string())).unwrap();
        assert_eq!(whole["sim"]["solid"], true);
        call(&json!({"cmd": "sim_start", "job": job, "quality": "Standard"}).to_string());
    }

    #[test]
    fn profile_ramp_and_lead_arcs() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        job["regions"] = json!([{"name": "Plate", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-50.0, -30.0], [50.0, -30.0], [50.0, 30.0], [-50.0, 30.0]]}]);
        let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Profile", "job": job}).to_string())).unwrap();
        assert_eq!(op["entry"], "Plunge");
        assert_eq!(op["lead"], "None");
        op["regions"] = json!([0]);
        op["depth"] = json!(10.0);
        op["step_down"] = json!(5.0);
        let top = op["top_z"].as_f64().unwrap();
        // (kind, x, y, z) of every move.
        let run = |op: &Value| -> (Vec<(u64, [f64; 3])>, Value) {
            let mut j = job.clone();
            j["ops"] = json!([op]);
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            let moves = ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| (m[0].as_u64().unwrap(), [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()])).collect();
            (moves, ans["paths"][0]["warnings"].clone())
        };
        // How far the tool centre is outside the plate (the 6 mm tool must stay 3 mm off it).
        let off = |p: &[f64; 3]| -> f64 {
            let (dx, dy) = (p[0].abs() - 50.0, p[1].abs() - 30.0);
            if dx > 0.0 && dy > 0.0 { dx.hypot(dy) } else { dx.max(dy) }
        };
        let cut_len = |m: &[(u64, [f64; 3])]| -> f64 { m.windows(2).filter(|w| w[1].0 == 2).map(|w| (w[0].1[0] - w[1].1[0]).hypot(w[0].1[1] - w[1].1[1])).sum() };
        let (plain, _) = run(&op);
        assert!(plain.iter().any(|m| m.0 == 1 && (m.1[2] - (top - 10.0)).abs() < 1e-6), "a plain profile plunges to depth");
        // Ramp: no plunge goes into uncut material, and the way down is a 10 degree slope.
        op["entry"] = json!("Ramp");
        op["ramp_angle"] = json!(10.0);
        let (ramped, _) = run(&op);
        assert!((ramped.iter().map(|m| m.1[2]).fold(f64::MAX, f64::min) - (top - 10.0)).abs() < 1e-6);
        for m in ramped.iter().filter(|m| m.0 == 1) {
            assert!(m.1[2] > top - 5.0 - 1e-6, "plunged to {:?}", m.1);
        }
        let mut slopes = 0;
        for w in ramped.windows(2).filter(|w| w[1].0 == 2 && w[1].1[2] < w[0].1[2] - 1e-9) {
            let run_xy = (w[0].1[0] - w[1].1[0]).hypot(w[0].1[1] - w[1].1[1]);
            assert!(((w[0].1[2] - w[1].1[2]) / run_xy - 10f64.to_radians().tan()).abs() < 1e-6);
            slopes += 1;
        }
        assert!(slopes >= 2);
        // Each of the two levels goes once round plus twice the ramp length (5 mm down at 10 degrees).
        let extra = 2.0 * 2.0 * 5.0 / 10f64.to_radians().tan();
        assert!((cut_len(&ramped) - cut_len(&plain) - extra).abs() < 0.5, "{} vs {}", cut_len(&ramped), cut_len(&plain));
        // Tangent arcs: the tool starts and ends a lead radius away from the profile, never closer
        // to the plate than the profile itself, and meets it without a corner.
        op["entry"] = json!("Plunge");
        op["lead"] = json!("Arc");
        op["lead_radius"] = json!(8.0);
        let (led, warn) = run(&op);
        assert_eq!(warn, json!([]));
        for m in led.iter().filter(|m| m.1[2] < top) {
            assert!(off(&m.1) > 3.0 - 0.3, "gouged at {:?}", m.1);
        }
        let plunges: Vec<&(u64, [f64; 3])> = led.iter().filter(|m| m.0 == 1).collect();
        assert_eq!(plunges.len(), 2);
        for p in plunges {
            assert!((off(&p.1) - 3.0 - 8.0).abs() < 0.5, "the lead starts {} from the plate", off(&p.1));
        }
        let quarter = std::f64::consts::FRAC_PI_2 * 8.0;
        // Between the two levels the tool stays down: from the end of the lead out straight to the
        // start of the lead in (two radii away), at the depth just cut.
        assert_eq!(led.iter().filter(|m| m.0 == 3).count(), 1, "one retract, at the end");
        assert!((cut_len(&led) - cut_len(&plain) - 4.0 * quarter - 2.0 * 8.0).abs() < 0.5);
        for w in led.windows(3).filter(|w| w[1].0 == 2 && w[2].0 == 2 && w[0].0 != 0) {
            let (a, b) = ([w[1].1[0] - w[0].1[0], w[1].1[1] - w[0].1[1]], [w[2].1[0] - w[1].1[0], w[2].1[1] - w[1].1[1]]);
            let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
            // (Not where the far ends of the two leads are linked, a lead radius away from the profile.)
            if la > 1e-6 && lb > 1e-6 && off(&w[1].1) > 3.5 && off(&w[1].1) < 3.0 + 8.0 - 0.5 {
                assert!((a[0] * b[0] + a[1] * b[1]) / (la * lb) > 0.95, "a corner in a lead at {:?}", w[1].1);
            }
        }
        // Both together, and inside a hole too small for the full radius: still no gouge.
        op["entry"] = json!("Ramp");
        op["side"] = json!("Inside");
        op["lead_radius"] = json!(40.0);
        let (inside, _) = run(&op);
        assert!(inside.iter().filter(|m| m.1[2] < top).all(|m| off(&m.1) < -3.0 + 0.3));
        let f: Value = serde_json::from_str(&call(&json!({"cmd": "fields", "kind": "Profile", "op": op}).to_string())).unwrap();
        let names: Vec<&str> = f.as_array().unwrap().iter().map(|x| x["field"].as_str().unwrap()).collect();
        assert!(names.contains(&"ramp_angle") && names.contains(&"lead_radius"));
    }

    #[test]
    fn lifts_and_rapids_between_operations() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        job["regions"] = json!([
            {"name": "A", "kind": {"Polyline": {"closed": true}}, "cx": -30.0, "cy": 0.0, "angle": 0.0, "pts": [[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]]},
            {"name": "B", "kind": {"Polyline": {"closed": true}}, "cx": 30.0, "cy": 0.0, "angle": 0.0, "pts": [[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]]},
            {"name": "Hole", "kind": {"Circle": {"d": 6.0}}, "cx": 0.0, "cy": 25.0, "angle": 0.0}
        ]);
        // This is about the full lift between operations: travel inside each one stays at full height too.
        job["stock_aware"] = json!(false);
        // Two pockets and a profile with the same tool, then a drilled hole with another.
        let mut ops = vec![];
        for (kind, region, name) in [("Pocket", 0, "First pocket"), ("Pocket", 1, "Second pocket"), ("Profile", 0, "Outline"), ("Drill", 2, "Hole")] {
            let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": kind, "job": job}).to_string())).unwrap();
            op["regions"] = json!([region]);
            op["name"] = json!(name);
            op["tool"] = if kind == "Drill" { op["tool"].clone() } else { json!(3) };
            ops.push(op);
        }
        job["ops"] = json!(ops);
        let safe = job["stock"]["min"][2].as_f64().unwrap() + job["stock"]["size"][2].as_f64().unwrap() + job["clearance"].as_f64().unwrap();
        for post in ["Mach3", "Haas", "Grbl", "Fanuc"] {
            job["post"] = json!(post);
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "post": true}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            // Each toolpath starts and ends at the clearance height.
            for p in ans["paths"].as_array().unwrap() {
                let m = p["moves"].as_array().unwrap();
                assert!((m[0][3].as_f64().unwrap() - safe).abs() < 1e-6 && (m[m.len() - 1][3].as_f64().unwrap() - safe).abs() < 1e-6, "{post}");
            }
            // Follow the program: wherever the tool travels sideways as a rapid, it is at the clearance height.
            let g = ans["gcode"].as_str().unwrap();
            let word = |line: &str, w: char| -> Option<f64> {
                let i = line.find(w)?;
                let rest = &line[i + 1..];
                let end = rest.find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == '-')).unwrap_or(rest.len());
                rest[..end].parse().ok()
            };
            let (mut x, mut y, mut z, mut rapid) = (f64::NAN, f64::NAN, f64::NAN, true);
            let mut crossings = 0;
            for line in g.lines() {
                let line = line.split_once(' ').filter(|(n, _)| n.starts_with('N')).map(|(_, r)| r).unwrap_or(line);
                if line.starts_with('(') || line.contains("G28") || line.contains("G8") || line.starts_with('%') || line.starts_with('O') {
                    continue;
                }
                if line.contains("G53") {
                    // Mach3: up to the top of the Z travel (machine coordinates) before going to the start.
                    z = f64::INFINITY;
                    continue;
                }
                if line.contains("G00") || line.contains("G0X") || line.contains("G0Z") || line.contains("G0 ") || line.contains("G90G0") {
                    rapid = true;
                } else if line.contains("G01") || line.contains("G1") {
                    rapid = false;
                }
                let (nx, ny, nz) = (word(line, 'X').unwrap_or(x), word(line, 'Y').unwrap_or(y), word(line, 'Z').unwrap_or(z));
                let sideways = !x.is_nan() && ((nx - x).abs() > 1e-6 || (ny - y).abs() > 1e-6);
                if rapid && sideways && !z.is_nan() && line.matches(|ch| ch == 'X' || ch == 'Y').count() > 0 {
                    assert!(z >= safe - 1e-3 && nz >= safe - 1e-3, "{post}: rapid across at Z{z} in `{line}`");
                    if (nx - x).hypot(ny - y) > 20.0 {
                        crossings += 1;
                    }
                }
                (x, y, z) = (nx, ny, nz);
            }
            assert!(crossings >= 2, "{post}: the tool rapids from one operation to the next ({crossings})");
            // Right after the second pocket's name: up, across to its start, before any cutting.
            let after: Vec<&str> = g.lines().skip_while(|l| !l.contains("(Second pocket)")).skip(1).take(4).collect();
            assert!(after.iter().any(|l| l.contains('X') && l.contains('Y') && !l.contains("G1") && !l.contains("G01")), "{post}: {after:?}");
        }
    }

    #[test]
    fn drill_pattern_and_cut_order() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job"}"#)).unwrap();
        assert_eq!(job["post"], "Mach3");
        // Four holes in a pattern, and two pockets.
        let mut regions = vec![];
        for (x, y) in [(-30.0, -20.0), (30.0, -20.0), (30.0, 20.0), (-30.0, 20.0)] {
            regions.push(json!({"name": "Hole", "kind": {"Circle": {"d": 6.0}}, "cx": x, "cy": y, "angle": 0.0}));
        }
        for cx in [-25.0, 25.0] {
            regions.push(json!({"name": "Pocket", "kind": {"Polyline": {"closed": true}}, "cx": cx, "cy": 0.0, "angle": 0.0, "pts": [[-10.0, -8.0], [10.0, -8.0], [10.0, 8.0], [-10.0, 8.0]]}));
        }
        job["regions"] = json!(regions);
        let mut drill: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Drill", "job": job}).to_string())).unwrap();
        drill["regions"] = json!([0, 1, 2, 3]);
        let top = drill["top_z"].as_f64().unwrap();
        let safe = top + job["clearance"].as_f64().unwrap();
        let moves = |ans: &Value| -> Vec<[f64; 3]> { ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()]).collect() };
        let mut j = job.clone();
        j["ops"] = json!([drill]);
        let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j, "post": true}).to_string())).unwrap();
        // The path travels from hole to hole at the clearance height only.
        let m = moves(&ans);
        let mut crossings = 0;
        for w in m.windows(2).filter(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]) > 1.0) {
            assert!(w[0][2] >= safe - 1e-6 && w[1][2] >= safe - 1e-6, "moved between holes at Z {}", w[0][2]);
            crossings += 1;
        }
        assert_eq!(crossings, 3, "four holes: three moves between them");
        // The program says so too: clearance height first, then a cycle that returns to it (G98).
        let g = ans["gcode"].as_str().unwrap();
        let cycle = g.lines().position(|l| l.contains("G83") || l.contains("G81")).expect("a drill cycle");
        let lines: Vec<&str> = g.lines().collect();
        assert!(lines[cycle].starts_with("G98 "), "{}", lines[cycle]);
        assert!(lines[cycle - 1].starts_with("G00 Z") && (lines[cycle - 1][5..].parse::<f64>().unwrap() - safe / 25.4).abs() < 1e-3, "{}", lines[cycle - 1]);
        assert!(!g.contains("G99"));
        // Two pockets, two levels each.
        let mut pocket: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Pocket", "job": job}).to_string())).unwrap();
        assert_eq!(pocket["order"], "DepthFirst", "depth first is the default");
        pocket["regions"] = json!([4, 5]);
        pocket["depth"] = json!(4.0);
        pocket["step_down"] = json!(2.0);
        pocket["tool"] = json!(6);
        // The order the (pocket, level) pairs are cut in: 'L' left or 'R' right, then the level.
        let sequence = |order: &str| -> Vec<(char, i32)> {
            let mut p = pocket.clone();
            p["order"] = json!(order);
            let mut j = job.clone();
            j["ops"] = json!([p]);
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j}).to_string())).unwrap();
            assert_eq!(ans["paths"][0]["warnings"], json!([]));
            let mut seq: Vec<(char, i32)> = vec![];
            let m = moves(&ans);
            for w in m.windows(2) {
                // Travel between the pockets is at the clearance height.
                if (w[0][0] < 0.0) != (w[1][0] < 0.0) {
                    assert!(w[0][2] >= safe - 1e-6 && w[1][2] >= safe - 1e-6);
                }
            }
            for q in m.iter().filter(|q| q[2] < top - 1e-6) {
                let key = (if q[0] < 0.0 { 'L' } else { 'R' }, ((top - q[2]) / 2.0).round() as i32);
                if seq.last() != Some(&key) {
                    seq.push(key);
                }
            }
            seq
        };
        assert_eq!(sequence("LevelFirst"), [('L', 1), ('R', 1), ('L', 2), ('R', 2)]);
        assert_eq!(sequence("DepthFirst"), [('L', 1), ('L', 2), ('R', 1), ('R', 2)]);
        let f: Value = serde_json::from_str(&call(r#"{"cmd":"fields","kind":"Pocket"}"#)).unwrap();
        assert!(f.as_array().unwrap().iter().any(|x| x["field"] == "order"));
    }

    #[test]
    fn feature_order_entries_and_levels() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        // Five holes, picked in a jumbled order; two pockets; a slot shape.
        let spots = [(30.0, 20.0), (-30.0, -20.0), (0.0, 0.0), (30.0, -20.0), (-30.0, 20.0)];
        let mut regions: Vec<Value> = spots.iter().map(|(x, y)| json!({"name": "Hole", "kind": {"Circle": {"d": 12.0}}, "cx": x, "cy": y, "angle": 0.0})).collect();
        regions.push(json!({"name": "Pocket", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-20.0, -15.0], [20.0, -15.0], [20.0, 15.0], [-20.0, 15.0]]}));
        regions.push(json!({"name": "Slot", "kind": {"Slot": {"len": 40.0, "w": 6.0}}, "cx": 0.0, "cy": 0.0, "angle": 0.0}));
        job["regions"] = json!(regions);
        let part = json!({"verts": [[-50.0, -35.0, 10.0], [50.0, -35.0, 12.0], [50.0, 35.0, 20.0], [-50.0, 35.0, 15.0]], "tris": [[0, 1, 2], [0, 2, 3]]});
        let new_op = |kind: &str, regions: Value| -> Value {
            let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": kind, "job": job}).to_string())).unwrap();
            op["regions"] = regions;
            op
        };
        // (kind, x, y, z) of every move, and the warnings.
        let run = |op: &Value| -> (Vec<(u64, [f64; 3])>, Value) {
            let mut j = job.clone();
            j["ops"] = json!([op]);
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j, "mesh": part}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            let moves = ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| (m[0].as_u64().unwrap(), [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()])).collect();
            (moves, ans["paths"][0]["warnings"].clone())
        };
        // --- the order holes are drilled in.
        let mut drill = new_op("Drill", json!([0, 1, 2, 3, 4]));
        let top = drill["top_z"].as_f64().unwrap();
        let visited = |drill: &Value| -> Vec<usize> {
            let mut seen: Vec<usize> = vec![];
            for (_, p) in run(drill).0.iter().filter(|m| m.1[2] < top) {
                let k = spots.iter().position(|s| (s.0 - p[0]).hypot(s.1 - p[1]) < 1e-6).unwrap();
                if seen.last() != Some(&k) {
                    seen.push(k);
                }
            }
            seen
        };
        assert_eq!(drill["sort"], "AsPicked");
        let mut order = |sort: &str| -> Vec<usize> {
            drill["sort"] = json!(sort);
            visited(&drill)
        };
        assert_eq!(order("AsPicked"), [0, 1, 2, 3, 4]);
        assert_eq!(order("LeftToRight"), [1, 4, 2, 3, 0]);
        assert_eq!(order("RightToLeft"), [3, 0, 2, 1, 4]);
        assert_eq!(order("TopToBottom"), [4, 0, 2, 1, 3]);
        assert_eq!(order("BottomToTop"), [1, 3, 2, 4, 0]);
        assert_eq!(order("LowerLeft"), [1, 4, 2, 3, 0]);
        assert_eq!(order("UpperRight"), [0, 3, 2, 4, 1]);
        assert_eq!(order("LowerRight"), [3, 0, 2, 1, 4]);
        assert_eq!(order("UpperLeft"), [4, 1, 2, 0, 3]);
        assert_eq!(order("CenterOut")[0], 2);
        assert_eq!(order("OutsideIn")[4], 2);
        let travel = |seq: &[usize]| -> f64 { seq.windows(2).map(|w| (spots[w[0]].0 - spots[w[1]].0).hypot(spots[w[0]].1 - spots[w[1]].1)).sum() };
        let shortest = order("Shortest");
        assert_eq!(shortest[0], 1, "starts at the lower left");
        assert!(travel(&shortest) < travel(&[0, 1, 2, 3, 4]) && travel(&shortest) <= travel(&order("LeftToRight")) + 1e-9);

        // --- ways in: the lowest point a plunge ends at, the number of sloped cutting moves, and
        // the lowest point of the path. A plain plunge goes straight to the bottom level; with a
        // ramp or a helix the tool only ever plunges (through air) to the level above.
        let entry_stats = |op: &Value| -> (f64, usize, f64) {
            let (m, warn) = run(op);
            assert_eq!(warn, json!([]), "{}", op["kind"]);
            let mut plunge_low = f64::MAX;
            let mut sloped = 0;
            for w in m.windows(2) {
                let (a, b) = (w[0].1, w[1].1);
                if w[1].0 == 1 && b[2] < a[2] {
                    plunge_low = plunge_low.min(b[2]);
                }
                if w[1].0 == 2 && b[2] < a[2] - 1e-9 && (a[0] - b[0]).hypot(a[1] - b[1]) > 1e-6 {
                    sloped += 1;
                }
            }
            (plunge_low, sloped, m.iter().map(|q| q.1[2]).fold(f64::MAX, f64::min))
        };
        for kind in ["Pocket", "Slot", "HolePocket"] {
            let mut op = new_op(kind, match kind { "Pocket" => json!([5]), "Slot" => json!([6]), _ => json!([2]) });
            op["depth"] = json!(6.0);
            op["step_down"] = json!(3.0);
            op["tool"] = json!(3);
            assert_eq!(op["entry"], "Plunge");
            let (plunged, _, low) = entry_stats(&op);
            assert!((low - (top - 6.0)).abs() < 1e-6 && (plunged - low).abs() < 1e-6, "{kind} plunges to {plunged}");
            for entry in ["Ramp", "Spiral"] {
                op["entry"] = json!(entry);
                op["ramp_angle"] = json!(10.0);
                let (deep, sloped, low2) = entry_stats(&op);
                assert!(deep > low + 3.0 - 1e-6, "{kind} with {entry} still plunges to {deep}");
                assert!(sloped >= 2, "{kind} with {entry}: {sloped} sloped moves");
                assert!((low - low2).abs() < 1e-6);
                // The tool centre stays where the plain operation could go.
                let (m, _) = run(&op);
                let limit = match kind { "Pocket" => 17.0 + 0.4, "HolePocket" => 3.0 + 0.05, _ => 17.0 + 0.05 };
                for q in m.iter().filter(|q| q.1[2] < top - 1e-6) {
                    let out = match kind { "Pocket" => (q.1[0].abs() - limit).max(q.1[1].abs() - 12.4), "HolePocket" => q.1[0].hypot(q.1[1]) - limit, _ => (q.1[0].abs() - limit).max(q.1[1].abs() - 0.05) };
                    assert!(out <= 1e-6, "{kind} with {entry} left its area at {:?}", q.1);
                }
            }
        }
        // Roughing a part: the ramp and the helix take over from the plunges.
        let mut rough = new_op("HRough", json!([]));
        let step = rough["step_down"].as_f64().unwrap();
        let deep_plunges = |op: &Value| -> usize { run(op).0.windows(2).filter(|w| w[1].0 == 1 && w[0].1[2] - w[1].1[2] > step - 1e-6 && w[1].1[2] < top - step - 1e-6).count() };
        let before = deep_plunges(&rough);
        assert!(before > 0);
        for entry in ["Ramp", "Spiral"] {
            rough["entry"] = json!(entry);
            let (m, _) = run(&rough);
            assert!(m.windows(2).any(|w| w[1].0 == 2 && w[1].1[2] < w[0].1[2] - 1e-9), "{entry}: the tool comes down on a slope");
            assert!(m.iter().all(|q| q.1[0].is_finite() && q.1[2].is_finite()));
        }

        // --- level first or depth first on three holes pocketed in two levels.
        let mut holes = new_op("HolePocket", json!([1, 2, 3]));
        holes["depth"] = json!(4.0);
        holes["step_down"] = json!(2.0);
        holes["tool"] = json!(3);
        assert_eq!(holes["order"], "DepthFirst");
        let sequence = |op: &Value| -> Vec<(usize, i32)> {
            let mut seq: Vec<(usize, i32)> = vec![];
            // Cutting moves only: the tool also passes the upper level on its way down to the lower one.
            for q in run(op).0.iter().filter(|q| q.0 == 2 && q.1[2] < top - 1e-6) {
                let k = spots.iter().position(|s| (s.0 - q.1[0]).hypot(s.1 - q.1[1]) < 6.0).unwrap();
                let key = (k, ((top - q.1[2]) / 2.0).ceil() as i32);
                if seq.last() != Some(&key) {
                    seq.push(key);
                }
            }
            seq
        };
        assert_eq!(sequence(&holes), [(1, 1), (1, 2), (2, 1), (2, 2), (3, 1), (3, 2)]);
        holes["order"] = json!("LevelFirst");
        assert_eq!(sequence(&holes), [(1, 1), (2, 1), (3, 1), (1, 2), (2, 2), (3, 2)]);

        // --- a finishing pass over the part, worked down in depth levels.
        let mut finish = new_op("ParallelFinish", json!([]));
        assert_eq!(finish["multi_pass"], false);
        let (single, _) = run(&finish);
        finish["multi_pass"] = json!(true);
        finish["step_down"] = json!(4.0);
        let (multi, _) = run(&finish);
        let low = |m: &[(u64, [f64; 3])]| m.iter().map(|q| q.1[2]).fold(f64::MAX, f64::min);
        let cut = |m: &[(u64, [f64; 3])]| -> f64 { m.windows(2).filter(|w| w[1].0 == 2).map(|w| (w[0].1[0] - w[1].1[0]).hypot(w[0].1[1] - w[1].1[1])).sum() };
        assert!((low(&single) - low(&multi)).abs() < 1e-6, "the last level reaches the surface");
        assert!(cut(&multi) > cut(&single) * 1.5, "several levels: {} vs {}", cut(&multi), cut(&single));
        // The first level never goes more than one step below the top.
        let first_retract = multi.iter().skip(2).position(|q| q.0 == 3).unwrap();
        assert!(multi[..first_retract].iter().all(|q| q.1[2] >= top - 4.0 - 1e-6));
        let f: Value = serde_json::from_str(&call(r#"{"cmd":"fields","kind":"HRough"}"#)).unwrap();
        assert!(f.as_array().unwrap().iter().any(|x| x["field"] == "entry"));
        let f: Value = serde_json::from_str(&call(r#"{"cmd":"fields","kind":"Drill"}"#)).unwrap();
        assert!(f.as_array().unwrap().iter().any(|x| x["field"] == "sort"));
    }

    #[test]
    fn boundary_surface_stops_at_its_edge() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        // A block standing on a base plate: its top face is 20 high, the plate around it 5.
        let part = json!({
            "verts": [[-50.0, -35.0, 5.0], [50.0, -35.0, 5.0], [50.0, 35.0, 5.0], [-50.0, 35.0, 5.0], [-20.0, -15.0, 20.0], [20.0, -15.0, 20.0], [20.0, 15.0, 20.0], [-20.0, 15.0, 20.0]],
            "tris": [[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]]
        });
        let face = json!({"verts": [[-20.0, -15.0, 20.0], [20.0, -15.0, 20.0], [20.0, 15.0, 20.0], [-20.0, 15.0, 20.0]], "tris": [[0, 1, 2], [0, 2, 3]]});
        let op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "ParallelFinish", "job": job}).to_string())).unwrap();
        let safe = op["top_z"].as_f64().unwrap() + job["clearance"].as_f64().unwrap();
        job["ops"] = json!([op]);
        let cuts = |req: Value| -> Vec<[f64; 3]> {
            let ans: Value = serde_json::from_str(&call(&req.to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()]).filter(|m| m[2] < safe - 1e-6).collect()
        };
        // Without a boundary the pass goes over the block, down its walls and across the plate.
        let all = cuts(json!({"cmd": "generate", "job": job, "mesh": part}));
        assert!(all.iter().any(|m| m[2] < 6.0));
        // With the top face as the boundary it stays on the face, at the face's height.
        let on_face = cuts(json!({"cmd": "generate", "job": job, "mesh": part, "drive_meshes": [{"op": 0, "mesh": face}]}));
        assert!(on_face.len() > 20);
        for m in &on_face {
            assert!(m[0].abs() <= 20.0 + 0.6 && m[1].abs() <= 15.0 + 0.6, "past the edge of the face at {m:?}");
            assert!(m[2] > 20.0 - 0.05, "down the wall at {m:?}");
        }
        // And it still reaches the edges of the face.
        assert!(on_face.iter().any(|m| m[0] > 19.0) && on_face.iter().any(|m| m[0] < -19.0) && on_face.iter().any(|m| m[1] > 14.0));
    }

    #[test]
    fn holes_in_a_boundary_surface_are_spanned() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        // A plate 20 high with a square hole (10 x 10) through its top face, 5 deep.
        let ring = |z: f64| json!([[-30.0, -20.0, z], [30.0, -20.0, z], [30.0, 20.0, z], [-30.0, 20.0, z], [-5.0, -5.0, z], [5.0, -5.0, z], [5.0, 5.0, z], [-5.0, 5.0, z]]);
        let frame = json!([[0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]]);
        let face = json!({"verts": ring(20.0), "tris": frame});
        let part_with = |floor: f64| {
            let mut verts = ring(20.0).as_array().unwrap().clone();
            verts.extend(json!([[-5.0, -5.0, floor], [5.0, -5.0, floor], [5.0, 5.0, floor], [-5.0, 5.0, floor]]).as_array().unwrap().clone());
            let mut tris = frame.as_array().unwrap().clone();
            tris.extend([json!([8, 9, 10]), json!([8, 10, 11])]);
            json!({"verts": verts, "tris": tris})
        };
        let finish: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "ParallelFinish", "job": job}).to_string())).unwrap();
        let mut facing: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Facing", "job": job}).to_string())).unwrap();
        facing["top_z"] = json!(21.0);
        facing["depth"] = json!(1.0);
        let safe = finish["top_z"].as_f64().unwrap().max(job["stock"]["min"][2].as_f64().unwrap() + job["stock"]["size"][2].as_f64().unwrap()) + job["clearance"].as_f64().unwrap();
        job["ops"] = json!([finish, facing]);
        let run = |part: Value| -> Vec<Vec<(u64, [f64; 3])>> {
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "mesh": part, "drive_meshes": [{"op": 0, "mesh": face}, {"op": 1, "mesh": face}]}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            (0..2).map(|k| ans["paths"][k]["moves"].as_array().unwrap().iter().map(|m| (m[0].as_u64().unwrap(), [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()])).collect()).collect()
        };
        let over_hole = |p: [f64; 3]| p[0].abs() < 4.0 && p[1].abs() < 4.0;
        for (k, m) in run(part_with(15.0)).iter().enumerate() {
            let spans: Vec<_> = m.windows(2).filter(|w| w[1].0 == 4).collect();
            assert!(spans.len() >= 2, "op {k}: the hole is spanned ({} spans)", spans.len());
            for w in &spans {
                let (a, b) = (w[0].1, w[1].1);
                assert!(a[0].abs() < 5.7 && a[1].abs() < 5.7 && b[0].abs() < 5.7 && b[1].abs() < 5.7, "op {k}: a span from edge to edge of the hole, not {a:?} to {b:?}");
                assert!((a[2] - b[2]).abs() < 0.05 && a[2] > 19.95 && a[2] < 21.01, "op {k}: a level span at the height of the pass, not {a:?} to {b:?}");
            }
            assert!(spans.iter().any(|w| (w[0].1[0] - w[1].1[0]).hypot(w[0].1[1] - w[1].1[1]) > 8.0), "op {k}: right across the hole");
            for (_, p) in m {
                assert!(!(over_hole(*p) && p[2] > 20.5), "op {k}: lifted over the hole at {p:?}");
                assert!(p[2] > 19.95, "op {k}: down the hole at {p:?}");
            }
        }
        // Something standing in the hole, higher than the face: the finishing pass (made against the
        // part) goes over it, the facing pass (which knows nothing of it) lifts instead of spanning.
        let m = run(part_with(24.0));
        assert!(!m[0].iter().any(|(_, p)| over_hole(*p) && p[2] < 23.9), "finishing does not cut into what stands in the hole");
        assert!(m[0].windows(2).any(|w| w[1].0 == 4 && w[0].1[2] > 23.9 && w[1].1[2] > 23.9 && (w[0].1[0] - w[1].1[0]).hypot(w[0].1[1] - w[1].1[1]) > 8.0), "finishing rides over what stands in the hole");
        assert!(!m[1].iter().any(|(_, p)| over_hole(*p) && p[2] < safe - 1e-6), "facing does not span a hole with something in it");
        assert!(m[1].iter().any(|(k, _)| *k == 2));
    }

    #[test]
    fn pocket_depth_from_the_model() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        job["stock"] = json!({"min": [-40.0, -30.0, 0.0], "size": [80.0, 60.0, 25.0]});
        job["regions"] = json!([{"name": "Pocket", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-30.0, -20.0], [30.0, -20.0], [30.0, 20.0], [-30.0, 20.0]]}]);
        for kind in ["Pocket", "SpiralPocket"] {
            let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": kind, "job": job}).to_string())).unwrap();
            op["regions"] = json!([0]);
            op["top_z"] = json!(25.0);
            op["depth"] = json!(1.0);
            op["step_down"] = json!(3.0);
            op["use_model"] = json!(true);
            let dia = job["tools"][op["tool"].as_u64().unwrap() as usize]["dia"].as_f64().unwrap();
            // A block 25 high with a pocket whose floor is 20 high on the left and 14 on the right,
            // and a square hole right through the left floor.
            let e = dia * 1.2;
            let ring = |x0: f64, y0: f64, x1: f64, y1: f64, a0: f64, b0: f64, a1: f64, b1: f64, z: f64| -> (Vec<Value>, Vec<[usize; 3]>) {
                (vec![json!([x0, y0, z]), json!([x1, y0, z]), json!([x1, y1, z]), json!([x0, y1, z]), json!([a0, b0, z]), json!([a1, b0, z]), json!([a1, b1, z]), json!([a0, b1, z])],
                 vec![[0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]])
            };
            let mut verts: Vec<Value> = vec![];
            let mut tris: Vec<Value> = vec![];
            let mut put = |(v, t): (Vec<Value>, Vec<[usize; 3]>)| {
                let o = verts.len();
                verts.extend(v);
                tris.extend(t.iter().map(|t| json!([t[0] + o, t[1] + o, t[2] + o])));
            };
            put(ring(-40.0, -30.0, 40.0, 30.0, -30.0, -20.0, 30.0, 20.0, 25.0));
            put(ring(-30.0, -20.0, 0.0, 20.0, -15.0 - e, -e, -15.0 + e, e, 20.0));
            put((vec![json!([0.0, -20.0, 14.0]), json!([30.0, -20.0, 14.0]), json!([30.0, 20.0, 14.0]), json!([0.0, 20.0, 14.0])], vec![[0, 1, 2], [0, 2, 3]]));
            let part = json!({"verts": verts, "tris": tris});
            // The depth setting gives way to the checkbox.
            let f: Value = serde_json::from_str(&call(&json!({"cmd": "fields", "kind": kind, "op": op}).to_string())).unwrap();
            let names: Vec<&str> = f.as_array().unwrap().iter().map(|x| x["field"].as_str().unwrap()).collect();
            assert!(names.contains(&"use_model") && names.contains(&"span_holes") && !names.contains(&"depth"), "{names:?}");
            let run = |span: bool| -> Vec<(u64, [f64; 3])> {
                let mut op = op.clone();
                op["span_holes"] = json!(span);
                let mut job = job.clone();
                job["ops"] = json!([op]);
                let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "mesh": part}).to_string())).unwrap();
                assert!(ans.get("error").is_none(), "{ans}");
                assert_eq!(ans["paths"][0]["warnings"], json!([]));
                ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| (m[0].as_u64().unwrap(), [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()])).collect()
            };
            let r = dia * 0.5;
            let low = |m: &[(u64, [f64; 3])], f: &dyn Fn([f64; 3]) -> bool| m.iter().filter(|(k, p)| *k != 0 && *k != 3 && f(*p)).map(|(_, p)| p[2]).fold(f64::INFINITY, f64::min);
            let in_hole = |p: [f64; 3]| (p[0] + 15.0).abs() < e - r - 0.6 && p[1].abs() < e - r - 0.6;
            let m = run(true);
            let left = low(&m, &|p| p[0] < -r - 1.0);
            let right = low(&m, &|p| p[0] > r + 1.0);
            assert!((left - 20.0).abs() < 0.05, "{kind}: the left floor is 20 high, cut to {left}");
            // At the step between the floors the tool never goes below the higher floor while any
            // of it is still over that floor, anywhere along a move.
            let mut gouge: f64 = 0.0;
            for w in m.windows(2).filter(|w| w[1].0 != 0 && w[1].0 != 3) {
                for k in 0..=20 {
                    let t = k as f64 / 20.0;
                    let q = [w[0].1[0] + (w[1].1[0] - w[0].1[0]) * t, w[0].1[2] + (w[1].1[2] - w[0].1[2]) * t];
                    if q[0] < r - 1e-6 {
                        gouge = gouge.max(20.0 - q[1]);
                    }
                }
            }
            assert!(gouge < 0.01, "{kind}: the higher floor is cut into by {gouge} at the step");
            assert!((right - 14.0).abs() < 0.05, "{kind}: the right floor is 14 high, cut to {right}");
            assert!(m.iter().any(|(k, _)| *k == 4), "{kind}: the hole is spanned");
            let lifts = m.iter().filter(|(k, _)| *k == 3).count();
            assert!(lifts <= 4, "{kind}: {lifts} lifts");
            // Without spanning the tool goes down the hole (to the bottom of the stock).
            let m = run(false);
            assert!(low(&m, &in_hole) < 1.0, "{kind}: down the hole when holes are not spanned: {}", low(&m, &in_hole));
            assert!(!m.iter().any(|(k, _)| *k == 4));
            assert!((low(&m, &|p| p[0] > r + 1.0) - 14.0).abs() < 0.05);
        }
    }

    /// Run a job through a finer stock model than the engine plans with and check that no move
    /// through the air removes any material: the tool never rapids into stock that is still there.
    fn assert_rapids_cut_nothing(job: &Value, extra: Value) {
        let mut req = json!({"cmd": "generate", "job": job});
        if let Some(m) = extra.as_object() {
            for (k, v) in m {
                req[k] = v.clone();
            }
        }
        let job: Job = serde_json::from_value(job.clone()).unwrap();
        let paths = compute(&job, &req);
        let mut stock = ZMap::with_quality(&job, Quality::Medium);
        let mut crossings = 0;
        for (i, tp) in &paths {
            let tool = &job.tools[job.ops[*i].tool];
            for w in tp.moves.windows(2) {
                if matches!(w[1].kind, toolpath::MoveKind::Cut | toolpath::MoveKind::Plunge) {
                    stock.sweep(tool, w[0].p, w[1].p);
                    continue;
                }
                let before = stock.z.clone();
                stock.sweep(tool, w[0].p, w[1].p);
                let worst = before.iter().zip(&stock.z).map(|(a, b)| a - b).fold(0.0f32, f32::max);
                assert!(worst <= 0.02, "operation {i}: the move from {:?} to {:?} goes {worst} into the stock", w[0].p, w[1].p);
                crossings += 1;
            }
        }
        assert!(crossings > 0);
    }

    #[test]
    fn travels_low_over_machined_areas() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        assert_eq!(job["stock_aware"], true);
        // A 60 x 40 pocket, 10 deep; then holes drilled in its floor and one outside it.
        let spots = [(-20.0, -10.0), (20.0, 10.0), (20.0, -10.0), (45.0, 30.0)];
        let mut regions = vec![json!({"name": "Pocket", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-30.0, -20.0], [30.0, -20.0], [30.0, 20.0], [-30.0, 20.0]]})];
        regions.extend(spots.iter().map(|(x, y)| json!({"name": "Hole", "kind": {"Circle": {"d": 6.0}}, "cx": x, "cy": y, "angle": 0.0})));
        job["regions"] = json!(regions);
        let mut pocket: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Pocket", "job": job}).to_string())).unwrap();
        pocket["regions"] = json!([0]);
        pocket["depth"] = json!(10.0);
        pocket["step_down"] = json!(5.0);
        let top = pocket["top_z"].as_f64().unwrap();
        let clearance = job["clearance"].as_f64().unwrap();
        let (safe, floor) = (top + clearance, top - 10.0);
        let mut drill: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Drill", "job": job}).to_string())).unwrap();
        drill["regions"] = json!([1, 2, 3, 4]);
        drill["top_z"] = json!(floor);
        drill["depth"] = json!(4.0);
        job["ops"] = json!([pocket, drill]);
        // Sideways moves through the air of an operation, sampled every half millimetre: (x, y, z).
        let crossings = |job: &Value, op: usize| -> Vec<[f64; 3]> {
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "post": true}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            assert!(ans["gcode"].as_str().unwrap().contains("M30"));
            let m: Vec<(u64, [f64; 3])> = ans["paths"][op]["moves"].as_array().unwrap().iter().map(|m| (m[0].as_u64().unwrap(), [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()])).collect();
            assert!((m[0].1[2] - safe).abs() < 1e-6 && (m[m.len() - 1].1[2] - safe).abs() < 1e-6, "an operation starts and ends at the full clearance height");
            let mut pts = vec![];
            for w in m.windows(2).filter(|w| w[1].0 == 0 || w[1].0 == 3) {
                let (a, b) = (w[0].1, w[1].1);
                let n = ((a[0] - b[0]).hypot(a[1] - b[1]) * 2.0).ceil() as usize;
                pts.extend((0..=n).filter(|_| n > 0).map(|k| k as f64 / n as f64).map(|t| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]));
            }
            pts
        };
        // Off: every crossing is at the full height.
        job["stock_aware"] = json!(false);
        let high = crossings(&job, 1);
        assert!(!high.is_empty() && high.iter().all(|p| (p[2] - safe).abs() < 1e-6));
        // On: over the pocket floor the drill travels the clearance above the floor...
        job["stock_aware"] = json!(true);
        let low = crossings(&job, 1);
        let lowest = low.iter().map(|p| p[2]).fold(f64::MAX, f64::min);
        assert!((lowest - (floor + clearance)).abs() < 1e-6, "{lowest} vs {}", floor + clearance);
        // ...and never less than the clearance above whatever is under the tool (3 mm radius): the
        // floor inside the pocket, the full stock anywhere the tool overlaps what was not cut.
        for p in &low {
            let inside = p[0].abs() < 30.0 - 3.0 && p[1].abs() < 20.0 - 3.0;
            let need = if inside { floor } else { top } + clearance;
            assert!(p[2] >= need - 1e-6, "too low at {p:?}: needs {need}");
        }
        assert!(low.iter().any(|p| (p[2] - safe).abs() < 1e-6 && p[0] > 30.0), "the way to the hole outside the pocket is at the full height");
        // The pocket itself stays down from its first level to its second: no travel through the air.
        let own = crossings(&job, 0);
        assert!(own.is_empty(), "the pocket lifts between its levels: {own:?}");
        // Whatever the heights are, no move through the air touches stock that is still there.
        assert_rapids_cut_nothing(&job, json!(null));
        // The same with two pockets cut level first (the tool hops between them at every level),
        // a profile round one of them and the drilled holes.
        let mut busy = job.clone();
        busy["regions"].as_array_mut().unwrap().push(json!({"name": "Small", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 31.0, "angle": 0.0, "pts": [[-12.0, -5.0], [12.0, -5.0], [12.0, 5.0], [-12.0, 5.0]]}));
        let mut two = busy["ops"][0].clone();
        two["regions"] = json!([0, 5]);
        two["order"] = json!("LevelFirst");
        two["step_down"] = json!(2.5);
        let mut around: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Profile", "job": busy}).to_string())).unwrap();
        around["regions"] = json!([5]);
        around["side"] = json!("Inside");
        around["depth"] = json!(12.0);
        around["step_down"] = json!(3.0);
        busy["ops"] = json!([two, around, busy["ops"][1]]);
        assert_rapids_cut_nothing(&busy, json!(null));
        // An operation that passes over something already deeper than its own lowest cut goes
        // straight across: a shallow engraving of two lines, with the 10 mm pocket between them.
        let mut over = job.clone();
        for x in [-40.0, 40.0] {
            over["regions"].as_array_mut().unwrap().push(json!({"name": "Line", "kind": {"Polyline": {"closed": false}}, "cx": x, "cy": 0.0, "angle": 0.0, "pts": [[0.0, -10.0], [0.0, 10.0]]}));
        }
        let mut engrave: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Engrave", "job": over}).to_string())).unwrap();
        engrave["regions"] = json!([5, 6]);
        engrave["depth"] = json!(1.0);
        engrave["step_down"] = json!(1.0);
        // First a wide slot right across the stock, 6 mm deep, so the way between the lines is open.
        over["regions"].as_array_mut().unwrap().push(json!({"name": "Channel", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-60.0, -16.0], [60.0, -16.0], [60.0, 16.0], [-60.0, 16.0]]}));
        let mut channel = over["ops"][0].clone();
        channel["regions"] = json!([7]);
        channel["depth"] = json!(6.0);
        channel["step_down"] = json!(6.0);
        over["ops"] = json!([channel, engrave]);
        let hop = crossings(&over, 1);
        let across: Vec<&[f64; 3]> = hop.iter().filter(|p| p[0].abs() < 30.0).collect();
        assert!(!across.is_empty() && across.iter().all(|p| (p[2] - (top - 1.0)).abs() < 1e-6), "crosses the channel at its own depth: {:?}", across.first());
        assert_rapids_cut_nothing(&over, json!(null));
        // A part surface under the stock is never crossed lower than its clearance either.
        let hump = json!({"verts": [[-5.0, -25.0, top - 2.0], [5.0, -25.0, top - 2.0], [5.0, 25.0, top - 2.0], [-5.0, 25.0, top - 2.0]], "tris": [[0, 1, 2], [0, 2, 3]]});
        assert_rapids_cut_nothing(&job, json!({"mesh": hump}));
        let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": job, "mesh": hump}).to_string())).unwrap();
        for w in ans["paths"][1]["moves"].as_array().unwrap().windows(2) {
            let (a, b) = (&w[0], &w[1]);
            if b[0] == 0 && (a[1].as_f64().unwrap() < 0.0) != (b[1].as_f64().unwrap() < 0.0) {
                assert!(b[3].as_f64().unwrap() >= top - 2.0 + clearance - 1e-6, "crossed the part at {}", b[3]);
            }
        }
    }

    #[test]
    fn avoid_areas() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        // A closed curve to avoid, and an open one.
        job["regions"] = json!([
            {"name": "Keep out", "kind": {"Circle": {"d": 20.0}}, "cx": 0.0, "cy": 0.0, "angle": 0.0},
            {"name": "Line", "kind": {"Polyline": {"closed": false}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[30.0, -20.0], [30.0, 20.0]]}
        ]);
        let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Facing", "job": job}).to_string())).unwrap();
        assert_eq!(op["avoid_xy"], json!(6.0));
        assert_eq!(op["avoid_z"], json!(25.0));
        let inch: Value = serde_json::from_str(&call(r#"{"cmd":"new_job"}"#)).unwrap();
        let inch_op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Facing", "job": inch}).to_string())).unwrap();
        assert_eq!(inch_op["avoid_xy"], json!(6.35));
        assert_eq!(inch_op["avoid_z"], json!(25.4));
        let tool_r = job["tools"][op["tool"].as_u64().unwrap() as usize]["dia"].as_f64().unwrap() / 2.0;
        let top = op["top_z"].as_f64().unwrap();
        let safe = top + job["clearance"].as_f64().unwrap();
        let run = |op: &Value, extra: Value| -> (Vec<[f64; 3]>, Value) {
            let mut j = job.clone();
            j["ops"] = json!([op]);
            let mut req = json!({"cmd": "generate", "job": j, "post": true});
            if let Some(m) = extra.as_object() {
                for (k, v) in m {
                    req[k] = v.clone();
                }
            }
            let ans: Value = serde_json::from_str(&call(&req.to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            let pts: Vec<[f64; 3]> = ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()]).collect();
            // A point every millimetre along the path, so long straight moves are checked all the way.
            let mut dense = vec![pts[0]];
            for w in pts.windows(2) {
                let n = ((w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]).ceil() as usize).max(1);
                dense.extend((1..=n).map(|k| {
                    let t = k as f64 / n as f64;
                    [w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t, w[0][2] + (w[1][2] - w[0][2]) * t]
                }));
            }
            (dense, ans)
        };
        let (free, _) = run(&op, json!(null));
        assert!(free.iter().any(|m| m[2] < top && m[0].hypot(m[1]) < 5.0), "facing normally cuts over the middle");
        // Curves: the tool edge stays 6 mm away, at every depth below the clearance height.
        op["avoid"] = json!([0, 1]);
        let (moves, _) = run(&op, json!(null));
        let reach = tool_r + 6.0;
        let mut cut_elsewhere = false;
        for m in moves.iter().filter(|m| m[2] < safe - 1e-6) {
            assert!(m[0].hypot(m[1]) > 10.0 + reach - 1.0, "inside the avoided circle at {m:?}");
            assert!(!((m[0] - 30.0).abs() < reach - 1.0 && m[1].abs() < 20.0), "too close to the avoided line at {m:?}");
            cut_elsewhere = true;
        }
        assert!(cut_elsewhere);
        // The Z clearance is measured from the top of the stock, and zero is obeyed: the tool
        // crosses the avoided circle right at the top of the stock, not up at the clearance height.
        op["avoid_z"] = json!(0.0);
        let (moves, _) = run(&op, json!(null));
        let inside: Vec<&[f64; 3]> = moves.iter().filter(|m| m[0].hypot(m[1]) < 10.0 + reach - 1.0).collect();
        assert!(!inside.is_empty(), "the tool still crosses the avoided circle");
        for m in &inside {
            assert!((m[2] - top).abs() < 1e-6 || m[2] >= safe - 1e-6, "over the avoided circle at {m:?}, not at the stock top {top}");
        }
        assert!(inside.iter().any(|m| (m[2] - top).abs() < 1e-6), "it crosses at the stock top");
        assert!((moves.iter().map(|m| m[2]).fold(f64::MIN, f64::max) - safe).abs() < 1e-6, "the clearance height is not raised");
        op["avoid_z"] = json!(2.0);
        let (moves, _) = run(&op, json!(null));
        assert!(moves.iter().filter(|m| m[0].hypot(m[1]) < 10.0 + reach - 1.0).all(|m| m[2] >= top + 2.0 - 1e-6));
        assert!(moves.iter().any(|m| m[0].hypot(m[1]) < 10.0 && (m[2] - top - 2.0).abs() < 1e-6), "it crosses 2 above the stock top");
        op["avoid_z"] = json!(25.0);
        // An object (a 20 mm block standing 10 mm above the stock): nothing within 6 mm of it
        // sideways below its top + 25 mm, and the moves between cuts go over it.
        op["avoid"] = json!([]);
        let z = top + 10.0;
        let block = json!({"verts": [[-40.0, -30.0, z], [-20.0, -30.0, z], [-20.0, -10.0, z], [-40.0, -10.0, z]], "tris": [[0, 1, 2], [0, 2, 3]]});
        let (moves, ans) = run(&op, json!({"avoid_meshes": [{"op": 0, "mesh": block}]}));
        let over = |m: &[f64; 3]| m[0] > -40.0 - reach + 1.0 && m[0] < -20.0 + reach - 1.0 && m[1] > -30.0 - reach + 1.0 && m[1] < -10.0 + reach - 1.0;
        assert!(moves.iter().any(over), "the tool still passes over the block");
        for m in moves.iter().filter(|m| over(m)) {
            assert!(m[2] >= z + 25.0 - 1e-6, "too low over the avoided block at {m:?}");
        }
        assert!((moves.iter().map(|m| m[2]).fold(f64::MIN, f64::max) - (z + 25.0)).abs() < 1e-6, "the clearance height is raised to clear the block");
        assert!(moves.iter().any(|m| m[2] < top), "the rest is still machined");
        assert!(ans["gcode"].as_str().unwrap().contains("M30"));
        // A drilled hole inside an avoided area is left out.
        job["regions"].as_array_mut().unwrap().push(json!({"name": "Hole", "kind": {"Circle": {"d": 6.0}}, "cx": 2.0, "cy": 0.0, "angle": 0.0}));
        let mut drill: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Drill", "job": job}).to_string())).unwrap();
        drill["regions"] = json!([2]);
        drill["avoid"] = json!([0]);
        let mut j = job.clone();
        j["ops"] = json!([drill]);
        let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j}).to_string())).unwrap();
        assert!(ans["paths"][0]["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("Nothing to cut")), "{}", ans["paths"][0]["warnings"]);
    }

    #[test]
    fn profile_tabs() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        // A 100 x 60 rectangle and a circle, 10 mm deep, 6 mm tool on the outside.
        job["regions"] = json!([
            {"name": "Plate", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0, "pts": [[-50.0, -30.0], [50.0, -30.0], [50.0, 30.0], [-50.0, 30.0]]},
            {"name": "Disc", "kind": {"Circle": {"d": 40.0}}, "cx": 0.0, "cy": 0.0, "angle": 0.0}
        ]);
        let mut op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Profile", "job": job}).to_string())).unwrap();
        assert_eq!(op["tab_shape"], "None");
        op["regions"] = json!([0]);
        op["depth"] = json!(10.0);
        op["step_down"] = json!(5.0);
        op["tab_width"] = json!(8.0);
        op["tab_height"] = json!(2.0);
        let top = op["top_z"].as_f64().unwrap();
        let (bottom, tab_z) = (top - 10.0, top - 8.0);
        // Moves of the path, and how many separate stretches are held up at the tab height.
        let run = |job: &Value, op: &Value| -> (Vec<[f64; 3]>, usize, Value) {
            let mut j = job.clone();
            j["ops"] = json!([op]);
            let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": j}).to_string())).unwrap();
            assert!(ans.get("error").is_none(), "{ans}");
            let moves: Vec<[f64; 3]> = ans["paths"][0]["moves"].as_array().unwrap().iter().map(|m| [m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap()]).collect();
            let mut tabs = 0;
            let mut up = false;
            for w in moves.windows(2) {
                let raised = (w[0][2] - tab_z).abs() < 1e-6 && (w[1][2] - tab_z).abs() < 1e-6 && (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]) > 1e-6;
                if raised && !up {
                    tabs += 1;
                }
                up = raised;
            }
            (moves, tabs, ans["paths"][0]["warnings"].clone())
        };
        let (plain, none, _) = run(&job, &op);
        assert_eq!(none, 0);
        assert!(plain.iter().any(|m| (m[2] - bottom).abs() < 1e-6));
        // By count: four rectangular tabs, each held up for the tab width plus the tool diameter.
        op["tab_shape"] = json!("Rectangular");
        op["tab_placement"] = json!("Count");
        op["tab_count"] = json!(4);
        let (moves, tabs, warn) = run(&job, &op);
        assert_eq!(tabs, 4, "{warn}");
        let raised: f64 = moves.windows(2).filter(|w| (w[0][2] - tab_z).abs() < 1e-6 && (w[1][2] - tab_z).abs() < 1e-6).map(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1])).sum();
        assert!((raised - 4.0 * (8.0 + 6.0)).abs() < 0.5, "{raised}");
        assert!(moves.iter().all(|m| m[2] > bottom - 1e-6));
        // The first level (5 mm deep) is above the tabs and is cut all the way round.
        assert!(moves.iter().any(|m| (m[2] - (top - 5.0)).abs() < 1e-6));
        // By spacing: the offset outline is about 350 mm round, so 50 mm apart makes 7.
        op["tab_placement"] = json!("Spacing");
        op["tab_spacing"] = json!(50.0);
        assert_eq!(run(&job, &op).1, 7);
        // Only straight edges over 80 mm (the two long sides), one to two tabs on each.
        op["tab_straight_only"] = json!(true);
        op["tab_min_straight"] = json!(80.0);
        op["tab_edge_min"] = json!(1);
        op["tab_edge_max"] = json!(2);
        let (moves, tabs, _) = run(&job, &op);
        assert_eq!(tabs, 4);
        for w in moves.windows(2) {
            if (w[0][2] - tab_z).abs() < 1e-6 && (w[1][2] - tab_z).abs() < 1e-6 {
                assert!(w[0][1].abs() > 30.0 && w[0][0].abs() < 50.0, "a tab is off the long sides at {:?}", w[0]);
            }
        }
        op["tab_edge_max"] = json!(1);
        assert_eq!(run(&job, &op).1, 2);
        // A circle has no straight edge: no tabs, and a warning says so.
        op["regions"] = json!([1]);
        let (_, tabs, warn) = run(&job, &op);
        assert_eq!(tabs, 0);
        assert!(warn[0].as_str().unwrap().contains("No tabs fit"), "{warn}");
        // Triangular tabs ramp up to a point at the tab height instead of travelling along it.
        op["tab_straight_only"] = json!(false);
        op["tab_shape"] = json!("Triangular");
        op["tab_placement"] = json!("Count");
        op["tab_count"] = json!(3);
        let (moves, flat, _) = run(&job, &op);
        assert_eq!(flat, 0);
        let peaks = moves.windows(3).filter(|w| (w[1][2] - tab_z).abs() < 1e-6 && w[0][2] < tab_z - 1e-6 && w[2][2] < tab_z - 1e-6).count();
        assert_eq!(peaks, 3);
        // The settings list follows the chosen method.
        let names = |op: &Value| -> Vec<String> {
            let f: Value = serde_json::from_str(&call(&json!({"cmd": "fields", "kind": "Profile", "op": op}).to_string())).unwrap();
            f.as_array().unwrap().iter().map(|x| x["field"].as_str().unwrap().to_string()).filter(|n| n.starts_with("tab_")).collect()
        };
        assert_eq!(names(&op), ["tab_shape", "tab_placement", "tab_count", "tab_width", "tab_height", "tab_straight_only"]);
        op["tab_shape"] = json!("None");
        assert_eq!(names(&op), ["tab_shape"]);
    }

    #[test]
    fn imperial_setup() {
        let cat: Value = serde_json::from_str(&call(r#"{"cmd":"catalog"}"#)).unwrap();
        let names: Vec<&str> = cat["library_inch"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"1/4\" End Mill") && names.contains(&"1\" Ballnose") && names.contains(&"17/64\" Drill") && names.contains(&"1/2\" R 1/8\""), "{names:?}");
        // A new inch job starts with inch tools.
        let inch: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Inch"}"#)).unwrap();
        assert_eq!(inch["units"], "Inch");
        assert_eq!(inch["tools"][0]["name"], "3/8\" End Mill");
        assert!((inch["tools"][0]["dia"].as_f64().unwrap() - 9.525).abs() < 1e-9);
        assert!((inch["clearance"].as_f64().unwrap() - 6.35).abs() < 1e-9);
        // Switching a metric job: library tools are exchanged, custom tools and geometry are kept.
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        job["tools"][1]["dia"] = json!(6.3);
        job["tools"][3]["name"] = json!("My finisher");
        let op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Pocket", "job": job}).to_string())).unwrap();
        let mm_feed = op["feed"].as_f64().unwrap();
        job["ops"] = json!([op]);
        let sw: Value = serde_json::from_str(&call(&json!({"cmd": "set_units", "job": job, "units": "Inch"}).to_string())).unwrap();
        assert!(sw.get("error").is_none(), "{sw}");
        assert_eq!(sw["tools"][0]["name"], "3/8\" End Mill");
        assert_eq!(sw["tools"][1]["dia"], json!(6.3), "a custom size is kept");
        assert_eq!(sw["tools"][3]["name"], "My finisher");
        assert!((sw["tools"][3]["dia"].as_f64().unwrap() - 6.35).abs() < 1e-9);
        assert_eq!(sw["tools"][4]["name"], "1/2\" 90° V-Bit");
        assert_eq!(sw["stock"], job["stock"]);
        assert!(sw["ops"][0]["feed"].as_f64().unwrap() > mm_feed, "a smaller tool turns faster");
        // New operations in an inch job start from clean inch values, and the program is in inches.
        let op: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Pocket", "job": sw}).to_string())).unwrap();
        let step = op["step_down"].as_f64().unwrap() / 25.4;
        assert!((step / 0.005 - (step / 0.005).round()).abs() < 1e-6, "{step}");
        let mut sw = sw;
        sw["post"] = json!("Grbl");
        sw["ops"] = json!([serde_json::from_str::<Value>(&call(&json!({"cmd": "default_op", "kind": "Facing", "job": sw}).to_string())).unwrap()]);
        let ans: Value = serde_json::from_str(&call(&json!({"cmd": "generate", "job": sw, "post": true}).to_string())).unwrap();
        assert!(ans["gcode"].as_str().unwrap().contains("G20"), "{ans}");
        // And back again.
        let back: Value = serde_json::from_str(&call(&json!({"cmd": "set_units", "job": sw, "units": "Mm"}).to_string())).unwrap();
        assert_eq!(back["tools"][0]["name"], "10mm End Mill");
        assert_eq!(back["clearance"], json!(5.0));
    }

    #[test]
    fn limits_and_mach3() {
        let mut job: Value = serde_json::from_str(&call(r#"{"cmd":"new_job","units":"Mm"}"#)).unwrap();
        job["post"] = json!("Mach3");
        job["regions"] = json!([
            {"name": "Window", "kind": {"Polyline": {"closed": true}}, "cx": 0.0, "cy": 0.0, "angle": 0.0,
             "pts": [[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]]},
            {"name": "Hole A", "kind": {"Circle": {"d": 6.0}}, "cx": 0.0, "cy": 0.0, "angle": 0.0},
            {"name": "Hole B", "kind": {"Circle": {"d": 6.0}}, "cx": 30.0, "cy": 20.0, "angle": 0.0}
        ]);
        let mut finish: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "ParallelFinish", "job": job}).to_string())).unwrap();
        finish["containment"] = json!([0]);
        let mut facing: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Facing", "job": job}).to_string())).unwrap();
        facing["containment"] = json!([]);
        let mut drill: Value = serde_json::from_str(&call(&json!({"cmd": "default_op", "kind": "Drill", "job": job}).to_string())).unwrap();
        drill["regions"] = json!([1, 2]);
        drill["containment"] = json!([0]);
        job["ops"] = json!([finish, facing, drill]);
        let part = json!({"verts": [[-50.0, -35.0, 10.0], [50.0, -35.0, 12.0], [50.0, 35.0, 20.0], [-50.0, 35.0, 15.0]], "tris": [[0, 1, 2], [0, 2, 3]]});
        // Facing limited to a small face patch in one corner.
        let patch = json!({"verts": [[20.0, 10.0, 18.0], [40.0, 10.0, 18.0], [40.0, 30.0, 18.0], [20.0, 30.0, 18.0]], "tris": [[0, 1, 2], [0, 2, 3]]});
        let req = json!({"cmd": "generate", "job": job, "mesh": part, "post": true, "drive_meshes": [{"op": 1, "mesh": patch}]});
        let ans: Value = serde_json::from_str(&call(&req.to_string())).unwrap();
        assert!(ans.get("error").is_none(), "{ans}");
        let safe = 30.0 + 5.0;
        for p in ans["paths"].as_array().unwrap() {
            let op = p["op"].as_u64().unwrap();
            let moves = p["moves"].as_array().unwrap();
            assert!(!moves.is_empty());
            for m in moves {
                let (x, y, z) = (m[1].as_f64().unwrap(), m[2].as_f64().unwrap(), m[3].as_f64().unwrap());
                if z < safe - 1e-6 {
                    match op {
                        0 | 2 => assert!(x.abs() <= 10.01 && y.abs() <= 10.01, "op {op} cut outside the window at {x},{y}"),
                        _ => assert!(x >= 20.0 - 6.0 && x <= 40.0 + 6.0 && y >= 10.0 - 6.0 && y <= 30.0 + 6.0, "facing outside the faces at {x},{y}"),
                    }
                }
            }
        }
        let g = ans["gcode"].as_str().unwrap();
        assert!(g.starts_with("G00 G49 G40.1 G17 G80 G50 G90"), "{}", &g[..60]);
        assert!(g.contains("M6 T") && g.contains("G04 P5.0") && g.contains("M5 M9"));
        assert!(g.contains("G83 X0 Y0"), "only the hole inside the window is drilled");
        assert!(!g.contains("X30 Y20"));
        // The program is written from the job's origin: the same paths, other numbers.
        let mut moved = req.clone();
        moved["job"]["setups"] = json!([{"name": "Default", "origin": [10.0, 20.0, 5.0]}]);
        let ans2: Value = serde_json::from_str(&call(&moved.to_string())).unwrap();
        assert_eq!(ans2["paths"], ans["paths"], "the origin does not move the toolpaths");
        let g2 = ans2["gcode"].as_str().unwrap();
        assert!(g2.contains("G83 X-10 Y-20"), "{g2}");
        assert!(g2.contains("G53 G00 Z-0.5"));
        let zs = |g: &str| -> Vec<f64> { g.lines().filter(|l| l.starts_with("G00 Z")).map(|l| l[5..].trim().parse().unwrap()).collect() };
        assert!(zs(g).len() > 2 && zs(g).iter().zip(zs(g2)).all(|(a, b)| (a - 5.0 - b).abs() < 1e-3), "heights are measured from the origin");
        // A job from before setups existed: one setup, with its zero at the job's origin.
        let mut old = req.clone();
        old["job"].as_object_mut().unwrap().remove("setups");
        old["job"]["origin"] = json!([10.0, 20.0, 5.0]);
        let ans3: Value = serde_json::from_str(&call(&old.to_string())).unwrap();
        assert_eq!(ans3["gcode"], ans2["gcode"]);
        assert_eq!(ans3["gcode_setups"].as_array().unwrap().len(), 1);
    }

    /// Operations grouped in setups: each setup is posted from its own work zero, in its own
    /// work offset, as one program or as a program per setup.
    #[test]
    fn setups_have_their_own_work_zero() {
        let mut job = data::starter_job(Units::Mm);
        job.post = PostKind::Mach3;
        job.setups = vec![Setup::new("Top", [0.0; 3]), Setup { name: "Side".into(), origin: [10.0, 20.0, 5.0], rotation: 90.0, wcs: 55 }];
        let mut a = data::default_op(OpKind::Drill, &job);
        a.name = "Drill A".into();
        a.regions = vec![1];
        let mut b = a.clone();
        b.name = "Drill B".into();
        b.setup = 1;
        // Out of order on purpose: the program goes setup by setup.
        job.ops = vec![b, a];
        let req = json!({"cmd": "generate", "job": job, "post": true});
        let ans: Value = serde_json::from_str(&call(&req.to_string())).unwrap();
        let g = ans["gcode"].as_str().unwrap();
        let (top, side) = (g.find("(Setup 1: Top)").expect(g), g.find("(Setup 2: Side)").expect(g));
        assert!(top < side && g.find("(Drill A)").unwrap() < side && g.find("(Drill B)").unwrap() > side, "{g}");
        assert!(g[top..side].contains("G54") && g[side..].contains("G55"), "{g}");
        assert!(g[top..side].contains("
M0
"), "the program waits between setups: {g}");
        // The hole at (-44, -29): as it is in the first setup; from (10, 20), with X along the
        // model's Y, in the second.
        assert!(g[top..side].contains("X-44 Y-29"), "{g}");
        assert!(g[side..].contains("X-49 Y54"), "{g}");
        let each = ans["gcode_setups"].as_array().unwrap();
        assert_eq!(each.len(), 2);
        let (g1, g2) = (each[0]["gcode"].as_str().unwrap(), each[1]["gcode"].as_str().unwrap());
        assert!(g1.contains("(Drill A)") && !g1.contains("(Drill B)") && !g1.contains("
M0
") && g1.trim_end().ends_with("M30"), "{g1}");
        assert!(g2.contains("(Drill B)") && !g2.contains("(Drill A)") && g2.contains("G55") && g2.contains("X-49 Y54"), "{g2}");
        // The library is listed by category, each from the smallest tool to the largest.
        let cat: Value = serde_json::from_str(&call(r#"{"cmd":"catalog"}"#)).unwrap();
        let cats: Vec<&str> = cat["tool_categories"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
        for key in ["library", "library_inch"] {
            let lib = cat[key].as_array().unwrap();
            let rank = |t: &Value| cats.iter().position(|c| *c == t["category"].as_str().unwrap()).unwrap();
            assert!(lib.windows(2).all(|w| rank(&w[0]) < rank(&w[1]) || (rank(&w[0]) == rank(&w[1]) && w[0]["dia"].as_f64() <= w[1]["dia"].as_f64())), "{key} is not in order");
            for c in ["Flat / Roughing", "Flat / Finish", "Ball", "V-Groove", "T-Slot", "Carving", "Engraving"] {
                assert!(lib.iter().any(|t| t["category"] == c), "{key} has no {c} tools");
            }
        }
    }
}
