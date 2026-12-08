using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using Rhino;
using Rhino.Commands;
using Rhino.DocObjects;
using Rhino.Input;
using Rhino.Input.Custom;
using Rhino.PlugIns;
using System.Linq;
using System.Text.Json.Nodes;
using Rhino.Geometry;

[assembly: Guid("6f3a2b8e-4c1d-4b7a-9e52-3d8f1a0c7b64")]
[assembly: PlugInDescription(DescriptionType.Organization, "ZCAM")]
[assembly: PlugInDescription(DescriptionType.WebSite, "")]

namespace ZCam
{
    public class ZCamPlugIn : PlugIn
    {
        public static ZCamPlugIn Instance { get; private set; }

        public ZCamPlugIn()
        {
            Instance = this;
        }

        public override PlugInLoadTime LoadTime => PlugInLoadTime.AtStartup;

        protected override LoadReturnCode OnLoad(ref string errorMessage)
        {
            // The ZCAM panel: Rhino docks or floats it. It is opened again when Rhino starts, where
            // and as big as it was (PanelPlacement), if it was open when Rhino closed.
            Rhino.UI.Panels.RegisterPanel(this, typeof(CamForm), "ZCAM", System.Drawing.SystemIcons.Application, Rhino.UI.PanelType.System);
            RhinoApp.Closing += (s, e) => PanelPlacement.Remember();
            RhinoApp.Initialized += (s, e) => PanelPlacement.RestoreWhenIdle();
            // Another document: the job, its toolpaths and its G-code go, and the panel shows the
            // new document's own (an empty job in a new file). Importing into a document keeps its job.
            RhinoDoc.EndOpenDocument += (s, e) =>
            {
                if (e.Merge || e.Reference) return;
                // A new file is read from its template: that is not opening a file.
                if (string.IsNullOrEmpty(e.Document?.Path)) CamSession.Forget();
                else CamSession.Opened(e.Document);
            };
            RhinoDoc.NewDocument += (s, e) => CamSession.Forget();
            RhinoDoc.CloseDocument += (s, e) => { if (e.DocumentSerialNumber == CamSession.DocSerial) CamSession.Forget(); };
            // Editing, moving, deleting or restoring an object the job uses marks its operations for regeneration.
            RhinoDoc.ReplaceRhinoObject += (s, e) => CamSession.GeometryChanged(e.ObjectId);
            RhinoDoc.DeleteRhinoObject += (s, e) => CamSession.GeometryChanged(e.ObjectId);
            RhinoDoc.UndeleteRhinoObject += (s, e) => CamSession.GeometryChanged(e.ObjectId);
            RhinoDoc.AddRhinoObject += (s, e) => CamSession.GeometryChanged(e.ObjectId);
            return LoadReturnCode.Success;
        }
    }

    /// <summary>Opens the ZCAM window.</summary>
    public class ZCamCommand : Command
    {
        public override string EnglishName => "ZCAM";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            return Open(doc) ? Result.Success : Result.Failure;
        }

        /// <summary>Start the engine for the document and show the panel.</summary>
        public static bool Open(RhinoDoc doc)
        {
            try
            {
                CamSession.Ensure(doc);
            }
            catch (Exception ex)
            {
                RhinoApp.WriteLine("ZCAM: the machining engine could not start: " + ex.Message);
                return false;
            }
            CamForm.ShowWindow();
            CamConduit.Instance.Enabled = true;
            doc.Views.Redraw();
            return true;
        }
    }

    /// <summary>Pick the surfaces, polysurfaces, SubDs or meshes to machine.</summary>
    public class ZCamPickPartCommand : Command
    {
        public override string EnglishName => "ZCAMPickPart";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            var go = new GetObject();
            go.SetCommandPrompt("Select the surfaces, polysurfaces or meshes to machine");
            go.GeometryFilter = ObjectType.Surface | ObjectType.PolysrfFilter | ObjectType.Brep | ObjectType.Extrusion | ObjectType.Mesh | ObjectType.SubD;
            go.GroupSelect = true;
            go.SubObjectSelect = false;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            var ids = new List<Guid>();
            foreach (ObjRef r in go.Objects()) ids.Add(r.ObjectId);
            CamSession.SetPart(doc, ids);
            CamSession.Save(doc);
            CamSession.Status = $"Part: {ids.Count} object(s); stock fitted around it.";
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }

    /// <summary>Pick the work zero of the setup being worked in: the point in the model that is
    /// X0 Y0 Z0 in its program.</summary>
    public class ZCamSetOriginCommand : Command
    {
        public override string EnglishName => "ZCAMSetOrigin";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            string title = CamSession.SetupTitle(CamSession.SelectedSetup);
            Result r = RhinoGet.GetPoint("Work zero of " + title + " (X0 Y0 Z0)", false, out Point3d p);
            if (r != Result.Success) return r;
            double s = CamSession.Scale(doc);
            var o = CamSession.Origin();
            o[0] = p.X * s;
            o[1] = p.Y * s;
            o[2] = p.Z * s;
            // A flat drawing's stock (and the operations that start at its top) sits at the first setup's zero.
            CamSession.StockFromModel(doc, CamSession.Offset("stock_margin"), CamSession.Offset("stock_top"));
            CamSession.Save(doc);
            CamSession.Status = "Work zero of " + title + " set: its G-code is written from that point. Post again.";
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }

    /// <summary>Pick the job's fixtures (clamps, vises): every operation keeps away from them.</summary>
    public class ZCamPickFixturesCommand : Command
    {
        public override string EnglishName => "ZCAMPickFixtures";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            var go = new GetObject();
            go.SetCommandPrompt("Select the fixtures (clamps, vises) every operation keeps away from");
            go.GeometryFilter = ObjectType.Surface | ObjectType.PolysrfFilter | ObjectType.Brep | ObjectType.Extrusion | ObjectType.Mesh | ObjectType.SubD;
            go.SubObjectSelect = false;
            go.GroupSelect = true;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            if (!(CamSession.Job["rhino_fixtures"] is JsonArray list))
            {
                list = new JsonArray();
                CamSession.Job["rhino_fixtures"] = list;
            }
            int n = 0;
            foreach (ObjRef r in go.Objects())
            {
                string id = r.ObjectId.ToString();
                if (list.Any(x => (string)x == id)) continue;
                list.Add(id);
                n++;
            }
            doc.Objects.UnselectAll();
            CamSession.Save(doc);
            CamSession.UpdateStale();
            CamSession.Status = $"{n} fixture object(s) added: every operation keeps away from them. Generate again.";
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }

    /// <summary>Pick closed curves or surface edges that limit where the selected operation cuts.</summary>
    public class ZCamPickLimitCommand : Command
    {
        public override string EnglishName => "ZCAMPickLimit";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            if (CamSession.SelectedOpJson == null)
            {
                RhinoApp.WriteLine("ZCAM: select an operation first.");
                return Result.Nothing;
            }
            var go = new GetObject();
            go.SetCommandPrompt("Select closed curves, edges that form a loop, or faces to limit " + (string)CamSession.SelectedOpJson["name"]);
            go.GeometryFilter = ObjectType.Curve | ObjectType.EdgeFilter | ObjectType.Surface;
            go.SubObjectSelect = true;
            go.GroupSelect = true;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            int n = 0;
            // Edges are joined into loops; a face gives its outline and holes. Only closed loops limit.
            foreach (int idx in CamSession.AddPicked(doc, go.Objects(), true))
                if (CamSession.AddLimitToSelectedOp(idx)) n++;
            CamSession.Save(doc);
            CamSession.Status = n > 0
                ? $"{(string)CamSession.SelectedOpJson["name"]} is now limited by {n} more curve(s)."
                : "Nothing added: the picked curves or edges do not form a closed loop.";
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }

    /// <summary>Pick curves or 3D objects (clamps, fixtures) the selected operation must keep away from.</summary>
    public class ZCamPickAvoidCommand : Command
    {
        public override string EnglishName => "ZCAMPickAvoid";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            var op = CamSession.SelectedOpJson;
            if (op == null)
            {
                RhinoApp.WriteLine("ZCAM: select an operation first.");
                return Result.Nothing;
            }
            var go = new GetObject();
            go.SetCommandPrompt("Select curves or objects for " + (string)op["name"] + " to avoid");
            go.GeometryFilter = ObjectType.Curve | ObjectType.Surface | ObjectType.PolysrfFilter | ObjectType.Brep | ObjectType.Extrusion | ObjectType.Mesh | ObjectType.SubD;
            go.SubObjectSelect = false;
            go.GroupSelect = true;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            if (!(op["rhino_avoid"] is JsonArray objects))
            {
                objects = new JsonArray();
                op["rhino_avoid"] = objects;
            }
            int curves = 0, solids = 0;
            foreach (ObjRef r in go.Objects())
            {
                var crv = r.Curve();
                if (crv != null)
                {
                    string name = r.Object()?.Attributes.Name is string s && s.Length > 0 ? s : $"Avoid {CamSession.Regions.Count + 1}";
                    int idx = CamSession.AddRegion(CamSession.RegionFromCurve(doc, crv, name, r.ObjectId.ToString()));
                    if (CamSession.AddAvoidToSelectedOp(idx)) curves++;
                    continue;
                }
                string key = r.ObjectId.ToString();
                if (objects.Any(x => (string)x == key)) continue;
                objects.Add(key);
                solids++;
            }
            CamSession.Save(doc);
            CamSession.UpdateStale();
            CamSession.Status = $"{(string)op["name"]} now avoids {curves} more curve(s) and {solids} more object(s).";
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }

    /// <summary>Pick surfaces or single faces of polysurfaces that limit the selected operation.</summary>
    public class ZCamPickFacesCommand : Command
    {
        public override string EnglishName => "ZCAMPickFaces";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            var op = CamSession.SelectedOpJson;
            if (op == null)
            {
                RhinoApp.WriteLine("ZCAM: select an operation first.");
                return Result.Nothing;
            }
            var go = new GetObject();
            go.SetCommandPrompt("Select surfaces or faces (Ctrl+Shift+click for one face of a polysurface) to limit " + (string)op["name"]);
            go.GeometryFilter = ObjectType.Surface | ObjectType.PolysrfFilter | ObjectType.Brep | ObjectType.Extrusion | ObjectType.Mesh | ObjectType.SubD;
            go.SubObjectSelect = true;
            go.GroupSelect = true;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            if (!(op["rhino_faces"] is JsonArray faces))
            {
                faces = new JsonArray();
                op["rhino_faces"] = faces;
            }
            int n = 0;
            foreach (ObjRef r in go.Objects())
            {
                var ci = r.GeometryComponentIndex;
                string key = r.Face() != null && ci.ComponentIndexType == ComponentIndexType.BrepFace ? $"{r.ObjectId}:{ci.Index}" : r.ObjectId.ToString();
                if (faces.Any(x => (string)x == key)) continue;
                faces.Add(key);
                n++;
            }
            CamSession.Save(doc);
            CamSession.Status = $"{(string)op["name"]} is now limited to {faces.Count} face(s).";
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }

    /// <summary>Pick curves and surface edges as regions / drive curves of the selected operation.</summary>
    public class ZCamPickRegionsCommand : Command
    {
        public override string EnglishName => "ZCAMPickRegions";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            if (CamSession.SelectedOpJson == null)
            {
                RhinoApp.WriteLine("ZCAM: select an operation first.");
                return Result.Nothing;
            }
            var go = new GetObject();
            go.SetCommandPrompt("Select curves, surface edges or faces for " + (string)CamSession.SelectedOpJson["name"]);
            go.GeometryFilter = ObjectType.Curve | ObjectType.EdgeFilter | ObjectType.Surface;
            go.SubObjectSelect = true;
            go.GroupSelect = true;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            // Edges that meet end to end are joined into one loop or chain; a face gives its outline and holes.
            var added = CamSession.AddPicked(doc, go.Objects(), false);
            foreach (int idx in added) CamSession.AddRegionToSelectedOp(idx);
            int open = added.Count(i => !CamSession.RegionClosed((JsonObject)CamSession.Regions[i]));
            CamSession.Save(doc);
            CamSession.Status = $"Added {added.Count} curve(s) to {(string)CamSession.SelectedOpJson["name"]}" + (open > 0 ? $": {open} not closed (their ends do not meet)." : ".");
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }
}
