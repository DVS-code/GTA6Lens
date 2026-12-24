const DATA: &[u8] = include_bytes!("openvi-vehicle-mods.bin");
const RECORD_SIZE: usize = 12;

fn number(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn record(hash: u32) -> Option<(&'static [u8; RECORD_SIZE], &'static [u8])> {
    let split = 4 + number(DATA) as usize * RECORD_SIZE;
    let records = DATA[4..split].as_chunks::<RECORD_SIZE>().0;
    let index = records.binary_search_by_key(&hash, |row| number(row)).ok()?;
    Some((&records[index], &DATA[split..]))
}

pub fn slot(hash: u32) -> Option<u32> {
    record(hash).map(|(row, _)| number(&row[4..])).filter(|&slot| slot != 0)
}

pub fn name(hash: u32) -> Option<&'static str> {
    let (row, strings) = record(hash)?;
    let rest = strings.get(number(&row[8..]) as usize..)?;
    let len = rest.iter().position(|&b| b == 0)?;
    (len > 0).then(|| core::str::from_utf8(&rest[..len]).ok()).flatten()
}

fn named_record(data: &'static str, hash: u32) -> Option<&'static str> {
    data.lines().find_map(|line| {
        let (key, value) = line.split_once('|')?;
        (u32::from_str_radix(key, 16).ok()? == hash).then_some(value)
    })
}

pub fn shop_slot(hash: u32) -> Option<(&'static str, u8)> {
    let (group, name) = named_record(include_str!("vehicle-shop-slots.txt"), hash)?.split_once('|')?;
    Some((name, group.parse().ok()?))
}

pub fn shop_name(hash: u32) -> Option<&'static str> {
    name(hash).or_else(|| named_record(include_str!("vehicle-shop-names.txt"), hash))
}

pub fn models() -> impl Iterator<Item = &'static str> {
    include_str!("vehicle-models.txt").lines()
}

#[derive(Clone, Copy)]
pub struct Variant {
    pub model: &'static str,
    pub asset: &'static str,
    pub name: &'static str,
}

pub fn variants() -> impl Iterator<Item = Variant> {
    include_str!("vehicle-variants.txt").lines().filter_map(|line| {
        let (model, rest) = line.split_once('|')?;
        let (asset, name) = rest.split_once('|')?;
        Some(Variant { model, asset, name })
    })
}

impl Variant {
    pub fn config(self, model: zrox::Model) -> Option<u32> {
        use zrox::__private::rt::engine::vehicle_supports_variation;
        let base = self.asset.rsplit_once("_preset").map_or(self.asset, |(base, _)| base);
        [self.asset, base].into_iter().map(zrox::hash::joaat)
            .find(|&key| vehicle_supports_variation(model.hash(), key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_records_are_sorted_and_searchable() {
        let count = number(DATA) as usize;
        assert!(count > 1000);
        let rows = DATA[4..4 + count * RECORD_SIZE].as_chunks::<RECORD_SIZE>().0;
        assert!(rows.windows(2).all(|pair| number(&pair[0]) < number(&pair[1])));
        let sample = rows.iter().find(|row| number(&row[4..]) != 0).unwrap();
        assert_eq!(slot(number(sample)), Some(number(&sample[4..])));
        assert_eq!(slot(0), None);
    }
}
