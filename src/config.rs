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
//! ```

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
        if section == "run2" {
            match key.as_str() {
                "enabled" => {
                    cfg.run2 = matches!(value.to_ascii_lowercase().as_str(), "on" | "true" | "1")
                }
                _ => cfg.notes.push(format!("line {}: unknown key {key}", n + 1)),
            }
            continue;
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
        let c = parse("[natives]\nplayer_ped_id = 1122334455667788\nBAD = zz\n[run2]\nenabled = on\n");
        assert_eq!(c.natives, vec![("PLAYER_PED_ID".to_string(), 0x1122_3344_5566_7788)]);
        assert!(c.run2);
        assert_eq!(c.notes.len(), 1, "{:?}", c.notes);
        assert!(!parse("[run2]\nenabled = off\n").run2);
    }

    #[test]
    fn an_empty_file_has_no_frame() {
        assert!(parse("# nothing\n").frame.is_none());
    }
}
