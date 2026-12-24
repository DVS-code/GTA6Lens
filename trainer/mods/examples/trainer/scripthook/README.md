# Script Hook VI for VITrainer

VITrainer's Script Hook Status page reads a live heartbeat from `VITrainerBridge.cs`. The bridge calls two read-only game natives through Script Hook VI .NET and Script Hook VI. It updates once per second and does not read player saves or game inventory.

## File placement

On the installed larp distribution, `bin/launch.ps1` sets `LARP_DATA_DIR` to the game's `data` directory. With the default Script Hook folder, the files go here.

```text
AMERICAS/data/shvi/
  ScriptHookVI.dll
  natives.txt
  dotnet/
    ScriptHookVIDotNet.dll
    ScriptHookVIDotNet.deps.json
    ScriptHookVIDotNet.runtimeconfig.json
    Microsoft.CodeAnalysis.dll
    Microsoft.CodeAnalysis.CSharp.dll
  scripts/
    ScriptHookVIDotNet.asi
    VITrainerBridge.cs
```

`natives.txt` is derived from the local Xbox Series game executable, build 1.0.2.1. The file is specific to that executable. The .NET package needs the Windows x64 .NET 8 Desktop Runtime.

The installed larp executable lacks the host markers used by these projects. A compatible copy must provide that host and receive `LARP_SHVI=1` when it starts. The existing launch script clears inherited `LARP_*` variables, so the compatible startup needs to set the variable after that reset. `LARP_SHVI_DIR` can override the folder in that same startup. When active, **Quick Access → Script Hook Status** shows the frame count and game time. The supplied .NET build disables its F4 console shortcut to leave that key available to VITrainer. Insert keeps its upstream reload behavior.

The native components were built from [Script Hook VI](https://github.com/Geckomacabre/Script-Hook-VI/tree/d30d7f3b7c075d91e555942098762d9891985693) and [Script Hook VI .NET](https://github.com/Geckomacabre/Script-Hook-VI-DOT-NET/tree/5da75be2a2a1358f9dcca28f4f1c48b844a9e147). The bundled .NET source change sets `GameConsole.ToggleKey` from `Keys.F4` to `Keys.None`.
