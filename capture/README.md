# What we found in C:\Program Files\Rhino 8\Plug-ins\RhinoCAM 2023 for R8\RhinoCAM 2023 For Rhino8.0.rhp

RhinoCAM 2023 For Rhino8.0.rhp is a library (code other programs load) for Windows, built for x86_64 (64-bit). Its internal names were removed (stripped), so most functions will have generated names.

Evidence ev_e11c19124d7e322fae1e466da50ff9041a29d3b9a0b39a15e709873f67dc7ecf.

```json
{
  "architecture": "x86_64",
  "bits": 64,
  "dotnet_arch": null,
  "entry_point": "0x18090880c",
  "format": "pe",
  "format_name": "PE (Windows)",
  "kind": "shared-library",
  "libraries": [
    "5axutil.dll",
    "ADVAPI32.dll",
    "COMCTL32.dll",
    "GDI32.dll",
    "GLU32.dll",
    "KERNEL32.dll",
    "MSMeshLibrary.dll",
    "MSVCP140.dll",
    "MW_DLL.dll",
    "MecSoftProductUpdater.dll",
    "NMTLib.dll",
    "NlibDll.dll",
    "OLEAUT32.dll",
    "OPENGL32.dll",
    "PCLWrapperLib.dll",
    "PolyMlibWrapperLib.dll",
    "PolygonicaWrapperLib.dll",
    "RhinoCore.dll",
    "SHELL32.dll",
    "SHLWAPI.dll",
    "ToolkitPro1900vc160x64U.dll",
    "USER32.dll",
    "VCOMP140.DLL",
    "VCRUNTIME140.dll",
    "VCRUNTIME140_1.dll",
    "VERSION.dll",
    "WININET.dll",
    "WINSPOOL.DRV",
    "WS2_32.dll",
    "WSOCK32.dll",
    "api-ms-win-crt-convert-l1-1-0.dll",
    "api-ms-win-crt-environment-l1-1-0.dll"
  ],
  "next_steps": [
    {
      "tool": "core_overview_show",
      "why": "a one-page summary: sections, imports, counts"
    },
    {
      "tool": "native_functions_list",
      "why": "every function we found"
    },
    {
      "tool": "native_strings_find",
      "why": "find text the program shows or uses"
    },
    {
      "tool": "native_function_study",
      "why": "a full dossier on one function (start with main or the entry point)"
    },
    {
      "tool": "core_feature_find",
      "why": "follow a word you see in the app to the code behind it"
    },
    {
      "tool": "native_pe_resources_list",
      "why": "icons, version information and the manifest"
    }
  ],
  "operating_system": "Windows",
  "plain_english": "RhinoCAM 2023 For Rhino8.0.rhp is a library (code other programs load) for Windows, built for x86_64 (64-bit). Its internal names were removed (stripped), so most functions will have generated names.",
  "recommended_toolsets": [
    "core",
    "native",
    "formats"
  ],
  "stripped": true,
  "symbol_table_stripped": true,
  "toolchain_hints": [
    {
      "category": "compiler",
      "evidence": "Rich header",
      "id": "msvc",
      "label": "Microsoft Visual C++ toolchain",
      "strength": "strong"
    }
  ]
}
```

## Ghidra

Deep mode: Ghidra has analysed C:\Program Files\Rhino 8\Plug-ins\RhinoCAM 2023 for R8\RhinoCAM 2023 For Rhino8.0.rhp (17 min), so decompiling it is quick.
