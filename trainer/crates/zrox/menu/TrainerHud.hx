import flash.display.Sprite;
import flash.display.Shape;
import flash.text.Font;
import flash.text.TextField;
import flash.text.TextFieldAutoSize;
import flash.text.TextFormat;

@:font("DejaVuSans.ttf", "\u0020-\u007E")
private class HudFont extends Font {}

class TrainerHud extends Sprite {
    final label = new TextField();
    final crosshair = new Shape();

    function new() {
        super();
        mouseEnabled = false;
        mouseChildren = false;
        label.embedFonts = true;
        label.defaultTextFormat = new TextFormat(new HudFont().fontName, 18, 0xF7F7F8);
        label.autoSize = TextFieldAutoSize.LEFT;
        label.selectable = false;
        label.x = 8;
        label.y = 4;
        addChild(label);
        addChild(crosshair);
        crosshair.graphics.lineStyle(3, 0x151520, 0.9);
        crosshair.graphics.moveTo(-8, 0);
        crosshair.graphics.lineTo(-3, 0);
        crosshair.graphics.moveTo(3, 0);
        crosshair.graphics.lineTo(8, 0);
        crosshair.graphics.moveTo(0, -8);
        crosshair.graphics.lineTo(0, -3);
        crosshair.graphics.moveTo(0, 3);
        crosshair.graphics.lineTo(0, 8);
        crosshair.graphics.lineStyle(1, 0xFFFFFF, 0.9);
        crosshair.graphics.moveTo(-8, 0);
        crosshair.graphics.lineTo(-3, 0);
        crosshair.graphics.moveTo(3, 0);
        crosshair.graphics.lineTo(8, 0);
        crosshair.graphics.moveTo(0, -8);
        crosshair.graphics.lineTo(0, -3);
        crosshair.graphics.moveTo(0, 3);
        crosshair.graphics.lineTo(0, 8);
        visible = false;
    }

    function update(width:Int, height:Int, text:String, ?graph:String, ?showCrosshair:Bool):Void {
        final samples = graph == null || graph == "" ? [] : graph.split(",");
        visible = text.length > 0 || showCrosshair;
        if (!visible) return;
        label.visible = text.length > 0;
        label.text = text;
        final panelWidth = label.width + 16;
        final panelHeight = label.height + 8 + (samples.length > 0 ? 36 : 0);
        final scale = Math.min(height / 1080.0, (width - 16) / panelWidth);
        scaleX = scaleY = scale;
        x = (width - panelWidth * scale) / 2;
        y = height - (panelHeight + 26) * scale;
        crosshair.visible = showCrosshair;
        crosshair.x = (width / 2 - x) / scale;
        crosshair.y = (height / 2 - y) / scale;
        graphics.clear();
        if (!label.visible) return;
        graphics.beginFill(0x121219, 0.82);
        graphics.drawRoundRect(0, 0, panelWidth, panelHeight, 8, 8);
        graphics.endFill();
        final step = (panelWidth - 16) / 72;
        for (i in 0...samples.length) {
            final ms = Std.parseFloat(samples[i]);
            if (Math.isNaN(ms)) continue;
            final bar = Math.max(1, Math.min(32, ms * 0.32));
            graphics.beginFill(ms > 50 ? 0xF08270 : 0xADB8FF, 0.9);
            graphics.drawRect(8 + (72 - samples.length + i) * step, panelHeight - 6 - bar, Math.max(1, step - 1), bar);
            graphics.endFill();
        }
    }

    static function main() {
        var root:Dynamic = flash.Lib.current;
        var hud = new TrainerHud();
        root.addChild(hud);
        root.zrox_set = hud.update;
    }
}
