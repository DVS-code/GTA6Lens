use alloc::{string::String, vec, vec::Vec};
use zrox::menu::{Menu, Page, Row};
use zrox::{Error, Game, MovieValue, Result};

pub const PAGE: u32 = 325;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Layer {
    name: String,
    order: i32,
    label: Option<String>,
    children: Option<u32>,
}

#[derive(Default)]
struct Snapshot {
    layers: Vec<Layer>,
    scripts: Vec<(u32, u32)>,
}

static LAST: zrox::host::Mutex<Option<Snapshot>> = zrox::host::Mutex::new(None);

fn sample(g: &Game<'_>) -> Snapshot {
    let mut layers: Vec<_> = g
        .game_movies()
        .into_iter()
        .map(|movie| {
            let name = movie.name.to_ascii_lowercase();
            let inspect = ["generic", "shop", "store", "weapon", "inventory", "custom", "menu"]
                .iter()
                .any(|part| name.contains(part));
            let mut label = None;
            let mut children = None;
            if inspect {
                if let Ok(MovieValue::Str(text)) = g.game_movie_get(&movie, "root.currentLabel") {
                    label = Some(text.chars().filter(|c| !c.is_control()).take(96).collect());
                }
                children = match g.game_movie_get(&movie, "root.numChildren") {
                    Ok(MovieValue::Int(count)) => u32::try_from(count).ok(),
                    Ok(MovieValue::UInt(count)) => Some(count),
                    _ => None,
                };
            }
            Layer {
                name: movie.name,
                order: movie.order,
                label,
                children,
            }
        })
        .collect();
    layers.sort_unstable();
    let mut scripts: Vec<_> = g.scripts().iter().map(|script| (script.name_hash(), script.id())).collect();
    scripts.sort_unstable();
    Snapshot { layers, scripts }
}

fn program_name(hash: u32) -> &'static str {
    match hash {
        0x9866_AF61 => "worldshops",
        0xFD01_A51A => "gunshoptutorial",
        _ => "",
    }
}

fn report(previous: &Snapshot, current: &Snapshot) {
    for layer in current.layers.iter().filter(|layer| !previous.layers.contains(layer)) {
        zrox::log!(
            "Ammu-Nation snapshot: UI + {} (order {}, label {:?}, children {:?})",
            layer.name,
            layer.order,
            layer.label,
            layer.children
        );
    }
    for layer in previous.layers.iter().filter(|layer| !current.layers.contains(layer)) {
        zrox::log!(
            "Ammu-Nation snapshot: UI - {} (order {}, label {:?}, children {:?})",
            layer.name,
            layer.order,
            layer.label,
            layer.children
        );
    }
    for &(hash, id) in current.scripts.iter().filter(|script| !previous.scripts.contains(script)) {
        zrox::log!("Ammu-Nation snapshot: script + {:08x} {} (thread {})", hash, program_name(hash), id);
    }
    for &(hash, id) in previous.scripts.iter().filter(|script| !current.scripts.contains(script)) {
        zrox::log!("Ammu-Nation snapshot: script - {:08x} {} (thread {})", hash, program_name(hash), id);
    }
}

pub fn capture(g: &Game<'_>) -> Result<()> {
    let current = sample(g);
    let mut previous = LAST.lock();
    zrox::log!(
        "Ammu-Nation snapshot: {} movies, {} script threads, sample at {} ms",
        current.layers.len(),
        current.scripts.len(),
        g.now_ms()
    );
    report(previous.as_ref().unwrap_or(&Snapshot::default()), &current);
    for &(hash, id) in &current.scripts {
        let name = program_name(hash);
        if !name.is_empty() {
            zrox::log!("Ammu-Nation snapshot: active {name} (thread {id})");
        }
    }
    *previous = Some(current);
    drop(previous);
    super::say(g, "Ammu-Nation snapshot saved to VITrainer.log");
    Ok(())
}

pub fn page() -> Page {
    Page::new(
        PAGE,
        "Ammu-Nation Snapshot",
        vec![
            Row::action("Capture Baseline")
                .description("Use outside the shop. Open the game's attachment screen and press Ctrl+F8 to capture the change."),
            Row::action("Capture In 15 Seconds")
                .description("Open the game's attachment screen before the timer ends. Works with a controller."),
        ],
    )
}

pub fn handle(g: &Game<'_>, menu: &mut Menu, row: usize) -> Result<()> {
    match row {
        0 => {
            *LAST.lock() = None;
            capture(g)?;
        }
        1 => {
            g.after(15_000, capture);
            super::say(g, "Capturing in 15 seconds");
        }
        _ => return Err(Error::InvalidArgument("unknown snapshot action")),
    }
    menu.close();
    Ok(())
}
