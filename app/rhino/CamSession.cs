using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Nodes;
using Rhino;
using Rhino.DocObjects;
using Rhino.Geometry;

namespace ZCam
{
    /// <summary>One toolpath move, in model units. Kind: 0 rapid, 1 plunge, 2 cut, 3 retract, 4 span (over a hole in the boundary faces).</summary>
    public struct CamMove
    {
        public byte Kind;
        public Point3d P;
    }

    public class OpResult
    {
        public int Op;
        public List<CamMove> Moves = new List<CamMove>();
        public List<string> Warnings = new List<string>();
        public double Seconds;
        /// <summary>What the toolpath was computed from (settings, tool, curves, part); see CamSession.Signature.</summary>
        public string Signature;
    }

    /// <summary>
    /// The machining job of the active document: the engine's job (kept as JSON, lengths in mm),
    /// the Rhino objects it machines, and the latest results.
    /// </summary>
    public static class CamSession
    {
        const string Section = "ZCAM";
        /// <summary>The name the plug-in had before it became ZCAM (jobs in older documents).</summary>
        public const string LegacySection = "Simple" + "CAM";
        const string Entry = "job";

        public static JsonObject Job;
        public static JsonObject Catalog;
        public static uint DocSerial;
        public static int SelectedOp = -1;
        public static List<OpResult> Results = new List<OpResult>();
        public static string GCode = "";
        /// <summary>Each setup's own program from the last post: the setup's index, and the G-code.</summary>
        public static List<(int Setup, string Code)> GCodeSetups = new List<(int, string)>();
        /// <summary>The setup being worked in: the selected operation's, or the one selected in the list.</summary>
        public static int SelectedSetup;
        public static string Status = "";
        public static bool OnlySelected => CamSettings.Text("show_paths") == "selected";
        public static event Action Changed;

        public static void NotifyChanged() => Changed?.Invoke();

        /// <summary>Model units → millimetres.</summary>
        public static double Scale(RhinoDoc doc) => RhinoMath.UnitScale(doc.ModelUnitSystem, UnitSystem.Millimeters);

        /// <summary>Millimetres → the units the job shows (mm or inch).</summary>
        public static double UnitFactor => (string)Job?["units"] == "Inch" ? 25.4 : 1.0;
        public static string UnitSuffix => (string)Job?["units"] == "Inch" ? "in" : "mm";

        public static bool Imperial => (string)Job?["units"] == "Inch";

        /// <summary>The units new jobs start in: inches until the user picks metric (remembered by Rhino).</summary>
        public static string PreferredUnits
        {
            get
            {
                try { return ZCamPlugIn.Instance?.Settings.GetString("units", "Inch") == "Mm" ? "Mm" : "Inch"; }
                catch { return "Inch"; }
            }
            set
            {
                try { ZCamPlugIn.Instance?.Settings.SetString("units", value); }
                catch { }
            }
        }

        /// <summary>The standard tool library of the job's units (metric or fractional inch).</summary>
        public static JsonArray Library => (JsonArray)Catalog[Imperial ? "library_inch" : "library"];

        /// <summary>Switch the whole job between metric and imperial: the engine exchanges the standard
        /// tools for the other library's nearest sizes and recomputes the feeds of the operations using them.
        /// Only those parts are taken back, so the Rhino links stored in the job are kept.</summary>
        public static void SetUnits(bool imperial)
        {
            if (Job == null || imperial == Imperial) return;
            var j = (JsonObject)CamEngine.Cmd("set_units", ("job", Job.Copy()), ("units", imperial ? "Inch" : "Mm"));
            Job["units"] = j["units"].Copy();
            Job["tools"] = j["tools"].Copy();
            Job["clearance"] = j["clearance"].Copy();
            var ops = (JsonArray)j["ops"];
            for (int i = 0; i < Ops.Count && i < ops.Count; i++)
                foreach (string key in new[] { "spindle", "feed", "plunge_feed" })
                    Ops[i][key] = ops[i][key].Copy();
            Results.Clear();
            ClearSim();
            GCode = "";
            PreferredUnits = imperial ? "Inch" : "Mm";
        }

        /// <summary>The job's setups, in machining order: groups of operations, each with its own work zero.</summary>
        public static JsonArray Setups
        {
            get
            {
                if (!(Job["setups"] is JsonArray a) || a.Count == 0) NormalizeSetups();
                return (JsonArray)Job["setups"];
            }
        }

        public static JsonObject NewSetup(string name, double x = 0, double y = 0, double z = 0) => new JsonObject
        {
            ["name"] = name, ["origin"] = new JsonArray(x, y, z), ["rotation"] = 0.0, ["wcs"] = 54,
        };

        /// <summary>"Setup 2: H Rough".</summary>
        public static string SetupTitle(int i)
        {
            string name = i >= 0 && i < Setups.Count ? (string)Setups[i]["name"] : "";
            return string.IsNullOrWhiteSpace(name) ? $"Setup {i + 1}" : $"Setup {i + 1}: {name}";
        }

        /// <summary>The setup an operation belongs to.</summary>
        public static int SetupOf(JsonObject op)
        {
            int n = Setups.Count;
            int i = op?["setup"] != null ? (int)op["setup"] : 0;
            return Math.Max(0, Math.Min(n - 1, i));
        }

        /// <summary>The operations of a setup (their places in the job's list), in order.</summary>
        public static List<int> OpsOf(int setup) =>
            Enumerable.Range(0, Ops.Count).Where(i => SetupOf(Ops[i] as JsonObject) == setup).ToList();

        /// <summary>Make the job's setups sound: there is at least one (a job from before setups
        /// existed gets one with its zero at the old program origin), every operation names one,
        /// and the operations are listed setup by setup, the order they are machined and posted in.</summary>
        public static void NormalizeSetups()
        {
            if (Job == null) return;
            if (!(Job["setups"] is JsonArray setups) || setups.Count == 0)
            {
                var old = Job["origin"] as JsonArray;
                bool has = old != null && old.Count == 3;
                setups = new JsonArray(NewSetup("Default", has ? (double)old[0] : 0, has ? (double)old[1] : 0, has ? (double)old[2] : 0));
                Job["setups"] = setups;
            }
            foreach (JsonObject su in setups.OfType<JsonObject>())
            {
                if (!(su["origin"] is JsonArray o) || o.Count != 3) su["origin"] = new JsonArray(0.0, 0.0, 0.0);
                if (su["rotation"] == null) su["rotation"] = 0.0;
                if (su["wcs"] == null) su["wcs"] = 54;
                if (su["name"] == null) su["name"] = "";
            }
            var ops = Ops;
            if (ops == null) return;
            var of = new List<int>();
            foreach (JsonObject op in ops.OfType<JsonObject>())
            {
                int i = op["setup"] != null ? (int)op["setup"] : 0;
                i = Math.Max(0, Math.Min(setups.Count - 1, i));
                op["setup"] = i;
                of.Add(i);
            }
            bool sorted = true;
            for (int i = 1; i < of.Count; i++) if (of[i] < of[i - 1]) sorted = false;
            if (!sorted)
            {
                JsonObject selected = SelectedOpJson;
                var inOrder = ops.OfType<JsonObject>().Select((op, i) => (op, i)).OrderBy(x => (int)x.op["setup"]).ThenBy(x => x.i).Select(x => x.op).ToList();
                ops.Clear();
                foreach (JsonObject op in inOrder) ops.Add(op);
                // The toolpaths were kept by place in the list.
                Results.Clear();
                if (selected != null) SelectedOp = inOrder.IndexOf(selected);
            }
            SelectedSetup = Math.Max(0, Math.Min(setups.Count - 1, SelectedSetup));
        }

        /// <summary>Work zero of a setup (mm): the point in the model that is X0 Y0 Z0 in its program.
        /// Without a setup: of the one being worked in.</summary>
        public static JsonArray Origin(int setup = -1)
        {
            var setups = Setups;
            if (setup < 0) setup = SelectedSetup;
            setup = Math.Max(0, Math.Min(setups.Count - 1, setup));
            return (JsonArray)setups[setup]["origin"];
        }

        /// <summary>The job's fixtures (clamps, vises): objects every operation keeps away from.</summary>
        public static List<string> Fixtures() =>
            Job?["rhino_fixtures"] is JsonArray a ? a.Select(n => (string)n).Where(s => !string.IsNullOrEmpty(s)).ToList() : new List<string>();

        /// <summary>One of the job's own offsets in mm ("stock_margin", "stock_top", "avoid_xy", "avoid_z").
        /// A job that has none yet (a new one, or one from an older version) starts from the Settings
        /// tab's defaults; after that only the Job tab changes it, and zero is a value like any other.</summary>
        public static double Offset(string name)
        {
            if (!(Job["rhino_offsets"] is JsonObject o))
            {
                o = new JsonObject();
                Job["rhino_offsets"] = o;
            }
            if (o[name] == null) o[name] = CamSettings.OffsetMm(name, Imperial);
            return (double)o[name];
        }

        public static void SetOffset(string name, double mm)
        {
            Offset(name);
            ((JsonObject)Job["rhino_offsets"])[name] = Math.Max(0.0, mm);
        }

        public static JsonArray Ops => Job["ops"] as JsonArray;
        public static JsonArray Regions => Job["regions"] as JsonArray;
        public static JsonArray Tools => Job["tools"] as JsonArray;

        public static void Ensure(RhinoDoc doc)
        {
            if (Catalog == null) Catalog = (JsonObject)CamEngine.Cmd("catalog");
            if (doc == null) return;
            if (Job != null && DocSerial == doc.RuntimeSerialNumber) return;
            DocSerial = doc.RuntimeSerialNumber;
            Results.Clear();
            Grid = null;
            GCode = "";
            SelectedOp = -1;
            SelectedSetup = 0;
            GCodeSetups.Clear();
            CamSettings.Load(doc);
            string saved = doc.Strings.GetValue(Section, Entry);
            // Documents saved before the plug-in was renamed keep their job under the old name.
            if (string.IsNullOrEmpty(saved)) saved = doc.Strings.GetValue(LegacySection, Entry);
            // A new file starts with an empty job, whatever its template carries. (A file that is
            // opened has a path, or gets one when it has been read: see Opened.)
            if (_seen.Add(DocSerial) && string.IsNullOrEmpty(doc.Path)) _blank.Add(DocSerial);
            if (_blank.Contains(DocSerial)) saved = null;
            Job = null;
            if (!string.IsNullOrEmpty(saved))
            {
                try { Job = JsonNode.Parse(saved) as JsonObject; } catch { Job = null; }
            }
            if (Job == null)
            {
                // New jobs are in inches, or in the units last chosen in the Job tab.
                Job = (JsonObject)CamEngine.Cmd("new_job", ("units", PreferredUnits));
                Job["rhino_part_ids"] = new JsonArray();
            }
            // Spiral pocketing used to be an operation of its own: it is pocketing with the spiral option.
            foreach (JsonObject op in Ops.OfType<JsonObject>())
                if ((string)op["kind"] == "SpiralPocket")
                {
                    op["kind"] = "Pocket";
                    op["spiral"] = true;
                }
            // Jobs from before holders existed get the standard one.
            if (Job["holders"] == null)
            {
                Job["holders"] = new JsonArray(StandardHolder());
                Job["default_holder"] = 0;
            }
            NormalizeSetups();
            if (Ops.Count > 0) SelectedOp = 0;
            GeomVersion.Clear();
            // A saved job holds the curves as they were: bring them up to date with the model.
            RefreshRegions(doc);
            UpdateStale();
        }

        /// <summary>The library category a tool is listed under: its own, else the one of its type and
        /// size (the engine's rule: `Tool::category_for`).</summary>
        public static string ToolCategory(JsonNode t)
        {
            string own = (string)t["category"];
            if (!string.IsNullOrEmpty(own)) return own;
            switch ((string)t["kind"])
            {
                case "Flat": return (int)t["flutes"] >= 3 ? "Flat / Finish" : "Flat / Roughing";
                case "Ball": return (double)t["dia"] <= 3.2 ? "Carving" : "Ball";
                case "VBit": return (double)(t["angle"] ?? 90.0) <= 30.0 ? "Engraving" : "V-Groove";
                case "TSlot": return "T-Slot";
                case "CornerRadius": return "Corner Radius";
                default: return "Drill";
            }
        }

        public static JsonArray Holders => Job["holders"] as JsonArray;

        /// <summary>A collet chuck to start from (mm), the same as the engine gives a new job.</summary>
        public static JsonObject StandardHolder() => new JsonObject
        {
            ["name"] = "ER20 collet chuck", ["nose_dia"] = 28.0, ["body_dia"] = 34.0, ["nose_len"] = 8.0, ["body_len"] = 45.0,
        };

        public static void Save(RhinoDoc doc)
        {
            // Never one document's job into another (the panel can still hold the last document's
            // boxes when a new one has just been made).
            if (doc == null || Job == null || DocSerial != doc.RuntimeSerialNumber) return;
            doc.Strings.SetString(Section, Entry, Job.ToJsonString());
            _blank.Remove(DocSerial);
        }

        /// <summary>Documents met so far, and those of them that began as new files: what such a
        /// document held when it was made is not its job.</summary>
        static readonly HashSet<uint> _seen = new HashSet<uint>(), _blank = new HashSet<uint>();

        /// <summary>Drop the job in memory: the next look at the document reads or makes its own.</summary>
        public static void Forget()
        {
            Job = null;
            Results.Clear();
            Grid = null;
            GCode = "";
            GCodeSetups.Clear();
            SelectedOp = -1;
            SelectedSetup = 0;
            Status = "";
            SimActive = SimPlaying = SimDone = false;
            NotifyChanged();
        }

        /// <summary>A file has been read into a document: its job is the file's.</summary>
        public static void Opened(RhinoDoc doc)
        {
            if (doc != null)
            {
                _seen.Add(doc.RuntimeSerialNumber);
                _blank.Remove(doc.RuntimeSerialNumber);
            }
            Forget();
        }

        public static JsonObject SelectedOpJson => SelectedOp >= 0 && SelectedOp < Ops.Count ? Ops[SelectedOp] as JsonObject : null;

        // ------------------------------------------------------------------ part and stock

        public static List<Guid> PartIds()
        {
            var ids = new List<Guid>();
            if (Job?["rhino_part_ids"] is JsonArray a)
                foreach (var n in a)
                    if (Guid.TryParse((string)n, out Guid g)) ids.Add(g);
            return ids;
        }

        public static void SetPart(RhinoDoc doc, IEnumerable<Guid> ids)
        {
            Job["rhino_part_ids"] = new JsonArray(ids.Select(g => (JsonNode)g.ToString()).ToArray());
            StockFromModel(doc, Offset("stock_margin"), Offset("stock_top"));
        }

        /// <summary>Triangle mesh of the part surfaces, in mm.</summary>
        public static Mesh PartMesh(RhinoDoc doc) => MeshOf(doc, PartIds().Select(g => g.ToString()));

        /// <summary>Mesh (mm) of objects or single faces, given as "objectId" or "objectId:faceIndex".</summary>
        public static Mesh MeshOf(RhinoDoc doc, IEnumerable<string> keys)
        {
            var all = new Mesh();
            var mp = MeshingParameters.QualityRenderMesh;
            foreach (string key in keys)
            {
                string[] parts = key.Split(':');
                if (!Guid.TryParse(parts[0], out Guid id)) continue;
                RhinoObject obj = doc.Objects.FindId(id);
                if (obj == null) continue;
                GeometryBase g = obj.Geometry;
                if (g is Mesh m)
                {
                    all.Append(m);
                    continue;
                }
                Brep brep = g as Brep;
                if (brep == null && g is Extrusion ex) brep = ex.ToBrep();
                if (brep == null && g is Surface srf) brep = srf.ToBrep();
                if (brep == null && g is SubD sd) brep = sd.ToBrep(SubDToBrepOptions.Default);
                if (brep == null) continue;
                if (parts.Length > 1 && int.TryParse(parts[1], out int fi) && fi >= 0 && fi < brep.Faces.Count)
                    brep = brep.Faces[fi].DuplicateFace(false);
                Mesh[] pieces = brep == null ? null : Mesh.CreateFromBrep(brep, mp);
                if (pieces != null)
                    foreach (Mesh p in pieces) all.Append(p);
            }
            all.Faces.ConvertQuadsToTriangles();
            double s = Scale(doc);
            if (Math.Abs(s - 1.0) > 1e-12) all.Scale(s);
            return all;
        }

        /// <summary>The faces an operation is limited to ("objectId" or "objectId:faceIndex").</summary>
        public static List<string> OpFaces(JsonObject op) =>
            op?["rhino_faces"] is JsonArray a ? a.Select(n => (string)n).Where(s => !string.IsNullOrEmpty(s)).ToList() : new List<string>();

        /// <summary>The 3D objects an operation keeps away from (object ids): its own, and the job's fixtures.</summary>
        public static List<string> OpAvoid(JsonObject op)
        {
            var own = op?["rhino_avoid"] is JsonArray a ? a.Select(n => (string)n).Where(s => !string.IsNullOrEmpty(s)).ToList() : new List<string>();
            foreach (string f in Fixtures()) if (!own.Contains(f)) own.Add(f);
            return own;
        }

        /// <summary>Use a region (curve) as an area the selected operation keeps away from.</summary>
        public static bool AddAvoidToSelectedOp(int index)
        {
            var op = SelectedOpJson;
            if (op == null || index < 0 || index >= Regions.Count) return false;
            if (!(op["avoid"] is JsonArray list))
            {
                list = new JsonArray();
                op["avoid"] = list;
            }
            if (!list.Any(n => (int)n == index)) list.Add(index);
            return true;
        }

        /// <summary>Use a region as a limit for the selected operation (closed curves only).</summary>
        public static bool AddLimitToSelectedOp(int index)
        {
            var op = SelectedOpJson;
            if (op == null || index < 0 || index >= Regions.Count || !RegionClosed((JsonObject)Regions[index])) return false;
            if (!(op["containment"] is JsonArray list))
            {
                list = new JsonArray();
                op["containment"] = list;
            }
            if (!list.Any(n => (int)n == index)) list.Add(index);
            return true;
        }

        static JsonObject MeshJson(Mesh m)
        {
            var verts = new JsonArray();
            foreach (Point3f v in m.Vertices) verts.Add(new JsonArray(v.X, v.Y, v.Z));
            var tris = new JsonArray();
            foreach (MeshFace f in m.Faces)
            {
                tris.Add(new JsonArray(f.A, f.B, f.C));
                if (f.IsQuad) tris.Add(new JsonArray(f.A, f.C, f.D));
            }
            return new JsonObject { ["verts"] = verts, ["tris"] = tris };
        }

        /// <summary>Box stock around the part and the region curves (mm), with a side margin and extra on top.
        /// Flat drawings get `thickness` of stock below them.</summary>
        public static void StockFromModel(RhinoDoc doc, double margin, double top, double thickness = 10.0)
        {
            double s = Scale(doc);
            BoundingBox bb = BoundingBox.Empty;
            foreach (Guid id in PartIds())
            {
                RhinoObject o = doc.Objects.FindId(id);
                if (o != null) bb.Union(o.Geometry.GetBoundingBox(true));
            }
            if (bb.IsValid)
            {
                bb = new BoundingBox(bb.Min * s, bb.Max * s);
            }
            // Only the curves operations cut along count. The job also remembers curves that were picked
            // once and are no longer used; those must not stretch the stock out to wherever they are.
            var used = new HashSet<int>();
            foreach (JsonObject op in Ops)
                if (op["regions"] is JsonArray picked)
                    foreach (JsonNode n in picked) used.Add((int)n);
            // A job with no operations yet: all its curves, so there is a stock to look at.
            bool all = Ops.Count == 0;
            for (int i = 0; i < Regions.Count; i++)
            {
                if (!all && !used.Contains(i)) continue;
                var pts = Outline(Regions[i] as JsonObject);
                // A flat drawing (no part) has no height of its own: the material's top is at the
                // program origin's Z, so the cuts start where the program's Z0 is.
                foreach (var p in pts) bb.Union(new Point3d(p.X, p.Y, bb.IsValid ? bb.Max.Z : (double)Origin(0)[2]));
            }
            if (!bb.IsValid) return;
            double zMin = bb.Min.Z, zMax = bb.Max.Z;
            if (zMax - zMin < 0.1) zMin = zMax - thickness;
            var stock = Job["stock"] as JsonObject;
            double oldTop = (double)stock["min"][2] + (double)stock["size"][2];
            double oldBottom = (double)stock["min"][2];
            var min = new JsonArray(bb.Min.X - margin, bb.Min.Y - margin, zMin);
            var size = new JsonArray(bb.Max.X - bb.Min.X + 2 * margin, bb.Max.Y - bb.Min.Y + 2 * margin, zMax - zMin + top);
            Job["stock"] = new JsonObject { ["min"] = min, ["size"] = size };
            double newTop = zMax + top;
            // Operations that started at the old stock top (or went to its bottom) follow the new stock.
            foreach (JsonObject op in Ops)
            {
                if (Math.Abs((double)op["top_z"] - oldTop) < 1e-6) op["top_z"] = newTop;
                bool part = IsPartOp((string)op["kind"]);
                if (part && Math.Abs((double)op["depth"] - oldBottom) < 1e-6) op["depth"] = zMin;
            }
        }

        public static bool IsPartOp(string kind) => OpInfo(kind)?["uses_part"]?.GetValue<bool>() ?? false;
        public static bool UsesRegions(string kind) => OpInfo(kind)?["uses_regions"]?.GetValue<bool>() ?? false;

        public static JsonObject OpInfo(string kind)
        {
            foreach (JsonObject o in (JsonArray)Catalog["ops"])
                if ((string)o["kind"] == kind) return o;
            return null;
        }

        // ------------------------------------------------------------------ regions from curves and edges

        /// <summary>Region outline points (mm, XY) as stored in the job.</summary>
        public static List<Point2d> Outline(JsonObject r)
        {
            var list = new List<Point2d>();
            if (r == null) return list;
            double cx = (double)r["cx"], cy = (double)r["cy"];
            var kind = r["kind"] as JsonObject;
            if (kind?["Circle"] is JsonObject c)
            {
                double rad = (double)c["d"] * 0.5;
                for (int k = 0; k < 64; k++)
                {
                    double a = 2 * Math.PI * k / 64;
                    list.Add(new Point2d(cx + rad * Math.Cos(a), cy + rad * Math.Sin(a)));
                }
            }
            else if (r["pts"] is JsonArray pts)
            {
                foreach (JsonArray p in pts) list.Add(new Point2d(cx + (double)p[0], cy + (double)p[1]));
            }
            return list;
        }

        public static bool RegionClosed(JsonObject r)
        {
            var kind = r["kind"] as JsonObject;
            if (kind?["Polyline"] is JsonObject pl) return (bool)pl["closed"];
            return true;
        }

        /// <summary>Turn a Rhino curve (or surface edge) into a region: circles stay circles, everything
        /// else becomes a polyline seen from above (top view), in mm.</summary>
        public static JsonObject RegionFromCurve(RhinoDoc doc, Curve crv, string name, string sourceKey)
        {
            double s = Scale(doc);
            double tol = doc.ModelAbsoluteTolerance;
            if (crv.TryGetCircle(out Circle circle, tol * 10) && Math.Abs(circle.Normal.Z) > 0.999)
            {
                return new JsonObject
                {
                    ["name"] = name,
                    ["kind"] = new JsonObject { ["Circle"] = new JsonObject { ["d"] = circle.Diameter * s } },
                    ["cx"] = circle.Center.X * s,
                    ["cy"] = circle.Center.Y * s,
                    ["angle"] = 0.0,
                    ["rhino_source"] = sourceKey,
                };
            }
            PolylineCurve pc = crv.ToPolyline(tol, RhinoMath.ToRadians(2.0), 0.0, 0.0);
            var pts = new JsonArray();
            bool closed = crv.IsClosed;
            if (pc != null && pc.TryGetPolyline(out Polyline pl))
            {
                int n = pl.Count;
                if (closed && n > 1 && pl[0].DistanceTo(pl[n - 1]) < tol) n -= 1;
                for (int i = 0; i < n; i++) pts.Add(new JsonArray(pl[i].X * s, pl[i].Y * s));
            }
            return new JsonObject
            {
                ["name"] = name,
                ["kind"] = new JsonObject { ["Polyline"] = new JsonObject { ["closed"] = closed } },
                ["cx"] = 0.0,
                ["cy"] = 0.0,
                ["angle"] = 0.0,
                ["pts"] = pts,
                ["rhino_source"] = sourceKey,
            };
        }

        /// <summary>Add a region (or find the same source already added) and return its index.</summary>
        public static int AddRegion(JsonObject region)
        {
            string key = (string)region["rhino_source"];
            for (int i = 0; i < Regions.Count; i++)
                if (key != null && (string)Regions[i]["rhino_source"] == key) return i;
            Regions.Add(region);
            return Regions.Count - 1;
        }

        public static void AddRegionToSelectedOp(int index)
        {
            var op = SelectedOpJson;
            if (op == null) return;
            var regs = op["regions"] as JsonArray;
            if (!regs.Any(n => (int)n == index)) regs.Add(index);
        }

        /// <summary>Add every circle curve in the document whose diameter (model units) is in range.</summary>
        public static int AddCirclesInRange(RhinoDoc doc, double dmin, double dmax)
        {
            int added = 0;
            double tol = doc.ModelAbsoluteTolerance;
            var settings = new ObjectEnumeratorSettings { ObjectTypeFilter = ObjectType.Curve, NormalObjects = true, LockedObjects = false, HiddenObjects = false };
            foreach (RhinoObject o in doc.Objects.GetObjectList(settings))
            {
                if (!(o.Geometry is Curve c)) continue;
                if (!c.TryGetCircle(out Circle circle, tol * 10)) continue;
                if (circle.Diameter < dmin - tol || circle.Diameter > dmax + tol) continue;
                int idx = AddRegion(RegionFromCurve(doc, c, $"Circle Ø{circle.Diameter:0.###}", o.Id.ToString()));
                AddRegionToSelectedOp(idx);
                added++;
            }
            return added;
        }

        // ------------------------------------------------------------------ following the model

        static List<string> _requestSignatures;
        // How often each watched Rhino object has changed, and the objects the job depends on.
        static readonly Dictionary<Guid, int> GeomVersion = new Dictionary<Guid, int>();
        static HashSet<Guid> _watched = new HashSet<Guid>();
        static bool _refreshPending;

        /// <summary>Operations whose toolpath no longer matches their settings or the model.</summary>
        public static HashSet<int> StaleOps = new HashSet<int>();

        static Guid IdOf(string key) => key != null && Guid.TryParse(key.Split(':')[0], out Guid g) ? g : Guid.Empty;

        /// <summary>The curve a region came from, as it is in the model now (null when it is gone).</summary>
        static Curve SourceCurve(RhinoDoc doc, string key)
        {
            if (string.IsNullOrEmpty(key)) return null;
            if (key.IndexOf('|') < 0) return PieceCurve(doc, key);
            // Several curves or edges joined into one: all of them must still be there.
            var pieces = key.Split('|').Select(k => PieceCurve(doc, k)).ToList();
            return pieces.Any(c => c == null) ? null : JoinFlat(pieces, JoinTol(doc));
        }

        /// <summary>The model objects a region's source key names (one, or several when it is joined).</summary>
        static IEnumerable<Guid> IdsOf(string key) =>
            (key ?? "").Split('|').Select(IdOf).Where(g => g != Guid.Empty);

        /// <summary>How far apart ends may be and still be joined (model units).</summary>
        static double JoinTol(RhinoDoc doc) => doc.ModelAbsoluteTolerance * 10;

        /// <summary>Curves seen from above, joined end to end into one (the longest chain when they do
        /// not all connect), and closed when its ends meet.</summary>
        static Curve JoinFlat(IEnumerable<Curve> curves, double tol)
        {
            var flat = new List<Curve>();
            foreach (Curve c in curves)
            {
                Curve p = c == null ? null : Curve.ProjectToPlane(c, Plane.WorldXY);
                // An edge that runs straight up is a point from above: nothing to join.
                if (p != null && p.IsValid && p.GetLength() > tol) flat.Add(p);
            }
            if (flat.Count == 0) return null;
            Curve[] joined = Curve.JoinCurves(flat, tol);
            if (joined == null || joined.Length == 0) return null;
            Curve best = joined.OrderByDescending(c => c.GetLength()).First();
            if (!best.IsClosed && best.PointAtStart.DistanceTo(best.PointAtEnd) <= tol) best.MakeClosed(tol);
            return best;
        }

        /// <summary>Turn what was picked into regions and return their indices: closed curves and edges
        /// as they are, the loops of faces (the outline and every hole in it), and open curves or edges
        /// joined end to end into loops or chains. Open pieces the selected operation already has are
        /// joined in too (and replaced by the joined region). With `closedOnly`, only closed results.</summary>
        public static List<int> AddPicked(RhinoDoc doc, IEnumerable<ObjRef> picked, bool closedOnly)
        {
            double tol = JoinTol(doc);
            var result = new List<int>();
            var keys = new List<string>();
            var names = new List<string>();
            var curves = new List<Curve>();
            var from = new List<int>(); // the region a piece is already in, or -1
            void Whole(Curve c, string name, string key)
            {
                if (c == null || (closedOnly && !c.IsClosed)) return;
                int idx = AddRegion(RegionFromCurve(doc, c, name, key));
                if (!result.Contains(idx)) result.Add(idx);
            }
            foreach (ObjRef r in picked)
            {
                Curve crv = r.Curve();
                if (crv != null)
                {
                    bool edge = r.Edge() != null;
                    string key = edge ? $"{r.ObjectId}:{r.GeometryComponentIndex.Index}" : r.ObjectId.ToString();
                    string name = edge ? $"Edge {r.GeometryComponentIndex.Index}" : (r.Object()?.Attributes.Name is string s && s.Length > 0 ? s : $"Curve {Regions.Count + 1}");
                    if (crv.IsClosed) Whole(crv, name, key);
                    else if (!keys.Contains(key))
                    {
                        keys.Add(key);
                        names.Add(name);
                        curves.Add(crv);
                        from.Add(-1);
                    }
                    continue;
                }
                BrepFace face = r.Face();
                if (face == null && r.Brep() is Brep whole && whole.Faces.Count == 1) face = whole.Faces[0];
                if (face == null) continue;
                for (int li = 0; li < face.Loops.Count; li++)
                {
                    BrepLoop loop = face.Loops[li];
                    if (loop.LoopType != BrepLoopType.Outer && loop.LoopType != BrepLoopType.Inner) continue;
                    string name = loop.LoopType == BrepLoopType.Outer ? $"Face {face.FaceIndex}" : $"Face {face.FaceIndex} hole {li}";
                    Whole(loop.To3dCurve(), name, $"{r.ObjectId}:f{face.FaceIndex}:{li}");
                }
            }
            int fresh = keys.Count;
            if (fresh == 0) return result;
            // The open curves and edges the operation already has: a loop can be picked in several goes.
            var regs = closedOnly ? null : SelectedOpJson?["regions"] as JsonArray;
            if (regs != null)
                foreach (int ri in regs.Select(n => (int)n).ToList())
                {
                    var reg = ri >= 0 && ri < Regions.Count ? Regions[ri] as JsonObject : null;
                    string k = (string)reg?["rhino_source"];
                    if (string.IsNullOrEmpty(k) || RegionClosed(reg)) continue;
                    foreach (string pk in k.Split('|'))
                    {
                        int at = keys.IndexOf(pk);
                        if (at >= 0)
                        {
                            if (from[at] < 0) from[at] = ri;
                            continue;
                        }
                        Curve c = PieceCurve(doc, pk);
                        if (c == null) continue;
                        keys.Add(pk);
                        names.Add((string)reg["name"]);
                        curves.Add(c);
                        from.Add(ri);
                    }
                }
            // Pieces whose ends meet (seen from above) belong together.
            int count = keys.Count;
            var group = Enumerable.Range(0, count).ToArray();
            int Root(int i) { while (group[i] != i) i = group[i] = group[group[i]]; return i; }
            bool Near(Point3d a, Point3d b) => Math.Sqrt((a.X - b.X) * (a.X - b.X) + (a.Y - b.Y) * (a.Y - b.Y)) <= tol;
            for (int i = 0; i < count; i++)
                for (int j = i + 1; j < count; j++)
                {
                    Curve a = curves[i], b = curves[j];
                    if (Near(a.PointAtStart, b.PointAtStart) || Near(a.PointAtStart, b.PointAtEnd) || Near(a.PointAtEnd, b.PointAtStart) || Near(a.PointAtEnd, b.PointAtEnd))
                        group[Root(i)] = Root(j);
                }
            foreach (var g in Enumerable.Range(0, count).GroupBy(Root))
            {
                var members = g.ToList();
                if (!members.Any(i => i < fresh)) continue;
                if (members.Count == 1)
                {
                    Whole(curves[members[0]], names[members[0]], keys[members[0]]);
                    continue;
                }
                Curve joined = JoinFlat(members.Select(i => curves[i]), tol);
                if (joined == null || (closedOnly && !joined.IsClosed)) continue;
                string name = (joined.IsClosed ? "Loop of " : "Chain of ") + members.Count + " edges";
                int idx = AddRegion(RegionFromCurve(doc, joined, name, string.Join("|", members.Select(i => keys[i]))));
                if (!result.Contains(idx)) result.Add(idx);
                // The joined region takes the place of the pieces the operation had.
                if (regs != null)
                {
                    var old = new HashSet<int>(members.Select(i => from[i]).Where(ri => ri >= 0 && ri != idx));
                    for (int k = regs.Count - 1; k >= 0; k--)
                        if (old.Contains((int)regs[k])) regs.RemoveAt(k);
                }
            }
            return result;
        }

        /// <summary>One curve, edge ("objectId:edgeIndex") or loop of a face ("objectId:fFace:loop").</summary>
        static Curve PieceCurve(RhinoDoc doc, string key)
        {
            if (string.IsNullOrEmpty(key)) return null;
            string[] parts = key.Split(':');
            if (!Guid.TryParse(parts[0], out Guid id)) return null;
            RhinoObject obj = doc.Objects.FindId(id);
            if (obj == null || obj.IsDeleted) return null;
            GeometryBase g = obj.Geometry;
            if (parts.Length == 1) return g as Curve;
            Brep brep = g as Brep;
            if (brep == null && g is Extrusion ex) brep = ex.ToBrep();
            if (brep == null && g is Surface srf) brep = srf.ToBrep();
            if (parts[1].StartsWith("f"))
            {
                if (brep == null || !int.TryParse(parts[1].Substring(1), out int fi) || fi < 0 || fi >= brep.Faces.Count) return null;
                BrepFace face = brep.Faces[fi];
                if (parts.Length < 3 || !int.TryParse(parts[2], out int li)) return face.OuterLoop?.To3dCurve();
                return li >= 0 && li < face.Loops.Count ? face.Loops[li].To3dCurve() : null;
            }
            if (!int.TryParse(parts[1], out int ei)) return null;
            return brep != null && ei >= 0 && ei < brep.Edges.Count ? brep.Edges[ei].DuplicateCurve() : null;
        }

        /// <summary>Read every region's curve or edge from the model again. Returns how many changed;
        /// regions whose object was deleted keep their last shape and are counted in `missing`.</summary>
        public static int RefreshRegions(RhinoDoc doc, out int missing)
        {
            missing = 0;
            int changed = 0;
            if (doc == null || Job == null) return 0;
            foreach (JsonNode node in Regions)
            {
                var r = node as JsonObject;
                string key = (string)r?["rhino_source"];
                if (string.IsNullOrEmpty(key)) continue;
                Curve crv = SourceCurve(doc, key);
                if (crv == null)
                {
                    missing++;
                    continue;
                }
                var now = RegionFromCurve(doc, crv, (string)r["name"], key);
                // A curve that stopped being closed can no longer be a region boundary, but is still followed.
                bool same = true;
                foreach (string k in new[] { "kind", "cx", "cy", "pts" })
                    if ((r[k]?.ToJsonString() ?? "") != (now[k]?.ToJsonString() ?? "")) same = false;
                if (same) continue;
                foreach (string k in new[] { "kind", "cx", "cy", "pts" })
                {
                    if (now[k] != null) r[k] = now[k].Copy();
                    else r.Remove(k);
                }
                changed++;
            }
            return changed;
        }

        public static int RefreshRegions(RhinoDoc doc) => RefreshRegions(doc, out _);

        /// <summary>Everything an operation's toolpath depends on, as text: when it differs from the
        /// one stored with the result, the operation needs regeneration.</summary>
        public static string Signature(int i)
        {
            if (Job == null || i < 0 || i >= Ops.Count) return "";
            var op = (JsonObject)Ops[i].Copy();
            op.Remove("name");
            op.Remove("enabled");
            // The setup decides where the program's zero is, not where the tool goes.
            op.Remove("setup");
            var sb = new System.Text.StringBuilder(op.ToJsonString());
            foreach (string k in new[] { "tool", "ref_tool" })
            {
                int ti = op[k] != null ? (int)op[k] : -1;
                if (ti >= 0 && ti < Tools.Count) sb.Append(Tools[ti].ToJsonString());
            }
            foreach (string k in new[] { "regions", "containment", "avoid" })
                if (op[k] is JsonArray list)
                    foreach (var n in list)
                    {
                        int ri = (int)n;
                        if (ri >= 0 && ri < Regions.Count) sb.Append(Regions[ri].ToJsonString());
                    }
            sb.Append(Job["stock"]?.ToJsonString()).Append(Job["material"]?.ToJsonString()).Append(Job["clearance"]?.ToJsonString()).Append(Job["max_spindle"]?.ToJsonString()).Append(Job["stock_aware"]?.ToJsonString());
            // Surfaces are not stored in the job: count their changes instead.
            var ids = new List<Guid>();
            if (IsPartOp((string)op["kind"])) ids.AddRange(PartIds());
            ids.AddRange(OpFaces(op).Select(IdOf));
            ids.AddRange(OpAvoid(op).Select(IdOf));
            foreach (Guid id in ids) sb.Append(id).Append('#').Append(GeomVersion.TryGetValue(id, out int v) ? v : 0);
            return sb.ToString();
        }

        /// <summary>Work out which operations need regeneration, and which Rhino objects to watch.</summary>
        public static void UpdateStale()
        {
            var stale = new HashSet<int>();
            var watched = new HashSet<Guid>();
            if (Job != null)
            {
                foreach (OpResult r in Results)
                    if (r.Signature != null && r.Signature != Signature(r.Op)) stale.Add(r.Op);
                foreach (Guid id in PartIds()) watched.Add(id);
                foreach (JsonNode r in Regions) watched.UnionWith(IdsOf((string)r?["rhino_source"]));
                foreach (JsonNode op in Ops)
                {
                    foreach (string key in OpFaces(op as JsonObject)) watched.Add(IdOf(key));
                    foreach (string key in OpAvoid(op as JsonObject)) watched.Add(IdOf(key));
                }
                watched.Remove(Guid.Empty);
            }
            StaleOps = stale;
            _watched = watched;
        }

        /// <summary>A Rhino object was edited, moved, deleted or restored. When the job uses it, the
        /// regions are read again once Rhino is idle and the operations that used it are marked.</summary>
        public static void GeometryChanged(Guid id)
        {
            if (Job == null || !_watched.Contains(id)) return;
            GeomVersion[id] = (GeomVersion.TryGetValue(id, out int v) ? v : 0) + 1;
            if (_refreshPending) return;
            _refreshPending = true;
            RhinoApp.Idle += OnIdleRefresh;
        }

        static void OnIdleRefresh(object sender, EventArgs e)
        {
            RhinoApp.Idle -= OnIdleRefresh;
            _refreshPending = false;
            RhinoDoc doc = RhinoDoc.ActiveDoc;
            if (doc == null || Job == null || DocSerial != doc.RuntimeSerialNumber) return;
            int before = StaleOps.Count;
            RefreshRegions(doc, out int missing);
            UpdateStale();
            if (StaleOps.Count > 0)
                Status = $"The model changed: {StaleOps.Count} operation(s) need regeneration (marked ⟳). Press Generate."
                    + (missing > 0 ? $" {missing} picked curve(s) no longer exist; their last shape is used." : "");
            if (StaleOps.Count > 0 || before > 0)
            {
                NotifyChanged();
                doc.Views.Redraw();
            }
        }

        // ------------------------------------------------------------------ selection display

        static string _overlayKey;
        static readonly List<Mesh> _boundaryMeshes = new List<Mesh>(), _avoidMeshes = new List<Mesh>();

        /// <summary>What the viewports show for the selected operation besides curves: its boundary
        /// surfaces, and the volumes it keeps out of (avoided objects grown by their clearances, and
        /// avoided curves as walls up to the clearance height). Rebuilt only when something changed.</summary>
        public static void Overlay(RhinoDoc doc, out List<Mesh> boundary, out List<Mesh> avoid)
        {
            boundary = _boundaryMeshes;
            avoid = _avoidMeshes;
            var op = SelectedOpJson;
            string key = op == null || doc == null ? "" : SelectedOp + "|" + doc.RuntimeSerialNumber + "|" + Signature(SelectedOp);
            if (key == _overlayKey) return;
            _overlayKey = key;
            _boundaryMeshes.Clear();
            _avoidMeshes.Clear();
            if (op == null || doc == null) return;
            try
            {
                var faces = OpFaces(op);
                if (faces.Count > 0)
                {
                    // MeshOf works in millimetres: back to model units for display.
                    Mesh m = MeshOf(doc, faces);
                    double s = Scale(doc);
                    if (Math.Abs(s - 1.0) > 1e-12) m.Scale(1.0 / s);
                    if (m.Faces.Count > 0)
                    {
                        m.Normals.ComputeNormals();
                        _boundaryMeshes.Add(m);
                    }
                }
                double inv = 1.0 / Scale(doc);
                double xy = (op["avoid_xy"] != null ? (double)op["avoid_xy"] : 0) * inv, zc = (op["avoid_z"] != null ? (double)op["avoid_z"] : 0) * inv;
                foreach (string id in OpAvoid(op))
                {
                    if (!Guid.TryParse(id, out Guid g)) continue;
                    RhinoObject obj = doc.Objects.FindId(g);
                    if (obj == null) continue;
                    BoundingBox bb = obj.Geometry.GetBoundingBox(true);
                    if (!bb.IsValid) continue;
                    var box = new BoundingBox(new Point3d(bb.Min.X - xy, bb.Min.Y - xy, bb.Min.Z), new Point3d(bb.Max.X + xy, bb.Max.Y + xy, bb.Max.Z + zc));
                    Mesh m = Mesh.CreateFromBox(box, 1, 1, 1);
                    if (m != null) _avoidMeshes.Add(m);
                }
                if (op["avoid"] is JsonArray curves && curves.Count > 0)
                {
                    var stock = (JsonObject)Job["stock"];
                    double z0 = (double)stock["min"][2] * inv;
                    // Up to where the tool may cross: the Z clearance above the top of the stock (or of the operation).
                    double avoidFrom = Math.Max((double)stock["min"][2] + (double)stock["size"][2], op["top_z"] != null ? (double)op["top_z"] : double.MinValue);
                    double z1 = avoidFrom * inv + zc;
                    foreach (var n in curves)
                    {
                        int i = (int)n;
                        if (i < 0 || i >= Regions.Count) continue;
                        var reg = (JsonObject)Regions[i];
                        var pts = Outline(reg).Select(p => new Point3d(p.X * inv, p.Y * inv, z0)).ToList();
                        if (pts.Count < 2) continue;
                        bool closed = RegionClosed(reg);
                        if (closed) pts.Add(pts[0]);
                        // The keep-out edge: the curve moved out by the clearance (both sides of an open curve).
                        var outlines = new List<Polyline>();
                        var crv = new PolylineCurve(pts);
                        if (xy > doc.ModelAbsoluteTolerance)
                        {
                            var grown = new List<Curve>();
                            foreach (double d in new[] { xy, -xy })
                            {
                                Curve[] off = crv.Offset(Plane.WorldXY, d, doc.ModelAbsoluteTolerance, CurveOffsetCornerStyle.Round);
                                if (off != null) grown.AddRange(off);
                            }
                            if (closed && grown.Count > 1)
                            {
                                // Of the two sides of a closed curve, the outer one is the bigger.
                                grown = new List<Curve> { grown.OrderByDescending(c => c.GetBoundingBox(true).Diagonal.Length).First() };
                            }
                            foreach (Curve c in grown)
                            {
                                PolylineCurve pc = c.ToPolyline(doc.ModelAbsoluteTolerance, RhinoMath.ToRadians(5.0), 0.0, 0.0);
                                if (pc != null && pc.TryGetPolyline(out Polyline pl) && pl.Count > 1) outlines.Add(pl);
                            }
                        }
                        if (outlines.Count == 0) outlines.Add(new Polyline(pts));
                        foreach (Polyline pl in outlines)
                        {
                            var wall = new Mesh();
                            for (int k = 0; k < pl.Count; k++)
                            {
                                wall.Vertices.Add(pl[k].X, pl[k].Y, z0);
                                wall.Vertices.Add(pl[k].X, pl[k].Y, z1);
                            }
                            for (int k = 0; k + 1 < pl.Count; k++) wall.Faces.AddFace(2 * k, 2 * k + 2, 2 * k + 3, 2 * k + 1);
                            wall.Normals.ComputeNormals();
                            _avoidMeshes.Add(wall);
                            if (closed && pl.IsClosed)
                            {
                                var top = new Polyline(pl.Select(q => new Point3d(q.X, q.Y, z1)));
                                Mesh cap = Mesh.CreateFromClosedPolyline(top);
                                if (cap != null) _avoidMeshes.Add(cap);
                            }
                        }
                    }
                }
            }
            catch { }
        }

        // ------------------------------------------------------------------ operations

        public static void AddOp(string kind)
        {
            var op = (JsonObject)CamEngine.Cmd("default_op", ("kind", kind), ("job", Job.Copy()));
            // The avoid clearances start from the job's own (Job tab).
            op["avoid_xy"] = Offset("avoid_xy");
            op["avoid_z"] = Offset("avoid_z");
            // Into the setup being worked in, after its last operation.
            NormalizeSetups();
            int setup = SelectedOpJson != null ? SetupOf(SelectedOpJson) : SelectedSetup;
            op["setup"] = setup;
            int at = 0;
            while (at < Ops.Count && SetupOf(Ops[at] as JsonObject) <= setup) at++;
            Ops.Insert(at, op);
            // The toolpaths are kept by place in the list.
            if (at < Ops.Count - 1) Results.Clear();
            SelectedOp = at;
            SelectedSetup = setup;
        }

        /// <summary>Add the settings an operation does not have yet (saved by an older version), with their defaults.</summary>
        public static void FillDefaults(JsonObject op)
        {
            try
            {
                var def = (JsonObject)CamEngine.Cmd("default_op", ("kind", (string)op["kind"]), ("job", Job.Copy()));
                foreach (var kv in def)
                    if (op[kv.Key] == null && kv.Value != null) op[kv.Key] = kv.Value.Copy();
            }
            catch { }
        }

        public static void RefreshFeeds()
        {
            if (SelectedOp < 0) return;
            var op = (JsonObject)CamEngine.Cmd("refresh_feeds", ("job", Job.Copy()), ("op", SelectedOp));
            Ops[SelectedOp] = op;
        }

        /// <summary>The engine request for generating every enabled operation (built on the UI thread,
        /// because it reads the document; the engine call itself can run in the background).</summary>
        public static JsonObject BuildRequest(RhinoDoc doc, bool simulate, bool post, string cmd = "generate")
        {
            // Curves and edges are read from the model again, so every generation uses them as they are now.
            RefreshRegions(doc);
            NormalizeSetups();
            // The stock always follows the model: the part and the curves as they are now, with the
            // job's margin and extra on top. (A job whose stock was never fitted would otherwise
            // be simulated in the stock a new job starts with, which has nothing to do with the model.)
            StockFromModel(doc, Offset("stock_margin"), Offset("stock_top"));
            _requestSignatures = Enumerable.Range(0, Ops.Count).Select(Signature).ToList();
            Mesh part = PartMesh(doc);
            // Operations limited to picked faces send those faces separately.
            var drive = new JsonArray();
            for (int i = 0; i < Ops.Count; i++)
            {
                var faces = OpFaces(Ops[i] as JsonObject);
                if (faces.Count == 0) continue;
                Mesh m = MeshOf(doc, faces);
                if (m.Faces.Count > 0) drive.Add(new JsonObject { ["op"] = i, ["mesh"] = MeshJson(m) });
            }
            // Objects single operations keep away from.
            var avoid = new JsonArray();
            for (int i = 0; i < Ops.Count; i++)
            {
                var ids = OpAvoid(Ops[i] as JsonObject);
                if (ids.Count == 0) continue;
                Mesh m = MeshOf(doc, ids);
                if (m.Faces.Count > 0) avoid.Add(new JsonObject { ["op"] = i, ["mesh"] = MeshJson(m) });
            }
            return new JsonObject
            {
                ["cmd"] = cmd,
                // The stock's heights come back packed: a fine model has millions of them.
                ["binary"] = true,
                ["avoid_meshes"] = avoid,
                ["quality"] = SimQuality,
                ["model"] = SimModel,
                ["job"] = Job.Copy(),
                ["mesh"] = part.Faces.Count > 0 ? MeshJson(part) : null,
                ["drive_meshes"] = drive,
                ["simulate"] = simulate,
                ["post"] = post,
            };
        }

        /// <summary>Take the engine's answer into model units for display.</summary>
        public static void ApplyResults(RhinoDoc doc, JsonObject answer)
        {
            double inv = 1.0 / Scale(doc);
            Results.Clear();
            foreach (JsonObject p in (JsonArray)answer["paths"])
            {
                var r = new OpResult { Op = (int)p["op"], Seconds = (double)p["seconds"] };
                foreach (JsonArray m in (JsonArray)p["moves"])
                    r.Moves.Add(new CamMove { Kind = (byte)(int)m[0], P = new Point3d((double)m[1] * inv, (double)m[2] * inv, (double)m[3] * inv) });
                foreach (var w in (JsonArray)p["warnings"]) r.Warnings.Add((string)w);
                if (_requestSignatures != null && r.Op >= 0 && r.Op < _requestSignatures.Count) r.Signature = _requestSignatures[r.Op];
                Results.Add(r);
            }
            UpdateStale();
            if (answer["gcode"] != null) GCode = (string)answer["gcode"];
            if (answer["gcode_setups"] is JsonArray each)
            {
                GCodeSetups.Clear();
                foreach (JsonObject g in each.OfType<JsonObject>()) GCodeSetups.Add(((int)g["setup"], (string)g["gcode"]));
            }
            Grid = answer["sim"] is JsonObject sim ? Stock(sim, inv) : null;
            SimActive = false;
            SimPlaying = false;
            ToolPos = null;
        }

        // ------------------------------------------------------------------ simulation playback

        /// <summary>Stock model: "Standard", "Medium", "Fine" or "SuperFine" (more cells, sharper detail, slower).</summary>
        public static string SimQuality = "Standard";
        /// <summary>How the stock is held: "ZMap" (a height map: quick, no undercuts) or "TriDexel" (solid: undercuts, through holes).</summary>
        public static string SimModel = "TriDexel";
        /// <summary>What paces the playback: "time" (the real cutting speed times SimSpeed), "moves" or "distance".</summary>
        public static string SimMode = "time";
        /// <summary>Factor of the real cutting speed, 0.1 to 100.</summary>
        public static double SimSpeed = 10.0;
        /// <summary>Moves, or mm of tool travel, per display update.</summary>
        public static double SimMoves = 5, SimDistance = 5.0;
        public static ISimStock Grid;

        /// <summary>The stock the engine answered with: the solid model's surface, or the height map.</summary>
        static ISimStock Stock(JsonObject sim, double inv) => sim["solid"] != null ? (ISimStock)new SimSolid(sim, inv) : new SimGrid(sim, inv);
        /// <summary>The engine holds a simulation that can be stepped.</summary>
        public static bool SimActive, SimPlaying, SimDone;
        public static double SimElapsed, SimTotal;
        /// <summary>Tool tip (model units) and which tool it is while a simulation is under way.</summary>
        public static Point3d? ToolPos;
        public static int ToolIndex = -1;

        public static void ClearSim()
        {
            Grid = null;
            SimActive = SimPlaying = SimDone = false;
            ToolPos = null;
        }

        /// <summary>The engine generated the toolpaths and holds the uncut stock, ready to be stepped.</summary>
        public static void ApplySimStart(RhinoDoc doc, JsonObject answer)
        {
            ApplyResults(doc, answer);
            SimActive = true;
            SimDone = false;
            SimElapsed = 0;
            SimTotal = (double)answer["total_seconds"];
        }

        /// <summary>One step of the engine's simulation: `amount` seconds of machining, moves or mm ("end": all the rest).</summary>
        public static JsonObject StepRequest(string mode, double amount) =>
            new JsonObject { ["cmd"] = "sim_step", ["mode"] = mode, ["amount"] = amount };

        /// <summary>Show what a step changed: the cut part of the stock and where the tool is.</summary>
        public static void ApplySimStep(RhinoDoc doc, JsonObject answer)
        {
            double inv = 1.0 / Scale(doc);
            SimDone = (bool)answer["done"];
            SimElapsed = SimDone ? SimTotal : (double)answer["elapsed"];
            if (answer["patch"] is JsonObject patch && Grid != null)
            {
                Grid.Patch(patch);
            }
            ToolPos = null;
            if (!SimDone && answer["pos"] is JsonArray p && answer["tool"] != null)
            {
                int ti = (int)answer["tool"];
                if (ti >= 0 && ti < Tools.Count)
                {
                    ToolPos = new Point3d((double)p[0] * inv, (double)p[1] * inv, (double)p[2] * inv);
                    ToolIndex = ti;
                }
            }
            if (SimDone) SimPlaying = false;
        }

        public static void RestartSim(RhinoDoc doc)
        {
            if (!SimActive) return;
            var answer = (JsonObject)CamEngine.Cmd("sim_restart");
            Grid = Stock((JsonObject)answer["sim"], 1.0 / Scale(doc));
            SimElapsed = 0;
            SimDone = false;
            SimPlaying = false;
            ToolPos = null;
        }

        /// <summary>Add the toolpaths to the document as polylines on a "ZCAM Toolpaths" layer.</summary>
        public static int Bake(RhinoDoc doc)
        {
            const string layerName = "ZCAM Toolpaths";
            Layer layer = doc.Layers.FindName(layerName);
            int layerIndex = layer != null ? layer.Index : doc.Layers.Add(new Layer { Name = layerName, Color = System.Drawing.Color.FromArgb(0, 150, 205) });
            int count = 0;
            foreach (OpResult r in Results)
            {
                if (r.Moves.Count < 2) continue;
                var attr = new ObjectAttributes { LayerIndex = layerIndex, Name = OpName(r.Op) };
                var pl = new Polyline(r.Moves.Select(m => m.P));
                if (doc.Objects.AddPolyline(pl, attr) != Guid.Empty) count++;
            }
            doc.Views.Redraw();
            return count;
        }

        public static string OpName(int i) => i >= 0 && i < Ops.Count ? (string)Ops[i]["name"] : "";
    }
}
