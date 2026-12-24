import haxe.macro.Context;
import haxe.macro.Expr;

/** Gives the movie's root (Haxe's boot clip) the fields the runtime calls: `zrox_set`, `zrox_hide`, `zrox_style` and `zrox_images`. */
class MenuBuild {
	public static macro function rootFields():Array<Field> {
		var fields = Context.getBuildFields();
		for (name in ["zrox_set", "zrox_hide", "zrox_style", "zrox_images", "vitrainer_preview"])
			fields.push({name: name, access: [APublic], kind: FVar(macro :Dynamic), pos: Context.currentPos()});
		return fields;
	}
}
