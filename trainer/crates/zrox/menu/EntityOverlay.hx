import flash.display.Sprite;
import flash.text.Font;
import flash.text.TextField;
import flash.text.TextFieldAutoSize;
import flash.text.TextFormat;

@:font("DejaVuSans.ttf", "\u0020-\u007E\u00A0-\u00FF")
private class OverlayFont extends Font {}

class EntityOverlay extends Sprite {
    static final COLORS = [0xFFDA98, 0xA5DCFF, 0xCAF4C2];
    final labels:Array<TextField> = [];
    final font = new OverlayFont().fontName;

    function new() {
        super();
        mouseEnabled = false;
        mouseChildren = false;
        for (i in 0...18) {
            var label = new TextField();
            label.autoSize = TextFieldAutoSize.LEFT;
            label.embedFonts = true;
            label.selectable = false;
            label.background = true;
            label.backgroundColor = 0x141419;
            label.visible = false;
            labels.push(label);
            addChild(label);
        }
    }

    function update(payload:String):Void {
        graphics.clear();
        var rows = payload.split("\n");
        var viewport = rows[0].split("\t");
        var width = Std.parseFloat(viewport[0]);
        var height = Std.parseFloat(viewport[1]);
        var unit = height / 1080;
        if (!(width > 32 && height > 32)) return;
        for (i in 0...labels.length) {
            var label = labels[i];
            label.visible = false;
            if (i + 1 >= rows.length) continue;
            var row = rows[i + 1].split("\t");
            if (row.length != 7) continue;
            var center = Std.parseFloat(row[0]) * width;
            var top = Std.parseFloat(row[1]) * height;
            var bottom = Std.parseFloat(row[2]) * height;
            var size = Math.max(7 * unit, Std.parseFloat(row[3]) * width);
            var type = Std.parseInt(row[4]);
            if (type == null || type < 0 || type >= COLORS.length) continue;
            var color = COLORS[type];
            var health = Std.parseFloat(row[5]);
            var left = center - size / 2;
            graphics.lineStyle(1.3 * unit, color, 0.95);
            graphics.drawRect(left, top, size, bottom - top);
            if (health >= 0 && left > 9 * unit) {
                var bar = Math.min(1, health / 100) * (bottom - top);
                graphics.lineStyle(3 * unit, 0x18181A, 0.85);
                graphics.moveTo(left - 4 * unit, top);
                graphics.lineTo(left - 4 * unit, bottom);
                graphics.lineStyle(3 * unit, 0x80F08D, 1);
                graphics.moveTo(left - 4 * unit, bottom - bar);
                graphics.lineTo(left - 4 * unit, bottom);
            }
            label.defaultTextFormat = new TextFormat(font, Math.round(13 * unit), color);
            label.text = row[6];
            label.x = Math.max(0, Math.min(width - label.width, center - label.width / 2));
            label.y = Math.max(0, top - label.height - 2 * unit);
            label.visible = true;
        }
    }

    static function main() {
        var root:Dynamic = flash.Lib.current;
        var overlay = new EntityOverlay();
        root.addChild(overlay);
        root.zrox_set = overlay.update;
    }
}
