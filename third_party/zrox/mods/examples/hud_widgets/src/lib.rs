//! HUD widgets: an example Z-ROX mod with its own Scaleform movie, shown through the game's UI.
//!
//! | Action             | Default  | What it does                                                    |
//! |--------------------|----------|-----------------------------------------------------------------|
//! | `widgets_timer`    | Ctrl+F9  | Shows instructional buttons and a 60-second timer bar; when the |
//! |                    |          | timer runs out, says so with the game's big message banner.     |
//! | `widgets_countdown`| Ctrl+F10 | A 3-2-1-GO countdown in the middle of the screen.               |
//! | `widgets_clear`    | Ctrl+F11 | Clears and hides the widgets.                                   |
//!
//! The movie (`movie/Main.hx`, built into `movie/widgets.gfx`) draws and animates the widgets by
//! itself; the game advances it every frame. The mod only calls its functions when something
//! changes, and reads `root.remaining()` back about once a second to notice the end of the timer.

#![no_std]

extern crate alloc;

use alloc::rc::Rc;
use core::cell::RefCell;

use zrox::{Chord, Error, Flow, Game, Key, Mod, Movie, MovieArg, MovieValue, Result};

static WIDGETS: &[u8] = include_bytes!("../movie/widgets.gfx");
const TIMER_S: f64 = 60.0;

type Shared = Rc<RefCell<Option<Movie>>>;

zrox::register!(register);

fn register(m: &mut Mod) {
    let movie: Shared = Rc::new(RefCell::new(None));

    let mv = movie.clone();
    m.action("widgets_timer", Chord::new(Key::F9).ctrl(), move |g| {
        with_movie(g, &mv, |g, w| {
            w.call(g, "root.buttons", &[MovieArg::Str("Ctrl+F10|Countdown;Ctrl+F11|Clear")])?;
            w.call(g, "root.timer", &[MovieArg::Str("Time left"), MovieArg::Num(TIMER_S)])?;
            Ok(())
        })?;
        // Watch the timer: the movie counts down by itself; read what is left now and then.
        let mv = mv.clone();
        g.every(1000, move |g| {
            let slot = mv.borrow();
            let Some(w) = slot.as_ref() else { return Ok(Flow::Stop) };
            if !w.is_shown() {
                return Ok(Flow::Stop);
            }
            match w.call(g, "root.remaining", &[])? {
                MovieValue::Num(left) if left > 0.0 => Ok(Flow::Continue),
                MovieValue::Int(left) if left > 0 => Ok(Flow::Continue),
                _ => {
                    g.big_message("Time's up", "Widgets", 4.0)?;
                    Ok(Flow::Stop)
                }
            }
        });
        Ok(())
    });

    let mv = movie.clone();
    m.action("widgets_countdown", Chord::new(Key::F10).ctrl(), move |g| {
        with_movie(g, &mv, |g, w| w.call(g, "root.countdown", &[MovieArg::Int(3)]).map(|_| ()))
    });

    m.action("widgets_clear", Chord::new(Key::F11).ctrl(), move |g| {
        let mut slot = movie.borrow_mut();
        let w = slot.as_mut().ok_or(Error::NotFound)?;
        w.call(g, "root.clear", &[])?;
        w.hide(g);
        Ok(())
    });
}

/// Runs `f` on the movie once it is loaded, ready and on screen: loads it on first use, then waits
/// for its first frame (a few hook calls) before calling into it.
fn with_movie(g: &Game<'_>, movie: &Shared, f: impl FnOnce(&Game<'_>, &Movie) -> Result<()> + 'static) -> Result<()> {
    if movie.borrow().is_none() {
        *movie.borrow_mut() = Some(g.load_movie(WIDGETS)?);
    }
    let movie = movie.clone();
    let mut f = Some(f);
    g.every(50, move |g| {
        let mut slot = movie.borrow_mut();
        let Some(w) = slot.as_mut() else { return Ok(Flow::Stop) };
        match w.show(g) {
            Err(Error::NotReady) => return Ok(Flow::Continue),
            r => r?,
        }
        if let Some(f) = f.take() {
            f(g, w)?;
        }
        Ok(Flow::Stop)
    });
    Ok(())
}
