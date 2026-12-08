//! Feeds & speeds formula, library helpers and the sample job.

pub use crate::data_tables::*;
use crate::geom::Mesh;
use crate::model::*;

/// RPM from surface speed: RPM = Vc * 1000 / (pi * D)  (metric; 12 for ft/min & inches).
/// Feed = flutes * chip load * RPM. Plunge is a fraction of the cut feed.
pub fn compute_feeds(tool: &Tool, mat: &Material, drilling: bool, max_rpm: f64) -> (f64, f64, f64) {
    let (v, fz) = match (drilling || tool.kind == ToolKind::Drill, tool.material) {
        (true, ToolMaterial::Carbide) => mat.drill_carbide,
        (true, ToolMaterial::Hss) => mat.drill_hss,
        (false, ToolMaterial::Carbide) => mat.mill_carbide,
        (false, ToolMaterial::Hss) => mat.mill_hss,
    };
    let d = if tool.dia > 1e-6 { tool.dia } else { 10.0 };
    let mut rpm = (v * 1000.0 / (std::f64::consts::PI * d)).floor();
    if max_rpm > 0.0 {
        rpm = rpm.min(max_rpm);
    }
    let flutes = if tool.kind == ToolKind::Drill { 1 } else { tool.flutes.max(1) };
    let feed = flutes as f64 * fz * rpm;
    let plunge = feed * PLUNGE_FRACTION;
    (rpm, feed.round(), plunge.round())
}

/// Plunge feed as a fraction of the cut feed (estimated).
pub const PLUNGE_FRACTION: f64 = 0.3;

/// The standard tool library of a unit system (sizes in that system's units).
pub fn library(units: Units) -> &'static [LibTool] {
    match units {
        Units::Mm => TOOL_LIBRARY,
        Units::Inch => TOOL_LIBRARY_INCH,
    }
}

/// An inch size as a shop fraction (1/4, 1-1/2) when it is a whole number of 64ths.
fn inch_label(v: f64) -> String {
    let n = (v * 64.0).round();
    if n >= 1.0 && (v * 64.0 - n).abs() < 1e-6 {
        let (mut n, mut d) = (n as u32, 64u32);
        while n % 2 == 0 && d > 1 {
            n /= 2;
            d /= 2;
        }
        return match (d, n > d) {
            (1, _) => format!("{n}"),
            (_, true) => format!("{}-{}/{}", n / d, n % d, d),
            _ => format!("{n}/{d}"),
        };
    }
    fmt_num(v)
}

/// A job tool (lengths in mm) from a library entry of the given unit system.
pub fn tool_from_lib(l: &LibTool, number: u32, units: Units) -> Tool {
    let (d, r) = match units {
        Units::Mm => (format!("{}mm", fmt_num(l.dia)), fmt_num(l.corner_r)),
        Units::Inch => (format!("{}\"", inch_label(l.dia)), format!("{}\"", inch_label(l.corner_r))),
    };
    let name = match l.kind {
        ToolKind::Ball => format!("{d} Ballnose"),
        ToolKind::Flat if l.flutes >= 3 => format!("{d} Finish End Mill"),
        ToolKind::Flat => format!("{d} End Mill"),
        ToolKind::CornerRadius => format!("{d} R {r}"),
        ToolKind::Drill => format!("{d} Drill"),
        ToolKind::VBit if l.angle <= 30.0 => format!("{d} {}° Engraving Bit", fmt_num(l.angle)),
        ToolKind::VBit => format!("{d} {}° V-Bit", fmt_num(l.angle)),
        ToolKind::TSlot => format!("{d} T-Slot Cutter"),
    };
    let k = units.factor();
    Tool {
        number,
        name,
        kind: l.kind,
        dia: l.dia * k,
        corner_r: l.corner_r * k,
        flute_len: l.flute_len * k,
        length: (l.flute_len * k * 3.0).max(if units == Units::Inch { 38.1 } else { 40.0 }),
        flutes: l.flutes,
        material: ToolMaterial::Carbide,
        angle: l.angle,
        neck_dia: 0.0,
        shank_dia: 0.0,
        holder: None,
        category: Tool::category_for(l.kind, l.dia * k, l.flutes, l.angle).into(),
    }
}

/// The library entry a tool still matches (same type and size), if any.
fn lib_match(t: &Tool, units: Units) -> Option<&'static LibTool> {
    let k = units.factor();
    library(units).iter().find(|l| {
        l.kind == t.kind
            && (l.dia * k - t.dia).abs() < 1e-6
            && (t.kind != ToolKind::Flat || (l.flutes >= 3) == (t.flutes >= 3))
            && (t.kind != ToolKind::CornerRadius || (l.corner_r * k - t.corner_r).abs() < 1e-6)
            && (t.kind != ToolKind::VBit || (l.angle - t.angle).abs() < 1e-6)
    })
}

/// The job a new document starts with: the sample job in the given units, with a starter set of
/// tools. Inch jobs get 1/8, 1/4, 3/8 and 1/2 inch end mills, ballnose, a drill, 90 and 60 degree
/// V-carving bits and an engraving bit.
pub fn starter_job(units: Units) -> Job {
    let mut job = sample_job();
    set_units(&mut job, units);
    let lib = library(units);
    let (small, big) = match units {
        Units::Mm => (3.0, 12.0),
        Units::Inch => (0.125, 0.5),
    };
    let find = |kind: ToolKind, dia: f64, angle: f64| lib.iter().find(|l| l.kind == kind && (l.dia - dia).abs() < 1e-9 && (kind != ToolKind::VBit || l.angle == angle));
    // The 7th sample tool becomes the smallest end mill of the set.
    if let Some(l) = find(ToolKind::Flat, small, 0.0) {
        job.tools[6] = tool_from_lib(l, 7, units);
    }
    for (kind, dia, angle) in [(ToolKind::Flat, big, 0.0), (ToolKind::VBit, big / 2.0, 60.0), (ToolKind::VBit, small, 30.0)] {
        if let Some(l) = find(kind, dia, angle) {
            let n = job.tools.len() as u32 + 1;
            job.tools.push(tool_from_lib(l, n, units));
        }
    }
    job
}

/// Clearance above the stock a new job starts with (mm): 5 mm, or 1/4 inch.
pub fn default_clearance(units: Units) -> f64 {
    match units {
        Units::Mm => 5.0,
        Units::Inch => 6.35,
    }
}

/// Switch the whole job between metric and imperial. Geometry stays where it is (everything is
/// stored in mm); standard library tools are exchanged for the nearest size of the other
/// library and the operations using them get new feeds. Tools with custom sizes are kept.
pub fn set_units(job: &mut Job, units: Units) {
    let old = job.units;
    job.units = units;
    if old == units {
        return;
    }
    if (job.clearance - default_clearance(old)).abs() < 1e-6 {
        job.clearance = default_clearance(units);
    }
    let k = units.factor();
    let mut swapped: Vec<usize> = vec![];
    for (i, t) in job.tools.iter_mut().enumerate() {
        if lib_match(t, units).is_some() {
            continue;
        }
        let Some(from) = lib_match(t, old) else { continue };
        // Nearest diameter; a V-bit keeps its angle, a corner-radius mill its radius where possible.
        let cost = |l: &LibTool| (l.dia * k - t.dia).abs() + 0.01 * (l.corner_r * k - t.corner_r).abs() + if t.kind == ToolKind::VBit { (l.angle - t.angle).abs() } else { 0.0 };
        let Some(to) = library(units).iter().filter(|l| l.kind == t.kind && (t.kind != ToolKind::Flat || (l.flutes >= 3) == (t.flutes >= 3))).min_by(|a, b| cost(a).total_cmp(&cost(b))) else { continue };
        let mut n = tool_from_lib(to, t.number, units);
        n.material = t.material;
        // A category of the user's own choosing stays.
        if !t.category.is_empty() && t.category != tool_from_lib(from, 0, old).category {
            n.category = t.category.clone();
        }
        if t.name != tool_from_lib(from, 0, old).name {
            n.name = t.name.clone();
        }
        *t = n;
        swapped.push(i);
    }
    for i in 0..job.ops.len() {
        if swapped.contains(&job.ops[i].tool) {
            let mut op = job.ops[i].clone();
            refresh_feeds(&mut op, job);
            job.ops[i] = op;
        }
    }
}

pub fn fmt_num(v: f64) -> String {
    let s = format!("{:.3}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

pub fn find_lib(kind: ToolKind, dia: f64) -> &'static LibTool {
    TOOL_LIBRARY
        .iter()
        .find(|t| t.kind == kind && (t.dia - dia).abs() < 1e-6)
        .unwrap_or(&TOOL_LIBRARY[0])
}

pub fn default_op(kind: OpKind, job: &Job) -> Operation {
    use OpKind::*;
    let top = job.stock.top();
    let flat = |d: f64| pick_tool(job, ToolKind::Flat, d);
    let ball = |d: f64| pick_tool(job, ToolKind::Ball, d);
    let tool = match kind {
        Facing | HRough | Pocket | SpiralPocket | PlungeRough | ClearFlats | TSlot => flat(10.0),
        Profile | Engrave | Slot | Saw | ReMachine2D | HReRough | PlungeReRough => flat(6.0),
        HoleProfile | HolePocket | ThreadMill => flat(4.0),
        Chamfer | VCarve => pick_tool(job, ToolKind::VBit, 12.0),
        Drill | Tap => pick_tool(job, ToolKind::Drill, 6.0),
        Pencil | Valley | CurveMachining => ball(3.0),
        ParallelFinish | HFinish | Radial | Spiral | Between2 | Offset3DPocket | Offset3DProfile | ProjPocket => ball(6.0),
    };
    let ref_tool = match kind {
        ReMachine2D | HReRough | PlungeReRough => flat(10.0),
        Valley => ball(6.0),
        _ => 0,
    };
    let mut op = Operation {
        name: kind.label().to_string(),
        kind,
        enabled: true,
        setup: 0,
        tool,
        regions: vec![],
        top_z: top,
        depth: 5.0,
        step_down: 2.0,
        stepover_pct: 50.0,
        leave_stock: 0.0,
        side: Side::Outside,
        hole_side: Side::Inside,
        climb: true,
        angle: 0.0,
        peck: 0.0,
        spindle: 10000.0,
        feed: 1000.0,
        plunge_feed: 300.0,
        ref_tool,
        pitch: 1.0,
        slope_min: 0.0,
        slope_max: 90.0,
        cycle: DrillCycle::Standard,
        passes: 3,
        width: 3.0,
        offset_pattern: false,
        angle_step: 3.0,
        dwell: 0.0,
        containment: vec![],
        tab_shape: TabShape::None,
        tab_placement: TabPlacement::Spacing,
        tab_spacing: default_tab_spacing(),
        tab_count: default_tab_count(),
        tab_width: default_tab_width(),
        tab_height: default_tab_height(),
        tab_straight_only: false,
        tab_min_straight: default_tab_min_straight(),
        tab_edge_min: default_tab_edge_min(),
        tab_edge_max: default_tab_edge_max(),
        entry: EntryKind::Plunge,
        ramp_angle: default_ramp_angle(),
        lead: LeadKind::None,
        lead_radius: default_lead_radius(),
        avoid: vec![],
        avoid_xy: default_avoid_xy(),
        avoid_z: default_avoid_z(),
        order: CutOrder::DepthFirst,
        sort: FeatureSort::AsPicked,
        multi_pass: false,
        use_model: false,
        span_holes: true,
        spiral: false,
        entry_each_level: true,
    };
    if kind.uses_part() {
        op.depth = job.stock.min[2];
        op.stepover_pct = 10.0;
    }
    match kind {
        Facing => {
            op.depth = 0.5;
            op.step_down = 0.5;
            op.stepover_pct = 70.0;
        }
        HRough | HReRough => {
            op.step_down = if kind == HRough { 3.0 } else { 1.5 };
            op.stepover_pct = 50.0;
            op.leave_stock = 0.5;
        }
        PlungeRough | PlungeReRough => {
            op.stepover_pct = 60.0;
            op.leave_stock = 0.5;
        }
        HFinish => op.step_down = 1.0,
        ClearFlats => op.stepover_pct = 50.0,
        Offset3DProfile => op.stepover_pct = 25.0,
        Drill => {
            op.depth = 10.0;
            op.peck = 3.0;
            op.cycle = DrillCycle::Deep;
        }
        Tap => {
            op.depth = 8.0;
            op.pitch = 1.0;
        }
        HoleProfile => {
            op.depth = 6.0;
            op.step_down = 1.0;
        }
        HolePocket => {
            op.depth = 6.0;
            op.step_down = 1.0;
            op.stepover_pct = 40.0;
        }
        ThreadMill => {
            op.depth = 6.0;
            op.pitch = 1.0;
        }
        Engrave => {
            op.depth = 0.5;
            op.step_down = 0.5;
            op.side = Side::On;
        }
        Chamfer => {
            op.width = 1.0;
            op.step_down = 5.0;
        }
        VCarve => {
            op.depth = 3.0;
            op.stepover_pct = 5.0;
        }
        Slot => {
            op.depth = 3.0;
            op.step_down = 1.0;
        }
        TSlot => {
            op.depth = 5.0;
            op.width = 3.0;
            op.stepover_pct = 30.0;
        }
        Saw => op.step_down = 2.5,
        ReMachine2D => op.stepover_pct = 40.0,
        _ => {}
    }
    if job.units == Units::Inch {
        // Round the starting values to clean inch numbers (steps of 0.005 in); 20 TPI thread.
        let snap = |v: f64| if v > 0.0 { (v / 25.4 / 0.005).round().max(1.0) * 0.005 * 25.4 } else { v };
        if !kind.uses_part() {
            op.depth = snap(op.depth);
        }
        op.step_down = snap(op.step_down);
        op.leave_stock = snap(op.leave_stock);
        op.peck = snap(op.peck);
        op.width = snap(op.width);
        op.pitch = 25.4 / 20.0;
        // Tabs: 4 in apart, 1/4 in wide, 1/16 in high, on straight edges of 1 in or more.
        op.tab_spacing = 4.0 * 25.4;
        op.tab_width = 0.25 * 25.4;
        op.tab_height = 25.4 / 16.0;
        op.tab_min_straight = 25.4;
        op.lead_radius = 0.25 * 25.4;
        // Keep 1/4 in away from avoided areas sideways and 1 in above them.
        op.avoid_xy = 0.25 * 25.4;
        op.avoid_z = 25.4;
    }
    refresh_feeds(&mut op, job);
    op
}

/// Spindle speed used for tapping (estimated; taps run far slower than drills).
pub const TAP_RPM: f64 = 500.0;

pub fn refresh_feeds(op: &mut Operation, job: &Job) {
    if let Some(t) = job.tools.get(op.tool) {
        let mat = &MATERIALS[job.material.min(MATERIALS.len() - 1)];
        let drilling = op.kind == OpKind::Drill || op.kind == OpKind::Tap;
        let (s, f, p) = compute_feeds(t, mat, drilling, job.max_spindle);
        op.spindle = s;
        op.feed = f;
        // Drilling feeds straight down at the drilling feed.
        op.plunge_feed = if drilling { f } else { p };
        if op.kind == OpKind::Tap {
            // A tap must advance exactly one pitch per turn.
            op.spindle = TAP_RPM;
            op.feed = TAP_RPM * op.pitch;
            op.plunge_feed = op.feed;
        }
    }
}

fn pick_tool(job: &Job, kind: ToolKind, dia: f64) -> usize {
    // The tool of this type closest to the wanted diameter (so inch jobs pick e.g. 3/8" for 10 mm).
    job.tools
        .iter()
        .enumerate()
        .filter(|(_, t)| t.kind == kind)
        .min_by(|a, b| (a.1.dia - dia).abs().total_cmp(&(b.1.dia - dia).abs()))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Height of the sample part's top surface (a plate with a smooth raised dome and a dimple).
pub fn sample_height(x: f64, y: f64) -> f64 {
    let dome = 11.0 * (-((x / 30.0).powi(2) + (y / 19.0).powi(2))).exp();
    let ridge = 3.0 * (-((x + 30.0) / 6.0).powi(2)).exp() * (-(y / 22.0).powi(2)).exp();
    let dimple = -4.0 * (-(((x - 14.0) / 7.0).powi(2) + ((y + 2.0) / 7.0).powi(2))).exp();
    15.0 + dome + ridge + dimple
}

pub fn sample_mesh() -> Mesh {
    let (w, h) = (100.0, 70.0);
    let (nx, ny) = (100usize, 70usize);
    let mut m = Mesh::default();
    let mut idx = vec![0u32; (nx + 1) * (ny + 1)];
    for j in 0..=ny {
        for i in 0..=nx {
            let x = -w / 2.0 + w * i as f64 / nx as f64;
            let y = -h / 2.0 + h * j as f64 / ny as f64;
            let edge = x.abs() > 42.0 || y.abs() > 27.0;
            let z = if edge { 15.0 } else { sample_height(x, y).max(15.0) };
            idx[j * (nx + 1) + i] = m.verts.len() as u32;
            m.verts.push([x as f32, y as f32, z as f32]);
        }
    }
    for j in 0..ny {
        for i in 0..nx {
            let a = idx[j * (nx + 1) + i];
            let b = idx[j * (nx + 1) + i + 1];
            let c = idx[(j + 1) * (nx + 1) + i + 1];
            let d = idx[(j + 1) * (nx + 1) + i];
            m.tris.push([a, b, c]);
            m.tris.push([a, c, d]);
        }
    }
    // Side walls down to z = 0 so the part looks solid.
    let mut ring: Vec<u32> = vec![];
    for i in 0..=nx {
        ring.push(idx[i]);
    }
    for j in 1..=ny {
        ring.push(idx[j * (nx + 1) + nx]);
    }
    for i in (0..nx).rev() {
        ring.push(idx[ny * (nx + 1) + i]);
    }
    for j in (1..ny).rev() {
        ring.push(idx[j * (nx + 1)]);
    }
    let n = ring.len();
    for k in 0..n {
        let a = ring[k];
        let b = ring[(k + 1) % n];
        let pa = m.verts[a as usize];
        let pb = m.verts[b as usize];
        let ia = m.verts.len() as u32;
        m.verts.push([pa[0], pa[1], 0.0]);
        m.verts.push([pb[0], pb[1], 0.0]);
        m.tris.push([a, ia, ia + 1]);
        m.tris.push([a, ia + 1, b]);
    }
    m.compute_bounds();
    m
}

pub fn sample_job() -> Job {
    let mut job = Job {
        units: Units::Mm,
        stock: Stock { min: [-55.0, -40.0, 0.0], size: [110.0, 80.0, 30.0] },
        material: MATERIALS.iter().position(|m| m.name == "Aluminum - 6061").unwrap_or(0),
        tools: vec![
            tool_from_lib(find_lib(ToolKind::Flat, 10.0), 1, Units::Mm),
            tool_from_lib(find_lib(ToolKind::Ball, 6.0), 2, Units::Mm),
            tool_from_lib(find_lib(ToolKind::Drill, 6.0), 3, Units::Mm),
            tool_from_lib(find_lib(ToolKind::Flat, 6.0), 4, Units::Mm),
            Tool { length: 50.0, ..tool_from_lib(find_lib(ToolKind::VBit, 12.0), 5, Units::Mm) },
            tool_from_lib(find_lib(ToolKind::Ball, 3.0), 6, Units::Mm),
            tool_from_lib(find_lib(ToolKind::Flat, 4.0), 7, Units::Mm),
        ],
        regions: vec![
            Shape {
                name: "Part outline".into(),
                kind: ShapeKind::Rect { w: 100.0, h: 70.0, r: 6.0 },
                cx: 0.0,
                cy: 0.0,
                angle: 0.0,
                pts: vec![],
            },
            Shape { name: "Hole 1".into(), kind: ShapeKind::Circle { d: 6.0 }, cx: -44.0, cy: -29.0, angle: 0.0, pts: vec![] },
            Shape { name: "Hole 2".into(), kind: ShapeKind::Circle { d: 6.0 }, cx: 44.0, cy: -29.0, angle: 0.0, pts: vec![] },
            Shape { name: "Hole 3".into(), kind: ShapeKind::Circle { d: 6.0 }, cx: 44.0, cy: 29.0, angle: 0.0, pts: vec![] },
            Shape { name: "Hole 4".into(), kind: ShapeKind::Circle { d: 6.0 }, cx: -44.0, cy: 29.0, angle: 0.0, pts: vec![] },
        ],
        ops: vec![],
        post: PostKind::Mach3,
        clearance: 5.0,
        part_path: None,
        max_spindle: 20000.0,
        stock_aware: true,
        origin: [0.0; 3],
        holders: vec![Holder::standard()],
        default_holder: 0,
        setups: vec![Setup::new("Default", [0.0; 3])],
        machine: String::new(),
    };
    let mut face = default_op(OpKind::Facing, &job);
    face.depth = 0.5;
    let mut rough = default_op(OpKind::HRough, &job);
    rough.top_z = job.stock.top() - 0.5;
    rough.depth = 15.0;
    let mut fin = default_op(OpKind::ParallelFinish, &job);
    fin.depth = 15.0;
    let mut drill = default_op(OpKind::Drill, &job);
    drill.regions = vec![1, 2, 3, 4];
    drill.top_z = 15.0;
    drill.depth = 16.0;
    let mut prof = default_op(OpKind::Profile, &job);
    prof.regions = vec![0];
    prof.top_z = 15.0;
    prof.depth = 15.5;
    prof.step_down = 3.0;
    job.ops = vec![face, rough, fin, drill, prof];
    job
}
