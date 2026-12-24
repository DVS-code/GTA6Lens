use alloc::{format, vec, vec::Vec};
use zrox::menu::Row;
use zrox::Game;

pub const PAGE: u32 = 71;
const SNAPSHOT: &str = "VITRAINER_SHVI_SNAPSHOT";

fn current_snapshot(g: &Game<'_>) -> Option<(u32, u32)> {
    let raw = zrox::host::env_var(SNAPSHOT)?;
    parse_snapshot(&raw, g.now_ms())
}

fn parse_snapshot(raw: &str, now: u64) -> Option<(u32, u32)> {
    let mut fields = raw.split(',');
    let millis = fields.next()?.parse::<u64>().ok()?;
    let frame = fields.next()?.parse::<u32>().ok()?;
    let game_ms = fields.next()?.parse::<u32>().ok()?;
    (now.checked_sub(millis)? <= 4_000 && fields.next().is_none()).then_some((frame, game_ms))
}

pub fn rows(g: &Game<'_>) -> Vec<Row> {
    let Some((frame, game_ms)) = current_snapshot(g) else {
        let enabled = zrox::host::env_var("LARP_SHVI").is_some_and(|s| s == "1");
        return vec![
            Row::action("larp Host").detail(if enabled { "Requested" } else { "Disabled" })
                .description("Script Hook VI needs a larp build with its host and LARP_SHVI=1."),
            Row::action("VITrainer .NET Bridge").detail("Waiting")
                .description("A live reading appears when the bundled C# script runs in the game."),
        ];
    };
    vec![
        Row::action("Script Hook VI").detail("Native Calls Active"),
        Row::action("Script Hook VI .NET").detail("Script Active"),
        Row::action("Game Frame").detail(format!("{frame}")),
        Row::action("Game Time").detail(format!("{:.1} s", game_ms as f32 / 1000.0)),
    ]
}

#[cfg(test)]
mod tests {
    use super::parse_snapshot;

    #[test]
    fn only_current_complete_reports_count_as_active() {
        assert_eq!(parse_snapshot("1000,20,3000", 2000), Some((20, 3000)));
        for report in ["1000,20,3000,extra", "3000,20,1", "nonsense", "1000,20"] {
            assert_eq!(parse_snapshot(report, 2000), None);
        }
        assert_eq!(parse_snapshot("1000,20,3000", 5001), None);
    }
}
