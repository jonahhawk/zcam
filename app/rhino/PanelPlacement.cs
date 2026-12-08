using System;
using System.Globalization;
using System.Runtime.InteropServices;
using Rhino;

namespace ZCam
{
    /// <summary>Puts the ZCAM panel back when Rhino starts: open if it was open when Rhino closed, and,
    /// when it was floating, at the same place and size. (A docked panel's place is Rhino's own
    /// business; it is only opened again.)</summary>
    static class PanelPlacement
    {
        [StructLayout(LayoutKind.Sequential)]
        struct Rect { public int Left, Top, Right, Bottom; }

        [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
        [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out Rect r);
        [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);

        static Guid PanelId => typeof(CamForm).GUID;

        static string Get(string key)
        {
            try { return ZCamPlugIn.Instance?.Settings.GetString(key, "") ?? ""; }
            catch { return ""; }
        }

        static void Set(string key, string value)
        {
            try { ZCamPlugIn.Instance?.Settings.SetString(key, value); }
            catch { }
        }

        /// <summary>The floating window the panel is in, or zero when it is docked in Rhino's own window
        /// (or not made yet).</summary>
        static IntPtr FloatingWindow(out bool docked)
        {
            docked = false;
            IntPtr h = CamForm.Handle;
            if (h == IntPtr.Zero) return IntPtr.Zero;
            IntPtr root = GetAncestor(h, 2); // GA_ROOT
            if (root == IntPtr.Zero) return IntPtr.Zero;
            docked = root == RhinoApp.MainWindowHandle();
            return docked ? IntPtr.Zero : root;
        }

        /// <summary>Rhino is closing: remember whether the panel is open, and where it floats.</summary>
        public static void Remember()
        {
            try
            {
                bool open = Rhino.UI.Panels.IsPanelVisible(PanelId);
                Set("panel_open", open ? "1" : "0");
                if (!open) return;
                IntPtr w = FloatingWindow(out bool docked);
                if (w != IntPtr.Zero && GetWindowRect(w, out Rect r) && r.Right - r.Left > 50 && r.Bottom - r.Top > 50)
                    Set("panel_rect", string.Format(CultureInfo.InvariantCulture, "{0},{1},{2},{3}", r.Left, r.Top, r.Right - r.Left, r.Bottom - r.Top));
                else if (docked)
                    Set("panel_rect", "");
            }
            catch { }
        }

        static int _tries;
        static bool _floated, _asked;

        /// <summary>Rhino has started: put the panel back, over a few idle moments (the panel and its
        /// window are made a little after they are asked for).</summary>
        public static void RestoreWhenIdle()
        {
            if (Get("panel_open") != "1") return;
            _tries = 0;
            _floated = false;
            RhinoApp.Idle += OnIdle;
        }

        static void OnIdle(object sender, EventArgs e)
        {
            bool done = true;
            try { done = Step(); }
            catch { }
            if (done || ++_tries > 200) RhinoApp.Idle -= OnIdle;
        }

        /// <summary>One step of putting the panel back; true when there is nothing more to do.</summary>
        static bool Step()
        {
            if (!Rhino.UI.Panels.IsPanelVisible(PanelId))
            {
                RhinoDoc doc = RhinoDoc.ActiveDoc;
                if (doc == null) return false;
                // Asked for once: if it cannot open (no engine), leave it.
                if (_asked) return _tries > 50;
                _asked = true;
                return !ZCamCommand.Open(doc);
            }
            string[] p = Get("panel_rect").Split(',');
            int[] v = new int[4];
            if (p.Length != 4) return true;
            for (int i = 0; i < 4; i++)
                if (!int.TryParse(p[i], NumberStyles.Integer, CultureInfo.InvariantCulture, out v[i])) return true;
            // Not onto a screen that is no longer there.
            var want = new System.Drawing.Rectangle(v[0], v[1], v[2], v[3]);
            bool onScreen = false;
            foreach (var s in System.Windows.Forms.Screen.AllScreens)
            {
                var part = System.Drawing.Rectangle.Intersect(s.WorkingArea, want);
                if (part.Width > 100 && part.Height > 50) onScreen = true;
            }
            if (!onScreen) return true;
            IntPtr w = FloatingWindow(out bool docked);
            if (w == IntPtr.Zero)
            {
                // It floated when Rhino closed: float it again, then place it.
                if (docked && !_floated)
                {
                    _floated = true;
                    Rhino.UI.Panels.FloatPanel(PanelId, Rhino.UI.Panels.FloatPanelMode.Show);
                }
                return false;
            }
            if (GetWindowRect(w, out Rect r) && r.Left == v[0] && r.Top == v[1] && r.Right - r.Left == v[2] && r.Bottom - r.Top == v[3]) return true;
            SetWindowPos(w, IntPtr.Zero, v[0], v[1], v[2], v[3], 0x0014); // SWP_NOZORDER | SWP_NOACTIVATE
            return true;
        }
    }
}
