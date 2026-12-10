// The VITrainer menu movie: draws a `zrox::menu::View` in the style of the game's own menus. The
// runtime calls `root.zrox_set(...)` whenever the view changes, `root.zrox_hide()` when the menu
// closes and `root.zrox_style(spec)` when its look changes; the game draws the movie every frame
// by itself.
//
// Build: ./build.sh (needs Haxe 4); the output is committed as menu.swf. Preview with sample data:
// ./build.sh -D zrox_preview_main (or _spawn), then open menu.swf in any SWF player.

import flash.display.Loader;
import flash.display.Shape;
import flash.display.Sprite;
import flash.text.Font;
import flash.text.TextField;
import flash.text.TextFieldAutoSize;
import flash.text.TextFormat;
import flash.text.TextFormatAlign;
import flash.events.Event;
import flash.net.URLRequest;

@:font("DejaVuSans.ttf", "\u0020-\u007E\u00A0-\u00FF\u2026\u203A")
class MenuFont extends Font {}

@:font("DejaVuSans-Bold.ttf", "\u0020-\u007E\u00A0-\u00FF\u2026\u203A")
class MenuFontBold extends Font {}

class MenuView extends Sprite {
	// Z-ROX: a clean GTA-style mod menu. Stage pixels (the stage is 1920x1080).
	static inline var X = 72.0;
	static inline var Y = 72.0;
	static inline var W = 460.0;
	static inline var BANNER_H = 96.0;
	static inline var ACCENT_H = 4.0;
	static inline var SUB_H = 36.0;
	static inline var ROW_H = 36.0;
	static inline var FOOT_H = 26.0;
	static inline var PAD = 14.0;
	static inline var MAX_ROWS = 10;
	/** The whole menu is drawn at this size by default, growing from its top-left corner. */
	public static inline var SCALE = 1.5;

	// The look: these defaults, changed by `zrox_style`.
	var NAME = "VITrainer 1.0";
	var TAG = "MOD MENU";
	var BANNER_TOP = 0x161616;
	var BANNER_BOTTOM = 0x050505;
	var ACCENT = 0x2FD46B;
	var ACCENT_DARK = 0x13803A;
	var PANEL = 0x000000;
	var PANEL_ALPHA = 0.82;
	var HIGHLIGHT = 0xF2F2F2;
	var TEXT = 0xF2F2F2;
	var TEXT_DIM = 0x9A9A9A;
	var TEXT_DARK = 0x0C0C0C;
	// The Menyoo look (Menyoo DX12, MIT, (c) 2026 joeplenty): its own colours for the title, the
	// counter and the highlight's strength, and the thin line over the footer.
	var LAYOUT = "menyoo";
	var TITLE_TEXT = 0xFFFFFF;
	var COUNT_TEXT = 0xFFFFFF;
	var HIGHLIGHT_ALPHA = 0.83;
	var THIN_LINE = true;
	var SCALE_NOW = SCALE;
	var titleShadow:TextField;

	var bg:Shape;
	var title:TextField;
	var tag:TextField;
	var sub:TextField;
	var counter:TextField;
	var labels:Array<TextField> = [];
	var details:Array<TextField> = [];
	var footer:TextField;
	var description:TextField;
	/** A trainer message ("Game speed: Normal"), shown above the menu while it is open. */
	var noticeField:TextField;
	var regular:String;
	var bold:String;

	public function new() {
		super();
		Font.registerFont(MenuFont);
		Font.registerFont(MenuFontBold);
		regular = new MenuFont().fontName;
		bold = new MenuFontBold().fontName;
		bg = new Shape();
		addChild(bg);
		titleShadow = text(bold, 41, 0x000000, TextFormatAlign.CENTER);
		titleShadow.visible = false;
		title = text(bold, 46, TEXT, TextFormatAlign.CENTER);
		tag = text(regular, 12, ACCENT, TextFormatAlign.CENTER);
		sub = text(bold, 16, ACCENT, TextFormatAlign.LEFT);
		counter = text(regular, 16, TEXT_DIM, TextFormatAlign.RIGHT);
		for (i in 0...MAX_ROWS) {
			labels.push(text(regular, 19, TEXT, TextFormatAlign.LEFT));
			details.push(text(bold, 16, TEXT, TextFormatAlign.RIGHT));
		}
		footer = text(regular, 13, TEXT_DIM, TextFormatAlign.CENTER);
		description = text(regular, 16, TEXT, TextFormatAlign.LEFT);
		description.wordWrap = true;
		description.multiline = true;
		noticeField = text(bold, 17, TEXT, TextFormatAlign.LEFT);
		noticeField.visible = false;
		scaleX = scaleY = SCALE;
		x = X * (1 - SCALE);
		y = Y * (1 - SCALE);
		visible = false;
	}

	function text(font:String, size:Int, color:Int, align:TextFormatAlign):TextField {
		var t = new TextField();
		t.embedFonts = true;
		t.selectable = false;
		t.defaultTextFormat = new TextFormat(font, size, color, null, null, null, null, null, align);
		addChild(t);
		return t;
	}

	function place(t:TextField, x:Float, y:Float, w:Float, h:Float, s:String, ?color:Int) {
		t.x = x;
		t.y = y;
		t.width = w;
		t.height = h;
		t.text = s;
		if (color != null) t.textColor = color;
	}

	function rect(x:Float, y:Float, w:Float, h:Float, color:Int, alpha:Float) {
		bg.graphics.beginFill(color, alpha);
		bg.graphics.drawRect(x, y, w, h);
		bg.graphics.endFill();
	}

	function vgradient(x:Float, y:Float, w:Float, h:Float, top:Int, bottom:Int) {
		var m = new flash.geom.Matrix();
		m.createGradientBox(w, h, Math.PI / 2, x, y);
		bg.graphics.beginGradientFill(flash.display.GradientType.LINEAR, [top, bottom], [1.0, 1.0], [0, 255], m);
		bg.graphics.drawRect(x, y, w, h);
		bg.graphics.endFill();
	}

	/**
	 * Shows the menu.
	 * - `rows`: one row per line; each line is `kind \t label \t detail`, kind being `a` (action),
	 *   `s` (submenu), `0` / `1` (toggle off / on).
	 * - `highlighted`: index into `rows`, or -1.
	 * - `search`: the search text, or null for a page without a search field.
	 */
	var lastStyle:String = null;

	@:keep public function zrox_set(titleText:String, search:String, counterText:String, rows:String, highlighted:Int,
			descriptionText:String, ?styleSpec:String):Bool {
		// The look can ride along with the view: applied when it changed.
		var styleFailed = false;
		if (styleSpec != null && styleSpec != "" && styleSpec != lastStyle) {
			lastStyle = styleSpec;
			try {
				styleFailed = !zrox_style(styleSpec);
			} catch (e:Dynamic) {
				styleFailed = true;
			}
		}
		// A message can ride in front of the description, between two \x01 characters.
		var notice = "";
		if (descriptionText != null && descriptionText.length > 0 && descriptionText.charCodeAt(0) == 1) {
			var end = descriptionText.indexOf(String.fromCharCode(1), 1);
			if (end > 0) {
				notice = descriptionText.substring(1, end);
				descriptionText = descriptionText.substr(end + 1);
			}
		}
		bg.graphics.clear();
		if (LAYOUT == "menyoo") {
			var bottom = drawMenyoo(titleText, search, counterText, rows, highlighted, descriptionText);
			drawNotice(notice, 115.0, 384.0, bottom);
			visible = true;
			return !styleFailed;
		}
		titleShadow.visible = false;
		title.defaultTextFormat = new TextFormat(bold, 46, TEXT, null, null, null, null, null, TextFormatAlign.CENTER);
		footer.alpha = 1;
		footer.defaultTextFormat = new TextFormat(regular, 13, TEXT_DIM, null, null, null, null, null, TextFormatAlign.CENTER);
		counter.defaultTextFormat = new TextFormat(regular, 16, TEXT_DIM, null, null, null, null, null, TextFormatAlign.RIGHT);
		sub.defaultTextFormat = new TextFormat(bold, 16, ACCENT, null, null, null, null, null, TextFormatAlign.LEFT);
		sub.visible = true;
		counter.visible = true;
		tag.visible = true;
		anchor(X, Y);
		var y = Y;

		// Banner: the menu's name on a dark gradient, a thin accent line under it.
		vgradient(X, y, W, BANNER_H, BANNER_TOP, BANNER_BOTTOM);
		rect(X, y, 4, BANNER_H, ACCENT, 1.0);
		place(title, X, y + 14, W, 60, NAME, TEXT);
		place(tag, X, y + BANNER_H - 24, W, 20, TAG, ACCENT);
		y += BANNER_H;
		rect(X, y, W, ACCENT_H, ACCENT, 1.0);
		y += ACCENT_H;

		// Page bar: the page's name (or the search), the position on the right.
		rect(X, y, W, SUB_H, PANEL, 0.95);
		var main = titleText == null || titleText == "" || titleText == "Z-ROX" || titleText == "VITrainer" || titleText == NAME;
		var page = main ? "MAIN MENU" : titleText.toUpperCase();
		var subText = search == null ? page : "SEARCH: " + search.toUpperCase() + "_";
		place(sub, X + PAD, y + 8, W - 2 * PAD - 90, SUB_H, subText, ACCENT);
		place(counter, X + W - PAD - 90, y + 8, 90, SUB_H, counterText, TEXT_DIM);
		y += SUB_H;
		rect(X, y, W, 1, 0x2A2A2A, 1.0);
		y += 1;

		var lines = rows == null || rows == "" ? [] : rows.split("\n");
		for (i in 0...MAX_ROWS) {
			var on = i < lines.length;
			labels[i].visible = on;
			details[i].visible = on;
			if (!on) continue;
			var f = lines[i].split("\t");
			var kind = f[0];
			var hi = i == highlighted;
			var color = hi ? TEXT_DARK : TEXT;
			if (hi) {
				rect(X, y, W, ROW_H, HIGHLIGHT, 1.0);
				rect(X, y, 4, ROW_H, ACCENT, 1.0);
			} else {
				rect(X, y, W, ROW_H, PANEL, PANEL_ALPHA);
			}
			var right = "";
			var rightColor = color;
			switch (kind) {
				case "s":
					right = "›";
				case "1":
					right = "ON";
					rightColor = hi ? ACCENT_DARK : ACCENT;
				case "0":
					right = "OFF";
					rightColor = hi ? 0x666666 : TEXT_DIM;
				default:
					right = f.length > 2 ? f[2] : "";
					if (!hi) rightColor = TEXT_DIM;
			}
			place(details[i], X + W - PAD - 190, y + 8, 190, ROW_H, right, rightColor);
			// The label gets the width the right side leaves.
			var reserve = right == "" ? 0.0 : Math.min(190, details[i].textWidth + 16);
			place(labels[i], X + PAD + 2, y + 6, W - 2 * PAD - 4 - reserve, ROW_H, f.length > 1 ? f[1] : "", color);
			y += ROW_H;
		}
		if (lines.length == 0) {
			rect(X, y, W, ROW_H, PANEL, PANEL_ALPHA);
			labels[0].visible = true;
			place(labels[0], X + PAD + 2, y + 6, W - 2 * PAD, ROW_H, "No matches", TEXT_DIM);
			y += ROW_H;
		}

		// Footer: a slim bar that closes the list.
		rect(X, y, W, 1, 0x2A2A2A, 1.0);
		y += 1;
		rect(X, y, W, FOOT_H, PANEL, 0.95);
		place(footer, X, y + 4, W, FOOT_H, NAME + "  ·  " + (counterText == null ? "" : counterText), TEXT_DIM);
		y += FOOT_H;

		var hasDescription = descriptionText != null && descriptionText != "";
		description.visible = hasDescription;
		if (hasDescription) {
			y += 6;
			rect(X, y, W, 3, ACCENT, 1.0);
			place(description, X + PAD, y + 10, W - 2 * PAD, 60, descriptionText, TEXT);
			description.autoSize = TextFieldAutoSize.LEFT;
			rect(X, y + 3, W, description.height + 16, PANEL, PANEL_ALPHA);
			y += 3 + description.height + 16;
		}
		drawNotice(notice, X, W, y);
		visible = true;
		// Drawn either way; false tells the runtime the look didn't take (it logs that and sends
		// the look on its own from then on).
		return !styleFailed;
	}

	/**
	 * The trainer's message in a strip just under the menu (`bottom` is the menu's bottom edge, in
	 * the menu's own coordinates, so the strip moves and scales with the menu's size).
	 */
	function drawNotice(s:String, left:Float, width:Float, bottom:Float) {
		noticeField.visible = s != "";
		if (s == "") return;
		var h = 40.0, y = bottom + 8;
		rect(left, y, width, h, PANEL, Math.min(1, PANEL_ALPHA + 0.15));
		rect(left, y, 4, h, ACCENT, 1.0);
		var size = 17;
		while (true) {
			noticeField.defaultTextFormat = new TextFormat(bold, size, TEXT, null, null, null, null, null, TextFormatAlign.LEFT);
			place(noticeField, left + 14, y + (h - size) / 2 - 3, width - 22, h, s, TEXT);
			if (size <= 12 || noticeField.textWidth <= width - 28) break;
			size--;
		}
	}

	/** Keeps the menu's top-left corner at (`ax`, `ay`) whatever its size. */
	function anchor(ax:Float, ay:Float) {
		scaleX = scaleY = SCALE_NOW;
		x = ax * (1 - SCALE_NOW);
		y = ay * (1 - SCALE_NOW);
	}

	/** A colour `pct` percent as bright. */
	function dim(c:Int, pct:Int):Int {
		var r = ((c >> 16) & 0xFF) * pct / 100, g = ((c >> 8) & 0xFF) * pct / 100, b = (c & 0xFF) * pct / 100;
		return (Std.int(r) << 16) | (Std.int(g) << 8) | Std.int(b);
	}

	/** Menyoo's own look: a coloured title box, the options on a dark list, a full-width highlight,
	 * round toggles, and the counter in a footer bar. Its 1920x1080 layout, from Menyoo DX12. */
	/** Draws the Menyoo look; returns the y of its bottom edge. */
	function drawMenyoo(titleText:String, search:String, counterText:String, rows:String, highlighted:Int, descriptionText:String):Float {
		var MX = 115.0, MW = 384.0, BANNER = 90.0, ROW = 38.0, FOOT = 37.0, SEARCH_H = 30.0;
		var top = 82.0;
		anchor(MX, top);
		tag.visible = false;
		sub.visible = false;
		counter.visible = false;
		var y = top;

		// The title box: the page's name on the theme colour (the menu's name on the main page).
		vgradient(MX, y, MW, BANNER, ACCENT, dim(ACCENT, 62));
		var main = titleText == null || titleText == "" || titleText == "Z-ROX" || titleText == "VITrainer" || titleText == NAME;
		var t = main ? NAME : titleText;
		var size = t.length < 15 ? 41 : (t.length < 19 ? 34 : (t.length < 23 ? 28 : 23));
		var fmt = new TextFormat(bold, size, TITLE_TEXT, null, null, null, null, null, TextFormatAlign.CENTER);
		title.defaultTextFormat = fmt;
		var ty = y + (BANNER - size * 1.25) / 2;
		var white = ((TITLE_TEXT >> 16) & 0xFF) > 240 && ((TITLE_TEXT >> 8) & 0xFF) > 240 && (TITLE_TEXT & 0xFF) > 240;
		titleShadow.visible = white;
		if (white) {
			titleShadow.defaultTextFormat = new TextFormat(bold, size, 0x000000, null, null, null, null, null, TextFormatAlign.CENTER);
			place(titleShadow, MX + 2, ty + 2, MW, BANNER, t, 0x000000);
			titleShadow.alpha = 0.85;
		}
		place(title, MX, ty, MW, BANNER, t, TITLE_TEXT);
		y += BANNER;

		// The search, when the page has one.
		if (search != null) {
			rect(MX, y, MW, SEARCH_H, dim(PANEL, 100), 0.95);
			sub.visible = true;
			sub.defaultTextFormat = new TextFormat(bold, 15, ACCENT, null, null, null, null, null, TextFormatAlign.LEFT);
			place(sub, MX + 12, y + 6, MW - 24, SEARCH_H, "Search: " + search + "_", ACCENT);
			y += SEARCH_H;
		}

		var lines = rows == null || rows == "" ? [] : rows.split("\n");
		var shown = lines.length == 0 ? 1 : lines.length;
		rect(MX, y, MW, shown * ROW, PANEL, PANEL_ALPHA);
		for (i in 0...MAX_ROWS) {
			var on = i < lines.length;
			labels[i].visible = on;
			details[i].visible = on;
			if (!on) continue;
			var f = lines[i].split("\t");
			var kind = f[0];
			var hi = i == highlighted;
			var color = hi ? TEXT_DARK : TEXT;
			if (hi) {
				vgradient(MX, y, MW, ROW, HIGHLIGHT, dim(HIGHLIGHT, 80));
				// The highlight's own strength: the list shows through a little.
				rect(MX, y, MW, ROW, PANEL, (1 - HIGHLIGHT_ALPHA) * PANEL_ALPHA);
			}
			var right = "";
			var rightColor = color;
			var cx = MX + MW - 18, cy = y + ROW / 2;
			switch (kind) {
				case "s":
					right = ">";
				case "1":
					bg.graphics.beginFill(hi ? dim(ACCENT, 70) : ACCENT, 1.0);
					bg.graphics.drawCircle(cx, cy, 8);
					bg.graphics.endFill();
				case "0":
					bg.graphics.lineStyle(2, hi ? 0x555555 : 0xBBBBBB, 1.0);
					bg.graphics.drawCircle(cx, cy, 7);
					bg.graphics.lineStyle();
				default:
					right = f.length > 2 ? f[2] : "";
					if (!hi) rightColor = TEXT_DIM;
			}
			place(details[i], MX + MW - 10 - 170, y + 9, 170, ROW, right, rightColor);
			// The label gets all the width the right side leaves (a dot, ">" or the detail text), and
			// a smaller font if it still doesn't fit, so long names show whole.
			var reserve = 0.0;
			if (kind == "1" || kind == "0") reserve = 30;
			else if (right != "") reserve = Math.min(170, details[i].textWidth + 16);
			var lw = MW - 22 - reserve;
			var label = f.length > 1 ? f[1] : "";
			var size = 19;
			while (true) {
				labels[i].defaultTextFormat = new TextFormat(regular, size, color, null, null, null, null, null, TextFormatAlign.LEFT);
				place(labels[i], MX + 11, y + 7 + (19 - size) / 2, lw, ROW, label, color);
				if (size <= 14 || labels[i].textWidth <= lw - 6) break;
				size--;
			}
			y += ROW;
		}
		if (lines.length == 0) {
			labels[0].visible = true;
			place(labels[0], MX + 11, y + 7, MW - 22, ROW, "No matches", TEXT_DIM);
			y += ROW;
		}

		// The footer: a thin line, then the counter.
		if (THIN_LINE) rect(MX, y, MW, 1, 0xFFFFFF, 0.9);
		rect(MX, y + (THIN_LINE ? 1 : 0), MW, FOOT, dim(PANEL, 100), Math.min(1, PANEL_ALPHA + 0.15));
		counter.visible = true;
		counter.defaultTextFormat = new TextFormat(regular, 16, COUNT_TEXT, null, null, null, null, null, TextFormatAlign.RIGHT);
		place(counter, MX + MW - 12 - 140, y + 9, 140, FOOT, counterText == null ? "" : counterText, COUNT_TEXT);
		footer.defaultTextFormat = new TextFormat(regular, 13, COUNT_TEXT, null, null, null, null, null, TextFormatAlign.LEFT);
		place(footer, MX + 12, y + 11, MW - 170, FOOT, NAME, COUNT_TEXT);
		footer.alpha = 0.7;
		y += FOOT + (THIN_LINE ? 1 : 0);

		var hasDescription = descriptionText != null && descriptionText != "";
		description.visible = hasDescription;
		if (hasDescription) {
			y += 6;
			rect(MX, y, MW, 2, ACCENT, 1.0);
			place(description, MX + 11, y + 9, MW - 22, 60, descriptionText, TEXT);
			description.autoSize = TextFieldAutoSize.LEFT;
			rect(MX, y + 2, MW, description.height + 14, PANEL, Math.min(1, PANEL_ALPHA + 0.1));
			y += 2 + description.height + 14;
		}
		return y;
	}

	@:keep public function zrox_hide():Bool {
		visible = false;
		return true;
	}

	/**
	 * Changes the menu's look; the next `zrox_set` draws with it. `spec` holds `key=value` lines;
	 * keys left out keep their value. Colours are `RRGGBB` hex, the rest decimal:
	 * `name`, `tag` (the banner's two texts), `accent`, `accent_dark` (the ON text on the
	 * highlighted row), `banner_top`, `banner_bottom`, `panel`, `panel_alpha` (0 to 1),
	 * `highlight` (the highlighted row), `text`, `text_dim`, `text_highlight`, `opacity` (the
	 * whole menu, 0 to 1), `scale` (0.5 to 3).
	 */
	// The game's Flash player may lack the global parse functions: plain character arithmetic.
	// Instance methods, not static ones: the game's player failed to reach the class's statics,
	// so no setting was ever applied there.
	function trimmed(s:String):String {
		var a = 0, b = s.length;
		while (a < b && s.charCodeAt(a) <= 32) a++;
		while (b > a && s.charCodeAt(b - 1) <= 32) b--;
		return s.substr(a, b - a);
	}

	/** `RRGGBB` as a colour, or -1. */
	function hexColour(s:String):Int {
		if (s.length != 6) return -1;
		var v = 0;
		for (i in 0...6) {
			var c = s.charCodeAt(i);
			var d = c >= 48 && c <= 57 ? c - 48 : (c >= 65 && c <= 70 ? c - 55 : (c >= 97 && c <= 102 ? c - 87 : -1));
			if (d < 0) return -1;
			v = v * 16 + d;
		}
		return v;
	}

	/** A decimal like `0.82` or `1.5`, or -1 if it isn't one. */
	function decimal(s:String):Float {
		var v = 0.0, scale = 0.0, digits = 0;
		for (i in 0...s.length) {
			var c = s.charCodeAt(i);
			if (c == 46 && scale == 0) {
				scale = 1.0;
			} else if (c >= 48 && c <= 57) {
				digits++;
				if (scale == 0) v = v * 10 + (c - 48); else {
					scale = scale / 10;
					v = v + (c - 48) * scale;
				}
			} else return -1;
		}
		return digits == 0 ? -1 : v;
	}

	function clamp(v:Float, lo:Float, hi:Float):Float {
		return v < lo ? lo : (v > hi ? hi : v);
	}

	/** Whether any setting was applied (false tells the runtime, which logs it). */
	@:keep public function zrox_style(spec:String):Bool {
		if (spec == null) return true;
		var applied = 0;
		try {
			applied = applyStyle(spec);
		} catch (e:Dynamic) {
			return false;
		}
		return applied > 0;
	}

	/** Applies each `key=value` line on its own (one bad line can't stop the rest); returns how many took. */
	function applyStyle(spec:String):Int {
		var applied = 0;
		for (line in spec.split("\n")) {
			try {
				if (applyLine(line)) applied++;
			} catch (e:Dynamic) {}
		}
		return applied;
	}

	function applyLine(line:String):Bool {
		{
			var at = line.indexOf("=");
			if (at < 1) return false;
			var key = trimmed(line.substr(0, at));
			var value = trimmed(line.substr(at + 1));
			var c = hexColour(value);
			var colour:Null<Int> = c < 0 ? null : c;
			var number = decimal(value);
			switch (key) {
				case "name": NAME = value;
				case "tag": TAG = value;
				case "accent": if (colour != null) ACCENT = colour;
				case "accent_dark": if (colour != null) ACCENT_DARK = colour;
				case "banner_top": if (colour != null) BANNER_TOP = colour;
				case "banner_bottom": if (colour != null) BANNER_BOTTOM = colour;
				case "panel": if (colour != null) PANEL = colour;
				case "highlight": if (colour != null) HIGHLIGHT = colour;
				case "text": if (colour != null) TEXT = colour;
				case "text_dim": if (colour != null) TEXT_DIM = colour;
				case "text_highlight": if (colour != null) TEXT_DARK = colour;
				case "panel_alpha": if (number >= 0) PANEL_ALPHA = clamp(number, 0, 1);
				case "opacity": if (number >= 0) alpha = clamp(number, 0.05, 1);
				case "scale":
					if (number >= 0) {
						SCALE_NOW = clamp(number, 0.5, 3);
						anchor(X, Y);
					}
				case "layout": LAYOUT = value;
				case "title_text": if (colour != null) TITLE_TEXT = colour;
				case "count_text": if (colour != null) COUNT_TEXT = colour;
				case "highlight_alpha": if (number >= 0) HIGHLIGHT_ALPHA = clamp(number, 0, 1);
				case "thin_line": THIN_LINE = value != "0";
				default:
					return false;
			}
		}
		return true;
	}
}

/**
 * Images a mod shows on screen (game textures, by `img://<dictionary key>/<texture hash>`), on a
 * layer under the menu. Z-ROX calls `root.zrox_images(spec)` with the whole set whenever it
 * changes: one image per line, `url \t x \t y \t width \t height` in stage pixels (1920x1080).
 */
class ImageLayer extends Sprite {
	var shown:Map<String, Loader> = new Map();

	public function new() {
		super();
	}

	@:keep public function zrox_images(spec:String):Bool {
		var keep = new Map<String, Bool>();
		var lines = spec == null || spec == "" ? [] : spec.split("\n");
		for (line in lines) {
			var f = line.split("\t");
			if (f.length < 5) continue;
			var key = line;
			keep.set(key, true);
			if (shown.exists(key)) continue;
			var l = new Loader();
			l.x = Std.parseFloat(f[1]);
			l.y = Std.parseFloat(f[2]);
			var w = Std.parseFloat(f[3]), h = Std.parseFloat(f[4]);
			l.contentLoaderInfo.addEventListener(Event.COMPLETE, function(_) {
				l.width = w;
				l.height = h;
			});
			l.load(new URLRequest(f[0]));
			addChild(l);
			shown.set(key, l);
		}
		for (key in [for (k in shown.keys()) k]) {
			if (!keep.exists(key)) {
				var l = shown.get(key);
				removeChild(l);
				l.unload();
				shown.remove(key);
			}
		}
		return true;
	}
}

/** Entry point: the movie's root is Haxe's boot clip, so the menu is added to it. */
class Menu {
	static function main() {
		// The movie's root is Haxe's boot clip: put the menu on it and publish the two entry points
		// there, as `root.zrox_set` / `root.zrox_hide` (fields MenuBuild adds to it).
		var m = new MenuView();
		var images = new ImageLayer();
		var root:Dynamic = flash.Lib.current;
		root.addChild(images);
		root.addChild(m);
		root.zrox_images = images.zrox_images;
		root.zrox_set = m.zrox_set;
		root.zrox_hide = m.zrox_hide;
		root.zrox_style = m.zrox_style;
		#if zrox_preview_images
		images.zrox_images("https://example.org/x.png\t100\t100\t256\t256");
		#end
		#if zrox_preview_main
		#if zrox_preview_style
		root.zrox_set("VITrainer", null, "1/2", "s\tSpawn vehicle\t\n1\tInvincible\t", 0, "Pick a vehicle to spawn next to you.",
			"accent=3D8BFF\naccent_dark=21497F\npanel=0B1430\npanel_alpha=0.4\ntext=FFE066\ntext_dim=A08D40\nhighlight=3D8BFF\ntext_highlight=0C0C0C\nopacity=1\nscale=1.25");
		#else
		m.zrox_set("VITrainer", null, "1/2", "s\tSpawn vehicle\t\n1\tInvincible\t", 0, "Pick a vehicle to spawn next to you.");
		#end
		#elseif zrox_preview_long
		m.zrox_set("Free camera", null, "10/11",
			"s\tFree camera speed\tNormal\ns\tFree camera field of view\t50\ns\tFree camera roll\t\n0\tSlow the world while flying\t\na\tTeleport me here\t\na\tDolly: add keyframe\t0\n1\tDolly: loop\t\ns\tDolly: seconds per keyframe\t4 s\na\tSnapshot this vehicle (debug)\t\na\tUse the nearest bench, wall or ATM\t", 8, "\x01Game speed: Normal\x01Stops the path and clears its keyframes.");
		#elseif zrox_preview_spawn
		m.zrox_set("Spawn vehicle", "ban", "2/4",
			"a\tBanshee\tBravado\na\tBanshee 900R\tBravado\na\tBanshee GTS\tBravado\na\tBandito\tBF", 1, "");
		#end
	}
}
