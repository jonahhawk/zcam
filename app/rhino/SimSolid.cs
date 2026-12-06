using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Nodes;
using Rhino.Geometry;

namespace ZCam
{
    /// <summary>What the display needs of a simulated stock, whichever model the engine ran.</summary>
    public interface ISimStock
    {
        /// <summary>The meshes to draw.</summary>
        IReadOnlyList<Mesh> Meshes { get; }
        BoundingBox Bounds { get; }
        /// <summary>A line about the model's size, for the Simulate tab.</summary>
        string Summary { get; }
        /// <summary>Apply what a simulation step changed.</summary>
        void Patch(JsonObject patch);
        /// <summary>Take the colours and transparency from the settings again.</summary>
        void Recolor();
    }

    /// <summary>The colours of a simulated stock, as the settings had them when it was last coloured.</summary>
    public sealed class StockColors
    {
        public const int Rub = 0x8000, Unknown = 0x7fff;
        readonly System.Drawing.Color _stock, _cut, _rub;
        readonly bool _byOp;

        public StockColors()
        {
            // The slider fades the whole stock, on top of each colour's own opacity.
            double keep = 1.0 - Math.Max(0, Math.Min(100, CamSettings.Number("stock_transparency"))) / 100.0;
            System.Drawing.Color Fade(string key)
            {
                System.Drawing.Color c = CamSettings.Color(key);
                return System.Drawing.Color.FromArgb((int)Math.Round(c.A * keep), c);
            }
            _stock = Fade("color_stock");
            _cut = Fade("color_cut_stock");
            _rub = Fade("color_rub");
            _byOp = CamSettings.On("op_colors");
        }

        /// <summary>The colour of a surface from the engine's tag: 0 the stock's own face, else the
        /// operation that cut it (its place in the job plus one), plus `Rub` where the shank or the
        /// holder touched it.</summary>
        public System.Drawing.Color Of(int tag)
        {
            if (tag == 0) return _stock;
            if ((tag & Rub) != 0) return _rub;
            int op = (tag & Unknown) - 1;
            return _byOp && op >= 0 && op < Unknown - 1 ? CamSettings.OpColor(op, _cut.A) : _cut;
        }
    }

    /// <summary>
    /// The solid (tri-dexel) stock for display: the engine hands over its surface in blocks of
    /// triangles with a normal at every corner, and after each step only the blocks that changed.
    /// Undercuts and holes right through the stock show as they are.
    /// </summary>
    public class SimSolid : ISimStock
    {
        // Numbers a corner: x, y, z, normal x, y, z, and the tag (see StockColors.Of).
        const int Stride = 7;
        StockColors _colors = new StockColors();
        readonly Dictionary<int, Mesh> _blocks = new Dictionary<int, Mesh>();
        // What the engine sent for each block, kept to colour it again.
        readonly Dictionary<int, float[]> _raw = new Dictionary<int, float[]>();
        readonly double _inv;
        readonly long _rays;
        List<Mesh> _all;

        public IReadOnlyList<Mesh> Meshes => _all ?? (_all = _blocks.Values.ToList());
        public BoundingBox Bounds { get; }
        public string Summary => $"Stock model: solid, {_rays:N0} rays, {_blocks.Values.Sum(m => (long)m.Faces.Count):N0} triangles.";

        /// <param name="sim">The engine's answer: min, max, rays (per axis) and `chunks`.</param>
        /// <param name="inv">Millimetres → model units.</param>
        public SimSolid(JsonObject sim, double inv)
        {
            _inv = inv;
            var mn = (JsonArray)sim["min"];
            var mx = (JsonArray)sim["max"];
            Bounds = new BoundingBox(
                new Point3d((double)mn[0] * inv, (double)mn[1] * inv, (double)mn[2] * inv),
                new Point3d((double)mx[0] * inv, (double)mx[1] * inv, (double)mx[2] * inv));
            if (sim["rays"] is JsonArray r)
            {
                long nx = (long)r[0], ny = (long)r[1], nz = (long)r[2];
                _rays = nx * ny + nx * nz + ny * nz;
            }
            Patch(sim);
        }

        public void Patch(JsonObject patch)
        {
            if (!(patch["chunks"] is JsonArray chunks)) return;
            foreach (JsonObject c in chunks)
            {
                int id = (int)c["id"];
                if (c["vb"] == null)
                {
                    _blocks.Remove(id);
                    _raw.Remove(id);
                    continue;
                }
                float[] v = SimGrid.Unpack((string)c["vb"], int.MaxValue);
                _raw[id] = v;
                _blocks[id] = Build(v);
            }
            _all = null;
        }

        Mesh Build(float[] v)
        {
            int corners = v.Length / Stride;
            var verts = new Point3f[corners];
            var colors = new System.Drawing.Color[corners];
            for (int k = 0; k < corners; k++)
            {
                int o = k * Stride;
                verts[k] = new Point3f((float)(v[o] * _inv), (float)(v[o + 1] * _inv), (float)(v[o + 2] * _inv));
                colors[k] = SimGrid.Lit(_colors.Of((int)v[o + 6]), v[o + 3], v[o + 4], v[o + 5]);
            }
            var faces = new MeshFace[corners / 3];
            for (int f = 0; f < faces.Length; f++) faces[f] = new MeshFace(3 * f, 3 * f + 1, 3 * f + 2);
            var mesh = new Mesh();
            mesh.Vertices.UseDoublePrecisionVertices = false;
            mesh.Vertices.AddVertices(verts);
            mesh.VertexColors.SetColors(colors);
            mesh.Faces.AddFaces(faces);
            return mesh;
        }

        public void Recolor()
        {
            _colors = new StockColors();
            foreach (var kv in _raw) _blocks[kv.Key] = Build(kv.Value);
            _all = null;
        }
    }
}
