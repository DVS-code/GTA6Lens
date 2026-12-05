# Z-ROX trainer source

The Z-ROX mod menu and its injector. See `README.txt` one folder up for how to use and build it.

- `crates/zrox-inject`: `Z-ROX.exe`, puts the trainer into the running game.
- `crates/zrox-patch`: links the trainer into the game image (used by the injector), or into a copy of the game file.
- `crates/zrox`, `crates/zrox-rt`, `crates/zrox-layout`: the mod runtime and the game's layout tables.
- `crates/zrox/menu`: the menu's look (Haxe, built to `menu.gfx`).
- `mods/examples/trainer`: the trainer itself (menu pages, noclip, clothes, character switch, No NPCs).

License: GPL-3.0-or-later, see `LICENSE`.
