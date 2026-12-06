using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text.Json.Nodes;
using Rhino;

namespace ZCam
{
    /// <summary>
    /// What the viewports show, display colours (each with its own opacity) and default offsets. Three layers: the built-in values, the global defaults
    /// (kept by Rhino for this user, used by every new document and session) and the document's own
    /// values (saved in the .3dm). The document's values win; a document without its own values
    /// follows the global defaults.
    /// </summary>
    public static class CamSettings
    {
        const string Section = "ZCAM";
        const string Entry = "settings";

        /// <summary>One setting: its key, the label in the Settings tab, and what kind of value it is
        /// ("color", "percent", "bool", "paths", "in" or "mm").</summary>
        public readonly struct Item
        {
            public readonly string Key, Label, Kind, Group;
            public readonly JsonNode Default;
            public Item(string group, string key, string label, string kind, JsonNode def)
            {
                Group = group; Key = key; Label = label; Kind = kind; Default = def;
            }
        }

        public static readonly Item[] Items =
        {
            new Item("Show in the viewport", "show_paths", "Toolpaths", "paths", "all"),
            new Item("Show in the viewport", "show_avoid", "Avoid volumes", "bool", true),
            new Item("Show in the viewport", "show_tool", "Tool and holder", "bool", true),
            new Item("Show in the viewport", "show_model", "Model (the part's objects)", "bool", true),
            new Item("Show in the viewport", "stock_transparency", "Stock transparency", "percent", 0),
            new Item("Show in the viewport", "op_colors", "Cut areas in a colour for each operation", "bool", false),
            new Item("Selections", "color_curves", "Curves / edges", "color", "#FF8C00FF"),
            new Item("Selections", "color_boundary", "Boundary curves and surfaces", "color", "#28C85A59"),
            new Item("Selections", "color_avoid", "Avoid areas and volumes", "color", "#E6282859"),
            new Item("Toolpaths", "color_cut", "Cut moves", "color", "#00AADCFF"),
            new Item("Toolpaths", "color_plunge", "Plunge moves", "color", "#E6C800FF"),
            new Item("Toolpaths", "color_rapid", "Rapid moves", "color", "#FF0000FF"),
            new Item("Toolpaths", "color_retract", "Retract moves", "color", "#DC00DCFF"),
            new Item("Toolpaths", "color_span", "Spans over holes in boundary faces", "color", "#82FF00FF"),
            new Item("Toolpaths", "color_stale", "Out of date (needs regeneration)", "color", "#969696FF"),
            new Item("Simulated stock", "color_stock", "Stock", "color", "#FF9B00FF"),
            new Item("Simulated stock", "color_cut_stock", "Cut surfaces", "color", "#C8C8C8FF"),
            new Item("Simulated stock", "color_rub", "Rubbed by the shank or holder", "color", "#FF4FB0FF"),
            new Item("Tool", "color_flute", "Flutes", "color", "#FAC81EFF"),
            new Item("Tool", "color_shank", "Shank", "color", "#AAB0BAFF"),
            new Item("Tool", "color_holder", "Holder", "color", "#4F6A8FB4"),
            new Item("Starting offsets of new jobs (inch)", "avoid_xy_in", "Avoid clearance X/Y (in)", "in", 0.25),
            new Item("Starting offsets of new jobs (inch)", "avoid_z_in", "Avoid clearance Z (in)", "in", 1.0),
            new Item("Starting offsets of new jobs (inch)", "stock_margin_in", "Stock margin (in)", "in", 0.1),
            new Item("Starting offsets of new jobs (inch)", "stock_top_in", "Extra stock on top (in)", "in", 0.04),
            new Item("Starting offsets of new jobs (metric)", "avoid_xy_mm", "Avoid clearance X/Y (mm)", "mm", 6.0),
            new Item("Starting offsets of new jobs (metric)", "avoid_z_mm", "Avoid clearance Z (mm)", "mm", 25.0),
            new Item("Starting offsets of new jobs (metric)", "stock_margin_mm", "Stock margin (mm)", "mm", 2.0),
            new Item("Starting offsets of new jobs (metric)", "stock_top_mm", "Extra stock on top (mm)", "mm", 1.0),
        };

        /// <summary>Raised when a value changes (the panel's controls and the simulated stock follow).</summary>
        public static event Action Changed;

        public static void RaiseChanged() => Changed?.Invoke();

        /// <summary>The values in use for the active document.</summary>
        public static JsonObject Values = Factory();

        /// <summary>The active document has its own values (otherwise it follows the global defaults).</summary>
        public static bool DocumentHasOwn;

        public static JsonObject Factory()
        {
            var o = new JsonObject();
            foreach (Item it in Items) o[it.Key] = it.Default.Copy();
            return o;
        }

        static JsonObject Merge(JsonObject onto, string json)
        {
            if (string.IsNullOrEmpty(json)) return onto;
            try
            {
                if (JsonNode.Parse(json) is JsonObject o)
                {
                    foreach (Item it in Items)
                        if (o[it.Key] != null) onto[it.Key] = o[it.Key].Copy();
                    // Settings saved before colours had their own opacity.
                    foreach (string name in new[] { "boundary", "avoid" })
                        if (o["color_" + name] is JsonNode c && ((string)c).Length == 7 && o[name + "_opacity"] is JsonNode pct)
                            onto["color_" + name] = (string)c + ((int)Math.Round(Math.Max(0, Math.Min(100, (double)pct)) * 2.55)).ToString("X2");
                    if (o["color_tool"] is JsonNode tool && o["color_flute"] == null) onto["color_flute"] = tool.Copy();
                }
            }
            catch { }
            return onto;
        }

        static string GlobalJson
        {
            get
            {
                try { return ZCamPlugIn.Instance?.Settings.GetString(Entry, "") ?? ""; }
                catch { return ""; }
            }
            set
            {
                try { ZCamPlugIn.Instance?.Settings.SetString(Entry, value); }
                catch { }
            }
        }

        /// <summary>Built-in values with the user's global defaults on top.</summary>
        public static JsonObject Global() => Merge(Factory(), GlobalJson);

        /// <summary>Read the settings for a document: its own if it has any, else the global defaults.</summary>
        public static void Load(RhinoDoc doc)
        {
            string own = doc?.Strings.GetValue(Section, Entry);
            if (string.IsNullOrEmpty(own)) own = doc?.Strings.GetValue(CamSession.LegacySection, Entry);
            DocumentHasOwn = !string.IsNullOrEmpty(own);
            Values = Merge(Global(), own);
        }

        /// <summary>Keep the current values in the document.</summary>
        public static void SaveToDocument(RhinoDoc doc)
        {
            if (doc == null) return;
            doc.Strings.SetString(Section, Entry, Values.ToJsonString());
            DocumentHasOwn = true;
        }

        /// <summary>Make the current values the defaults of new documents and sessions. Says whether
        /// Rhino took them (they are read back) and writes them to disk straight away.</summary>
        public static bool SaveAsGlobal()
        {
            string json = Values.ToJsonString();
            GlobalJson = json;
            try { ZCamPlugIn.Instance?.SaveSettings(); }
            catch { }
            return GlobalJson == json;
        }

        /// <summary>Drop the document's own values: it follows the global defaults again.</summary>
        public static void UseGlobal(RhinoDoc doc)
        {
            doc?.Strings.Delete(Section, Entry);
            DocumentHasOwn = false;
            Values = Global();
        }

        /// <summary>Back to the built-in values (in the document; the global defaults are kept until saved).</summary>
        public static void UseFactory(RhinoDoc doc)
        {
            Values = Factory();
            SaveToDocument(doc);
        }

        /// <summary>A colour with its opacity: "#RRGGBBAA" ("#RRGGBB" is solid).</summary>
        public static System.Drawing.Color Color(string key)
        {
            try
            {
                string s = ((string)Values[key] ?? "#808080").TrimStart('#');
                uint v = uint.Parse(s, NumberStyles.HexNumber, CultureInfo.InvariantCulture);
                if (s.Length <= 6) v = (v << 8) | 255;
                return System.Drawing.Color.FromArgb((int)(v & 255), (int)(v >> 24) & 255, (int)(v >> 16) & 255, (int)(v >> 8) & 255);
            }
            catch { return System.Drawing.Color.FromArgb(255, 128, 128, 128); }
        }

        public static void SetColor(string key, int r, int g, int b, int a) => Values[key] = $"#{r:X2}{g:X2}{b:X2}{a:X2}";

        /// <summary>How see-through a colour is drawn: 0 solid … 1 invisible.</summary>
        public static double Transparency(string colorKey) => 1.0 - Color(colorKey).A / 255.0;

        public static double Number(string key)
        {
            // A value typed in is held as it was given (a whole number stays one); one read from a file is not.
            if (Values[key] is JsonValue v)
            {
                if (v.TryGetValue(out double d)) return d;
                if (v.TryGetValue(out int i)) return i;
            }
            return 0;
        }

        public static bool On(string key)
        {
            try { return (bool)Values[key]; }
            catch { return true; }
        }

        public static string Text(string key)
        {
            try { return (string)Values[key] ?? ""; }
            catch { return ""; }
        }

        /// <summary>A colour that stands apart from its neighbours, for the n-th operation.</summary>
        public static System.Drawing.Color OpColor(int n, int alpha)
        {
            // Hues a golden angle apart; every other one a little darker.
            double h = (n * 137.508 + 200.0) % 360.0 / 60.0, v = n % 2 == 0 ? 0.95 : 0.78, sat = 0.72;
            double c = v * sat, x = c * (1 - Math.Abs(h % 2 - 1)), m = v - c;
            (double r, double g, double b) = (int)h switch { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
            return System.Drawing.Color.FromArgb(alpha, (int)((r + m) * 255), (int)((g + m) * 255), (int)((b + m) * 255));
        }

        /// <summary>A default offset in millimetres, for the job's units ("avoid_xy", "avoid_z", "stock_margin", "stock_top").</summary>
        public static double OffsetMm(string name, bool imperial) => imperial ? Number(name + "_in") * 25.4 : Number(name + "_mm");
    }
}
