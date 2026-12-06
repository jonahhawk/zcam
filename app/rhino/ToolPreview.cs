using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Nodes;
using Eto.Drawing;
using Eto.Forms;

namespace ZCam
{
    /// <summary>The outline of a tool in its holder, to scale: flutes, shank and holder in the
    /// colours they have in the viewport.</summary>
    public class ToolPreview : Drawable
    {
        readonly Func<JsonObject> _tool, _holder;

        public ToolPreview(int height, Func<JsonObject> tool, Func<JsonObject> holder)
        {
            _tool = tool;
            _holder = holder;
            Height = height;
        }

        static Color Fill(string key)
        {
            System.Drawing.Color c = CamSettings.Color(key);
            // Always clearly visible here, however faint it is set in the viewport.
            return Color.FromArgb(c.R, c.G, c.B, Math.Max(110, (int)c.A));
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            JsonObject tool = _tool();
            if (tool == null) return;
            List<ToolShape.Pt>[] parts;
            try { parts = ToolShape.Profiles(tool, _holder()); }
            catch { return; }
            double tall = 0, wide = 0;
            foreach (var p in parts.SelectMany(x => x))
            {
                tall = Math.Max(tall, p.Z);
                wide = Math.Max(wide, p.R);
            }
            if (tall <= 0 || wide <= 0) return;
            var g = e.Graphics;
            const float pad = 8, legend = 64;
            float w = Width - legend - 2 * pad, h = Height - 2 * pad;
            if (w < 20 || h < 20) return;
            double scale = Math.Min(w / (2 * wide), h / tall);
            float cx = pad + w / 2, bottom = Height - pad;
            string[] keys = { "color_flute", "color_shank", "color_holder" };
            string[] names = { "Flutes", "Shank", "Holder" };
            var outline = new Pen(Theme.Text, 1);
            for (int k = parts.Length - 1; k >= 0; k--)
            {
                if (parts[k].Count < 2) continue;
                // Up the right side, back down the left.
                var pts = parts[k].Select(p => new PointF(cx + (float)(p.R * scale), bottom - (float)(p.Z * scale)))
                    .Concat(parts[k].AsEnumerable().Reverse().Select(p => new PointF(cx - (float)(p.R * scale), bottom - (float)(p.Z * scale))))
                    .ToArray();
                g.FillPolygon(new SolidBrush(Fill(keys[k])), pts);
                g.DrawPolygon(outline, pts);
            }
            // The axis, and what the colours are.
            g.DrawLine(new Pen(Theme.Disabled, 1) { DashStyle = DashStyles.Dash }, cx, pad / 2, cx, Height - pad / 2);
            var font = SystemFonts.Default(8);
            float y = pad;
            for (int k = parts.Length - 1; k >= 0; k--)
            {
                if (parts[k].Count < 2) continue;
                float x = Width - legend;
                g.FillRectangle(Fill(keys[k]), x, y + 2, 10, 10);
                g.DrawRectangle(outline, x, y + 2, 10, 10);
                g.DrawText(font, Theme.Text, x + 14, y, names[k]);
                y += 16;
            }
        }
    }
}
