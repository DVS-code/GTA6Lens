//! Shared settings for the Larp launch profile. An empty value leaves a renderer setting alone.

pub const FILE_NAME: &str = "RenderProfile.ini";

pub struct Field {
    pub key: &'static str,
    pub title: &'static str,
    pub env: &'static str,
    pub choices: &'static [(&'static str, &'static str)],
}

macro_rules! field {
    ($key:literal, $title:literal, $env:literal, $($value:literal => $label:literal),+ $(,)?) => {
        Field { key: $key, title: $title, env: $env, choices: &[$(($value, $label)),+] }
    };
}

pub const FIELDS: &[Field] = &[
    field!("tuning", "Hardware Auto-Tune", "", "auto" => "On", "stock" => "Off"),
    field!("console", "Console Profile", "", "" => "Series X", "series-s" => "Series S", "auto" => "Auto"),
    field!("rate", "Frame Rate Target", "LARP_FRAME_RATE", "" => "Larp Options", "30" => "30", "40" => "40", "60" => "60"),
    field!("stream", "Game Streaming Budget", "", "" => "Auto Or Larp Options", "default" => "Game Budget", "1500" => "1500 MB", "2000" => "2000 MB", "2500" => "2500 MB", "3000" => "3000 MB", "4000" => "4000 MB"),
    field!("panel", "Native Performance Panel", "LARP_PERF_OVERLAY", "" => "Game Setting", "1" => "On"),
    field!("upscale", "Upscaler", "LARP_UPSCALER", "" => "Game Setting", "off" => "Title Upscaler", "dlss" => "DLSS", "fsr" => "FSR", "dittosr" => "DittoSR"),
    field!("scale", "Upscaler Render Scale", "LARP_UPSCALER_SCALE", "" => "Game Setting", "1" => "Native", "0.77" => "Ultra Quality", "0.667" => "Quality", "0.58" => "Balanced", "0.5" => "Performance", "0.333" => "Ultra Performance"),
    field!("preset", "DLSS Super Resolution Model", "LARP_DLSS_PRESET", "" => "Driver Or Game", "m" => "M", "k" => "K", "j" => "J", "e" => "E"),
    field!("fg", "Native Frame Generation", "LARP_FRAME_GENERATION", "" => "Game Setting", "off" => "Off", "2x" => "2x", "3x" => "3x", "4x" => "4x", "5x" => "5x", "6x" => "6x"),
    field!("fg_backend", "Native Frame Generator", "LARP_FRAME_GENERATOR", "" => "Game Setting", "dlss" => "DLSS", "fsr" => "FSR", "mvfg" => "MVFG", "ditto" => "DittoSR"),
    field!("fg_pacing", "Generated Frame Pacing", "LARP_FG_PACE_MADE", "" => "Game Default", "0" => "Off"),
    field!("reflex", "NVIDIA Reflex", "LARP_REFLEX", "" => "Game Setting", "off" => "Off", "on" => "On", "boost" => "Boost"),
    field!("hdr", "Native HDR10", "LARP_HDR", "" => "Game Setting", "1" => "On", "0" => "Off"),
    field!("display", "Display Mode", "LARP_DISPLAY_MODE", "" => "Game Setting", "borderless" => "Borderless", "fullscreen" => "Fullscreen", "windowed" => "Windowed"),
    field!("cores", "CPU Core Placement", "LARP_CORES", "" => "Game Default", "free" => "Windows Scheduler", "fast" => "Fast Cores", "title" => "Console Masks"),
    field!("governor", "Thread Scheduling Governor", "", "" => "Off", "balanced" => "Balanced", "responsive" => "Responsive"),
    field!("pipeline", "Shader Pipeline Wait", "LARP_PIPELINE_WAIT_MS", "" => "Auto Or Game Default", "4" => "4 ms", "8" => "8 ms", "12" => "12 ms", "16" => "16 ms"),
    field!("preload", "Background Shader Workers", "LARP_PRELOAD_THREADS", "" => "Game Default", "low" => "Low", "medium" => "Medium", "high" => "High", "2" => "2 Workers", "4" => "4 Workers"),
    field!("render_workers", "Render Workers", "LARP_SUBRENDER_WORKERS", "" => "Auto Or Game Default", "5" => "5", "6" => "6", "7" => "7", "8" => "8"),
    field!("staging", "DirectStorage Staging", "LARP_DSTORAGE_STAGING_MB", "" => "Auto Or Game Default", "32" => "32 MB", "64" => "64 MB", "128" => "128 MB", "256" => "256 MB"),
    field!("storage_workers", "DirectStorage Workers", "LARP_DSTORAGE_WORKERS", "" => "Auto Or Game Default", "4" => "4", "6" => "6", "8" => "8"),
    field!("storage_cache", "DirectStorage Cache Limit", "LARP_DSTORAGE_CACHE_GB", "" => "Game Default", "16" => "16 GB", "32" => "32 GB", "64" => "64 GB", "128" => "128 GB"),
    field!("mips", "Retained Texture Budget", "LARP_KEPT_MIPS_MB", "" => "Auto Or Game Default", "512" => "512 MB", "768" => "768 MB", "1024" => "1024 MB", "1536" => "1536 MB"),
    field!("alias", "VRAM Alias Pool", "LARP_ALIAS_SHARE", "" => "Auto Or Game Default", "1" => "Shared", "0" => "Dedicated"),
    field!("audio", "XMA Decode Priority", "LARP_XMA_PRIORITY", "" => "Game Default", "0" => "Normal", "1" => "Above Normal", "2" => "High"),
    field!("audio_ram", "Audio Working Set Lock", "LARP_AUDIO_LOCK", "" => "Game Default", "1" => "On"),
];

#[derive(Clone, Copy, Default)]
pub struct Profile {
    choices: [u8; FIELDS.len()],
}

impl Profile {
    pub fn parse(text: &str) -> Self {
        let mut profile = Self::default();
        for (key, value) in text.lines().filter_map(setting) {
            if let Some(i) = FIELDS.iter().position(|field| field.key == key) {
                if let Some(choice) = FIELDS[i].choices.iter().position(|(v, _)| *v == value) {
                    profile.choices[i] = choice as u8;
                }
            }
        }
        profile
    }

    pub fn get(&self, key: &str) -> &str {
        FIELDS.iter().position(|field| field.key == key).map_or("", |i| self.selected(i).0)
    }

    pub fn selected(&self, i: usize) -> (&'static str, &'static str) {
        FIELDS[i].choices[self.choices[i] as usize]
    }

    pub fn advance(&mut self, i: usize, right: bool) {
        let count = FIELDS[i].choices.len() as u8;
        self.choices[i] = (self.choices[i] + if right { 1 } else { count - 1 }) % count;
    }

    pub fn write(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        for (i, field) in FIELDS.iter().enumerate() {
            if self.choices[i] != 0 {
                writeln!(out, "{}={}", field.key, self.selected(i).0)?;
            }
        }
        Ok(())
    }
}

pub fn setting(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split(['#', ';']).next()?.split_once('=')?;
    Some((key.trim(), value.trim()))
}

pub fn framegen_active(value: &str) -> bool {
    value.strip_suffix('x').unwrap_or(value)
        .parse::<u8>().is_ok_and(|mult| mult > 0)
}
