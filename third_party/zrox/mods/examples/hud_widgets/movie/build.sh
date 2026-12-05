#!/usr/bin/env sh
# Rebuilds widgets.gfx from Widgets.hx (needs Haxe 4). The result is committed, so building the mod
# doesn't need Haxe. Uncompressed AS3, 1920x1080, font embedded (DejaVu Sans Bold, see
# crates/zrox/menu/DejaVu-LICENSE). Preview with sample content: ./build.sh -D widgets_preview,
# then open widgets.swf in any SWF player.
set -eu
cd "$(dirname "$0")"
haxe -cp . -main Main -swf widgets.swf -swf-version 10 -D swf-header=1920:1080:30:000000 -D no-swf-compress \
  -D swf-script-timeout=5 --macro 'addGlobalMetadata("flash.Boot", "@:build(WidgetsBuild.rootFields())", false)' "$@"
python3 -I ../../../../crates/zrox/menu/swf2gfx.py widgets.swf widgets.gfx
printf 'widgets.gfx: %s bytes, header %s\n' "$(wc -c < widgets.gfx | tr -d ' ')" "$(head -c 3 widgets.gfx)"
