//! A trainer menu in the style of the game's own menus: a vertical list with a title, a subtitle
//! with the position ("3/25"), one highlighted row, toggles with a check box, submenus marked "›",
//! and an optional search field at the top of a page.
//!
//! This module is only the menu's state: it turns key presses into [`Input`], keeps the pages,
//! selection, scrolling and search text, reports what the player chose as [`Event`]s, and
//! describes what to show as a [`View`]. Drawing the view is separate.

use alloc::string::String;
use alloc::vec::Vec;

use zrox_rt::keys::Key;

use crate::{Game, Result};

/// A mod's menu, registered with [`Mod::menu`](crate::Mod::menu). Z-ROX opens and closes the menu
/// with its key, feeds it the player's key presses while it is open, and shows it on screen.
pub trait MenuHandler {
    /// The first page, when the player opens the menu.
    fn open(&mut self, g: &Game<'_>) -> Result<Page>;
    /// Reacts to what the player chose: run something, [`Menu::push`] a page, update rows after a
    /// search, or [`Menu::close`].
    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()>;
    /// Refreshes the open pages when a change from a previous action completes.
    fn refresh(&mut self, _g: &Game<'_>, _menu: &mut Menu) {}
}

/// What the player did in the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Select,
    /// Back one page (closes the menu on the first page).
    Back,
    /// A character typed into the page's search field.
    Char(char),
    /// Deletes the last character of the search field, or goes back if it is empty.
    Erase,
}

impl Input {
    /// The menu input for a key press, if the key means one. Letters, digits, space, `-` (Minus or
    /// NumpadSubtract), `.` (Period or NumpadDecimal) and `,` type into the search field.
    pub fn from_key(key: Key, shift: bool) -> Option<Input> {
        Some(match key {
            Key::Up | Key::Numpad8 => Input::Up,
            Key::Down | Key::Numpad2 => Input::Down,
            Key::Left => Input::Left,
            Key::Right => Input::Right,
            Key::PageUp => Input::PageUp,
            Key::PageDown => Input::PageDown,
            Key::Enter | Key::Numpad5 => Input::Select,
            Key::Escape | Key::Numpad0 => Input::Back,
            Key::Backspace => Input::Erase,
            Key::Space => Input::Char(' '),
            Key::NumpadSubtract => Input::Char('-'),
            Key::NumpadDecimal => Input::Char('.'),
            Key::NumpadAdd => Input::Char('+'),
            Key::NumpadMultiply => Input::Char('*'),
            Key::NumpadDivide => Input::Char('/'),
            Key::Numpad1 => Input::Char('1'),
            Key::Numpad3 => Input::Char('3'),
            Key::Numpad4 => Input::Char('4'),
            Key::Numpad6 => Input::Char('6'),
            Key::Numpad7 => Input::Char('7'),
            Key::Numpad9 => Input::Char('9'),
            k => {
                // The US layout's characters: unshifted, then with Shift.
                let pair = match k {
                    Key::Minus => Some(('-', '_')),
                    Key::Equals => Some(('=', '+')),
                    Key::Comma => Some((',', '<')),
                    Key::Period => Some(('.', '>')),
                    Key::Slash => Some(('/', '?')),
                    Key::Semicolon => Some((';', ':')),
                    Key::Quote => Some(('\'', '"')),
                    Key::LeftBracket => Some(('[', '{')),
                    Key::RightBracket => Some((']', '}')),
                    Key::Backslash => Some(('\\', '|')),
                    Key::Grave => Some(('`', '~')),
                    _ => None,
                };
                if let Some((plain, shifted)) = pair {
                    return Some(Input::Char(if shift { shifted } else { plain }));
                }
                let vk = k.vk();
                match vk {
                    b'0'..=b'9' if shift => Input::Char(b")!@#$%^&*("[(vk - b'0') as usize] as char),
                    b'0'..=b'9' => Input::Char(vk as char),
                    b'A'..=b'Z' => Input::Char(if shift { vk as char } else { vk.to_ascii_lowercase() as char }),
                    _ => return None,
                }
            }
        })
    }
}

/// What a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// Selecting it runs something.
    Action,
    /// Selecting it opens another page.
    Submenu,
    /// An on/off setting, shown with a check box.
    Toggle(bool),
}

/// One row of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    /// Shown on the right of the row (e.g. a vehicle's make).
    pub detail: String,
    pub kind: RowKind,
    /// The row has an action for D-pad or keyboard Left and Right.
    pub horizontal_adjustment: bool,
    /// A horizontal slider's current percentage, if the row is a slider.
    pub slider: Option<u8>,
    /// Shown under the list while the row is highlighted.
    pub description: String,
}

impl Row {
    pub fn action(label: impl Into<String>) -> Self {
        Self::new(label, RowKind::Action)
    }
    pub fn submenu(label: impl Into<String>) -> Self {
        Self::new(label, RowKind::Submenu)
    }
    pub fn toggle(label: impl Into<String>, on: bool) -> Self {
        Self::new(label, RowKind::Toggle(on))
    }
    fn new(label: impl Into<String>, kind: RowKind) -> Self {
        Self {
            label: label.into(),
            detail: String::new(),
            kind,
            horizontal_adjustment: false,
            slider: None,
            description: String::new(),
        }
    }
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
    pub fn with_horizontal_adjustment(mut self, enabled: bool) -> Self {
        self.horizontal_adjustment = enabled;
        self
    }
    pub fn with_slider(mut self, percent: u8) -> Self {
        self.horizontal_adjustment = true;
        self.slider = Some(percent.min(100));
        self
    }
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
}

/// A page: a titled list of rows, optionally with a search field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// Identifies the page to the code that owns the menu.
    pub id: u32,
    pub title: String,
    pub rows: Vec<Row>,
    /// `Some` for a page with a search field (the text typed so far).
    pub search: Option<String>,
    /// A contextual preview for the highlighted item.
    pub preview: Option<Preview>,
    directional_adjustment: bool,
    verbatim_text: bool,
    /// A text field to type into (a prompt): Backspace with nothing left to erase stays on it.
    text_entry: bool,
    selected: usize,
    top: usize,
}

impl Page {
    pub fn new(id: u32, title: impl Into<String>, rows: Vec<Row>) -> Self {
        Self {
            id,
            title: title.into(),
            rows,
            search: None,
            preview: None,
            directional_adjustment: false,
            verbatim_text: false,
            text_entry: false,
            selected: 0,
            top: 0,
        }
    }

    /// Makes the search field a text field to type into: Backspace never leaves the page (Escape
    /// or the page's own rows do).
    pub fn with_text_entry(mut self) -> Self {
        self.search.get_or_insert_with(String::new);
        self.text_entry = true;
        self
    }

    /// Whether Backspace would erase a character here (rather than go back).
    pub fn erases(&self) -> bool {
        self.search.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// Renames what is called `old` to `new`: the page's title and its highlighted row.
    pub fn relabel(&mut self, old: &str, new: &str) {
        if self.title == old {
            self.title = String::from(new);
        }
        if let Some(row) = self.rows.get_mut(self.selected) {
            if row.label == old {
                row.label = String::from(new);
            }
        }
    }

    /// Gives the page a search field.
    pub fn with_search(mut self) -> Self {
        self.search = Some(String::new());
        self
    }

    /// Preserves the spelling and capitalization of labels supplied by the game.
    pub fn with_verbatim_text(mut self) -> Self {
        self.verbatim_text = true;
        self
    }

    /// Routes the four directions to the owner for a single-control editor.
    pub fn with_directional_adjustment(mut self) -> Self {
        self.directional_adjustment = true;
        self
    }

    /// Replaces the rows (e.g. after the search changed), keeping the selection in range.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        self.fit();
    }

    /// Scrolls so the selection is visible and the window is as full as the rows allow.
    fn fit(&mut self) {
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + VISIBLE_ROWS {
            self.top = self.selected + 1 - VISIBLE_ROWS;
        }
        self.top = self.top.min(self.rows.len().saturating_sub(VISIBLE_ROWS));
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Highlights `row` (kept in range) and scrolls to it: a page can open on the current choice.
    pub fn select(&mut self, row: usize) {
        self.selected = row.min(self.rows.len().saturating_sub(1));
        self.fit();
    }

    /// The page, opened on `row`.
    pub fn with_selected(mut self, row: usize) -> Self {
        self.select(row);
        self
    }
}

/// Whether the menu was open at the last tick (for watches that read the controller).
pub static OPEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Whether the menu is open.
pub fn is_open() -> bool {
    OPEN.load(core::sync::atomic::Ordering::Relaxed)
}

/// A message shown above the open menu (the game's own message spot is under the menu), and
/// until when (ms).
static NOTICE: zrox_rt::sys::Mutex<Option<(String, u64)>> = zrox_rt::sys::Mutex::new(None);
/// How long a message stays above the menu.
const NOTICE_MS: u64 = 3500;

/// Shows `text` above the open menu for a few seconds.
pub(crate) fn post_notice(text: &str) {
    *NOTICE.lock() = Some((text.into(), zrox_rt::sys::now_ms() + NOTICE_MS));
}

/// The message still due (taken), for showing it the game's way once the menu has closed.
pub(crate) fn take_notice(now: u64) -> Option<String> {
    NOTICE.lock().take().filter(|(_, until)| now < *until).map(|(text, _)| text)
}

/// The message to show above the menu now, if any.
pub(crate) fn notice(now: u64) -> Option<String> {
    let mut n = NOTICE.lock();
    match &*n {
        Some((text, until)) if now < *until => Some(text.clone()),
        Some(_) => {
            *n = None;
            None
        }
        None => None,
    }
}

/// What the player chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Selected an action or submenu row (`page` id, row index). For a submenu the owner pushes the
    /// next page with [`Menu::push`].
    Selected { page: u32, row: usize },
    /// Flipped a toggle row; the row already shows the new state.
    Toggled { page: u32, row: usize, on: bool },
    /// The search text of a page changed; the owner updates its rows with [`Page::set_rows`].
    Search { page: u32, text: String },
    /// Horizontal adjustment on a page whose handler supports it.
    Adjust { page: u32, right: bool },
    /// A direction pressed on a page that handles its own movement.
    Move { page: u32, direction: Input },
    /// The menu was closed.
    Closed,
}

/// How many rows a page shows at once; more scroll.
pub const VISIBLE_ROWS: usize = 10;
/// The longest search text.
pub const MAX_SEARCH: usize = 40;

/// The menu: a stack of pages, open or closed.
#[derive(Clone, Debug, Default)]
pub struct Menu {
    pages: Vec<Page>,
    /// The pages the last [`Menu::close`] took down, so the runtime can put the menu back where it
    /// was after a text prompt a mod closed it for.
    parked: Vec<Page>,
}

impl Menu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        !self.pages.is_empty()
    }

    pub(crate) fn is_submenu(&self) -> bool {
        self.pages.len() > 1
    }

    /// Opens the menu on `page`, closing whatever was open.
    pub fn open(&mut self, page: Page) {
        self.pages.clear();
        self.pages.push(page);
    }

    pub fn close(&mut self) {
        self.parked = core::mem::take(&mut self.pages);
    }

    /// The pages the last [`Menu::close`] took down (taken: a second call has none).
    pub(crate) fn take_parked(&mut self) -> Vec<Page> {
        core::mem::take(&mut self.parked)
    }

    /// Renames what is called `old` to `new` on the open pages ([`Page::relabel`]).
    pub fn relabel(&mut self, old: &str, new: &str) {
        for page in &mut self.pages {
            page.relabel(old, new);
        }
    }

    /// Opens the menu again on `pages`, as they were.
    pub(crate) fn restore(&mut self, pages: Vec<Page>) {
        if !pages.is_empty() {
            self.pages = pages;
        }
    }

    /// Opens a page on top of the current one.
    pub fn push(&mut self, page: Page) {
        self.pages.push(page);
    }

    /// Goes back to the page under the current one (the first page stays).
    pub fn pop(&mut self) {
        if self.pages.len() > 1 {
            self.pages.pop();
        }
    }

    /// The page being shown.
    pub fn page(&self) -> Option<&Page> {
        self.pages.last()
    }

    pub fn page_mut(&mut self) -> Option<&mut Page> {
        self.pages.last_mut()
    }

    /// The current row, or an editor that handles all four directions, can repeat Left and Right.
    pub(crate) fn can_repeat_horizontal(&self) -> bool {
        self.page().is_some_and(|page| {
            page.directional_adjustment
                || page.rows.get(page.selected).is_some_and(|row| row.horizontal_adjustment)
        })
    }

    /// The open page with this id nearest the top (the shown page or one under it), to update a
    /// row that a later page changed.
    pub fn open_page_mut(&mut self, id: u32) -> Option<&mut Page> {
        self.pages.iter_mut().rev().find(|p| p.id == id)
    }

    /// Applies one input.
    pub fn input(&mut self, input: Input) -> Option<Event> {
        let page = self.pages.last_mut()?;
        let n = page.rows.len();
        match input {
            Input::Up | Input::Down | Input::Left | Input::Right if page.directional_adjustment => {
                return Some(Event::Move { page: page.id, direction: input });
            }
            Input::Up if n > 0 => page.selected = (page.selected + n - 1) % n,
            Input::Down if n > 0 => page.selected = (page.selected + 1) % n,
            Input::Left | Input::Right => return Some(Event::Adjust { page: page.id, right: input == Input::Right }),
            Input::PageUp => page.selected = page.selected.saturating_sub(VISIBLE_ROWS),
            Input::PageDown if n > 0 => page.selected = (page.selected + VISIBLE_ROWS).min(n - 1),
            Input::Select if n > 0 => {
                let (id, row) = (page.id, page.selected);
                let r = &mut page.rows[row];
                return Some(match r.kind {
                    RowKind::Toggle(on) => {
                        r.kind = RowKind::Toggle(!on);
                        Event::Toggled { page: id, row, on: !on }
                    }
                    RowKind::Action | RowKind::Submenu => Event::Selected { page: id, row },
                });
            }
            Input::Char(c) => {
                let search = page.search.as_mut()?;
                if search.chars().count() >= MAX_SEARCH || (c == ' ' && search.is_empty()) {
                    return None;
                }
                search.push(c);
                page.selected = 0;
                page.top = 0;
                return Some(Event::Search { page: page.id, text: search.clone() });
            }
            Input::Erase if page.search.as_ref().is_some_and(|s| !s.is_empty()) => {
                let search = page.search.as_mut()?;
                search.pop();
                page.selected = 0;
                page.top = 0;
                return Some(Event::Search { page: page.id, text: search.clone() });
            }
            Input::Erase if page.text_entry => return None,
            Input::Back | Input::Erase => {
                self.pages.pop();
                return (!self.is_open()).then_some(Event::Closed);
            }
            _ => return None,
        }
        page.fit();
        None
    }

    /// What to draw, or `None` while the menu is closed.
    pub fn view(&self) -> Option<View> {
        let page = self.pages.last()?;
        let end = (page.top + VISIBLE_ROWS).min(page.rows.len());
        let rows = page.rows[page.top..end].to_vec();
        Some(View {
            title: page.title.clone(),
            search: page.search.clone(),
            highlighted: (!rows.is_empty()).then(|| page.selected - page.top),
            position: if page.rows.is_empty() { 0 } else { page.selected + 1 },
            count: page.rows.len(),
            description: page.rows.get(page.selected).map(|r| r.description.clone()).unwrap_or_default(),
            preview: page.preview.clone(),
            verbatim_text: page.verbatim_text,
            rows,
        })
    }
}

/// What the menu shows right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub title: String,
    /// The search field's text, for a page with one.
    pub search: Option<String>,
    /// The visible rows (at most [`VISIBLE_ROWS`]).
    pub rows: Vec<Row>,
    /// Which of `rows` is highlighted.
    pub highlighted: Option<usize>,
    /// The highlighted row's position in the whole page (1-based; 0 when empty) and the row count,
    /// for the "3/25" counter.
    pub position: usize,
    pub count: usize,
    /// The highlighted row's description.
    pub description: String,
    pub preview: Option<Preview>,
    pub verbatim_text: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub title: String,
    pub image: String,
    pub status: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec;

    fn rows(n: usize) -> Vec<Row> {
        (0..n).map(|i| Row::action(format!("row {i}"))).collect()
    }

    #[test]
    fn branded_title_uses_menu_depth_at_every_level() {
        let mut menu = Menu::new();
        menu.open(Page::new(0, "VITrainer", rows(1)));
        assert!(!menu.is_submenu());
        menu.push(Page::new(1, "World", rows(1)));
        assert!(menu.is_submenu());
        menu.push(Page::new(2, "Clear Area", rows(1)));
        assert!(menu.is_submenu());
        menu.push(Page::new(3, "VITrainer", rows(1)));
        assert!(menu.is_submenu(), "a nested page keeps its title even when it matches the brand");
        menu.close();
        let pages = menu.take_parked();
        menu.restore(pages);
        assert!(menu.is_submenu());
        for _ in 0..3 {
            menu.pop();
        }
        assert!(!menu.is_submenu());
    }

    #[test]
    fn horizontal_arrows_adjust_without_moving_the_selection() {
        let mut menu = Menu::default();
        menu.open(Page::new(14, "Wardrobe item", rows(3)));
        assert_eq!(menu.input(Input::from_key(Key::Right, false).unwrap()), Some(Event::Adjust { page: 14, right: true }));
        assert_eq!(menu.input(Input::from_key(Key::Left, false).unwrap()), Some(Event::Adjust { page: 14, right: false }));
        assert_eq!(menu.page().unwrap().selected(), 0);
    }

    #[test]
    fn keys_map_to_inputs() {
        assert_eq!(Input::from_key(Key::Down, false), Some(Input::Down));
        assert_eq!(Input::from_key(Key::Numpad5, false), Some(Input::Select));
        assert_eq!(Input::from_key(Key::B, false), Some(Input::Char('b')));
        assert_eq!(Input::from_key(Key::B, true), Some(Input::Char('B')));
        assert_eq!(Input::from_key(Key::D9, false), Some(Input::Char('9')));
        assert_eq!(Input::from_key(Key::F5, false), None);
        let shifted: alloc::string::String = [Key::D1, Key::D2, Key::D3, Key::D4, Key::D5, Key::D6, Key::D7, Key::D8, Key::D9, Key::D0]
            .iter().filter_map(|&k| match Input::from_key(k, true) { Some(Input::Char(c)) => Some(c), _ => None }).collect();
        assert_eq!(shifted, "!@#$%^&*()");
        for (key, plain, with_shift) in [(Key::Quote, '\'', '"'), (Key::Slash, '/', '?'), (Key::Equals, '=', '+'), (Key::Backslash, '\\', '|'), (Key::Minus, '-', '_')] {
            assert_eq!(Input::from_key(key, false), Some(Input::Char(plain)));
            assert_eq!(Input::from_key(key, true), Some(Input::Char(with_shift)));
        }
    }

    #[test]
    fn a_text_field_keeps_backspace_and_renames_show_at_once() {
        let mut m = Menu::new();
        m.open(Page::new(1, "Saved", alloc::vec![Row::submenu("Outfit 1")]));
        m.push(Page::new(2, "Outfit 1", rows(2)));
        m.push(Page::new(3, "Rename", rows(2)).with_text_entry());
        assert_eq!(m.input(Input::Char('x')), Some(Event::Search { page: 3, text: "x".into() }));
        assert_eq!(m.input(Input::Erase), Some(Event::Search { page: 3, text: String::new() }));
        assert_eq!(m.input(Input::Erase), None);
        assert_eq!(m.page().unwrap().id, 3, "Backspace on an empty text field stays on it");
        m.pop();
        m.relabel("Outfit 1", "Beach");
        assert_eq!(m.page().unwrap().title, "Beach");
        m.pop();
        assert_eq!(m.page().unwrap().rows[0].label, "Beach");
    }

    #[test]
    fn moving_wraps_and_scrolls() {
        let mut m = Menu::new();
        m.open(Page::new(1, "Main", rows(25)));
        assert_eq!(m.input(Input::Up), None);
        let v = m.view().unwrap();
        assert_eq!((v.position, v.count, v.highlighted), (25, 25, Some(9)), "wrapped to the last row");
        assert_eq!(v.rows[0].label, "row 15");
        m.input(Input::Down);
        let v = m.view().unwrap();
        assert_eq!((v.position, v.highlighted, v.rows[0].label.as_str()), (1, Some(0), "row 0"));
        m.input(Input::PageDown);
        m.input(Input::PageDown);
        let v = m.view().unwrap();
        assert_eq!((v.position, v.highlighted), (21, Some(9)));
        m.input(Input::PageDown);
        assert_eq!(m.view().unwrap().position, 25, "page down stops at the end");
    }

    #[test]
    fn select_toggle_and_submenu() {
        let mut m = Menu::new();
        m.open(Page::new(1, "Main", vec![Row::submenu("Spawn vehicle"), Row::toggle("Invincible", false)]));
        assert_eq!(m.input(Input::Select), Some(Event::Selected { page: 1, row: 0 }));
        m.input(Input::Down);
        assert_eq!(m.input(Input::Select), Some(Event::Toggled { page: 1, row: 1, on: true }));
        assert_eq!(m.view().unwrap().rows[1].kind, RowKind::Toggle(true));
        assert_eq!(m.input(Input::Select), Some(Event::Toggled { page: 1, row: 1, on: false }));
    }

    #[test]
    fn search_typing_and_erasing() {
        let mut m = Menu::new();
        m.open(Page::new(1, "Main", rows(3)));
        m.push(Page::new(2, "Spawn vehicle", rows(30)).with_search());
        m.input(Input::Down);
        m.input(Input::Down);
        assert_eq!(m.input(Input::Char(' ')), None, "no leading space");
        assert_eq!(m.input(Input::Char('b')), Some(Event::Search { page: 2, text: "b".into() }));
        assert_eq!(m.view().unwrap().position, 1, "typing returns to the first match");
        assert_eq!(m.input(Input::Char('a')), Some(Event::Search { page: 2, text: "ba".into() }));
        m.page_mut().unwrap().set_rows(rows(2));
        assert_eq!(m.view().unwrap().search.as_deref(), Some("ba"));
        assert_eq!(m.input(Input::Erase), Some(Event::Search { page: 2, text: "b".into() }));
        assert_eq!(m.input(Input::Erase), Some(Event::Search { page: 2, text: String::new() }));
        assert_eq!(m.input(Input::Erase), None, "empty search: back to the first page");
        assert_eq!(m.page().unwrap().id, 1);
        assert_eq!(m.input(Input::Char('x')), None, "the first page has no search field");
        assert_eq!(m.input(Input::Back), Some(Event::Closed));
        assert!(!m.is_open() && m.view().is_none());
    }

    #[test]
    fn empty_pages_and_shrinking_rows() {
        let mut m = Menu::new();
        m.open(Page::new(1, "Spawn vehicle", rows(20)).with_search());
        for _ in 0..15 {
            m.input(Input::Down);
        }
        m.page_mut().unwrap().set_rows(rows(4));
        let v = m.view().unwrap();
        assert_eq!((v.position, v.count, v.highlighted), (4, 4, Some(3)));
        m.page_mut().unwrap().set_rows(Vec::new());
        let v = m.view().unwrap();
        assert_eq!((v.position, v.count, v.highlighted), (0, 0, None));
        assert_eq!(m.input(Input::Select), None);
        assert_eq!(m.input(Input::Down), None);
    }

    #[test]
    fn description_follows_the_highlight() {
        let mut m = Menu::new();
        m.open(Page::new(1, "Main", vec![Row::action("a").description("first"), Row::action("b")]));
        assert_eq!(m.view().unwrap().description, "first");
        m.input(Input::Down);
        assert_eq!(m.view().unwrap().description, "");
    }

    #[test]
    fn closed_menu_ignores_all_inputs() {
        let mut m = Menu::new();
        m.open(Page::new(1, "Main", rows(3)));
        m.push(Page::new(2, "Sub", rows(3)));
        m.close();
        assert!(!m.is_open());
        assert_eq!(m.input(Input::Erase), None);
        assert_eq!(m.input(Input::Back), None);
        assert_eq!(m.input(Input::Select), None);
        assert_eq!(m.input(Input::Down), None);
        assert!(!m.is_open() && m.view().is_none());
    }

    #[test]
    fn directional_editor_keeps_its_save_row_selected() {
        let mut menu = Menu::new();
        menu.open(Page::new(47, "Position", alloc::vec![Row::submenu("Custom")]));
        menu.push(Page::new(48, "Custom Position", alloc::vec![Row::action("Save Position")])
            .with_directional_adjustment());

        for direction in [Input::Up, Input::Down, Input::Left, Input::Right] {
            assert_eq!(menu.input(direction), Some(Event::Move { page: 48, direction }));
        }
        assert_eq!(menu.input(Input::Select), Some(Event::Selected { page: 48, row: 0 }));
        assert_eq!(menu.input(Input::Back), None);
        assert_eq!(menu.input(Input::Right), Some(Event::Adjust { page: 47, right: true }));
    }
}

