const TABLE: &[u8] = include_bytes!("customization-labels.bin");
const RECORD: usize = 12;

fn word(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}

/// The official English name and text key for a game item or its native appearance ID.
pub fn archived(hash: u32) -> Option<(u32, &'static str)> {
    let split = 4 + word(TABLE) as usize * RECORD;
    let rows = TABLE[4..split].as_chunks::<RECORD>().0;
    let row = rows.get(rows.binary_search_by_key(&hash, |row| word(row)).ok()?)?;
    let label = word(&row[4..]);
    let text = TABLE.get(split + word(&row[8..]) as usize..)?;
    let end = text.iter().position(|&byte| byte == 0)?;
    Some((label, core::str::from_utf8(&text[..end]).ok()?))
}

pub fn name(g: &zrox::Game<'_>, hash: u32) -> Option<alloc::string::String> {
    g.item_display_name(hash).filter(|text| !text.trim().is_empty())
        .or_else(|| archived(hash).map(|(key, english)| {
            g.text(key).filter(|text| !text.trim().is_empty()).unwrap_or_else(|| english.into())
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_item_database_and_native_mod_labels() {
        assert_eq!(archived(0x0007_8a6c).map(|(_, name)| name), Some("Flexor Red Dot"));
        assert_eq!(archived(0x2aeb_c2ed).map(|(_, name)| name), Some("White"));
        assert_eq!(archived(0x469f_dd01).map(|(_, name)| name), Some("White"));
        assert_eq!(archived(0), None);
    }
}
