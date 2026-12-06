using System;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json.Nodes;

namespace ZCam
{
    /// <summary>
    /// Talks to the Rust machining engine (zcam_core.dll): one JSON request, one JSON answer.
    /// Has no Rhino dependency so it can be tested on its own.
    /// </summary>
    public static class CamEngine
    {
        const string Lib = "zcam_core";

        [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
        static extern IntPtr scam_call(byte[] request);

        [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
        static extern void scam_free(IntPtr answer);

        static CamEngine()
        {
            // Load the engine from the folder the plug-in lives in.
            NativeLibrary.SetDllImportResolver(typeof(CamEngine).Assembly, (name, asm, path) =>
            {
                if (name != Lib) return IntPtr.Zero;
                string dir = Path.GetDirectoryName(asm.Location) ?? "";
                string file = Path.Combine(dir, Lib + ".dll");
                return File.Exists(file) ? NativeLibrary.Load(file) : IntPtr.Zero;
            });
        }

        /// <summary>Send a request; throws with the engine's message when it answers with an error.</summary>
        public static JsonNode Call(JsonObject request)
        {
            byte[] bytes = Encoding.UTF8.GetBytes(request.ToJsonString() + "\0");
            IntPtr p = scam_call(bytes);
            string text;
            try
            {
                text = Marshal.PtrToStringUTF8(p) ?? "{}";
            }
            finally
            {
                scam_free(p);
            }
            JsonNode answer = JsonNode.Parse(text);
            if (answer is JsonObject o && o["error"] != null)
                throw new InvalidOperationException((string)o["error"]);
            return answer;
        }

        public static JsonNode Cmd(string cmd, params (string key, object value)[] args)
        {
            var req = new JsonObject { ["cmd"] = cmd };
            foreach (var (k, v) in args)
                req[k] = v is JsonNode n ? n : System.Text.Json.JsonSerializer.SerializeToNode(v);
            return Call(req);
        }

        /// <summary>A deep copy of a JSON node (JsonNode.DeepClone needs .NET 8).</summary>
        public static JsonNode Copy(this JsonNode node) => node == null ? null : JsonNode.Parse(node.ToJsonString());
    }
}
