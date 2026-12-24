use alloc::{format, string::String, vec, vec::Vec};
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Error, Game, Result, Vec3};

pub const PAGE: u32 = 346;
const RESULTS: u32 = 347;
const PLACE: u32 = 348;
const CATEGORIES: u32 = 352;
const DATA: &str = include_str!("community-locations.txt");

static LAST_TELEPORT: zrox::host::Mutex<Option<(Vec3, f32)>> = zrox::host::Mutex::new(None);

fn position(g: &Game<'_>) -> Result<(Vec3, f32)> {
    let player = g.player()?;
    let mover = player.vehicle()?.map(|v| v.entity()).unwrap_or_else(|| player.entity());
    Ok((mover.position()?, mover.heading()?))
}

pub fn record(g: &Game<'_>, move_player: impl FnOnce() -> Result<()>) -> Result<()> {
    let previous = position(g)?;
    move_player()?;
    *LAST_TELEPORT.lock() = Some(previous);
    Ok(())
}

pub fn undo(g: &Game<'_>) -> Result<()> {
    let (at, heading) = (*LAST_TELEPORT.lock()).ok_or(Error::Refused("there is no teleport to undo"))?;
    super::extras::warp(g, at, Some(heading))?;
    *LAST_TELEPORT.lock() = None;
    Ok(())
}

#[derive(Clone, Copy)]
struct Location {
    id: &'static str,
    x: f32,
    y: f32,
    region: &'static str,
    district: &'static str,
    category: &'static str,
    flags: &'static str,
    name: &'static str,
    area: &'static str,
}

impl Location {
    fn parse(line: &'static str) -> Option<Self> {
        if line.starts_with('#') {
            return None;
        }
        let mut fields = line.split('|');
        let id = fields.next()?;
        let x: f32 = fields.next()?.parse().ok()?;
        let y: f32 = fields.next()?.parse().ok()?;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        fields.next()?; // The supplied catalog contains 2D map positions.
        Some(Self {
            id, x, y,
            region: fields.next()?,
            district: fields.next()?,
            category: fields.next()?,
            flags: fields.next()?,
            name: fields.next()?.trim_matches('"'),
            area: fields.next()?,
        })
    }

    fn key(self) -> String {
        format!("places.exact.{}", self.id)
    }

    fn saved(self, g: &Game<'_>) -> Option<(Vec3, f32)> {
        let value = g.store().get(&self.key())?;
        let mut fields = value.split(',');
        let at = Vec3::new(fields.next()?.parse().ok()?, fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
        let heading: f32 = fields.next()?.parse().ok()?;
        (at.is_finite() && heading.is_finite()).then_some((at, heading))
    }
}

#[derive(Clone, Copy)]
enum View {
    Search,
    Nearby,
    Recent,
    Interiors,
    Region(&'static str),
    Category(&'static str),
}

#[derive(Clone, Copy)]
struct MapCalibration {
    cosine_scale: f64,
    sine_scale: f64,
    offset_x: f64,
    offset_y: f64,
}

impl MapCalibration {
    fn fit(anchors: &[(f64, f64, f64, f64)]) -> Option<Self> {
        if anchors.is_empty() {
            return None;
        }
        let count = anchors.len() as f64;
        let (x, y, target_x, target_y) = anchors.iter().fold((0.0, 0.0, 0.0, 0.0),
            |(ax, ay, bx, by), &(x, y, px, py)| (ax + x, ay + y, bx + px, by + py));
        let (x, y, target_x, target_y) = (x / count, y / count, target_x / count, target_y / count);
        let (mut variance, mut dot, mut cross) = (0.0, 0.0, 0.0);
        for &(a, b, u, v) in anchors {
            let (dx, dy, du, dv) = (a - x, b - y, u - target_x, v - target_y);
            variance += dx * dx + dy * dy;
            dot += dx * du + dy * dv;
            cross += dx * dv - dy * du;
        }
        let (mut cosine_scale, mut sine_scale) = (1.0, 0.0);
        if variance >= count * 250.0 * 250.0 {
            let (c, s) = (dot / variance, cross / variance);
            let scale_sq = c * c + s * s;
            if (0.85 * 0.85..=1.15 * 1.15).contains(&scale_sq) && c > 0.0 && s.abs() <= 0.15 {
                cosine_scale = c;
                sine_scale = s;
            }
        }
        Some(Self {
            cosine_scale,
            sine_scale,
            offset_x: target_x - cosine_scale * x + sine_scale * y,
            offset_y: target_y - sine_scale * x - cosine_scale * y,
        })
    }

    fn adjust(self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (f64::from(x), f64::from(y));
        ((self.cosine_scale * x - self.sine_scale * y + self.offset_x) as f32,
         (self.sine_scale * x + self.cosine_scale * y + self.offset_y) as f32)
    }
}

#[derive(Default)]
pub struct Places {
    catalog: Vec<Location>,
    regions: Vec<&'static str>,
    categories: Vec<&'static str>,
    results: Vec<usize>,
    recent: Vec<usize>,
    current: Option<usize>,
    view: Option<View>,
    calibration: Option<MapCalibration>,
}

impl Places {
    fn calibrate(&mut self, g: &Game<'_>) {
        self.calibration = if g.store().get_bool("places.calibrate").unwrap_or(false) {
            let anchors: Vec<_> = self.catalog.iter().filter_map(|place| {
                let (at, _) = place.saved(g)?;
                let (x, y) = (f64::from(place.x), f64::from(place.y));
                let (px, py) = (f64::from(at.x), f64::from(at.y));
                ((x - px).abs() <= 1500.0 && (y - py).abs() <= 1500.0).then_some((x, y, px, py))
            }).collect();
            MapCalibration::fit(&anchors)
        } else {
            None
        };
    }

    fn approximate(&self, place: Location) -> (f32, f32) {
        self.calibration.map_or((place.x, place.y), |fit| fit.adjust(place.x, place.y))
    }

    pub fn page(&mut self, g: &Game<'_>) -> Page {
        if self.catalog.is_empty() {
            self.catalog = DATA.lines().filter_map(Location::parse).collect();
            self.regions = self.catalog.iter().map(|place| place.region).collect();
            self.regions.sort_unstable();
            self.regions.dedup();
            self.categories = self.catalog.iter().map(|place| place.category).collect();
            self.categories.sort_unstable();
            self.categories.dedup();
        }
        self.calibrate(g);
        self.root_page(g)
    }

    fn root_page(&self, g: &Game<'_>) -> Page {
        let mut rows = vec![
            Row::submenu("Search All Locations").detail(format!("{}", self.catalog.len())),
            Row::submenu("Nearest Locations"),
            Row::submenu("Recent Locations").detail(format!("{}", self.recent.len())),
            Row::submenu("Places With Interiors"),
            Row::submenu("Browse By Category"),
            Row::toggle("Calibrate Community Coordinates", g.store().get_bool("places.calibrate").unwrap_or(false))
                .description("Uses your exact saved locations to improve approximate destinations."),
        ];
        rows.extend(self.regions.iter().map(|region| Row::submenu(*region)));
        Page::new(PAGE, "Community Locations", rows)
    }

    fn result_rows(&mut self, g: &Game<'_>, query: &str) -> Vec<Row> {
        let view = self.view.unwrap_or(View::Search);
        let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        self.results = match view {
            View::Recent => self.recent.clone(),
            _ => self.catalog.iter().enumerate().filter_map(|(i, p)| {
                let include = match view {
                    View::Region(region) => p.region == region,
                    View::Category(category) => p.category == category,
                    View::Interiors => p.flags.split(',').any(|flag| flag.trim() == "enterable"),
                    _ => true,
                };
                include.then_some(i)
            }).collect(),
        };
        self.results.retain(|&i| {
            if terms.is_empty() {
                return true;
            }
            let p = self.catalog[i];
            let label = format!("{} {} {} {} {}", p.name, p.area, p.region, p.district, p.category).to_lowercase();
            terms.iter().all(|term| label.contains(term.as_str()))
        });
        if matches!(view, View::Nearby) {
            if let Ok((at, _)) = position(g) {
                let calibration = self.calibration;
                let catalog = &self.catalog;
                self.results.sort_by_cached_key(|&i| {
                    let p = catalog[i];
                    let destination = p.saved(g).map_or_else(|| {
                        let (x, y) = calibration.map_or((p.x, p.y), |fit| fit.adjust(p.x, p.y));
                        Vec3::new(x, y, 0.0)
                    }, |(pos, _)| pos);
                    let dx = destination.x - at.x;
                    let dy = destination.y - at.y;
                    // Nonnegative finite distances have the same order as their bit patterns.
                    (dx * dx + dy * dy).to_bits()
                });
            }
            self.results.truncate(30);
        }
        if self.results.is_empty() {
            return vec![Row::action("No Matching Locations")];
        }
        self.results.iter().map(|&i| {
            let p = self.catalog[i];
            Row::submenu(p.name).detail(p.district).description(format!("{} / {}", p.area, p.category))
        }).collect()
    }

    fn place_page(g: &Game<'_>, place: Location) -> Page {
        let saved = place.saved(g).is_some();
        let details = if place.flags.is_empty() {
            format!("{} / {}. Community map coordinates are approximate.", place.area, place.category)
        } else {
            format!("{} / {}. Map flags: {}. Coordinates are approximate.", place.area, place.category, place.flags)
        };
        Page::new(PLACE, place.name, vec![
            Row::action("Teleport Here").detail(if saved { "Saved Position" } else { "Find Ground" }).description(details),
            Row::action("Set Map Waypoint"),
            Row::action("Save Current Position For This Place").description("Uses your current location and heading for future visits."),
            Row::action("Reset To Community Position"),
        ])
    }

    pub fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
        match event {
            Event::Selected { page: PAGE, row } => {
                let (view, title) = match *row {
                    0 => (View::Search, "Search All Locations"),
                    1 => (View::Nearby, "Nearest Locations"),
                    2 => (View::Recent, "Recent Locations"),
                    3 => (View::Interiors, "Places With Interiors"),
                    4 => {
                        menu.push(Page::new(CATEGORIES, "Location Categories",
                            self.categories.iter().map(|&name| Row::submenu(name)).collect()));
                        return Ok(true);
                    }
                    n => match n.checked_sub(6).and_then(|region| self.regions.get(region)) {
                        Some(&region) => (View::Region(region), region),
                        None => return Ok(true),
                    },
                };
                self.view = Some(view);
                menu.push(Page::new(RESULTS, title, self.result_rows(g, "")).with_search());
            }
            Event::Toggled { page: PAGE, row: 5, on } => {
                g.store().set("places.calibrate", *on)?;
                self.calibrate(g);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.root_page(g).rows);
                }
            }
            Event::Selected { page: CATEGORIES, row } => {
                if let Some(&category) = self.categories.get(*row) {
                    self.view = Some(View::Category(category));
                    menu.push(Page::new(RESULTS, category, self.result_rows(g, "")).with_search());
                }
            }
            Event::Search { page: RESULTS, text } => {
                if let Some(page) = menu.page_mut() {
                    page.set_rows(self.result_rows(g, text));
                }
            }
            Event::Selected { page: RESULTS, row } => {
                if let Some(&i) = self.results.get(*row) {
                    self.current = Some(i);
                    menu.push(Self::place_page(g, self.catalog[i]));
                }
            }
            Event::Selected { page: PLACE, row } => {
                let Some(i) = self.current else { return Ok(true) };
                let place = self.catalog[i];
                match row {
                    0 => {
                        record(g, || match place.saved(g) {
                            Some((at, heading)) => super::extras::warp(g, at, Some(heading)),
                            None => {
                                let (x, y) = self.approximate(place);
                                g.player()?.teleport_to_ground(x, y)
                            }
                        })?;
                        self.recent.retain(|&old| old != i);
                        self.recent.insert(0, i);
                        self.recent.truncate(15);
                        if let Some(page) = menu.open_page_mut(PAGE) {
                            page.set_rows(self.root_page(g).rows);
                        }
                        super::say(g, &format!("Traveling To {}", place.name));
                    }
                    1 => {
                        let at = place.saved(g).map_or_else(|| {
                            let (x, y) = self.approximate(place);
                            Vec3::new(x, y, 0.0)
                        }, |(at, _)| at);
                        g.set_waypoint(at)?;
                        super::say(g, "Waypoint Set");
                    }
                    2 => {
                        let (at, heading) = position(g)?;
                        g.store().set(&place.key(), format!("{},{},{},{}", at.x, at.y, at.z, heading))?;
                        self.calibrate(g);
                    }
                    3 => {
                        g.store().remove(&place.key());
                        self.calibrate(g);
                    }
                    _ => return Ok(true),
                }
                if let Some(page) = menu.page_mut() {
                    page.set_rows(Self::place_page(g, place).rows);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
