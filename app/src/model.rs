//! Job data: units, stock, tools, materials, regions and machining operations.
//! All lengths are stored in millimetres; the UI converts for inch jobs.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Units {
    Mm,
    Inch,
}

impl Units {
    pub fn factor(self) -> f64 {
        match self {
            Units::Mm => 1.0,
            Units::Inch => 25.4,
        }
    }
    pub fn len_suffix(self) -> &'static str {
        match self {
            Units::Mm => " mm",
            Units::Inch => " in",
        }
    }
    pub fn feed_suffix(self) -> &'static str {
        match self {
            Units::Mm => " mm/min",
            Units::Inch => " in/min",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Stock {
    pub min: [f64; 3],
    pub size: [f64; 3],
}

impl Stock {
    pub fn max(&self) -> [f64; 3] {
        [
            self.min[0] + self.size[0],
            self.min[1] + self.size[1],
            self.min[2] + self.size[2],
        ]
    }
    pub fn top(&self) -> f64 {
        self.min[2] + self.size[2]
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolKind {
    Flat,
    Ball,
    CornerRadius,
    Drill,
    VBit,
    /// A disc on a thinner neck (T-slot, keyseat, undercutting): `flute_len` is the disc's thickness.
    TSlot,
}

impl ToolKind {
    pub const ALL: [ToolKind; 6] = [ToolKind::Flat, ToolKind::Ball, ToolKind::CornerRadius, ToolKind::Drill, ToolKind::VBit, ToolKind::TSlot];
    pub fn label(self) -> &'static str {
        match self {
            ToolKind::Flat => "Flat End Mill",
            ToolKind::Ball => "Ball End Mill",
            ToolKind::CornerRadius => "Corner Radius Mill",
            ToolKind::Drill => "Drill / Tap",
            ToolKind::VBit => "V-Bit / Chamfer Mill",
            ToolKind::TSlot => "T-Slot / Keyseat Cutter",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolMaterial {
    Hss,
    Carbide,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Tool {
    pub number: u32,
    pub name: String,
    pub kind: ToolKind,
    pub dia: f64,
    pub corner_r: f64,
    pub flute_len: f64,
    pub length: f64,
    pub flutes: u32,
    pub material: ToolMaterial,
    /// Included angle of a V-bit / chamfer mill (degrees).
    #[serde(default = "default_vangle")]
    pub angle: f64,
    /// Diameter of the neck above a T-slot cutter's disc (0: 40% of the cutter's diameter).
    #[serde(default)]
    pub neck_dia: f64,
    /// Diameter of the shank above the flutes (0: the cutter's own diameter). A wide V-bit or
    /// surfacing cutter has a shank narrower than its cut.
    #[serde(default)]
    pub shank_dia: f64,
    /// The holder this tool sits in (index into the job's holders); none: the job's default holder.
    #[serde(default)]
    pub holder: Option<usize>,
    /// The library category the tool is listed under (see `TOOL_CATEGORIES`); empty: worked out
    /// from its type and size.
    #[serde(default)]
    pub category: String,
}

/// The tool library's categories, in the order they are listed.
#[allow(dead_code)]
pub const TOOL_CATEGORIES: [&str; 9] = ["Flat / Roughing", "Flat / Finish", "Ball", "V-Groove", "T-Slot", "Carving", "Engraving", "Corner Radius", "Drill"];

impl Tool {
    /// The category a tool of this type and size belongs to (`dia` in mm): flat mills with three
    /// or more flutes finish, with fewer they rough; ball mills up to 1/8 inch carve; V-bits of
    /// 30 degrees or less engrave.
    pub fn category_for(kind: ToolKind, dia: f64, flutes: u32, angle: f64) -> &'static str {
        match kind {
            ToolKind::Flat if flutes >= 3 => "Flat / Finish",
            ToolKind::Flat => "Flat / Roughing",
            ToolKind::Ball if dia <= 3.2 => "Carving",
            ToolKind::Ball => "Ball",
            ToolKind::VBit if angle <= 30.0 => "Engraving",
            ToolKind::VBit => "V-Groove",
            ToolKind::TSlot => "T-Slot",
            ToolKind::CornerRadius => "Corner Radius",
            ToolKind::Drill => "Drill",
        }
    }
    /// The category the tool is listed under: its own, else the one of its type and size.
    #[allow(dead_code)]
    pub fn category(&self) -> &str {
        if self.category.is_empty() {
            Tool::category_for(self.kind, self.dia, self.flutes, self.angle)
        } else {
            &self.category
        }
    }
}

/// A collet nut / tool holder: a taper from `nose_dia` (at the tool) up to `body_dia` over
/// `nose_len`, then a cylinder of `body_dia` for `body_len`. Lengths in mm.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Holder {
    pub name: String,
    pub nose_dia: f64,
    pub body_dia: f64,
    pub nose_len: f64,
    pub body_len: f64,
}

impl Holder {
    pub fn standard() -> Holder {
        Holder { name: "ER20 collet chuck".into(), nose_dia: 28.0, body_dia: 34.0, nose_len: 8.0, body_len: 45.0 }
    }
    pub fn height(&self) -> f64 {
        self.nose_len.max(0.0) + self.body_len.max(0.0)
    }
    /// Radius at height `z` above the holder's nose.
    pub fn radius_at(&self, z: f64) -> f64 {
        let (a, b) = (self.nose_dia.max(0.0) * 0.5, self.body_dia.max(0.0) * 0.5);
        if self.nose_len > 1e-9 && z < self.nose_len {
            a + (b - a) * (z / self.nose_len).clamp(0.0, 1.0)
        } else {
            b
        }
    }
}

fn default_vangle() -> f64 {
    90.0
}

impl Tool {
    pub fn radius(&self) -> f64 {
        self.dia * 0.5
    }
    /// Radius of the tool above its flutes: the shank (a T-slot cutter's neck).
    pub fn shank_radius(&self) -> f64 {
        if self.kind == ToolKind::TSlot {
            self.neck_radius()
        } else if self.shank_dia > 0.0 {
            self.shank_dia * 0.5
        } else {
            self.radius()
        }
    }
    /// How far the tip is below the holder.
    pub fn stickout(&self) -> f64 {
        self.length.max(self.flute_len).max(self.dia).max(1.0)
    }
    /// Radius of the neck above a T-slot cutter's disc.
    pub fn neck_radius(&self) -> f64 {
        let d = if self.neck_dia > 0.0 { self.neck_dia } else { self.dia * 0.4 };
        (d * 0.5).min(self.radius())
    }
    /// tan(half the included angle) of a V-bit (45 degrees half angle when not set).
    pub fn half_tan(&self) -> f64 {
        let a = if self.angle > 1.0 && self.angle < 179.0 { self.angle } else { 90.0 };
        (a.to_radians() * 0.5).tan()
    }
    /// Corner radius actually used by the cutter profile.
    pub fn eff_corner(&self) -> f64 {
        match self.kind {
            ToolKind::Flat | ToolKind::Drill | ToolKind::VBit | ToolKind::TSlot => 0.0,
            ToolKind::Ball => self.radius(),
            ToolKind::CornerRadius => self.corner_r.clamp(0.0, self.radius()),
        }
    }
    /// Height of the cutter surface above its tip at horizontal distance `d` from the axis.
    pub fn profile(&self, d: f64) -> f64 {
        if self.kind == ToolKind::VBit {
            return d.min(self.radius()) / self.half_tan();
        }
        let r = self.radius();
        let rc = self.eff_corner();
        let flat = r - rc;
        if d <= flat {
            0.0
        } else {
            let e = (d - flat).min(rc);
            rc - (rc * rc - e * e).max(0.0).sqrt()
        }
    }
}

/// One row of the material table: surface speed (m/min) and chip load (mm/tooth).
#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub name: &'static str,
    pub mill_carbide: (f64, f64),
    pub mill_hss: (f64, f64),
    pub drill_carbide: (f64, f64),
    pub drill_hss: (f64, f64),
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum ShapeKind {
    Rect { w: f64, h: f64, r: f64 },
    Circle { d: f64 },
    Polygon { sides: u32, d: f64 },
    Slot { len: f64, w: f64 },
    /// A free-form curve (from Rhino curves or surface edges); points are in `Shape::pts`.
    Polyline { closed: bool },
}

impl ShapeKind {
    pub fn label(&self) -> &'static str {
        match self {
            ShapeKind::Rect { .. } => "Rectangle",
            ShapeKind::Circle { .. } => "Circle",
            ShapeKind::Polygon { .. } => "Polygon",
            ShapeKind::Slot { .. } => "Slot",
            ShapeKind::Polyline { closed: true } => "Closed curve",
            ShapeKind::Polyline { closed: false } => "Open curve",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Shape {
    pub name: String,
    pub kind: ShapeKind,
    pub cx: f64,
    pub cy: f64,
    pub angle: f64,
    /// Points of a free-form curve, relative to (cx, cy) before rotation.
    #[serde(default)]
    pub pts: Vec<[f64; 2]>,
}

impl Shape {
    /// Closed shapes enclose an area; open curves can only be followed.
    pub fn closed(&self) -> bool {
        match self.kind {
            ShapeKind::Polyline { closed } => closed,
            _ => true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpKind {
    Facing,
    Pocket,
    SpiralPocket,
    Profile,
    ReMachine2D,
    Chamfer,
    Engrave,
    VCarve,
    Slot,
    TSlot,
    Saw,
    Drill,
    Tap,
    HoleProfile,
    HolePocket,
    ThreadMill,
    HRough,
    HReRough,
    PlungeRough,
    PlungeReRough,
    ParallelFinish,
    HFinish,
    Radial,
    Spiral,
    Pencil,
    Valley,
    ClearFlats,
    CurveMachining,
    Between2,
    Offset3DPocket,
    Offset3DProfile,
    ProjPocket,
}

impl OpKind {
    /// The operations on offer. Spiral pocketing is pocketing with `spiral` set; its own kind is
    /// only still read from jobs saved before that.
    pub const ALL: [OpKind; 31] = [
        OpKind::Facing,
        OpKind::Pocket,
        OpKind::Profile,
        OpKind::ReMachine2D,
        OpKind::Chamfer,
        OpKind::Engrave,
        OpKind::VCarve,
        OpKind::Slot,
        OpKind::TSlot,
        OpKind::Saw,
        OpKind::Drill,
        OpKind::Tap,
        OpKind::HoleProfile,
        OpKind::HolePocket,
        OpKind::ThreadMill,
        OpKind::HRough,
        OpKind::HReRough,
        OpKind::PlungeRough,
        OpKind::PlungeReRough,
        OpKind::ParallelFinish,
        OpKind::HFinish,
        OpKind::Radial,
        OpKind::Spiral,
        OpKind::Pencil,
        OpKind::Valley,
        OpKind::ClearFlats,
        OpKind::CurveMachining,
        OpKind::Between2,
        OpKind::Offset3DPocket,
        OpKind::Offset3DProfile,
        OpKind::ProjPocket,
    ];
    pub fn label(self) -> &'static str {
        match self {
            OpKind::Facing => "Facing",
            OpKind::Pocket => "Pocketing",
            OpKind::SpiralPocket => "Spiral Pocketing",
            OpKind::Profile => "Profiling",
            OpKind::ReMachine2D => "2½ Axis Re-Machining",
            OpKind::Chamfer => "Chamfering",
            OpKind::Engrave => "Engraving",
            OpKind::VCarve => "V-Carving",
            OpKind::Slot => "Slot Machining",
            OpKind::TSlot => "T-Slot Machining",
            OpKind::Saw => "Saw Machining",
            OpKind::Drill => "Drilling",
            OpKind::Tap => "Tapping",
            OpKind::HoleProfile => "Hole Profiling",
            OpKind::HolePocket => "Hole Pocketing",
            OpKind::ThreadMill => "Thread Milling",
            OpKind::HRough => "Horizontal Roughing",
            OpKind::HReRough => "Horizontal Re-Roughing",
            OpKind::PlungeRough => "Plunge Roughing",
            OpKind::PlungeReRough => "Plunge Re-Roughing",
            OpKind::ParallelFinish => "Parallel Finishing",
            OpKind::HFinish => "Horizontal Finishing",
            OpKind::Radial => "Radial Machining",
            OpKind::Spiral => "Spiral Machining",
            OpKind::Pencil => "Pencil Tracing",
            OpKind::Valley => "Valley Re-Machining",
            OpKind::ClearFlats => "Clear Flats",
            OpKind::CurveMachining => "Curve Machining",
            OpKind::Between2 => "Between 2 Curves Machining",
            OpKind::Offset3DPocket => "3D Offset Pocketing",
            OpKind::Offset3DProfile => "3D Offset Profiling",
            OpKind::ProjPocket => "Projection Pocketing",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            OpKind::Facing => "2½ Axis",
            OpKind::Pocket => "2½ Axis",
            OpKind::SpiralPocket => "2½ Axis",
            OpKind::Profile => "2½ Axis",
            OpKind::ReMachine2D => "2½ Axis",
            OpKind::Chamfer => "2½ Axis",
            OpKind::Engrave => "2½ Axis",
            OpKind::VCarve => "2½ Axis",
            OpKind::Slot => "2½ Axis",
            OpKind::TSlot => "2½ Axis",
            OpKind::Saw => "2½ Axis",
            OpKind::Drill => "Hole",
            OpKind::Tap => "Hole",
            OpKind::HoleProfile => "Hole",
            OpKind::HolePocket => "Hole",
            OpKind::ThreadMill => "Hole",
            OpKind::HRough => "3 Axis",
            OpKind::HReRough => "3 Axis",
            OpKind::PlungeRough => "3 Axis",
            OpKind::PlungeReRough => "3 Axis",
            OpKind::ParallelFinish => "3 Axis",
            OpKind::HFinish => "3 Axis",
            OpKind::Radial => "3 Axis",
            OpKind::Spiral => "3 Axis",
            OpKind::Pencil => "3 Axis",
            OpKind::Valley => "3 Axis",
            OpKind::ClearFlats => "3 Axis",
            OpKind::CurveMachining => "3 Axis",
            OpKind::Between2 => "3 Axis",
            OpKind::Offset3DPocket => "3 Axis",
            OpKind::Offset3DProfile => "3 Axis",
            OpKind::ProjPocket => "3 Axis",
        }
    }
    /// Uses 2D regions (shapes) as its input.
    pub fn uses_regions(self) -> bool {
        use OpKind::*;
        !matches!(self, Facing | HRough | HReRough | PlungeRough | PlungeReRough | ParallelFinish | HFinish | Radial | Spiral | Pencil | Valley | ClearFlats)
    }
    /// Machines the 3D part model.
    pub fn uses_part(self) -> bool {
        self.group() == "3 Axis"
    }
    /// Removes enough material to want a gentler way in than a straight plunge.
    pub fn uses_entry(self) -> bool {
        matches!(self, OpKind::Pocket | OpKind::SpiralPocket | OpKind::Profile | OpKind::Slot | OpKind::HolePocket | OpKind::HRough | OpKind::HReRough)
    }
    /// Cuts several features in depth levels: each level on all of them, or each one to full depth.
    pub fn uses_order(self) -> bool {
        matches!(self, OpKind::Pocket | OpKind::SpiralPocket | OpKind::Profile | OpKind::Engrave | OpKind::Chamfer | OpKind::Slot | OpKind::Saw | OpKind::HolePocket)
    }
    /// Follows a surface in one pass, and can instead work down to it in depth levels.
    pub fn can_multi_pass(self) -> bool {
        use OpKind::*;
        matches!(self, VCarve | ParallelFinish | Radial | Spiral | ClearFlats | CurveMachining | Between2 | Offset3DPocket | ProjPocket)
    }
    /// The order of its features can be chosen.
    pub fn uses_sort(self) -> bool {
        self.uses_regions() && self != OpKind::Between2
    }
    /// 2½ axis operations that can take their depth from the part model instead of a set depth.
    pub fn can_use_model(self) -> bool {
        matches!(self, OpKind::Profile | OpKind::Engrave | OpKind::Pocket | OpKind::SpiralPocket | OpKind::ReMachine2D | OpKind::Slot | OpKind::HolePocket | OpKind::HoleProfile)
    }
    /// Compares against a previous (larger) tool.
    pub fn uses_ref_tool(self) -> bool {
        matches!(self, OpKind::ReMachine2D | OpKind::HReRough | OpKind::PlungeReRough | OpKind::Valley)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Outside,
    Inside,
    On,
}

fn default_inside() -> Side {
    Side::Inside
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Operation {
    pub name: String,
    pub kind: OpKind,
    pub enabled: bool,
    /// The setup the operation belongs to (index into the job's setups).
    #[serde(default)]
    pub setup: usize,
    pub tool: usize,
    pub regions: Vec<usize>,
    /// Z where cutting starts (top of the material for this operation).
    pub top_z: f64,
    /// Total depth below top_z (2½ axis) or lowest Z (3 axis roughing).
    pub depth: f64,
    pub step_down: f64,
    /// Stepover as a percentage of the tool diameter.
    pub stepover_pct: f64,
    pub leave_stock: f64,
    pub side: Side,
    /// Hole profiling: inside the circle (a hole) or round the outside of it (a boss). Its own
    /// setting, because hole profiles made before there was a choice were all inside.
    #[serde(default = "default_inside")]
    pub hole_side: Side,
    pub climb: bool,
    pub angle: f64,
    pub peck: f64,
    pub spindle: f64,
    pub feed: f64,
    pub plunge_feed: f64,
    /// The previous, larger tool for re-machining operations.
    #[serde(default)]
    pub ref_tool: usize,
    /// Thread pitch (tapping, thread milling).
    #[serde(default = "default_pitch")]
    pub pitch: f64,
    /// Only machine areas steeper than this (degrees).
    #[serde(default)]
    pub slope_min: f64,
    /// Only machine areas flatter than this (degrees).
    #[serde(default = "default_slope_max")]
    pub slope_max: f64,
    #[serde(default)]
    pub cycle: DrillCycle,
    /// Number of passes (3D offset profiling).
    #[serde(default = "default_passes")]
    pub passes: u32,
    /// How far a T-slot cuts into the wall.
    #[serde(default = "default_width")]
    pub width: f64,
    /// Offset (concentric) cut pattern instead of zig-zag.
    #[serde(default)]
    pub offset_pattern: bool,
    /// Angle between radial passes (degrees).
    #[serde(default = "default_angle_step")]
    pub angle_step: f64,
    /// Dwell at the bottom of a hole (seconds).
    #[serde(default)]
    pub dwell: f64,
    /// Closed regions that limit where this operation may cut (empty = no limit).
    #[serde(default)]
    pub containment: Vec<usize>,
    /// Holding tabs (profiling): bridges left at the bottom of the cut so the part stays put.
    #[serde(default)]
    pub tab_shape: TabShape,
    /// Place tabs a distance apart, or a number of them per profile.
    #[serde(default)]
    pub tab_placement: TabPlacement,
    /// Distance between tabs along the profile.
    #[serde(default = "default_tab_spacing")]
    pub tab_spacing: f64,
    /// Tabs per closed profile.
    #[serde(default = "default_tab_count")]
    pub tab_count: u32,
    /// Width of the tab (material left, at its base) and its height above the bottom of the cut.
    #[serde(default = "default_tab_width")]
    pub tab_width: f64,
    #[serde(default = "default_tab_height")]
    pub tab_height: f64,
    /// Only put tabs on straight edges at least `tab_min_straight` long,
    /// between `tab_edge_min` and `tab_edge_max` of them on each.
    #[serde(default)]
    pub tab_straight_only: bool,
    #[serde(default = "default_tab_min_straight")]
    pub tab_min_straight: f64,
    #[serde(default = "default_tab_edge_min")]
    pub tab_edge_min: u32,
    #[serde(default = "default_tab_edge_max")]
    pub tab_edge_max: u32,
    /// How a profile gets down to each depth: straight plunge, or a ramp along the profile.
    #[serde(default)]
    pub entry: EntryKind,
    /// Slope of the ramp (degrees from horizontal).
    #[serde(default = "default_ramp_angle")]
    pub ramp_angle: f64,
    /// How a profile is approached and left: directly, or on arcs tangent to it.
    #[serde(default)]
    pub lead: LeadKind,
    #[serde(default = "default_lead_radius")]
    pub lead_radius: f64,
    /// Regions (closed or open curves) the tool must keep away from, at any depth.
    #[serde(default)]
    pub avoid: Vec<usize>,
    /// How far the tool stays from avoided curves and objects sideways, and above avoided objects.
    #[serde(default = "default_avoid_xy")]
    pub avoid_xy: f64,
    #[serde(default = "default_avoid_z")]
    pub avoid_z: f64,
    /// With several curves (pocketing, profiling): cut each depth level across all of them, or
    /// finish one curve to full depth before moving to the next.
    #[serde(default)]
    pub order: CutOrder,
    /// The order the curves, holes and other features are machined in.
    #[serde(default)]
    pub sort: FeatureSort,
    /// Surface-following operations: cut down to the surface in depth levels of `step_down`
    /// instead of in one pass.
    #[serde(default)]
    pub multi_pass: bool,
    /// 2½ axis: cut down to the part model's surfaces under the tool instead of to `depth`.
    #[serde(default)]
    pub use_model: bool,
    /// Carry the path across holes (in the faces the operation is limited to, and in the model's
    /// surfaces with `use_model`) instead of lifting over them or going down into them.
    #[serde(default = "default_true")]
    pub span_holes: bool,
    /// Pocketing: clear each level along a spiral (round at the centre, morphing to the pocket's
    /// shape) instead of ring by ring. Out from the centre on one level, back in on the next.
    #[serde(default)]
    pub spiral: bool,
    /// Go down to every level with the entry method (ramp or helix); off: only into the first
    /// level, straight down after that.
    #[serde(default = "default_true")]
    pub entry_each_level: bool,
}

/// The order features (curves, holes) are machined in.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FeatureSort {
    #[default]
    AsPicked,
    Shortest,
    LowerLeft,
    LowerRight,
    UpperLeft,
    UpperRight,
    CenterOut,
    OutsideIn,
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
}

impl FeatureSort {
    pub const ALL: [FeatureSort; 12] = [
        FeatureSort::AsPicked,
        FeatureSort::Shortest,
        FeatureSort::LowerLeft,
        FeatureSort::LowerRight,
        FeatureSort::UpperLeft,
        FeatureSort::UpperRight,
        FeatureSort::CenterOut,
        FeatureSort::OutsideIn,
        FeatureSort::LeftToRight,
        FeatureSort::RightToLeft,
        FeatureSort::TopToBottom,
        FeatureSort::BottomToTop,
    ];
    pub fn label(self) -> &'static str {
        match self {
            FeatureSort::AsPicked => "As picked",
            FeatureSort::Shortest => "Shortest rapids",
            FeatureSort::LowerLeft => "From lower left to upper right",
            FeatureSort::LowerRight => "From lower right to upper left",
            FeatureSort::UpperLeft => "From upper left to lower right",
            FeatureSort::UpperRight => "From upper right to lower left",
            FeatureSort::CenterOut => "From the centre out",
            FeatureSort::OutsideIn => "From the outside in",
            FeatureSort::LeftToRight => "Left to right",
            FeatureSort::RightToLeft => "Right to left",
            FeatureSort::TopToBottom => "Top to bottom",
            FeatureSort::BottomToTop => "Bottom to top",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CutOrder {
    LevelFirst,
    #[default]
    DepthFirst,
}

impl CutOrder {
    pub const ALL: [CutOrder; 2] = [CutOrder::LevelFirst, CutOrder::DepthFirst];
    pub fn label(self) -> &'static str {
        match self {
            CutOrder::LevelFirst => "Level first (each depth on every curve)",
            CutOrder::DepthFirst => "Depth first (finish each curve in turn)",
        }
    }
}

pub fn default_avoid_xy() -> f64 {
    6.0
}
pub fn default_avoid_z() -> f64 {
    25.0
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EntryKind {
    #[default]
    Plunge,
    Ramp,
    Spiral,
}

impl EntryKind {
    pub const ALL: [EntryKind; 3] = [EntryKind::Plunge, EntryKind::Ramp, EntryKind::Spiral];
    pub fn label(self) -> &'static str {
        match self {
            EntryKind::Plunge => "Plunge",
            EntryKind::Ramp => "Ramp along the path",
            EntryKind::Spiral => "Spiral (helix)",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LeadKind {
    #[default]
    None,
    Arc,
}

impl LeadKind {
    pub const ALL: [LeadKind; 2] = [LeadKind::None, LeadKind::Arc];
    pub fn label(self) -> &'static str {
        match self {
            LeadKind::None => "None",
            LeadKind::Arc => "Tangent arcs",
        }
    }
}

pub fn default_ramp_angle() -> f64 {
    5.0
}
pub fn default_lead_radius() -> f64 {
    5.0
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TabShape {
    #[default]
    None,
    Rectangular,
    Triangular,
}

impl TabShape {
    pub const ALL: [TabShape; 3] = [TabShape::None, TabShape::Rectangular, TabShape::Triangular];
    pub fn label(self) -> &'static str {
        match self {
            TabShape::None => "No tabs",
            TabShape::Rectangular => "Rectangular",
            TabShape::Triangular => "Triangular",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TabPlacement {
    #[default]
    Spacing,
    Count,
}

impl TabPlacement {
    pub const ALL: [TabPlacement; 2] = [TabPlacement::Spacing, TabPlacement::Count];
    pub fn label(self) -> &'static str {
        match self {
            TabPlacement::Spacing => "By spacing",
            TabPlacement::Count => "By count",
        }
    }
}

pub fn default_tab_spacing() -> f64 {
    100.0
}
pub fn default_tab_count() -> u32 {
    4
}
pub fn default_tab_width() -> f64 {
    6.0
}
pub fn default_tab_height() -> f64 {
    1.5
}
pub fn default_tab_min_straight() -> f64 {
    25.0
}
pub fn default_tab_edge_min() -> u32 {
    1
}
pub fn default_tab_edge_max() -> u32 {
    3
}

fn default_pitch() -> f64 {
    1.0
}
fn default_slope_max() -> f64 {
    90.0
}
fn default_passes() -> u32 {
    3
}
fn default_width() -> f64 {
    3.0
}
fn default_angle_step() -> f64 {
    3.0
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DrillCycle {
    #[default]
    Standard,
    Deep,
    BreakChip,
    Countersink,
    Bore,
}

impl DrillCycle {
    pub const ALL: [DrillCycle; 5] = [DrillCycle::Standard, DrillCycle::Deep, DrillCycle::BreakChip, DrillCycle::Countersink, DrillCycle::Bore];
    pub fn label(self) -> &'static str {
        match self {
            DrillCycle::Standard => "Standard Drill (G81)",
            DrillCycle::Deep => "Deep Drill (G83)",
            DrillCycle::BreakChip => "Breakchip Drill (G73)",
            DrillCycle::Countersink => "Countersink Drill (G82)",
            DrillCycle::Bore => "Drag Bore (G85)",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum PostKind {
    Haas,
    Fanuc,
    Grbl,
    Mach3,
}

impl PostKind {
    pub const ALL: [PostKind; 4] = [PostKind::Haas, PostKind::Fanuc, PostKind::Grbl, PostKind::Mach3];
    pub fn label(self) -> &'static str {
        match self {
            PostKind::Haas => "Haas",
            PostKind::Fanuc => "Fanuc",
            PostKind::Grbl => "GRBL (hobby router)",
            PostKind::Mach3 => "Mach3",
        }
    }
}

/// A group of operations machined in one clamping, with its own work zero: the point in the
/// model that is X0 Y0 Z0 in its program, the direction of the program's X axis, and the work
/// offset the machine keeps that zero in.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Setup {
    pub name: String,
    /// The work zero in the model's coordinates (mm).
    #[serde(default)]
    pub origin: [f64; 3],
    /// The program's X axis, in degrees from the model's X axis, turned about Z.
    #[serde(default)]
    pub rotation: f64,
    /// The work offset: 54 to 59 (G54 to G59).
    #[serde(default = "default_wcs")]
    pub wcs: u32,
}

fn default_wcs() -> u32 {
    54
}

impl Setup {
    pub fn new(name: &str, origin: [f64; 3]) -> Setup {
        Setup { name: name.into(), origin, rotation: 0.0, wcs: 54 }
    }
    /// A point of the model in this setup's program coordinates (mm).
    pub fn to_work(&self, p: [f64; 3]) -> [f64; 3] {
        let (sn, cs) = self.rotation.to_radians().sin_cos();
        let (dx, dy) = (p[0] - self.origin[0], p[1] - self.origin[1]);
        [dx * cs + dy * sn, dy * cs - dx * sn, p[2] - self.origin[2]]
    }
    pub fn wcs_code(&self) -> String {
        format!("G{}", self.wcs.clamp(54, 59))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Job {
    pub units: Units,
    pub stock: Stock,
    pub material: usize,
    pub tools: Vec<Tool>,
    pub regions: Vec<Shape>,
    pub ops: Vec<Operation>,
    pub post: PostKind,
    /// Clearance height above the stock top for transfers.
    pub clearance: f64,
    pub part_path: Option<String>,
    pub max_spindle: f64,
    /// Travel between cuts just above what earlier operations left of the stock, instead of
    /// always above the full stock.
    #[serde(default = "default_true")]
    pub stock_aware: bool,
    /// Where the program's X0 Y0 Z0 is, in the model's coordinates (mm). Toolpaths are made in
    /// model coordinates; the G-code is written relative to this point.
    #[serde(default)]
    pub origin: [f64; 3],
    /// Collet nuts / tool holders. `default_holder` holds every tool that does not name its own.
    #[serde(default)]
    pub holders: Vec<Holder>,
    #[serde(default)]
    pub default_holder: usize,
    /// The setups, in machining order. Every operation belongs to one (`Operation::setup`). A job
    /// from before setups existed has none: it is one setup with its zero at `origin`.
    #[serde(default)]
    pub setups: Vec<Setup>,
    /// The machine's name (for the operator; the post decides the G-code).
    #[serde(default)]
    pub machine: String,
}

impl Job {
    /// The setups as they are machined: the job's own, or the single one of an older job.
    pub fn setup_list(&self) -> Vec<Setup> {
        if self.setups.is_empty() {
            vec![Setup::new("Default", self.origin)]
        } else {
            self.setups.clone()
        }
    }
    /// The setup an operation is machined in (one that names a setup that is gone: the last).
    pub fn setup_index(&self, op: &Operation) -> usize {
        op.setup.min(self.setups.len().max(1) - 1)
    }
    /// The holder a tool sits in: its own, else the job's default one.
    pub fn holder_of(&self, tool: &Tool) -> Option<&Holder> {
        tool.holder.and_then(|i| self.holders.get(i)).or_else(|| self.holders.get(self.default_holder))
    }
}

fn default_true() -> bool {
    true
}
