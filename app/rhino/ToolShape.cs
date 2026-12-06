using System;
using System.Collections.Generic;
using System.Text.Json.Nodes;
using Rhino.Geometry;

namespace ZCam
{
    /// <summary>
    /// The outline of a tool in its holder, as the engine's simulation takes it: flutes (with the
    /// ball, point or rounded corner at the tip), shank and holder. Each is a profile of (radius,
    /// height above the tip) points in mm, drawn in the Tools tab and turned into the tool shown
    /// while a simulation plays.
    /// </summary>
    public static class ToolShape
    {
        public const int Flute = 0, Shank = 1, Holder = 2;

        public readonly struct Pt
        {
            public readonly double R, Z;
            public Pt(double r, double z) { R = r; Z = z; }
        }

        static double D(JsonNode n, double fallback = 0)
        {
            if (n is JsonValue v)
            {
                if (v.TryGetValue(out double d)) return d;
                if (v.TryGetValue(out int i)) return i;
            }
            return fallback;
        }

        static int I(JsonNode n, int fallback = 0)
        {
            if (n is JsonValue v)
            {
                if (v.TryGetValue(out int i)) return i;
                if (v.TryGetValue(out double d)) return (int)d;
            }
            return fallback;
        }

        /// <summary>The job's default holder (its place in the list).</summary>
        public static int DefaultHolder(JsonObject job) => I(job?["default_holder"]);

        /// <summary>The holder a tool sits in: its own, else the job's default one (null: none).</summary>
        public static JsonObject HolderOf(JsonObject job, JsonObject tool)
        {
            if (!(job?["holders"] is JsonArray holders) || holders.Count == 0) return null;
            int i = I(tool?["holder"], -1);
            if (i < 0 || i >= holders.Count) i = DefaultHolder(job);
            return i >= 0 && i < holders.Count ? holders[i] as JsonObject : null;
        }

        /// <summary>How far the tip is below the holder (mm).</summary>
        public static double Stickout(JsonObject tool) =>
            Math.Max(Math.Max(D(tool["length"]), D(tool["flute_len"])), Math.Max(D(tool["dia"]), 1.0));

        /// <summary>The three profiles (flutes, shank, holder), each from the axis out and back to the
        /// axis; an empty one is left out of the drawing.</summary>
        public static List<Pt>[] Profiles(JsonObject tool, JsonObject holder)
        {
            var parts = new[] { new List<Pt>(), new List<Pt>(), new List<Pt>() };
            string kind = (string)tool["kind"];
            double r = Math.Max(1e-3, D(tool["dia"]) * 0.5);
            double len = Stickout(tool);
            double fluteLen = D(tool["flute_len"]);
            double fl = fluteLen > 0 ? Math.Min(fluteLen, len) : len;
            double rs = D(tool["shank_dia"]) > 0 ? D(tool["shank_dia"]) * 0.5 : r;
            double top = len;
            var f = parts[Flute];
            f.Add(new Pt(0, 0));
            // Where the straight body starts above the tip's shape.
            double z0 = 0;
            switch (kind)
            {
                case "TSlot":
                {
                    double t = fluteLen > 0 ? Math.Min(fluteLen, len) : r * 0.5;
                    double neck = D(tool["neck_dia"]) > 0 ? D(tool["neck_dia"]) : D(tool["dia"]) * 0.4;
                    rs = Math.Min(neck * 0.5, r);
                    top = Math.Max(len, t + 1.0);
                    f.Add(new Pt(r, 0));
                    z0 = fl = t;
                    break;
                }
                case "VBit":
                {
                    double a = D(tool["angle"], 90);
                    if (!(a > 1 && a < 179)) a = 90;
                    double hp = r / Math.Tan(a * Math.PI / 360.0);
                    top = Math.Max(len, hp + 1.0);
                    z0 = hp;
                    break;
                }
                case "Ball":
                case "CornerRadius":
                {
                    double rc = kind == "Ball" ? r : Math.Min(Math.Max(0, D(tool["corner_r"])), r);
                    if (rc < 1e-9)
                    {
                        f.Add(new Pt(r, 0));
                        break;
                    }
                    top = Math.Max(len, rc + 1.0);
                    const int steps = 14;
                    for (int k = rc >= r - 1e-9 ? 1 : 0; k <= steps; k++)
                    {
                        double a = Math.PI / 2 * k / steps;
                        f.Add(new Pt(r - rc + rc * Math.Sin(a), rc - rc * Math.Cos(a)));
                    }
                    z0 = rc;
                    break;
                }
                case "Drill":
                    // The 118 degree point of a twist drill.
                    z0 = Math.Min(r / Math.Tan(59 * Math.PI / 180.0), len * 0.5);
                    break;
                default:
                    f.Add(new Pt(r, 0));
                    break;
            }
            double fluteTop = Math.Min(Math.Max(fl, z0), top);
            if (f[f.Count - 1].Z < z0 - 1e-9 || f.Count == 1) f.Add(new Pt(r, z0));
            if (fluteTop > z0 + 1e-9) f.Add(new Pt(r, fluteTop));
            f.Add(new Pt(0, fluteTop));
            if (top > fluteTop + 1e-9)
            {
                parts[Shank].Add(new Pt(0, fluteTop));
                parts[Shank].Add(new Pt(rs, fluteTop));
                parts[Shank].Add(new Pt(rs, top));
                parts[Shank].Add(new Pt(0, top));
            }
            if (holder != null)
            {
                double nose = Math.Max(0, D(holder["nose_dia"])) * 0.5, body = Math.Max(0, D(holder["body_dia"])) * 0.5;
                double noseLen = Math.Max(0, D(holder["nose_len"])), bodyLen = Math.Max(0, D(holder["body_len"]));
                if (noseLen + bodyLen > 1e-6 && Math.Max(nose, body) > 1e-6)
                {
                    var h = parts[Holder];
                    h.Add(new Pt(0, top));
                    if (noseLen > 1e-6)
                    {
                        h.Add(new Pt(nose, top));
                        h.Add(new Pt(body, top + noseLen));
                    }
                    else
                        h.Add(new Pt(body, top));
                    if (bodyLen > 1e-6) h.Add(new Pt(body, top + noseLen + bodyLen));
                    h.Add(new Pt(0, top + noseLen + bodyLen));
                }
            }
            return parts;
        }

        /// <summary>A profile turned round the tool's axis, with the tip at the origin.</summary>
        /// <param name="scale">Millimetres → model units.</param>
        static Mesh Lathe(List<Pt> profile, double scale)
        {
            if (profile.Count < 2) return null;
            const int around = 40;
            var mesh = new Mesh();
            // Each stretch of the profile has its own two rings, so corners stay crisp.
            for (int k = 0; k + 1 < profile.Count; k++)
            {
                Pt a = profile[k], b = profile[k + 1];
                if (Math.Abs(a.R - b.R) < 1e-9 && Math.Abs(a.Z - b.Z) < 1e-9) continue;
                int first = mesh.Vertices.Count;
                for (int i = 0; i < around; i++)
                {
                    double ang = 2 * Math.PI * i / around, c = Math.Cos(ang), s = Math.Sin(ang);
                    mesh.Vertices.Add(a.R * c * scale, a.R * s * scale, a.Z * scale);
                    mesh.Vertices.Add(b.R * c * scale, b.R * s * scale, b.Z * scale);
                }
                for (int i = 0; i < around; i++)
                {
                    int p = first + 2 * i, q = first + 2 * ((i + 1) % around);
                    mesh.Faces.AddFace(p, q, q + 1, p + 1);
                }
            }
            mesh.Normals.ComputeNormals();
            mesh.Compact();
            return mesh;
        }

        static string _key;
        static Mesh[] _meshes;

        /// <summary>Meshes of a tool's flutes, shank and holder (null where there is none), tip at the
        /// origin, in model units. The last tool asked for is kept.</summary>
        public static Mesh[] Meshes(JsonObject tool, JsonObject holder, double scale)
        {
            string key = tool.ToJsonString() + (holder?.ToJsonString() ?? "") + scale.ToString("R");
            if (key == _key && _meshes != null) return _meshes;
            List<Pt>[] parts = Profiles(tool, holder);
            _meshes = new[] { Lathe(parts[Flute], scale), Lathe(parts[Shank], scale), Lathe(parts[Holder], scale) };
            _key = key;
            return _meshes;
        }
    }
}
