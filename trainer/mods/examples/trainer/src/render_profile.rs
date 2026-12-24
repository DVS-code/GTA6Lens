//! The Larp launch profile (written by the launcher). Its menu is gone; the Quick menu's
//! settings profiles still save and restore it with the rest of the settings.
use alloc::string::String;
use zrox::{Error, Game, Result};
use zrox::__private::rt::layout::render_profile::Profile;

fn profile_path(g: &Game<'_>) -> Option<String> {
    g.settings().get("render_profile").filter(|path| !path.is_empty())
}

fn read(g: &Game<'_>) -> Profile {
    profile_path(g)
        .and_then(|path| zrox::host::read_host_file(&path, 8192))
        .map_or_else(Profile::default, |bytes| Profile::parse(&String::from_utf8_lossy(&bytes)))
}

pub fn snapshot(g: &Game<'_>) -> Option<String> {
    profile_path(g)?;
    let mut text = String::new();
    read(g).write(&mut text).ok()?;
    Some(text)
}

pub fn restore(g: &Game<'_>, text: &str) -> Result<()> {
    let Some(path) = profile_path(g) else { return Ok(()) };
    if !zrox::host::write_host_file_atomic(&path, text.as_bytes()) {
        return Err(Error::Io("could not restore the Larp launch profile"));
    }
    Ok(())
}
