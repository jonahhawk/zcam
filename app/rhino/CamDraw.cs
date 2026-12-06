using System;
using System.Collections.Generic;
using System.Text.Json.Nodes;
using Eto.Drawing;
using Eto.Forms;

namespace ZCam
{
    /// <summary>
    /// Draws the engine's icons and diagrams. They are the desktop app's own drawings: the engine sends
    /// them as a list of shapes (paths, rectangles, circles, texts) and this paints them with Eto.
    /// </summary>
    public static class CamDraw
    {
        static readonly Dictionary<(string, int), JsonArray> Icons = new Dictionary<(string, int), JsonArray>();
        static readonly Dictionary<float, Font> FontCache = new Dictionary<float, Font>();

        /// <summary>The icon of an operation kind, `size` pixels square (cached).</summary>
        public static JsonArray Icon(string kind, int size)
        {
            if (Icons.TryGetValue((kind, size), out JsonArray items)) return items;
            try { items = (JsonArray)CamEngine.Cmd("op_icon", ("kind", kind), ("size", size))["items"]; }
            catch { items = new JsonArray(); }
            Icons[(kind, size)] = items;
            return items;
        }

        static Color Col(JsonNode n)
        {
            uint v = (uint)(long)n;
            return Color.FromArgb((int)((v >> 16) & 255), (int)((v >> 8) & 255), (int)(v & 255), (int)(v >> 24));
        }

        static Font FontOf(float px)
        {
            if (!FontCache.TryGetValue(px, out Font f))
            {
                // The engine gives text sizes in pixels; fonts are in points.
                f = SystemFonts.Default(px * 0.75f);
                FontCache[px] = f;
            }
            return f;
        }

        /// <summary>Paint a shape list with its top-left corner at (x, y).</summary>
        public static void Draw(Graphics g, JsonArray items, float x, float y)
        {
            if (items == null) return;
            g.SaveTransform();
            g.TranslateTransform(x, y);
            g.AntiAlias = true;
            foreach (JsonNode node in items)
            {
                var it = (JsonArray)node;
                switch ((string)it[0])
                {
                    case "path":
                    {
                        var flat = (JsonArray)it[1];
                        var pts = new PointF[flat.Count / 2];
                        for (int i = 0; i < pts.Length; i++) pts[i] = new PointF((float)flat[2 * i], (float)flat[2 * i + 1]);
                        if (pts.Length < 2) break;
                        bool closed = (bool)it[2];
                        Color fill = Col(it[3]), stroke = Col(it[5]);
                        float w = (float)it[4];
                        if (fill.A > 0 && pts.Length > 2) g.FillPolygon(fill, pts);
                        if (w > 0 && stroke.A > 0)
                        {
                            using (var pen = new Pen(stroke, w) { LineJoin = PenLineJoin.Round, LineCap = PenLineCap.Round })
                            {
                                if (closed) g.DrawPolygon(pen, pts);
                                else g.DrawLines(pen, pts);
                            }
                        }
                        break;
                    }
                    case "rect":
                    {
                        var r = new RectangleF((float)it[1], (float)it[2], (float)it[3] - (float)it[1], (float)it[4] - (float)it[2]);
                        float round = (float)it[5];
                        if (round > 0.5f)
                        {
                            using (var path = GraphicsPath.GetRoundRect(r, Math.Min(round, Math.Min(r.Width, r.Height) / 2)))
                                g.FillPath(Col(it[6]), path);
                        }
                        else g.FillRectangle(Col(it[6]), r);
                        break;
                    }
                    case "circle":
                    {
                        float cx = (float)it[1], cy = (float)it[2], rad = (float)it[3], w = (float)it[5];
                        Color fill = Col(it[4]), stroke = Col(it[6]);
                        if (fill.A > 0) g.FillEllipse(fill, cx - rad, cy - rad, 2 * rad, 2 * rad);
                        if (w > 0 && stroke.A > 0)
                            using (var pen = new Pen(stroke, w)) g.DrawEllipse(pen, cx - rad, cy - rad, 2 * rad, 2 * rad);
                        break;
                    }
                    case "text":
                    {
                        string s = (string)it[5];
                        Font font = FontOf((float)it[6]);
                        SizeF size = g.MeasureString(font, s);
                        g.DrawText(font, Col(it[7]), (float)it[1] - (float)it[3] * size.Width, (float)it[2] - (float)it[4] * size.Height, s);
                        break;
                    }
                }
            }
            g.RestoreTransform();
        }

        /// <summary>A small control showing an operation's icon.</summary>
        public static Drawable IconView(string kind, int size)
        {
            var d = new Drawable { Size = new Size(size, size) };
            d.Paint += (s, e) => Draw(e.Graphics, Icon(kind, size), 0, 0);
            return d;
        }
    }

    /// <summary>
    /// A diagram panel that explains a setting. `fetch(diagram, width, height)` asks the engine for the
    /// shapes; a null diagram name means the operation's overview.
    /// </summary>
    public class DiagramView : Drawable
    {
        readonly Func<string, int, int, JsonArray> _fetch;
        readonly string _home;
        string _diagram;
        JsonArray _items;
        int _w;

        public DiagramView(int height, string diagram, Func<string, int, int, JsonArray> fetch)
        {
            _fetch = fetch;
            _home = diagram;
            _diagram = diagram;
            Height = height;
        }

        /// <summary>Show another diagram (null: back to the one it started with).</summary>
        public void Show(string diagram)
        {
            diagram = diagram ?? _home;
            if (diagram == _diagram) return;
            _diagram = diagram;
            Refresh();
        }

        /// <summary>The values changed: draw again.</summary>
        public void Refresh()
        {
            _items = null;
            Invalidate();
        }

        protected override void OnSizeChanged(EventArgs e)
        {
            base.OnSizeChanged(e);
            Invalidate();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            int w = Math.Max(120, Math.Min(Width, 380));
            if (_items == null || w != _w)
            {
                _w = w;
                try { _items = _fetch(_diagram, w, Height); }
                catch { _items = new JsonArray(); }
            }
            e.Graphics.SetClip(new RectangleF(0, 0, w, Height));
            CamDraw.Draw(e.Graphics, _items, 0, 0);
            e.Graphics.ResetClip();
        }
    }

    /// <summary>Rhino's own appearance (light or dark, or the user's colours) for the plug-in's windows.</summary>
    public static class Theme
    {
        static Color Paint(Rhino.ApplicationSettings.PaintColor which, Color fallback)
        {
            try
            {
                System.Drawing.Color c = Rhino.ApplicationSettings.AppearanceSettings.GetPaintColor(which);
                return Color.FromArgb(c.R, c.G, c.B);
            }
            catch { return fallback; }
        }

        public static Color Text => Paint(Rhino.ApplicationSettings.PaintColor.TextEnabled, SystemColors.ControlText);
        public static Color Disabled => Paint(Rhino.ApplicationSettings.PaintColor.TextDisabled, SystemColors.DisabledText);
        public static Color Background => Paint(Rhino.ApplicationSettings.PaintColor.PanelBackground, SystemColors.Control);

        /// <summary>Give a window Rhino's colours; its controls follow Rhino's theme.</summary>
        public static void Apply(Window window)
        {
            try { Rhino.UI.EtoExtensions.UseRhinoStyle(window); }
            catch { }
            try { window.BackgroundColor = Background; }
            catch { }
        }
    }

    /// <summary>The gallery for adding an operation: every operation with its icon, by group.</summary>
    public class AddOpDialog : Dialog<string>
    {
        class Tile : Drawable
        {
            const int Icon = 36;
            readonly string _kind, _label;
            bool _hot;
            public event Action Picked;

            public Tile(string kind, string label)
            {
                _kind = kind;
                _label = label;
                Size = new Size(94, 78);
                ToolTip = label;
                Cursor = Cursors.Pointer;
                MouseEnter += (s, e) => { _hot = true; Invalidate(); };
                MouseLeave += (s, e) => { _hot = false; Invalidate(); };
                MouseUp += (s, e) => Picked?.Invoke();
            }

            protected override void OnPaint(PaintEventArgs e)
            {
                var g = e.Graphics;
                if (_hot)
                    using (var path = GraphicsPath.GetRoundRect(new RectangleF(0.5f, 0.5f, Width - 1, Height - 1), 4))
                    {
                        g.FillPath(Color.FromArgb(0, 150, 205, 40), path);
                        g.DrawPath(Color.FromArgb(0, 150, 205), path);
                    }
                CamDraw.Draw(g, CamDraw.Icon(_kind, Icon), (Width - Icon) / 2f, 4);
                var text = new FormattedText
                {
                    Text = _label,
                    Font = SystemFonts.Default(8),
                    ForegroundBrush = new SolidBrush(Theme.Text),
                    MaximumSize = new SizeF(Width - 4, Height - Icon - 5),
                    Wrap = FormattedTextWrapMode.Word,
                    Alignment = FormattedTextAlignment.Center,
                    Trimming = FormattedTextTrimming.None,
                };
                g.DrawText(text, new PointF(2, Icon + 5));
            }
        }

        public AddOpDialog()
        {
            Title = "Add operation";
            Theme.Apply(this);
            Resizable = false;
            Padding = new Padding(8);
            var layout = new DynamicLayout { DefaultSpacing = new Size(2, 2) };
            var kinds = (JsonArray)CamSession.Catalog["ops"];
            string group = null;
            var row = new List<Control>();
            void Flush()
            {
                if (row.Count == 0) return;
                while (row.Count < 4) row.Add(null);
                layout.AddRow(row.ToArray());
                row.Clear();
            }
            layout.BeginVertical();
            foreach (JsonObject k in kinds)
            {
                string g = (string)k["group"];
                if (g != group)
                {
                    Flush();
                    layout.EndVertical();
                    layout.Add(new Label { Text = g, Font = SystemFonts.Bold() });
                    layout.BeginVertical(spacing: new Size(2, 2));
                    group = g;
                }
                string kind = (string)k["kind"];
                var tile = new Tile(kind, (string)k["label"]);
                tile.Picked += () => Close(kind);
                row.Add(tile);
                if (row.Count == 4) Flush();
            }
            Flush();
            layout.EndVertical();
            var cancel = new Button { Text = "Cancel" };
            cancel.Click += (s, e) => Close(null);
            AbortButton = cancel;
            layout.AddSeparateRow(null, cancel);
            Content = layout;
        }
    }
}
