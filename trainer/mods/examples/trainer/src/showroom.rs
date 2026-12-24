use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicU32, Ordering};
use zrox::menu::Preview;
use zrox::textures::{hash, image_path, RuntimeTexture};
use zrox::{Game, Model};

/// A picture the showroom can show: a vehicle's (keyed by its model) or another grid picture of
/// the game's (keyed by its name's archive hash, see `pictures`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    pub key: u64,
    pub ui: bool,
    /// A colour chip of this colour instead of a picture from the cache.
    pub swatch: Option<[u8; 3]>,
}

impl Picture {
    pub fn vehicle(model: Model) -> Self {
        Self { key: model.hash(), ui: false, swatch: None }
    }

    /// A chip of one colour (a paint or a garment's swatch).
    pub fn swatch(rgb: [u8; 3]) -> Self {
        let key = 0x5357_4154_0000_0000 | u64::from(rgb[0]) << 16 | u64::from(rgb[1]) << 8 | u64::from(rgb[2]);
        Self { key, ui: true, swatch: Some(rgb) }
    }
}

/// The pixels of a colour chip: the colour, lit a little from the top like a paint card, with a
/// thin darker edge.
fn swatch_pixels(rgb: [u8; 3]) -> alloc::vec::Vec<u8> {
    let (w, h) = (SHOWROOM_WIDTH as usize, SHOWROOM_HEIGHT as usize);
    let mut pixels = alloc::vec![0u8; PIXEL_BYTES];
    for y in 0..h {
        // +10% at the top to -10% at the bottom.
        let light = 1.10 - 0.20 * (y as f32 / (h - 1) as f32);
        for x in 0..w {
            let edge = x < 3 || y < 3 || x >= w - 3 || y >= h - 3;
            let factor = if edge { 0.70 } else { light };
            let at = (y * w + x) * 4;
            for c in 0..3 {
                pixels[at + c] = (f32::from(rgb[c]) * factor).clamp(0.0, 255.0) as u8;
            }
            pixels[at + 3] = 255;
        }
    }
    pixels
}

use zrox::__private::rt::layout::{SHOWROOM_HEIGHT, SHOWROOM_WIDTH};

const PIXEL_BYTES: usize = (SHOWROOM_WIDTH * SHOWROOM_HEIGHT * 4) as usize;
const SELECTION_SETTLE_MS: u64 = 160;
const RETRY_MS: u64 = 750;
const MISSING_RECHECK_MS: u64 = 5_000;
static UPLOAD_SEQUENCE: AtomicU32 = AtomicU32::new(0);

fn upload_name(model: Picture, now: u64) -> String {
    let sequence = UPLOAD_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("vi_showroom_{:016x}_{now:x}_{sequence:x}", model.key)
}

struct Upload {
    model: Picture,
    texture: RuntimeTexture,
    image_hash: u32,
}

#[derive(Default)]
pub struct Showroom {
    cache: Option<String>,
    selected: Option<Picture>,
    selected_since: u64,
    retry_at: u64,
    no_image: bool,
    cache_unavailable: bool,
    upload_failed: bool,
    texture: Option<Upload>,
}

impl Showroom {
    pub fn is_active(&self) -> bool {
        self.selected.is_some() || self.texture.is_some()
    }

    pub fn stop(&mut self, g: &Game<'_>) {
        if let Some(upload) = self.texture.take() {
            upload.texture.release(g);
        }
        self.selected = None;
    }

    pub fn refresh(&mut self, g: &Game<'_>, selection: Option<(Picture, &str)>) -> Option<Preview> {
        let now = g.now_ms();
        let model = selection.map(|(model, _)| model);
        if model != self.selected {
            self.selected = model;
            self.selected_since = now;
            self.retry_at = now + SELECTION_SETTLE_MS;
            self.no_image = false;
            self.cache_unavailable = false;
            self.upload_failed = false;
        }
        if now.saturating_sub(self.selected_since) >= SELECTION_SETTLE_MS {
            let finished = self.texture.as_ref().is_some_and(|upload| {
                Some(upload.model) != model && (upload.texture.is_ready(g) || upload.texture.failed(g))
            });
            if finished {
                self.texture.take().unwrap().texture.release(g);
            }
        }
        let (model, title) = selection?;
        let mut preview = Preview {
            title: title.replace(['\n', '\r'], " "),
            image: String::new(),
            status: "Loading Preview",
        };
        let cache = self.cache.get_or_insert_with(|| g.settings().get("showroom_cache").unwrap_or_default());
        if cache.is_empty() && model.swatch.is_none() {
            preview.status = "Preview Cache Unavailable";
            return Some(preview);
        }
        if let Some(upload) = &self.texture {
            if upload.model == model {
                if let Some(dict) = upload.texture.dict(g) {
                    preview.image = image_path(dict, upload.image_hash);
                } else if upload.texture.failed(g) {
                    self.texture.take().unwrap().texture.release(g);
                    self.retry_at = now + RETRY_MS;
                    self.upload_failed = true;
                }
            }
        } else if now >= self.retry_at {
            let path = format!("{cache}\\{}{:016x}.rgba", if model.ui { "p" } else { "" }, model.key);
            self.retry_at = now + RETRY_MS;
            self.cache_unavailable = false;
            let pixels = match model.swatch {
                Some(rgb) => Some(swatch_pixels(rgb)),
                None => zrox::host::read_host_file(&path, PIXEL_BYTES).filter(|p| p.len() == PIXEL_BYTES),
            };
            if let Some(pixels) = pixels {
                self.no_image = false;
                // The engine can keep a released dictionary live until its UI image is dropped.
                // Never reuse that dictionary's name, including when reselecting the same model.
                let name = upload_name(model, now);
                match g.create_texture(&name, SHOWROOM_WIDTH, SHOWROOM_HEIGHT, &pixels) {
                    Ok(texture) => {
                        self.texture = Some(Upload { model, texture, image_hash: hash(&name) });
                        self.upload_failed = false;
                    }
                    Err(error) => {
                        if !self.upload_failed {
                            zrox::log!("showroom preview {:016x}: {error}", model.key);
                        }
                        self.upload_failed = true;
                    }
                }
            } else if zrox::host::read_host_file(&format!("{cache}\\ready.txt"), 32).is_some() {
                self.no_image = true;
                self.retry_at = now + MISSING_RECHECK_MS;
            } else if zrox::host::read_host_file(&format!("{cache}\\unavailable.txt"), 32).is_some() {
                self.cache_unavailable = true;
                self.retry_at = now + 2500;
            }
        }
        if self.no_image {
            preview.status = "No Showroom Image";
        } else if self.cache_unavailable {
            preview.status = "Preview Cache Unavailable";
        } else if self.upload_failed {
            preview.status = "Retrying Preview";
        }
        Some(preview)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn repeat_selection_uses_a_different_texture_dictionary() {
        let sultan = super::Picture::vehicle(super::Model::from_asset_name("sultan").unwrap());
        let first = super::upload_name(sultan, 100);
        let second = super::upload_name(sultan, 100);
        assert_ne!(first, second);
        assert_ne!(super::hash(&first), super::hash(&second));
        assert!(first.len() <= 63 && second.len() <= 63);
    }
}
