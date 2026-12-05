//! Billboard: an example Z-ROX mod for runtime textures. It draws a picture from code (a
//! sunset-coloured gradient with stripes), hands the pixels to the game as a texture, and shows it
//! in the corner of the screen through the game's own UI.
//!
//! | Action      | Default | What it does                                   |
//! |-------------|---------|------------------------------------------------|
//! | `billboard` | F6      | Shows the picture / takes it away and frees it |
//!
//! It shows:
//! * [`Game::create_texture`]: a texture dictionary from RGBA pixels, built by the game in the
//!   background ([`RuntimeTexture::is_ready`]);
//! * [`Game::show_image`] / [`Game::hide_image`]: the texture on screen, in UI pixels (1920 x 1080);
//! * [`Game::when`] to act once the texture is ready.

#![no_std]

extern crate alloc;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::Cell;

use zrox::textures::{ImageRect, RuntimeTexture};
use zrox::{Key, Mod};

const SIZE: u32 = 128;
const NAME: &str = "zrox_billboard";
const IMAGE: u32 = 1;

zrox::register!(register);

fn register(m: &mut Mod) {
    m.author("Z-ROX").description("A picture made from code, on screen");
    let shown: Rc<Cell<Option<RuntimeTexture>>> = Rc::new(Cell::new(None));
    m.action("billboard", Key::F6, move |g| {
        if let Some(tex) = shown.take() {
            g.hide_image(IMAGE);
            tex.release(g);
            return g.notify("Billboard off");
        }
        let tex = g.create_texture(NAME, SIZE, SIZE, &picture())?;
        shown.set(Some(tex));
        g.when(
            5000,
            move |g| tex.is_ready(g) || tex.failed(g),
            move |g, _| {
                let Some(dict) = tex.dict(g) else {
                    return g.notify("Billboard: the game couldn't make the texture");
                };
                // The texture is filed under the dictionary's own name.
                let at = ImageRect { x: 1920.0 - 72.0 - 256.0, y: 72.0, width: 256.0, height: 256.0 };
                g.show_image(IMAGE, dict, zrox::textures::hash(NAME), at)
            },
        );
        Ok(())
    });
}

/// A 128x128 picture: an orange-to-purple gradient with darker horizontal stripes.
fn picture() -> Vec<u8> {
    let mut px = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        let t = y * 255 / (SIZE - 1);
        let stripe = if (y / 8) % 2 == 0 { 255 } else { 200 };
        for x in 0..SIZE {
            let (r, g, b) = (255 - t / 3, 140 - t / 2, 40 + t * 3 / 4);
            let shade = |c: u32| (c * stripe / 255 * (255 - x / 4) / 255) as u8;
            px.extend_from_slice(&[shade(r), shade(g), shade(b), 255]);
        }
    }
    px
}
