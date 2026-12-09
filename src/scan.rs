//! Finding code in the game's image by byte patterns, with no stored addresses.
//!
//! Everything here works on plain byte slices, so it is tested with synthetic images.

/// A byte pattern with wildcards, written as `48 83 ?? E8` (`??` matches any byte).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    bytes: Vec<u8>,
    mask: Vec<bool>,
}

impl Pattern {
    pub fn parse(text: &str) -> Option<Pattern> {
        let mut bytes = Vec::new();
        let mut mask = Vec::new();
        for word in text.split_whitespace() {
            if word == "??" || word == "?" {
                bytes.push(0);
                mask.push(false);
            } else {
                bytes.push(u8::from_str_radix(word, 16).ok()?);
                mask.push(true);
            }
        }
        (!bytes.is_empty() && mask.iter().any(|m| *m)).then_some(Pattern { bytes, mask })
    }

    pub fn matches_at(&self, hay: &[u8], at: usize) -> bool {
        let Some(end) = at.checked_add(self.bytes.len()) else {
            return false;
        };
        let Some(window) = hay.get(at..end) else {
            return false;
        };
        window
            .iter()
            .zip(&self.bytes)
            .zip(&self.mask)
            .all(|((h, b), m)| !*m || h == b)
    }

    /// Every match start in `hay`, at most `limit` of them.
    pub fn find_all(&self, hay: &[u8], limit: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let first = self.mask.iter().position(|m| *m).unwrap_or(0);
        let anchor = self.bytes[first];
        let mut i = 0;
        while i + self.bytes.len() <= hay.len() && out.len() < limit {
            match hay[i + first..].iter().position(|b| *b == anchor) {
                None => break,
                Some(skip) => i += skip,
            }
            if i + self.bytes.len() > hay.len() {
                break;
            }
            if self.matches_at(hay, i) {
                out.push(i);
            }
            i += 1;
        }
        out
    }
}

/// Why a search did not give exactly one answer.
#[derive(Debug, PartialEq, Eq)]
pub enum FindError {
    /// The anchor was not found.
    NoAnchor,
    /// The anchor was found this many times (it must be unique).
    AnchorNotUnique(usize),
    /// No lea near the anchor points at the target pattern.
    NoTarget,
    /// More than one lea near the anchor points at the target pattern.
    TargetNotUnique(usize),
}

/// The target of a RIP-relative `lea reg, [rip+disp]` (`48/4C 8D modrm disp32`) at `at`, as an
/// offset in the same slice.
pub fn rip_lea_target(hay: &[u8], at: usize) -> Option<usize> {
    let ins = hay.get(at..at + 7)?;
    if ins[0] & 0xFB != 0x48 || ins[1] != 0x8D || ins[2] & 0xC7 != 0x05 {
        return None;
    }
    let disp = i32::from_le_bytes([ins[3], ins[4], ins[5], ins[6]]);
    let target = (at as i64) + 7 + i64::from(disp);
    usize::try_from(target).ok()
}

/// Finds a function by a unique instruction (the anchor) with a `lea` of the function within
/// `window` bytes before it, and checks the function's own bytes against `target`.
/// Returns the function's offset in `image`.
pub fn find_by_anchor(
    image: &[u8],
    anchor: &Pattern,
    target: &Pattern,
    window: usize,
) -> Result<usize, FindError> {
    let hits = anchor.find_all(image, 2);
    let at = match hits.as_slice() {
        [] => return Err(FindError::NoAnchor),
        [one] => *one,
        _ => {
            return Err(FindError::AnchorNotUnique(
                anchor.find_all(image, usize::MAX).len(),
            ))
        }
    };
    let mut found = Vec::new();
    for k in at.saturating_sub(window)..at {
        if let Some(t) = rip_lea_target(image, k) {
            if target.matches_at(image, t) && !found.contains(&t) {
                found.push(t);
            }
        }
    }
    match found.as_slice() {
        [] => Err(FindError::NoTarget),
        [one] => Ok(*one),
        more => Err(FindError::TargetNotUnique(more.len())),
    }
}

/// `call rel32` at `at`: the called address as an offset in the same slice.
pub fn call_target(image: &[u8], at: usize) -> Option<usize> {
    let ins = image.get(at..at + 5)?;
    if ins[0] != 0xE8 {
        return None;
    }
    let rel = i32::from_le_bytes([ins[1], ins[2], ins[3], ins[4]]);
    usize::try_from((at as i64) + 5 + i64::from(rel)).ok()
}

/// `jmp [rip+0]` followed by the 8-byte target: 14 bytes that jump anywhere.
pub fn jump_absolute(target: u64) -> [u8; 14] {
    let mut out = [0u8; 14];
    out[0] = 0xFF;
    out[1] = 0x25;
    out[6..].copy_from_slice(&target.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Vec<u8> {
        let mut img = vec![0xCCu8; 0x400];
        // The function at 0x200: sub rsp,28h; call rel32; mov al,1; add rsp,28h; ret.
        let f = 0x200;
        img[f..f + 16].copy_from_slice(&[
            0x48, 0x83, 0xEC, 0x28, 0xE8, 0x10, 0x00, 0x00, 0x00, 0xB0, 0x01, 0x48, 0x83, 0xC4,
            0x28, 0xC3,
        ]);
        // lea rcx,[rip+disp] at 0x100 pointing at 0x200, then mov edx,imm32 (the anchor) at 0x110.
        let disp = (f as i32) - (0x100 + 7);
        img[0x100..0x103].copy_from_slice(&[0x48, 0x8D, 0x0D]);
        img[0x103..0x107].copy_from_slice(&disp.to_le_bytes());
        img[0x110] = 0xBA;
        img[0x111..0x115].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        img
    }

    fn pats() -> (Pattern, Pattern) {
        (
            Pattern::parse("BA 78 56 34 12").unwrap(),
            Pattern::parse("48 83 EC 28 E8 ?? ?? ?? ?? B0 01 48 83 C4 28 C3").unwrap(),
        )
    }

    #[test]
    fn parses_and_matches_with_wildcards() {
        let p = Pattern::parse("48 ?? EC").unwrap();
        assert!(p.matches_at(&[0x48, 0x00, 0xEC], 0));
        assert!(!p.matches_at(&[0x48, 0x00, 0xED], 0));
        assert!(!p.matches_at(&[0x48], 0));
        assert!(Pattern::parse("").is_none());
        assert!(Pattern::parse("?? ??").is_none());
        assert!(Pattern::parse("4G").is_none());
    }

    #[test]
    fn finds_every_occurrence() {
        let p = Pattern::parse("AA ?? CC").unwrap();
        let hay = [0, 0xAA, 1, 0xCC, 0xAA, 2, 0xCC, 0xAA];
        assert_eq!(p.find_all(&hay, 10), vec![1, 4]);
        assert_eq!(p.find_all(&hay, 1), vec![1]);
    }

    #[test]
    fn finds_the_function_by_its_anchor() {
        let (a, t) = pats();
        assert_eq!(find_by_anchor(&image(), &a, &t, 64), Ok(0x200));
        // The lea is too far from the anchor for a small window.
        assert_eq!(
            find_by_anchor(&image(), &a, &t, 4),
            Err(FindError::NoTarget)
        );
    }

    #[test]
    fn refuses_a_missing_or_repeated_anchor() {
        let (a, t) = pats();
        let mut img = image();
        img[0x300..0x305].copy_from_slice(&[0xBA, 0x78, 0x56, 0x34, 0x12]);
        assert_eq!(
            find_by_anchor(&img, &a, &t, 64),
            Err(FindError::AnchorNotUnique(2))
        );
        let none = vec![0xCCu8; 0x400];
        assert_eq!(find_by_anchor(&none, &a, &t, 64), Err(FindError::NoAnchor));
    }

    #[test]
    fn refuses_a_lea_of_something_else() {
        let (a, t) = pats();
        let mut img = image();
        img[0x20F] = 0xC2; // the function's last byte is no longer ret
        assert_eq!(find_by_anchor(&img, &a, &t, 64), Err(FindError::NoTarget));
    }

    #[test]
    fn call_and_jump_encodings() {
        let img = image();
        assert_eq!(call_target(&img, 0x204), Some(0x204 + 5 + 0x10));
        assert_eq!(call_target(&img, 0x200), None);
        let j = jump_absolute(0x1122_3344_5566_7788);
        assert_eq!(&j[..6], &[0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(
            u64::from_le_bytes(j[6..].try_into().unwrap()),
            0x1122_3344_5566_7788
        );
    }
}
