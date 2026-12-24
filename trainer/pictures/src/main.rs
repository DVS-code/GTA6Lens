// SPDX-License-Identifier: GPL-3.0-or-later
//! The picture part of VITrainer's launcher on its own, for GTA6Lens:
//!
//! ```text
//! vitrainer-pictures --where <game folder> <cache folder>   prints this game's picture folder
//! vitrainer-pictures <game folder> <cache folder>           makes the pictures that are missing
//! ```

mod showroom;

use std::path::PathBuf;

fn main() {
    let mut args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let only_where = args.first().is_some_and(|a| a.as_os_str() == "--where");
    if only_where {
        args.remove(0);
    }
    let [game, cache] = args.as_slice() else {
        println!("vitrainer-pictures [--where] <game folder> <cache folder>");
        std::process::exit(2);
    };
    let dir = match showroom::cache_dir(game, cache) {
        Ok(dir) => dir,
        Err(error) => {
            println!("ERROR {error}");
            std::process::exit(1);
        }
    };
    if only_where {
        println!("OK {}", dir.display());
        return;
    }
    match showroom::prepare(game, &dir) {
        Ok(count) => println!("OK {count} pictures"),
        Err(error) => {
            // What the menu looks for, so it doesn't wait for pictures that won't come.
            let _ = std::fs::write(dir.join("unavailable.txt"), b"unavailable");
            println!("ERROR {error}");
            std::process::exit(1);
        }
    }
}
