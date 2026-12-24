//! The clothing and customization browser. The archive supplies item IDs, exact variants,
//! garment slots, labels and fit evidence. The game remains responsible for applying items.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};

use zrox::appearance::Item;
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Game, Model, Result};

use crate::{catalog_data, garment_names, openvi_assets, presets, ward_item_key, wd_tables, CLOTHES, WARDROBE, WARDROBE_ITEM, WARDROBE_LIST};

const GROUP: u32 = 38;
const FILTER: u32 = 39;
/// Clothes & customization > All Clothes: every clothing item in the game.
pub const ALL_CLOTHES: u32 = 475;
/// Clothes & customization > Models Default Clothes: what this model's own looks use.
pub const DEFAULT_CLOTHES: u32 = 476;
/// The clothing groups (hats & eyewear, tops & outfits, bottoms, shoes, accessories).
const CLOTHING_GROUPS: core::ops::RangeInclusive<usize> = 2..=6;
const PAGE_SIZE: usize = 72;
const TATTOOS: usize = 7;
pub const HAIR_COLOR_SLOT: u32 = 0x83bc_550a;
const HAIR_STYLE_SLOT: u32 = 0x864b_03ae;
pub const HAIR_COLOR_KEY: &str = "wardrobe.hair-color";
const GROUPS: [&str; 12] = [
    "Hair",
    "Face & makeup",
    "Hats & eyewear",
    "Tops & outfits",
    "Bottoms",
    "Shoes",
    "Accessories",
    "Tattoos",
    "Body hair",
    "Effects",
    "Body",
    "Other",
];
const GROUP_ORDER: [usize; 12] = [3, 4, 5, 2, 6, 10, 1, 0, 8, 7, 9, 11];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fit {
    #[default]
    Both,
    Male,
    Female,
}

impl Fit {
    const OPTIONS: [Self; 3] = [Self::Both, Self::Male, Self::Female];

    fn matches(self, sex: u8) -> bool {
        match self {
            Self::Both => true,
            Self::Male => sex & 1 != 0,
            Self::Female => sex & 2 != 0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Both => "Both",
            Self::Male => "Male",
            Self::Female => "Female",
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub item: Item,
    pub slot: u32,
    pub label: String,
    pub source: Option<Model>,
    named: bool,
    drawable: &'static str,
    family: u32,
    color: Option<&'static str>,
    group: usize,
    section: &'static str,
    sex: u8,
    search: String,
}

#[derive(Clone, Copy)]
struct Known {
    slot: u32,
    name: &'static str,
    sex: u8,
}

/// The game's body shape categories (its `bodyshape…` wardrobe categories, by hash, sorted). Each
/// holds values of one shape of the shared body, which men and women alike use: a model built on
/// that body takes any of them, not only the ones its own looks use.
const BODY_SHAPES: [u32; 37] = [
    0x06AC_E83B, 0x0D1E_1E17, 0x0FB7_213C, 0x127B_FC6A, 0x1760_2C9C, 0x19E0_80D1, 0x1BF7_ABF8, 0x1F4B_44FB,
    0x209F_6D73, 0x2F4A_4518, 0x3D02_1A99, 0x4267_DD15, 0x455C_2057, 0x472D_14AF, 0x5CD3_731A, 0x6A11_0F78,
    0x6DD0_C267, 0x7676_01EE, 0x79E3_B7FC, 0x7ADB_761F, 0x7AE5_DD5E, 0x7BEA_1930, 0x8908_2BAE, 0x8B6E_D8A8,
    0x90DC_C65A, 0xA024_7E2D, 0xAF40_1FA6, 0xB9CB_66E9, 0xBD8B_3095, 0xC3F0_FF7D, 0xE52A_2D00, 0xE6DD_D8D7,
    0xE740_422F, 0xF40F_8855, 0xFABD_7980, 0xFC5D_B08D, 0xFEC9_C3CD,
];

/// The game's anatomy categories (`bodygenitals`, `bodynipples`, `bodygenitals2`, `bodynipples2`):
/// settings of the shared body like the shapes, each used by one sex's body only (`true`: the
/// female body). Their values cover the nipples with their areolae, and the genitals.
const ANATOMY: [(u32, bool); 4] = [
    (0x2A7A_13A4, false),
    (0x560B_FB65, true),
    (0xC8BC_4E01, true),
    (0xDC6B_933B, true),
];

/// Jason's and Lucia's own models (adults).
const STORY_MODELS: [u64; 2] = [0xFBF1_DAE4_1545_B75D, 0x6B13_B6B4_3F95_9856];

/// The anatomy category `slot` belongs to (`Some(female)`), if any.
fn anatomy_of(slot: u32) -> Option<bool> {
    ANATOMY.iter().find(|(s, _)| *s == slot).map(|&(_, female)| female)
}

/// Which body's anatomy every value of fits a model (`Some(female)`): one whose own looks use that
/// body's anatomy and that is a confirmed adult (Jason, Lucia, or an adult head the game's data
/// confirms). `None`: only the model's own anatomy values.
fn anatomy_for(model: Model, archive: Option<openvi_assets::ModelAssets>, items: &[Item]) -> Option<bool> {
    let adult = STORY_MODELS.contains(&model.hash()) || crate::npc_body::adult_class(items).is_some();
    if !adult {
        return None;
    }
    let own = |item: Item| {
        openvi_assets::wardrobe_item(item).and_then(|g| anatomy_of(g.slot))
    };
    items.iter().find_map(|&item| own(item)).or_else(|| {
        let assets = archive?;
        openvi_assets::wardrobe().filter(|g| anatomy_of(g.slot).is_some()).find(|g| assets.part(g.item).is_some()).and_then(|g| anatomy_of(g.slot))
    })
}

/// Whether `slot` is one of the body shape categories.
pub fn is_body_shape(slot: u32) -> bool {
    BODY_SHAPES.binary_search(&slot).is_ok()
}

/// Whether a model is built on the shared body (its looks or what it wears use a body shape), so
/// every body shape value fits it.
fn uses_body_shapes(archive: Option<openvi_assets::ModelAssets>, items: &[Item]) -> bool {
    items.iter().any(|&item| openvi_assets::wardrobe_item(item).is_some_and(|g| is_body_shape(g.slot)))
        || archive.is_some_and(|assets| {
            openvi_assets::wardrobe().any(|g| is_body_shape(g.slot) && assets.part(g.item).is_some())
        })
}

fn body_area(name: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    for (words, area) in [
        (&["nipple", "areola"][..], "Nipples & areolae"),
        (&["genital", "groin"], "Genitals"),
        (&["butt", "glute"], "Butt"),
        (&["belly", "stomach", "abdomen", "oblique", "waist"], "Stomach & waist"),
        (&["breast", "chest", "pectoral"], "Chest"),
        (&["hip"], "Hips"),
        (&["thigh", "calf", "leg", "knee"], "Legs"),
        (&["arm", "shoulder", "elbow"], "Arms & shoulders"),
        (&["neck"], "Neck"),
        (&["back"], "Back"),
        (&["height", "build", "full body", "muscle", "weight"], "Build & proportions"),
        (&["skin", "complexion"], "Skin & complexion"),
    ] {
        if words.iter().any(|word| name.contains(word)) {
            return area;
        }
    }
    "Other body settings"
}

fn classify(slot: u32, drawable: &str) -> (usize, &'static str) {
    if drawable.starts_with("hand_") && drawable.contains("_nude") {
        return (10, "Upper body skin");
    }
    if drawable.starts_with("feet_") && drawable.contains("_nude") {
        return (10, "Lower body skin");
    }
    if drawable.starts_with("bodygenitals") {
        return (10, "Genitals");
    }
    if drawable.starts_with("bodynipples") {
        return (10, "Nipples & areolae");
    }
    let table = wd_tables::category(slot).filter(|(name, _)| !name.starts_with("Category ") && !name.contains(" ? "));
    if table.is_none() {
        if let Some((_, group, section)) = crate::garment_names::category(slot) {
            return (group as usize, section);
        }
    }
    let (category, group) = table.or_else(|| wd_tables::category(slot)).unwrap_or(("", 11));
    let group = group as usize;
    match category {
        "Heads" => (1, "Heads & faces"),
        "Eyes" => (1, "Eyes"),
        "Teeth" => (1, "Teeth"),
        "Blood Head" | "Dirtdefinition" => (9, "Blood & dirt"),
        "Loot Bag" => (6, "Bags"),
        "T-Shirt" => (3, "T-shirts"),
        _ if group == 10 => (10, body_area(category)),
        _ if !category.is_empty() && !category.starts_with("Category ") => (group, category),
        _ => (group, OTHER_SECTIONS[group.min(OTHER_SECTIONS.len() - 1)]),
    }
}

/// Where items of a category nobody has named go, by group.
const OTHER_SECTIONS: [&str; 12] = [
    "More hair options", "More face options", "More headwear", "More tops", "More bottoms", "More footwear",
    "More accessories", "More tattoos", "More body hair", "More effects", "More body settings", "More items",
];
/// What one item of such a category is called, by group ("Body Setting 4").
const OTHER_ITEMS: [&str; 12] = [
    "Hair Option", "Face Option", "Headwear Option", "Top", "Bottoms", "Footwear",
    "Accessory", "Tattoo", "Body Hair Option", "Effect", "Body Setting", "Wardrobe Option",
];

/// The name an item without a mesh shares with the rest of its category: the category's own name.
fn category_label(slot: u32) -> Option<&'static str> {
    wd_tables::category(slot)
        .map(|(name, _)| match name {
            "Bodygenitals2" => "Genitals",
            "Bodynipples2" => "Nipples",
            "Dirtdefinition" => "Dirt",
            name => name,
        })
        .filter(|name| !name.starts_with("Category ") && !name.contains(" ? "))
        .or_else(|| crate::garment_names::category(slot).map(|(name, _, _)| name))
}

/// True for the layers required to assemble a character's base appearance.
pub fn core_slot(slot: u32, drawable: &str) -> bool {
    core_region(slot, drawable).is_some()
}

pub fn core_region(slot: u32, drawable: &str) -> Option<&'static str> {
    let (_, section) = classify(slot, drawable);
    matches!(
        section,
        "Heads & faces" | "Eyes" | "Teeth" | "Genitals" | "Nipples & areolae" | "Upper body skin" | "Lower body skin"
    )
    .then_some(section)
}

pub fn appearance_required(slot: u32, drawable: &str) -> bool {
    let (group, _) = classify(slot, drawable);
    core_slot(slot, drawable) || matches!(group, 0..=5 | 7 | 8 | 10)
}

pub fn is_clothing(slot: u32, drawable: &str) -> bool {
    matches!(classify(slot, drawable).0, 2..=6)
        && !core_slot(slot, drawable)
        && wd_tables::category(slot).is_none_or(|(name, _)| !matches!(name, "Hands" | "Feet"))
}

/// Slot information for an equipped item, preferring the same model's archived appearance.
pub fn part(g: &Game<'_>, model: Model, item: Item) -> (u32, &'static str) {
    let archived = openvi_assets::model(model)
        .and_then(|assets| assets.part(item))
        .map(|part| (part.slot, part.drawable))
        .or_else(|| openvi_assets::wardrobe_item(item).map(|part| (part.slot, part.drawable)));
    let runtime = g.item_wardrobe_info(item.hash).category;
    archived.map_or((runtime, ""), |(slot, mesh)| (if slot != 0 { slot } else { runtime }, mesh))
}

fn garment_label(garment: openvi_assets::Garment, known: Option<Known>, section: &str) -> String {
    let name = known.map(|k| k.name).or_else(|| wd_tables::item_name(garment.item.hash));
    if let Some(name) = name {
        return readable_name(name);
    }
    let color = wd_tables::word(garment.color);
    let style = wd_tables::word(garment.style);
    let category = wd_tables::category(garment.slot)
        .map(|(label, _)| label)
        .filter(|name| !name.starts_with("Category ") && !name.contains(" ? "))
        .unwrap_or(section);
    let (_, section) = classify(garment.slot, garment.drawable);
    let label = match section {
        "Upper body skin" | "Lower body skin" | "Genitals" | "Nipples & areolae" => section,
        _ => category,
    };
    let mut words = Vec::new();
    if let Some(color) = color {
        words.push(color);
    }
    if let Some(style) = style.filter(|w| !label.to_ascii_lowercase().contains(&w.to_ascii_lowercase())) {
        words.push(style);
    }
    words.push(if label == "Unclassified" { "Wardrobe item" } else { label });
    words.join(" ")
}

fn readable_name(name: &str) -> String {
    let clean = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '#' || c == ' ');
    if clean.is_empty() || clean.contains('_') {
        String::new()
    } else {
        String::from(clean)
    }
}

impl Entry {
    /// The game's colour or print name of this style, if it has one.
    pub fn color(&self) -> Option<&'static str> {
        self.color
    }

    /// Its mesh (file) name.
    pub fn drawable(&self) -> &'static str {
        self.drawable
    }

    fn from_archive(mut garment: openvi_assets::Garment, known: Option<Known>) -> Self {
        if garment.slot == 0 {
            if let Some(known) = known {
                garment.slot = known.slot;
            }
        }
        let (group, section) = classify(garment.slot, garment.drawable);
        let catalog = garment_names::catalog_label(garment.item.hash);
        let official = crate::customization_labels::archived(garment.item.hash).map(|(_, name)| name)
            .filter(|name| catalog.name.is_some() || catalog.style != Some(*name));
        let mesh = crate::garment_names::mesh_label(garment.drawable);
        // Clothing: the garment ("Work Boots 6"), with the game's own name for the version as its
        // style ("Black Leather"): the game names clothing per colour or print, so those names
        // alone listed "Burgundy" or "Black" as if they were garments. Elsewhere the game's own
        // name; else the mesh's; else the catalog's (hair colours, body types); else the
        // category's, shared by all its items (cycled as styles). A category nobody has named
        // gets a numbered name in `Browser::load_catalog`.
        let clothing = (2..=6).contains(&group);
        let (label, style) = match (official, mesh) {
            (Some(name), Some(mesh)) if clothing => (Some(mesh), Some(name)),
            (Some(name), _) => (Some(String::from(name)), None),
            (None, mesh) => (mesh, None),
        };
        let known_category = !section.starts_with("More ") && section != "Other body settings";
        let label = catalog.name.map(String::from).or(label)
            .or_else(|| {
                let name = known.map(|k| k.name).or_else(|| wd_tables::item_name(garment.item.hash))?;
                Some(readable_name(name)).filter(|n| !n.is_empty())
            })
            .or_else(|| (!garment.drawable.is_empty() && known_category).then(|| garment_label(garment, known, section)))
            .or_else(|| category_label(garment.slot).map(String::from))
            .unwrap_or_default();
        let style = catalog.style.or(style).or_else(|| wd_tables::word(garment.color));
        let search = format!("{label} {} {section} {} {}", style.unwrap_or(""), GROUPS[group], garment.drawable)
            .to_ascii_lowercase();
        Self {
            item: garment.item,
            label,
            named: true,
            slot: garment.slot,
            source: garment.source,
            drawable: garment.drawable,
            family: garment.family,
            color: style,
            sex: garment.sex,
            group,
            section,
            search,
        }
    }

    pub fn worn(g: &Game<'_>, model: Model, item: Item) -> Self {
        let (slot, drawable) = part(g, model, item);
        let (group, section) = classify(slot, drawable);
        let archived = openvi_assets::wardrobe_item(item);
        let catalog = garment_names::catalog_label(item.hash);
        let official = if catalog.name.is_none() {
            crate::customization_labels::name(g, item.hash).filter(|name| catalog.style != Some(name.as_str()))
        } else {
            None
        };
        let mesh = crate::garment_names::mesh_label(drawable);
        // As in the catalog: clothing by garment, the game's own name as its style.
        let clothing = (2..=6).contains(&group) && mesh.is_some();
        let style = crate::customization_labels::archived(item.hash).map(|(_, name)| name).filter(|_| clothing);
        let mut label = if let Some(name) = catalog.name {
            String::from(name)
        } else if let (true, Some(mesh)) = (clothing, &mesh) {
            mesh.clone()
        } else if let Some(official) = &official {
            official.clone()
        } else if let Some(mesh) = mesh {
            mesh
        } else if let Some(archived) = archived.filter(|a| !a.drawable.is_empty()) {
            garment_label(archived, None, section)
        } else {
            let (known, named) = crate::wardrobe_label(g, item);
            if named && !known.contains(" #") && !known.contains("(style ") {
                readable_name(&known)
            } else {
                category_label(slot).map_or_else(|| String::from(section), String::from)
            }
        };
        if label.is_empty() {
            label = String::from(section);
        }
        Self {
            item,
            label,
            named: true,
            slot,
            source: None,
            drawable,
            group,
            section,
            family: archived.map_or(item.hash, |a| a.family),
            color: catalog.style.or(style).or_else(|| archived.and_then(|a| wd_tables::word(a.color))),
            sex: 0,
            search: String::new(),
        }
    }

    fn family_key(&self) -> (u32, u32) {
        (self.slot, self.family)
    }

    pub fn is_clothing(&self) -> bool {
        is_clothing(self.slot, self.drawable)
    }

    pub fn is_hairstyle(&self) -> bool {
        self.slot == HAIR_STYLE_SLOT
    }

    /// A part of the body itself (head, eyes, teeth, skin, body shape): never taken off. Hair,
    /// makeup, nails, tattoos and body hair are looks and can be removed like clothing.
    pub fn is_body_part(&self) -> bool {
        core_slot(self.slot, self.drawable) || self.group == 10
    }

    fn row(&self, worn: bool, style: Option<&str>) -> Row {
        self.row_with(if worn { "Equipped" } else { "Not Equipped" }, style)
    }

    fn row_with(&self, state: &str, style: Option<&str>) -> Row {
        let detail = style.map_or_else(|| String::from(state), |style| format!("{style} · {state}"));
        Row::submenu(self.label.clone()).detail(detail).description(self.section)
    }
}

#[derive(Clone, Copy)]
enum List {
    All,
    Section(usize, &'static str),
}

#[derive(Clone, Copy)]
enum ListRow {
    Item(usize),
    /// Take off what is worn in the section.
    Remove,
    Previous,
    Next,
}

#[derive(Default)]
pub struct Browser {
    fit: Fit,
    catalog: Vec<Entry>,
    catalog_items: BTreeSet<(u32, u32)>,
    families: BTreeMap<(u32, u32), Vec<usize>>,
    named_families: BTreeMap<(u32, String), Vec<usize>>,
    row_variants: BTreeMap<usize, usize>,
    groups: Vec<usize>,
    group: usize,
    sections: Vec<&'static str>,
    list: Option<List>,
    page: usize,
    list_rows: Vec<ListRow>,
    worn: Vec<Entry>,
    variants: Vec<Entry>,
    selected_variant: usize,
    selected_label: String,
    hair_palette: Vec<usize>,
    compatible: BTreeSet<(u32, u32)>,
    preview: Option<Entry>,
    /// A list row's style changed (D-pad Left / Right): try the row on again.
    restyled: bool,
    /// What the character wore before the try-on now running (`None`: no try-on).
    committed: Option<Vec<Item>>,
    unfit: BTreeSet<u32>,
    /// The Undo row's detail: the last change and how many there are.
    undo: (Option<String>, usize),
    /// The Redo row's detail: the last undone change and how many there are.
    redo: (Option<String>, usize),
    /// Browsing All Clothes (every clothing item in the game, by the Show filter) rather than the
    /// model's own clothes.
    all: bool,
}

impl Browser {
    pub fn open(&mut self, g: &Game<'_>, source: Option<Model>) -> Page {
        self.ensure_catalog(g);
        self.compatible.clear();
        let Ok(ped) = g.player() else { return self.root() };
        let Ok(actor) = ped.model() else { return self.root() };
        let model = source.unwrap_or(actor);
        let worn = ped.worn_items(g).unwrap_or_default();
        let learned = crate::model_items(g, model);
        let archive = openvi_assets::model(model);
        let known: Vec<Item> = worn.iter().chain(learned.iter()).copied().collect();
        // Every body shape value, not only the model's own, for a model built on the shared body.
        let shaped = uses_body_shapes(archive, &known);
        // Every nipple and genital value of the model's body, for a confirmed adult.
        let anatomy = if shaped { anatomy_for(model, archive, &known) } else { None };
        let mut registered = BTreeMap::new();
        for entry in &self.catalog {
            let shape = shaped && is_body_shape(entry.slot) && entry.drawable.is_empty()
                || anatomy.is_some_and(|female| anatomy_of(entry.slot) == Some(female) && entry.drawable.is_empty());
            if (shape || archive.is_some_and(|a| a.part(entry.item).is_some()))
                && *registered.entry(entry.item.hash).or_insert_with(|| g.item_wardrobe_info(entry.item.hash).exists)
                && (entry.item.variant == openvi_assets::DEFAULT_VARIANT || g.wardrobe_variant_exists(entry.item))
            {
                self.compatible.insert(ward_item_key(entry.item));
            }
        }
        let mut added = false;
        for item in worn.into_iter().chain(learned) {
            let key = ward_item_key(item);
            self.compatible.insert(key);
            if self.catalog_items.insert(key) {
                let mut entry = Entry::worn(g, model, item);
                entry.search = format!("{} {} {}", entry.label, entry.color.unwrap_or(""), entry.section).to_ascii_lowercase();
                self.catalog.push(entry);
                added = true;
            }
        }
        if added {
            self.sort_catalog();
        }
        self.root()
    }

    fn shows(&self, entry: &Entry) -> bool {
        if entry.group == TATTOOS {
            return false;
        }
        if self.all {
            CLOTHING_GROUPS.contains(&entry.group) && entry.is_clothing() && self.fit.matches(entry.sex)
        } else {
            self.compatible.contains(&ward_item_key(entry.item))
        }
    }

    fn ensure_catalog(&mut self, g: &Game<'_>) {
        if self.catalog.is_empty() {
            self.fit = Fit::OPTIONS
                .get(g.store().get("wardrobe.fit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(0))
                .copied()
                .unwrap_or_default();
            self.load_catalog();
        }
    }

    fn load_catalog(&mut self) {
        let mut known = BTreeMap::new();
        for &(hash, slot, _, sex, name) in &catalog_data::WARDROBE {
            let sex = [1, 2, 3][sex as usize];
            known
                .entry(hash)
                .and_modify(|k: &mut Known| k.sex |= sex)
                .or_insert(Known { slot, name, sex });
        }
        let mut archived_ids = BTreeSet::new();
        for item in openvi_assets::wardrobe() {
            self.catalog_items.insert(ward_item_key(item.item));
            archived_ids.insert(item.item.hash);
            self.catalog.push(Entry::from_archive(item, known.get(&item.item.hash).copied()));
        }
        for (hash, data) in known {
            if !archived_ids.contains(&hash) {
                let item = Item {
                    hash,
                    variant: openvi_assets::DEFAULT_VARIANT,
                };
                self.catalog_items.insert(ward_item_key(item));
                self.catalog.push(Entry::from_archive(
                    openvi_assets::Garment {
                        item,
                        slot: data.slot,
                        drawable: "",
                        color: 0,
                        style: 0,
                        sex: data.sex,
                        source: None,
                        family: hash,
                    },
                    Some(data),
                ));
            }
        }
        // Categories nobody has named: "Body Setting 1", "Body Setting 2", ... (one number per
        // category, in hash order), shared by the category's items, which are cycled as styles.
        let mut unnamed: BTreeMap<(usize, u32), usize> = BTreeMap::new();
        for e in self.catalog.iter().filter(|e| e.label.is_empty()) {
            unnamed.entry((e.group, e.slot)).or_insert(0);
        }
        let mut counters = [0usize; GROUPS.len()];
        for (&(group, _), n) in unnamed.iter_mut() {
            counters[group] += 1;
            *n = counters[group];
        }
        for e in self.catalog.iter_mut().filter(|e| e.label.is_empty()) {
            let n = unnamed[&(e.group, e.slot)];
            e.label = format!("{} {n}", OTHER_ITEMS[e.group.min(OTHER_ITEMS.len() - 1)]);
            e.search = format!("{} {} {}", e.label, e.section, GROUPS[e.group]).to_ascii_lowercase();
        }
        self.sort_catalog();
    }

    fn sort_catalog(&mut self) {
        self.catalog.sort_by(|a, b| {
            a.group
                .cmp(&b.group)
                .then_with(|| a.section.cmp(b.section))
                .then_with(|| crate::garage::natural_cmp(&a.label, &b.label))
                .then_with(|| crate::garage::natural_cmp(a.color.unwrap_or(""), b.color.unwrap_or("")))
                .then_with(|| a.search.cmp(&b.search))
                .then_with(|| ward_item_key(a.item).cmp(&ward_item_key(b.item)))
        });
        self.families.clear();
        self.named_families.clear();
        self.row_variants.clear();
        self.hair_palette.clear();
        for (i, item) in self.catalog.iter().enumerate() {
            self.families.entry(item.family_key()).or_default().push(i);
            if item.named {
                self.named_families.entry((item.slot, item.label.clone())).or_default().push(i);
            }
            if item.slot == HAIR_COLOR_SLOT && item.sex == 3 {
                self.hair_palette.push(i);
            }
        }
    }

    fn variants_for(&self, entry: &Entry) -> &[usize] {
        let ids = if entry.named {
            self.named_families.get(&(entry.slot, entry.label.clone()))
        } else {
            self.families.get(&entry.family_key())
        };
        ids.map(Vec::as_slice).unwrap_or(&[])
    }

    /// The wardrobe section the showcase camera frames for this page (`None`: not a wardrobe page).
    pub fn showcase_section(&self, page: u32) -> Option<&'static str> {
        match page {
            WARDROBE | FILTER | CLOTHES | ALL_CLOTHES | DEFAULT_CLOTHES => Some("Full"),
            GROUP => Some(GROUPS[self.group.min(GROUPS.len() - 1)]),
            WARDROBE_LIST => Some(match self.list {
                Some(List::Section(_, section)) => section,
                _ => "Full",
            }),
            WARDROBE_ITEM => Some(self.choice().map_or("Full", |entry| entry.section)),
            _ => None,
        }
    }

    pub fn take_preview(&mut self) -> Option<Entry> {
        self.preview.take()
    }

    fn counts(&self) -> [usize; GROUPS.len()] {
        let mut counts = [0; GROUPS.len()];
        for variants in self.families.values() {
            if let Some(entry) = variants.iter().map(|&i| &self.catalog[i]).find(|e| self.shows(e)) {
                counts[entry.group] += 1;
            }
        }
        counts
    }

    /// The wardrobe page's Undo and Redo rows.
    pub fn undo_rows(&self) -> [Row; 2] {
        let (last, steps) = self.undo.clone();
        let (undone, redo) = self.redo.clone();
        [
            Row::action("Undo Last Change")
                .detail(last.map_or_else(|| String::from("Nothing To Undo"), |label| format!("{label} · {steps} Left")))
                .description("Takes back the last clothing, hair or tattoo change. Press again to keep going back."),
            Row::action("Redo Last Change")
                .detail(undone.map_or_else(|| String::from("Nothing To Redo"), |label| format!("{label} · {redo} Left")))
                .description("Puts back the last change you undid. Press again to keep going forward, as far as you went back."),
        ]
    }

    /// Sets what the Undo and Redo rows show: the last change (and the last undone one) and how
    /// many there are.
    pub fn set_undo(&mut self, last: Option<String>, count: usize, undone: Option<String>, redo: usize) {
        self.undo = (last, count);
        self.redo = (undone, redo);
    }

    /// What is worn of a section's items.
    fn worn_in_section(&self, g: &Game<'_>, section: &str, worn: &[Item]) -> Vec<Item> {
        let Ok(model) = g.player().and_then(|p| p.model()) else { return Vec::new() };
        worn.iter().copied().filter(|&item| {
            let (slot, drawable) = part(g, model, item);
            let (_, here) = classify(slot, drawable);
            here == section && !core_slot(slot, drawable)
        }).collect()
    }

    /// The wardrobe entry a list row shows, in its chosen style.
    fn row_entry(&self, row: usize) -> Option<&Entry> {
        match self.list_rows.get(row).copied()? {
            ListRow::Item(i) => self.catalog.get(self.row_variants.get(&i).copied().unwrap_or(i)),
            _ => None,
        }
    }

    /// What trying on a list row does, against what was worn before the preview (`committed`).
    pub fn try_on_action(&self, g: &Game<'_>, row: usize, committed: &[Item]) -> crate::dressing::Action {
        use crate::dressing::Action;
        match self.list_rows.get(row).copied() {
            Some(ListRow::Item(_)) => {
                let Some(entry) = self.row_entry(row) else { return Action::Nothing };
                if committed.iter().any(|&w| ward_item_key(w) == ward_item_key(entry.item)) {
                    return Action::Details;
                }
                let dye = if entry.is_hairstyle() { self.hair_color(g).map(|e| e.item) } else { None };
                Action::Wear(entry.clone(), dye)
            }
            Some(ListRow::Remove) => match self.list {
                Some(List::Section(_, section)) => {
                    let items = self.worn_in_section(g, section, committed);
                    if items.is_empty() { Action::Nothing } else { Action::Remove(items) }
                }
                _ => Action::Nothing,
            },
            _ => Action::Nothing,
        }
    }


    /// The label for keeping a list row ("Wore Black Fedora").
    pub fn try_on_label(&self, row: usize) -> String {
        match (self.list_rows.get(row).copied(), self.row_entry(row)) {
            (Some(ListRow::Remove), _) => match self.list {
                Some(List::Section(_, section)) => format!("Took off {section}"),
                _ => String::from("Took off items"),
            },
            (_, Some(entry)) => match entry.color {
                Some(style) => format!("Wore {} ({style})", entry.label),
                None => format!("Wore {}", entry.label),
            },
            _ => String::from("Changed clothing"),
        }
    }

    /// Opens the item page of a list row (A on what you already wear).
    pub fn open_row_details(&mut self, g: &Game<'_>, menu: &mut Menu, row: usize, pending: bool) -> Result<()> {
        let Some(entry) = self.row_entry(row).cloned() else { return Ok(()) };
        let label = menu.page().and_then(|p| p.rows.get(row)).map_or_else(|| entry.label.clone(), |r| r.label.clone());
        self.choose(entry, label, false);
        if let Some(page) = self.item_page(g, pending)? {
            menu.push(page);
        }
        Ok(())
    }

    /// Marks the look kept before a try-on, so the list tells kept items from tried-on ones.
    pub fn set_committed(&mut self, committed: Option<Vec<Item>>) {
        self.committed = committed;
    }

    /// The pieces the game wouldn't put on this character (shown as "Doesn't Fit").
    pub fn set_unfit(&mut self, unfit: BTreeSet<u32>) {
        self.unfit = unfit;
    }

    /// The highlighted list row's entry (in its chosen style), for the picture window.
    pub fn row_item(&self, row: usize) -> Option<&Entry> {
        self.row_entry(row)
    }

    /// Whether a list row's style changed since this was last asked.
    pub fn take_restyled(&mut self) -> bool {
        core::mem::take(&mut self.restyled)
    }

    fn root(&mut self) -> Page {
        let [undo, redo] = self.undo_rows();
        let rows = vec![
            undo,
            redo,
            Row::submenu("Camera Settings")
                .description("Turn the customization camera and its movement on or off, and adjust it."),
            Row::submenu("Worn now"),
            Row::submenu("Saved Outfits").description("Save, apply, rename or delete an outfit."),
            Row::submenu("Tattoo Studio"),
            Row::submenu("All Clothes").description("Every clothing item in the game, by category, A-Z."),
            Row::submenu("Models Default Clothes").description("What this model's own looks use: clothes, hair, face, body and more."),
        ];
        Page::new(WARDROBE, "Clothes & customization", rows)
    }

    /// All Clothes (`all`) or Models Default Clothes: a search over just that, then its groups A-Z.
    fn scope_page(&mut self, all: bool) -> Page {
        self.all = all;
        let counts = self.counts();
        self.groups = GROUP_ORDER.into_iter().filter(|&i| counts[i] > 0).collect();
        self.groups.sort_by(|&a, &b| crate::garage::natural_cmp(GROUPS[a], GROUPS[b]));
        let total = counts.iter().sum::<usize>();
        let mut rows = Vec::new();
        if all {
            rows.push(Row::submenu("Show").detail(self.fit.label()).description("Which clothes to list: for men, women or both."));
            rows.push(Row::submenu("Search all items").detail(format!("{total}"))
                .description("Search every clothing item in the game."));
        } else {
            rows.push(Row::submenu("Search all items").detail(format!("{total}"))
                .description("Search only this model's own clothes and customization."));
        }
        rows.extend(self.groups.iter().map(|&i| Row::submenu(GROUPS[i]).detail(format!("{}", counts[i]))));
        if all {
            Page::new(ALL_CLOTHES, "All Clothes", rows)
        } else {
            Page::new(DEFAULT_CLOTHES, "Models Default Clothes", rows)
        }
    }

    /// The first group row of the open scope page.
    fn first_group_row(&self) -> usize {
        if self.all { 2 } else { 1 }
    }

    fn group_page(&mut self, group: usize) -> Page {
        self.group = group;
        let mut sections = BTreeMap::new();
        for variants in self.families.values() {
            if let Some(e) = variants
                .iter()
                .map(|&i| &self.catalog[i])
                .find(|e| e.group == group && self.shows(e))
            {
                *sections.entry(e.section).or_insert(0usize) += 1;
            }
        }
        self.sections = sections.keys().copied().collect();
        let rows = sections.into_iter().map(|(name, n)| Row::submenu(name).detail(format!("{n}"))).collect();
        Page::new(GROUP, GROUPS[group], rows)
    }

    fn list_page(&mut self, g: &Game<'_>, list: List, query: &str) -> Page {
        let query = query.trim().to_ascii_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let id = query.trim_start_matches("0x");
        let hex_query = id.len() >= 4 && id.bytes().all(|b| b.is_ascii_hexdigit());
        let mut families = BTreeSet::new();
        let mut names = BTreeSet::new();
        let matches: Vec<_> = self
            .catalog
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                self.shows(e)
                    && match list {
                        List::All => true,
                        List::Section(group, section) => e.group == group && e.section == section,
                    }
                    && (words.iter().all(|w| e.search.contains(w)) || (hex_query && format!("{:08x}", e.item.hash).contains(id)))
            })
            .filter(|(_, e)| {
                if e.named { names.insert((e.slot, e.label.as_str())) } else { families.insert(e.family_key()) }
            })
            .map(|(i, _)| i)
            .collect();
        let there = matches.len();
        self.page = self.page.min(there.saturating_sub(1) / PAGE_SIZE);
        let start = self.page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(there);
        let worn = g.player().and_then(|p| p.worn_items(g)).unwrap_or_default();
        self.list_rows.clear();
        let mut rows = Vec::new();
        if let List::Section(_, section) = list {
            let worn_here = self.worn_in_section(g, section, &worn).len();
            self.list_rows.push(ListRow::Remove);
            rows.push(Row::action("Remove")
                .detail(if worn_here == 0 { String::from("Nothing Worn") } else { format!("{worn_here} Worn") })
                .description("Takes off everything you wear in this section. Highlight to preview, A to keep."));
        }
        if start > 0 {
            self.list_rows.push(ListRow::Previous);
            rows.push(Row::action("Previous page"));
        }
        if end < there {
            self.list_rows.push(ListRow::Next);
            rows.push(Row::action("Next page").detail(format!("{}–{} of {there}", end + 1, (end + PAGE_SIZE).min(there))));
        }
        for &i in &matches[start..end] {
            let entry = &self.catalog[i];
            self.list_rows.push(ListRow::Item(i));
            let variants: Vec<_> = self.variants_for(entry).iter().copied()
                .filter(|&n| self.shows(&self.catalog[n]) && self.catalog[n].named == entry.named).collect();
            let selected = self.row_variants.get(&i).copied().filter(|n| variants.contains(n)).unwrap_or_else(|| {
                variants.iter().copied().find(|&n| worn.iter().any(|&w| ward_item_key(w) == ward_item_key(self.catalog[n].item))).unwrap_or(i)
            });
            let current = &self.catalog[selected];
            self.row_variants.insert(i, selected);
            let kept = self.committed.as_deref().unwrap_or(&worn);
            let wearing = |items: &[Item]| items.iter().any(|&w| ward_item_key(w) == ward_item_key(current.item));
            let equipped = wearing(kept);
            let trying = !equipped && wearing(&worn);
            let grouped = variants.len() > 1;
            let imported_style = garment_names::catalog_label(current.item.hash).style;
            let position = (grouped && current.color.is_none()).then(|| {
                let at = variants.iter().position(|&n| n == selected).unwrap_or(0) + 1;
                format!("{at}/{}", variants.len())
            });
            let style = if grouped { current.color.or(position.as_deref()) } else { imported_style };
            let state = if self.unfit.contains(&current.item.hash) {
                "Doesn't Fit"
            } else if equipped {
                "Equipped"
            } else if trying {
                "Trying On"
            } else {
                "Not Equipped"
            };
            let mut row = current.row_with(state, style);
            row = if grouped && is_body_shape(current.slot) {
                row.with_horizontal_adjustment(true)
                    .description("Highlight to try it on. D-pad Left / Right: other values of this body shape. A: Wear.")
            } else if grouped {
                row.with_horizontal_adjustment(true)
                    .description("Highlight to try it on. D-pad Left / Right: other styles. A: Wear or Remove.")
            } else {
                row.description("Highlight to try it on. A: Wear or Remove.")
            };
            rows.push(row);
        }
        if rows.is_empty() {
            rows.push(Row::action("No matches").description("Try a shorter name or change the fit filter."));
        }
        let title = match list {
            List::All => "All items",
            List::Section(_, section) => section,
        };
        let mut page = Page::new(WARDROBE_LIST, format!("{title} ({there})"), rows).with_search().with_verbatim_text();
        page.search = Some(query);
        page
    }

    pub fn worn_page(&mut self, g: &Game<'_>) -> Result<Page> {
        self.ensure_catalog(g);
        let me = g.player()?;
        let model = me.model()?;
        self.worn = me.worn_items(g)?.into_iter().map(|item| Entry::worn(g, model, item)).collect();
        self.worn.sort_by(|a, b| {
            a.group
                .cmp(&b.group)
                .then_with(|| a.section.cmp(b.section))
                .then_with(|| a.label.cmp(&b.label))
        });
        let mut rows: Vec<_> = self.worn.iter()
            .map(|e| e.row(true, garment_names::catalog_label(e.item.hash).style)).collect();
        if rows.is_empty() {
            rows.push(Row::action("No worn items reported"));
        }
        Ok(Page::new(CLOTHES, "Worn Now", rows).with_verbatim_text())
    }

    pub fn choice(&self) -> Option<&Entry> {
        self.variants.get(self.selected_variant)
    }

    fn hair_color_index(&self, g: &Game<'_>, worn: &[Item]) -> Option<usize> {
        let saved = g
            .store()
            .get(HAIR_COLOR_KEY)
            .and_then(|v| crate::parse_item_list(&v).first().copied());
        let find = |item: Item| {
            self.hair_palette
                .iter()
                .position(|&i| ward_item_key(item) == ward_item_key(self.catalog[i].item))
        };
        saved.and_then(find).or_else(|| worn.iter().copied().find_map(find))
    }

    pub fn hair_color(&self, g: &Game<'_>) -> Option<Entry> {
        let worn = g.player().and_then(|me| me.worn_items(g)).unwrap_or_default();
        let current = self.hair_color_index(g, &worn)?;
        Some(self.catalog[self.hair_palette[current]].clone())
    }

    pub fn cycle_hair_color(&self, g: &Game<'_>, right: bool) -> Option<Entry> {
        if self.hair_palette.is_empty() || !self.choice()?.is_hairstyle() {
            return None;
        }
        let worn = g.player().and_then(|me| me.worn_items(g)).unwrap_or_default();
        let n = self.hair_palette.len();
        let next = self
            .hair_color_index(g, &worn)
            .map_or(0, |i| (i + if right { 1 } else { n - 1 }) % n);
        Some(self.catalog[self.hair_palette[next]].clone())
    }

    fn choose(&mut self, entry: Entry, label: String, _from_worn: bool) {
        self.variants.clear();
        self.variants = self.variants_for(&entry)
                    .iter()
                    .map(|&i| &self.catalog[i])
                    .filter(|e| self.shows(e))
                    .cloned()
                    .collect();
        self.variants
            .sort_by(|a, b| (a.color, &a.label, ward_item_key(a.item)).cmp(&(b.color, &b.label, ward_item_key(b.item))));
        self.selected_variant = self
            .variants
            .iter()
            .position(|e| ward_item_key(e.item) == ward_item_key(entry.item))
            .unwrap_or_else(|| {
                self.variants.push(entry);
                self.variants.len() - 1
            });
        self.selected_label = label;
    }

    pub fn item_page(&self, g: &Game<'_>, pending: bool) -> Result<Option<Page>> {
        let Some(choice) = self.choice() else { return Ok(None) };
        let worn = g.player()?.worn_items(g)?;
        let has = |items: &[Item]| items.iter().any(|&i| ward_item_key(i) == ward_item_key(choice.item));
        // What was kept before the try-on decides Equipped; what the character shows now, Trying On.
        let present = has(self.committed.as_deref().unwrap_or(&worn));
        let trying = !present && has(&worn);
        let unfit = self.unfit.contains(&choice.item.hash);
        let detail = if unfit {
            "Doesn't Fit"
        } else if present {
            "Equipped"
        } else if trying {
            "Trying On"
        } else if pending {
            "Loading…"
        } else {
            "Not Equipped"
        };
        let remove = if choice.is_body_part() {
            "Body Part"
        } else if present {
            "Equipped"
        } else {
            "Not Equipped"
        };
        let hair = choice.is_hairstyle();
        let adjustable = !pending && if hair { self.hair_palette.len() > 1 } else { self.variants.len() > 1 };
        let style = if hair {
            let dye = self.hair_color_index(g, &worn).map(|index| self.catalog[self.hair_palette[index]].label.as_str());
            match (choice.color, dye) {
                (Some(finish), Some(dye)) => Some(format!("{finish} · {dye}")),
                (finish, dye) => finish.or(dye).map(String::from),
            }
        } else if self.variants.len() > 1 {
            Some(choice.color.map_or_else(
                || format!("{}/{}", self.selected_variant + 1, self.variants.len()),
                String::from,
            ))
        } else {
            garment_names::catalog_label(choice.item.hash).style.map(String::from)
        };
        let with_style = |state: &str| style.as_ref().map_or_else(|| String::from(state), |style| format!("{style} · {state}"));
        let controls = if hair {
            "D-pad Left / Right changes hair color."
        } else if self.variants.len() > 1 {
            "D-pad Left / Right changes the selected style."
        } else {
            ""
        };
        let layering = !pending && crate::looks::can_layer(g, choice, &worn);
        let mut rows = vec![Row::action(if layering { "Wear (Replace)" } else { "Wear" })
            .detail(with_style(detail))
            .with_horizontal_adjustment(adjustable)
            .description(format!("Keeps it on, replacing items in this category. Back without it puts back what you had. {controls}"))];
        if layering {
            rows.push(
                Row::action("Wear (Add On)")
                    .detail(with_style(detail))
                    .with_horizontal_adjustment(adjustable)
                    .description(format!("Keeps equipped clothing layers. {controls}")),
            );
        }
        rows.push(
            Row::action("Remove Item")
                .detail(with_style(remove))
                .with_horizontal_adjustment(adjustable)
                .description(format!("Takes it off, when you wear it. {controls}")),
        );
        Ok(Some(Page::new(WARDROBE_ITEM, self.selected_label.clone(), rows).with_verbatim_text()))
    }

    pub fn refresh(&mut self, g: &Game<'_>, menu: &mut Menu, pending: bool) {
        if !pending {
            if let Some(page) = menu.open_page_mut(CLOTHES) {
                if let Ok(updated) = self.worn_page(g) {
                    page.set_rows(updated.rows);
                }
            }
            if let (Some(list), Some(page)) = (self.list, menu.open_page_mut(WARDROBE_LIST)) {
                let query = page.search.as_deref().unwrap_or("");
                page.set_rows(self.list_page(g, list, query).rows);
            }
        }
        if let Some(page) = menu.open_page_mut(WARDROBE_ITEM) {
            if let Ok(Some(updated)) = self.item_page(g, pending) {
                page.title = updated.title;
                page.set_rows(updated.rows);
            }
        }
    }

    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event, pending: bool) -> Result<bool> {
        match *event {
            // Undo, Redo and Camera Settings: the trainer's.
            Event::Selected { page: WARDROBE, row: 0..=2 } => return Ok(false),
            Event::Selected { page: WARDROBE, row: 3 } => menu.push(self.worn_page(g)?),
            Event::Selected { page: WARDROBE, row: 4 } => menu.push(presets::outfits_page(g)),
            Event::Selected { page: WARDROBE, row: 5 } => menu.push(crate::tattoos::page()),
            Event::Selected { page: WARDROBE, row: 6 } => menu.push(self.scope_page(true)),
            Event::Selected { page: WARDROBE, row: 7 } => menu.push(self.scope_page(false)),
            Event::Selected { page: ALL_CLOTHES, row: 0 } => {
                self.all = true;
                let rows = Fit::OPTIONS
                    .iter()
                    .map(|&fit| Row::action(fit.label()).detail(if fit == self.fit { "Selected" } else { "" }))
                    .collect();
                menu.push(Page::new(FILTER, "Show", rows));
            }
            Event::Selected { page: page @ (ALL_CLOTHES | DEFAULT_CLOTHES), row } => {
                self.all = page == ALL_CLOTHES;
                let first = self.first_group_row();
                if row + 1 == first {
                    self.page = 0;
                    self.list = Some(List::All);
                    menu.push(self.list_page(g, List::All, ""));
                } else if let Some(&group) = row.checked_sub(first).and_then(|i| self.groups.get(i)) {
                    menu.push(self.group_page(group));
                }
            }
            Event::Selected { page: FILTER, row } => {
                if let Some(&fit) = Fit::OPTIONS.get(row) {
                    self.fit = fit;
                    let _ = g.store().set("wardrobe.fit", row);
                    // Stay on the choices (the new one marked); the page under them shows it too.
                    if let Some(page) = menu.page_mut() {
                        for (k, r) in page.rows.iter_mut().enumerate() {
                            r.detail = if k == row { "Selected".into() } else { alloc::string::String::new() };
                        }
                    }
                    let scope = self.scope_page(true).rows;
                    if let Some(page) = menu.open_page_mut(ALL_CLOTHES) {
                        page.set_rows(scope);
                    }
                }
            }
            Event::Selected { page: GROUP, row } => {
                if let Some(&section) = self.sections.get(row) {
                    let list = List::Section(self.group, section);
                    self.list = Some(list);
                    self.page = 0;
                    menu.push(self.list_page(g, list, ""));
                }
            }
            Event::Search {
                page: WARDROBE_LIST,
                ref text,
            } => {
                self.page = 0;
                if let (Some(list), Some(page)) = (self.list, menu.page_mut()) {
                    let updated = self.list_page(g, list, text);
                    page.title = updated.title;
                    page.set_rows(updated.rows);
                }
            }
            Event::Selected { page: WARDROBE_LIST, row } => match self.list_rows.get(row).copied() {
                // Kept by the trainer's try-on, which knows what was worn before the preview.
                Some(ListRow::Item(_) | ListRow::Remove) => return Ok(false),
                Some(nav @ (ListRow::Next | ListRow::Previous)) => {
                    self.page = if matches!(nav, ListRow::Previous) {
                        self.page.saturating_sub(1)
                    } else {
                        self.page + 1
                    };
                    if let (Some(list), Some(page)) = (self.list, menu.page_mut()) {
                        let search = page.search.as_deref().unwrap_or("");
                        *page = self.list_page(g, list, search);
                    }
                }
                None => {}
            },
            Event::Adjust { page: WARDROBE_LIST, right } => {
                if pending {
                    return Ok(true);
                }
                let Some(page) = menu.page_mut() else { return Ok(true) };
                let Some(&ListRow::Item(index)) = self.list_rows.get(page.selected()) else { return Ok(true) };
                let variants: Vec<_> = self.variants_for(&self.catalog[index]).iter().copied()
                    .filter(|&n| self.shows(&self.catalog[n]) && self.catalog[n].named == self.catalog[index].named).collect();
                let count = variants.len();
                if count > 1 {
                    let worn = g.player()?.worn_items(g)?;
                    let from = self.row_variants.get(&index).copied().or_else(|| {
                        variants.iter().copied().find(|&n| worn.iter().any(|&w| ward_item_key(w) == ward_item_key(self.catalog[n].item)))
                    }).unwrap_or(index);
                    let at = variants.iter().position(|&n| n == from).unwrap_or(0);
                    let next = variants[(at + if right { 1 } else { count - 1 }) % count];
                    self.row_variants.insert(index, next);
                    self.restyled = true;
                    if let Some(list) = self.list {
                        let query = page.search.clone().unwrap_or_default();
                        page.set_rows(self.list_page(g, list, &query).rows);
                    }
                }
            }
            Event::Selected { page: CLOTHES, row } => {
                if let Some(item) = self.worn.get(row).cloned() {
                    let label = item.label.clone();
                    self.choose(item, label, true);
                    if let Some(page) = self.item_page(g, pending)? {
                        menu.push(page);
                    }
                }
            }
            Event::Adjust {
                page: WARDROBE_ITEM,
                right,
            } => {
                let n = self.variants.len();
                if !pending && n > 1 {
                    self.selected_variant = (self.selected_variant + if right { 1 } else { n - 1 }) % n;
                    self.preview = self.choice().cloned();
                    if let (Some(page), Some(updated)) = (menu.page_mut(), self.item_page(g, false)?) {
                        page.title = updated.title;
                        page.set_rows(updated.rows);
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

pub const DRESSED_NPC: u8 = 0b111;

/// Face, torso clothing, and lower clothing are independently required on modular humans.
pub fn npc_appearance_bits(slot: u32, mesh: &str) -> u8 {
    let (group, area) = classify(slot, mesh);
    if area == "Heads & faces" || mesh.starts_with("head_") {
        return 0b001;
    }
    if mesh.contains("_nude") || mesh.contains("underwear") || !is_clothing(slot, mesh) {
        return 0;
    }
    if group == 3 {
        let full = mesh.starts_with("dress_") || mesh.contains("jumpsuit") || mesh.contains("fullbody")
            || (area.contains("Dress") && !area.contains("Shirt"));
        return if full { 0b110 } else { 0b010 };
    }
    if group == 4 { 0b100 } else { 0 }
}

pub fn is_tattoo(slot: u32, mesh: &str) -> bool {
    classify(slot, mesh).0 == TATTOOS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anatomy_is_grouped_by_area() {
        assert_eq!(classify(0x127b_fc6a, ""), (10, "Butt"));
        assert_eq!(classify(0x79e3_b7fc, ""), (10, "Stomach & waist"));
        assert_eq!(classify(0x560b_fb65, ""), (10, "Nipples & areolae"));
        assert_eq!(classify(0, "hand_fr1_000_nude_cull"), (10, "Upper body skin"));
        assert!(core_slot(0x378a_d10c, ""));
        assert!(!is_clothing(0x560b_fb65, ""));
        assert!(is_clothing(0xb82d_0dba, ""));
    }

    #[test]
    fn modular_spawn_waits_for_faces_and_clothing() {
        for model in [0x6b13_b6b4_3f95_9856, 0xfbf1_dae4_1545_b75d] {
            let assets = openvi_assets::model(Model::from_hash(model)).unwrap();
            assert!((0..assets.outfits as usize).any(|index| {
                assets.look(index).filter_map(|item| assets.part(item)).fold(0, |bits, part| {
                    bits | npc_appearance_bits(part.slot, part.drawable)
                }) == DRESSED_NPC
            }), "{} must have at least one fully dressed look", assets.name);
        }
        assert_eq!(npc_appearance_bits(0, "hand_fr1_000_nude_cull"), 0);
        assert_eq!(npc_appearance_bits(0, "head_fr1_010"), 1);
    }

    #[test]
    fn every_player_item_has_a_name_and_a_category() {
        for model in [0x6b13_b6b4_3f95_9856u64, 0xfbf1_dae4_1545_b75d] {
            let mut browser = Browser::default();
            browser.load_catalog();
            let assets = openvi_assets::model(Model::from_hash(model)).unwrap();
            browser.compatible = browser.catalog.iter().filter(|e| assets.part(e.item).is_some())
                .map(|e| ward_item_key(e.item)).collect();
            for e in browser.catalog.iter().filter(|e| browser.shows(e)) {
                assert!(!e.label.is_empty(), "{:08x} has no name", e.item.hash);
                assert!(!e.label.to_ascii_lowercase().contains("unnamed"), "{}", e.label);
                assert!(!e.section.is_empty() && e.section != "Unclassified", "{} has no category", e.label);
                assert!(!e.label.contains('_'), "{} reads like a raw asset name", e.label);
            }
        }
    }

    #[test]
    fn clothing_is_listed_by_garment_with_the_game_name_as_its_style() {
        let mut browser = Browser::default();
        browser.load_catalog();
        let boots: Vec<_> = browser.catalog.iter().filter(|e| e.drawable == "bootswork_fr1_005_mid_fh_full").collect();
        assert!(boots.iter().any(|e| e.label == "Work Boots 6"));
        assert!(boots.iter().any(|e| e.label == "Ankle Work Boots" && e.color == Some("Black Leather")));
        let shirt = browser.catalog.iter().find(|e| e.item.hash == 0xc04c_0dec).unwrap();
        assert_eq!(shirt.label, "247 Big Chug T-Shirt");
        assert_eq!(shirt.color, Some("Light Pink"));
        assert!(shirt.search.contains("light pink"));
        assert_eq!(shirt.row(true, shirt.color).detail, "Light Pink · Equipped");
    }

    #[test]
    fn fit_filters_keep_shared_items_and_hide_unknowns() {
        for (sex, male, female) in [(0, false, false), (1, true, false), (2, false, true), (3, true, true)] {
            assert!(Fit::Both.matches(sex));
            assert_eq!(Fit::Male.matches(sex), male);
            assert_eq!(Fit::Female.matches(sex), female);
        }
    }

    #[test]
    fn catalog_is_available_before_meeting_any_npc() {
        let mut browser = Browser::default();
        browser.load_catalog();
        assert!(browser.catalog.len() > 100_000);
        assert_eq!(0, browser.counts().iter().sum::<usize>());
        let lucia = openvi_assets::model(Model::from_hash(0x6b13_b6b4_3f95_9856)).unwrap();
        browser.compatible = browser.catalog.iter().filter(|e| lucia.part(e.item).is_some())
            .map(|e| ward_item_key(e.item)).collect();
        let counts = browser.counts();
        assert!(counts[3] > 0 && counts[4] > 0 && counts[10] > 0);
        assert!(counts.iter().sum::<usize>() < browser.catalog.len());
        assert!(browser.catalog.iter().any(|item| item.group == 3 && !browser.shows(item)));
        assert!(browser.catalog.iter().any(|e| e.group == 10 && e.section == "Butt"));
        assert!(browser.catalog.iter().any(|e| e.group == 10 && e.section == "Stomach & waist"));
        assert!(browser.hair_palette.len() > 100);
        assert!(browser.families.values().any(|indices| {
            let Some((&first, rest)) = indices.split_first() else {
                return false;
            };
            let entry = &browser.catalog[first];
            entry.is_clothing() && rest.iter().any(|&i| browser.catalog[i].item.hash != entry.item.hash)
        }));
    }

    #[test]
    fn every_body_shape_fits_models_built_on_the_shared_body() {
        let named = |name: &str| openvi_assets::all_models().into_iter().find(|&m| openvi_assets::model_name(m) == Some(name)).unwrap();
        assert!(BODY_SHAPES.windows(2).all(|w| w[0] < w[1]));
        for name in ["cs_vicki", "cs_mandy", "player_story000_00", "player_story000_01"] {
            assert!(uses_body_shapes(openvi_assets::model(named(name)), &[]), "{name}");
        }
        assert!(!uses_body_shapes(openvi_assets::model(named("crm_dog_shepherdgerman_m_00")), &[]));
        let mut browser = Browser::default();
        browser.load_catalog();
        let shapes: Vec<_> = browser.catalog.iter().filter(|e| is_body_shape(e.slot)).collect();
        assert!(shapes.len() >= 400);
        for e in &shapes {
            assert!(e.drawable.is_empty() && e.group == 10 && e.is_body_part(), "{}", e.label);
            assert!(!e.label.contains('?') && !e.label.starts_with("Body Setting"), "{}", e.label);
            assert!(e.section != "Other body settings", "{}", e.label);
        }
        // Vicki's own looks use one Weight: Butt value; all of them are offered now.
        let vicki = openvi_assets::model(named("cs_vicki")).unwrap();
        let own = shapes.iter().filter(|e| e.slot == 0x7676_01ee && vicki.part(e.item).is_some()).count();
        let all = shapes.iter().filter(|e| e.slot == 0x7676_01ee).count();
        assert!(own < all && all >= 20 && shapes.iter().any(|e| e.slot == 0x127b_fc6a && e.section == "Butt"));
    }

    #[test]
    fn anatomy_values_follow_each_body_and_only_for_adults() {
        let models = openvi_assets::all_models();
        // Every model whose looks use an anatomy category has the body that category belongs to.
        for m in &models {
            let assets = openvi_assets::model(*m).unwrap();
            for g in openvi_assets::wardrobe().filter(|g| anatomy_of(g.slot).is_some()) {
                if assets.part(g.item).is_some() {
                    assert_eq!(anatomy_of(g.slot), Some(assets.fit == 2), "{} {:08x}", assets.name, g.slot);
                }
            }
        }
        let lucia = Model::from_hash(0x6b13_b6b4_3f95_9856);
        let jason = Model::from_hash(0xfbf1_dae4_1545_b75d);
        assert_eq!(anatomy_for(lucia, openvi_assets::model(lucia), &[]), Some(true));
        assert_eq!(anatomy_for(jason, openvi_assets::model(jason), &[]), Some(false));
        // An unconfirmed model gets only its own values.
        let vicki = models.iter().copied().find(|&m| openvi_assets::model_name(m) == Some("cs_vicki")).unwrap();
        assert_eq!(anatomy_for(vicki, openvi_assets::model(vicki), &[]), None);
        let mut browser = Browser::default();
        browser.load_catalog();
        let nipples = browser.catalog.iter().filter(|e| e.slot == 0x560b_fb65).count();
        assert!(nipples >= 8 && browser.catalog.iter().filter(|e| e.slot == 0x2a7a_13a4).count() >= 14);
        assert!(browser.catalog.iter().filter(|e| anatomy_of(e.slot).is_some()).all(|e| e.group == 10 && e.is_body_part()));
    }

    #[test]
    fn all_clothes_lists_every_garment_and_default_clothes_only_the_models() {
        let mut browser = Browser::default();
        browser.load_catalog();
        let lucia = openvi_assets::model(Model::from_hash(0x6b13_b6b4_3f95_9856)).unwrap();
        browser.compatible = browser.catalog.iter().filter(|e| lucia.part(e.item).is_some()).map(|e| ward_item_key(e.item)).collect();
        let own = browser.scope_page(false);
        assert_eq!(own.id, DEFAULT_CLOTHES);
        assert_eq!(own.rows[0].label, "Search all items");
        let own_count = browser.counts().iter().sum::<usize>();
        assert!(browser.groups.contains(&10), "the model's body is among its own");
        let all = browser.scope_page(true);
        assert_eq!((all.id, all.rows[0].label.as_str(), all.rows[1].label.as_str()), (ALL_CLOTHES, "Show", "Search all items"));
        let counts = browser.counts();
        assert!(counts.iter().enumerate().all(|(group, &n)| n == 0 || CLOTHING_GROUPS.contains(&group)));
        assert!(counts.iter().sum::<usize>() > own_count, "every garment in the game, not only Lucia's");
        let names: Vec<_> = all.rows[2..].iter().map(|r| r.label.clone()).collect();
        let mut sorted = names.clone();
        sorted.sort_by(|a, b| crate::garage::natural_cmp(a, b));
        assert_eq!(names, sorted, "groups A-Z");
        let root = browser.root();
        assert_eq!(root.rows[6].label, "All Clothes");
        assert_eq!(root.rows[7].label, "Models Default Clothes");
    }
}
