//! Live-test probes for a supervised session, asked through the query channel: `lt ...` lines in
//! `estates-cmd.txt`, answered with short `Q<line> LT ...` lines in the probe log.
//!
//! Read-only probes run at once. Probes that change the game (cash, clock, display refresh) need
//! the word `go` as their last argument, so a typo cannot act, and they move at most 100 dollars
//! or 24 hours. A probe that needs a private entry refuses and names the entry when it is missing.
//! The snapshots of candidate bytes (`lt snap`, `lt diff`, `lt pause`) are read by the logger
//! thread, so a delayed snapshot is also taken while the game's update rests (a pause menu).
//! Numbers in `lt` lines are decimal.
//!
//! `lt enter ID go`, `lt leave ID go` and `lt furnish [ID] SET on|off go` go to the real estates
//! host: the line is only queued ([`crate::estates::ask`]) and the thread that drives the mod runs
//! it on its next frame, with follow-up lines after 1 s, 3 s, 10 s and a final one. They need
//! `[estates] estates_enabled = on` and the catalog next to the DLL (ID is a catalog id); without
//! them they refuse with one line.
//!
//! Nothing here knows the game: command names are keys of the private `[natives]` map, places
//! come from the private `[layout]` section.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::estates::desk::HostAsk;
use crate::fleet::Tracked;
use crate::money::{tag_text, BankMatch, MoneyView, Purse};
use crate::natives::{Args, Handle};
use crate::run2::{self, Game};
use crate::run4;
use crate::scripts::Mem;
use crate::vehicles::VehLayout;

/// `[natives]` keys the probes use besides those of run 2 and run 4 (the same keys the estates
/// host uses).
pub const CLOCK_DAY: &str = "GET_CLOCK_DAY_OF_MONTH";
pub const CLOCK_MONTH: &str = "GET_CLOCK_MONTH";
pub const CLOCK_YEAR: &str = "GET_CLOCK_YEAR";
pub const WANTED: &str = "GET_PED_WANTED_LEVEL";
pub const IN_VEHICLE: &str = "IS_PED_IN_VEHICLE";
pub const INTERIOR_OF: &str = "GET_INTERIOR_FROM_ENTITY";

/// `[layout]` keys (image-relative) of candidate pause bytes, and of one extra region to snapshot.
pub const PAUSE_KEYS: [&str; 4] = ["LT_PAUSE_A", "LT_PAUSE_B", "EST_PAUSE_A", "EST_PAUSE_B"];
pub const SNAP_RVA: &str = "LT_SNAP_RVA";
pub const SNAP_LEN: &str = "LT_SNAP_LEN";

const GO: &str = "go";
pub const MAX_AMOUNT: u32 = 100;
pub const MAX_HOURS: u32 = 24;
const MAX_DELAY_S: u64 = 60;
const SKIP_CHECKS_MS: [u64; 3] = [1_000, 5_000, 30_000];
const MONEY_CHECKS_MS: [u64; 2] = [1_000, 3_000];
const REFRESH_CHECK_MS: u64 = 1_000;
const MAX_STACK_LINES: usize = 40;
const MAX_GROUP_LINES: usize = 16;
const MAX_FLEET_LINES: usize = 30;
const MAX_INV_LINES: usize = 80;
const MAX_DIFF_LINES: usize = 40;
const RECENT_S: i64 = 60;
/// Bytes read before and after each candidate cell.
const AROUND: usize = 16;
const MAX_SNAP_LEN: usize = 0x400;
const RECORD_ID_AT: usize = 16;

/// One parsed `lt` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Help,
    Date,
    Wanted,
    InVehicle,
    Interior,
    /// `lt money [SCREEN_CASH SCREEN_BANK]`: the figures the owner reads off the screen, checked.
    Money(Option<(i64, i64)>),
    Hud,
    Inv,
    FleetKey,
    Thread,
    Charge(u32),
    Credit(u32),
    HudRefresh,
    Skip(u32),
    Snap {
        label: char,
        delay_s: u64,
    },
    Diff,
    Pause(Option<bool>),
    /// A request for the real estates host (`enter`, `leave`, `furnish`), queued for the thread
    /// that drives the mod.
    Host(HostAsk),
}

/// The arguments of a command that changes the game: exactly `n` of them, then `go`.
fn write_args<'a>(sub: &str, rest: &[&'a str], n: usize) -> Result<Vec<&'a str>, String> {
    match rest.split_last() {
        Some((&last, args)) if last == GO && args.len() == n => Ok(args.to_vec()),
        Some((&last, _)) if last == GO => Err(format!(
            "`lt {sub}` needs {n} argument(s) before `go`: nothing done"
        )),
        _ => Err(format!(
            "`lt {sub}` changes the game: end the line with `go` (nothing done)"
        )),
    }
}

fn decimal_in(s: &str, lo: u32, hi: u32) -> Option<u32> {
    s.parse::<u32>().ok().filter(|v| (lo..=hi).contains(v))
}

/// Parses the words after `lt`.
pub fn parse(words: &[&str]) -> Result<Cmd, String> {
    let Some((&sub, rest)) = words.split_first() else {
        return Ok(Cmd::Help);
    };
    let plain = |c: Cmd| {
        if rest.is_empty() {
            Ok(c)
        } else {
            Err(format!("`lt {sub}` takes no arguments"))
        }
    };
    match sub {
        "help" => plain(Cmd::Help),
        "date" => plain(Cmd::Date),
        "wanted" => plain(Cmd::Wanted),
        "invehicle" => plain(Cmd::InVehicle),
        "interior" => plain(Cmd::Interior),
        "money" => match rest {
            [] => Ok(Cmd::Money(None)),
            [cash, bank] => match (cash.parse::<i64>(), bank.parse::<i64>()) {
                (Ok(c), Ok(b)) if c >= 0 && b >= 0 => Ok(Cmd::Money(Some((c, b)))),
                _ => Err("`lt money [SCREEN_CASH SCREEN_BANK]`: whole dollars, decimal".into()),
            },
            _ => Err("`lt money [SCREEN_CASH SCREEN_BANK]`: none or both figures".into()),
        },
        "hud" => plain(Cmd::Hud),
        "inv" => plain(Cmd::Inv),
        "fleetkey" => plain(Cmd::FleetKey),
        "thread" => plain(Cmd::Thread),
        "diff" => plain(Cmd::Diff),
        "charge" | "credit" => {
            let a = write_args(sub, rest, 1)?;
            let n = decimal_in(a[0], 1, MAX_AMOUNT).ok_or_else(|| {
                format!("`lt {sub}`: the amount must be whole dollars 1..{MAX_AMOUNT}")
            })?;
            Ok(if sub == "charge" {
                Cmd::Charge(n)
            } else {
                Cmd::Credit(n)
            })
        }
        "hudrefresh" => write_args(sub, rest, 0).map(|_| Cmd::HudRefresh),
        "skip" => {
            let a = write_args(sub, rest, 1)?;
            decimal_in(a[0], 1, MAX_HOURS)
                .map(Cmd::Skip)
                .ok_or_else(|| format!("`lt skip`: hours must be 1..{MAX_HOURS}"))
        }
        "snap" => {
            let label = match rest.first().map(|l| l.to_ascii_uppercase()) {
                Some(l) if l == "A" || l == "B" => l.chars().next().unwrap_or('A'),
                _ => return Err("`lt snap A|B [SECONDS]`: the label must be A or B".into()),
            };
            let delay_s = match rest.get(1..) {
                Some([]) | None => 0,
                Some([d]) => d
                    .parse::<u64>()
                    .ok()
                    .filter(|d| *d <= MAX_DELAY_S)
                    .ok_or_else(|| format!("`lt snap`: seconds must be 0..{MAX_DELAY_S}"))?,
                _ => return Err("`lt snap A|B [SECONDS]`: too many arguments".into()),
            };
            Ok(Cmd::Snap { label, delay_s })
        }
        "pause" => match rest {
            [] => Ok(Cmd::Pause(None)),
            ["on"] => Ok(Cmd::Pause(Some(true))),
            ["off"] => Ok(Cmd::Pause(Some(false))),
            _ => Err("`lt pause [on|off]`".into()),
        },
        "enter" | "leave" => write_args(sub, rest, 1).map(|a| {
            let id = a[0].to_string();
            Cmd::Host(if sub == "enter" {
                HostAsk::Enter(id)
            } else {
                HostAsk::Leave(id)
            })
        }),
        "furnish" => {
            // `furnish SET on|off go` (the interior the player is in) or `furnish ID SET on|off go`
            let usage = || "`lt furnish [ID] SET on|off go`: nothing done".to_string();
            let a = match write_args(sub, rest, 2).or_else(|_| write_args(sub, rest, 3)) {
                Ok(a) => a,
                Err(e) if rest.last() != Some(&GO) => return Err(e),
                Err(_) => return Err(usage()),
            };
            let (id, set, state) = match a.as_slice() {
                [set, state] => (None, *set, *state),
                [id, set, state] => (Some(id.to_string()), *set, *state),
                _ => return Err(usage()),
            };
            let on = match state {
                "on" => true,
                "off" => false,
                _ => return Err(usage()),
            };
            Ok(Cmd::Host(HostAsk::Furnish {
                id,
                set: set.to_string(),
                on,
            }))
        }
        _ => Err(format!("unknown probe `{sub}` (try `lt help`)")),
    }
}

pub const HELP: [&str; 7] = [
    "lt date | wanted | invehicle | interior: raw readings through the [natives] commands",
    "lt money [SCREEN_CASH SCREEN_BANK]: wallet, stack groups, odd stacks, MATCH/MISMATCH with the screen | lt hud: the wallet now",
    "lt inv: item hashes with counts | lt fleetkey: fleet keys vs vehicle record ids | lt thread: frame threads",
    "lt snap A|B [SECONDS] | lt diff | lt pause [on|off]: candidate pause bytes (read by the logger thread)",
    "WRITES end with go: lt charge N go | lt credit N go (N 1..100 dollars) | lt hudrefresh go | lt skip H go (H 1..24)",
    "HOST (estates_enabled on, catalog ids) end with go: lt enter ID go | lt leave ID go | lt furnish [ID] SET on|off go",
    "numbers in lt lines are decimal",
];

/// The frame threads as the probe counted them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadSample {
    pub current: u32,
    /// Threads that called the update, with the QPC time of their last call.
    pub seen: Vec<(u32, i64)>,
    pub other: u32,
    pub now: i64,
    pub frequency: i64,
}

/// What a probe may use in this frame.
pub struct Ctx<'a> {
    pub game: &'a mut dyn Game,
    pub purse: Option<&'a mut (dyn Purse + Send + 'static)>,
    pub mem: &'a dyn Mem,
    /// The tracked vehicles (`None`: the parked-vehicle list is not set up).
    pub fleet: Option<&'a [Tracked]>,
    /// Milliseconds since the experiments started.
    pub now: u64,
    pub threads: fn() -> ThreadSample,
}

enum Follow {
    Clock(u64),
    Money {
        what: &'static str,
        expected: i64,
        after: u64,
    },
    Refresh,
}

struct Due {
    at: u64,
    n: usize,
    what: Follow,
}

/// A snapshot job for the logger thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobKind {
    Snap(char),
    Diff,
    Pause(Option<bool>),
}

/// The frame side: parses, runs, and keeps the follow-up reads.
pub struct LiveTest {
    veh: Option<VehLayout>,
    wallet_limit: Option<i64>,
    has_regions: bool,
    due: Vec<Due>,
    /// Jobs for the logger thread: (line, job, delay in seconds).
    pub jobs: Vec<(usize, JobKind, u64)>,
}

fn missing_natives(game: &dyn Game, names: &[&str]) -> Option<String> {
    let gone: Vec<String> = names
        .iter()
        .filter(|n| !game.available(n))
        .map(|n| format!("[natives] {n}"))
        .collect();
    (!gone.is_empty()).then(|| format!("refused, missing {}", gone.join(", ")))
}

fn raw_u32(game: &mut dyn Game, name: &str) -> String {
    match game.call(name, &Args::new(), 1) {
        Some(r) => format!("{}", r.u32() as i32),
        None => "?".into(),
    }
}

/// Day, month, year and time as the commands return them (no interpretation).
fn clock_line(game: &mut dyn Game) -> String {
    let h = game
        .call(run2::CLOCK_HOURS, &Args::new(), 1)
        .map(|r| r.u32());
    let m = game
        .call(run2::CLOCK_MINUTES, &Args::new(), 1)
        .map(|r| r.u32());
    let time = match (h, m) {
        (Some(h), Some(m)) => format!("{h:02}:{m:02}"),
        _ => "?".into(),
    };
    format!(
        "day {} month {} year {} time {time}",
        raw_u32(game, CLOCK_DAY),
        raw_u32(game, CLOCK_MONTH),
        raw_u32(game, CLOCK_YEAR)
    )
}

/// The bank as the view infers it (the group of the largest stack), or why it cannot.
fn bank_text(v: &MoneyView) -> String {
    match v.bank_guess() {
        Some(b) => format!(
            "${b} (group {})",
            tag_text(v.groups.first().and_then(|g| g.tag))
        ),
        None => "unknown ([layout] ITEM_GROUP_TAG not set)".into(),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The lines of `lt thread`.
pub fn thread_lines(n: usize, t: &ThreadSample) -> Vec<String> {
    let window = RECENT_S.saturating_mul(t.frequency.max(1));
    let all: Vec<String> = t.seen.iter().map(|(id, _)| id.to_string()).collect();
    let recent: Vec<String> = t
        .seen
        .iter()
        .filter(|(_, at)| t.now.saturating_sub(*at) <= window)
        .map(|(id, _)| id.to_string())
        .collect();
    vec![format!(
        "Q{n} LT thread: this command runs on thread {}; hook threads ever [{}]; in the last {RECENT_S} s {} thread(s) [{}]; calls from threads beyond the table {}",
        t.current,
        all.join(", "),
        recent.len(),
        recent.join(", "),
        t.other
    )]
}

/// The lines of `lt fleetkey`: each fleet key against the vehicle records.
pub fn fleet_lines(n: usize, fleet: &[Tracked], records: &[(usize, Vec<u8>)]) -> Vec<String> {
    let mut out = Vec::new();
    let (mut id_hits, mut elsewhere, mut none) = (0, 0, 0);
    let u32_at = |r: &[u8], at: usize| {
        r.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    for (k, v) in fleet.iter().enumerate() {
        let by_id = records
            .iter()
            .position(|(_, r)| u32_at(r, RECORD_ID_AT) == Some(v.key));
        let found = if let Some(i) = by_id {
            id_hits += 1;
            format!("= id of record {i} ({:#x})", records[i].0)
        } else {
            let other = records.iter().enumerate().find_map(|(i, (_, r))| {
                (0..r.len().saturating_sub(3))
                    .step_by(4)
                    .find(|at| u32_at(r, *at) == Some(v.key))
                    .map(|at| (i, at))
            });
            match other {
                Some((i, at)) => {
                    elsewhere += 1;
                    format!("not an id; found at +{at:#x} of record {i}")
                }
                None => {
                    none += 1;
                    "in no record".into()
                }
            }
        };
        if k < MAX_FLEET_LINES {
            out.push(format!(
                "Q{n} LT fleetkey {:08X} at {:.0} {:.0} {:.0}: {found}",
                v.key, v.pos[0], v.pos[1], v.pos[2]
            ));
        }
    }
    out.push(format!(
        "Q{n} LT fleetkey summary: {} key(s), {id_hits} equal a record id, {elsewhere} found elsewhere in a record, {none} in no record; {} record(s) read",
        fleet.len(),
        records.len()
    ));
    out
}

/// The lines of `lt inv`: hashes with summed counts, sorted by hash.
pub fn inv_lines(n: usize, items: &[(u32, i64)]) -> Vec<String> {
    let mut by: BTreeMap<u32, (i64, usize)> = BTreeMap::new();
    for (h, c) in items {
        let e = by.entry(*h).or_default();
        e.0 = e.0.saturating_add(*c);
        e.1 += 1;
    }
    let mut out = vec![format!(
        "Q{n} LT inv: {} distinct hash(es) in {} stack(s)",
        by.len(),
        items.len()
    )];
    for (i, (h, (c, s))) in by.iter().enumerate() {
        if i >= MAX_INV_LINES {
            out.push(format!(
                "Q{n} LT inv: {} more not listed",
                by.len() - MAX_INV_LINES
            ));
            break;
        }
        out.push(format!("Q{n} LT inv {h:08X} x{c} ({s} stack(s))"));
    }
    out
}

impl LiveTest {
    pub fn new(veh: Option<VehLayout>, wallet_limit: Option<i64>, has_regions: bool) -> LiveTest {
        LiveTest {
            veh,
            wallet_limit,
            has_regions,
            due: Vec::new(),
            jobs: Vec::new(),
        }
    }

    /// Runs one `lt` line (`line` is the whole line, `n` its number in the command file).
    pub fn command(&mut self, n: usize, line: &str, ctx: &mut Ctx, out: &mut Vec<String>) {
        let words: Vec<&str> = line.split_whitespace().skip(1).collect();
        match parse(&words) {
            Err(e) => out.push(format!("Q{n} LT {e}")),
            Ok(cmd) => self.run(n, cmd, ctx, out),
        }
    }

    fn run(&mut self, n: usize, cmd: Cmd, ctx: &mut Ctx, out: &mut Vec<String>) {
        let game = &mut *ctx.game;
        match cmd {
            Cmd::Help => out.extend(HELP.iter().map(|l| format!("Q{n} LT {l}"))),
            Cmd::Date => {
                let need = [
                    CLOCK_DAY,
                    CLOCK_MONTH,
                    CLOCK_YEAR,
                    run2::CLOCK_HOURS,
                    run2::CLOCK_MINUTES,
                ];
                out.push(match missing_natives(game, &need) {
                    Some(e) => format!("Q{n} LT date {e}"),
                    None => format!(
                        "Q{n} LT date (raw): {}; compare with the date in the game",
                        clock_line(game)
                    ),
                });
            }
            Cmd::Wanted | Cmd::InVehicle | Cmd::Interior => {
                let (name, need): (&str, &[&str]) = match cmd {
                    Cmd::Wanted => ("wanted", &[run2::PLAYER_PED, WANTED]),
                    Cmd::InVehicle => (
                        "invehicle",
                        &[run2::PLAYER_PED, run4::PLAYER_VEHICLE, IN_VEHICLE],
                    ),
                    _ => ("interior", &[run2::PLAYER_PED, INTERIOR_OF]),
                };
                if let Some(e) = missing_natives(game, need) {
                    out.push(format!("Q{n} LT {name} {e}"));
                    return;
                }
                let Some(ped) = run4::player(game) else {
                    out.push(format!(
                        "Q{n} LT {name}: no player (PLAYER_PED_ID gave nothing)"
                    ));
                    return;
                };
                out.push(format!(
                    "Q{n} LT {name} (raw): {}",
                    ped_reading(game, &cmd, ped)
                ));
            }
            Cmd::Money(_) | Cmd::Hud | Cmd::Inv | Cmd::HudRefresh => {
                let Some(purse) = ctx.purse.as_deref_mut() else {
                    out.push(format!(
                        "Q{n} LT refused: the cash layer is not set up ([run3] enabled plus its [funcs]/[globals]/[layout]/[ids])"
                    ));
                    return;
                };
                match cmd {
                    Cmd::Money(screen) => money_lines(n, purse, screen, out),
                    Cmd::Hud => match MoneyView::read(purse) {
                        Ok(v) => {
                            out.push(format!(
                                "Q{n} LT hud: the host's wallet is ${} (the game's own count; bank view {}); {}; tell the cash shown on screen",
                                v.wallet,
                                bank_text(&v),
                                purse.refresh_state().unwrap_or_else(|| "no refresh state".into())
                            ));
                        }
                        Err(e) => out.push(format!("Q{n} LT hud: {e}")),
                    },
                    Cmd::Inv => match purse.items() {
                        Ok(items) => out.extend(inv_lines(n, &items)),
                        Err(e) => out.push(format!("Q{n} LT inv: {e}")),
                    },
                    _ => match purse.refresh_displays() {
                        Ok(t) => {
                            out.push(format!("Q{n} LT hudrefresh: {t}"));
                            self.due.push(Due {
                                at: ctx.now + REFRESH_CHECK_MS,
                                n,
                                what: Follow::Refresh,
                            });
                        }
                        Err(e) => out.push(format!(
                            "Q{n} LT hudrefresh refused: {e} (needs [layout] BUS_CELL_RVA, BUS_FLAG, BUS_PENDING)"
                        )),
                    },
                }
            }
            Cmd::Charge(a) | Cmd::Credit(a) => {
                let credit = matches!(cmd, Cmd::Credit(_));
                self.money_change(n, a, credit, ctx, out);
            }
            Cmd::Skip(h) => {
                let need = [run2::CLOCK_ADD, run2::CLOCK_HOURS, run2::CLOCK_MINUTES];
                if let Some(e) = missing_natives(game, &need) {
                    out.push(format!("Q{n} LT skip {e}"));
                    return;
                }
                let before = clock_line(game);
                let mut a = Args::new();
                a.u32(h).u32(0).u32(0);
                if game.call(run2::CLOCK_ADD, &a, 0).is_none() {
                    out.push(format!(
                        "Q{n} LT skip {h} h: the command could not be called"
                    ));
                    return;
                }
                out.push(format!(
                    "Q{n} LT skip {h} h asked; before: {before}; right after: {}",
                    clock_line(game)
                ));
                for ms in SKIP_CHECKS_MS {
                    self.due.push(Due {
                        at: ctx.now + ms,
                        n,
                        what: Follow::Clock(ms),
                    });
                }
            }
            Cmd::FleetKey => {
                let Some(fleet) = ctx.fleet else {
                    out.push(format!(
                        "Q{n} LT fleetkey refused: the parked-vehicle list is not set up ([layout] QRY_FLEET* entries, [run5])"
                    ));
                    return;
                };
                if fleet.is_empty() {
                    out.push(format!(
                        "Q{n} LT fleetkey: no tracked vehicles yet (wait for the FLEET lines, a few minutes after loading)"
                    ));
                    return;
                }
                let Some(veh) = &self.veh else {
                    out.push(format!(
                        "Q{n} LT fleetkey refused, missing [layout] VEH_LIST, REG_BASE"
                    ));
                    return;
                };
                match crate::vehicles::records(ctx.mem, veh) {
                    Some((_, recs)) => out.extend(fleet_lines(n, fleet, &recs)),
                    None => out.push(format!(
                        "Q{n} LT fleetkey: the vehicle record list is not readable"
                    )),
                }
            }
            Cmd::Thread => out.extend(thread_lines(n, &(ctx.threads)())),
            Cmd::Snap { .. } | Cmd::Diff | Cmd::Pause(_) => {
                if !self.has_regions {
                    out.push(format!(
                        "Q{n} LT refused, missing [layout] LT_PAUSE_A / LT_PAUSE_B (or EST_PAUSE_A/B, LT_SNAP_RVA)"
                    ));
                    return;
                }
                let (job, delay) = match cmd {
                    Cmd::Snap { label, delay_s } => (JobKind::Snap(label), delay_s),
                    Cmd::Pause(p) => (JobKind::Pause(p), 0),
                    _ => (JobKind::Diff, 0),
                };
                if delay > 0 {
                    out.push(format!("Q{n} LT snapshot in {delay} s"));
                }
                self.jobs.push((n, job, delay));
            }
            Cmd::Host(ask) => out.push(host_line(n, ask, crate::estates::ask)),
        }
    }

    fn money_change(
        &mut self,
        n: usize,
        amount: u32,
        credit: bool,
        ctx: &mut Ctx,
        out: &mut Vec<String>,
    ) {
        let what = if credit { "credit" } else { "charge" };
        let Some(purse) = ctx.purse.as_deref_mut() else {
            out.push(format!(
                "Q{n} LT {what} refused: the cash layer is not set up ([run3] enabled plus its [funcs]/[globals]/[layout]/[ids])"
            ));
            return;
        };
        let before = match MoneyView::read(purse) {
            Ok(v) => v,
            Err(e) => {
                out.push(format!("Q{n} LT {what} refused: {e}"));
                return;
            }
        };
        let w = before.wallet;
        let a = i64::from(amount);
        if !credit && a > w {
            out.push(format!(
                "Q{n} LT charge refused: the wallet holds ${w}, less than ${a}"
            ));
            return;
        }
        let limit_note = match self.wallet_limit {
            Some(l) if credit && w.saturating_add(a) > l => {
                out.push(format!(
                    "Q{n} LT credit refused: ${w} + ${a} would pass the wallet_limit ${l}"
                ));
                return;
            }
            Some(_) => "",
            None if credit => " ([estates] wallet_limit not set: not checked)",
            None => "",
        };
        let r = if credit {
            purse.give(amount)
        } else {
            purse.take(amount)
        };
        let before_text = format!("before: wallet ${w} bank view {}", bank_text(&before));
        match r {
            Ok(true) => {
                let expected = if credit { w + a } else { w - a };
                out.push(format!(
                    "Q{n} LT {what} ${a} queued{limit_note}; {before_text}; expect wallet ${expected}"
                ));
                for ms in MONEY_CHECKS_MS {
                    self.due.push(Due {
                        at: ctx.now + ms,
                        n,
                        what: Follow::Money {
                            what,
                            expected,
                            after: ms,
                        },
                    });
                }
            }
            Ok(false) => out.push(format!(
                "Q{n} LT {what} ${a}: the game refused (no transaction); {before_text}"
            )),
            Err(e) => out.push(format!("Q{n} LT {what} ${a} failed: {e}; {before_text}")),
        }
    }

    /// The follow-up reads that are due.
    pub fn step(&mut self, ctx: &mut Ctx, out: &mut Vec<String>) {
        let now = ctx.now;
        let (due, wait): (Vec<Due>, Vec<Due>) = std::mem::take(&mut self.due)
            .into_iter()
            .partition(|d| d.at <= now);
        self.due = wait;
        for d in due {
            let n = d.n;
            match d.what {
                Follow::Clock(ms) => out.push(format!(
                    "Q{n} LT skip after {} s: {}",
                    ms / 1000,
                    clock_line(ctx.game)
                )),
                Follow::Money {
                    what,
                    expected,
                    after,
                } => {
                    let text = match ctx.purse.as_deref_mut().map(|p| p.wallet()) {
                        Some(Ok(w)) => format!(
                            "wallet ${w} (expected ${expected}){}",
                            if w == expected { "" } else { " MISMATCH" }
                        ),
                        Some(Err(e)) => e,
                        None => "the cash layer is gone".into(),
                    };
                    out.push(format!(
                        "Q{n} LT {what} after {} s: {text}; tell the cash shown on screen",
                        after / 1000
                    ));
                }
                Follow::Refresh => {
                    let s = ctx
                        .purse
                        .as_deref_mut()
                        .and_then(|p| p.refresh_state())
                        .unwrap_or_else(|| "no refresh state".into());
                    out.push(format!("Q{n} LT hudrefresh after 1 s: {s}"));
                }
            }
        }
    }
}

fn ped_reading(game: &mut dyn Game, cmd: &Cmd, ped: Handle) -> String {
    let mut a = Args::new();
    a.handle(ped);
    match cmd {
        Cmd::Wanted => match game.call(WANTED, &a, 1) {
            Some(r) => format!("{WANTED} = {} (cell {:#x})", r.u32() as i32, r.0[0]),
            None => format!("{WANTED} could not be called"),
        },
        Cmd::Interior => match game.call(INTERIOR_OF, &a, 1) {
            Some(r) => format!("{INTERIOR_OF} = {} ({:#x})", r.u32(), r.u32()),
            None => format!("{INTERIOR_OF} could not be called"),
        },
        _ => {
            let Some(v) = game
                .call(run4::PLAYER_VEHICLE, &Args::new(), 2)
                .map(|r| r.handle())
            else {
                return format!("{} could not be called", run4::PLAYER_VEHICLE);
            };
            if v == Handle::default() {
                return format!(
                    "{} = none (no current or last vehicle)",
                    run4::PLAYER_VEHICLE
                );
            }
            let mut b = Args::new();
            b.handle(ped).handle(v);
            let inside = game
                .call(IN_VEHICLE, &b, 1)
                .map_or("could not be called".to_string(), |r| {
                    format!("{} (cell {:#x})", r.bool(), r.0[0])
                });
            format!(
                "{} = {:#x}:{:#x}, {IN_VEHICLE} = {inside}",
                run4::PLAYER_VEHICLE,
                v.0[0],
                v.0[1]
            )
        }
    }
}

/// `lt money`: the wallet (the game's own count, what the host uses), every stack group, every
/// stack whose count differs from the most common one (index, count, group, head), and with
/// the screen figures a MATCH/MISMATCH line for cash and bank.
fn money_lines(
    n: usize,
    purse: &mut (dyn Purse + Send),
    screen: Option<(i64, i64)>,
    out: &mut Vec<String>,
) {
    let s = match purse.read() {
        Ok(s) => s,
        Err(e) => {
            out.push(format!("Q{n} LT money: {e}"));
            return;
        }
    };
    let tags: Vec<Option<u32>> = s.stacks.iter().map(|k| purse.group_tag(k)).collect();
    let pairs: Vec<(i64, Option<u32>)> = s
        .stacks
        .iter()
        .zip(&tags)
        .map(|(k, t)| (k.count, *t))
        .collect();
    let v = MoneyView::new(s.total, &pairs);
    out.push(format!(
        "Q{n} LT money: wallet ${} (the game's own count; the host uses only this); {} stack(s) hold ${} in all; bank view {}",
        v.wallet,
        v.stacks,
        v.all,
        bank_text(&v)
    ));
    for g in v.groups.iter().take(MAX_GROUP_LINES) {
        out.push(format!(
            "Q{n} LT money group {}: {} stack(s), ${}, largest ${}",
            tag_text(g.tag),
            g.stacks,
            g.sum,
            g.largest
        ));
    }
    // the most common count (the capped bank stacks) is summed up, every other stack is listed
    let mut seen: HashMap<i64, usize> = HashMap::new();
    for k in &s.stacks {
        *seen.entry(k.count).or_default() += 1;
    }
    let common = seen
        .iter()
        .max_by_key(|(c, m)| (**m, **c))
        .map(|(c, m)| (*c, *m));
    let mut listed = 0;
    for (i, (k, t)) in s.stacks.iter().zip(&tags).enumerate() {
        if common.is_some_and(|(c, m)| m > 1 && k.count == c) {
            continue;
        }
        listed += 1;
        if listed > MAX_STACK_LINES {
            continue;
        }
        out.push(format!(
            "Q{n} LT money stack {i}: count {} group {} head {}",
            k.count,
            tag_text(*t),
            hex(&k.head[..k.head.len().min(48)])
        ));
    }
    if let Some((c, m)) = common.filter(|(_, m)| *m > 1) {
        out.push(format!(
            "Q{n} LT money: {m} stack(s) of ${c} not listed; {listed} listed{}",
            if listed > MAX_STACK_LINES {
                format!(" (first {MAX_STACK_LINES} shown)")
            } else {
                String::new()
            }
        ));
    }
    if let Some((cash, bank)) = screen {
        out.push(format!(
            "Q{n} LT money check cash: screen ${cash}, wallet ${} {}",
            v.wallet,
            if v.wallet == cash {
                "MATCH"
            } else {
                "MISMATCH"
            }
        ));
        let bank_line = match v.match_bank(bank) {
            Some(BankMatch::Group(t)) => format!("MATCH: the sum of group {}", tag_text(t)),
            Some(BankMatch::GroupLessWallet(t)) => format!(
                "MATCH: the sum of group {} less the wallet (the wallet stack sits in it)",
                tag_text(t)
            ),
            Some(BankMatch::AllLessWallet) => "MATCH: every stack less the wallet".into(),
            None => format!(
                "MISMATCH: no group, no group less the wallet, not every stack less the wallet (all less wallet ${})",
                v.all.saturating_sub(v.wallet)
            ),
        };
        out.push(format!(
            "Q{n} LT money check bank: screen ${bank}, bank view {}; {bank_line}",
            bank_text(&v)
        ));
    }
}

/// One region of bytes the snapshots read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub name: String,
    pub start: usize,
    pub len: usize,
    /// The candidate cell inside the region (for the offsets printed and for `lt pause`).
    pub cell: Option<usize>,
}

/// The regions the private `[layout]` names: a window around each pause candidate (doubles
/// dropped) and the optional extra region.
pub fn regions_from(layout: &HashMap<String, usize>, base: usize) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    for key in PAUSE_KEYS {
        let Some(rva) = layout.get(key) else { continue };
        let cell = base + rva;
        if out.iter().any(|r| r.cell == Some(cell)) {
            continue;
        }
        out.push(Region {
            name: key.to_string(),
            start: cell.saturating_sub(AROUND),
            len: 2 * AROUND,
            cell: Some(cell),
        });
    }
    if let Some(rva) = layout.get(SNAP_RVA) {
        out.push(Region {
            name: SNAP_RVA.to_string(),
            start: base + rva,
            len: layout
                .get(SNAP_LEN)
                .copied()
                .unwrap_or(0x100)
                .clamp(1, MAX_SNAP_LEN),
            cell: None,
        });
    }
    out
}

/// The logger side: the regions, the snapshots taken and the jobs waiting.
pub struct Snaps {
    regions: Vec<Region>,
    base: usize,
    taken: HashMap<char, Vec<Option<Vec<u8>>>>,
    jobs: VecDeque<(Instant, usize, JobKind)>,
}

impl Snaps {
    pub fn new(regions: Vec<Region>, base: usize) -> Snaps {
        Snaps {
            regions,
            base,
            taken: HashMap::new(),
            jobs: VecDeque::new(),
        }
    }

    fn label(&self, r: &Region, i: usize) -> String {
        let at = r.start + i;
        let rel = match r.cell {
            Some(c) if at >= c => format!("+{:#x}", at - c),
            Some(c) => format!("-{:#x}", c - at),
            None => format!("+{i:#x}"),
        };
        format!("{}{rel} (rva {:#x})", r.name, at.wrapping_sub(self.base))
    }

    /// Runs one job now.
    pub fn run(&mut self, mem: &dyn Mem, n: usize, job: &JobKind, out: &mut Vec<String>) {
        match job {
            JobKind::Snap(l) => {
                let got: Vec<Option<Vec<u8>>> = self
                    .regions
                    .iter()
                    .map(|r| mem.bytes(r.start, r.len))
                    .collect();
                let bad = got.iter().filter(|g| g.is_none()).count();
                out.push(format!(
                    "Q{n} LT snap {l}: {} region(s), {bad} unreadable",
                    got.len()
                ));
                self.taken.insert(*l, got);
            }
            JobKind::Diff => {
                let (Some(a), Some(b)) = (self.taken.get(&'A'), self.taken.get(&'B')) else {
                    out.push(format!(
                        "Q{n} LT diff: take `lt snap A` and `lt snap B` first"
                    ));
                    return;
                };
                let mut lines = Vec::new();
                let mut count = 0usize;
                for (k, r) in self.regions.iter().enumerate() {
                    let (Some(Some(x)), Some(Some(y))) = (a.get(k), b.get(k)) else {
                        continue;
                    };
                    for (i, (p, q)) in x.iter().zip(y.iter()).enumerate() {
                        if p != q {
                            count += 1;
                            if lines.len() < MAX_DIFF_LINES {
                                lines.push(format!(
                                    "Q{n} LT diff {}: A {p:02x} -> B {q:02x}",
                                    self.label(r, i)
                                ));
                            }
                        }
                    }
                }
                out.extend(lines);
                out.push(format!(
                    "Q{n} LT diff: {count} byte(s) differ in {} region(s){}",
                    self.regions.len(),
                    if count > MAX_DIFF_LINES {
                        format!(", first {MAX_DIFF_LINES} listed")
                    } else {
                        String::new()
                    }
                ));
            }
            JobKind::Pause(p) => {
                let vals: Vec<String> = self
                    .regions
                    .iter()
                    .filter_map(|r| r.cell.map(|c| (r, c)))
                    .map(|(r, c)| {
                        format!(
                            "{} = {}",
                            r.name,
                            mem.u8(c)
                                .map_or("unreadable".into(), |v| format!("{v:02x}"))
                        )
                    })
                    .collect();
                let label = match p {
                    Some(true) => " (owner: paused)",
                    Some(false) => " (owner: not paused)",
                    None => "",
                };
                out.push(format!("Q{n} LT pause{label}: {}", vals.join(", ")));
            }
        }
    }

    pub fn push(&mut self, n: usize, job: JobKind, delay_s: u64, now: Instant) {
        self.jobs
            .push_back((now + Duration::from_secs(delay_s), n, job));
    }

    /// Runs the jobs that are due, in the order they were asked (a later job waits for an
    /// earlier delayed one, so `lt diff` after `lt snap B 10` sees B).
    pub fn tick(&mut self, mem: &dyn Mem, now: Instant, out: &mut Vec<String>) {
        while self.jobs.front().is_some_and(|j| j.0 <= now) {
            let Some((_, n, job)) = self.jobs.pop_front() else {
                break;
            };
            self.run(mem, n, &job, out);
        }
    }
}

// The glue to the frame hook, the query channel and the logger thread.

static INBOX: Mutex<VecDeque<(usize, String)>> = Mutex::new(VecDeque::new());
static FRAME: Mutex<Option<LiveTest>> = Mutex::new(None);
static LOGGER: Mutex<Option<Snaps>> = Mutex::new(None);

/// Sets the probes up (once, before the frame hook runs).
pub fn configure(
    veh: Option<VehLayout>,
    wallet_limit: Option<i64>,
    regions: Vec<Region>,
    base: usize,
) {
    if let Ok(mut f) = FRAME.lock() {
        *f = Some(LiveTest::new(veh, wallet_limit, !regions.is_empty()));
    }
    if let Ok(mut l) = LOGGER.lock() {
        *l = Some(Snaps::new(regions, base));
    }
}

/// The answer to a host request: queued (the follow-up lines come from the estates frame) or why
/// not. `ask` only queues; it never runs the host on the calling thread.
fn host_line(
    n: usize,
    ask: HostAsk,
    queue: impl FnOnce(usize, HostAsk) -> Result<String, String>,
) -> String {
    let what = ask.label();
    match queue(n, ask) {
        Ok(s) => format!("Q{n} LT {what}: {s}"),
        Err(e) => format!("Q{n} LT {what} {e}"),
    }
}

/// The answer to an `lt enter/leave/furnish` line, handled at once on the query channel's thread
/// (they need no frame of the experiments, only the estates host's queue); `None` for the others.
fn route(
    n: usize,
    line: &str,
    queue: impl FnOnce(usize, HostAsk) -> Result<String, String>,
) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().skip(1).collect();
    if !matches!(words.first(), Some(&("enter" | "leave" | "furnish"))) {
        return None;
    }
    Some(match parse(&words) {
        Ok(Cmd::Host(ask)) => host_line(n, ask, queue),
        Ok(_) => format!("Q{n} LT not a host request"),
        Err(e) => format!("Q{n} LT {e}"),
    })
}

/// An `lt` line from the query channel: a host request is queued for the estates frame at once
/// (its answer goes to `out`), every other probe runs on the next call of [`on_frame`].
pub fn submit(n: usize, line: &str, out: &mut Vec<String>) {
    if let Some(l) = route(n, line, crate::estates::ask) {
        out.push(l);
        return;
    }
    if let Ok(mut q) = INBOX.lock() {
        if q.len() < 64 {
            q.push_back((n, line.to_owned()));
        }
    }
}

fn real_threads() -> ThreadSample {
    ThreadSample {
        current: crate::win::thread_id(),
        seen: crate::probe::threads_seen(),
        other: crate::probe::other_threads(),
        now: crate::win::qpc(),
        frequency: crate::win::qpc_frequency(),
    }
}

/// Called each frame by the experiments: runs the waiting `lt` lines and the follow-ups. Never
/// blocks (a busy lock means: next frame).
pub fn on_frame(
    game: &mut dyn Game,
    purse: Option<&mut (dyn Purse + Send + 'static)>,
    fleet: Option<&[Tracked]>,
    now: u64,
    out: &mut Vec<String>,
) {
    let Ok(mut guard) = FRAME.try_lock() else {
        return;
    };
    let Some(lt) = guard.as_mut() else {
        return;
    };
    let lines: Vec<(usize, String)> = INBOX
        .try_lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default();
    let mut ctx = Ctx {
        game,
        purse,
        mem: &crate::scripts::RealMem,
        fleet,
        now,
        threads: real_threads,
    };
    for (n, line) in lines {
        lt.command(n, &line, &mut ctx, out);
    }
    lt.step(&mut ctx, out);
    if !lt.jobs.is_empty() {
        if let Ok(mut l) = LOGGER.try_lock() {
            if let Some(s) = l.as_mut() {
                let t = Instant::now();
                for (n, job, delay) in lt.jobs.drain(..) {
                    s.push(n, job, delay, t);
                }
            }
        }
    }
}

/// Called by the logger thread every few dozen milliseconds: the snapshot jobs that are due.
pub fn logger_tick() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(mut l) = LOGGER.lock() {
        if let Some(s) = l.as_mut() {
            s.tick(&crate::scripts::RealMem, Instant::now(), &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::money::{Snapshot, Stack};
    use crate::natives::Results;
    use std::collections::{BTreeMap, HashSet};

    #[derive(Default)]
    struct FakeGame {
        have: HashSet<&'static str>,
        values: HashMap<&'static str, [u64; 2]>,
        calls: Vec<(String, Vec<u64>)>,
    }

    impl FakeGame {
        fn with(names: &[&'static str]) -> FakeGame {
            FakeGame {
                have: names.iter().copied().collect(),
                ..Default::default()
            }
        }
        fn set(&mut self, name: &'static str, v: [u64; 2]) {
            self.values.insert(name, v);
        }
    }

    impl Game for FakeGame {
        fn call(&mut self, name: &str, args: &Args, _results: u32) -> Option<Results> {
            if !self.have.contains(name) {
                return None;
            }
            self.calls.push((name.to_string(), args.cells().to_vec()));
            if name == run2::CLOCK_ADD {
                let h = self.values.get(run2::CLOCK_HOURS).map_or(0, |v| v[0]);
                self.values
                    .insert(run2::CLOCK_HOURS, [(h + args.cells()[0]) % 24, 0]);
            }
            let mut r = Results::default();
            if let Some(v) = self.values.get(name) {
                r.0[0] = v[0];
                r.0[1] = v[1];
            }
            Some(r)
        }
        fn available(&self, name: &str) -> bool {
            self.have.contains(name)
        }
    }

    #[derive(Default)]
    struct FakePurse {
        stacks: Vec<i64>,
        /// Group tags per stack (empty: no tags, like a private file without ITEM_GROUP_TAG).
        tags: Vec<Option<u32>>,
        refuse: bool,
        items: Vec<(u32, i64)>,
        refresh: bool,
    }

    impl Purse for FakePurse {
        fn read(&mut self) -> Result<Snapshot, String> {
            Ok(Snapshot {
                // the game's own count: the wallet stack (the first), never a sum of stacks
                total: self.stacks.first().copied().unwrap_or(0),
                stacks: self
                    .stacks
                    .iter()
                    .enumerate()
                    .map(|(i, c)| Stack {
                        count: *c,
                        head: match self.tags.get(i) {
                            Some(Some(t)) => t.to_le_bytes().to_vec(),
                            _ => vec![0xAB; 0x20],
                        },
                    })
                    .collect(),
            })
        }
        fn group_tag(&self, stack: &Stack) -> Option<u32> {
            if self.tags.is_empty() {
                return None;
            }
            let b = stack.head.get(..4)?;
            Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        }
        fn give(&mut self, n: u32) -> Result<bool, String> {
            if self.refuse {
                return Ok(false);
            }
            self.stacks[0] += i64::from(n);
            Ok(true)
        }
        fn take(&mut self, n: u32) -> Result<bool, String> {
            if self.refuse {
                return Ok(false);
            }
            self.stacks[0] -= i64::from(n);
            Ok(true)
        }
        fn adjust_stack(&mut self, _: usize, _: i64, _: i64) -> Result<i64, String> {
            Err("not used".into())
        }
        fn items(&mut self) -> Result<Vec<(u32, i64)>, String> {
            Ok(self.items.clone())
        }
        fn refresh_displays(&mut self) -> Result<String, String> {
            if self.refresh {
                Ok("refresh flag set (was 0, pending events 0)".into())
            } else {
                Err("no event bus configured".into())
            }
        }
        fn refresh_state(&mut self) -> Option<String> {
            self.refresh
                .then(|| "refresh flag 0, pending events 1".into())
        }
    }

    #[derive(Default)]
    struct FakeMem(BTreeMap<usize, u8>);
    impl FakeMem {
        fn put(&mut self, at: usize, b: &[u8]) {
            for (i, x) in b.iter().enumerate() {
                self.0.insert(at + i, *x);
            }
        }
    }
    impl Mem for FakeMem {
        fn bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
            (0..len).map(|i| self.0.get(&(addr + i)).copied()).collect()
        }
    }

    fn no_threads() -> ThreadSample {
        ThreadSample {
            current: 7,
            seen: vec![(7, 1_000), (9, 10)],
            other: 0,
            now: 1_100,
            frequency: 10,
        }
    }

    const ALL: [&str; 11] = [
        run2::PLAYER_PED,
        run2::CLOCK_HOURS,
        run2::CLOCK_MINUTES,
        run2::CLOCK_ADD,
        CLOCK_DAY,
        CLOCK_MONTH,
        CLOCK_YEAR,
        WANTED,
        IN_VEHICLE,
        INTERIOR_OF,
        run4::PLAYER_VEHICLE,
    ];

    fn run_lines(
        lt: &mut LiveTest,
        game: &mut FakeGame,
        purse: Option<&mut FakePurse>,
        lines: &[&str],
        now: u64,
    ) -> Vec<String> {
        let mem = FakeMem::default();
        let mut ctx = Ctx {
            game,
            purse: purse.map(|p| p as &mut (dyn Purse + Send)),
            mem: &mem,
            fleet: None,
            now,
            threads: no_threads,
        };
        let mut out = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            lt.command(i + 1, l, &mut ctx, &mut out);
        }
        lt.step(&mut ctx, &mut out);
        out
    }

    fn step_at(
        lt: &mut LiveTest,
        game: &mut FakeGame,
        purse: Option<&mut FakePurse>,
        now: u64,
    ) -> Vec<String> {
        run_lines(lt, game, purse, &[], now)
    }

    #[test]
    fn every_write_needs_go_as_the_last_word() {
        for line in [
            "charge 10",
            "credit 10",
            "hudrefresh",
            "skip 2",
            "charge go 10",
            "skip 2 go now",
            "enter loft_01",
            "leave loft_01",
            "furnish 1234ABCD on",
            "charge 10 Go",
        ] {
            let w: Vec<&str> = line.split_whitespace().collect();
            assert!(parse(&w).is_err(), "{line} must be refused");
        }
        assert_eq!(parse(&["charge", "10", "go"]), Ok(Cmd::Charge(10)));
        assert_eq!(parse(&["credit", "100", "go"]), Ok(Cmd::Credit(100)));
        assert_eq!(parse(&["hudrefresh", "go"]), Ok(Cmd::HudRefresh));
        assert_eq!(parse(&["skip", "24", "go"]), Ok(Cmd::Skip(24)));
        assert_eq!(
            parse(&["enter", "loft_01", "go"]),
            Ok(Cmd::Host(HostAsk::Enter("loft_01".into())))
        );
        assert_eq!(
            parse(&["leave", "loft_01", "go"]),
            Ok(Cmd::Host(HostAsk::Leave("loft_01".into())))
        );
        assert_eq!(
            parse(&["furnish", "1234ABCD", "off", "go"]),
            Ok(Cmd::Host(HostAsk::Furnish {
                id: None,
                set: "1234ABCD".into(),
                on: false
            }))
        );
        assert_eq!(
            parse(&["furnish", "loft_01", "1234ABCD", "on", "go"]),
            Ok(Cmd::Host(HostAsk::Furnish {
                id: Some("loft_01".into()),
                set: "1234ABCD".into(),
                on: true
            }))
        );
        for bad in [
            "furnish 1234ABCD maybe go",
            "furnish go",
            "furnish a b c d go",
            "enter go",
            "enter a b go",
            "leave a go now",
        ] {
            let w: Vec<&str> = bad.split_whitespace().collect();
            assert!(parse(&w).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn host_requests_are_answered_on_the_query_thread_and_only_queued() {
        let mut asked = Vec::new();
        let mut queue = |n: usize, a: HostAsk| {
            asked.push((n, a));
            Ok("queued".to_string())
        };
        assert_eq!(
            route(4, "lt enter house_a go", &mut queue),
            Some("Q4 LT enter house_a: queued".into())
        );
        assert_eq!(
            route(5, "lt furnish 0000BEEF on go", &mut queue),
            Some("Q5 LT furnish 0000BEEF on: queued".into())
        );
        // without go nothing is asked
        let l = route(6, "lt leave house_a", &mut queue).unwrap();
        assert!(l.starts_with("Q6 LT `lt leave` changes the game"), "{l}");
        // other probes wait for the frame of the experiments
        assert_eq!(route(7, "lt money", &mut queue), None);
        assert_eq!(route(8, "lt", &mut queue), None);
        assert_eq!(asked.len(), 2);
        let refused = route(9, "lt leave house_a go", |_, _| {
            Err("refused: [estates] estates_enabled is off".to_string())
        });
        assert_eq!(
            refused,
            Some("Q9 LT leave house_a refused: [estates] estates_enabled is off".into())
        );
    }

    #[test]
    fn arguments_are_bounded() {
        for bad in [
            &["charge", "0", "go"][..],
            &["charge", "101", "go"],
            &["credit", "-5", "go"],
            &["credit", "0x10", "go"],
            &["skip", "0", "go"],
            &["skip", "25", "go"],
            &["snap", "C"],
            &["snap", "A", "61"],
            &["snap", "A", "1", "2"],
            &["pause", "maybe"],
            &["date", "now"],
            &["bogus"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse(&[]), Ok(Cmd::Help));
        assert_eq!(
            parse(&["snap", "b", "60"]),
            Ok(Cmd::Snap {
                label: 'B',
                delay_s: 60
            })
        );
        assert_eq!(
            parse(&["snap", "A"]),
            Ok(Cmd::Snap {
                label: 'A',
                delay_s: 0
            })
        );
        assert_eq!(parse(&["pause", "on"]), Ok(Cmd::Pause(Some(true))));
    }

    #[test]
    fn reads_refuse_and_name_missing_private_entries() {
        let mut lt = LiveTest::new(None, None, false);
        let mut g = FakeGame::with(&[run2::PLAYER_PED]);
        let out = run_lines(
            &mut lt,
            &mut g,
            None,
            &[
                "lt date",
                "lt wanted",
                "lt invehicle",
                "lt interior",
                "lt money",
                "lt charge 5 go",
                "lt skip 1 go",
                "lt fleetkey",
                "lt snap A",
                "lt hudrefresh go",
                "lt charge 5",
            ],
            0,
        );
        assert!(
            out[0].contains("missing [natives] GET_CLOCK_DAY_OF_MONTH"),
            "{out:?}"
        );
        assert!(out[1].contains("[natives] GET_PED_WANTED_LEVEL"), "{out:?}");
        assert!(out[2].contains("[natives] GET_PLAYER_VEHICLE"), "{out:?}");
        assert!(
            out[3].contains("[natives] GET_INTERIOR_FROM_ENTITY"),
            "{out:?}"
        );
        assert!(out[4].contains("cash layer is not set up"), "{out:?}");
        assert!(out[5].contains("charge refused"), "{out:?}");
        assert!(out[6].contains("[natives] ADD_TO_CLOCK_TIME"), "{out:?}");
        assert!(out[7].contains("not set up"), "{out:?}");
        assert!(out[8].contains("LT_PAUSE_A"), "{out:?}");
        assert!(out[9].contains("cash layer"), "{out:?}");
        assert!(out[10].contains("end the line with `go`"), "{out:?}");
        assert!(out.iter().all(|l| l.starts_with('Q')));
        // nothing was called that changes the game
        assert!(g.calls.iter().all(|(n, _)| n != run2::CLOCK_ADD));
        assert!(lt.jobs.is_empty());
    }

    #[test]
    fn date_and_player_readings_are_raw() {
        let mut lt = LiveTest::new(None, None, false);
        let mut g = FakeGame::with(&ALL);
        g.set(CLOCK_DAY, [11, 0]);
        g.set(CLOCK_MONTH, [11, 0]);
        g.set(CLOCK_YEAR, [2026, 0]);
        g.set(run2::CLOCK_HOURS, [7, 0]);
        g.set(run2::CLOCK_MINUTES, [5, 0]);
        g.set(run2::PLAYER_PED, [0x10, 0x20]);
        g.set(WANTED, [2, 0]);
        g.set(INTERIOR_OF, [0x181, 0]);
        g.set(run4::PLAYER_VEHICLE, [0x33, 0x44]);
        g.set(IN_VEHICLE, [1, 0]);
        let out = run_lines(
            &mut lt,
            &mut g,
            None,
            &[
                "lt date",
                "lt wanted",
                "lt interior",
                "lt invehicle",
                "lt thread",
            ],
            0,
        );
        assert_eq!(
            out[0],
            "Q1 LT date (raw): day 11 month 11 year 2026 time 07:05; compare with the date in the game"
        );
        assert!(out[1].contains("GET_PED_WANTED_LEVEL = 2"), "{out:?}");
        assert!(out[2].contains("= 385 (0x181)"), "{out:?}");
        assert!(
            out[3].contains("0x33:0x44") && out[3].contains("= true"),
            "{out:?}"
        );
        assert!(
            out[4].contains("thread 7") && out[4].contains("in the last 60 s 1 thread(s) [7]"),
            "{out:?}"
        );
        // the player handle went to the wanted command
        let w = g.calls.iter().find(|(n, _)| n == WANTED).unwrap();
        assert_eq!(w.1, vec![0x10, 0x20]);
        // no vehicle: no in-vehicle call
        g.set(run4::PLAYER_VEHICLE, [0, 0]);
        let out = run_lines(&mut lt, &mut g, None, &["lt invehicle"], 0);
        assert!(out[0].contains("none"), "{out:?}");
    }

    #[test]
    fn money_shows_the_games_count_as_the_wallet_and_lists_the_odd_stacks() {
        let mut lt = LiveTest::new(None, None, false);
        let mut g = FakeGame::default();
        let mut p = FakePurse {
            stacks: vec![500, 2_500_000, 2_500_000, -1],
            ..Default::default()
        };
        let out = run_lines(&mut lt, &mut g, Some(&mut p), &["lt money", "lt hud"], 0);
        assert!(
            out[0].contains("wallet $500 (the game's own count")
                && out[0].contains("4 stack(s) hold $5000499 in all")
                && out[0].contains("bank view unknown"),
            "{out:?}"
        );
        assert!(
            out[1].contains("group ?: 4 stack(s), $5000499, largest $2500000"),
            "{out:?}"
        );
        assert!(
            out[2].contains("stack 0: count 500 group ? head abababab"),
            "{out:?}"
        );
        assert!(out[3].contains("stack 3: count -1"), "{out:?}");
        assert!(
            out[4].contains("2 stack(s) of $2500000 not listed; 2 listed"),
            "{out:?}"
        );
        assert!(
            out[5].contains("wallet is $500") && out[5].contains("tell the cash"),
            "{out:?}"
        );
    }

    #[test]
    fn money_checks_the_screen_figures_on_the_measured_shape() {
        let mut lt = LiveTest::new(None, None, false);
        let mut g = FakeGame::default();
        let mut shape = crate::money::measured_shape();
        // the wallet stack first, as the fake purse counts it
        let w = shape.iter().position(|s| s.0 == 831).unwrap();
        let wallet = shape.remove(w);
        shape.insert(0, wallet);
        let mut p = FakePurse {
            stacks: shape.iter().map(|s| s.0).collect(),
            tags: shape.iter().map(|s| s.1).collect(),
            ..Default::default()
        };
        let out = run_lines(
            &mut lt,
            &mut g,
            Some(&mut p),
            &["lt money 831 998621805", "lt money 832 5"],
            0,
        );
        assert!(out[0].contains("wallet $831"), "{out:?}");
        assert!(out[0].contains("674 stack(s) hold $1000622636"), "{out:?}");
        assert!(out[1].contains("group 11110001: 669 stack(s)"), "{out:?}");
        assert!(
            out[2].contains("group 22220002: 5 stack(s), $2000000"),
            "{out:?}"
        );
        let check: Vec<&String> = out.iter().filter(|l| l.contains("check")).collect();
        assert_eq!(check.len(), 4, "{out:?}");
        assert!(
            check[0].contains("screen $831, wallet $831 MATCH"),
            "{out:?}"
        );
        assert!(
            check[1].contains("MATCH: the sum of group 11110001 less the wallet"),
            "{out:?}"
        );
        assert!(check[2].ends_with("MISMATCH"), "{out:?}");
        assert!(check[3].contains("bank: screen $5") && check[3].contains("MISMATCH"));
        // every stack but the 665 capped ones is listed
        assert!(out
            .iter()
            .any(|l| l.contains("665 stack(s) of $1500000 not listed; 9 listed")));
    }

    #[test]
    fn money_takes_both_screen_figures_or_none() {
        assert_eq!(parse(&["money"]), Ok(Cmd::Money(None)));
        assert_eq!(
            parse(&["money", "831", "5"]),
            Ok(Cmd::Money(Some((831, 5))))
        );
        for bad in [
            &["money", "1"][..],
            &["money", "1", "x"],
            &["money", "-1", "2"],
            &["money", "1", "2", "3"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn charge_and_credit_check_the_wallet_and_read_again() {
        let mut g = FakeGame::default();
        let mut p = FakePurse {
            stacks: vec![50, 2_500_000],
            ..Default::default()
        };
        let mut lt = LiveTest::new(None, Some(100), false);
        let out = run_lines(&mut lt, &mut g, Some(&mut p), &["lt charge 60 go"], 0);
        assert!(out[0].contains("holds $50, less than $60"), "{out:?}");
        let out = run_lines(&mut lt, &mut g, Some(&mut p), &["lt credit 51 go"], 0);
        assert!(
            out[0].contains("would pass the wallet_limit $100"),
            "{out:?}"
        );
        assert_eq!(p.stacks, vec![50, 2_500_000], "nothing changed");
        let out = run_lines(&mut lt, &mut g, Some(&mut p), &["lt charge 10 go"], 0);
        assert!(
            out[0].contains("charge $10 queued") && out[0].contains("expect wallet $40"),
            "{out:?}"
        );
        assert!(
            out[0].contains("before: wallet $50 bank view unknown"),
            "{out:?}"
        );
        assert!(step_at(&mut lt, &mut g, Some(&mut p), 999).is_empty());
        let out = step_at(&mut lt, &mut g, Some(&mut p), 1_000);
        assert_eq!(out.len(), 1);
        assert!(
            out[0].contains("after 1 s: wallet $40 (expected $40)"),
            "{out:?}"
        );
        let out = step_at(&mut lt, &mut g, Some(&mut p), 3_000);
        assert!(out[0].contains("after 3 s"), "{out:?}");
        assert!(step_at(&mut lt, &mut g, Some(&mut p), 10_000).is_empty());
        // without a limit a credit goes through with a note; a refusal by the game is said
        let mut lt = LiveTest::new(None, None, false);
        let out = run_lines(&mut lt, &mut g, Some(&mut p), &["lt credit 10 go"], 0);
        assert!(out[0].contains("wallet_limit not set"), "{out:?}");
        p.stacks[0] = 0;
        p.refuse = true;
        let out = run_lines(&mut lt, &mut g, Some(&mut p), &["lt credit 1 go"], 5_000);
        assert!(out[0].contains("the game refused"), "{out:?}");
    }

    #[test]
    fn skip_reads_the_clock_after_1_5_and_30_seconds() {
        let mut lt = LiveTest::new(None, None, false);
        let mut g = FakeGame::with(&ALL);
        g.set(run2::CLOCK_HOURS, [22, 0]);
        let out = run_lines(&mut lt, &mut g, None, &["lt skip 3 go"], 100);
        assert!(
            out[0].contains("before: day 0 month 0 year 0 time 22:00"),
            "{out:?}"
        );
        assert!(
            out[0].contains("right after: day 0 month 0 year 0 time 01:00"),
            "{out:?}"
        );
        let add = g.calls.iter().find(|(n, _)| n == run2::CLOCK_ADD).unwrap();
        assert_eq!(add.1, vec![3, 0, 0]);
        let mut seen = Vec::new();
        for t in [1_100, 5_100, 30_100, 60_000] {
            seen.push(step_at(&mut lt, &mut g, None, t).len());
        }
        assert_eq!(seen, vec![1, 1, 1, 0]);
    }

    #[test]
    fn inventory_and_refresh_go_through_the_purse() {
        let mut lt = LiveTest::new(None, None, false);
        let mut g = FakeGame::default();
        let mut p = FakePurse {
            stacks: vec![1],
            items: vec![(0xB, 2), (0xA, 1), (0xB, 3)],
            ..Default::default()
        };
        let out = run_lines(
            &mut lt,
            &mut g,
            Some(&mut p),
            &["lt inv", "lt hudrefresh go"],
            0,
        );
        assert_eq!(out[0], "Q1 LT inv: 2 distinct hash(es) in 3 stack(s)");
        assert_eq!(out[1], "Q1 LT inv 0000000A x1 (1 stack(s))");
        assert_eq!(out[2], "Q1 LT inv 0000000B x5 (2 stack(s))");
        assert!(
            out[3].contains("refused: no event bus") && out[3].contains("BUS_CELL_RVA"),
            "{out:?}"
        );
        p.refresh = true;
        let out = run_lines(&mut lt, &mut g, Some(&mut p), &["lt hudrefresh go"], 0);
        assert!(out[0].contains("refresh flag set"), "{out:?}");
        let out = step_at(&mut lt, &mut g, Some(&mut p), 1_000);
        assert!(out[0].contains("after 1 s: refresh flag 0"), "{out:?}");
        let many: Vec<(u32, i64)> = (0..100).map(|h| (h, 1)).collect();
        let lines = inv_lines(4, &many);
        assert_eq!(lines.len(), 1 + MAX_INV_LINES + 1);
        assert!(lines.last().unwrap().contains("20 more"));
    }

    #[test]
    fn fleet_keys_are_matched_against_record_ids() {
        let rec = |id: u32, extra: Option<(usize, u32)>| {
            let mut r = vec![0u8; 224];
            r[16..20].copy_from_slice(&id.to_le_bytes());
            if let Some((at, v)) = extra {
                r[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
            r
        };
        let records = vec![
            (0x1000, rec(0xAAAA, None)),
            (0x2000, rec(0xBBBB, Some((0x40, 0xCCCC)))),
        ];
        let t = |key| Tracked {
            key,
            pos: [1.0, 2.0, 3.0],
            heading: 0.0,
        };
        let out = fleet_lines(3, &[t(0xBBBB), t(0xCCCC), t(0xDDDD)], &records);
        assert!(
            out[0].contains("0000BBBB") && out[0].contains("= id of record 1 (0x2000)"),
            "{out:?}"
        );
        assert!(out[1].contains("found at +0x40 of record 1"), "{out:?}");
        assert!(out[2].contains("in no record"), "{out:?}");
        assert_eq!(
            out[3],
            "Q3 LT fleetkey summary: 3 key(s), 1 equal a record id, 1 found elsewhere in a record, 1 in no record; 2 record(s) read"
        );
        let many: Vec<Tracked> = (0..40).map(t).collect();
        assert_eq!(fleet_lines(1, &many, &records).len(), MAX_FLEET_LINES + 1);
    }

    #[test]
    fn snapshots_diff_the_candidate_bytes() {
        let base = 0x1_4000_0000;
        let mut layout = HashMap::new();
        layout.insert("LT_PAUSE_A".to_string(), 0x100);
        layout.insert("EST_PAUSE_A".to_string(), 0x100); // the same cell: listed once
        layout.insert("LT_PAUSE_B".to_string(), 0x200);
        let regions = regions_from(&layout, base);
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0].start, base + 0x100 - AROUND);
        let mut mem = FakeMem::default();
        mem.put(base + 0x100 - AROUND, &[0u8; 32]);
        mem.put(base + 0x200 - AROUND, &[0u8; 32]);
        let mut s = Snaps::new(regions, base);
        let t0 = Instant::now();
        let mut out = Vec::new();
        s.push(1, JobKind::Diff, 0, t0);
        s.push(2, JobKind::Snap('A'), 0, t0);
        s.push(3, JobKind::Snap('B'), 5, t0);
        s.push(4, JobKind::Diff, 0, t0);
        s.tick(&mem, t0, &mut out);
        assert!(out[0].contains("snap A` and `lt snap B` first"), "{out:?}");
        assert_eq!(out[1], "Q2 LT snap A: 2 region(s), 0 unreadable");
        assert_eq!(out.len(), 2, "the diff waits for the delayed snapshot");
        mem.put(base + 0x200, &[1]);
        mem.put(base + 0x0FF, &[7]);
        let mut out = Vec::new();
        s.tick(&mem, t0 + Duration::from_secs(5), &mut out);
        assert_eq!(out[0], "Q3 LT snap B: 2 region(s), 0 unreadable");
        assert!(
            out.contains(&"Q4 LT diff LT_PAUSE_A-0x1 (rva 0xff): A 00 -> B 07".to_string()),
            "{out:?}"
        );
        assert!(
            out.contains(&"Q4 LT diff LT_PAUSE_B+0x0 (rva 0x200): A 00 -> B 01".to_string()),
            "{out:?}"
        );
        assert!(out.last().unwrap().contains("2 byte(s) differ"), "{out:?}");
        let mut out = Vec::new();
        s.run(&mem, 9, &JobKind::Pause(Some(true)), &mut out);
        assert_eq!(
            out[0],
            "Q9 LT pause (owner: paused): LT_PAUSE_A = 00, LT_PAUSE_B = 01"
        );
    }

    #[test]
    fn snapshot_commands_go_to_the_logger_with_their_delay() {
        let mut lt = LiveTest::new(None, None, true);
        let mut g = FakeGame::default();
        let out = run_lines(
            &mut lt,
            &mut g,
            None,
            &["lt snap A", "lt snap B 15", "lt diff", "lt pause off"],
            0,
        );
        assert_eq!(out, vec!["Q2 LT snapshot in 15 s".to_string()]);
        assert_eq!(
            lt.jobs,
            vec![
                (1, JobKind::Snap('A'), 0),
                (2, JobKind::Snap('B'), 15),
                (3, JobKind::Diff, 0),
                (4, JobKind::Pause(Some(false)), 0)
            ]
        );
    }

    #[test]
    fn help_and_bad_lines_answer_with_the_line_number() {
        let mut lt = LiveTest::new(None, None, false);
        let mut g = FakeGame::default();
        let out = run_lines(
            &mut lt,
            &mut g,
            None,
            &["lt help", "lt nonsense", "lt enter x go"],
            0,
        );
        assert_eq!(out.len(), HELP.len() + 2);
        assert!(out[HELP.len()].starts_with("Q2 LT unknown probe"));
        // the test process never starts the estates feature: the host refuses in one line
        assert_eq!(
            out[HELP.len() + 1],
            "Q3 LT enter x refused: [estates] estates_enabled is off, the host does not run; nothing done"
        );
    }

    #[test]
    fn thread_lines_count_recent_threads() {
        let t = ThreadSample {
            current: 5,
            seen: vec![(5, 100), (6, 0)],
            other: 2,
            now: 100,
            frequency: 1,
        };
        let l = thread_lines(1, &t);
        assert!(
            l[0].contains("ever [5, 6]")
                && l[0].contains("in the last 60 s 1 thread(s) [5]")
                && l[0].ends_with("beyond the table 2"),
            "{l:?}"
        );
    }
}
