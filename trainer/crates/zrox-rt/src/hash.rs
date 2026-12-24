//! The game's name hash.
//!
//! Weapons, item definitions and many other game names are keyed by "one-at-a-time" hashing of the
//! lower-cased name (`WEAPON_PISTOL` = `0x1B06D571`). The game's own string hash lower-cases through
//! a table first, so names are case-insensitive; a weapon item's definition hash and the weapon-info
//! hash are this value. Model archetypes use the 64-bit archive name hash.

/// One-at-a-time hash of `s`, ASCII-lower-cased first. Usable in `const` context.
pub const fn joaat(s: &str) -> u32 {
    let b = s.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < b.len() {
        h = h.wrapping_add(b[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// 64-bit GTA VI archive name hash, using the first half of MurmurHash3 x64-128.
pub fn archive_name(name: &str) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;

    fn word(bytes: &[u8]) -> u64 {
        let mut word = [0; 8];
        for (dst, &src) in word.iter_mut().zip(bytes) {
            *dst = if src == b'\\' { b'/' } else { src.to_ascii_lowercase() };
        }
        u64::from_le_bytes(word)
    }

    fn finish(mut n: u64) -> u64 {
        n ^= n >> 33;
        n = n.wrapping_mul(0xff51_afd7_ed55_8ccd);
        n ^= n >> 33;
        n = n.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        n ^ (n >> 33)
    }

    let name = name.split('\0').next().unwrap_or_default().as_bytes();
    let (blocks, tail) = name.as_chunks::<16>();
    let mix_first = |key: u64| key.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let mix_second = |key: u64| key.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    let mut first = 0u64;
    let mut second = 0u64;
    for block in blocks {
        first ^= mix_first(word(&block[..8]));
        first = first.rotate_left(27).wrapping_add(second).wrapping_mul(5).wrapping_add(0x52dc_e729);
        second ^= mix_second(word(&block[8..]));
        second = second.rotate_left(31).wrapping_add(first).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    first ^= mix_first(word(&tail[..tail.len().min(8)]));
    if let Some(high) = tail.get(8..) {
        second ^= mix_second(word(high));
    }
    first ^= u64::from(name.len() as u8);
    second ^= u64::from(name.len() as u8);
    first = first.wrapping_add(second);
    finish(first).wrapping_add(finish(first.wrapping_add(second)))
}

#[cfg(test)]
mod tests {
    use super::joaat;

    #[test]
    fn known_values() {
        assert_eq!(joaat(""), 0);
        assert_eq!(joaat("WEAPON_PISTOL"), 0x1B06_D571);
        assert_eq!(joaat("weapon_pistol"), 0x1B06_D571);
        assert_eq!(joaat("WEAPON_UNARMED"), 0xA271_9263);
        assert_eq!(joaat("weapon"), 0xE68A_4A98);
        // Values the game's weapon tables use (32-bit, case-insensitive).
        for (name, h) in [
            ("WEAPON_CARBINERIFLE", 0x83BF_0278),
            ("WEAPON_ASSAULTRIFLE", 0xBFEF_FF6D),
            ("WEAPON_PUMPSHOTGUN", 0x1D07_3A89),
            ("WEAPON_SMG", 0x2BE6_766B),
            ("WEAPON_KNIFE", 0x99B5_07EA),
            ("WEAPON_MICROSMG", 0x1353_2244),
            ("WEAPON_SNIPERRIFLE", 0x05FC_3C11),
            ("WEAPON_RPG", 0xB1CA_77B1),
            ("WEAPON_GRENADE", 0x93E2_20BD),
            ("WEAPON_MINIGUN", 0x42BF_8A85),
            ("WEAPON_PETROLCAN", 0x34A6_7B97),
            ("WEAPON_FIREEXTINGUISHER", 0x060E_C506),
        ] {
            assert_eq!(joaat(name), h, "{name}");
        }
        const AT_COMPILE_TIME: u32 = joaat("WEAPON_PISTOL");
        assert_eq!(AT_COMPILE_TIME, 0x1B06_D571);
    }
}
