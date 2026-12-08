using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json.Nodes;
using Eto.Drawing;
using Eto.Forms;
using Rhino;

namespace ZCam
{
    /// <summary>The Operations tab: the machining job as a tree. The job has one machine, post, stock
    /// and set of fixtures, and one or more setups; a setup is a group of operations with its own
    /// work zero, which is always its first item.</summary>
    public partial class CamForm
    {
        /// <summary>What is selected in the tree: "op" (CamSession.SelectedOp), "zero" or "setup"
        /// (CamSession.SelectedSetup), or "job".</summary>
        static string _selKind = "op";
        static readonly HashSet<int> _collapsed = new HashSet<int>();
        static bool _jobCollapsed;

        class Node : TreeGridItem
        {
            /// <summary>"job", "info", "setup", "zero" or "op".</summary>
            public string Type;
            /// <summary>The setup's or the operation's place in its list.</summary>
            public int Index;
            public Image Icon { get; set; }
            public string Text { get; set; }
            /// <summary>Switched on or off; null for items that have no switch.</summary>
            public bool? On;
        }

        // ------------------------------------------------------------------ icons

        static readonly Dictionary<string, Image> _treeIcons = new Dictionary<string, Image>();
        const int TreeIconSize = 18;

        /// <summary>The icon of a tree item: "op:Kind" for an operation, or "job", "machine", "post",
        /// "stock", "fixtures", "setup", "zero".</summary>
        static Image TreeIcon(string key)
        {
            if (_treeIcons.TryGetValue(key, out Image img)) return img;
            const int n = TreeIconSize;
            var bmp = new Bitmap(n, n, PixelFormat.Format32bppRgba);
            try
            {
                using (var g = new Graphics(bmp))
                {
                    g.AntiAlias = true;
                    var edge = Color.FromArgb(40, 40, 40);
                    if (key.StartsWith("op:")) CamDraw.Draw(g, CamDraw.Icon(key.Substring(3), n), 0, 0);
                    else switch (key)
                    {
                        case "zero":
                            // The work zero mark: a disc in black and white quarters.
                            g.FillEllipse(Colors.White, 2, 2, n - 4, n - 4);
                            g.FillPie(Colors.Black, 2, 2, n - 4, n - 4, 0, 90);
                            g.FillPie(Colors.Black, 2, 2, n - 4, n - 4, 180, 90);
                            g.DrawEllipse(edge, 2, 2, n - 4, n - 4);
                            break;
                        case "setup":
                            // A block with its axes.
                            g.FillRectangle(Color.FromArgb(240, 200, 70), 6, 3, 10, 9);
                            g.DrawRectangle(edge, 6, 3, 10, 9);
                            g.DrawLine(new Pen(Color.FromArgb(40, 90, 230), 2), 3, 15, 3, 5);
                            g.DrawLine(new Pen(Color.FromArgb(230, 40, 40), 2), 3, 15, 13, 15);
                            break;
                        case "job":
                            g.FillRectangle(Color.FromArgb(235, 190, 80), 2, 6, 14, 10);
                            g.FillRectangle(Color.FromArgb(235, 190, 80), 2, 3, 7, 4);
                            g.DrawRectangle(edge, 2, 6, 14, 10);
                            break;
                        case "machine":
                            g.FillRectangle(Color.FromArgb(70, 130, 210), 3, 2, 12, 5);
                            g.FillRectangle(Color.FromArgb(70, 130, 210), 7, 7, 4, 5);
                            g.FillRectangle(Color.FromArgb(120, 120, 120), 2, 13, 14, 3);
                            break;
                        case "post":
                            g.FillRectangle(Colors.White, 4, 2, 10, 14);
                            g.DrawRectangle(edge, 4, 2, 10, 14);
                            for (int y = 5; y <= 12; y += 3) g.DrawLine(Color.FromArgb(90, 90, 90), 6, y, 12, y);
                            break;
                        case "stock":
                            g.FillRectangle(Color.FromArgb(240, 150, 50), 3, 5, 12, 10);
                            g.DrawRectangle(edge, 3, 5, 12, 10);
                            g.DrawLine(edge, 3, 5, 6, 2);
                            g.DrawLine(edge, 15, 5, 17, 2);
                            g.DrawLine(edge, 6, 2, 17, 2);
                            break;
                        default:
                            // Fixtures: a clamp.
                            g.FillRectangle(Color.FromArgb(130, 110, 190), 3, 3, 4, 12);
                            g.FillRectangle(Color.FromArgb(130, 110, 190), 3, 3, 11, 4);
                            g.FillRectangle(Color.FromArgb(130, 110, 190), 3, 11, 11, 4);
                            break;
                    }
                }
            }
            catch { }
            _treeIcons[key] = bmp;
            return bmp;
        }

        // ------------------------------------------------------------------ the tree

        Control OpsTab()
        {
            CamSession.NormalizeSetups();
            var t = new DynamicLayout { DefaultSpacing = Gap, Padding = new Padding(5, 5, 5, 2) };
            var ops = CamSession.Ops;
            var setups = CamSession.Setups;
            // What is selected still has to be there.
            if (_selKind == "op" && CamSession.SelectedOpJson == null) _selKind = "setup";
            if (_selKind != "op") CamSession.SelectedOp = -1;
            else CamSession.SelectedSetup = CamSession.SetupOf(CamSession.SelectedOpJson);
            CamSession.SelectedSetup = Math.Max(0, Math.Min(setups.Count - 1, CamSession.SelectedSetup));
            int sel = CamSession.SelectedOp, selSetup = CamSession.SelectedSetup;

            Button B(string text, string tip, Action act)
            {
                var b = Btn(text, tip);
                b.Click += (s, e) =>
                {
                    act();
                    CamSession.NormalizeSetups();
                    Save();
                    Rebuild();
                    Redraw();
                };
                return b;
            }
            var add = Btn("＋ Operation…", "Add an operation to " + CamSession.SetupTitle(selSetup) + ": choose from all 2½ axis, hole and 3 axis operations");
            add.Click += (s, e) =>
            {
                string kind = new AddOpDialog().ShowModal(this);
                if (string.IsNullOrEmpty(kind)) return;
                CamSession.AddOp(kind);
                _selKind = "op";
                _collapsed.Remove(CamSession.SelectedSetup);
                Save();
                Rebuild();
            };
            var bar = new StackLayout { Orientation = Orientation.Horizontal, Spacing = 3 };
            bar.Items.Add(add);
            bar.Items.Add(B("＋ Setup", "Add a setup: a group of operations with its own work zero", () =>
            {
                setups.Add(CamSession.NewSetup("Setup"));
                CamSession.SelectedSetup = setups.Count - 1;
                CamSession.SelectedOp = -1;
                _selKind = "setup";
            }));
            bar.Items.Add(new StackLayoutItem(null, true));
            bar.Items.Add(B("▲", "Move up (an operation at the top of its setup goes to the setup before)", () =>
            {
                if (_selKind == "op" && sel >= 0) MoveOp(sel, -1);
                else if (_selKind == "setup" && selSetup > 0) { SwapSetups(selSetup, selSetup - 1); CamSession.SelectedSetup = selSetup - 1; }
            }));
            bar.Items.Add(B("▼", "Move down (an operation at the end of its setup goes to the setup after)", () =>
            {
                if (_selKind == "op" && sel >= 0) MoveOp(sel, 1);
                else if (_selKind == "setup" && selSetup + 1 < setups.Count) { SwapSetups(selSetup, selSetup + 1); CamSession.SelectedSetup = selSetup + 1; }
            }));
            bar.Items.Add(B("Copy", "Duplicate the selected operation, or the selected setup with its operations", () =>
            {
                if (_selKind == "op" && sel >= 0)
                {
                    ops.Insert(sel + 1, ops[sel].Copy());
                    CamSession.Results.Clear();
                    CamSession.SelectedOp = sel + 1;
                }
                else if (_selKind == "setup") CopySetup(selSetup);
            }));
            bar.Items.Add(B("✕", "Delete the selected operation, or the selected setup with its operations", () =>
            {
                if (_selKind == "op" && sel >= 0)
                {
                    ops.RemoveAt(sel);
                    CamSession.Results.Clear();
                    // The next operation of the setup, else the one before, else the setup itself.
                    var left = CamSession.OpsOf(selSetup);
                    if (left.Count == 0) _selKind = "setup";
                    else CamSession.SelectedOp = left.Contains(sel) ? sel : left[left.Count - 1];
                }
                else if (_selKind == "setup") DeleteSetup(selSetup);
            }));
            t.Add(bar);

            var job = CamSession.Job;
            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            var root = new Node { Type = "job", Text = "Machining Job", Icon = TreeIcon("job"), Expanded = !_jobCollapsed };
            Node selected = _selKind == "job" ? root : null;
            Node Info(string icon, string text) => new Node { Type = "info", Text = text, Icon = TreeIcon(icon) };
            string machine = (string)job["machine"];
            root.Children.Add(Info("machine", "Machine - " + (string.IsNullOrWhiteSpace(machine) ? "3 Axis" : machine)));
            var posts = (JsonArray)CamSession.Catalog["posts"];
            string post = posts.OfType<JsonObject>().Where(p => (string)p["id"] == (string)job["post"]).Select(p => (string)p["label"]).FirstOrDefault() ?? (string)job["post"];
            root.Children.Add(Info("post", "Post - " + post));
            var size = (JsonArray)job["stock"]["size"];
            root.Children.Add(Info("stock", $"Stock - {(double)size[0] / f:0.###} × {(double)size[1] / f:0.###} × {(double)size[2] / f:0.###} {u}"));
            int fixtures = CamSession.Fixtures().Count;
            root.Children.Add(Info("fixtures", "Fixtures - " + (fixtures == 0 ? "None" : fixtures + " object(s)")));
            for (int si = 0; si < setups.Count; si++)
            {
                var mine = CamSession.OpsOf(si);
                var sn = new Node
                {
                    Type = "setup", Index = si, Text = CamSession.SetupTitle(si), Icon = TreeIcon("setup"), Expanded = !_collapsed.Contains(si),
                    // The setup's switch: all of its operations at once.
                    On = mine.Count == 0 ? (bool?)null : mine.Any(i => (bool)ops[i]["enabled"]),
                };
                if (_selKind == "setup" && si == selSetup) selected = sn;
                var zero = new Node { Type = "zero", Index = si, Text = "Work Zero", Icon = TreeIcon("zero") };
                if (_selKind == "zero" && si == selSetup) selected = zero;
                sn.Children.Add(zero);
                foreach (int i in mine)
                {
                    var op = (JsonObject)ops[i];
                    var res = CamSession.Results.FirstOrDefault(r => r.Op == i);
                    string state = res == null ? "" : CamSession.StaleOps.Contains(i) ? "   ⟳ needs regeneration" : res.Moves.Count == 0 ? "   (empty)" : $"   ({res.Seconds / 60:0.0} min)";
                    var on = new Node { Type = "op", Index = i, Text = (string)op["name"] + state, Icon = TreeIcon("op:" + (string)op["kind"]), On = (bool)op["enabled"] };
                    if (_selKind == "op" && i == sel) selected = on;
                    sn.Children.Add(on);
                }
                root.Children.Add(sn);
            }

            var tree = new TreeGridView { ShowHeader = false, RowHeight = TreeIconSize + 4, AllowMultipleSelection = false };
            tree.Columns.Add(new GridColumn
            {
                DataCell = new ImageTextCell { ImageBinding = Binding.Property<Node, Image>(n => n.Icon), TextBinding = Binding.Property<Node, string>(n => n.Text) },
                Expand = true,
            });
            // On / off: a box that is clicked.
            var onCell = new DrawableCell();
            onCell.Paint += (s, e) =>
            {
                if (!(e.Item is Node n) || n.On == null) return;
                float x = e.ClipRectangle.X + 3, y = e.ClipRectangle.Y + (e.ClipRectangle.Height - 13) / 2;
                e.Graphics.AntiAlias = true;
                e.Graphics.DrawRectangle(Theme.Text, x, y, 13, 13);
                if (n.On != true) return;
                var pen = new Pen(Theme.Text, 2);
                e.Graphics.DrawLine(pen, x + 3, y + 7, x + 6, y + 10);
                e.Graphics.DrawLine(pen, x + 6, y + 10, x + 11, y + 3);
            };
            tree.Columns.Add(new GridColumn { DataCell = onCell, Width = 24 });
            tree.DataStore = new TreeGridItemCollection { root };
            if (selected != null)
            {
                try { tree.SelectedItem = selected; }
                catch { }
            }
            tree.CellClick += (s, e) =>
            {
                if (e.Column != 1 || !(e.Item is Node n) || n.On == null) return;
                bool on = n.On != true;
                if (n.Type == "op") ops[n.Index]["enabled"] = on;
                else foreach (int i in CamSession.OpsOf(n.Index)) ops[i]["enabled"] = on;
                Save();
                Application.Instance.AsyncInvoke(() => { Rebuild(); Redraw(); });
            };
            tree.SelectedItemChanged += (s, e) =>
            {
                if (!(tree.SelectedItem is Node n)) return;
                switch (n.Type)
                {
                    case "op":
                        if (_selKind == "op" && CamSession.SelectedOp == n.Index) return;
                        _selKind = "op";
                        CamSession.SelectedOp = n.Index;
                        CamSession.SelectedSetup = CamSession.SetupOf(ops[n.Index] as JsonObject);
                        break;
                    case "zero":
                    case "setup":
                        if (_selKind == n.Type && CamSession.SelectedSetup == n.Index) return;
                        _selKind = n.Type;
                        CamSession.SelectedSetup = n.Index;
                        CamSession.SelectedOp = -1;
                        break;
                    case "info":
                        // The machine, post, stock and fixtures are set in the Job tab.
                        _selKind = "job";
                        CamSession.SelectedOp = -1;
                        _tab = 0;
                        break;
                    default:
                        if (_selKind == "job") return;
                        _selKind = "job";
                        CamSession.SelectedOp = -1;
                        break;
                }
                Application.Instance.AsyncInvoke(() => { Rebuild(); Redraw(); });
            };
            tree.Collapsed += (s, e) =>
            {
                if (!(e.Item is Node n)) return;
                if (n.Type == "setup") _collapsed.Add(n.Index);
                else if (n.Type == "job") _jobCollapsed = true;
            };
            tree.Expanded += (s, e) =>
            {
                if (!(e.Item is Node n)) return;
                if (n.Type == "setup") _collapsed.Remove(n.Index);
                else if (n.Type == "job") _jobCollapsed = false;
            };
            t.Add(tree, yscale: true);

            Control below;
            if (_selKind == "op" && CamSession.SelectedOpJson != null) below = Scroll(OpEditor());
            else if (_selKind == "zero") below = Scroll(ZeroEditor(selSetup));
            else if (_selKind == "setup") below = Scroll(SetupEditor(selSetup));
            else below = new Panel
            {
                Padding = new Padding(5),
                Content = new Label { Text = "A machining job is one machine, post, stock and set of fixtures (Job tab), and one or more setups. Each setup is a group of operations with its own work zero.", Wrap = WrapMode.Word },
            };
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

        /// <summary>Move an operation one place up (-1) or down (1): past its neighbour in the same
        /// setup, or, at the end of its setup, into the setup next to it.</summary>
        static void MoveOp(int i, int dir)
        {
            var ops = CamSession.Ops;
            var op = (JsonObject)ops[i];
            int setup = CamSession.SetupOf(op), j = i + dir;
            if (j >= 0 && j < ops.Count && CamSession.SetupOf(ops[j] as JsonObject) == setup)
            {
                Swap(i, j);
                CamSession.SelectedOp = j;
            }
            else if (setup + dir >= 0 && setup + dir < CamSession.Setups.Count)
            {
                // It keeps its place in the list: the last of the setup before, or the first of the one after.
                op["setup"] = setup + dir;
                CamSession.SelectedSetup = setup + dir;
                _collapsed.Remove(setup + dir);
            }
        }

        static void SwapSetups(int a, int b)
        {
            var setups = CamSession.Setups;
            var x = setups[a].Copy();
            setups[a] = setups[b].Copy();
            setups[b] = x;
            foreach (JsonObject op in CamSession.Ops.OfType<JsonObject>())
            {
                int s = (int)op["setup"];
                op["setup"] = s == a ? b : s == b ? a : s;
            }
            bool ca = _collapsed.Contains(a), cb = _collapsed.Contains(b);
            if (ca != cb)
            {
                _collapsed.Remove(ca ? a : b);
                _collapsed.Add(ca ? b : a);
            }
            CamSession.Results.Clear();
        }

        static void CopySetup(int si)
        {
            var setups = CamSession.Setups;
            var ops = CamSession.Ops;
            var copy = (JsonObject)setups[si].Copy();
            copy["name"] = (string)copy["name"] + " - Copy";
            var mine = CamSession.OpsOf(si).Select(i => (JsonObject)ops[i].Copy()).ToList();
            foreach (JsonObject op in ops.OfType<JsonObject>())
                if ((int)op["setup"] > si) op["setup"] = (int)op["setup"] + 1;
            setups.Insert(si + 1, copy);
            foreach (JsonObject op in mine)
            {
                op["setup"] = si + 1;
                ops.Add(op);
            }
            CamSession.Results.Clear();
            CamSession.SelectedSetup = si + 1;
        }

        void DeleteSetup(int si)
        {
            var setups = CamSession.Setups;
            var ops = CamSession.Ops;
            if (setups.Count <= 1)
            {
                CamSession.Status = "A job has at least one setup.";
                return;
            }
            var mine = CamSession.OpsOf(si);
            if (mine.Count > 0 && MessageBox.Show(this, $"Delete {CamSession.SetupTitle(si)} and its {mine.Count} operation(s)?", "ZCAM", MessageBoxButtons.YesNo, MessageBoxType.Question) != DialogResult.Yes) return;
            for (int k = mine.Count - 1; k >= 0; k--) ops.RemoveAt(mine[k]);
            setups.RemoveAt(si);
            foreach (JsonObject op in ops.OfType<JsonObject>())
                if ((int)op["setup"] > si) op["setup"] = (int)op["setup"] - 1;
            _collapsed.Clear();
            CamSession.Results.Clear();
            CamSession.SelectedSetup = Math.Max(0, si - 1);
        }

        // ------------------------------------------------------------------ work zero and setup

        /// <summary>The work zero of a setup: where its program's X0 Y0 Z0 is in the model, which
        /// way its X axis points, and the work offset the machine keeps it in.</summary>
        Control ZeroEditor(int si)
        {
            var doc = Doc;
            var su = (JsonObject)CamSession.Setups[si];
            var origin = (JsonArray)su["origin"];
            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            int lp = CamSession.Imperial ? 4 : 3;
            var outer = new DynamicLayout { DefaultSpacing = Gap };
            var head = new TableLayout { Spacing = new Size(5, 0) };
            head.Rows.Add(new TableRow(new ImageView { Image = TreeIcon("zero") }, new TableCell(new Label { Text = "Work Zero  ·  " + CamSession.SetupTitle(si), Font = SystemFonts.Bold(), VerticalAlignment = VerticalAlignment.Center }, true)));
            outer.Add(head);
            outer.Add(new Label { Text = "The point in the model that is X0 Y0 Z0 in this setup's program. The toolpaths stay where they are; the setup's G-code is written from this point.", Wrap = WrapMode.Word, TextColor = Theme.Disabled });
            // The stock of a flat drawing sits at the first setup's zero.
            void Moved()
            {
                if (si == 0) CamSession.StockFromModel(doc, CamSession.Offset("stock_margin"), CamSession.Offset("stock_top"));
            }
            var t = new DynamicLayout { DefaultSpacing = Gap };
            var pick = Btn("Pick…", "Pick the point in the model that is X0 Y0 Z0 in this setup's program");
            pick.Click += (s, e) => RhinoApp.RunScript("_ZCAMSetOrigin", false);
            t.AddRow(L("X (" + u + ")"), Row(Num((double)origin[0] / f, lp, v => origin[0] = v * f), pick));
            t.AddRow(L("Y (" + u + ")"), Num((double)origin[1] / f, lp, v => origin[1] = v * f));
            t.AddRow(L("Z (" + u + ")"), Num((double)origin[2] / f, lp, v => { origin[2] = v * f; Moved(); }));
            var turn = Num((double)(su["rotation"] ?? 0.0), 2, v => su["rotation"] = v, -360, 360);
            turn.ToolTip = "Which way the program's X axis points, in degrees from the model's X axis, turned about Z. For a part that sits turned on the machine's table.";
            t.AddRow(L("X axis direction (°)"), turn);
            var wcs = new DropDown { ToolTip = "The work offset the machine keeps this zero in" };
            for (int g = 54; g <= 59; g++) wcs.Items.Add("G" + g);
            wcs.SelectedIndex = Math.Max(0, Math.Min(5, (int)(su["wcs"] ?? 54) - 54));
            wcs.SelectedIndexChanged += (s, e) => { su["wcs"] = 54 + wcs.SelectedIndex; Save(); };
            t.AddRow(L("Work offset"), wcs);
            var reset = Btn("Model origin", "Back to the default: the model's 0,0,0, with X along the model's X axis");
            reset.Click += (s, e) =>
            {
                origin[0] = 0.0;
                origin[1] = 0.0;
                origin[2] = 0.0;
                su["rotation"] = 0.0;
                Moved();
                Save();
                Rebuild();
                Redraw();
            };
            t.AddRow(null, reset);
            outer.Add(t);
            outer.Add(null);
            return outer;
        }

        Control SetupEditor(int si)
        {
            var su = (JsonObject)CamSession.Setups[si];
            var origin = (JsonArray)su["origin"];
            double f = CamSession.UnitFactor;
            string u = CamSession.UnitSuffix;
            var outer = new DynamicLayout { DefaultSpacing = Gap };
            var name = new TextBox { Text = (string)su["name"], ToolTip = "The setup's name" };
            name.LostFocus += (s, e) =>
            {
                if (name.Text == (string)su["name"]) return;
                su["name"] = name.Text;
                Save();
                Rebuild();
            };
            var head = new TableLayout { Spacing = new Size(5, 0) };
            head.Rows.Add(new TableRow(new ImageView { Image = TreeIcon("setup") }, L($"Setup {si + 1}:"), new TableCell(name, true)));
            outer.Add(head);
            int n = CamSession.OpsOf(si).Count;
            double turn = (double)(su["rotation"] ?? 0.0);
            outer.Add(new Label
            {
                Text = $"{n} operation(s). Work zero at X {(double)origin[0] / f:0.###}  Y {(double)origin[1] / f:0.###}  Z {(double)origin[2] / f:0.###} {u}"
                    + (Math.Abs(turn) > 1e-9 ? $", X axis turned {turn:0.##}°" : "") + $", G{(int)(su["wcs"] ?? 54)}. Select Work Zero to change it.",
                Wrap = WrapMode.Word,
            });
            var post = Btn("Post this setup…", "Generate, then save this setup's program as its own file");
            post.Click += (s, e) => Run(false, true, si);
            outer.Add(Row(post));
            outer.Add(new Label { Text = "＋ Operation… adds to this setup. ▲ ▼ change the order of the setups; an operation moved past the end of its setup goes to the next one.", Wrap = WrapMode.Word, TextColor = Theme.Disabled });
            outer.Add(null);
            return outer;
        }

        // ------------------------------------------------------------------ saving the G-code

        static string FileSafe(string text) =>
            string.Concat((text ?? "").Trim().Select(c => c == ' ' || Path.GetInvalidFileNameChars().Contains(c) ? '_' : c));

        /// <summary>Save the posted program: one setup's (`onlySetup`), or, with more than one setup,
        /// all of them as one file or as a file for each.</summary>
        void SaveGCode(int onlySetup = -1)
        {
            void Say(string text)
            {
                CamSession.Status = text;
                _status.Text = text;
            }
            SaveFileDialog Dialog(string title, string file)
            {
                var dlg = new SaveFileDialog { Title = title, FileName = file };
                dlg.Filters.Add(new FileFilter("G-code", ".nc", ".tap", ".gcode", ".txt"));
                return dlg;
            }
            var each = CamSession.GCodeSetups;
            if (onlySetup >= 0)
            {
                string title = CamSession.SetupTitle(onlySetup);
                string code = each.Where(g => g.Setup == onlySetup).Select(g => g.Code).FirstOrDefault();
                if (string.IsNullOrEmpty(code))
                {
                    Say(title + " has no toolpaths to post.");
                    return;
                }
                var one = Dialog("Save G-code of " + title, FileSafe(title.Replace(":", "")) + ".nc");
                if (one.ShowDialog(this) != DialogResult.Ok) return;
                File.WriteAllText(one.FileName, code);
                Say($"Saved {code.Split('\n').Length} lines of G-code of {title} to {one.FileName}.");
                return;
            }
            if (string.IsNullOrEmpty(CamSession.GCode)) return;
            bool perSetup = false;
            if (each.Count > 1)
            {
                int choice = new PostChoiceDialog(each.Count).ShowModal(this);
                if (choice == 0) return;
                perSetup = choice == 2;
            }
            var dlg2 = Dialog(perSetup ? "Save G-code: one file per setup (the setup is added to this name)" : "Save G-code", "program.nc");
            if (dlg2.ShowDialog(this) != DialogResult.Ok) return;
            if (!perSetup)
            {
                File.WriteAllText(dlg2.FileName, CamSession.GCode);
                Say($"Saved {CamSession.GCode.Split('\n').Length} lines of G-code to {dlg2.FileName}." + (each.Count > 1 ? $" {each.Count} setups in one file: the program stops (M0) between them." : ""));
                return;
            }
            string dir = Path.GetDirectoryName(dlg2.FileName) ?? "", stem = Path.GetFileNameWithoutExtension(dlg2.FileName), ext = Path.GetExtension(dlg2.FileName);
            if (string.IsNullOrEmpty(ext)) ext = ".nc";
            var files = new List<string>();
            foreach (var (setup, code) in each)
            {
                string file = $"{stem}-{FileSafe(CamSession.SetupTitle(setup).Replace(":", ""))}{ext}";
                File.WriteAllText(Path.Combine(dir, file), code);
                files.Add(file);
            }
            Say($"Saved {files.Count} G-code files to {dir}: {string.Join(", ", files)}.");
        }
    }

    /// <summary>Asks how a job with several setups is saved: 1 one file, 2 a file per setup, 0 not at all.</summary>
    public class PostChoiceDialog : Dialog<int>
    {
        public PostChoiceDialog(int setups)
        {
            Title = "Post G-code";
            Padding = new Padding(12);
            Resizable = false;
            var one = new Button { Text = "All setups in one file" };
            one.Click += (s, e) => Close(1);
            var each = new Button { Text = "One file per setup" };
            each.Click += (s, e) => Close(2);
            var cancel = new Button { Text = "Cancel" };
            cancel.Click += (s, e) => Close(0);
            var buttons = new StackLayout { Orientation = Orientation.Horizontal, Spacing = 6 };
            buttons.Items.Add(one);
            buttons.Items.Add(each);
            buttons.Items.Add(cancel);
            var layout = new DynamicLayout { DefaultSpacing = new Size(6, 10) };
            layout.Add(new Label { Text = $"This job has {setups} setups with toolpaths. In one file the program stops (M0) between setups, for the part to be set up again.", Wrap = WrapMode.Word, Width = 360 });
            layout.Add(buttons);
            Content = layout;
            DefaultButton = one;
            AbortButton = cancel;
        }
    }
}
