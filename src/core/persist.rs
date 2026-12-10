//! The mod's own save file, kept next to the game's save so the original is never touched.
//!
//! A small text file with a version number and a checksum. Saving writes a new file next to the
//! old one and swaps it in, keeping the previous version as `.bak`; loading falls back to the
//! backup, and a file that cannot be read is moved aside, never overwritten. A file from a newer
//! version of the mod is left alone entirely.

use std::path::{Path, PathBuf};

use super::catalog::{self, MAX_SAFE_LIMIT, MAX_STORAGE_SLOTS};
use super::economy::Loan;
use super::fnv64;
use super::market::Market;
use super::offers;
use super::state::{Lease, MonthSummary, Owned, State, Viewing};
use super::storage::{self, Goods, Stash, MAX_STACK};
use super::upgrades::{self, Improvements, Kind};

/// 1: owned properties and history. 2: adds `lease` and `viewing` lines (a version 1 file loads
/// as a state without leases and without a viewing). 3: adds `stash_cash`, `stash_item`,
/// `custody_cash`, `custody_item` and `last_travel` lines (older files load with empty stashes
/// and no trip). 4: adds `refund_pending` and `game_save_pending` lines. 5: adds `upgrade` and
/// `furnish` lines (older files load without upgrade levels or furnishing) and the `offer` line. Each version went up
/// because an older reader refuses lines it does not know: with the new number an older mod
/// leaves the file alone instead of moving it aside.
pub const VERSION: u32 = 5;
/// The most homes with upgrades or furnishing the file holds.
pub const MAX_IMPROVED: usize = 1_000;
/// The largest fast-travel refund kept for later.
pub const MAX_REFUND_PENDING: i64 = 1_000_000_000;
const HEADER: &str = "vce-state";

#[derive(Debug, PartialEq, Eq)]
pub enum LoadError {
    Empty,
    BadHeader,
    Newer(u32),
    BadChecksum,
    Bad { line: usize, why: &'static str },
}

/// The state as text, ending with its checksum.
pub fn to_text(state: &State) -> String {
    let mut out = format!("{HEADER} {VERSION}\nseed {}\n", state.seed);
    match state.last_month {
        Some(m) => out.push_str(&format!("last_month {m}\n")),
        None => out.push_str("last_month none\n"),
    }
    for (district, value) in state.market.entries() {
        out.push_str(&format!("market {district} {value}\n"));
    }
    for o in &state.owned {
        let upgrades = if o.upgrades.is_empty() {
            "-".to_string()
        } else {
            o.upgrades.join(",")
        };
        let loan = o.loan.map_or("-".to_string(), |l| {
            format!("{},{},{},{}", l.left, l.rate_bp, l.payment, l.months_left)
        });
        out.push_str(&format!(
            "owned {} {} {} {} {} {} {} {upgrades} {loan}\n",
            o.id,
            o.bought_month,
            o.bought_price,
            o.condition,
            u8::from(o.insured),
            o.arrears,
            o.tenant_rent
        ));
    }
    for l in &state.leases {
        out.push_str(&format!(
            "lease {} {} {} {} {}\n",
            l.id, l.since_month, l.rent, l.deposit, l.arrears
        ));
    }
    if let Some(v) = &state.viewing {
        out.push_str(&format!(
            "viewing {} {} {} {}\n",
            v.id, v.door[0], v.door[1], v.door[2]
        ));
    }
    for h in &state.history {
        out.push_str(&format!("history {} {} {}\n", h.month, h.income, h.expense));
    }
    for s in &state.stashes {
        if s.goods.cash > 0 {
            out.push_str(&format!("stash_cash {} {}\n", s.id, s.goods.cash));
        }
        for (item, n) in &s.goods.items {
            out.push_str(&format!("stash_item {} {item} {n}\n", s.id));
        }
    }
    if state.custody.cash > 0 {
        out.push_str(&format!("custody_cash {}\n", state.custody.cash));
    }
    for (item, n) in &state.custody.items {
        out.push_str(&format!("custody_item {item} {n}\n"));
    }
    if let Some(t) = state.last_travel {
        out.push_str(&format!("last_travel {t}\n"));
    }
    if state.refund_pending > 0 {
        out.push_str(&format!("refund_pending {}\n", state.refund_pending));
    }
    if state.game_save_pending {
        out.push_str("game_save_pending\n");
    }
    if let Some(o) = &state.offer {
        out.push_str(&format!("offer {} {} {}\n", o.id, o.price, o.expires));
    }
    for i in &state.improvements {
        if !i.levels.is_zero() || i.spent > 0 {
            let levels: Vec<String> = Kind::ALL
                .iter()
                .map(|k| i.levels.get(*k).to_string())
                .collect();
            out.push_str(&format!(
                "upgrade {} {} {}\n",
                i.id,
                levels.join(" "),
                i.spent
            ));
        }
        for set in &i.sets {
            let on = u8::from(i.active.contains(set));
            out.push_str(&format!("furnish {} {set} {on}\n", i.id));
        }
    }
    let sum = fnv64(out.as_bytes());
    out.push_str(&format!("checksum {sum:016x}\n"));
    out
}

pub fn from_text(text: &str) -> Result<State, LoadError> {
    let text = text.replace("\r\n", "\n");
    if text.trim().is_empty() {
        return Err(LoadError::Empty);
    }
    let (body, check) = text
        .trim_end()
        .rsplit_once('\n')
        .ok_or(LoadError::BadHeader)?;
    let mut lines = body.lines();
    let version = lines
        .next()
        .and_then(|l| l.strip_prefix(HEADER))
        .and_then(|v| v.trim().parse::<u32>().ok())
        .ok_or(LoadError::BadHeader)?;
    if version > VERSION {
        return Err(LoadError::Newer(version));
    }
    let want = check
        .strip_prefix("checksum ")
        .and_then(|c| u64::from_str_radix(c.trim(), 16).ok())
        .ok_or(LoadError::BadChecksum)?;
    if fnv64(format!("{body}\n").as_bytes()) != want {
        return Err(LoadError::BadChecksum);
    }
    let mut state = State {
        seed: 0,
        last_month: None,
        market: Market::default(),
        owned: Vec::new(),
        leases: Vec::new(),
        viewing: None,
        history: Vec::new(),
        stashes: Vec::new(),
        custody: Goods::default(),
        last_travel: None,
        refund_pending: 0,
        game_save_pending: false,
        improvements: Vec::new(),
        offer: None,
    };
    let mut have_seed = false;
    let mut upgrade_lines: Vec<String> = Vec::new();
    let mut custody_cash_seen = false;
    for (n, line) in lines.enumerate() {
        let line_no = n + 2;
        let bad = |why| LoadError::Bad { line: line_no, why };
        let f: Vec<&str> = line.split_whitespace().collect();
        let num = |s: &str| s.parse::<i64>().map_err(|_| bad("not a number"));
        match f.as_slice() {
            ["seed", v] => {
                state.seed = v.parse().map_err(|_| bad("bad seed"))?;
                have_seed = true;
            }
            ["last_month", "none"] => state.last_month = None,
            ["last_month", v] => state.last_month = Some(num(v)?),
            ["market", d, v] => state.market.set(d, num(v)? as i32),
            ["owned", id, month, price, cond, insured, arrears, rent, upgrades, loan] => {
                let loan = if *loan == "-" {
                    None
                } else {
                    let p: Vec<&str> = loan.split(',').collect();
                    match p.as_slice() {
                        [left, rate, pay, months] => Some(Loan {
                            left: num(left)?,
                            rate_bp: num(rate)?,
                            payment: num(pay)?,
                            months_left: u32::try_from(num(months)?)
                                .map_err(|_| bad("bad months"))?,
                        }),
                        _ => return Err(bad("bad loan")),
                    }
                };
                state.owned.push(Owned {
                    id: (*id).to_string(),
                    bought_month: num(month)?,
                    bought_price: num(price)?,
                    condition: u32::try_from(num(cond)?)
                        .map_err(|_| bad("bad condition"))?
                        .min(1000),
                    upgrades: if *upgrades == "-" {
                        Vec::new()
                    } else {
                        upgrades.split(',').map(str::to_string).collect()
                    },
                    insured: *insured == "1",
                    loan,
                    arrears: u32::try_from(num(arrears)?).map_err(|_| bad("bad arrears"))?,
                    tenant_rent: num(rent)?,
                });
            }
            ["lease", id, since, rent, deposit, arrears] => state.leases.push(Lease {
                id: (*id).to_string(),
                since_month: num(since)?,
                rent: num(rent)?,
                deposit: num(deposit)?,
                arrears: u32::try_from(num(arrears)?).map_err(|_| bad("bad arrears"))?,
            }),
            // a bad viewing line is dropped, not fatal: losing it only means the player is not
            // put back at the door after a crash
            ["viewing", id, x, y, z] => {
                let f = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite());
                if let (Some(x), Some(y), Some(z)) = (f(x), f(y), f(z)) {
                    state.viewing = Some(Viewing {
                        id: (*id).to_string(),
                        door: [x, y, z],
                    });
                }
            }
            ["viewing", ..] => {}
            ["history", month, income, expense] => state.history.push(MonthSummary {
                month: num(month)?,
                income: num(income)?,
                expense: num(expense)?,
            }),
            ["stash_cash", id, cash] => {
                let cash = num(cash)?;
                if !(1..=MAX_SAFE_LIMIT).contains(&cash) {
                    return Err(bad("bad stash cash"));
                }
                let goods = stash_for(&mut state, id).ok_or_else(|| bad("too many stashes"))?;
                if goods.cash != 0 {
                    return Err(bad("stash cash twice"));
                }
                goods.cash = cash;
            }
            ["stash_item", id, item, count] => {
                let count = count_in(count, MAX_STACK).ok_or_else(|| bad("bad stash count"))?;
                if !storage::valid_item(item) {
                    return Err(bad("bad item id"));
                }
                let goods = stash_for(&mut state, id).ok_or_else(|| bad("too many stashes"))?;
                if goods.count(item) > 0 {
                    return Err(bad("stash item twice"));
                }
                if goods.slots_used() >= MAX_STORAGE_SLOTS {
                    return Err(bad("too many stash items"));
                }
                goods.items.push(((*item).to_string(), count));
            }
            ["custody_cash", cash] => {
                let cash = num(cash)?;
                if !(1..=storage::MAX_CUSTODY_CASH).contains(&cash) || custody_cash_seen {
                    return Err(bad("bad custody cash"));
                }
                custody_cash_seen = true;
                state.custody.cash = cash;
            }
            ["custody_item", item, count] => {
                let count = count_in(count, storage::MAX_CUSTODY_COUNT)
                    .ok_or_else(|| bad("bad custody count"))?;
                if !storage::valid_item(item) || state.custody.count(item) > 0 {
                    return Err(bad("bad custody item"));
                }
                if state.custody.items.len() >= storage::MAX_CUSTODY_ENTRIES {
                    return Err(bad("too many custody items"));
                }
                state.custody.items.push(((*item).to_string(), count));
            }
            // like the viewing, a bad trip time is dropped: losing it only ends a cooldown
            ["last_travel", t] => state.last_travel = t.parse::<i64>().ok(),
            ["last_travel", ..] => {}
            ["refund_pending", v] => {
                state.refund_pending = num(v)
                    .ok()
                    .filter(|v| (1..=MAX_REFUND_PENDING).contains(v))
                    .ok_or_else(|| bad("bad refund"))?;
            }
            ["game_save_pending"] => state.game_save_pending = true,
            // like the viewing, a bad offer is dropped: losing it only loses a buyer's offer
            ["offer", id, price, expires] => {
                let price = price
                    .parse::<i64>()
                    .ok()
                    .filter(|p| (1..=offers::MAX_PRICE).contains(p));
                if let (Some(price), Ok(expires)) = (price, expires.parse::<i64>()) {
                    state.offer = Some(offers::Offer {
                        id: (*id).to_string(),
                        price,
                        expires,
                    });
                }
            }
            ["offer", ..] => {}
            ["upgrade", id, alarm, security, comfort, store, parking, spent] => {
                if upgrade_lines.iter().any(|x| x == id) {
                    return Err(bad("upgrade twice"));
                }
                let mut levels = upgrades::Levels::default();
                for (kind, text) in Kind::ALL
                    .iter()
                    .zip([alarm, security, comfort, store, parking])
                {
                    let level = text
                        .parse::<u8>()
                        .ok()
                        .filter(|l| *l <= kind.max_level())
                        .ok_or_else(|| bad("bad upgrade level"))?;
                    levels.set(*kind, level);
                }
                let spent = num(spent)
                    .ok()
                    .filter(|v| (0..=upgrades::MAX_SPENT).contains(v))
                    .ok_or_else(|| bad("bad upgrade spend"))?;
                let imp = improved(&mut state, id).ok_or_else(|| bad("too many homes"))?;
                imp.levels = levels;
                imp.spent = spent;
                upgrade_lines.push((*id).to_string());
            }
            ["furnish", id, set, on] => {
                let on = match *on {
                    "1" => true,
                    "0" => false,
                    _ => return Err(bad("bad furnish flag")),
                };
                if !catalog::valid_set_name(set) {
                    return Err(bad("bad furnish set"));
                }
                let imp = improved(&mut state, id).ok_or_else(|| bad("too many homes"))?;
                if imp.sets.iter().any(|s| s == set) {
                    return Err(bad("furnish set twice"));
                }
                if imp.sets.len() >= catalog::MAX_FURNISH_SETS {
                    return Err(bad("too many furnish sets"));
                }
                imp.sets.push((*set).to_string());
                if on {
                    imp.active.push((*set).to_string());
                }
            }
            _ => return Err(bad("unknown line")),
        }
    }
    if !have_seed {
        return Err(LoadError::Bad {
            line: 2,
            why: "no seed",
        });
    }
    state.improvements.retain(|i| !i.is_empty());
    Ok(state)
}

/// A whole number from 1 to `max`.
fn count_in(text: &str, max: u32) -> Option<u32> {
    text.parse::<u32>().ok().filter(|n| (1..=max).contains(n))
}

/// The improvements of `id` while loading (made if missing); `None` past [`MAX_IMPROVED`].
fn improved<'a>(state: &'a mut State, id: &str) -> Option<&'a mut Improvements> {
    let at = match state.improvements.iter().position(|i| i.id == id) {
        Some(at) => at,
        None if state.improvements.len() >= MAX_IMPROVED => return None,
        None => {
            state.improvements.push(Improvements {
                id: id.to_string(),
                ..Improvements::default()
            });
            state.improvements.len() - 1
        }
    };
    Some(&mut state.improvements[at])
}

/// The stash of `id` while loading (made if missing); `None` past [`storage::MAX_STASHES`].
fn stash_for<'a>(state: &'a mut State, id: &str) -> Option<&'a mut Goods> {
    let at = match state.stashes.iter().position(|s| s.id == id) {
        Some(at) => at,
        None if state.stashes.len() >= storage::MAX_STASHES => return None,
        None => {
            state.stashes.push(Stash {
                id: id.to_string(),
                goods: Goods::default(),
            });
            state.stashes.len() - 1
        }
    };
    Some(&mut state.stashes[at].goods)
}

fn side_file(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

/// Writes the state: a new file first, then swapped in; the old one stays as `.bak`.
pub fn save(path: &Path, state: &State) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = side_file(path, ".tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(to_text(state).as_bytes())?;
        f.sync_all()?;
    }
    if path.exists() {
        let bak = side_file(path, ".bak");
        let _ = std::fs::remove_file(&bak);
        std::fs::rename(path, &bak)?;
    }
    std::fs::rename(&tmp, path)
}

#[derive(Debug, PartialEq)]
pub enum Loaded {
    /// No file yet: start a new game of the mod.
    Fresh,
    Ok(State),
    /// The main file was bad; the backup was used.
    FromBackup(State, LoadError),
    /// Neither file could be read; the bad one was moved aside and the mod starts fresh.
    Reset {
        moved_to: PathBuf,
        why: LoadError,
    },
    /// A newer version of the mod wrote the file: do not touch it, and do not save over it.
    TooNew(u32),
}

pub fn load(path: &Path) -> Loaded {
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    let Some(text) = read(path) else {
        // no main file: maybe a crash between the two renames of a save
        return match read(&side_file(path, ".bak")).map(|t| from_text(&t)) {
            Some(Ok(state)) => Loaded::FromBackup(state, LoadError::Empty),
            _ => Loaded::Fresh,
        };
    };
    match from_text(&text) {
        Ok(state) => Loaded::Ok(state),
        Err(LoadError::Newer(v)) => Loaded::TooNew(v),
        Err(why) => {
            if let Some(Ok(state)) = read(&side_file(path, ".bak")).map(|t| from_text(&t)) {
                return Loaded::FromBackup(state, why);
            }
            let mut n = 0;
            let moved_to = loop {
                let candidate = side_file(path, &format!(".corrupt{n}"));
                if !candidate.exists() {
                    break candidate;
                }
                n += 1;
            };
            let _ = std::fs::rename(path, &moved_to);
            Loaded::Reset { moved_to, why }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::calendar::GameDate;
    use crate::core::catalog;
    use crate::core::options::Options;
    use crate::core::state::{Payment, Viewing};

    fn sample() -> State {
        let (c, _) = catalog::parse(catalog::SAMPLE);
        let o = Options::default();
        let mut s = State::new(0xDEAD_BEEF, &c);
        s.advance(&c, &o, GameDate::new(2026, 3, 1).unwrap());
        let p = s
            .prepare_buy(
                &c,
                &o,
                "bungalow_03",
                0,
                Payment::Financed {
                    down: 250_000,
                    months: 120,
                },
                i64::MAX,
            )
            .unwrap();
        s.commit_buy(p, 24_314);
        let w = s
            .prepare_upgrade(&c, "bungalow_03", "alarm_pro", i64::MAX)
            .unwrap();
        s.commit_work(&w);
        let p = s
            .prepare_buy(&c, &o, "loft_01", 0, Payment::Cash, i64::MAX)
            .unwrap();
        s.commit_buy(p, 24_314);
        for b in s.advance(&c, &o, GameDate::new(2026, 5, 1).unwrap()) {
            s.settle(&c, &b, true);
        }
        s
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("estates-persist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_state_survives_a_round_trip() {
        let s = sample();
        let text = to_text(&s);
        assert!(
            text.starts_with("vce-state 5\n")
                && text.lines().last().unwrap().starts_with("checksum ")
        );
        assert_eq!(from_text(&text).unwrap(), s);
        assert_eq!(
            from_text(&text.replace('\n', "\r\n")).unwrap(),
            s,
            "line endings do not matter"
        );
        assert!(
            s.owned.iter().any(|o| o.loan.is_some())
                && s.owned.iter().any(|o| !o.upgrades.is_empty())
        );
    }

    fn with_lease_and_viewing() -> State {
        let (c, _) = catalog::parse(catalog::SAMPLE);
        let o = Options::default();
        let mut s = sample();
        let r = s.prepare_rent(&c, &o, "villa_07", 0, i64::MAX).unwrap();
        s.commit_rent(r, 24_315);
        s.leases[0].arrears = 2;
        s.viewing = Some(Viewing {
            id: "boat_05".into(),
            door: [220.25, -80.125, 0.5],
        });
        s
    }

    fn signed(body: &str) -> String {
        format!("{body}checksum {:016x}\n", fnv64(body.as_bytes()))
    }

    #[test]
    fn leases_and_the_viewing_survive_a_round_trip() {
        let s = with_lease_and_viewing();
        let text = to_text(&s);
        assert!(text.contains("\nlease villa_07 24315 "), "{text}");
        assert!(
            text.contains("\nviewing boat_05 220.25 -80.125 0.5\n"),
            "{text}"
        );
        assert_eq!(from_text(&text).unwrap(), s);
        let plain = to_text(&sample());
        assert!(!plain.contains("lease ") && !plain.contains("viewing "));
    }

    #[test]
    fn a_version_1_file_still_loads() {
        let v1 = signed(
            "vce-state 1\nseed 7\nlast_month 24300\nmarket downtown 1010\n\
             owned loft_01 24290 350000 800 1 0 0 - -\nhistory 24300 0 1125\n",
        );
        let s = from_text(&v1).unwrap();
        assert_eq!(s.seed, 7);
        assert_eq!(s.owned.len(), 1);
        assert!(s.leases.is_empty() && s.viewing.is_none());
    }

    #[test]
    fn a_version_2_file_still_loads_with_empty_stashes() {
        let v2 = signed(
            "vce-state 2\nseed 7\nlast_month 24300\n\
             owned loft_01 24290 350000 800 1 0 0 - -\nlease villa_07 24300 9000 18000 0\n",
        );
        let s = from_text(&v2).unwrap();
        assert_eq!((s.owned.len(), s.leases.len()), (1, 1));
        assert!(s.stashes.is_empty() && s.custody.is_empty());
    }

    fn with_goods() -> State {
        let mut s = sample();
        s.with_stash("loft_01", |g| {
            g.cash = 2_500;
            g.items.push(("item_b".into(), 999));
            g.items.push(("item_a".into(), 1));
        });
        s.with_stash("bungalow_03", |g| g.items.push(("item_c".into(), 3)));
        s.custody = Goods {
            cash: 40,
            items: vec![("item_d".into(), 5_000)],
        };
        s.last_travel = Some(-1_440);
        s
    }

    #[test]
    fn stashes_and_custody_survive_a_round_trip() {
        let s = with_goods();
        let text = to_text(&s);
        assert!(text.contains("\nstash_cash loft_01 2500\n"), "{text}");
        assert!(text.contains("\nstash_item loft_01 item_b 999\n"), "{text}");
        assert!(text.contains("\ncustody_item item_d 5000\n"), "{text}");
        assert!(text.contains("\nlast_travel -1440\n"), "{text}");
        assert_eq!(from_text(&text).unwrap(), s, "order and values kept");
        let plain = to_text(&sample());
        assert!(!plain.contains("stash") && !plain.contains("custody"));
        assert!(!plain.contains("last_travel"));
    }

    #[test]
    fn bad_stash_and_custody_lines_are_load_errors_never_panics() {
        let many_items: String = (0..=MAX_STORAGE_SLOTS)
            .map(|i| format!("stash_item p i{i} 1\n"))
            .collect();
        let many_stashes: String = (0..=storage::MAX_STASHES)
            .map(|i| format!("stash_cash p{i} 1\n"))
            .collect();
        for lines in [
            "stash_item p a 0".to_string(),
            format!("stash_item p a {}", MAX_STACK + 1),
            "stash_item p a 4294967296".to_string(),
            "stash_item p a -1".to_string(),
            "stash_item p a x".to_string(),
            "stash_item p a,b 1".to_string(),
            "stash_item p a".to_string(),
            "stash_item p a 1\nstash_item p a 1".to_string(),
            "stash_cash p 0".to_string(),
            "stash_cash p -5".to_string(),
            format!("stash_cash p {}", MAX_SAFE_LIMIT + 1),
            "stash_cash p 99999999999999999999".to_string(),
            "stash_cash p 5\nstash_cash p 6".to_string(),
            "custody_cash 0".to_string(),
            format!("custody_cash {}", storage::MAX_CUSTODY_CASH + 1),
            "custody_cash 5\ncustody_cash 5".to_string(),
            "custody_item a 0".to_string(),
            format!("custody_item a {}", storage::MAX_CUSTODY_COUNT + 1),
            "custody_item a:b 1".to_string(),
            "custody_item a 1\ncustody_item a 2".to_string(),
            many_items.trim_end().to_string(),
            many_stashes.trim_end().to_string(),
        ] {
            let text = signed(&format!("vce-state 3\nseed 1\n{lines}\n"));
            assert!(
                matches!(from_text(&text), Err(LoadError::Bad { .. })),
                "{}: {:?}",
                lines.lines().next().unwrap_or(""),
                from_text(&text).map(|_| ())
            );
        }
        // the limits themselves load
        let ok = signed(&format!(
            "vce-state 3\nseed 1\nstash_item p a {MAX_STACK}\nstash_cash p {MAX_SAFE_LIMIT}\ncustody_cash {}\ncustody_item b {}\n",
            storage::MAX_CUSTODY_CASH,
            storage::MAX_CUSTODY_COUNT
        ));
        assert!(from_text(&ok).is_ok());
    }

    #[test]
    fn a_damaged_stash_line_falls_back_to_the_backup_and_never_wipes_a_file() {
        let d = dir("stash");
        let path = d.join("estates-state.txt");
        let good = with_goods();
        save(&path, &good).unwrap();
        save(&path, &good).unwrap();
        let text = to_text(&good);
        let body = text[..text.rfind("checksum").unwrap()].replace(
            "stash_item loft_01 item_b 999",
            "stash_item loft_01 item_b 99999",
        );
        let broken = signed(&body);
        assert!(
            matches!(from_text(&broken), Err(LoadError::Bad { .. })),
            "the checksum fits, the line does not"
        );
        std::fs::write(&path, &broken).unwrap();
        match load(&path) {
            Loaded::FromBackup(s, _) => assert_eq!(s, good),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_pending_refund_and_the_game_save_marker_survive_a_round_trip() {
        let mut s = sample();
        s.refund_pending = 500;
        s.game_save_pending = true;
        let text = to_text(&s);
        assert!(
            text.contains("\nrefund_pending 500\ngame_save_pending\n"),
            "{text}"
        );
        assert_eq!(from_text(&text).unwrap(), s);
        let plain = to_text(&sample());
        assert!(!plain.contains("refund_pending") && !plain.contains("game_save_pending"));
        for bad in [
            "refund_pending 0",
            "refund_pending -1",
            "refund_pending x",
            &format!("refund_pending {}", MAX_REFUND_PENDING + 1),
            "game_save_pending yes",
        ] {
            let text = signed(&format!("vce-state 4\nseed 1\n{bad}\n"));
            assert!(
                matches!(from_text(&text), Err(LoadError::Bad { .. })),
                "{bad}"
            );
        }
        // a version 3 file loads without either
        let v3 = signed("vce-state 3\nseed 1\nstash_cash p 5\nlast_travel 9\n");
        let s = from_text(&v3).unwrap();
        assert_eq!((s.refund_pending, s.game_save_pending), (0, false));
        assert_eq!(s.last_travel, Some(9));
    }

    fn with_improvements() -> State {
        let mut s = sample();
        s.with_improvements("loft_01", |i| {
            i.levels.set(Kind::Alarm, 3);
            i.levels.set(Kind::Parking, 2);
            i.spent = 123_456;
            i.sets = vec!["set_b".into(), "set_a".into()];
            i.active = vec!["set_a".into()];
        });
        s.with_improvements("bungalow_03", |i| i.sets.push("set_c".into()));
        s
    }

    #[test]
    fn upgrades_and_furnishing_survive_a_round_trip() {
        let s = with_improvements();
        let text = to_text(&s);
        assert!(
            text.contains("\nupgrade loft_01 3 0 0 0 2 123456\n"),
            "{text}"
        );
        assert!(
            text.contains("\nfurnish loft_01 set_b 0\nfurnish loft_01 set_a 1\n"),
            "{text}"
        );
        assert!(
            text.contains("\nfurnish bungalow_03 set_c 0\n")
                && !text.contains("upgrade bungalow_03"),
            "no levels, no upgrade line: {text}"
        );
        assert_eq!(from_text(&text).unwrap(), s, "order and values kept");
        let plain = to_text(&sample());
        assert!(!plain.contains("upgrade ") && !plain.contains("furnish "));
    }

    #[test]
    fn files_of_every_older_version_load_without_upgrades() {
        for v in 1..=4 {
            let text = signed(&format!(
                "vce-state {v}\nseed 3\nlast_month 24300\nowned loft_01 24290 350000 800 1 0 0 alarm_basic -\n"
            ));
            let s = from_text(&text).unwrap_or_else(|e| panic!("version {v}: {e:?}"));
            assert!(s.improvements.is_empty(), "version {v}");
            assert_eq!(s.owned[0].upgrades, vec!["alarm_basic".to_string()]);
        }
    }

    #[test]
    fn bad_upgrade_and_furnish_lines_are_load_errors_never_panics() {
        let many_homes: String = (0..=MAX_IMPROVED)
            .map(|i| format!("furnish p{i} s 0\n"))
            .collect();
        let many_sets: String = (0..=catalog::MAX_FURNISH_SETS)
            .map(|i| format!("furnish p s{i} 0\n"))
            .collect();
        for lines in [
            "upgrade p 4 0 0 0 0 0".to_string(),
            "upgrade p 0 0 0 0 3 0".to_string(),
            "upgrade p 0 0 0 0 0 -1".to_string(),
            format!("upgrade p 0 0 0 0 0 {}", upgrades::MAX_SPENT + 1),
            "upgrade p 0 0 0 0 0 99999999999999999999".to_string(),
            "upgrade p 1 1 1 1 x 0".to_string(),
            "upgrade p 1 1 1 1 -1 0".to_string(),
            "upgrade p 1 1 1 1 1".to_string(),
            "upgrade p 1 0 0 0 0 5\nupgrade p 2 0 0 0 0 5".to_string(),
            "furnish p s 2".to_string(),
            "furnish p s".to_string(),
            "furnish p a/b 1".to_string(),
            format!("furnish p {} 1", "x".repeat(catalog::MAX_SET_NAME + 1)),
            "furnish p s 1\nfurnish p s 0".to_string(),
            many_sets.trim_end().to_string(),
            many_homes.trim_end().to_string(),
        ] {
            let text = signed(&format!("vce-state 5\nseed 1\n{lines}\n"));
            assert!(
                matches!(from_text(&text), Err(LoadError::Bad { .. })),
                "{}: {:?}",
                lines.lines().next().unwrap_or(""),
                from_text(&text).map(|_| ())
            );
        }
        // the limits themselves load; an all-zero line is dropped
        let ok = signed(&format!(
            "vce-state 5\nseed 1\nupgrade p 3 3 3 3 2 {}\nupgrade q 0 0 0 0 0 0\n",
            upgrades::MAX_SPENT
        ));
        let s = from_text(&ok).unwrap();
        assert_eq!(s.improvements.len(), 1);
        assert_eq!(s.improvements[0].levels.get(Kind::Parking), 2);
    }

    #[test]
    fn a_damaged_upgrade_line_falls_back_to_the_backup() {
        let d = dir("upgrade");
        let path = d.join("estates-state.txt");
        let good = with_improvements();
        save(&path, &good).unwrap();
        save(&path, &good).unwrap();
        let text = to_text(&good);
        let body = text[..text.rfind("checksum").unwrap()]
            .replace("upgrade loft_01 3 0 0 0 2", "upgrade loft_01 9 0 0 0 2");
        std::fs::write(&path, signed(&body)).unwrap();
        match load(&path) {
            Loaded::FromBackup(s, _) => assert_eq!(s, good),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_offer_survives_a_round_trip_and_a_bad_one_is_dropped() {
        let mut s = sample();
        s.offer = Some(offers::Offer {
            id: "loft_01".into(),
            price: 400_000,
            expires: 20_500,
        });
        let text = to_text(&s);
        assert!(text.contains("\noffer loft_01 400000 20500\n"), "{text}");
        assert_eq!(from_text(&text).unwrap(), s);
        assert!(!to_text(&sample()).contains("offer"));
        for line in [
            "offer loft_01 0 5",
            "offer loft_01 -1 5",
            "offer loft_01 x 5",
            "offer loft_01 5 x",
            "offer loft_01 99999999999999999999 5",
            &format!("offer loft_01 {} 5", offers::MAX_PRICE + 1),
            "offer loft_01 5",
            "offer",
        ] {
            let text = signed(&format!("vce-state 5\nseed 1\n{line}\nlast_month 5\n"));
            let s = from_text(&text).unwrap_or_else(|e| panic!("{line}: {e:?}"));
            assert_eq!((s.offer, s.last_month), (None, Some(5)), "{line}");
        }
    }

    #[test]
    fn a_bad_trip_time_is_dropped_and_the_rest_loads() {
        for line in [
            "last_travel x",
            "last_travel 1.5",
            "last_travel",
            "last_travel 1 2",
        ] {
            let text = signed(&format!("vce-state 3\nseed 1\n{line}\nlast_month 5\n"));
            let s = from_text(&text).unwrap_or_else(|e| panic!("{line}: {e:?}"));
            assert_eq!((s.last_travel, s.last_month), (None, Some(5)), "{line}");
        }
    }

    #[test]
    fn bad_viewing_lines_are_dropped_and_the_rest_loads() {
        for line in [
            "viewing boat_05 1 2",
            "viewing boat_05 1 2 z",
            "viewing boat_05 1 2 NaN",
            "viewing boat_05 1 2 inf",
            "viewing",
        ] {
            let text = signed(&format!("vce-state 2\nseed 1\n{line}\nlast_month 5\n"));
            let s = from_text(&text).unwrap_or_else(|e| panic!("{line}: {e:?}"));
            assert_eq!(
                (s.viewing, s.seed, s.last_month),
                (None, 1, Some(5)),
                "{line}"
            );
        }
    }

    #[test]
    fn bad_lease_lines_are_load_errors() {
        for line in [
            "lease villa_07 1 2 3",
            "lease villa_07 1 2 3 x",
            "lease villa_07 1 2 3 -1",
        ] {
            let text = signed(&format!("vce-state 2\nseed 1\n{line}\n"));
            assert!(
                matches!(from_text(&text), Err(LoadError::Bad { line: 3, .. })),
                "{line}: {:?}",
                from_text(&text)
            );
        }
    }

    #[test]
    fn damaged_files_are_recognised() {
        let text = to_text(&sample());
        assert_eq!(from_text(""), Err(LoadError::Empty));
        assert_eq!(from_text("hello\nchecksum 00\n"), Err(LoadError::BadHeader));
        assert_eq!(
            from_text(&text.replace("seed ", "seed 1")),
            Err(LoadError::BadChecksum)
        );
        assert_eq!(
            from_text(&text.replace("vce-state 5", "vce-state 6")),
            Err(LoadError::Newer(6))
        );
        let cut = &text[..text.len() / 2];
        assert!(matches!(
            from_text(cut),
            Err(LoadError::BadChecksum | LoadError::BadHeader)
        ));
        // a line the checksum covers but the reader does not know
        let body = "vce-state 1\nseed 1\nwat 1\n";
        let with_sum = format!("{body}checksum {:016x}\n", fnv64(body.as_bytes()));
        assert_eq!(
            from_text(&with_sum),
            Err(LoadError::Bad {
                line: 3,
                why: "unknown line"
            })
        );
        let no_seed = "vce-state 1\nlast_month none\n";
        let with_sum = format!("{no_seed}checksum {:016x}\n", fnv64(no_seed.as_bytes()));
        assert_eq!(
            from_text(&with_sum),
            Err(LoadError::Bad {
                line: 2,
                why: "no seed"
            })
        );
    }

    #[test]
    fn saving_keeps_the_previous_file_as_backup() {
        let d = dir("save");
        let path = d.join("estates-state.txt");
        assert_eq!(load(&path), Loaded::Fresh);
        let mut s = sample();
        save(&path, &s).unwrap();
        assert_eq!(load(&path), Loaded::Ok(s.clone()));
        let first = s.clone();
        s.seed = 7;
        save(&path, &s).unwrap();
        assert_eq!(load(&path), Loaded::Ok(s));
        assert_eq!(
            from_text(&std::fs::read_to_string(side_file(&path, ".bak")).unwrap()).unwrap(),
            first
        );
        assert!(!side_file(&path, ".tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bad_main_file_falls_back_to_the_backup_or_is_moved_aside() {
        let d = dir("bad");
        let path = d.join("estates-state.txt");
        let (a, mut b) = (sample(), sample());
        b.seed = 11;
        save(&path, &a).unwrap();
        save(&path, &b).unwrap();
        std::fs::write(&path, "garbage").unwrap();
        match load(&path) {
            Loaded::FromBackup(s, _) => assert_eq!(s, a),
            other => panic!("{other:?}"),
        }
        // main file gone (a crash between the two renames): the backup is used
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(load(&path), Loaded::FromBackup(..)));
        // both bad: moved aside, never deleted
        std::fs::write(&path, "garbage").unwrap();
        std::fs::write(side_file(&path, ".bak"), "more garbage").unwrap();
        match load(&path) {
            Loaded::Reset { moved_to, .. } => {
                assert!(moved_to.exists() && !path.exists());
                assert_eq!(std::fs::read_to_string(moved_to).unwrap(), "garbage");
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_from_a_newer_mod_is_left_alone() {
        let d = dir("new");
        let path = d.join("estates-state.txt");
        let text = to_text(&sample()).replace("vce-state 5", "vce-state 9");
        std::fs::write(&path, &text).unwrap();
        assert_eq!(load(&path), Loaded::TooNew(9));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "untouched");
        let _ = std::fs::remove_dir_all(&d);
    }
}
