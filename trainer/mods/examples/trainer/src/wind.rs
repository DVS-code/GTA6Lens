use alloc::{format, vec};
use zrox::menu::{Event, Menu, Page, Row};
use zrox::{Game, Result};
use zrox::__private::rt::engine::extra;

pub const PAGE: u32 = 372;
const SPEEDS: [Option<f32>; 7] = [None, Some(0.0), Some(3.0), Some(8.0), Some(15.0), Some(25.0), Some(40.0)];
const DIRECTIONS: [&str; 9] = ["Game", "North", "North East", "East", "South East", "South", "South West", "West", "North West"];
type Override = (Option<f32>, Option<[f32; 4]>);
static ORIGINAL: zrox::host::Mutex<Option<Override>> = zrox::host::Mutex::new(None);

#[derive(Default)]
struct Selection {
    speed: usize,
    direction: usize,
    custom_speed: Option<f32>,
}
static SELECTION: zrox::host::Mutex<Selection> = zrox::host::Mutex::new(Selection {
    speed: 0,
    direction: 0,
    custom_speed: None,
});

impl Selection {
    fn speed_value(&self) -> Option<f32> {
        self.custom_speed.or(SPEEDS[self.speed])
    }
}

pub fn page() -> Page {
    let selected = SELECTION.lock();
    Page::new(PAGE, "Wind Controls", vec![
        Row::action("Wind Speed").detail(selected.speed_value().map_or_else(|| "Game".into(), |mps| format!("{mps} m/s"))),
        Row::action("Wind Direction").detail(DIRECTIONS[selected.direction]),
        Row::action("Restore Game Wind"),
        Row::action("Custom Wind Speed").description("Enter a speed from 0 to 50 m/s."),
    ])
}

pub fn restore() {
    if let Some((speed, dir)) = ORIGINAL.lock().take() {
        extra::set_wind_speed(speed);
        extra::set_wind_direction(dir);
    }
}

fn apply(speed: Option<f32>, direction: usize) {
    if speed.is_none() && direction == 0 {
        restore();
        return;
    }
    let (previous_speed, previous_direction) = *ORIGINAL.lock().get_or_insert_with(extra::wind_override);
    let direction = direction.checked_sub(1).map(|angle| {
        let radians = (angle as f32 * 45.0).to_radians();
        [-libm::cosf(radians), -libm::sinf(radians), 0.0, 0.0]
    }).or(previous_direction);
    extra::set_wind_speed(speed.or(previous_speed));
    extra::set_wind_direction(direction);
}

pub fn event(g: &Game<'_>, menu: &mut Menu, event: &Event) -> Result<bool> {
    let Event::Selected { page: PAGE, row } = *event else { return Ok(false) };
    let mut selected = SELECTION.lock();
    match row {
        0 => {
            selected.speed = (selected.speed + 1) % SPEEDS.len();
            selected.custom_speed = None;
        }
        1 => selected.direction = (selected.direction + 1) % DIRECTIONS.len(),
        2 => *selected = Selection::default(),
        3 => {
            let initial = selected.speed_value().map_or_else(|| "0".into(), |mps| format!("{mps}"));
            drop(selected);
            g.ask_text("Wind Speed (m/s)", &initial, |g, value| {
                let Some(value) = value else { return Ok(()) };
                let Some(speed) = value.trim().parse::<f32>().ok().filter(|speed| speed.is_finite()) else {
                    crate::say(g, "Enter a finite wind speed");
                    return Ok(());
                };
                let speed = speed.clamp(0.0, 50.0);
                let mut selected = SELECTION.lock();
                selected.custom_speed = Some(speed);
                apply(selected.speed_value(), selected.direction);
                crate::say(g, &format!("Wind speed set to {speed:.2} m/s"));
                Ok(())
            })?;
            menu.close();
            return Ok(true);
        }
        _ => return Ok(false),
    }
    apply(selected.speed_value(), selected.direction);
    drop(selected);
    if let Some(visible) = menu.page_mut() {
        visible.set_rows(page().rows);
    }
    Ok(true)
}
