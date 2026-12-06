using System;
using System.Linq;
using System.Text.Json.Nodes;
using ZCam;

class Program
{
    static int Main()
    {
        var cat = (JsonObject)CamEngine.Cmd("catalog");
        Console.WriteLine($"catalog: {((JsonArray)cat["ops"]).Count} operations, {((JsonArray)cat["materials"]).Count} materials");
        var job = (JsonObject)CamEngine.Cmd("new_job", ("units", "Mm"));
        job["rhino_part_ids"] = new JsonArray();
        // Regions the way the plug-in builds them from Rhino curves and edges.
        var regions = (JsonArray)job["regions"];
        regions.Add(new JsonObject { ["name"] = "Edge 3", ["kind"] = new JsonObject { ["Polyline"] = new JsonObject { ["closed"] = true } }, ["cx"] = 0.0, ["cy"] = 0.0, ["angle"] = 0.0,
            ["pts"] = new JsonArray(new JsonArray(-40.0, -25.0), new JsonArray(40.0, -25.0), new JsonArray(40.0, 25.0), new JsonArray(-40.0, 25.0)), ["rhino_source"] = "abc:3" });
        regions.Add(new JsonObject { ["name"] = "Circle", ["kind"] = new JsonObject { ["Circle"] = new JsonObject { ["d"] = 6.0 } }, ["cx"] = 30.0, ["cy"] = 15.0, ["angle"] = 0.0, ["rhino_source"] = "def" });
        var ops = (JsonArray)job["ops"];
        foreach (var (kind, regs) in new[] { ("HRough", new int[0]), ("ParallelFinish", new int[0]), ("Profile", new[] { 0 }), ("Drill", new[] { 1 }), ("Engrave", new[] { 0 }) })
        {
            var op = (JsonObject)CamEngine.Cmd("default_op", ("kind", kind), ("job", job.Copy()));
            op["regions"] = new JsonArray(regs.Select(r => (JsonNode)r).ToArray());
            ops.Add(op);
        }
        // A curved "surface" mesh (mm).
        var verts = new JsonArray();
        var tris = new JsonArray();
        int n = 30;
        for (int j = 0; j <= n; j++)
            for (int i = 0; i <= n; i++)
            {
                double x = -45 + 90.0 * i / n, y = -30 + 60.0 * j / n;
                verts.Add(new JsonArray(x, y, 15 + 8 * Math.Exp(-(x * x) / 600 - (y * y) / 300)));
            }
        for (int j = 0; j < n; j++)
            for (int i = 0; i < n; i++)
            {
                int a = j * (n + 1) + i;
                tris.Add(new JsonArray(a, a + 1, a + n + 2));
                tris.Add(new JsonArray(a, a + n + 2, a + n + 1));
            }
        job["stock"] = new JsonObject { ["min"] = new JsonArray(-50.0, -35.0, 0.0), ["size"] = new JsonArray(100.0, 70.0, 25.0) };
        var ans = (JsonObject)CamEngine.Call(new JsonObject { ["cmd"] = "generate", ["job"] = job.Copy(), ["mesh"] = new JsonObject { ["verts"] = verts, ["tris"] = tris }, ["simulate"] = true, ["post"] = true });
        int bad = 0;
        foreach (JsonObject p in (JsonArray)ans["paths"])
        {
            int moves = ((JsonArray)p["moves"]).Count;
            Console.WriteLine($"  {(string)ops[(int)p["op"]]["name"],-22} {moves,6} moves  {((JsonArray)p["warnings"]).Count} warnings");
            if (moves == 0) bad++;
        }
        Console.WriteLine($"gcode: {((string)ans["gcode"]).Split('\n').Length} lines; sim grid {(int)ans["sim"]["nx"]}x{(int)ans["sim"]["ny"]}; {(long)ans["millis"]} ms");
        try { CamEngine.Cmd("default_op", ("kind", "Nope"), ("job", job.Copy())); Console.WriteLine("expected an error"); bad++; }
        catch (InvalidOperationException e) { Console.WriteLine("error reported correctly: " + e.Message.Split('\n')[0]); }
        // Metric → imperial: the plug-in's Units switch.
        var inch = (JsonObject)CamEngine.Cmd("set_units", ("job", job.Copy()), ("units", "Inch"));
        string t1 = (string)inch["tools"][0]["name"];
        Console.WriteLine($"imperial: units {(string)inch["units"]}, T1 {t1}, {((JsonArray)cat["library_inch"]).Count} inch library tools");
        if ((string)inch["units"] != "Inch" || t1 != "3/8\" End Mill") bad++;
        // Simulation playback at each model quality: set-up, 20 display updates at 100x cut speed, then to the end.
        foreach (string q in new[] { "Standard", "Medium", "Fine", "SuperFine" })
        {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            var start = (JsonObject)CamEngine.Call(new JsonObject { ["cmd"] = "sim_start", ["job"] = job.Copy(), ["mesh"] = new JsonObject { ["verts"] = verts.Copy(), ["tris"] = tris.Copy() }, ["quality"] = q, ["binary"] = true });
            long setup = sw.ElapsedMilliseconds;
            sw.Restart();
            JsonObject step = null;
            for (int k = 0; k < 20; k++) step = (JsonObject)CamEngine.Cmd("sim_step", ("mode", "time"), ("amount", 0.05 * 100));
            long ticks = sw.ElapsedMilliseconds;
            sw.Restart();
            var end = (JsonObject)CamEngine.Cmd("sim_step", ("mode", "end"));
            Console.WriteLine($"sim {q,-8} {(int)start["sim"]["nx"]}x{(int)start["sim"]["ny"]} cells, set-up {setup} ms, update {ticks / 20.0:0.0} ms, to end {sw.ElapsedMilliseconds} ms, machining {(double)start["total_seconds"] / 60:0.0} min");
            if (!(bool)end["done"] || (double)step["elapsed"] < 99.9) bad++;
        }
        Console.WriteLine(bad == 0 ? "OK" : "FAILED");
        return bad == 0 ? 0 : 1;
    }
}
