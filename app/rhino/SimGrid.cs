using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Nodes;
using Rhino.Geometry;

namespace ZCam
{
    /// <summary>
    /// The simulated stock for display: one vertex per cell of the engine's height grid, in tiles,
    /// plus side walls. The colours carry the lighting (floors bright, walls darker the more they
    /// turn from the light), so every cut surface can be told from the next. While a simulation
    /// plays, only the tiles a step changed are rebuilt, which keeps even a very fine model quick.
    /// </summary>
    public class SimGrid : ISimStock
    {
        // Cells along the side of a tile.
        const int Tile = 192;
        // Where the light comes from (up, and from the front left), and how dark the unlit side is.
        static readonly Vector3d Light = Unit(new Vector3d(-0.40, -0.50, 0.77));
        const double Ambient = 0.28;
        // How much darker the deepest cut is than the shallowest.
        const double DepthShade = 0.5;

        StockColors _colors = new StockColors();
        readonly int _nx, _ny, _tx, _ty;
        readonly double _x0, _y0, _h, _top, _bottom, _inv;
        readonly float[] _z;
        // What cut each cell (see StockColors.Of).
        readonly ushort[] _tag;
        readonly Mesh[] _tiles;
        Mesh _walls;
        List<Mesh> _all;

        static Vector3d Unit(Vector3d v)
        {
            v.Unitize();
            return v;
        }

        /// <summary>The meshes to draw.</summary>
        public IReadOnlyList<Mesh> Meshes => _all ?? (_all = _tiles.Append(_walls).Where(m => m != null).ToList());

        public int Cells => _nx * _ny;

        public string Summary => $"Stock model: height map, {Cells:N0} cells.";

        public BoundingBox Bounds => new BoundingBox(
            new Point3d((_x0 - _h) * _inv, (_y0 - _h) * _inv, _bottom * _inv),
            new Point3d((_x0 + _nx * _h) * _inv, (_y0 + _ny * _h) * _inv, _top * _inv));

        /// <summary>Heights packed by the engine: 32-bit floats, little-endian, as base64 text.</summary>
        internal static float[] Unpack(string text, int count)
        {
            byte[] bytes = Convert.FromBase64String(text);
            var values = new float[Math.Min(count, bytes.Length / 4)];
            Buffer.BlockCopy(bytes, 0, values, 0, values.Length * 4);
            return values;
        }

        static float[] Heights(JsonObject o, int count, float fill)
        {
            if (o["zb"] != null) return Unpack((string)o["zb"], count);
            if (o["z"] is JsonArray list) return list.Select(v => (float)(double)v).ToArray();
            var flat = new float[count];
            for (int k = 0; k < count; k++) flat[k] = fill;
            return flat;
        }

        /// <summary>The cells' tags: `tagb` (16-bit numbers as base64 text), `tag` (a list) or none.</summary>
        static ushort[] Tags(JsonObject o, int count)
        {
            var tags = new ushort[count];
            if (o["tagb"] != null)
            {
                byte[] bytes = Convert.FromBase64String((string)o["tagb"]);
                Buffer.BlockCopy(bytes, 0, tags, 0, Math.Min(count * 2, bytes.Length / 2 * 2));
            }
            else if (o["tag"] is JsonArray list)
                for (int k = 0; k < count && k < list.Count; k++) tags[k] = (ushort)(int)list[k];
            return tags;
        }

        /// <param name="sim">The engine's grid: nx, ny, x0, y0, h, top, bottom and the heights (mm)
        /// as `zb` (packed), `z` (a list) or neither when the stock is uncut.</param>
        /// <param name="inv">Millimetres → model units.</param>
        public SimGrid(JsonObject sim, double inv)
        {
            _nx = (int)sim["nx"];
            _ny = (int)sim["ny"];
            _x0 = (double)sim["x0"];
            _y0 = (double)sim["y0"];
            _h = (double)sim["h"];
            _top = (double)sim["top"];
            _bottom = (double)sim["bottom"];
            _inv = inv;
            _z = Heights(sim, _nx * _ny, (float)_top);
            if (_z.Length != _nx * _ny) Array.Resize(ref _z, _nx * _ny);
            _tag = Tags(sim, _nx * _ny);
            _tx = Math.Max(1, (_nx - 1 + Tile - 1) / Tile);
            _ty = Math.Max(1, (_ny - 1 + Tile - 1) / Tile);
            _tiles = new Mesh[_tx * _ty];
            for (int t = 0; t < _tiles.Length; t++) _tiles[t] = BuildTile(t % _tx, t / _tx);
            _walls = BuildWalls();
        }

        /// <summary>A colour as lit from the light's direction, for a surface facing `n`.</summary>
        internal static System.Drawing.Color Lit(System.Drawing.Color c, double nx, double ny, double nz)
        {
            double len = Math.Sqrt(nx * nx + ny * ny + nz * nz);
            double facing = len > 0 ? Math.Max(0, (nx * Light.X + ny * Light.Y + nz * Light.Z) / len) : 0;
            double k = Ambient + (1 - Ambient) * facing;
            return System.Drawing.Color.FromArgb(c.A, (int)(c.R * k), (int)(c.G * k), (int)(c.B * k));
        }

        /// <summary>The colour of the stock's surface at a cell: cut or uncut, lit by its slope.</summary>
        System.Drawing.Color ColorAt(int i, int j)
        {
            int il = Math.Max(0, i - 1), ir = Math.Min(_nx - 1, i + 1), jl = Math.Max(0, j - 1), jr = Math.Min(_ny - 1, j + 1);
            double dx = ir > il ? (_z[j * _nx + ir] - _z[j * _nx + il]) / ((ir - il) * _h) : 0;
            double dy = jr > jl ? (_z[jr * _nx + i] - _z[jl * _nx + i]) / ((jr - jl) * _h) : 0;
            double z = _z[j * _nx + i];
            int tag = _tag[j * _nx + i];
            // An uncut cell is only ever marked as the top of a wall the shank rubbed.
            if (z >= _top - 1e-3) return Lit(_colors.Of(tag & StockColors.Rub), -dx, -dy, 1.0);
            // Cut surfaces get darker with depth, so each level stands apart from the one above.
            double deep = Math.Max(0, Math.Min(1, (_top - z) / Math.Max(1e-9, _top - _bottom)));
            double k = 1.0 - DepthShade * deep;
            System.Drawing.Color c = _colors.Of(tag == 0 ? StockColors.Unknown : tag);
            return Lit(System.Drawing.Color.FromArgb(c.A, (int)(c.R * k), (int)(c.G * k), (int)(c.B * k)), -dx, -dy, 1.0);
        }

        /// <summary>One tile of the top surface; neighbouring tiles share their edge cells.</summary>
        Mesh BuildTile(int tx, int ty)
        {
            int i0 = tx * Tile, j0 = ty * Tile;
            int i1 = Math.Min(_nx - 1, i0 + Tile), j1 = Math.Min(_ny - 1, j0 + Tile);
            int w = i1 - i0 + 1, hgt = j1 - j0 + 1;
            if (w < 2 || hgt < 2) return null;
            var verts = new Point3f[w * hgt];
            var colors = new System.Drawing.Color[w * hgt];
            for (int j = j0; j <= j1; j++)
                for (int i = i0; i <= i1; i++)
                {
                    int k = (j - j0) * w + i - i0;
                    verts[k] = new Point3f((float)((_x0 + i * _h) * _inv), (float)((_y0 + j * _h) * _inv), (float)(_z[j * _nx + i] * _inv));
                    colors[k] = ColorAt(i, j);
                }
            var faces = new MeshFace[(w - 1) * (hgt - 1)];
            for (int j = 0; j < hgt - 1; j++)
                for (int i = 0; i < w - 1; i++)
                {
                    int a = j * w + i;
                    faces[j * (w - 1) + i] = new MeshFace(a, a + 1, a + w + 1, a + w);
                }
            var mesh = new Mesh();
            mesh.Vertices.UseDoublePrecisionVertices = false;
            mesh.Vertices.AddVertices(verts);
            mesh.VertexColors.SetColors(colors);
            mesh.Faces.AddFaces(faces);
            return mesh;
        }

        /// <summary>The four sides of the stock, from the edge of the top surface down to the bottom.</summary>
        Mesh BuildWalls()
        {
            var mesh = new Mesh();
            mesh.Vertices.UseDoublePrecisionVertices = false;
            void Side(IEnumerable<(int i, int j)> cells, double nx, double ny)
            {
                System.Drawing.Color c = Lit(_colors.Of(0), nx, ny, 0);
                int first = mesh.Vertices.Count, n = 0;
                foreach (var (i, j) in cells)
                {
                    float x = (float)((_x0 + i * _h) * _inv), y = (float)((_y0 + j * _h) * _inv);
                    mesh.Vertices.Add(x, y, (float)(_z[j * _nx + i] * _inv));
                    mesh.Vertices.Add(x, y, (float)(_bottom * _inv));
                    mesh.VertexColors.Add(c);
                    mesh.VertexColors.Add(c);
                    n++;
                }
                for (int k = 0; k + 1 < n; k++) mesh.Faces.AddFace(first + 2 * k, first + 2 * k + 2, first + 2 * k + 3, first + 2 * k + 1);
            }
            Side(Enumerable.Range(0, _nx).Select(i => (i, 0)), 0, -1);
            Side(Enumerable.Range(0, _nx).Select(i => (i, _ny - 1)), 0, 1);
            Side(Enumerable.Range(0, _ny).Select(j => (0, j)), -1, 0);
            Side(Enumerable.Range(0, _ny).Select(j => (_nx - 1, j)), 1, 0);
            return mesh;
        }

        /// <summary>Apply the cells a simulation step changed: i0, j0, ni, nj and their heights.</summary>
        public void Patch(JsonObject patch)
        {
            int i0 = (int)patch["i0"], j0 = (int)patch["j0"], ni = (int)patch["ni"], nj = (int)patch["nj"];
            if (i0 < 0 || j0 < 0 || ni < 1 || nj < 1 || i0 + ni > _nx || j0 + nj > _ny) return;
            float[] z = Heights(patch, ni * nj, (float)_top);
            if (z.Length != ni * nj) return;
            ushort[] tags = Tags(patch, ni * nj);
            for (int j = 0; j < nj; j++)
            {
                Array.Copy(z, j * ni, _z, (j0 + j) * _nx + i0, ni);
                Array.Copy(tags, j * ni, _tag, (j0 + j) * _nx + i0, ni);
            }
            // The tiles the changed cells are in; one cell further out, where the shading changed too.
            int a0 = Math.Max(0, i0 - 1), a1 = Math.Min(_nx - 1, i0 + ni), b0 = Math.Max(0, j0 - 1), b1 = Math.Min(_ny - 1, j0 + nj);
            for (int ty = Math.Max(0, (b0 - 1) / Tile); ty <= Math.Min(_ty - 1, b1 / Tile); ty++)
                for (int tx = Math.Max(0, (a0 - 1) / Tile); tx <= Math.Min(_tx - 1, a1 / Tile); tx++)
                    _tiles[ty * _tx + tx] = BuildTile(tx, ty);
            if (i0 == 0 || j0 == 0 || i0 + ni == _nx || j0 + nj == _ny) _walls = BuildWalls();
            _all = null;
        }

        public void Recolor()
        {
            _colors = new StockColors();
            for (int t = 0; t < _tiles.Length; t++) _tiles[t] = BuildTile(t % _tx, t / _tx);
            _walls = BuildWalls();
            _all = null;
        }
    }
}
