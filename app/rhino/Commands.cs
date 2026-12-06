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
            // The ZCAM panel: Rhino docks or floats it and remembers where it was.
            Rhino.UI.Panels.RegisterPanel(this, typeof(CamForm), "ZCAM", System.Drawing.SystemIcons.Application, Rhino.UI.PanelType.System);
            RhinoDoc.EndOpenDocument += (s, e) => { CamSession.Job = null; CamSession.NotifyChanged(); };
            RhinoDoc.NewDocument += (s, e) => { CamSession.Job = null; CamSession.NotifyChanged(); };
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
            try
            {
                CamSession.Ensure(doc);
            }
            catch (Exception ex)
            {
                RhinoApp.WriteLine("ZCAM: the machining engine could not start: " + ex.Message);
                return Result.Failure;
            }
            CamForm.ShowWindow();
            CamConduit.Instance.Enabled = true;
            doc.Views.Redraw();
            return Result.Success;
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

    /// <summary>Pick the point in the model that is X0 Y0 Z0 in the program.</summary>
    public class ZCamSetOriginCommand : Command
    {
        public override string EnglishName => "ZCAMSetOrigin";

        protected override Result RunCommand(RhinoDoc doc, RunMode mode)
        {
            CamSession.Ensure(doc);
            Result r = RhinoGet.GetPoint("Program origin (X0 Y0 Z0)", false, out Point3d p);
            if (r != Result.Success) return r;
            double s = CamSession.Scale(doc);
            var o = CamSession.Origin();
            o[0] = p.X * s;
            o[1] = p.Y * s;
            o[2] = p.Z * s;
            CamSession.Save(doc);
            CamSession.Status = "Program origin set: the G-code is written from that point. Post again.";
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
            go.SetCommandPrompt("Select closed curves or surface edges to limit " + (string)CamSession.SelectedOpJson["name"]);
            go.GeometryFilter = ObjectType.Curve | ObjectType.EdgeFilter;
            go.GeometryAttributeFilter = GeometryAttributeFilter.ClosedCurve;
            go.SubObjectSelect = true;
            go.GroupSelect = true;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            int n = 0;
            foreach (ObjRef r in go.Objects())
            {
                var crv = r.Curve();
                if (crv == null || !crv.IsClosed) continue;
                bool edge = r.Edge() != null;
                string key = edge ? $"{r.ObjectId}:{r.GeometryComponentIndex.Index}" : r.ObjectId.ToString();
                string name = edge ? $"Edge {r.GeometryComponentIndex.Index}" : $"Boundary {CamSession.Regions.Count + 1}";
                int idx = CamSession.AddRegion(CamSession.RegionFromCurve(doc, crv, name, key));
                if (CamSession.AddLimitToSelectedOp(idx)) n++;
            }
            CamSession.Save(doc);
            CamSession.Status = $"{(string)CamSession.SelectedOpJson["name"]} is now limited by {n} more curve(s).";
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
            go.SetCommandPrompt("Select curves or surface edges for " + (string)CamSession.SelectedOpJson["name"]);
            go.GeometryFilter = ObjectType.Curve | ObjectType.EdgeFilter;
            go.SubObjectSelect = true;
            go.GroupSelect = true;
            go.EnablePreSelect(true, true);
            go.GetMultiple(1, 0);
            if (go.CommandResult() != Result.Success) return go.CommandResult();
            int n = 0;
            foreach (ObjRef r in go.Objects())
            {
                var crv = r.Curve();
                if (crv == null) continue;
                bool edge = r.Edge() != null;
                string key = edge ? $"{r.ObjectId}:{r.GeometryComponentIndex.Index}" : r.ObjectId.ToString();
                string name = edge ? $"Edge {r.GeometryComponentIndex.Index}" : (r.Object()?.Attributes.Name is string s && s.Length > 0 ? s : $"Curve {CamSession.Regions.Count + 1}");
                int idx = CamSession.AddRegion(CamSession.RegionFromCurve(doc, crv, name, key));
                CamSession.AddRegionToSelectedOp(idx);
                n++;
            }
            CamSession.Save(doc);
            CamSession.Status = $"Added {n} curve(s) to {(string)CamSession.SelectedOpJson["name"]}.";
            CamSession.NotifyChanged();
            doc.Views.Redraw();
            return Result.Success;
        }
    }
}
