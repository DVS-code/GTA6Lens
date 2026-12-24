//! Model and wardrobe identifiers from the local OpenVI index and its matching archive.
//! tools/index-openvi.mjs generates the three tables below.

use zrox::{appearance::Item, Model};

const MODELS: &[u8] = include_bytes!("openvi-models.bin");
const PARTS: &[u8] = include_bytes!("openvi-parts.bin");
const STRINGS: &[u8] = include_bytes!("openvi-strings.bin");
const WARDROBE: &[u8] = include_bytes!("openvi-wardrobe.bin");
const LOOKS: &[u8] = include_bytes!("openvi-looks.bin");
const LOOK_ITEMS: &[u8] = include_bytes!("openvi-look-items.bin");
const MODEL_BYTES: usize = 28;
const PART_BYTES: usize = 44;
const GARMENT_BYTES: usize = 40;
pub const DEFAULT_VARIANT: u32 = 0x44e2_1c90;

fn number<const N: usize>(row: &[u8], offset: usize) -> [u8; N] {
    row[offset..offset + N].try_into().unwrap()
}

fn text(offset: u32) -> &'static str {
    let bytes = &STRINGS[offset as usize..];
    let len = bytes.iter().position(|&b| b == 0).unwrap();
    core::str::from_utf8(&bytes[..len]).unwrap()
}

#[derive(Clone, Copy)]
pub struct ModelAssets {
    pub name: &'static str,
    pub outfits: u16,
    pub fit: u8,
    first: usize,
    count: usize,
    first_look: usize,
}

pub fn model(model: Model) -> Option<ModelAssets> {
    let (rows, _) = MODELS.as_chunks::<MODEL_BYTES>();
    let row = &rows[rows
        .binary_search_by_key(&model.hash(), |r| u64::from_le_bytes(number(r, 0)))
        .ok()?];
    Some(ModelAssets {
        name: text(u32::from_le_bytes(number(row, 8))),
        first: u32::from_le_bytes(number(row, 12)) as usize,
        count: u32::from_le_bytes(number(row, 16)) as usize,
        outfits: u16::from_le_bytes(number(row, 20)),
        fit: row[22],
        first_look: u32::from_le_bytes(number(row, 24)) as usize,
    })
}

/// Every model in the index (for tests).
#[cfg(test)]
pub fn all_models() -> alloc::vec::Vec<Model> {
    MODELS.as_chunks::<MODEL_BYTES>().0.iter().map(|r| Model::from_hash(u64::from_le_bytes(number(r, 0)))).collect()
}

pub fn model_name(model_id: Model) -> Option<&'static str> {
    Some(model(model_id)?.name)
}

pub struct Part {
    pub slot: u32,
    pub material: u32,
    pub drawable: &'static str,
    pub drawable_id: u64,
    pub albedo: u64,
    pub normal: u64,
}

#[derive(Clone, Copy)]
pub struct Garment {
    pub item: Item,
    pub slot: u32,
    pub drawable: &'static str,
    pub color: u32,
    pub style: u32,
    /// 1 = male, 2 = female, 3 = both, 0 = unknown.
    pub sex: u8,
    pub source: Option<Model>,
    pub family: u32,
}

fn read_item(row: &[u8]) -> Item {
    Item {
        hash: u32::from_le_bytes(number(row, 0)),
        variant: u32::from_le_bytes(number(row, 4)),
    }
}

fn garment(row: &[u8; GARMENT_BYTES]) -> Garment {
    let source = u64::from_le_bytes(number(row, 28));
    Garment {
        item: read_item(row),
        slot: u32::from_le_bytes(number(row, 8)),
        drawable: text(u32::from_le_bytes(number(row, 12))),
        color: u32::from_le_bytes(number(row, 16)),
        style: u32::from_le_bytes(number(row, 20)),
        sex: row[24],
        source: (source != 0).then(|| Model::from_hash(source)),
        family: u32::from_le_bytes(number(row, 36)),
    }
}

pub fn wardrobe() -> impl Iterator<Item = Garment> {
    WARDROBE.as_chunks::<GARMENT_BYTES>().0.iter().map(garment)
}

pub fn wardrobe_item(item: Item) -> Option<Garment> {
    let rows = WARDROBE.as_chunks::<GARMENT_BYTES>().0;
    let variant = if item.variant == 0 { DEFAULT_VARIANT } else { item.variant };
    let at = rows
        .binary_search_by_key(&(item.hash, variant), |r| {
            let i = read_item(r);
            (i.hash, i.variant)
        })
        .ok()?;
    Some(garment(&rows[at]))
}

impl ModelAssets {
    fn look_items(self, look: usize) -> &'static [[u8; 8]] {
        let row = &LOOKS.as_chunks::<12>().0[self.first_look + look];
        let start = u32::from_le_bytes(number(row, 0)) as usize;
        let count = u32::from_le_bytes(number(row, 4)) as usize;
        &LOOK_ITEMS.as_chunks::<8>().0[start..start + count]
    }

    pub fn look(self, index: usize) -> impl Iterator<Item = Item> {
        self.look_items(index).iter().map(|row| read_item(row))
    }

    /// Returns the original recipe most closely matching the captured outfit. A meaningful
    /// overlap is required when repairing an existing look.
    pub fn closest_look(self, saved: &[Item]) -> Option<impl Iterator<Item = Item>> {
        let best = (0..self.outfits as usize)
            .rev()
            .map(|look| {
                let rows = self.look_items(look);
                let matches = rows.iter().map(|r| read_item(r)).filter(|i| saved.contains(i)).count();
                (matches, rows)
            })
            .filter(|(matches, rows)| !rows.is_empty() && (saved.is_empty() || *matches >= 3))
            .max_by_key(|(matches, _)| *matches)?;
        Some(best.1.iter().map(|row| read_item(row)))
    }

    /// An exact item and state match within this model's wardrobe.
    pub fn part(self, item: Item) -> Option<Part> {
        let (rows, _) = PARTS.as_chunks::<PART_BYTES>();
        let rows = &rows[self.first..self.first + self.count];
        let index = rows
            .binary_search_by_key(&(item.hash, item.variant), |r| {
                (u32::from_le_bytes(number(r, 0)), u32::from_le_bytes(number(r, 4)))
            })
            .ok()?;
        let row = &rows[index];
        Some(Part {
            slot: u32::from_le_bytes(number(row, 8)),
            material: u32::from_le_bytes(number(row, 12)),
            drawable: text(u32::from_le_bytes(number(row, 16))),
            drawable_id: u64::from_le_bytes(number(row, 20)),
            albedo: u64::from_le_bytes(number(row, 28)),
            normal: u64::from_le_bytes(number(row, 36)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_live_ped_and_wardrobe_ids_to_exact_archive_records() {
        let lucia = model(Model::from_hash(0x6b13_b6b4_3f95_9856)).unwrap();
        assert_eq!(lucia.name, "player_story000_00");
        assert_eq!(lucia.outfits, 272);
        assert_eq!(lucia.fit, 2);
        assert_eq!(model(Model::from_hash(0xfbf1_dae4_1545_b75d)).unwrap().fit, 1);
        let item = Item {
            hash: 0x07d2_7af3,
            variant: 0x44e2_1c90,
        };
        let part = lucia.part(item).unwrap();
        assert_eq!(part.drawable, "feet_fr1_000_nude_cull");
        assert_eq!(part.albedo, 0x6847_84bd_aaf9_dd3c);
        assert_eq!(part.normal, 0x5091_e86d_e619_6bc3);
        assert!(lucia.part(Item { variant: u32::MAX, ..item }).is_none());
        assert!(model(Model::from_hash(0)).is_none());
    }

    #[test]
    fn recipe_contains_face_and_body_parts() {
        let lucia = model(Model::from_hash(0x6b13_b6b4_3f95_9856)).unwrap();
        let outfit: alloc::vec::Vec<_> = lucia.closest_look(&[]).unwrap().collect();
        let slots: alloc::vec::Vec<_> = outfit.iter().filter_map(|&item| lucia.part(item)).map(|p| p.slot).collect();
        assert!(outfit.len() > 10);
        assert!(slots.contains(&0x378a_d10c), "the first outfit includes the linked head set");
        assert!(slots.contains(&0xea24_b45e), "the first outfit includes the eyes");
    }
}
