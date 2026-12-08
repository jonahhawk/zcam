# ZCAM — mechanics sheet

Rebuilt from RhinoCAM 2023 for Rhino 8 (`RhinoCAM 2023 For Rhino8.0.rhp`, sha256 35fb2d85…), its
installed data files (`C:\ProgramData\MecSoft Corporation\RhinoCAM 2023 for Rhino 8.0`) and its saved
preferences. Addresses are in the plugin DLL. "Estimated" means the value was searched for and not found.

## Feeds & speeds (function 0x1803d9d50, 0x1803d9c80, dialog init 0x1803d96f0)

| Rule | Value | Source |
|---|---|---|
| Spindle RPM | `int(SurfaceSpeed × K / (π × ToolDiameter))` | 0x1803d9d50 |
| K (metric: m/min & mm) | 1000 | float at 0x180a95900 |
| K (inch: ft/min & in) | 12 | float at 0x1809b1748 |
| π | 3.141592653589793 | double at 0x180a957a8 |
| Cut feed | `Flutes × ChipLoad × RPM` | 0x1803d9c80 |
| Diameter when the tool has none | 10 mm / 0.25 in | 0x1803d96f0 (0x180a958c0, 0x180a00f48) |
| Max spindle forced to ≥ | spindle × 1.25 | 0x18054e4e0 (double 0x18095dc48) |
| Feed kinds stored | Cut, Plunge, Approach, Engage, Retract, Transfer, Departure | 0x18054e4e0 |
| Transfer / first-motion / bottom-Z feed factors | 100 % | 0x18054e4e0 |
| Plunge feed | 30 % of cut feed | **estimated** (saved prefs show Plunge = 2× Cut on this PC; a 30 % plunge is the safer default) |
| Drill feed | Flutes = 1 × drilling chip load × RPM | materials table `DRILLING` rows |

Surface speed / chip load per material: `Materials\FeedsSpeedsDataMM.xml` (46 materials; MILLING and
DRILLING rows for CARBIDE and HSS) — copied into `src/data_tables.rs`.

## Tool library
Standard metric tools from `Data\DefaultMetricTools.csv` (ball, flat, corner-radius, drills up to 30 mm),
copied as numbers into `src/data_tables.rs`. Cutter profile: flat (r_c = 0), ball (r_c = R),
corner radius (r_c given).

The imperial library (`TOOL_LIBRARY_INCH`) is not from the original: it is a set of common
fractional-inch sizes (end mills and ballnose 1/32"–1", drills 1/16"–1/2" by 64ths and up to 1",
corner-radius mills, 90° and 60° V-carving bits, 30° engraving bits) with flute length
2.5 × diameter. The V-carving and engraving bits were added to the metric library as well.
New jobs start in inches with the Mach3 post (`data::starter_job`).

Both libraries also have four-flute finishing end mills and T-slot cutters. Every tool has a category
(`Tool::category`, `TOOL_CATEGORIES`): Flat / Roughing, Flat / Finish, Ball, V-Groove, T-Slot, Carving,
Engraving, Corner Radius, Drill. A tool without one of its own gets it from its type and size
(`Tool::category_for`): flat mills with three or more flutes finish and the others rough; ball mills
up to 1/8" (3.2 mm) are carving tools (there is no tapered-ball shape); V-bits of 30° or less engrave,
wider ones are V-groove. The catalog lists the library by category, each from the smallest tool up.

## Simulation
Two stock models to switch between. The height map (Z-map, a single-direction dexel model) suits
plain 3-axis work but cannot show undercuts (T-slots) or what is below a floor; `sim::Quality` sets
how fine it is (320 / 640 / 1100 / 2200 cells along the longest side). The solid model (tri-dexel,
see "Solid simulation" below) shows both and is what the app and the plug-in start with.
`sim::Player` plays the toolpaths by machining time at the programmed feeds (so a speed factor of 1
is the real cutting speed), by a number of moves, or by distance, stopping part-way along a move. Switching a job's units
(`data::set_units`) exchanges standard tools for the nearest size of the other library; lengths
are always stored in mm.

## Operations kept (from the plugin's "Starting … ***" log banners, strings at 0x180a1a450…0x180a28b00)
2½ axis: Facing, Profiling, Pocketing, Engraving; Hole: Drilling; 3 axis: Horizontal Roughing,
Parallel Finishing. Left out to keep it simple: 4/5-axis, turning, V-carve, thread milling, plunge roughing,
radial/spiral/pencil finishing, re-machining, feature-based machining.

| Operation | Defaults used here |
|---|---|
| Facing | depth 0.5 mm, stepover 70 % (estimated), runs off the stock by the tool radius |
| Profiling | outside, climb, step-down 2 mm (estimated) |
| Pocketing | concentric offsets, stepover 50 % (estimated), centre-out |
| Spiral Pocketing | the same rings joined by spiral turns (our own design, below) |
| Engraving | on the outline, depth 0.5 mm (estimated) |
| Drilling | peck 3 mm → G83, otherwise G81; R plane = top + 2 mm (estimated); G80 after |
| Horizontal roughing | linear (zig-zag) cut pattern, step-down 3 mm, stepover 50 %, leave 0.5 mm (estimated) |
| Parallel finishing | zig-zag along X, stepover 10 % (estimated), follows the drop-cutter surface |
| Clearance | stock top + 5 mm (estimated) |
| Machining tolerance | 0.01 mm metric / 0.001 in (saved prefs `DefMopTolMetric`, `DefMopTolEnglish`) |

## Display (saved preferences `PreferenceSettings`)
Stock 255,155,0 · cut stock 200,200,200 · cut 0,255,255 · rapid 255,0,0 · plunge 255,255,0 ·
engage/retract 255,0,255 · tool flutes 255,204,0 · part hidden while simulating (`HidePartInSimulation=1`).

## G-code posts (`Posts\MILL\SPM\Haas-MM.spm`, `GRBL-MM.spm`)
* Haas/Fanuc: `%`, `O0001`, sequence numbers `N`, `G40G49G80`, tool change
  `(Tool Diameter = … Length = … )`, `G21T#M6`, `G54`, `S…M3`, `G90G0X…Y…`, `G43Z…H#`; end `M30`, `%`.
  3 decimals metric, 4 inch; feed 1 decimal; modal G-codes and feeds; canned cycles G81/G83/G80.
* GRBL: `%`, `G21`, `G90`, `M6T#`, `M3 S…`, no sequence numbers, spaces between words, end
  `G0 X0 Y0`, `M30`. Drill cycles are written as plain moves.
* Mach3: after a tool change (and so at the start) `G53 G00 Z-0.5` (machine Z, just below the top of the
  travel), then XY of the start, then down to the clearance height (`post::MACH3_TRAVEL_Z`). The machine
  may have been parked anywhere by an end-of-program routine.
* Spindle clamped to the job's max spindle (GRBL post high value 20000 RPM).

## Own choices for speed and simplicity
* 3-axis machining uses a height map of the part (≈450 cells across the stock) and a drop-cutter
  dilation per tool, computed in parallel.
* Simulation is a Z-map of ≈320 cells across the stock.
* Rapid rate for the time estimate: 5000 mm/min (estimated).

## All 2½ axis, hole and 3 axis operations (round 2)
Names come from the plugin's menu strings in `MILLResourceENU.dll` ("2-1/2 Axis Re-Machining",
"&Chamfering", "&V-Carving", "Slot Machining", "T-Slot Machining", "Saw Machining", "&Tapping",
"Hole Profiling", "&Hole Pocketing", "&Thread Milling", "3 Axis Horizontal Re-Roughing",
"3 Axis Plunge Roughing / Re-Roughing", "3 Axis Horizontal Finishing", "3 Axis Radial Machining",
"3 Axis Spiral Machining", "3 Axis Pencil Tracing", "&Valley Re-Machining", "3 Axis Clear Flats",
"3 Axis Curve Machining", "3 Axis Between 2 Curves", "3D Offset Pocketing", "3D Offset Profiling",
"3 Axis Projection Pocketing") and the drill-type strings ("Standard Drill", "Deep Drill",
"Breakchip Drill", "Countersink Drill", "Drag Bore"). How each one builds its path is our own design:

| Operation | How the path is made |
|---|---|
| 2½ Axis Re-Machining | pocket rings of the small tool kept only near material the previous (larger) tool could not reach (exact distance transform) |
| Chamfering | V-bit tip on the edge, depth = chamfer width ÷ tan(half angle) |
| V-Carving | rings at distance d from the outline at depth d ÷ tan(half angle), capped at max depth, deepest first |
| Slot Machining | slot centre line (or outline), back and forth, one step down at each end |
| T-Slot Machining | side passes at the slot depth stepping into the wall (the solid simulation model shows the undercut; the height map cannot) |
| Saw Machining | straight edges of the regions, alternating direction per step down |
| Drilling cycles | G81 standard, G83 deep (peck), G73 chip break, G82 countersink (dwell), G85 bore |
| Tapping | G84, feed = RPM × pitch; tap speed 500 RPM (estimated) |
| Hole Profiling | helix down the wall at the step-down per turn, one flat turn at the bottom |
| Hole Pocketing | spiral out from the centre at each level, then a full circle |
| Thread Milling | from the bottom, arc out, climb up one pitch per turn |
| Horizontal (Re-)Roughing | zig-zag or offset (concentric) rings per level; re-roughing only where the previous tool's tip could not go |
| Plunge (Re-)Roughing | grid of straight plunges to the surface |
| Horizontal Finishing | waterline contours of the tool-tip surface per Z step, optional "steeper than" limit |
| Parallel Finishing | optional "flatter than" limit |
| Radial / Spiral Machining | rays every 3° / Archimedean spiral, following the surface |
| Pencil Tracing | where the tool-tip surface folds by more than 25° (estimated) |
| Valley Re-Machining | areas where the larger tool's envelope stays 0.02 mm (estimated) above the part |
| Clear Flats | flat levels (slope < 0.5°, at least one tool footprint of cells), zig-zag at each level |
| Curve / Between 2 Curves | region outlines (or blends between two) projected onto the surface |
| 3D Offset Pocketing / Profiling, Projection Pocketing | region offsets or zig-zag rows projected onto the surface |

## Holding tabs (profiling)
Not from the original's code: tabs are our own design. The tool stays `tab_height` above the bottom of
the cut for the tab width plus the tool diameter (so a tab of the full width is left), rising and
plunging vertically for rectangular tabs and ramping to a point for triangular ones. Tabs are placed
evenly along each profile by spacing or by count; with *only on straight edges* they go on straight
runs of the tool path at least `tab_min_straight` long, between `tab_edge_min` and `tab_edge_max` per edge.

## Profile entry and leads
Our own design. *Ramp*: the tool starts at the previous depth and descends along the profile at the ramp
angle, goes once round at depth, then over the ramped stretch again to clear it. *Tangent arcs*: a quarter
circle into the start point and one out of the end point, on the side away from the part; the radius is
halved (twice at most) when the full arc would come closer to the part than the profile does, and the
operation warns when no arc fits.

## Avoid areas
Our own design. Each operation can list regions (curves) and, from the Rhino plug-in, a mesh of 3D objects
to keep away from. `Limit::avoid_map` turns them into a grid of the lowest allowed tool-tip height within
tool radius + `avoid_xy` of them: for an object, its top + `avoid_z`; for a curve, the top of the stock (or
of the operation, if that starts higher) + `avoid_z`. Zero is obeyed. The finished path is clipped against
the grid like a boundary. Where a stretch is left out for an avoided area alone, the tool crosses straight
over at the height that area asks along the way (never below the stock top), not at the clearance height;
the clearance height is only raised when an avoided area asks for more than it.

## Spans over holes in boundary faces
Our own design. When an operation is limited to faces (`Limit::faces`) and those faces have holes, the tool
does not lift to cross them. A hole is whatever is off the faces and cannot be reached from the edge of the
map (flood fill in `Limit::build`). In `clip`, a path that runs off the faces into a hole and comes back
onto them is kept as `MoveKind::Span` moves: same XY, at the height of the straight line between the two
edge points, or the path's own height where that is higher (so a 3D path still rides over anything standing
in the hole). Paths not made against the part (2D operations, facing) are checked against the tool-tip
height map of the part; a span that would go below it is not made and the tool lifts as before. A path that
ends over a hole, leaves the containment curves or enters an avoided area there also lifts. Spans are feed
moves (G1 at the cutting feed), counted as cutting in time and length, drawn in their own colour (move
code 4; `color_span` in the plug-in).

## Feature order, entries, cut order, depth levels
Our own design. `sort_features` orders an operation's regions before it runs (shortest = nearest neighbour
from the lower left, then 2-opt). `Builder::descend` replaces a plunge by a helix beside the entry point
(where a `Room` test allows one) or a ramp back and forth along the start of the path. Level first on
feature-by-feature operations runs the operation once per level, one level deep. `in_levels` repeats a
surface-following path held one step lower each time, keeping only what still has further down to go.

## Travel heights over machined stock
Our own design. `toolpath::lower_links` runs after all toolpaths are generated: it cuts a stock height map
(the simulation's Z-map) with each operation in turn and, before applying an operation, rewrites its plain
links (up to the clearance height, across, down) to the highest stock or part height within the tool radius
+ two cells + 0.5 mm of the way, plus the job clearance.

## Staying down between cuts
Our own design. The tool does not lift between depth levels where the way is known to be clear
(`Builder::link_down`): it feeds straight across at the height it is at, then goes down by the entry move.
* Facing: every level runs back the way the last one came (the rows end off the stock).
* Pocketing: from the last ring of a level straight to the first ring of the next, inside the pocket.
* Profiling / engraving: down where the level ended. A ramped level starts where the last one ended
  (its tabs stay put); with leads, a straight cut from the end of the lead out to the start of the lead in;
  open curves are cut back the other way.
* Horizontal roughing and finishing, and the surface-following operations (`hop`, `hop_into`): across
  wherever the tool tip may be at its present height all the way.
* Zig-zag roughing picks its next run by nearness (of the few nearest, one it can reach without lifting,
  straight or round one corner), so it clears one side of the part before the other.
Not for re-machining (what the previous tool left in the way is not known): those keep their lifts, lowered
by `lower_links`. Not for surface-following operations cut in depth levels (`in_levels`) either.

## Spiral pocketing (and the offset roughing pattern)
Our own design. `spiral_chains` joins the offset rings: where a ring lies around exactly one ring of the
level before (same way round), `spiral_turn` makes one turn between them: every point of the outer ring
pulled back towards its nearest point on the inner ring by the share of the turn still to come. A chain is
cut as once round its innermost ring, one turn per ring, once round the last; the path has the shape of the
boundary and never steps sideways. Rings that cannot be joined (lobes, the far side of an island, a turn
that would leave the pocket) start a chain of their own. Horizontal roughing's offset pattern uses the same.

Spiral Pocketing itself first tries a round spiral (`morph_spirals`, after Bieterman and Sandstrom's
curvilinear spiral): a smooth hill is laid over the area the tool's centre may be in (Poisson's
equation, zero at the wall, solved on a grid of about 220 cells with the wall placed between nodes
where it really is). Its level lines are round near the top and take the wall's shape near the wall.
Lines are picked from the wall inwards, each as far in as it can be with every point of it within a
stepover of the line before, and the line before within 2.5 stepovers of it (the allowance is for
the corners the inner line rounds off; never more than 0.95 of the tool's diameter). The path starts
at the top of the hill, slides from each line to the next over one lap, and ends with a lap of the
wall; laps start beside the middle of the wall's longest straight side. A long narrow middle is cut
as one loop instead of many thin turns.

The same builder (`Hill::branch`) also makes an offset spiral: the hill is then simply the depth inside
the wall, so its level lines are the wall's offsets and the spiral starts as a thin loop round the
pocket's middle line. Per pocket, the round spiral is used unless it is more than 1.3 times as long as
the offset one (arms, as in an L, which the round one could only creep along). Where the level lines
part further in (two rooms joined by a neck), each lobe is spiralled out on its own as a separate
path, small ones first, and the last one carries on outwards round them all; the paths are linked by
the usual stay-down move. Each candidate is checked for coverage (`spiral_covers`: every place the
tool's centre may be is within a tool radius of the path). Only pockets with islands, or where both
candidates fail, get the ring spiral above.

## Depth from the model (2½ axis "Use model")
Our own design. Profile, Engrave, Pocket, Spiral Pocket, 2D re-machining, Slot, Hole Pocket and Hole
Profile can take their depth from the part instead of a set depth (`Operation::use_model`). The path is
made as usual, in levels, right down to the bottom of the stock; `follow_model` then holds every cutting
move up at the lowest tool-tip height over the part (the drop-cutter map, so nothing is gouged). A
stretch of a level along which the level before already reached the surface everywhere is left out, so
each area is cut down to its own surface and no further; where a kept level crosses an area that is
already finished, the tool rides on that surface instead of lifting.

With `span_holes` (on by default), `close_holes` first closes the holes in the part's height map, each
cell taking the height of the nearest cell of the hole's rim, and moves that ride on a closed-over cell
are `Span` moves. A hole is an opening with no surface under it that the part encloses (any size), or a
pit, with or without a bottom, narrower than 1.5 tool diameters with higher ground all round it. The
same setting turns the spanning of holes in boundary faces on and off.

## Setups and work zero
A job is one machine, post, stock and set of fixtures, and one or more setups (`Job::setups`). A setup
is a group of operations (`Operation::setup`) with its own work zero: `Setup::origin`, the point of the
model (mm) that is X0 Y0 Z0 in its program; `Setup::rotation`, the direction of the program's X axis in
degrees from the model's, turned about Z; and `Setup::wcs`, the work offset (G54 to G59). A new setup's
zero is the model's 0,0,0. The axis can only turn about Z: toolpaths are always made with the tool along
the model's Z, so a setup cannot tilt the part.

Toolpaths, the simulation and the display stay in model coordinates; only `post` uses the work zero
(`Setup::to_work`), for every position it writes (not for lengths such as peck depths, and not for
Mach3's machine-coordinate G53 lift). `post` writes the setups in order: a `(Setup n: name)` comment
when there is more than one, the work offset (always for Haas and Fanuc; for GRBL and Mach3 once any
setup uses another than G54), then the setup's operations. Between two setups the spindle stops, the
tool lifts, and the program waits (`M0`) for the part to be set up again; the next setup starts with a
full tool call. `post_setups(.., Some(i))` writes one setup as a program of its own; the `generate`
command answers with both (`gcode`, and `gcode_setups` for a file per setup).

A job saved before setups existed has none: it is one setup with its zero at the old `Job::origin`
(`Job::setup_list`; the plug-in turns it into a real setup when it loads the job).

In the plug-in the Operations tab is the job's tree: machine, post, stock, fixtures, then each setup
with its **Work Zero** as the first item and its operations after it. The plug-in keeps `Job::ops`
listed setup by setup (`CamSession.NormalizeSetups`), so the list, the simulation and the program all
run in the same order. Each work zero is drawn as three short axes; `ZCAMSetOrigin` picks the zero of
the setup being worked in. A flat drawing (curves only, no part) has no height of its own, so the
plug-in puts the top of its stock at the first setup's zero Z (plus the extra on top), and operations
that start at the stock's top follow it there.

Fixtures (`rhino_fixtures` in the plug-in's job, picked with `ZCAMPickFixtures`) are objects every
operation keeps away from: they are added to each operation's own avoid objects.

## Job offsets in the plug-in
Stock margin, extra stock on top and the avoid clearances of new operations belong to the job
(`rhino_offsets`, mm, zero allowed), shown in the Job tab. The Settings tab's values are only copied in
when a job has none yet (a new job, or one from an older version).

## Parallel finishing stays on the part
Without limit regions the tool's centre stays over the part as seen from above (rows are cut to the part's
outline, not the stock's). With limit regions, travel at the clearance height no longer visits the ends of
rows that were clipped away (`clip`), so the operation starts and ends above its first and last cut.

## Solid simulation (tri-dexel), switchable with the height map
Our own design (`dexel.rs`); the simulation runs on either model (`sim::Model`, the "Model" choice
by the playback controls, `"model": "TriDexel"` for the plug-in). The height map stays for speed
and for the stock-aware link lowering; the solid model is what shows undercuts and through holes.
* The stock is three grids of rays, along X, Y and Z, through the middles of the cells of one grid
  (200 / 320 / 480 / 720 rays across the longest side by quality, at least 6 layers in Z). Each ray
  keeps the stretches of it that are still material, and at each end the normal of the surface
  that made it.
* A cutter is a few convex pieces: discs/shafts (end mill, drill, the disc and neck of a T-slot
  cutter), a ball, a cone (V-bit), a rounded corner. For each ray a move can reach, the stretch
  inside each swept piece is worked out and taken off the ray. Discs and balls are exact for any
  straight move; cones and rounded corners are exact on level moves, and a sloped move is cut into
  level pieces at most half a cell apart in height. All rays of a batch of moves are cut in bands
  across the processor's cores.
* The surface is drawn by dual contouring: one point per grid cell the surface passes through,
  placed (least squares, kept inside the cell) where the tangent planes of the crossings on the
  cell's edges meet, which keeps corners and edges sharp; one quad per grid edge the surface
  crosses. A corner takes its cell's average normal where the surface is smooth and the crossing's
  own normal at an edge. Detail thinner than a cell can be lost in the drawing (not in the rays).
* The surface is kept in blocks of 24 cells; a move marks the blocks its box touches and only those
  are redrawn. The app draws them on the graphics card (`glview.rs`: depth buffer, lighting per
  pixel); the plug-in gets them as packed triangles and makes Rhino meshes, lit per corner.
* Tool kind "T-Slot / Keyseat Cutter": diameter, cutter thickness (`flute_len`) and neck diameter
  (`neck_dia`, 40% of the diameter when not set). Toolpaths and the height map treat it as a flat
  cutter of its diameter; only the solid model knows about the neck.

## Tool shape, shank and holder; who cut what
- A tool is flutes (up to `flute_len`), shank (`shank_dia`, 0 = the cutter's diameter; a T-slot
  cutter's neck) and a holder above `length`, which is the stick-out below the holder's nose.
  A holder (`Job::holders`) is a taper from `nose_dia` to `body_dia` over `nose_len`, then a
  cylinder `body_len` long. `Job::default_holder` holds every tool whose `holder` is not set.
- Every cut surface carries a tag: 0 the stock's own face, else the operation's place in the job
  plus one (32767: not known), plus 32768 (`RUB`) where the shank or the holder made or touched
  it. Solid model: the 7th number of each vertex. Height map: `tag` / `tagb` (16-bit, base64)
  beside the heights, in the whole grid and in every patch.
- Solid model (`dexel.rs`): the cutter's pieces have a zone. Shank and holder pieces cut like
  the flutes but tag what they leave with `RUB`. A wall the flutes cut on an earlier, shallower
  pass is marked too when the shank later slides along it (within 0.01 mm, level rays only),
  and keeps the operation that cut it. The holder's taper is swept as 6 steps, and only on
  moves that bring its nose below the top of the stock.
- Height map (`sim.rs`): a cell lowered from above the flutes' reach is tagged `RUB` (the shank
  ploughed through), and with a shank as wide as the cutter the cells within 1.5 cells outside
  the cut that stand higher than the flutes reach are tagged too (the top of the rubbed wall).
  The holder is not checked in the height map.
- Plug-in display: `ToolShape` makes the same outline for the Tools tab (to scale) and for the
  tool drawn while a simulation plays (a drill is drawn with a 118 degree point; the simulation
  cuts it flat). `StockColors` turns tags into colours: stock, cut (or a colour per operation,
  hues a golden angle apart), rub. Every colour is "#RRGGBBAA"; the stock's transparency slider
  multiplies the alpha of the stock's vertex colours. The part's objects are hidden by culling
  them in the conduit, only while the ZCAM window is open.

## Side of the curves for every profiling operation
- Profiling: outside, inside or on (`side`). Chamfering, T-slots and 3D offset profiling: outside
  or inside (`side`; "on" counts as outside). 3D offset profiling inside runs its passes inside
  the curves, working out to them.
- Hole profiling has its own `hole_side` (inside unless set), because hole profiles made before
  there was a choice were all inside while their `side` said outside. Outside goes round the
  circle a tool radius (plus stock to leave) off it: down beside it, helix, straight up; the
  direction round is reversed so that climb stays climb.

## Depth from the model: steps between floors
- Beside a step (the tip heights of the 4 x 4 cells round a point differ by more than a cell)
  the tool is held at the highest of those cells instead of the blend between cells: a blend
  let it start down while part of it was still over the higher floor. It leaves up to about
  two cells (stock side / 450 each) on the wall between the floors and never cuts into it.

## Depth from the model: upright walls (replaces "steps between floors" above)
- The model is only known on a grid, so an upright wall is known to within a cell or two. A
  tool exactly touching a wall (the pass along the pocket's own wall) used to be taken as on
  top of it and was lifted: paths climbed walls, and a profile along a wall cut nothing.
- "Use model" now makes its own finer height map from the part mesh (`fine_part_map`: stock
  side / 1400, not finer than tool radius / 18, never coarser than the shared map) and drops two
  tools on it: one two cells thinner (`tip_s`) and one two cells fatter (`tip_g`). Where the two
  differ, a wall is about a tool radius away.
  - Beside the curves being cut (tool centre within radius + stock to leave + 3 cells of them)
    the tool is taken to touch: it stays at `tip_s`. Where the path goes on over a step it is up
    at the step's height 6 cells early (the highest `tip_s` within that distance along the path).
  - Anywhere else the wall is a step inside the pocket: the tool stays at `tip_g`, which leaves
    up to about 4 fine cells on the step's wall and never cuts into it.
- Without a part picked in the Job tab, the operation's boundary surfaces are the model. With
  neither, the set depth is used and the operation warns.

## Pocketing: spiral option, entry at every level
- Spiral pocketing is `spiral` on a Pocket (`OpKind::SpiralPocket` is only read from old jobs;
  the plug-in converts them on load, and it is no longer in `OpKind::ALL`).
- A spiral level is cut out from the centre; the next level starts where that one ended (at the
  wall), goes down there with the entry method and is cut back in to the centre; and so on.
  Going in reverses the cutting direction (climb becomes conventional) on those levels.
- `entry_each_level` (on by default, Pocket and Profile): off, only the first level is entered
  by ramp or helix and the tool goes straight down to the others.

## Depth from the model: pockets and inside profiles take their shape from the model
- With "Use model", Pocketing (plain or spiral) and Profiling on the inside are no longer made
  to the stock's bottom and held up afterwards. `model_levels` makes them level by level, and at
  each level the area is what lies inside the curves and a tool radius clear of everything in
  the model that stands above that level. The rings (or the spiral, or the profile) are the
  offsets of that area, so every floor is cleared up to its own outline and the last pass
  follows the outline.
- Levels: `step_down` at a time from the top, with a level exactly on every flat floor found in
  the model (a height shared by enough level cells for the tool to stand on) and on the lowest
  point inside the curves.
- Walls: exact, from the mesh itself. `geom::Above` is the model above the level seen from
  above (its triangles cut off at the level and laid flat); near the walls the distance to it
  is the true one, so a pocket is as wide as it is modelled and an island keeps its size. The
  height map (cells: stock side / 1400, see `fine_part_map`) only says where the walls roughly
  are, and gives the distances far from them. A model wall within 0.05 mm of the curve counts as
  the curve (the mesh's own tolerance). Without a mesh (a part map only), the old way: 0 to 1
  cell too far from a wall, never into it. Holes closed over are still taken from the map.
- Corners: `geom::contours` gives outlines their sharp corners back (`sharpen`): where two
  straight sides meet inside a grid cell, the outline used to cut across the cell (and the tool
  left that much extra in the corner). All offset outlines get this, with or without a model.
- Spanned holes are closed over in the model first; cuts that ride on a closed hole are marked
  as `Span` moves afterwards (`mark_spans`). Holding tabs are kept for the last level only.
- The other "Use model" operations (engraving, slots, holes, profiles outside or on the curve)
  still use `follow_model`.
- Floors that are not level (sloping, curved, doubly curved): the levels leave steps up to a
  step-down high on them, so a pocket ends with `surface_pass`: its rings once more, riding on the
  model's surface (drop-cutter heights of a tool two cells fatter, so nothing is gouged and it
  stays up beside upright walls), only along the stretches where the surface lies more than
  0.05 mm below the level that was cut there. A pocket with level floors only gets no such pass.
  Stock to leave is left sideways on walls and slopes, not on level ground. Inside profiles
  do not get this pass.
