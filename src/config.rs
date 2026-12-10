//! The mod's private settings file, `estates.private.ini`, next to the DLL.
//!
//! It holds what must not be published: the byte patterns that find the game's code. The file
//! is never part of the repository (see `.gitignore`).
//!
//! ```text
//! [game]
//! base      = 140000000          # where the game image is mapped
//! timestamp = 6AF783D4           # its PE timestamp and size: the mod does nothing on another build
//! size      = 0B06D000
//!
//! [frame]
//! anchor = BA 78 56 34 12        # a unique instruction near the function's registration
//! target = 48 83 EC 28 ...       # the function's own first bytes (?? is a wildcard)
//! window = 64                    # how far before the anchor the lea of the function may be
//! patch  = on                    # off: find and log only, change nothing
//!
//! [natives]                      # script command ids (found in the game's code at run time)
//! PLAYER_PED_ID = 0123456789ABCDEF
//!
//! [run2]
//! enabled = on                   # F6 read, F7 skip an hour, F8 autosave (see run2.rs)
//!
//! [funcs]                        # game functions by their first bytes (?? is a wildcard); a trailing
//!                                # "@ 1A2B3C" (rva, hex) settles a pattern that matches several places
//! INVENTORY_GET = 48 83 EC 28 ...
//! [globals]                      # NAME = function, offset of a rip-relative disp32, offset after it
//! LOCAL_PLAYER_PED = FIND_PLAYER_PED, 7, B
//! [layout]                       # structure offsets (hex)
//! ENTITY_ID = 10
//! [ids]                          # item and reason hashes (hex)
//! CASH_ITEM = 12345678
//! [run3]
//! enabled = on                   # NumPad 1 read money, 2 take $1, 3 give $1 (see money.rs)
//! [run5]
//! enabled = on                   # Home, Insert, Page Down: read-only look at the script data (see scripts.rs)
//!
//! [run4]
//! enabled = on                   # NumPad 5-9 and 0: teleport, notices, vehicle (see run4.rs)
//!
//! [estates]
//! estates_enabled = on           # the real-estate mod in the game (see estates/settings.rs)
//! ```

use std::collections::HashMap;

use crate::scan::Pattern;

#[derive(Debug, Default)]
pub struct FrameConfig {
    pub anchor: Option<Pattern>,
    pub target: Option<Pattern>,
    pub window: usize,
    pub patch: bool,
}

#[derive(Debug, Default)]
pub struct GameConfig {
    pub base: usize,
    pub timestamp: Option<u32>,
    pub size: Option<u32>,
}

#[derive(Debug, Default)]
pub struct Config {
    pub game: Option<GameConfig>,
    pub frame: Option<FrameConfig>,
    /// Script command name -> id, from `[natives]`.
    pub natives: Vec<(String, u64)>,
    /// `[run2] enabled`: the key-driven experiments.
    pub run2: bool,
    /// `[run3] enabled`: the money experiments.
    pub run3: bool,
    /// `[run4] enabled`: the teleport, notice and vehicle experiments.
    pub run4: bool,
    /// `[run5] enabled`: the read-only script data snapshots (see scripts.rs).
    pub run5: bool,
    /// `[funcs]`: name -> first bytes of a game function.
    pub funcs: Vec<(String, Pattern)>,
    /// Optional rva (from `pattern @ rva`) that picks among several matches of a function pattern.
    pub func_hints: Vec<(String, usize)>,
    /// `[globals]`: name, function name, offset of the disp32, offset of the next instruction.
    pub globals: Vec<(String, String, usize, usize)>,
    /// `[layout]`: structure offsets by name.
    pub layout: HashMap<String, usize>,
    /// `[ids]`: item and reason hashes by name.
    pub ids: HashMap<String, u32>,
    /// `[estates]`: the real-estate mod's own switches (key, value), read by `estates::settings`.
    pub estates: Vec<(String, String)>,
    /// Lines that were not understood, for the log.
    pub notes: Vec<String>,
}

pub fn parse(text: &str) -> Config {
    let mut cfg = Config::default();
    let mut section = String::new();
    let mut frame = FrameConfig {
        window: 64,
        ..FrameConfig::default()
    };
    let mut saw_frame = false;
    let mut game = GameConfig::default();
    let mut saw_game = false;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            cfg.notes.push(format!("line {}: not key = value", n + 1));
            continue;
        };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        if section == "game" {
            saw_game = true;
            let hex = |v: &str| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok();
            match (key.as_str(), hex(value)) {
                ("base", Some(v)) => game.base = v as usize,
                ("timestamp", Some(v)) => game.timestamp = u32::try_from(v).ok(),
                ("size", Some(v)) => game.size = u32::try_from(v).ok(),
                _ => cfg.notes.push(format!("line {}: bad [game] line", n + 1)),
            }
            continue;
        }
        if section == "natives" {
            match u64::from_str_radix(value.trim_start_matches("0x"), 16) {
                Ok(id) => cfg.natives.push((key.to_ascii_uppercase(), id)),
                Err(_) => cfg
                    .notes
                    .push(format!("line {}: {key} is not a hex id", n + 1)),
            }
            continue;
        }
        if section == "estates" {
            cfg.estates.push((key, value.to_string()));
            continue;
        }
        if section == "run2" || section == "run3" || section == "run4" || section == "run5" {
            match key.as_str() {
                "enabled" => {
                    let on = matches!(value.to_ascii_lowercase().as_str(), "on" | "true" | "1");
                    match section.as_str() {
                        "run2" => cfg.run2 = on,
                        "run3" => cfg.run3 = on,
                        "run5" => cfg.run5 = on,
                        _ => cfg.run4 = on,
                    }
                }
                _ => cfg.notes.push(format!("line {}: unknown key {key}", n + 1)),
            }
            continue;
        }
        let name = key.to_ascii_uppercase();
        let hex = |v: &str| u64::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok();
        match section.as_str() {
            "funcs" => {
                let (bytes, hint) = match value.split_once('@') {
                    Some((b, h)) => (
                        b,
                        usize::from_str_radix(h.trim().trim_start_matches("0x"), 16).ok(),
                    ),
                    None => (value, None),
                };
                match Pattern::parse(bytes) {
                    Some(p) => {
                        if let Some(h) = hint {
                            cfg.func_hints.push((name.clone(), h));
                        }
                        cfg.funcs.push((name, p));
                    }
                    None => cfg
                        .notes
                        .push(format!("line {}: {key} is not a byte pattern", n + 1)),
                }
                continue;
            }
            "globals" => {
                let parts: Vec<&str> = value.split(',').map(str::trim).collect();
                match parts.as_slice() {
                    [func, disp, next] => match (hex(disp), hex(next)) {
                        (Some(d), Some(x)) => cfg.globals.push((
                            name,
                            func.to_ascii_uppercase(),
                            d as usize,
                            x as usize,
                        )),
                        _ => cfg.notes.push(format!("line {}: bad offsets", n + 1)),
                    },
                    _ => cfg
                        .notes
                        .push(format!("line {}: expected FUNC, disp, next", n + 1)),
                }
                continue;
            }
            "layout" => {
                match hex(value) {
                    Some(v) => {
                        cfg.layout.insert(name, v as usize);
                    }
                    None => cfg.notes.push(format!("line {}: not a hex offset", n + 1)),
                }
                continue;
            }
            "ids" => {
                match hex(value).and_then(|v| u32::try_from(v).ok()) {
                    Some(v) => {
                        cfg.ids.insert(name, v);
                    }
                    None => cfg
                        .notes
                        .push(format!("line {}: not a 32-bit hex id", n + 1)),
                }
                continue;
            }
            _ => {}
        }
        if section != "frame" {
            cfg.notes
                .push(format!("line {}: unknown section [{section}]", n + 1));
            continue;
        }
        saw_frame = true;
        match key.as_str() {
            "anchor" | "target" => match Pattern::parse(value) {
                Some(p) if key == "anchor" => frame.anchor = Some(p),
                Some(p) => frame.target = Some(p),
                None => cfg
                    .notes
                    .push(format!("line {}: {key} is not a byte pattern", n + 1)),
            },
            "window" => match value.parse::<usize>() {
                Ok(w) if (8..=4096).contains(&w) => frame.window = w,
                _ => cfg
                    .notes
                    .push(format!("line {}: window must be 8 to 4096", n + 1)),
            },
            "patch" => {
                frame.patch = matches!(value.to_ascii_lowercase().as_str(), "on" | "true" | "1")
            }
            _ => cfg.notes.push(format!("line {}: unknown key {key}", n + 1)),
        }
    }
    if saw_frame {
        cfg.frame = Some(frame);
    }
    if saw_game {
        cfg.game = Some(game);
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_frame_section() {
        let c = parse("[frame]\nanchor = BA 01 02 03 04  # note\ntarget = 48 ?? C3\nwindow = 32\npatch = on\n");
        let f = c.frame.unwrap();
        assert!(f.anchor.is_some() && f.target.is_some());
        assert_eq!((f.window, f.patch), (32, true));
        assert!(c.notes.is_empty());
    }

    #[test]
    fn patch_is_off_by_default_and_bad_lines_are_noted() {
        let c =
            parse("[frame]\nanchor = BA 01\nwindow = 3\nbogus = 1\nnot a pair\n[other]\nx = 1\n");
        assert!(!c.frame.unwrap().patch);
        assert_eq!(c.notes.len(), 4, "{:?}", c.notes);
    }

    #[test]
    fn the_estates_section_is_kept_as_lowercase_keys_and_raw_values() {
        let c = parse("[Estates]\nESTATES_ENABLED = On  # note\nmenu_key = F6\n");
        assert_eq!(
            c.estates,
            vec![
                ("estates_enabled".to_string(), "On".to_string()),
                ("menu_key".to_string(), "F6".to_string())
            ]
        );
        assert!(c.notes.is_empty());
    }

    #[test]
    fn reads_the_game_section() {
        let c = parse("[game]\nbase = 140000000\ntimestamp = 0x6AF783D4\nsize = 0B06D000\n");
        let g = c.game.unwrap();
        assert_eq!(
            (g.base, g.timestamp, g.size),
            (0x1_4000_0000, Some(0x6AF7_83D4), Some(0x0B06_D000))
        );
        assert!(c.notes.is_empty(), "{:?}", c.notes);
    }

    #[test]
    fn reads_natives_and_run2() {
        let c =
            parse("[natives]\nplayer_ped_id = 1122334455667788\nBAD = zz\n[run2]\nenabled = on\n");
        assert_eq!(
            c.natives,
            vec![("PLAYER_PED_ID".to_string(), 0x1122_3344_5566_7788)]
        );
        assert!(c.run2);
        assert_eq!(c.notes.len(), 1, "{:?}", c.notes);
        assert!(!parse("[run2]\nenabled = off\n").run2);
    }

    #[test]
    fn reads_functions_globals_layout_and_ids() {
        let c = parse(
            "[funcs]\nget = 48 ?? C3 @ 1A2B\n[globals]\nped = find_ped, 7, B\nbad = x\n[layout]\nentity_id = 10\n[ids]\ncash = 0x12345678\n[run3]\nenabled = on\n",
        );
        assert_eq!(c.funcs.len(), 1);
        assert_eq!(c.funcs[0].0, "GET");
        assert_eq!(c.func_hints, vec![("GET".to_string(), 0x1A2B)]);
        assert_eq!(
            c.globals,
            vec![("PED".to_string(), "FIND_PED".to_string(), 7, 0xB)]
        );
        assert_eq!(c.layout.get("ENTITY_ID"), Some(&0x10));
        assert_eq!(c.ids.get("CASH"), Some(&0x1234_5678));
        assert!(c.run3);
        assert!(parse("[run4]\nenabled = on\n").run4 && !c.run4);
        assert_eq!(c.notes.len(), 1, "{:?}", c.notes);
    }

    #[test]
    fn an_empty_file_has_no_frame() {
        assert!(parse("# nothing\n").frame.is_none());
    }
}
