//! Header art uses the game's texture dictionaries, like the vehicle showroom.
use alloc::{format, string::String, vec::Vec};
use core::sync::atomic::{AtomicU32, Ordering};

use zrox::textures::{hash, image_path, RuntimeTexture};
use zrox::Game;

const WIDTH: u32 = 576;
const BACKDROP_HEIGHT: u32 = 135;
const LOGO_HEIGHT: u32 = 89;
const BACKDROPS: usize = 10;
const BACKDROP_BYTES: usize = (WIDTH * BACKDROP_HEIGHT * 4) as usize;
const LOGO_BYTES: usize = (WIDTH * LOGO_HEIGHT * 4) as usize;
const LOGO_SPLIT: usize = 145;
const ART: &[u8; BACKDROPS * BACKDROP_BYTES + LOGO_BYTES] = include_bytes!("header-art.rgba");
static UPLOAD_ID: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
pub struct Brand {
    backdrop: Layer<(u8, u8)>,
    logo: Layer<Option<[u8; 3]>>,
}

impl Brand {
    pub fn refresh(&mut self, g: &Game<'_>) {
        let background = g.store().get_i64("style.header_background").unwrap_or(0)
            .clamp(0, BACKDROPS as i64 - 1) as u8;
        let blur = crate::header_blur(g);
        let color = logo_color(g);

        self.backdrop.refresh(g, (background, blur), BACKDROP_HEIGHT, || {
            backdrop_pixels(background, blur)
        });
        self.logo.refresh(g, color, LOGO_HEIGHT, || logo_pixels(color));
        g.set_menu_header_images(self.backdrop.path(), self.logo.path());
    }

    pub fn stop(&mut self, g: &Game<'_>) {
        self.backdrop.stop(g);
        self.logo.stop(g);
        g.set_menu_header_images("", "");
    }
}

struct Upload<K> {
    key: K,
    texture: RuntimeTexture,
    hash: u32,
    path: String,
}

struct Layer<K> {
    active: Option<Upload<K>>,
    pending: Option<Upload<K>>,
    // The movie can still be drawing the old dictionary while its replacement loads.
    retired: Option<(RuntimeTexture, u64)>,
    next_request: u64,
}

impl<K> Default for Layer<K> {
    fn default() -> Self {
        Self { active: None, pending: None, retired: None, next_request: 0 }
    }
}

impl<K: Copy + PartialEq> Layer<K> {
    fn stop(&mut self, g: &Game<'_>) {
        let active = self.active.take().map(|upload| upload.texture);
        let pending = self.pending.take().map(|upload| upload.texture);
        let retired = self.retired.take().map(|(texture, _)| texture);
        for texture in [active, pending, retired].into_iter().flatten() {
            texture.release(g);
        }
    }

    fn path(&self) -> &str {
        self.active.as_ref().map_or("", |active| active.path.as_str())
    }

    fn refresh(&mut self, g: &Game<'_>, key: K, height: u32, pixels: impl FnOnce() -> Vec<u8>) {
        let now = g.now_ms();
        if self.retired.is_some_and(|(_, release_at)| now >= release_at) {
            if let Some((texture, _)) = self.retired.take() {
                texture.release(g);
            }
        }
        if let Some(pending) = &self.pending {
            if let Some(dict) = pending.texture.dict(g) {
                if pending.key == key && self.retired.is_some() {
                    return;
                }
                if let Some(mut finished) = self.pending.take() {
                    if finished.key == key {
                        finished.path = image_path(dict, finished.hash);
                        if let Some(previous) = self.active.replace(finished) {
                            self.retired = Some((previous.texture, now + 500));
                        }
                        zrox::log!("header: texture ready ({height}px)");
                    } else {
                        finished.texture.release(g);
                    }
                }
            } else if pending.texture.failed(g) {
                if let Some(failed) = self.pending.take() {
                    failed.texture.release(g);
                }
                self.next_request = now + 1000;
                zrox::log!("header: game refused the {height}px texture, retrying");
            } else {
                return;
            }
        }
        if self.active.as_ref().is_some_and(|current| current.key == key) || now < self.next_request {
            return;
        }
        let id = UPLOAD_ID.fetch_add(1, Ordering::Relaxed);
        let name = format!("vi_header_{now:x}_{id:x}");
        match g.create_texture(&name, WIDTH, height, &pixels()) {
            Ok(texture) => {
                self.pending = Some(Upload { key, texture, hash: hash(&name), path: String::new() });
                self.next_request = now + 120;
            }
            Err(error) => {
                self.next_request = now + 1000;
                zrox::log!("header texture: {error}");
            }
        }
    }
}

fn parse_color(value: &str) -> Option<[u8; 3]> {
    if value.len() != 6 {
        return None;
    }
    let color = u32::from_str_radix(value, 16).ok()?;
    let [_, r, g, b] = color.to_be_bytes();
    Some([r, g, b])
}

fn logo_color(g: &Game<'_>) -> Option<[u8; 3]> {
    let choice = g.store().get("style.header_logo")?;
    if choice != "theme" {
        return parse_color(&choice);
    }
    let [accent, title, highlight] = ["style.accent", "style.title_text", "style.highlight"]
        .map(|key| g.store().get(key).and_then(|s| parse_color(&s)));
    let accent = accent.or(Some([0x2f, 0xd4, 0x6b]));
    [accent, title, highlight].into_iter().flatten().find(|c| {
        c.iter().max().unwrap() - c.iter().min().unwrap() >= 24
    }).or(Some([0xf2; 3]))
}

fn logo_pixels(color: Option<[u8; 3]>) -> Vec<u8> {
    let mut pixels = ART[BACKDROPS * BACKDROP_BYTES..].to_vec();
    if let Some(color) = color {
        for row in pixels.chunks_exact_mut(WIDTH as usize * 4) {
            for rgba in row[..LOGO_SPLIT * 4].chunks_exact_mut(4) {
                rgba[..3].copy_from_slice(&color);
            }
        }
    }
    pixels
}

fn backdrop_pixels(index: u8, blur: u8) -> Vec<u8> {
    let offset = usize::from(index) * BACKDROP_BYTES;
    let mut pixels = ART[offset..offset + BACKDROP_BYTES].to_vec();
    if blur != 0 {
        let radius = usize::from(blur) / 6 + 1;
        let width = WIDTH as usize;
        let height = BACKDROP_HEIGHT as usize;
        let mut scratch = pixels.clone();
        for _ in 0..2 {
            for row in 0..height {
                box_line(&pixels, &mut scratch, row * width, 1, width, radius);
            }
            for column in 0..width {
                box_line(&scratch, &mut pixels, column, width, height, radius);
            }
        }
    }
    pixels
}

/// Sliding window over one row or column, replicating the endpoints.
fn box_line(input: &[u8], output: &mut [u8], offset: usize, stride: usize, len: usize, radius: usize) {
    let at = |index: usize| (offset + index.min(len - 1) * stride) * 4;
    let count = (radius * 2 + 1) as u32;
    let mut sum = [0u32; 3];
    for position in 0..=radius * 2 {
        let start = at(position.saturating_sub(radius));
        for (total, &value) in sum.iter_mut().zip(&input[start..start + 3]) {
            *total += u32::from(value);
        }
    }
    for position in 0..len {
        let start = at(position);
        let leaving = at(position.saturating_sub(radius));
        let arriving = at(position + radius + 1);
        for (channel, total) in sum.iter_mut().enumerate() {
            output[start + channel] = ((*total + count / 2) / count) as u8;
            *total = *total + u32::from(input[arriving + channel]) - u32::from(input[leaving + channel]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_changes_only_background_pixels_and_covers_every_choice() {
        for index in 0..BACKDROPS as u8 {
            let pixels = backdrop_pixels(index, 0);
            let blurred = backdrop_pixels(index, 100);
            assert_eq!(pixels.len(), BACKDROP_BYTES);
            assert_ne!(pixels, blurred);
            assert!(blurred.chunks_exact(4).all(|rgba| rgba[3] == 255));
        }
    }

    #[test]
    fn recoloring_the_wordmark_keeps_its_shape_and_white_letters() {
        let baseline = logo_pixels(None);
        let red = logo_pixels(Some([255, 60, 65]));
        assert_ne!(baseline, red);
        for (i, (base, tinted)) in baseline.chunks_exact(4).zip(red.chunks_exact(4)).enumerate() {
            assert_eq!(base[3], tinted[3]);
            if i % WIDTH as usize >= LOGO_SPLIT {
                assert_eq!(base, tinted);
            }
        }
    }
}
