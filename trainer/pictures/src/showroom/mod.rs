//! Builds an install-specific preview cache from the local game files.

mod archive;
mod bcpack;
mod bcn_decode;

use self::archive::TtpfIndex;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use zrox_rt::hash::archive_name;

const TEXTURES: &str = "data/ttdb/ui/ttdb_ui.ttpf";
const NAMES: &str = "data.rpf";
const BLOCK: usize = 128 * 1024;
const SCAN_WINDOW: usize = 8 * 1024 * 1024;
/// The game's large grid pictures: `GRID_SML_L_VEH_<model>` for vehicles, and the same family for
/// whatever else the game shows in grids (each kind after `GRID_SML_L_`).
const TOKEN: &[u8] = b"GRID_SML_L_";
const VEHICLE_TOKEN: &str = "grid_sml_l_veh_";
/// Every other grid picture found, one name per line (the trainer looks pictures up in it).
const PICTURES: &str = "pictures.txt";
const PIXEL_BYTES: usize = (zrox_layout::SHOWROOM_WIDTH * zrox_layout::SHOWROOM_HEIGHT * 4) as usize;

pub fn cache_dir(root: &Path, cache_root: &Path) -> io::Result<PathBuf> {
    let stamp = |file: &str| -> io::Result<String> {
        let meta = fs::metadata(root.join(file))?;
        let modified = meta.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
        Ok(format!("{:x}-{:x}", meta.len(), modified.as_nanos()))
    };
    // v2: the cache also holds the other grid pictures (weapons, clothing...).
    Ok(cache_root.join(format!("v2-{}-{}", stamp(TEXTURES)?, stamp(NAMES)?)))
}

/// Publishes each thumbnail only once its pixels are complete.
fn publish(path: &Path, data: &[u8]) -> io::Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temporary, data)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

pub fn prepare(root: &Path, dir: &Path) -> io::Result<usize> {
    fs::create_dir_all(dir)?;
    let complete = dir.join("ready.txt");
    if let Ok(text) = fs::read_to_string(&complete) {
        if let Ok(count) = text.trim().parse::<usize>() {
            return Ok(count);
        }
    }
    let _ = fs::remove_file(dir.join("unavailable.txt"));
    let invalid = |msg| io::Error::new(io::ErrorKind::InvalidData, msg);
    let index = TtpfIndex::open(&root.join(TEXTURES)).ok_or_else(|| invalid("game texture index could not be read"))?;
    let mut file = File::open(root.join(NAMES))?;
    let len = file.metadata()?.len();
    let mut tokens = BTreeSet::new();
    // The compendium is in this range in 1.0.2.1. Other archive layouts get a bounded full scan.
    scan(&mut file, 0x11D0_0000.min(len), 0x1340_0000.min(len), &mut tokens)?;
    let mut models = match_models(&tokens, &index);
    // The other grid pictures may be listed elsewhere in the archive: one full scan finds them.
    let others = tokens.iter().any(|name| !name.starts_with(VEHICLE_TOKEN));
    if models.len() < 100 || !others {
        scan(&mut file, 0, len, &mut tokens)?;
        models = match_models(&tokens, &index);
    }
    let tables = bcpack::Tables::builtin().map_err(|_| invalid("block compression tables could not be read"))?;
    let mut count = 0;
    for (model, texture) in models {
        let path = dir.join(format!("{model:016x}.rgba"));
        if fs::metadata(&path).is_ok_and(|m| m.len() == PIXEL_BYTES as u64) {
            count += 1;
        } else if let Ok(Some(pixels)) = std::panic::catch_unwind(|| index.decode(texture, &tables)) {
            publish(&path, &pixels)?;
            count += 1;
        }
    }
    // The other grid pictures: `p<key>.rgba` each, with their names listed for the trainer.
    let mut listed = String::new();
    let mut kinds: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for name in tokens.iter().filter(|name| !name.starts_with(VEHICLE_TOKEN)) {
        let kind = name.trim_start_matches("grid_sml_l_").split('_').next().unwrap_or("").to_string();
        let entry = kinds.entry(kind).or_default();
        entry.0 += 1;
        let key = archive_name(name);
        let Some(texture) = index.find_by_key(key) else { continue };
        let path = dir.join(format!("p{key:016x}.rgba"));
        let ready = fs::metadata(&path).is_ok_and(|m| m.len() == PIXEL_BYTES as u64)
            || match std::panic::catch_unwind(|| index.decode(texture, &tables)) {
                Ok(Some(pixels)) => publish(&path, &pixels).is_ok(),
                _ => false,
            };
        if ready {
            entry.1 += 1;
            listed.push_str(name);
            listed.push('\n');
        }
    }
    publish(&dir.join(PICTURES), listed.as_bytes())?;
    let summary: Vec<String> = kinds.iter().map(|(kind, (found, ready))| format!("{kind} {ready}/{found}")).collect();
    publish(&dir.join("pictures-summary.txt"), summary.join("\n").as_bytes())?;
    publish(&complete, count.to_string().as_bytes())?;
    Ok(count)
}

fn match_models(tokens: &BTreeSet<String>, index: &TtpfIndex) -> BTreeMap<u64, usize> {
    let mut exact = BTreeMap::new();
    let mut studio_config = BTreeMap::new();
    for name in tokens {
        let Some(model) = name.strip_prefix(VEHICLE_TOKEN) else { continue };
        let Some(texture) = index.find_by_key(archive_name(name)) else { continue };
        exact.insert(archive_name(model), texture);
        // These suffixes encode a studio paint/equipment preset, not a distinct vehicle model.
        if let Some((base, _)) = model.split_once("_amb_").or_else(|| model.split_once("_preset")) {
            studio_config.entry(archive_name(base)).or_insert(texture);
        }
    }
    studio_config.extend(exact);
    studio_config
}

fn scan(file: &mut File, start: u64, end: u64, tokens: &mut BTreeSet<String>) -> io::Result<()> {
    if start >= end {
        return Ok(());
    }
    let mut inflated = vec![0; BLOCK];
    let mut raw = vec![0; SCAN_WINDOW + BLOCK];
    let mut carry = Vec::new();
    let mut base = start;
    while base < end {
        let len = ((end - base) as usize).min(raw.len());
        file.seek(SeekFrom::Start(base))?;
        file.read_exact(&mut raw[..len])?;
        let limit = len.min(SCAN_WINDOW);
        for i in 0..limit.min(len.saturating_sub(1)) {
            if raw[i] != 0x78 || !matches!(raw[i+1], 0x01 | 0x5e | 0x9c | 0xda) {
                continue;
            }
            let (bytes, result) = zlib_rs::decompress_slice(&mut inflated, &raw[i..len.min(i+BLOCK)], zlib_rs::InflateConfig::default());
            if result != zlib_rs::ReturnCode::Ok || bytes.len() < 64 {
                continue;
            }
            if !carry.is_empty() {
                carry.extend_from_slice(&bytes[..bytes.len().min(128)]);
                collect_tokens(&carry, tokens);
                carry.clear();
            }
            collect_tokens(bytes, tokens);
            if bytes.len() == 65536 {
                carry.extend_from_slice(&bytes[bytes.len()-128..]);
            }
        }
        base += limit as u64;
    }
    Ok(())
}

fn collect_tokens(bytes: &[u8], tokens: &mut BTreeSet<String>) {
    for (at, window) in bytes.windows(TOKEN.len()).enumerate() {
        if window != TOKEN {
            continue;
        }
        let suffix = &bytes[at + TOKEN.len()..];
        let length = suffix.iter().take(97).take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_').count();
        if (1..=96).contains(&length) {
            let name = &bytes[at..at + TOKEN.len() + length];
            if let Ok(name) = std::str::from_utf8(name) {
                tokens.insert(name.to_ascii_lowercase());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a local game install"]
    fn builds_showroom_from_local_game_files() {
        let root = PathBuf::from(std::env::var_os("VITRAINER_TEST_GAME").expect("game directory"));
        let cache_root = PathBuf::from(std::env::var_os("VITRAINER_TEST_CACHE").expect("test cache directory"));
        let dir = cache_dir(&root, &cache_root).unwrap();
        let count = prepare(&root, &dir).unwrap();
        assert!(count > 100, "expected hundreds of vehicle previews, got {count}");
        let samples = [
            archive_name("carbonizzare"), archive_name("astron"), 0x5c47_1045_99aa_0b25,
            archive_name("sultan"), 0xd3a1_9cec_e719_c563,
            archive_name("apc"),
            archive_name("elegy_unique_kellycounty_driftcar_preset1"),
            archive_name("futo_unique_monster_preset1"),
            archive_name("bison1800_police_excon_rarevehicles_preset1"),
        ];
        for model in samples {
            let path = dir.join(format!("{model:016x}.rgba"));
            let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{model:016x}: {error}"));
            assert_eq!(bytes.len(), PIXEL_BYTES);
            assert!(bytes.chunks_exact(4).any(|pixel| pixel[3] == 255 && pixel[0] > 0));
        }
    }
}
