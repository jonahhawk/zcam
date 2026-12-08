using System;
using System.Collections.Generic;
using System.Drawing;
using System.Linq;
using System.Text.Json.Nodes;
using Rhino;
using Rhino.Display;
using Rhino.Geometry;

namespace ZCam
{
    /// <summary>Draws toolpaths, the selections of the selected operation (curves, boundaries, avoid
    /// areas), the simulated stock and the tool in its holder in the viewports, as the Settings tab
    /// says: what is shown, and every colour with its own opacity.</summary>
    public class CamConduit : DisplayConduit
    {
        public static readonly CamConduit Instance = new CamConduit();

        // Move kinds in the engine's order: rapid, plunge, cut, retract, span (across a hole in the boundary faces).
        static readonly string[] KindColors = { "color_rapid", "color_plunge", "color_cut", "color_retract", "color_span" };

        /// <summary>The ZCAM window is open. The model is only ever hidden while it is, so that it
        /// can always be brought back.</summary>
        public bool PanelOpen;

        static bool ShowPaths => CamSettings.Text("show_paths") != "none";

        protected override void CalculateBoundingBox(CalculateBoundingBoxEventArgs e)
        {
            var bb = BoundingBox.Empty;
            foreach (var r in CamSession.Results)
                foreach (var m in r.Moves) bb.Union(m.P);
            if (CamSession.Grid != null) bb.Union(CamSession.Grid.Bounds);
            if (CamSession.Job != null && RhinoDoc.ActiveDoc is RhinoDoc doc)
            {
                CamSession.Overlay(doc, out List<Mesh> boundary, out List<Mesh> avoid);
                foreach (Mesh m in boundary.Concat(avoid)) bb.Union(m.GetBoundingBox(false));
                // Room for the tool and its holder above the highest move.
                if (bb.IsValid && CamSession.Grid != null && CamSession.Tools != null)
                {
                    double tall = 0, wide = 0, inv = 1.0 / CamSession.Scale(doc);
                    foreach (JsonObject tool in CamSession.Tools.OfType<JsonObject>())
                        foreach (var part in ToolShape.Profiles(tool, ToolShape.HolderOf(CamSession.Job, tool)))
                            foreach (var p in part)
                            {
                                tall = Math.Max(tall, p.Z * inv);
                                wide = Math.Max(wide, p.R * inv);
                            }
                    bb.Union(new Point3d(bb.Min.X - wide, bb.Min.Y - wide, bb.Min.Z));
                    bb.Union(new Point3d(bb.Max.X + wide, bb.Max.Y + wide, bb.Max.Z + tall));
                }
            }
            if (bb.IsValid) e.IncludeBoundingBox(bb);
        }

        // The part's objects, looked up again only when the job's list of them changes.
        JsonArray _partNode;
        int _partCount = -1;
        readonly HashSet<Guid> _part = new HashSet<Guid>();

        /// <summary>Leave the part's objects out of the picture when "Model" is unticked.</summary>
        protected override void ObjectCulling(CullObjectEventArgs e)
        {
            if (!PanelOpen || CamSettings.On("show_model") || CamSession.Job == null || e.RhinoObject == null) return;
            var node = CamSession.Job["rhino_part_ids"] as JsonArray;
            if (!ReferenceEquals(node, _partNode) || (node?.Count ?? 0) != _partCount)
            {
                _partNode = node;
                _partCount = node?.Count ?? 0;
                _part.Clear();
                foreach (Guid id in CamSession.PartIds()) _part.Add(id);
            }
            if (_part.Contains(e.RhinoObject.Id)) e.CullObject = true;
        }

        /// <summary>The outline of a region at height z (model units).</summary>
        static List<Point3d> RegionPoints(int index, double inv, double z)
        {
            if (index < 0 || index >= CamSession.Regions.Count) return null;
            var reg = (JsonObject)CamSession.Regions[index];
            var pts = CamSession.Outline(reg).Select(p => new Point3d(p.X * inv, p.Y * inv, z)).ToList();
            if (pts.Count < 2) return null;
            if (CamSession.RegionClosed(reg)) pts.Add(pts[0]);
            return pts;
        }

        static DisplayMaterial Material(string colorKey)
        {
            Color c = CamSettings.Color(colorKey);
            Color solid = Color.FromArgb(255, c);
            double t = CamSettings.Transparency(colorKey);
            return new DisplayMaterial(solid, t) { IsTwoSided = true, BackDiffuse = solid, BackTransparency = t };
        }

        /// <summary>A colour made fainter still (for the toolpaths of operations that are not selected).</summary>
        static Color Faint(Color c) => Color.FromArgb(c.A * 150 / 255, c);

        void DrawOrigin(DrawEventArgs e)
        {
            // Each setup's work zero (X0 Y0 Z0) with its axes, always the same size on screen. The
            // one being worked in is drawn strongest.
            if (CamSession.Job == null || e.RhinoDoc == null) return;
            var setups = CamSession.Setups;
            double toModel = 1.0 / CamSession.Scale(e.RhinoDoc);
            for (int i = 0; i < setups.Count; i++)
            {
                if (!(setups[i]?["origin"] is JsonArray org) || org.Count != 3) continue;
                bool current = i == CamSession.SelectedSetup;
                var o = new Point3d((double)org[0] * toModel, (double)org[1] * toModel, (double)org[2] * toModel);
                double turn = RhinoMath.ToRadians((double)(setups[i]["rotation"] ?? 0.0));
                var x = new Vector3d(Math.Cos(turn), Math.Sin(turn), 0);
                var y = new Vector3d(-Math.Sin(turn), Math.Cos(turn), 0);
                e.Viewport.GetWorldToScreenScale(o, out double pixels);
                double len = pixels > 1e-12 ? (current ? 45.0 : 28.0) / pixels : 1.0;
                int thick = current ? 3 : 1;
                e.Display.DrawLine(new Line(o, o + x * len), Color.FromArgb(230, 40, 40), thick);
                e.Display.DrawLine(new Line(o, o + y * len), Color.FromArgb(40, 200, 40), thick);
                e.Display.DrawLine(new Line(o, o + Vector3d.ZAxis * len), Color.FromArgb(60, 110, 255), thick);
                e.Display.DrawPoint(o, PointStyle.RoundControlPoint, current ? 5 : 3, Color.White);
                e.Display.Draw2dText(setups.Count == 1 ? "X0 Y0 Z0" : $"Setup {i + 1} zero", current ? Color.White : Color.Silver, o, false, 12);
            }
        }

        void DrawPaths(DrawEventArgs e)
        {
            bool onlySelected = CamSession.OnlySelected;
            // The rapid from the end of each operation to the start of the next, at clearance height.
            if (!onlySelected)
            {
                OpResult before = null;
                foreach (var r in CamSession.Results)
                {
                    if (r.Moves.Count == 0) continue;
                    if (before != null)
                    {
                        Point3d a = before.Moves[before.Moves.Count - 1].P, b = r.Moves[0].P;
                        double up = Math.Max(a.Z, b.Z);
                        var link = new[] { a, new Point3d(a.X, a.Y, up), new Point3d(b.X, b.Y, up), b };
                        e.Display.DrawDottedPolyline(link, Faint(CamSettings.Color("color_rapid")), false);
                    }
                    before = r;
                }
            }
            foreach (var r in CamSession.Results)
            {
                if (onlySelected && r.Op != CamSession.SelectedOp) continue;
                bool selected = r.Op == CamSession.SelectedOp;
                var lines = new List<Line>[KindColors.Length];
                for (int k = 0; k < lines.Length; k++) lines[k] = new List<Line>();
                for (int i = 1; i < r.Moves.Count; i++)
                {
                    int k = Math.Min((int)r.Moves[i].Kind, lines.Length - 1);
                    lines[k].Add(new Line(r.Moves[i - 1].P, r.Moves[i].P));
                }
                for (int k = 0; k < lines.Length; k++)
                {
                    if (lines[k].Count == 0) continue;
                    // Out of date (settings or model changed since it was generated): its own colour.
                    Color c = CamSettings.Color(CamSession.StaleOps.Contains(r.Op) ? "color_stale" : KindColors[k]);
                    if (c.A == 0) continue;
                    e.Display.DrawLines(lines[k], selected ? c : Faint(c), selected ? 2 : 1);
                }
            }
        }

        /// <summary>The tool where the simulation is: flutes, shank and holder, each in its colour.</summary>
        void DrawTool(DrawEventArgs e)
        {
            if (!CamSettings.On("show_tool") || !(CamSession.ToolPos is Point3d tip) || e.RhinoDoc == null) return;
            var tools = CamSession.Tools;
            int ti = CamSession.ToolIndex;
            if (tools == null || ti < 0 || ti >= tools.Count || !(tools[ti] is JsonObject tool)) return;
            Mesh[] parts = ToolShape.Meshes(tool, ToolShape.HolderOf(CamSession.Job, tool), 1.0 / CamSession.Scale(e.RhinoDoc));
            string[] keys = { "color_flute", "color_shank", "color_holder" };
            e.Display.PushModelTransform(Transform.Translation(tip.X, tip.Y, tip.Z));
            try
            {
                for (int k = 0; k < parts.Length; k++)
                    if (parts[k] != null && CamSettings.Color(keys[k]).A > 0) e.Display.DrawMeshShaded(parts[k], Material(keys[k]));
            }
            finally
            {
                e.Display.PopModelTransform();
            }
        }

        protected override void PostDrawObjects(DrawEventArgs e)
        {
            DrawOrigin(e);
            // Solid things first, so that they show through what is see-through.
            if (ShowPaths) DrawPaths(e);

            var op = CamSession.SelectedOpJson;
            RhinoDoc doc = RhinoDoc.ActiveDoc;
            bool selections = op != null && CamSession.Job != null && doc != null;
            bool showAvoid = CamSettings.On("show_avoid");
            Color boundaryColor = CamSettings.Color("color_boundary"), avoidColor = CamSettings.Color("color_avoid");
            Color boundaryLine = Color.FromArgb(255, boundaryColor), avoidLine = Color.FromArgb(255, avoidColor);
            if (selections)
            {
                // Curves at the stock top: avoided, boundary, then the machined curves themselves.
                double inv = 1.0 / CamSession.Scale(doc);
                var stock = (JsonObject)CamSession.Job["stock"];
                double z = ((double)stock["min"][2] + (double)stock["size"][2]) * inv;
                if (showAvoid && op["avoid"] is JsonArray avoided)
                    foreach (var n in avoided)
                        if (RegionPoints((int)n, inv, z) is List<Point3d> pts) e.Display.DrawPolyline(pts, avoidLine, 3);
                if (op["containment"] is JsonArray lims)
                    foreach (var n in lims)
                        if (RegionPoints((int)n, inv, z) is List<Point3d> pts) e.Display.DrawPolyline(pts, boundaryLine, 3);
                if (op["regions"] is JsonArray regs)
                    foreach (var n in regs)
                        if (RegionPoints((int)n, inv, z) is List<Point3d> pts) e.Display.DrawPolyline(pts, CamSettings.Color("color_curves"), 3);
            }

            DrawTool(e);

            // The simulated stock, in tiles; its colours already carry the lighting and the transparency.
            if (CamSession.Grid != null && CamSettings.Number("stock_transparency") < 99.5)
                foreach (Mesh m in CamSession.Grid.Meshes) e.Display.DrawMeshFalseColors(m);

            if (!selections) return;
            CamSession.Overlay(doc, out List<Mesh> boundary, out List<Mesh> avoid);
            if (boundary.Count > 0 && boundaryColor.A > 0)
            {
                DisplayMaterial mat = Material("color_boundary");
                foreach (Mesh m in boundary) e.Display.DrawMeshShaded(m, mat);
            }
            if (showAvoid && avoid.Count > 0 && avoidColor.A > 0)
            {
                DisplayMaterial mat = Material("color_avoid");
                foreach (Mesh m in avoid)
                {
                    e.Display.DrawMeshShaded(m, mat);
                    e.Display.DrawMeshWires(m, avoidLine);
                }
            }
        }
    }
}
