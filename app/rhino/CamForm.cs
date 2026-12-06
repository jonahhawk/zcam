using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json.Nodes;
using System.Threading.Tasks;
using Eto.Drawing;
using Eto.Forms;
using Rhino;

namespace ZCam
{
    /// <summary>The ZCAM panel inside Rhino: Job, Operations and Tools tabs above the machining actions.
    /// It is one of Rhino's own panels, so it docks, tabs with other panels or floats, and Rhino
    /// puts it back where it was (and as big as it was) the next time it starts.</summary>
    [System.Runtime.InteropServices.Guid("b7e4c2a1-5d3f-4e8a-9c16-2f7a8d0e4b93")]
    public class CamForm : Panel, Rhino.UI.IPanel
    {
        static CamForm _open;
        static int _tab = 1;
        // Height of the operations list (the bar under it can be dragged).
        static int _opsSplit = 190;
        bool _busy;
        readonly Label _status = new Label { Wrap = WrapMode.Word };
        // The diagrams on screen; they redraw when a value is edited.
        DiagramView _opDiagram, _toolDiagram, _jobDiagram;
        ToolPreview _toolShape;

        public static void ShowWindow()
        {
            // Rhino makes the panel the first time, and brings it to the front after that.
            Rhino.UI.Panels.OpenPanel(typeof(CamForm).GUID);
            _open?.Rebuild();
        }

        // The build's version (the same number as the .yak package), to tell builds apart.
        static readonly string VersionText = typeof(CamForm).Assembly.GetName().Version is Version v ? $"ZCAM {v.Major}.{v.Minor}.{v.Build}" : "ZCAM";

        bool _shown;

        /// <summary>The panel is on screen (not closed, and not behind another panel's tab).</summary>
        void SetShown(bool shown)
        {
            if (shown == _shown) return;
            _shown = shown;
            // A hidden model comes back when the panel goes.
            CamConduit.Instance.PanelOpen = shown;
            if (shown)
            {
                CamSession.Changed += OnChanged;
                Rebuild();
            }
            else
            {
                CamSession.Changed -= OnChanged;
                _simTimer.Stop();
                _stockTimer.Stop();
                CamSession.SimPlaying = false;
            }
            Redraw();
        }

        public void PanelShown(uint documentSerialNumber, Rhino.UI.ShowPanelReason reason) => SetShown(true);

        public void PanelHidden(uint documentSerialNumber, Rhino.UI.ShowPanelReason reason) => SetShown(false);

        public void PanelClosing(uint documentSerialNumber, bool onCloseDocument) => SetShown(false);

        /// <summary>Rhino makes the one panel, when it is first shown.</summary>
        public CamForm()
        {
            _open = this;
            MinimumSize = new Size(280, 300);
            try { BackgroundColor = Theme.Background; }
            catch { }
            _simTimer.Elapsed += (s, e) => SimTick();
            _stockTimer.Elapsed += (s, e) =>
            {
                // The slider has come to rest: fade the stock to where it is now.
                _stockTimer.Stop();
                CamSettings.SaveToDocument(Doc);
                CamSession.Grid?.Recolor();
                Redraw();
            };
            // Until Rhino says otherwise the panel counts as shown (it makes it in order to show it).
            SetShown(true);
        }

        void OnChanged() => Application.Instance.AsyncInvoke(Rebuild);

        static RhinoDoc Doc => RhinoDoc.ActiveDoc;

        void Save()
        {
            CamSession.Save(Doc);
            // A changed setting makes the operation's toolpath out of date.
            CamSession.UpdateStale();
        }

        void Redraw() => Doc?.Views.Redraw();

        void RefreshDiagrams()
        {
            _opDiagram?.Refresh();
            _toolDiagram?.Refresh();
            _jobDiagram?.Refresh();
            _toolShape?.Invalidate();
        }

        // ------------------------------------------------------------------ layout

        static readonly Size Gap = new Size(3, 3);

        public void Rebuild()
        {
            var doc = Doc;
            if (doc == null) return;
            // Nothing typed is lost when the boxes are replaced.
            TakeEdits();
            _boxes.Clear();
            try
            {
                CamSession.Ensure(doc);
            }
            catch (Exception ex)
            {
                Content = new Label { Text = "The machining engine could not start: " + ex.Message, Wrap = WrapMode.Word };
                return;
            }
            _opDiagram = _toolDiagram = _jobDiagram = null;
            _toolShape = null;
            _stockSlider = null;
            _stockBox = null;
            var tabs = new TabControl();
            tabs.Pages.Add(Page("Job", JobTab(doc)));
            tabs.Pages.Add(new TabPage { Text = "Operations", Content = OpsTab() });
            tabs.Pages.Add(Page("Tools", ToolsTab()));
            tabs.Pages.Add(Page("Simulate", SimTab()));
            tabs.Pages.Add(Page("Settings", SettingsTab(doc)));
            tabs.SelectedIndex = Math.Max(0, Math.Min(_tab, 4));
            tabs.SelectedIndexChanged += (s, e) => _tab = tabs.SelectedIndex;
            _status.Text = CamSession.Status;
            var root = new TableLayout { Padding = new Padding(4), Spacing = Gap };
            root.Rows.Add(new TableRow(tabs) { ScaleHeight = true });
            root.Rows.Add(ActionsBar());
            root.Rows.Add(_status);
            root.Rows.Add(new Label { Text = VersionText, TextColor = Theme.Disabled, TextAlignment = TextAlignment.Right });
            Content = root;
        }

        /// <summary>A tab whose content scrolls up and down and always takes the tab's width.</summary>
        public static TabPage Page(string title, Control content) => new TabPage { Text = title, Content = Scroll(content) };

        /// <summary>Content that scrolls up and down and always takes the width it is given.</summary>
        public static Scrollable Scroll(Control content)
        {
            // Left to itself, the content keeps the widest width it ever had, so the window could be
            // made wider but not narrower again. Its width is set from the tab's instead.
            const int pad = 5, scrollBar = 18;
            var holder = new Panel { Content = content };
            var scroll = new Scrollable { Content = holder, Border = BorderType.None, ExpandContentWidth = false, ExpandContentHeight = false, Padding = new Padding(pad) };
            void Fit()
            {
                int w = scroll.Width - 2 * pad - scrollBar;
                if (w > 60 && holder.Width != w) holder.Width = w;
            }
            scroll.SizeChanged += (s, e) => Fit();
            scroll.Shown += (s, e) => Fit();
            return scroll;
        }

        static Label L(string text) => new Label { Text = text, VerticalAlignment = VerticalAlignment.Center };

        static Button Btn(string text, string tip = null)
        {
            var b = new Button { Text = text, ToolTip = tip, MinimumSize = new Size(26, 0) };
            // Whatever the button does, it does with what is in the number boxes now.
            b.Click += (s, e) => TakeEdits();
            return b;
        }

        // The number boxes on screen, each with a check for a value it has not handed over yet.
        static readonly List<Action> _boxes = new List<Action>();

        /// <summary>Hand a number box's value to `apply` whenever it changes. Eto's NumericStepper does
        /// not raise ValueChanged when the new value is 0, so the value is also compared when the box
        /// loses focus, before any button acts and before the window is rebuilt.</summary>
        static void Watch(NumericStepper n, Action<double> apply)
        {
            double last = n.Value;
            void Take()
            {
                double v = n.Value;
                if (v == last) return;
                last = v;
                apply(v);
            }
            n.ValueChanged += (s, e) => Take();
            n.LostFocus += (s, e) => Take();
            _boxes.Add(Take);
        }

        static void TakeEdits()
        {
            foreach (Action take in _boxes.ToArray()) take();
        }

        NumericStepper Num(double value, int decimals, Action<double> set, double min = -1e9, double max = 1e9)
        {
            var n = new NumericStepper { Value = value, DecimalPlaces = decimals, MinValue = min, MaxValue = max, Width = 96 };
            Watch(n, v =>
            {
                set(v);
                Save();
                Redraw();
                RefreshDiagrams();
            });
            return n;
        }

        JsonArray Diagram(string name, int w, int h, int op, int tool)
        {
            var req = new JsonObject { ["cmd"] = "diagram", ["job"] = CamSession.Job.Copy(), ["diagram"] = name, ["w"] = w, ["h"] = h };
            if (op >= 0) req["op"] = op;
            if (tool >= 0) req["tool"] = tool;
            return (JsonArray)CamEngine.Call(req)["items"];
        }

        // ------------------------------------------------------------------ job tab

        Control JobTab(RhinoDoc doc)
        {
            var job = CamSession.Job;
            var t = new DynamicLayout { DefaultSpacing = Gap };
            int parts = CamSession.PartIds().Count;
            var pick = Btn("Pick part surfaces…");
            pick.Click += (s, e) => RhinoApp.RunScript("_ZCAMPickPart", false);
            t.AddRow(pick, L(parts == 0 ? "No part yet (2D only)" : $"{parts} object(s)"));

            // Metric / imperial for the whole setup: values shown, tool library, tools and G-code.
            var units = new DropDown();
            units.Items.Add("Metric (mm)");
            units.Items.Add("Imperial (inch)");
            units.SelectedIndex = CamSession.Imperial ? 1 : 0;
            units.SelectedIndexChanged += (s, e) =>
            {
                try
                {
                    CamSession.SetUnits(units.SelectedIndex == 1);
                    CamSession.Status = CamSession.Imperial
                        ? "Switched to imperial: standard tools exchanged for the nearest inch sizes. Generate again."
                        : "Switched to metric: standard tools exchanged for the nearest mm sizes. Generate again.";
                }
                catch (Exception ex)
                {
                    CamSession.Status = "Could not switch units: " + ex.Message;
                }
                Save();
                Application.Instance.AsyncInvoke(() => { Rebuild(); Redraw(); });
            };
            t.AddRow(L("Units"), units);

            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            int lp = CamSession.Imperial ? 4 : 3;
            var mat = new DropDown();
            foreach (var m in (JsonArray)CamSession.Catalog["materials"]) mat.Items.Add((string)m);
            mat.SelectedIndex = (int)job["material"];
            mat.SelectedIndexChanged += (s, e) => { job["material"] = mat.SelectedIndex; Save(); };
            t.AddRow(L("Material"), mat);

            var post = new DropDown();
            var posts = (JsonArray)CamSession.Catalog["posts"];
            foreach (JsonObject p in posts) post.Items.Add((string)p["label"]);
            post.SelectedIndex = Math.Max(0, posts.Select(p => (string)p["id"]).ToList().IndexOf((string)job["post"]));
            post.SelectedIndexChanged += (s, e) => { job["post"] = (string)posts[post.SelectedIndex]["id"]; Save(); };
            t.AddRow(L("Machine (post)"), post);
            t.AddRow(L("Max spindle (RPM)"), Num((double)job["max_spindle"], 0, v => job["max_spindle"] = v, 0));
            var low = new CheckBox
            {
                Checked = job["stock_aware"] == null || (bool)job["stock_aware"],
                ToolTip = "Between cuts, clear what earlier operations left of the stock (and the part) by the clearance, instead of always lifting above the full stock.",
            };
            low.CheckedChanged += (s, e) => { job["stock_aware"] = low.Checked == true; Save(); Redraw(); };
            t.AddRow(L("Travel low over machined areas"), low);
            t.AddRow(L("Clearance above stock (" + u + ")"), Num((double)job["clearance"] / f, lp, v => job["clearance"] = v * f, 0));

            // Where the program's X0 Y0 Z0 is in the model: anywhere. The toolpaths stay where they
            // are; the G-code is written from this point.
            var origin = CamSession.Origin();
            var pickOrigin = Btn("Pick…", "Pick the point in the model that is X0 Y0 Z0 in the program");
            pickOrigin.Click += (s, e) => RhinoApp.RunScript("_ZCAMSetOrigin", false);
            var originRow = new StackLayout { Orientation = Orientation.Horizontal, Spacing = 3, VerticalContentAlignment = VerticalAlignment.Center };
            originRow.Items.Add(Num((double)origin[0] / f, lp, v => origin[0] = v * f));
            originRow.Items.Add(pickOrigin);
            t.AddRow(L("Program origin X (" + u + ")"), originRow);
            t.AddRow(L("Program origin Y (" + u + ")"), Num((double)origin[1] / f, lp, v => origin[1] = v * f));
            t.AddRow(L("Program origin Z (" + u + ")"), Num((double)origin[2] / f, lp, v => origin[2] = v * f));

            // The job's own offsets. They start from the Settings tab's defaults when the job is new
            // and are only changed here; zero is allowed.
            var stock = (JsonObject)job["stock"];
            var fit = Btn("Fit stock", "Fit the stock around the part and the curves, with this margin and the extra on top");
            fit.Click += (s, e) =>
            {
                CamSession.StockFromModel(doc, CamSession.Offset("stock_margin"), CamSession.Offset("stock_top"));
                Save();
                Rebuild();
                Redraw();
            };
            var fitRow = new StackLayout { Orientation = Orientation.Horizontal, Spacing = 3, VerticalContentAlignment = VerticalAlignment.Center };
            fitRow.Items.Add(Num(CamSession.Offset("stock_margin") / f, lp, v => { CamSession.SetOffset("stock_margin", v * f); CamSession.StockFromModel(doc, CamSession.Offset("stock_margin"), CamSession.Offset("stock_top")); }, 0));
            fitRow.Items.Add(fit);
            t.AddRow(L("Stock margin (" + u + ")"), fitRow);
            t.AddRow(L("Extra stock on top (" + u + ")"), Num(CamSession.Offset("stock_top") / f, lp, v => { CamSession.SetOffset("stock_top", v * f); CamSession.StockFromModel(doc, CamSession.Offset("stock_margin"), CamSession.Offset("stock_top")); }, 0));
            t.AddRow(L("Avoid clearance X/Y, new operations (" + u + ")"), Num(CamSession.Offset("avoid_xy") / f, lp, v => CamSession.SetOffset("avoid_xy", v * f), 0));
            t.AddRow(L("Avoid clearance Z, new operations (" + u + ")"), Num(CamSession.Offset("avoid_z") / f, lp, v => CamSession.SetOffset("avoid_z", v * f), 0));
            var size = (JsonArray)stock["size"];
            var min = (JsonArray)stock["min"];
            var outer = new DynamicLayout { DefaultSpacing = Gap };
            outer.Add(t);
            outer.Add(new Label { Text = $"Stock {(double)size[0] / f:0.###} × {(double)size[1] / f:0.###} × {(double)size[2] / f:0.###} {u}, top at Z {((double)min[2] + (double)size[2]) / f:0.###}", Wrap = WrapMode.Word });
            _jobDiagram = new DiagramView(110, "Clearance", (d, w, h) => Diagram(d, w, h, -1, -1));
            outer.Add(_jobDiagram);
            outer.Add(null);
            return outer;
        }

        // ------------------------------------------------------------------ operations tab

        class OpRow
        {
            public int Index;
            public string Kind;
            public string Text { get; set; }
            public Action<bool> Toggle;
            bool _on;
            public bool? On
            {
                get => _on;
                set
                {
                    if ((value ?? false) == _on) return;
                    _on = value ?? false;
                    Toggle?.Invoke(_on);
                }
            }
            public OpRow(bool on) { _on = on; }
        }

        Control OpsTab()
        {
            var t = new DynamicLayout { DefaultSpacing = Gap, Padding = new Padding(5, 5, 5, 2) };
            var ops = CamSession.Ops;
            int sel = CamSession.SelectedOp;

            Button B(string text, string tip, Action act)
            {
                var b = Btn(text, tip);
                b.Click += (s, e) =>
                {
                    act();
                    Save();
                    Rebuild();
                    Redraw();
                };
                return b;
            }
            var add = Btn("＋ Add operation…", "Choose from all 2½ axis, hole and 3 axis operations");
            add.Click += (s, e) =>
            {
                string kind = new AddOpDialog().ShowModal(this);
                if (string.IsNullOrEmpty(kind)) return;
                CamSession.AddOp(kind);
                Save();
                Rebuild();
            };
            var bar = new StackLayout { Orientation = Orientation.Horizontal, Spacing = 3 };
            bar.Items.Add(add);
            bar.Items.Add(new StackLayoutItem(null, true));
            bar.Items.Add(B("▲", "Move up", () => { if (sel > 0) { Swap(sel, sel - 1); CamSession.SelectedOp = sel - 1; } }));
            bar.Items.Add(B("▼", "Move down", () => { if (sel >= 0 && sel + 1 < ops.Count) { Swap(sel, sel + 1); CamSession.SelectedOp = sel + 1; } }));
            bar.Items.Add(B("Copy", "Duplicate the selected operation", () => { if (sel >= 0) { ops.Insert(sel + 1, ops[sel].Copy()); CamSession.SelectedOp = sel + 1; } }));
            bar.Items.Add(B("✕", "Delete the selected operation", () =>
            {
                if (sel < 0) return;
                ops.RemoveAt(sel);
                CamSession.Results.Clear();
                CamSession.SelectedOp = Math.Min(sel, ops.Count - 1);
            }));
            t.Add(bar);

            // The list: on/off, icon, name and machining time.
            var rows = new List<OpRow>();
            for (int i = 0; i < ops.Count; i++)
            {
                var op = (JsonObject)ops[i];
                var res = CamSession.Results.FirstOrDefault(r => r.Op == i);
                string state = res == null ? "" : CamSession.StaleOps.Contains(i) ? "   ⟳ needs regeneration" : res.Moves.Count == 0 ? "   (empty)" : $"   ({res.Seconds / 60:0.0} min)";
                rows.Add(new OpRow((bool)op["enabled"])
                {
                    Index = i,
                    Kind = (string)op["kind"],
                    Text = $"{i + 1}. {(string)op["name"]}{state}",
                    Toggle = on => { op["enabled"] = on; Save(); Redraw(); },
                });
            }
            const int iconSize = 20;
            var grid = new GridView { ShowHeader = false, RowHeight = iconSize + 4, GridLines = GridLines.None, AllowMultipleSelection = false };
            grid.Columns.Add(new GridColumn { DataCell = new CheckBoxCell { Binding = Binding.Property<OpRow, bool?>(r => r.On) }, Editable = true, Width = 24 });
            var iconCell = new DrawableCell();
            iconCell.Paint += (s, e) =>
            {
                if (e.Item is OpRow r) CamDraw.Draw(e.Graphics, CamDraw.Icon(r.Kind, iconSize), e.ClipRectangle.X + 2, e.ClipRectangle.Y + (e.ClipRectangle.Height - iconSize) / 2);
            };
            grid.Columns.Add(new GridColumn { DataCell = iconCell, Width = iconSize + 6 });
            grid.Columns.Add(new GridColumn { DataCell = new TextBoxCell { Binding = Binding.Property<OpRow, string>(r => r.Text) }, Expand = true });
            grid.DataStore = rows;
            if (sel >= 0 && sel < rows.Count) grid.SelectedRow = sel;
            grid.SelectionChanged += (s, e) =>
            {
                int i = grid.SelectedRow;
                if (i < 0 || i == CamSession.SelectedOp) return;
                CamSession.SelectedOp = i;
                Application.Instance.AsyncInvoke(() => { Rebuild(); Redraw(); });
            };
            t.Add(grid, yscale: true);
            Control below;
            if (ops.Count == 0) below = new Panel { Padding = new Padding(5), Content = new Label { Text = "No operations yet. Press “Add operation…” to choose one.", Wrap = WrapMode.Word } };
            else if (CamSession.SelectedOpJson != null) below = Scroll(OpEditor());
            else below = new Panel();
            // Drag the bar between the list and the settings to give the list more or less room.
            var split = new Splitter
            {
                Orientation = Orientation.Vertical,
                Panel1 = t,
                Panel2 = below,
                FixedPanel = SplitterFixedPanel.Panel1,
                Panel1MinimumSize = 70,
                Panel2MinimumSize = 80,
                Position = _opsSplit,
            };
            split.PositionChanged += (s, e) => { if (split.Position >= 70) _opsSplit = split.Position; };
            return split;
        }

        static void Swap(int a, int b)
        {
            var ops = CamSession.Ops;
            var x = ops[a].Copy();
            ops[a] = ops[b].Copy();
            ops[b] = x;
            CamSession.Results.Clear();
        }

        /// <summary>Settings of the selected operation, under the diagram that explains them.</summary>
        Control OpEditor()
        {
            var op = CamSession.SelectedOpJson;
            string kind = (string)op["kind"];
            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            var info = CamSession.OpInfo(kind);
            int lenPlaces = CamSession.Imperial ? 4 : 3;
            int opIndex = CamSession.SelectedOp;
            var outer = new DynamicLayout { DefaultSpacing = Gap };

            var name = new TextBox { Text = (string)op["name"], ToolTip = (string)info["label"] };
            name.LostFocus += (s, e) =>
            {
                if (name.Text == (string)op["name"]) return;
                op["name"] = name.Text;
                Save();
                Rebuild();
            };
            var head = new TableLayout { Spacing = new Size(5, 0) };
            head.Rows.Add(new TableRow(CamDraw.IconView(kind, 28), new TableCell(name, true)));
            outer.Add(head);

            // Like the desktop app: the operation's overview, or the setting the mouse is on.
            var diagram = new DiagramView(128, null, (d, w, h) => Diagram(d, w, h, opIndex, -1));
            _opDiagram = diagram;
            outer.Add(diagram);
            void Explain(Control c, string d)
            {
                c.MouseEnter += (s, e) => diagram.Show(d);
                c.GotFocus += (s, e) => diagram.Show(d);
            }

            // Operations saved by an older version lack the newer settings: give them their defaults.
            if (op["tab_shape"] == null || op["entry"] == null || op["avoid_xy"] == null || op["sort"] == null || op["span_holes"] == null || op["use_model"] == null || op["hole_side"] == null || op["spiral"] == null || op["entry_each_level"] == null) CamSession.FillDefaults(op);

            // What the operation works on, where it must stay, and what it must keep away from.
            var geo = new DynamicLayout { DefaultSpacing = Gap };
            Control circlesRow = null;
            if ((bool)info["uses_regions"])
            {
                var regs = (JsonArray)op["regions"];
                var pick = Btn("Pick…", "Pick curves or surface edges: closed curves are regions, open curves are followed");
                pick.Click += (s, e) => RhinoApp.RunScript("_ZCAMPickRegions", false);
                var clear = Btn("Clear");
                clear.Click += (s, e) => { regs.Clear(); Save(); Rebuild(); Redraw(); };
                geo.AddRow(L($"Curves / edges: {regs.Count}"), Row(pick, clear));
                double dmin = 6.0 / f, dmax = 6.0 / f;
                var circles = Btn("Add", "Add every circle in the model with a diameter in this range");
                circles.Click += (s, e) =>
                {
                    var doc = Doc;
                    double toModel = f / CamSession.Scale(doc);
                    int n = CamSession.AddCirclesInRange(doc, dmin * toModel, dmax * toModel);
                    CamSession.Status = $"Added {n} circle(s) with diameter {dmin:0.###}–{dmax:0.###} {u}.";
                    Save();
                    Rebuild();
                    Redraw();
                };
                var from = Num(dmin, lenPlaces, v => dmin = v, 0);
                var to = Num(dmax, lenPlaces, v => dmax = v, 0);
                from.Width = to.Width = 78;
                circlesRow = Row(L("Circles Ø (" + u + ")"), from, L("to"), to, circles);
            }
            {
                var lim = op["containment"] as JsonArray ?? new JsonArray();
                var pickLim = Btn("Pick…", "Pick closed boundary curves or edges: the tool stays inside them");
                pickLim.Click += (s, e) => RhinoApp.RunScript("_ZCAMPickLimit", false);
                var clearLim = Btn("Clear");
                clearLim.Click += (s, e) => { op["containment"] = new JsonArray(); Save(); Rebuild(); Redraw(); };
                geo.AddRow(L($"Boundary Curves: {lim.Count}"), Row(pickLim, clearLim));
                var faces = CamSession.OpFaces(op);
                var pickFaces = Btn("Pick…", "Pick surfaces or single faces (Ctrl+Shift+click) to machine only those");
                pickFaces.Click += (s, e) => RhinoApp.RunScript("_ZCAMPickFaces", false);
                var clearFaces = Btn("Clear");
                clearFaces.Click += (s, e) => { op["rhino_faces"] = new JsonArray(); Save(); Rebuild(); Redraw(); };
                geo.AddRow(L($"Boundary Surfaces: {faces.Count}"), Row(pickFaces, clearFaces));
                int avoided = ((op["avoid"] as JsonArray)?.Count ?? 0) + CamSession.OpAvoid(op).Count;
                var pickAvoid = Btn("Pick…", "Pick curves or 3D objects (clamps, fixtures) the tool must keep away from");
                pickAvoid.Click += (s, e) => RhinoApp.RunScript("_ZCAMPickAvoid", false);
                var clearAvoid = Btn("Clear");
                clearAvoid.Click += (s, e) => { op["avoid"] = new JsonArray(); op["rhino_avoid"] = new JsonArray(); Save(); Rebuild(); Redraw(); };
                geo.AddRow(L($"Avoid: {avoided}"), Row(pickAvoid, clearAvoid));
                if (avoided > 0)
                {
                    var xy = Num((double)op["avoid_xy"] / f, lenPlaces, v => op["avoid_xy"] = v * f, 0);
                    xy.ToolTip = "How far the edge of the tool stays from avoided curves and objects, sideways";
                    var zc = Num((double)op["avoid_z"] / f, lenPlaces, v => op["avoid_z"] = v * f, 0);
                    zc.ToolTip = "How far the tool tip stays above avoided objects (curves are avoided at every depth)";
                    geo.AddRow(L("Avoid clearance X/Y (" + u + ")"), xy);
                    geo.AddRow(L("Avoid clearance Z (" + u + ")"), zc);
                }
            }
            outer.Add(geo);
            if (circlesRow != null) outer.Add(circlesRow);

            var t = new DynamicLayout { DefaultSpacing = Gap };
            JsonArray fields;
            try { fields = (JsonArray)CamEngine.Cmd("fields", ("kind", kind), ("op", op.Copy())); }
            catch { fields = new JsonArray(); }
            var tools = CamSession.Tools;
            foreach (JsonObject fd in fields)
            {
                string key = (string)fd["field"], label = (string)fd["label"], type = (string)fd["type"];
                string diag = (string)fd["diagram"];
                // Some settings decide which others are shown: the list is built again after them.
                bool refresh = fd["refresh"] != null && (bool)fd["refresh"];
                if (op[key] == null && type != "limit") continue;
                Control c;
                switch (type)
                {
                    case "len":
                        label += " (" + u + ")";
                        c = Num((double)op[key] / f, lenPlaces, v => op[key] = v * f);
                        break;
                    case "feed":
                        label += " (" + u + "/min)";
                        c = Num((double)op[key] / f, 1, v => op[key] = v * f, 0);
                        break;
                    case "rpm":
                        label += " (RPM)";
                        c = Num((double)op[key], 0, v => op[key] = v, 0);
                        break;
                    case "deg":
                        label += " (°)";
                        c = Num((double)op[key], 1, v => op[key] = v, -360, 360);
                        break;
                    case "pct":
                        c = Num((double)op[key], 1, v => op[key] = v, 1, 95);
                        break;
                    case "sec":
                        label += " (s)";
                        c = Num((double)op[key], 2, v => op[key] = v, 0);
                        break;
                    case "count":
                        c = Num((int)op[key], 0, v => op[key] = (int)Math.Round(v), 1, 100);
                        break;
                    case "bool":
                    {
                        var cb = new CheckBox { Checked = (bool)op[key] };
                        cb.CheckedChanged += (s, e) =>
                        {
                            op[key] = cb.Checked == true;
                            Save();
                            RefreshDiagrams();
                            if (refresh) Application.Instance.AsyncInvoke(Rebuild);
                        };
                        c = cb;
                        break;
                    }
                    case "count0":
                        c = Num((int)op[key], 0, v => op[key] = (int)Math.Round(v), 0, 100);
                        break;
                    case "choice":
                    {
                        var options = (JsonArray)fd["options"];
                        var dd = new DropDown();
                        foreach (JsonObject o in options) dd.Items.Add((string)o["label"]);
                        dd.SelectedIndex = Math.Max(0, options.Select(x => (string)x["id"]).ToList().IndexOf((string)op[key]));
                        dd.SelectedIndexChanged += (s, e) =>
                        {
                            op[key] = (string)options[dd.SelectedIndex]["id"];
                            Save();
                            Redraw();
                            RefreshDiagrams();
                            if (refresh) Application.Instance.AsyncInvoke(Rebuild);
                        };
                        c = dd;
                        break;
                    }
                    case "side":
                        c = Choice(new[] { "Outside", "Inside", "On" }, (string)op[key], v => op[key] = v);
                        break;
                    case "side2":
                        c = Choice(new[] { "Outside", "Inside" }, (string)op[key], v => op[key] = v);
                        break;
                    case "cycle":
                    {
                        var cycles = (JsonArray)CamSession.Catalog["cycles"];
                        var dd = new DropDown();
                        foreach (JsonObject cy in cycles) dd.Items.Add((string)cy["label"]);
                        dd.SelectedIndex = Math.Max(0, cycles.Select(x => (string)x["id"]).ToList().IndexOf((string)op[key]));
                        dd.SelectedIndexChanged += (s, e) => { op[key] = (string)cycles[dd.SelectedIndex]["id"]; Save(); RefreshDiagrams(); };
                        c = dd;
                        break;
                    }
                    case "limit":
                        // Boundaries are in the block above, with the other selections.
                        continue;
                    case "tool":
                    {
                        var dd = new DropDown();
                        foreach (JsonObject tl in tools) dd.Items.Add($"T{(int)tl["number"]} {(string)tl["name"]}");
                        dd.SelectedIndex = Math.Min((int)op[key], tools.Count - 1);
                        dd.SelectedIndexChanged += (s, e) =>
                        {
                            op[key] = dd.SelectedIndex;
                            if (key == "tool") CamSession.RefreshFeeds();
                            Save();
                            Application.Instance.AsyncInvoke(Rebuild);
                        };
                        c = dd;
                        break;
                    }
                    default:
                        continue;
                }
                var lab = L(label);
                Explain(lab, diag);
                Explain(c, diag);
                t.AddRow(lab, c);
            }
            var feeds = Btn("Compute feeds", "Set spindle speed and feeds from the material and the tool");
            feeds.Click += (s, e) => { CamSession.RefreshFeeds(); Save(); Rebuild(); };
            Explain(feeds, "Feeds");
            t.AddRow(null, feeds);

            outer.Add(t);
            var res = CamSession.Results.FirstOrDefault(r => r.Op == CamSession.SelectedOp);
            if (res != null && CamSession.StaleOps.Contains(CamSession.SelectedOp))
                outer.Add(new Label { Text = "⟳ The settings or the model changed since this toolpath was made (shown grey). Press Generate.", TextColor = Colors.DarkOrange, Wrap = WrapMode.Word });
            if (res != null)
                foreach (string w in res.Warnings) outer.Add(new Label { Text = "⚠ " + w, TextColor = Colors.DarkOrange, Wrap = WrapMode.Word });
            return outer;
        }

        static StackLayout Row(params Control[] items)
        {
            var row = new StackLayout { Orientation = Orientation.Horizontal, Spacing = 3, VerticalContentAlignment = VerticalAlignment.Center };
            foreach (var c in items) row.Items.Add(c);
            return row;
        }

        Control Choice(string[] values, string current, Action<string> set)
        {
            var dd = new DropDown();
            foreach (var v in values) dd.Items.Add(v);
            dd.SelectedIndex = Math.Max(0, Array.IndexOf(values, current));
            dd.SelectedIndexChanged += (s, e) => { set(values[dd.SelectedIndex]); Save(); Redraw(); RefreshDiagrams(); };
            return dd;
        }

        // ------------------------------------------------------------------ tools tab

        int _toolSel;

        Control ToolsTab()
        {
            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            var tools = CamSession.Tools;
            var kindLabels = ((JsonArray)CamSession.Catalog["tool_kinds"]).ToDictionary(k => (string)k["id"], k => (string)k["label"]);
            var outer = new DynamicLayout { DefaultSpacing = Gap };

            var list = new ListBox { Height = 118 };
            foreach (JsonObject tl in tools)
                list.Items.Add($"T{(int)tl["number"]}  {(string)tl["name"]}  ({(kindLabels.TryGetValue((string)tl["kind"], out string kl) ? kl : (string)tl["kind"])})");
            _toolSel = Math.Max(0, Math.Min(_toolSel, tools.Count - 1));
            if (tools.Count > 0) list.SelectedIndex = _toolSel;
            list.SelectedIndexChanged += (s, e) =>
            {
                if (list.SelectedIndex < 0 || list.SelectedIndex == _toolSel) return;
                _toolSel = list.SelectedIndex;
                Application.Instance.AsyncInvoke(Rebuild);
            };
            outer.Add(list);

            // The library follows the job's units: metric or fractional-inch tools.
            var lib = CamSession.Library;
            var libDd = new DropDown();
            foreach (JsonObject l in lib) libDd.Items.Add((string)l["name"]);
            libDd.SelectedIndex = 0;
            var addTool = Btn("＋ Add", CamSession.Imperial ? "Add this tool from the inch library" : "Add this tool from the metric library");
            addTool.Click += (s, e) =>
            {
                var nt = (JsonObject)lib[libDd.SelectedIndex].Copy();
                nt["number"] = tools.Select(x => (int)x["number"]).DefaultIfEmpty(0).Max() + 1;
                tools.Add(nt);
                _toolSel = tools.Count - 1;
                Save();
                Rebuild();
            };
            var libRow = new TableLayout { Spacing = Gap };
            libRow.Rows.Add(new TableRow(L(CamSession.Imperial ? "Inch library" : "Metric library"), new TableCell(libDd, true), addTool));
            outer.Add(libRow);

            if (_toolSel >= 0 && _toolSel < tools.Count)
            {
                var tl = (JsonObject)tools[_toolSel];
                int toolIndex = _toolSel;
                _toolDiagram = new DiagramView(160, "Tool", (d, w, h) => Diagram(d, w, h, -1, toolIndex));
                outer.Add(_toolDiagram);
                // The tool in its holder, to scale, as the simulation shows and checks it.
                _toolShape = new ToolPreview(190, () => tl, () => ToolShape.HolderOf(CamSession.Job, tl));
                outer.Add(_toolShape);
                var t = new DynamicLayout { DefaultSpacing = Gap };
                var tname = new TextBox { Text = (string)tl["name"] };
                tname.LostFocus += (s, e) =>
                {
                    if (tname.Text == (string)tl["name"]) return;
                    tl["name"] = tname.Text;
                    Save();
                    Rebuild();
                };
                t.AddRow(L("Name"), tname);
                var kinds = kindLabels.Keys.ToArray();
                var kindDd = new DropDown();
                foreach (string k in kinds) kindDd.Items.Add(kindLabels[k]);
                kindDd.SelectedIndex = Math.Max(0, Array.IndexOf(kinds, (string)tl["kind"]));
                kindDd.SelectedIndexChanged += (s, e) => { tl["kind"] = kinds[kindDd.SelectedIndex]; Save(); Application.Instance.AsyncInvoke(Rebuild); };
                t.AddRow(L("Type"), kindDd);
                int lp = CamSession.Imperial ? 4 : 3;
                string kind = (string)tl["kind"];
                t.AddRow(L("Number"), Num((int)tl["number"], 0, v => tl["number"] = (int)v, 1, 999));
                t.AddRow(L("Diameter (" + u + ")"), Num((double)tl["dia"] / f, lp, v => tl["dia"] = Math.Max(0.01, v * f), 0.001));
                if (kind == "CornerRadius")
                    t.AddRow(L("Corner radius (" + u + ")"), Num((double)tl["corner_r"] / f, lp, v => tl["corner_r"] = v * f, 0));
                if (kind == "VBit")
                    t.AddRow(L("Included angle (°)"), Num((double)(tl["angle"] ?? 90.0), 1, v => tl["angle"] = v, 5, 175));
                if (kind == "TSlot")
                {
                    t.AddRow(L("Cutter thickness (" + u + ")"), Num((double)tl["flute_len"] / f, lp, v => tl["flute_len"] = v * f, 0));
                    double neck = (double)(tl["neck_dia"] ?? 0.0);
                    if (neck <= 0) neck = (double)tl["dia"] * 0.4;
                    t.AddRow(L("Neck diameter (" + u + ")"), Num(neck / f, lp, v => tl["neck_dia"] = v * f, 0));
                }
                else
                {
                    t.AddRow(L("Flute length (" + u + ")"), Num((double)tl["flute_len"] / f, lp, v => tl["flute_len"] = v * f, 0));
                    // Its own diameter where it differs from the cutter's (a wide V-bit on a thin shank).
                    double shank = (double)(tl["shank_dia"] ?? 0.0);
                    if (shank <= 0) shank = (double)tl["dia"];
                    var shankBox = Num(shank / f, lp, v => tl["shank_dia"] = v * f, 0);
                    shankBox.ToolTip = "Diameter of the tool above its flutes. Where the shank meets material, the simulation shows the surface in the rub colour.";
                    t.AddRow(L("Shank diameter (" + u + ")"), shankBox);
                }
                var stick = Num((double)tl["length"] / f, lp, v => tl["length"] = v * f, 0);
                stick.ToolTip = "From the tip up to the holder's nose (stick-out)";
                t.AddRow(L("Length below holder (" + u + ")"), stick);
                // The holder it sits in: the job's default one unless it has its own.
                var holders = CamSession.Holders;
                if (holders != null && holders.Count > 0)
                {
                    int def = Math.Max(0, Math.Min(holders.Count - 1, ToolShape.DefaultHolder(CamSession.Job)));
                    var hd = new DropDown();
                    hd.Items.Add("Default (" + (string)holders[def]["name"] + ")");
                    foreach (JsonObject h in holders) hd.Items.Add((string)h["name"]);
                    int own = tl["holder"] != null ? (int)tl["holder"] : -1;
                    hd.SelectedIndex = own >= 0 && own < holders.Count ? own + 1 : 0;
                    hd.SelectedIndexChanged += (s, e) =>
                    {
                        tl["holder"] = hd.SelectedIndex > 0 ? (JsonNode)(hd.SelectedIndex - 1) : null;
                        Save();
                        Redraw();
                        RefreshDiagrams();
                    };
                    t.AddRow(L("Holder"), hd);
                }
                t.AddRow(L("Flutes"), Num((int)tl["flutes"], 0, v => tl["flutes"] = (int)v, 1, 12));
                t.AddRow(L("Tool material"), Choice(new[] { "Carbide", "Hss" }, (string)tl["material"], v => tl["material"] = v));
                outer.Add(t);
            }
            outer.Add(HoldersBox());
            outer.Add(null);
            return outer;
        }

        int _holderSel;

        /// <summary>The job's collet nuts / tool holders. One is the default and holds every tool
        /// that does not name another.</summary>
        Control HoldersBox()
        {
            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            int lp = CamSession.Imperial ? 4 : 3;
            var job = CamSession.Job;
            if (job["holders"] == null) job["holders"] = new JsonArray();
            var holders = CamSession.Holders;
            int def = ToolShape.DefaultHolder(job);
            var box = new DynamicLayout { DefaultSpacing = Gap };
            box.Add(new Label { Text = "Tool holders", Font = SystemFonts.Bold() });
            var list = new ListBox { Height = 64 };
            for (int i = 0; i < holders.Count; i++)
                list.Items.Add((string)holders[i]["name"] + (i == def ? "  (default: holds every tool without its own)" : ""));
            _holderSel = Math.Max(0, Math.Min(_holderSel, holders.Count - 1));
            if (holders.Count > 0) list.SelectedIndex = _holderSel;
            list.SelectedIndexChanged += (s, e) =>
            {
                if (list.SelectedIndex < 0 || list.SelectedIndex == _holderSel) return;
                _holderSel = list.SelectedIndex;
                Application.Instance.AsyncInvoke(Rebuild);
            };
            box.Add(list);
            var add = Btn("＋ Add", "Add another holder");
            add.Click += (s, e) =>
            {
                JsonObject h = holders.Count > 0 ? (JsonObject)holders[_holderSel].Copy() : CamSession.StandardHolder();
                h["name"] = "Holder " + (holders.Count + 1);
                holders.Add(h);
                _holderSel = holders.Count - 1;
                Save();
                Rebuild();
                Redraw();
            };
            var makeDefault = Btn("Make default", "Every tool that does not name its own holder sits in this one");
            makeDefault.Enabled = holders.Count > 0 && _holderSel != def;
            makeDefault.Click += (s, e) =>
            {
                job["default_holder"] = _holderSel;
                Save();
                Rebuild();
                Redraw();
            };
            var remove = Btn("Remove", "Remove this holder; tools that used it go back to the default one");
            remove.Enabled = holders.Count > 0;
            remove.Click += (s, e) =>
            {
                int gone = _holderSel;
                holders.RemoveAt(gone);
                // The tools and the default keep pointing at the holders they had.
                foreach (JsonObject tool in CamSession.Tools)
                {
                    if (tool["holder"] == null) continue;
                    int h = (int)tool["holder"];
                    tool["holder"] = h == gone ? null : h > gone ? (JsonNode)(h - 1) : (JsonNode)h;
                }
                job["default_holder"] = def == gone ? 0 : def > gone ? def - 1 : def;
                _holderSel = Math.Max(0, gone - 1);
                Save();
                Rebuild();
                Redraw();
            };
            box.Add(Row(add, makeDefault, remove));
            if (holders.Count > 0)
            {
                var h = (JsonObject)holders[_holderSel];
                var g = new DynamicLayout { DefaultSpacing = Gap };
                var name = new TextBox { Text = (string)h["name"] };
                name.LostFocus += (s, e) =>
                {
                    if (name.Text == (string)h["name"]) return;
                    h["name"] = name.Text;
                    Save();
                    Rebuild();
                };
                g.AddRow(L("Name"), name);
                g.AddRow(L("Diameter at the tool (" + u + ")"), Num((double)h["nose_dia"] / f, lp, v => h["nose_dia"] = v * f, 0));
                g.AddRow(L("Taper length (" + u + ")"), Num((double)h["nose_len"] / f, lp, v => h["nose_len"] = v * f, 0));
                g.AddRow(L("Body diameter (" + u + ")"), Num((double)h["body_dia"] / f, lp, v => h["body_dia"] = v * f, 0));
                g.AddRow(L("Body length (" + u + ")"), Num((double)h["body_len"] / f, lp, v => h["body_len"] = v * f, 0));
                box.Add(g);
            }
            box.Add(new Label { Text = "The holder is drawn above the tool while a simulation plays. In the solid stock model it is checked too: stock it runs into is shown in the rub colour.", Wrap = WrapMode.Word, TextColor = Theme.Disabled });
            return box;
        }

        // ------------------------------------------------------------------ simulate tab

        readonly UITimer _simTimer = new UITimer { Interval = 0.05 };
        readonly System.Diagnostics.Stopwatch _simClock = new System.Diagnostics.Stopwatch();
        Button _playBtn;
        ProgressBar _simBar;
        Label _simTime;

        static string Clock(double secs)
        {
            var t = TimeSpan.FromSeconds(Math.Max(0, secs));
            return t.TotalHours >= 1 ? $"{(int)t.TotalHours}:{t.Minutes:00}:{t.Seconds:00}" : $"{t.Minutes}:{t.Seconds:00}";
        }

        static string SpeedText(double f) => f >= 10 ? $"{f:0}× cut speed" : f >= 1 ? $"{f:0.#}× cut speed" : $"{f * 100:0}% of cut speed";

        Control SimTab()
        {
            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            var t = new DynamicLayout { DefaultSpacing = Gap };

            _playBtn = Btn(CamSession.SimPlaying ? "❚❚ Pause" : "▶ Play", "Play the machining; generates the toolpaths first when needed");
            _playBtn.Click += (s, e) => PlayPause();
            var restart = Btn("Restart", "Back to the uncut stock");
            restart.Click += (s, e) =>
            {
                StopPlaying();
                try { CamSession.RestartSim(Doc); }
                catch (Exception ex) { CamSession.Status = "Simulation: " + ex.Message; }
                Rebuild();
                Redraw();
            };
            var toEnd = Btn("To end", "Finish the simulation at once");
            toEnd.Click += (s, e) => FinishSim();
            t.Add(Row(_playBtn, restart, toEnd));
            _simBar = new ProgressBar { MinValue = 0, MaxValue = 1000 };
            _simTime = new Label();
            t.Add(_simBar);
            t.Add(_simTime);
            ShowSimProgress();

            var g = new DynamicLayout { DefaultSpacing = Gap };
            // Pace: the real cutting speed (times a factor), or a fixed number of moves / distance per update.
            string[] modes = { "time", "moves", "distance" };
            var mode = new DropDown();
            mode.Items.Add("By cut speed");
            mode.Items.Add("By moves");
            mode.Items.Add("By distance");
            mode.SelectedIndex = Math.Max(0, Array.IndexOf(modes, CamSession.SimMode));
            mode.SelectedIndexChanged += (s, e) => { CamSession.SimMode = modes[mode.SelectedIndex]; Application.Instance.AsyncInvoke(Rebuild); };
            g.AddRow(L("Simulate"), mode);
            if (CamSession.SimMode == "time")
            {
                // 0.1× … 100× on a logarithmic slider: the middle is 3×, a third along is real speed.
                var speedLabel = L(SpeedText(CamSession.SimSpeed));
                var slider = new Slider { MinValue = 0, MaxValue = 300, TickFrequency = 100, Value = (int)Math.Round((Math.Log10(CamSession.SimSpeed) + 1) * 100) };
                slider.ValueChanged += (s, e) =>
                {
                    double v = Math.Pow(10, slider.Value / 100.0 - 1);
                    // Snap to real speed near the 1× mark.
                    CamSession.SimSpeed = Math.Abs(v - 1) < 0.06 ? 1.0 : v;
                    speedLabel.Text = SpeedText(CamSession.SimSpeed);
                };
                g.AddRow(L("Speed"), slider);
                g.AddRow(null, speedLabel);
                var presets = new StackLayout { Orientation = Orientation.Horizontal, Spacing = 3 };
                foreach (double p in new[] { 0.1, 0.5, 1, 10, 100 })
                {
                    var b = Btn(p < 1 ? $"{p * 100:0}%" : $"{p:0}×", p == 1 ? "The actual cutting speed" : null);
                    b.Click += (s, e) => { CamSession.SimSpeed = p; Rebuild(); };
                    presets.Items.Add(b);
                }
                g.AddRow(null, presets);
            }
            else if (CamSession.SimMode == "moves")
                g.AddRow(L("Moves per update"), Num(CamSession.SimMoves, 0, v => CamSession.SimMoves = Math.Max(1, v), 1, 100000));
            else
                g.AddRow(L("Distance per update (" + u + ")"), Num(CamSession.SimDistance / f, CamSession.Imperial ? 4 : 3, v => CamSession.SimDistance = Math.Max(0.001, v * f), 0));

            string[] qualities = { "Standard", "Medium", "Fine", "SuperFine" };
            var quality = new DropDown { ToolTip = "How fine the simulated stock is. Finer shows sharper walls and small detail, and takes longer." };
            quality.Items.Add("Standard");
            quality.Items.Add("Medium (2× finer)");
            quality.Items.Add("Fine (3.4× finer)");
            quality.Items.Add("Super fine (6.9× finer, slow)");
            quality.SelectedIndex = Math.Max(0, Array.IndexOf(qualities, CamSession.SimQuality));
            quality.SelectedIndexChanged += (s, e) =>
            {
                CamSession.SimQuality = qualities[quality.SelectedIndex];
                // The model in the engine has the old quality: the next Play or Simulate makes a new one.
                StopPlaying();
                CamSession.SimActive = false;
                CamSession.Status = "Model quality changed: press Play or Simulate to rebuild the stock.";
                _status.Text = CamSession.Status;
            };
            g.AddRow(L("Model quality"), quality);
            string[] models = { "TriDexel", "ZMap" };
            var model = new DropDown { ToolTip = "Solid: shows undercuts (T-slot cutters) and holes that go right through. Height map: one height per cell, quick, but blind to both." };
            model.Items.Add("Solid (tri-dexel)");
            model.Items.Add("Height map");
            model.SelectedIndex = Math.Max(0, Array.IndexOf(models, CamSession.SimModel));
            model.SelectedIndexChanged += (s, e) =>
            {
                CamSession.SimModel = models[model.SelectedIndex];
                StopPlaying();
                CamSession.SimActive = false;
                CamSession.Status = "Stock model changed: press Play or Simulate to rebuild the stock.";
                _status.Text = CamSession.Status;
            };
            g.AddRow(L("Stock model"), model);
            t.Add(g);
            if (CamSession.Grid != null) t.Add(new Label { Text = CamSession.Grid.Summary, TextColor = Theme.Disabled });
            t.Add(null);
            return t;
        }

        void ShowSimProgress()
        {
            if (_simBar == null || _simTime == null) return;
            double total = CamSession.SimTotal, done = CamSession.SimElapsed;
            bool any = CamSession.SimActive && total > 0;
            _simBar.Value = any ? (int)Math.Round(1000 * Math.Min(1, done / total)) : 0;
            _simTime.Text = any ? $"{Clock(done)} of {Clock(total)} machining time" : "Press Play to simulate the machining.";
            if (_playBtn != null) _playBtn.Text = CamSession.SimPlaying ? "❚❚ Pause" : "▶ Play";
        }

        void StopPlaying()
        {
            CamSession.SimPlaying = false;
            _simTimer.Stop();
            ShowSimProgress();
        }

        void PlayPause()
        {
            if (CamSession.SimPlaying)
            {
                StopPlaying();
                return;
            }
            if (CamSession.SimActive && !CamSession.SimDone)
            {
                CamSession.SimPlaying = true;
                _simClock.Restart();
                _simTimer.Start();
                ShowSimProgress();
                return;
            }
            StartSim(() =>
            {
                CamSession.SimPlaying = true;
                _simClock.Restart();
                _simTimer.Start();
            });
        }

        /// <summary>Generate the toolpaths and set up the engine's simulation in the background, then `then`.</summary>
        void StartSim(Action then)
        {
            if (_busy) return;
            var doc = Doc;
            if (doc == null) return;
            JsonObject request;
            try { request = CamSession.BuildRequest(doc, false, false, "sim_start"); }
            catch (Exception ex)
            {
                CamSession.Status = "Could not read the part: " + ex.Message;
                _status.Text = CamSession.Status;
                return;
            }
            _busy = true;
            CamSession.Status = "Generating the toolpaths for the simulation…";
            _status.Text = CamSession.Status;
            Task.Run(() =>
            {
                JsonObject answer = null;
                string error = null;
                try { answer = (JsonObject)CamEngine.Call(request); }
                catch (Exception ex) { error = ex.Message; }
                Application.Instance.AsyncInvoke(() =>
                {
                    _busy = false;
                    if (error != null)
                    {
                        CamSession.Status = "Engine error: " + error;
                        Rebuild();
                        return;
                    }
                    CamSession.ApplySimStart(doc, answer);
                    CamSession.Status = $"Simulating {CamSession.Results.Count} operation(s), {Clock(CamSession.SimTotal)} of machining.";
                    CamConduit.Instance.Enabled = true;
                    then();
                    Rebuild();
                    Redraw();
                });
            });
        }

        /// <summary>One display update of the playing simulation.</summary>
        void SimTick()
        {
            if (!CamSession.SimPlaying || _busy) return;
            var doc = Doc;
            if (doc == null) return;
            double dt = Math.Min(0.25, _simClock.Elapsed.TotalSeconds);
            _simClock.Restart();
            string mode = CamSession.SimMode;
            double amount = mode == "moves" ? CamSession.SimMoves : mode == "distance" ? CamSession.SimDistance : dt * CamSession.SimSpeed;
            try
            {
                var answer = (JsonObject)CamEngine.Call(CamSession.StepRequest(mode, amount));
                CamSession.ApplySimStep(doc, answer);
            }
            catch (Exception ex)
            {
                CamSession.Status = "Simulation: " + ex.Message;
                _status.Text = CamSession.Status;
                CamSession.SimActive = false;
                StopPlaying();
                return;
            }
            if (CamSession.SimDone)
            {
                _simTimer.Stop();
                CamSession.Status = $"Simulation finished: {Clock(CamSession.SimTotal)} of machining.";
                _status.Text = CamSession.Status;
            }
            ShowSimProgress();
            Redraw();
        }

        /// <summary>Run the rest of the simulation at once (in the background: a fine model can take a while).</summary>
        void FinishSim()
        {
            StopPlaying();
            if (!CamSession.SimActive || CamSession.SimDone)
            {
                StartSim(FinishSim);
                return;
            }
            if (_busy) return;
            var doc = Doc;
            _busy = true;
            CamSession.Status = "Simulating to the end…";
            _status.Text = CamSession.Status;
            Task.Run(() =>
            {
                JsonObject answer = null;
                string error = null;
                try { answer = (JsonObject)CamEngine.Call(CamSession.StepRequest("end", 0)); }
                catch (Exception ex) { error = ex.Message; }
                Application.Instance.AsyncInvoke(() =>
                {
                    _busy = false;
                    if (error != null) CamSession.Status = "Simulation: " + error;
                    else
                    {
                        CamSession.ApplySimStep(doc, answer);
                        CamSession.Status = $"Simulation finished: {Clock(CamSession.SimTotal)} of machining.";
                    }
                    Rebuild();
                    Redraw();
                });
            });
        }

        // ------------------------------------------------------------------ settings tab

        static readonly string[] PathModes = { "all", "selected", "none" };
        static readonly string[] PathLabels = { "All operations", "Selected operation only", "None" };

        /// <summary>What the viewports show, colours and default offsets, for this document or as the defaults of new ones.</summary>
        Control SettingsTab(RhinoDoc doc)
        {
            var t = new DynamicLayout { DefaultSpacing = Gap };
            t.Add(new Label
            {
                Text = CamSettings.DocumentHasOwn
                    ? "This document has its own settings (saved in the file)."
                    : "This document follows the global defaults. Changing a setting here gives it its own.",
                Wrap = WrapMode.Word,
            });
            // `stock`: the simulated stock is coloured again. `bar`: the controls under the tabs show it too.
            void Changed(bool stock, bool bar)
            {
                CamSettings.SaveToDocument(Doc);
                if (stock) CamSession.Grid?.Recolor();
                Redraw();
                _toolShape?.Invalidate();
                if (bar) Application.Instance.AsyncInvoke(Rebuild);
            }
            string group = null;
            DynamicLayout g = null;
            // The number boxes, so that what is typed in them is taken even if the box has not said so yet.
            var boxes = new List<(string Key, NumericStepper Box)>();
            foreach (CamSettings.Item it in CamSettings.Items)
            {
                if (it.Group != group)
                {
                    if (g != null) t.Add(g);
                    t.Add(new Label { Text = it.Group, Font = SystemFonts.Bold() });
                    g = new DynamicLayout { DefaultSpacing = Gap };
                    group = it.Group;
                    if (it.Kind == "color") g.AddRow(null, new Label { Text = "Colour", TextColor = Theme.Disabled }, new Label { Text = "Opacity %", TextColor = Theme.Disabled });
                }
                string key = it.Key;
                bool stock = key == "color_stock" || key == "color_cut_stock" || key == "color_rub" || key == "stock_transparency" || key == "op_colors";
                if (it.Kind == "color")
                {
                    // A colour and how solid it is drawn: 100 solid, 0 not drawn at all.
                    var sc = CamSettings.Color(key);
                    var picker = new ColorPicker { Value = Color.FromArgb(sc.R, sc.G, sc.B), Width = 96 };
                    var opacity = new NumericStepper { Value = Math.Round(sc.A / 2.55), DecimalPlaces = 0, MinValue = 0, MaxValue = 100, Width = 64, ToolTip = "100: solid. Lower: see-through. 0: not drawn." };
                    void Take()
                    {
                        CamSettings.SetColor(key, picker.Value.Rb, picker.Value.Gb, picker.Value.Bb, (int)Math.Round(Math.Max(0, Math.Min(100, opacity.Value)) * 2.55));
                        Changed(stock, false);
                    }
                    picker.ValueChanged += (s, e) => Take();
                    Watch(opacity, v => Take());
                    g.AddRow(L(it.Label), picker, opacity);
                    continue;
                }
                Control c;
                if (it.Kind == "bool")
                {
                    var cb = new CheckBox { Checked = CamSettings.On(key) };
                    cb.CheckedChanged += (s, e) =>
                    {
                        CamSettings.Values[key] = cb.Checked == true;
                        Changed(stock, true);
                    };
                    c = cb;
                }
                else if (it.Kind == "paths")
                {
                    var dd = new DropDown();
                    foreach (string label in PathLabels) dd.Items.Add(label);
                    dd.SelectedIndex = Math.Max(0, Array.IndexOf(PathModes, CamSettings.Text(key)));
                    dd.SelectedIndexChanged += (s, e) =>
                    {
                        CamSettings.Values[key] = PathModes[dd.SelectedIndex];
                        Changed(false, true);
                    };
                    c = dd;
                }
                else
                {
                    bool pct = it.Kind == "percent";
                    var n = new NumericStepper { Value = CamSettings.Number(key), DecimalPlaces = pct ? 0 : it.Kind == "in" ? 4 : 3, MinValue = 0, MaxValue = pct ? 100 : 100000, Width = 96 };
                    Watch(n, v =>
                    {
                        CamSettings.Values[key] = v;
                        if (key == "stock_transparency" && _stockSlider != null) _stockSlider.Value = (int)Math.Round(v);
                        Changed(stock, false);
                    });
                    boxes.Add((key, n));
                    if (key == "stock_transparency") _stockBox = n;
                    c = n;
                }
                g.AddRow(L(it.Kind == "percent" ? it.Label + " (%)" : it.Label), c);
            }
            if (g != null) t.Add(g);

            var saveGlobal = Btn("Save as global defaults", "Use these settings for new documents and sessions");
            saveGlobal.Click += (s, e) =>
            {
                foreach (var (key, box) in boxes) CamSettings.Values[key] = box.Value;
                CamSettings.SaveToDocument(Doc);
                CamSession.Status = CamSettings.SaveAsGlobal()
                    ? "Saved as the global defaults: new documents and new jobs start with these settings."
                    : "Rhino did not keep the global defaults (its settings file could not be written). They are saved in this document only.";
                _status.Text = CamSession.Status;
            };
            var useGlobal = Btn("Use global defaults", "Drop this document's own settings and follow the global defaults");
            useGlobal.Click += (s, e) => { CamSettings.UseGlobal(Doc); CamSession.Grid?.Recolor(); Rebuild(); Redraw(); };
            var factory = Btn("Factory settings", "Back to the built-in colours and offsets in this document");
            factory.Click += (s, e) => { CamSettings.UseFactory(Doc); CamSession.Grid?.Recolor(); Rebuild(); Redraw(); };
            t.Add(Row(saveGlobal, useGlobal));
            t.Add(Row(factory));
            t.Add(new Label { Text = "The starting offsets are only copied into a job when it is new. After that the job has its own, in the Job tab; changing them here does not change a job you already have.", Wrap = WrapMode.Word, TextColor = Theme.Disabled });
            t.Add(null);
            return t;

        }

        // ------------------------------------------------------------------ actions

        Control ActionsBar()
        {
            var gen = Btn("Generate", "Compute the toolpaths of every enabled operation");
            gen.Click += (s, e) => Run(false, false);
            var sim = Btn("Simulate", "Generate, then show the stock as it is cut");
            sim.Click += (s, e) => Run(true, false);
            var post = Btn("Post G-code…", "Generate, then save the program for the chosen machine");
            post.Click += (s, e) => Run(false, true);
            var bake = Btn("Bake", "Add the toolpaths to the model as polylines");
            bake.Click += (s, e) =>
            {
                int n = CamSession.Bake(Doc);
                CamSession.Status = $"Added {n} toolpath polyline(s) on layer \"ZCAM Toolpaths\".";
                _status.Text = CamSession.Status;
            };
            var clear = Btn("Clear", "Remove the toolpath and simulation display");
            clear.Click += (s, e) =>
            {
                CamSession.Results.Clear();
                CamSession.ClearSim();
                Rebuild();
                Redraw();
            };
            var t = new DynamicLayout { DefaultSpacing = Gap };
            t.Add(Row(gen, sim, post, bake, clear));

            // What the viewports show. The same settings are in the Settings tab, with the colours.
            void Set(string key, JsonNode value, bool stock)
            {
                CamSettings.Values[key] = value;
                CamSettings.SaveToDocument(Doc);
                if (stock) CamSession.Grid?.Recolor();
                Redraw();
                // The Settings tab shows the same value.
                Application.Instance.AsyncInvoke(Rebuild);
            }
            // Which toolpaths: every operation's, the selected one's, or none.
            string mode = CamSettings.Text("show_paths");
            var paths = Row(L("Toolpaths:"));
            paths.Spacing = 8;
            RadioButton first = null;
            string[] names = { "All", "Selected", "None" };
            string[] tips = { "Show the toolpaths of every operation", "Show the toolpath of the selected operation only", "Hide the toolpaths" };
            for (int i = 0; i < PathModes.Length; i++)
            {
                string m = PathModes[i];
                var rb = first == null ? new RadioButton() : new RadioButton(first);
                rb.Text = names[i];
                rb.ToolTip = tips[i];
                rb.Checked = m == mode || (i == 0 && Array.IndexOf(PathModes, mode) < 0);
                rb.CheckedChanged += (s, e) =>
                {
                    if (rb.Checked && CamSettings.Text("show_paths") != m) Set("show_paths", m, false);
                };
                first = first ?? rb;
                paths.Items.Add(rb);
            }
            t.Add(paths);

            CheckBox Tick(string key, string text, string tip, bool stock)
            {
                var cb = new CheckBox { Text = text, ToolTip = tip, Checked = CamSettings.On(key) };
                cb.CheckedChanged += (s, e) => Set(key, cb.Checked == true, stock);
                return cb;
            }
            var show = Row(L("Show:"),
                Tick("show_avoid", "Avoid volumes", "The avoid areas and volumes of the selected operation", false),
                Tick("show_tool", "Tool", "The tool and its holder while a simulation plays", false),
                Tick("show_model", "Model", "The part's objects (the ones picked in the Job tab)", false));
            show.Spacing = 8;
            t.Add(show);
            t.Add(Tick("op_colors", "Cut areas in a colour for each operation", "Colour what each operation cut in its own colour, instead of the one cut colour. What the shank or holder rubbed keeps the rub colour.", true));

            // How see-through the simulated stock is: 0 solid, 100 not drawn.
            int fade = (int)Math.Round(Math.Max(0, Math.Min(100, CamSettings.Number("stock_transparency"))));
            var fadeLabel = L(fade + "%");
            fadeLabel.Width = 36;
            _stockSlider = new Slider { MinValue = 0, MaxValue = 100, TickFrequency = 25, Value = fade, ToolTip = "How see-through the simulated stock is drawn: 0 solid, 100 hidden" };
            _stockSlider.ValueChanged += (s, e) =>
            {
                int v = _stockSlider.Value;
                fadeLabel.Text = v + "%";
                if (Math.Abs(CamSettings.Number("stock_transparency") - v) < 0.5) return;
                CamSettings.Values["stock_transparency"] = (double)v;
                if (_stockBox != null) _stockBox.Value = v;
                // The stock is coloured again once the slider rests.
                _stockTimer.Stop();
                _stockTimer.Start();
            };
            var fadeRow = new TableLayout { Spacing = Gap };
            fadeRow.Rows.Add(new TableRow(L("Stock transparency"), new TableCell(_stockSlider, true), fadeLabel));
            t.Add(fadeRow);
            return t;
        }

        readonly UITimer _stockTimer = new UITimer { Interval = 0.2 };
        Slider _stockSlider;
        NumericStepper _stockBox;

        /// <summary>Generate (and optionally simulate / post) without freezing Rhino.</summary>
        void Run(bool simulate, bool post)
        {
            if (_busy) return;
            var doc = Doc;
            if (doc == null) return;
            JsonObject request;
            try
            {
                request = CamSession.BuildRequest(doc, simulate, post);
            }
            catch (Exception ex)
            {
                CamSession.Status = "Could not read the part: " + ex.Message;
                _status.Text = CamSession.Status;
                return;
            }
            _busy = true;
            CamSession.Status = simulate ? "Generating and simulating…" : "Generating…";
            _status.Text = CamSession.Status;
            Task.Run(() =>
            {
                JsonObject answer = null;
                string error = null;
                try { answer = (JsonObject)CamEngine.Call(request); }
                catch (Exception ex) { error = ex.Message; }
                Application.Instance.AsyncInvoke(() =>
                {
                    _busy = false;
                    if (error != null)
                    {
                        CamSession.Status = "Engine error: " + error;
                        Rebuild();
                        return;
                    }
                    CamSession.ApplyResults(doc, answer);
                    double secs = CamSession.Results.Sum(r => r.Seconds);
                    int warnings = CamSession.Results.Sum(r => r.Warnings.Count);
                    CamSession.Status = $"{CamSession.Results.Count} operation(s), machining ≈ {secs / 60:0.0} min, computed in {(long)answer["millis"]} ms." + (warnings > 0 ? $" {warnings} warning(s)." : "");
                    CamConduit.Instance.Enabled = true;
                    Rebuild();
                    Redraw();
                    if (post) SaveGCode();
                });
            });
        }

        void SaveGCode()
        {
            if (string.IsNullOrEmpty(CamSession.GCode)) return;
            var dlg = new SaveFileDialog { Title = "Save G-code", FileName = "program.nc" };
            dlg.Filters.Add(new FileFilter("G-code", ".nc", ".tap", ".gcode", ".txt"));
            if (dlg.ShowDialog(this) != DialogResult.Ok) return;
            File.WriteAllText(dlg.FileName, CamSession.GCode);
            CamSession.Status = $"Saved {CamSession.GCode.Split('\n').Length} lines of G-code to {dlg.FileName}.";
            _status.Text = CamSession.Status;
        }
    }
}
