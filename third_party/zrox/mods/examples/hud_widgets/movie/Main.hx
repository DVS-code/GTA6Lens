// The hud_widgets example movie: instructional buttons, a timer bar and a countdown, in the style of
// the game's own HUD. The mod calls `root.buttons(...)`, `root.timer(...)`, `root.countdown(...)`,
// `root.remaining()` and `root.clear()`; the movie animates itself (the game advances it every
// frame), so the mod only calls it when something changes.
//
// Build: ./build.sh (needs Haxe 4); the output (widgets.gfx) is committed.

import flash.display.Shape;
import flash.display.Sprite;
import flash.events.Event;
import flash.text.Font;
import flash.text.TextField;
import flash.text.TextFormat;
import flash.text.TextFormatAlign;

@:font("../../../../crates/zrox/menu/DejaVuSans-Bold.ttf", " -~")
class WidgetFont extends Font {}

class Widgets extends Sprite {
	static inline var W = 1920.0;
	static inline var H = 1080.0;
	static inline var BAR_W = 360.0;
	static inline var BAR_H = 40.0;

	var font:String;
	var buttonBar:Sprite;
	var timerBox:Sprite;
	var timerLabel:TextField;
	var timerText:TextField;
	var timerFill:Shape;
	var countText:TextField;
	var timerEnd = 0.0;
	var timerTotal = 0.0;
	var countEnd = 0.0;
	var countFrom = 0;

	public function new() {
		super();
		Font.registerFont(WidgetFont);
		font = new WidgetFont().fontName;
		buttonBar = new Sprite();
		addChild(buttonBar);

		timerBox = new Sprite();
		timerBox.x = W - BAR_W - 60;
		timerBox.y = 60;
		var bg = new Shape();
		bg.graphics.beginFill(0x000000, 0.6);
		bg.graphics.drawRect(0, 0, BAR_W, BAR_H);
		bg.graphics.endFill();
		timerBox.addChild(bg);
		timerFill = new Shape();
		timerFill.graphics.beginFill(0xE04848, 0.9);
		timerFill.graphics.drawRect(0, BAR_H - 6, BAR_W, 6);
		timerFill.graphics.endFill();
		timerBox.addChild(timerFill);
		timerLabel = text(20, 0xD0D0D0, TextFormatAlign.LEFT);
		timerLabel.x = 12; timerLabel.y = 7; timerLabel.width = 220; timerLabel.height = 30;
		timerBox.addChild(timerLabel);
		timerText = text(22, 0xFFFFFF, TextFormatAlign.RIGHT);
		timerText.x = BAR_W - 132; timerText.y = 6; timerText.width = 120; timerText.height = 30;
		timerBox.addChild(timerText);
		timerBox.visible = false;
		addChild(timerBox);

		countText = text(160, 0xFFFFFF, TextFormatAlign.CENTER);
		countText.x = 0; countText.y = H / 2 - 120; countText.width = W; countText.height = 220;
		countText.visible = false;
		addChild(countText);

		addEventListener(Event.ENTER_FRAME, tick);
	}

	function text(size:Int, color:Int, align:TextFormatAlign):TextField {
		var t = new TextField();
		t.embedFonts = true;
		t.selectable = false;
		t.defaultTextFormat = new TextFormat(font, size, color, null, null, null, null, null, align);
		return t;
	}

	static function now():Float {
		return flash.Lib.getTimer() / 1000.0;
	}

	/** Instructional buttons, bottom right: `key|label` pairs separated by `;` ("" hides them). */
	@:keep public function buttons(spec:String):Bool {
		while (buttonBar.numChildren > 0) buttonBar.removeChildAt(0);
		if (spec == null || spec == "") return true;
		var x = W - 60.0;
		var pairs = spec.split(";");
		var i = pairs.length;
		while (i-- > 0) {
			var p = pairs[i].split("|");
			var label = text(22, 0xFFFFFF, TextFormatAlign.LEFT);
			label.text = p.length > 1 ? p[1] : "";
			label.width = label.textWidth + 8; label.height = 32;
			var key = text(20, 0x101010, TextFormatAlign.CENTER);
			key.text = p[0];
			key.width = Math.max(34, key.textWidth + 16); key.height = 30;
			var item = new Sprite();
			var g = new Shape();
			g.graphics.beginFill(0xF0F0F0, 1.0);
			g.graphics.drawRoundRect(0, 2, key.width, 28, 8, 8);
			g.graphics.endFill();
			item.addChild(g);
			item.addChild(key);
			label.x = key.width + 8;
			item.addChild(label);
			x -= label.x + label.width + 24;
			item.x = x;
			item.y = H - 80;
			buttonBar.addChild(item);
		}
		var back = new Shape();
		back.graphics.beginFill(0x000000, 0.45);
		back.graphics.drawRoundRect(x - 14, H - 88, W - 60 - x + 28, 48, 10, 10);
		back.graphics.endFill();
		buttonBar.addChildAt(back, 0);
		return true;
	}

	/** A timer bar, top right, counting `seconds` down ("" or 0 hides it). */
	@:keep public function timer(label:String, seconds:Float):Bool {
		timerTotal = seconds;
		timerEnd = now() + seconds;
		timerLabel.text = label == null ? "" : label;
		timerBox.visible = seconds > 0;
		tick(null);
		return true;
	}

	/** Seconds left on the timer (0 when none runs). */
	@:keep public function remaining():Float {
		return timerBox.visible ? Math.max(0, timerEnd - now()) : 0;
	}

	/** A big countdown in the middle of the screen: `from`, ..., 1, then "GO". */
	@:keep public function countdown(from:Int):Bool {
		countFrom = from;
		countEnd = now() + from;
		countText.visible = from > 0;
		tick(null);
		return true;
	}

	@:keep public function clear():Bool {
		buttons("");
		timerBox.visible = false;
		countText.visible = false;
		return true;
	}

	function tick(_:Event) {
		var t = now();
		if (timerBox.visible) {
			var left = Math.max(0, timerEnd - t);
			var s = Math.ceil(left);
			timerText.text = Std.string(Std.int(s / 60)) + ":" + StringTools.lpad(Std.string(s % 60), "0", 2);
			timerFill.scaleX = timerTotal > 0 ? left / timerTotal : 0;
		}
		if (countText.visible) {
			var left = countEnd - t;
			if (left > 0) {
				countText.text = Std.string(Std.int(Math.ceil(left)));
				var f = left - Math.floor(left);
				countText.alpha = 0.4 + 0.6 * f;
			} else if (left > -1) {
				countText.text = "GO";
				countText.alpha = 1 + left;
			} else {
				countText.visible = false;
			}
		}
	}
}

/** Entry point: put the widgets on the root and publish the entry points there. */
class Main {
	static function main() {
		var w = new Widgets();
		var root:Dynamic = flash.Lib.current;
		root.addChild(w);
		root.buttons = w.buttons;
		root.timer = w.timer;
		root.remaining = w.remaining;
		root.countdown = w.countdown;
		root.clear = w.clear;
		#if widgets_preview
		w.buttons("F9|Start;F10|Countdown;F11|Clear");
		w.timer("Time left", 90);
		w.countdown(3);
		#end
	}
}
