import flash.display.GradientType;
import flash.display.Loader;
import flash.display.Shape;
import flash.display.Sprite;
import flash.events.Event;
import flash.events.IOErrorEvent;
import flash.geom.Matrix;
import flash.net.URLRequest;

/** A game texture displayed using the same Scaleform loader as showroom previews. */
private class HeaderTexture extends Sprite {
	var loaded:Loader;
	var pending:Loader;
	var path = "";
	var areaWidth = 0.0;
	var areaHeight = 0.0;
	public var onReady:Null<Bool->Void>;

	public function new() {
		super();
		mouseEnabled = mouseChildren = false;
	}

	public function arrange(left:Float, top:Float, width:Float, height:Float) {
		x = left;
		y = top;
		areaWidth = width;
		areaHeight = height;
		resize();
	}

	function resize() {
		if (loaded != null) {
			loaded.width = areaWidth;
			loaded.height = areaHeight;
		}
	}

	public function showTexture(value:String) {
		if (path == value) return;
		path = value;
		if (pending != null) {
			var obsolete = pending;
			pending = null;
			try { obsolete.close(); } catch (error:Dynamic) {}
			removeChild(obsolete);
		}
		if (value == "") {
			clearLoaded();
			return;
		}
		var loader = new Loader();
		pending = loader;
		loader.visible = false;
		addChild(loader);
		var completed:Event->Void = null;
		var failed:IOErrorEvent->Void = null;
		completed = function(_) {
			loader.contentLoaderInfo.removeEventListener(Event.COMPLETE, completed);
			loader.contentLoaderInfo.removeEventListener(IOErrorEvent.IO_ERROR, failed);
			if (pending != loader) return;
			pending = null;
			clearLoaded();
			loaded = loader;
			resize();
			loaded.visible = true;
			if (onReady != null) onReady(true);
		};
		failed = function(_) {
			loader.contentLoaderInfo.removeEventListener(Event.COMPLETE, completed);
			loader.contentLoaderInfo.removeEventListener(IOErrorEvent.IO_ERROR, failed);
			if (pending == loader) {
				removeChild(loader);
				pending = null;
			}
		};
		loader.contentLoaderInfo.addEventListener(Event.COMPLETE, completed);
		loader.contentLoaderInfo.addEventListener(IOErrorEvent.IO_ERROR, failed);
		try {
			loader.load(new URLRequest(value));
		} catch (error:Dynamic) {
			failed(null);
		}
	}

	function clearLoaded() {
		if (loaded != null) {
			removeChild(loaded);
			loaded.unload();
			loaded = null;
			if (onReady != null) onReady(false);
		}
	}

}

class HeaderBrand extends Sprite {
	static inline var DEFAULT_ACCENT = 0xF74593;
	var fallback = new Shape();
	var backdrop = new HeaderTexture();
	var contrast = new Shape();
	var fallbackLogo = new Shape();
	var logo = new HeaderTexture();
	var rule = new Shape();
	var outline = new HeaderWordmark();
	var lastWidth = 0.0;
	var lastHeight = 0.0;
	var lastWithTitle = false;
	var lastTint = -1;

	public function new() {
		super();
		mouseEnabled = mouseChildren = false;
		addChild(fallback);
		addChild(backdrop);
		addChild(contrast);
		addChild(fallbackLogo);
		addChild(logo);
		addChild(rule);
		logo.onReady = function(ready) { fallbackLogo.visible = !ready; };
	}

	public function images(backdropPath:String, logoPath:String) {
		backdrop.showTexture(backdropPath);
		logo.showTexture(logoPath);
	}

	public function arrange(left:Float, top:Float, width:Float, height:Float, withTitle:Bool, tint:Int) {
		x = left;
		y = top;
		if (width == lastWidth && height == lastHeight && withTitle == lastWithTitle && tint == lastTint) return;
		lastWidth = width;
		lastHeight = height;
		lastWithTitle = withTitle;
		lastTint = tint;
		var color = tint < 0 ? DEFAULT_ACCENT : tint;
		var shade = new Matrix();
		shade.createGradientBox(width, height, Math.PI / 2, 0, 0);
		fallback.graphics.clear();
		fallback.graphics.beginGradientFill(GradientType.LINEAR, [0x240E37, 0x10071C], [1.0, 1.0], [0, 255], shade);
		fallback.graphics.drawRect(0, 0, width, height);
		fallback.graphics.endFill();
		backdrop.arrange(0, 0, width, height);

		var logoWidth = Math.min(width * 0.82, 330);
		var logoHeight = logoWidth * 89 / 576;
		var logoLeft = (width - logoWidth) / 2;
		var logoTop = ((withTitle ? 50 : height - 6) - logoHeight) / 2;
		fallbackLogo.graphics.clear();
		drawOutline(logoLeft, logoTop, logoWidth, logoHeight, tint);
		logo.arrange(logoLeft, logoTop, logoWidth, logoHeight);

		contrast.graphics.clear();
		if (withTitle) {
			var start = height * 0.4;
			var fade = new Matrix();
			fade.createGradientBox(width, height - start, Math.PI / 2, 0, start);
			contrast.graphics.beginGradientFill(GradientType.LINEAR, [0x06030D, 0x06030D], [0.0, 0.56], [0, 255], fade);
			contrast.graphics.drawRect(0, start, width, height - start);
			contrast.graphics.endFill();
		}
		rule.graphics.clear();
		rule.graphics.beginFill(color);
		rule.graphics.drawRect(0, height - 2, width, 2);
		rule.graphics.endFill();
	}

	function drawOutline(x:Float, y:Float, width:Float, height:Float, tint:Int) {
		var g = fallbackLogo.graphics;
		if (tint < 0) {
			var gradient = new Matrix();
			gradient.createGradientBox(width * 0.245, height, 0.4, x, y);
			g.beginGradientFill(GradientType.LINEAR, [0xA319FF, 0xF317AC, 0xFF7958], [1.0, 1.0, 1.0], [0, 130, 255], gradient);
		} else {
			g.beginFill(tint);
		}
		tracePaths(outline.initials, x, y, width, height);
		g.endFill();
		g.beginFill(0xFFFFFF);
		tracePaths(outline.word, x, y, width, height);
		g.endFill();
	}

	function tracePaths(paths:Array<Array<Int>>, x:Float, y:Float, width:Float, height:Float) {
		var g = fallbackLogo.graphics;
		var sx = width / 384, sy = height / 60;
		for (path in paths) {
			var left = x + path[0] * sx, top = y + path[1] * sy;
			g.moveTo(left, top);
			var i = 2;
			while (i + 1 < path.length) {
				g.lineTo(x + path[i] * sx, y + path[i + 1] * sy);
				i += 2;
			}
			g.lineTo(left, top);
		}
	}
}
