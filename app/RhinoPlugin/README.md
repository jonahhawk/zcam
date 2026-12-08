# ZCAM for Rhino 8

A Rhino plug-in that machines your surfaces and uses Rhino curves and surface edges as regions,
using the same machining engine as the ZCAM app (all 31 operations, feeds & speeds,
simulation and G-code posts for Haas, Fanuc, GRBL and Mach3).

## Where it is
The finished plug-in is in the **RhinoPlugin** folder of the app
(the app's File menu ▸ "Rhino plug-in…" opens it):

- `RhinoPlugin\zcam-<version>-rh8_35-win.yak` – the installer package (needs Rhino 8.35 or newer).
  Every build gets a new version number, so dropping a rebuilt package onto Rhino updates the plug-in.
- `RhinoPlugin\ZCAM\ZCAM.rhp` – the plug-in itself, with `zcam_core.dll` beside it.

## Install
Easiest: drag the `.yak` file onto the Rhino 8 window, then restart Rhino.
Or drag `ZCAM\ZCAM.rhp` onto Rhino (or Tools ▸ Options ▸ Plug-ins ▸ Install…) and keep
`zcam_core.dll` in the same folder.

## Use
1. Type `ZCAM` to open the window. It has five tabs – **Job**, **Operations**, **Tools**, **Simulate** and **Settings** –
   above the machining buttons, with the same operation icons and explanatory diagrams as the app.
2. Job tab, **Units** – *Metric (mm)* or *Imperial (inch)* for the whole setup: the values you type, the
   tool library (metric or fractional-inch sizes) and the G-code (G21 / G20). Switching exchanges
   the standard tools for the nearest sizes of the other library (10 mm ↔ 3/8", 6 mm ↔ 1/4") and
   recomputes the feeds of the operations using them; tools with your own sizes, the stock and all
   depths stay as they are. The Rhino model's own units do not matter. New jobs start in inches
   with the Mach3 post and 1/8", 1/4", 3/8" and 1/2" tools; once you pick metric, new jobs start metric.
3. Job tab, **Pick part surfaces…** – surfaces, polysurfaces, SubDs or meshes to machine. The stock box
   is fitted around them (change the margin and press **Fit stock** to refit).
4. Operations tab: the machining job as a tree. A job is one machine, post, stock and set of fixtures
   (all set in the Job tab) and one or more **setups**. A setup is a group of operations with its own
   **Work Zero**, always its first item: the point in the model that is X0 Y0 Z0 in the setup's program
   (the model's 0,0,0 until you type or **Pick…** another), the direction of the program's X axis (turned
   about Z) and the work offset (G54 to G59). **＋ Setup** adds a setup; **＋ Operation…** opens the
   gallery (2½ axis, hole and 3 axis) and adds to the setup you are in. ▲ ▼ move an operation (past the
   end of its setup: into the next one) or a setup; **Copy** and **✕** work on either.
   Pick an operation in the tree to edit it; the box at the right switches it on or off (a setup's box:
   all of its operations). The diagram above the settings shows
   how the operation cuts, and changes to explain whichever setting the mouse is on.
5. For operations that need regions or drive curves: **Curves / edges ▸ Pick…** and click curves,
   surface edges or faces (closed curves are regions, open curves are followed). Edges and curves whose
   ends meet are joined into one loop or chain, also when they are picked in several goes; a face gives
   its outline and every hole in it. Circles stay circles, so
   **Circles Ø** can add every hole of a size (or a range of sizes) in one go.
   **Feature order** (every operation that works on curves or holes): as picked, shortest rapids, from any
   corner towards the opposite one, from the centre out or the outside in, left to right, right to left,
   top to bottom, bottom to top.
   **Cut order** (operations that cut several features in depth levels): *Depth first* (the default)
   finishes each feature to full depth before the next; *Level first* cuts each depth on every feature
   before going deeper. Either way the tool lifts to the clearance height to travel between them.
   **Entry** (pocketing, profiling, slots, hole pocketing, horizontal roughing and re-roughing): *Plunge*,
   *Ramp along the path* or *Spiral (helix)*, at the ramp angle, so the tool never plunges into uncut
   material. A helix that has no room becomes a ramp.
   **Cut in depth levels** (V-carving and the surface-following 3 axis operations): work down to the
   surface a step at a time instead of in one pass.
   **Profiling** also has **Lead in / out** (*Tangent arcs* of a given radius, so the tool meets and leaves
   the profile without a dwell mark).
   **Profiling** can leave holding **tabs** at the bottom of the cut, *Rectangular* or *Triangular*, with a
   width and height. Place them *By spacing* (a distance apart) or *By count* (a number per profile), and
   optionally *Only on straight edges* longer than a given length, with a minimum and maximum number per edge.
6. Any operation can be limited: **Boundary Curves ▸ Pick…** (closed curves, edges that form a loop, or faces, drawn green)
   keeps the tool inside them, and **Boundary Surfaces ▸ Pick…** (drawn see-through green) keeps it to the picked surfaces or single faces
   of a polysurface (Ctrl+Shift+click a face). Faces work even without picking a whole part.
7. Tools tab: the job's tools by category, **Add** from the library, and the editor for the selected tool.
   The library is in categories, each from the smallest tool to the largest: Flat / Roughing (two flutes),
   Flat / Finish (four flutes), Ball, V-Groove (90° and 60°), T-Slot, Carving (ball mills up to 1/8"),
   Engraving (30°), Corner Radius and Drill. A tool's **Category** can be changed in its editor.
   **Avoid ▸ Pick…** takes curves or 3D objects (clamps, fixtures) the tool must keep away from, drawn as
   see-through red volumes. The tool's edge stays the *Avoid clearance X/Y* away from them sideways
   (default 1/4 in or 6 mm). Over an avoided object the tool tip stays the *Avoid clearance Z* above its top
   (default 1 in or 25 mm) and the moves between cuts are raised to pass over it; an avoided curve is kept
   clear of at every depth.
   The selections (curves / edges, boundaries, avoid) are together at the top of the operation's settings,
   and the bar under the operations list can be dragged to make the list taller or shorter.
8. Simulate tab: **Play / Pause**, **Restart** and **To end** run the machining on the stock, with the
   tool shown where it is.
   - *By cut speed* plays at the programmed feeds, from 10 % of the real cutting speed up to 100×
     (1× takes as long as the real cut). *By moves* and *By distance* advance a fixed number of
     toolpath moves, or a length of tool travel, per display update.
   - *Model quality* Standard / Medium / Fine / Super fine makes the simulated stock 1×, 2×, 3.4× or 6.9×
     finer: sharper walls and small detail, slower to compute (Super fine has several million cells).
   - The stock is shaded: surfaces are lit by their slope, so walls stand out from floors, and cut
     surfaces get darker the deeper they are, so each level can be told from the next.
9. Settings tab: the colours of selections, toolpaths and the simulation, how see-through boundary
   surfaces and avoid volumes are, and the default offsets (avoid clearances, stock margin) for inch and
   metric jobs. Changes are saved in the document. **Save as global defaults** makes them the starting
   point of new documents and sessions; **Use global defaults** makes the document follow those again.
   The window itself uses Rhino's appearance colours (light or dark).
10. **Generate** draws the toolpaths in the viewports, **Simulate** shows the cut stock,
   **Post G-code…** saves the program (with several setups: all of them in one file, where the program
   stops with M0 between setups, or one file per setup; **Post this setup…** on a setup saves just that one), **Bake** adds the toolpaths as polylines.

**Travel low over machined areas** (Job tab, on by default): the stock is followed as it is cut, by the
operations before and by the earlier levels of the same operation. Between cuts the tool lifts only as far
as needed to clear the highest remaining stock or part surface under it on the way, plus the clearance:
after roughing an area from 2 in down to 0.75 in, later moves cross it 1.25 in lower. Where everything on
the way is already deeper than the operation's own lowest cut (it passes over a pocket it has nothing to do
with), it goes straight across without lifting. An operation still starts and ends at the full clearance
height, and operations with avoid areas, moves off the stock, and operations generated on their own keep
the full height throughout.

Under the buttons, **Show** chooses *All toolpaths*, *Selected only* or *No toolpaths*, and whether the
simulated stock is drawn.
The job follows the model: picked curves, edges and surfaces are read again at every Generate,
Simulate and Post. When you edit, move or delete one of them (or change a setting), the operations
that used it are marked **⟳ needs regeneration** in the list and their toolpaths turn grey until
you generate again. The stock is only refitted when you press **Fit stock**.

Curves and edges are used as seen from above (top view). The job is saved in the .3dm file.

Commands: `ZCAM`, `ZCAMPickPart`, `ZCAMPickRegions`, `ZCAMPickLimit`, `ZCAMPickFaces`, `ZCAMPickAvoid`.

## Rebuild
Run `rhino\build.cmd` (needs Rust and the .NET SDK); it refreshes the RhinoPlugin folder.
