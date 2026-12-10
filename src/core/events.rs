//! Random events and their consequences, one small module each (the player can switch each off).
//!
//! `roll_month` decides what happens to the player's properties this month; the same seed and
//! month always give the same answer. The game side turns an [`Event`] into a scene or a notice
//! and charges what it costs.

use super::catalog::{Catalog, Kind};
use super::economy;
use super::options::Level;
use super::state::State;
use super::upgrades::{self, Kind as Upgrade};
use super::{fnv64, Rng};

/// What the game side tells the rules about this month.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    /// The highest wanted level the player reached this month (0 to 5).
    pub max_wanted: u32,
    /// 0 to 5: how loud and conspicuous the player was around their homes.
    pub disturbance: u32,
    /// The month of the year (1 to 12), for the storm season.
    pub month_of_year: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Thieves break in: 1 (mild) to 3 (bad). `loss` is the cash taken; an owner's home is also
    /// damaged (condition loss of `50 * severity`), a renter's damage is the landlord's.
    Burglary {
        id: String,
        severity: u32,
        loss: i64,
    },
    /// The police search the home; contraband may be seized.
    Raid { id: String },
    /// Rivals attack: the condition drops by this much (per mille) and repairs cost.
    GangAttack { id: String, damage: u32 },
    /// A storm damages the property: repair cost in dollars.
    WeatherDamage { id: String, cost: i64 },
    /// Neighbours complain: a fine, and the property loses a little condition.
    Complaint {
        id: String,
        fine: i64,
        condition_loss: u32,
    },
}

impl Event {
    pub fn property(&self) -> &str {
        match self {
            Event::Burglary { id, .. }
            | Event::Raid { id }
            | Event::GangAttack { id, .. }
            | Event::WeatherDamage { id, .. }
            | Event::Complaint { id, .. } => id,
        }
    }
}

/// Districts where rival gangs are active (the player's own file may list more).
pub type RivalDistricts<'a> = &'a [&'a str];

pub fn roll_month(
    state: &State,
    catalog: &Catalog,
    options: &super::options::Options,
    month_index: i64,
    ctx: &Context,
    rivals: RivalDistricts<'_>,
) -> Vec<Event> {
    let mut out = Vec::new();
    let sw = options.events;
    for o in &state.owned {
        let Some(p) = catalog.get(&o.id) else {
            continue;
        };
        let mut rng = Rng::for_month(state.seed, month_index, fnv64(o.id.as_bytes()));
        if sw.burglary {
            if let Some(severity) = burglary_roll(state, catalog, &o.id, &mut rng) {
                // the cash an owner loses follows the value of the home; security takes a quarter
                // off per level, insurance halves the rest
                let full = shielded(
                    state,
                    &o.id,
                    economy::monthly_rent(p.base_price, Level::Normal)
                        .saturating_mul(i64::from(severity)),
                );
                out.push(Event::Burglary {
                    id: o.id.clone(),
                    severity,
                    loss: if o.insured { full / 2 } else { full },
                });
            }
        }
        if sw.raid && ctx.max_wanted >= 4 {
            let chance = if ctx.max_wanted >= 5 { 500 } else { 250 };
            if rng.chance(chance) {
                out.push(Event::Raid { id: o.id.clone() });
            }
        }
        if sw.gang && rivals.contains(&p.district.as_str()) && rng.chance(80) {
            out.push(Event::GangAttack {
                id: o.id.clone(),
                damage: rng.range(100, 300) as u32,
            });
        }
        let coastal = matches!(p.kind, Kind::BeachHouse | Kind::Houseboat);
        if sw.weather && coastal && (6..=11).contains(&ctx.month_of_year) && rng.chance(60) {
            let cost = p.base_price * rng.range(5, 20) / 1000;
            out.push(Event::WeatherDamage {
                id: o.id.clone(),
                cost,
            });
        }
        if sw.complaint && ctx.disturbance > 0 && rng.chance(ctx.disturbance * 50) {
            out.push(Event::Complaint {
                id: o.id.clone(),
                fine: (p.base_price / 1000).max(100),
                condition_loss: 50,
            });
        }
    }
    // a renter bears the cash a burglar takes and the neighbours' fines; storm and building
    // damage are the landlord's
    for l in &state.leases {
        let Some(p) = catalog.get(&l.id) else {
            continue;
        };
        let mut rng = Rng::for_month(state.seed, month_index, fnv64(l.id.as_bytes()));
        if sw.burglary {
            if let Some(severity) = burglary_roll(state, catalog, &l.id, &mut rng) {
                out.push(Event::Burglary {
                    id: l.id.clone(),
                    severity,
                    loss: shielded(state, &l.id, l.rent.saturating_mul(i64::from(severity))),
                });
            }
        }
        if sw.complaint && ctx.disturbance > 0 && rng.chance(ctx.disturbance * 50) {
            out.push(Event::Complaint {
                id: l.id.clone(),
                fine: (p.base_price / 1000).max(100),
                condition_loss: 0,
            });
        }
    }
    out
}

/// What is left of a burglary's damage after the security upgrade (a quarter less per level).
fn shielded(state: &State, id: &str, amount: i64) -> i64 {
    amount.max(0) / 4 * upgrades::damage_quarters(state.level(id, Upgrade::Security))
        + amount.max(0) % 4 * upgrades::damage_quarters(state.level(id, Upgrade::Security)) / 4
}

/// Whether thieves come this month, and how bad it is. Rare (3 percent a month without
/// protection, at least 0.2 percent), milder with an alarm feature. Each level of the alarm
/// upgrade lowers the chance like one point of protection but does not make it milder; that is
/// what the security upgrade does (see [`shielded`]).
fn burglary_roll(state: &State, catalog: &Catalog, id: &str, rng: &mut Rng) -> Option<u32> {
    let security = state.security(catalog, id);
    let points = security.saturating_add(u32::from(state.level(id, Upgrade::Alarm)));
    let chance = 30u32.saturating_sub(points.saturating_mul(8)).max(2);
    if !rng.chance(chance) {
        return None;
    }
    Some(if security == 0 { rng.range(2, 3) } else { 1 } as u32)
}

/// What an event costs the player right now (dollars to charge).
pub fn cost(event: &Event) -> i64 {
    match event {
        Event::Burglary { loss, .. } => *loss,
        Event::WeatherDamage { cost, .. } => *cost,
        Event::Complaint { fine, .. } => *fine,
        _ => 0,
    }
}

/// Applies the lasting part of an event to the state (condition loss of an owned home; a leased
/// home is not the player's, so nothing changes there).
pub fn apply(state: &mut State, event: &Event) {
    let loss = match event {
        Event::GangAttack { damage, .. } => *damage,
        Event::Complaint { condition_loss, .. } => *condition_loss,
        Event::WeatherDamage { .. } => 100,
        Event::Burglary { severity, id, .. } => {
            let full = i64::from(50u32.saturating_mul(*severity));
            shielded(state, id, full) as u32
        }
        Event::Raid { .. } => 0,
    };
    if let Some(o) = state.owned.iter_mut().find(|o| o.id == event.property()) {
        o.condition = o.condition.saturating_sub(loss);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::catalog;
    use crate::core::options::{EventSwitches, Options};
    use crate::core::state::Payment;

    fn world() -> (Catalog, Options, State) {
        let (c, _) = catalog::parse(catalog::SAMPLE);
        let o = Options {
            events: EventSwitches::ALL,
            ..Options::default()
        };
        let mut s = State::new(5, &c);
        for id in ["loft_01", "bungalow_03", "villa_07", "boat_05"] {
            let p = s
                .prepare_buy(&c, &o, id, 0, Payment::Cash, i64::MAX)
                .unwrap();
            s.commit_buy(p, 0);
        }
        (c, o, s)
    }

    fn count(
        c: &Catalog,
        o: &Options,
        s: &State,
        ctx: &Context,
        rivals: RivalDistricts<'_>,
        f: fn(&Event) -> bool,
    ) -> usize {
        (0..2000)
            .map(|m| roll_month(s, c, o, m, ctx, rivals))
            .flatten()
            .filter(|e| f(e))
            .count()
    }

    #[test]
    fn the_same_month_always_gives_the_same_events() {
        let (c, o, s) = world();
        let ctx = Context {
            max_wanted: 5,
            disturbance: 3,
            month_of_year: 8,
        };
        let a: Vec<_> = (0..200)
            .map(|m| roll_month(&s, &c, &o, m, &ctx, &["downtown"]))
            .collect();
        let b: Vec<_> = (0..200)
            .map(|m| roll_month(&s, &c, &o, m, &ctx, &["downtown"]))
            .collect();
        assert_eq!(a, b);
        assert!(a.iter().any(|m| !m.is_empty()));
    }

    #[test]
    fn nothing_happens_when_all_events_are_off() {
        let (c, mut o, s) = world();
        o.events = EventSwitches::NONE;
        let ctx = Context {
            max_wanted: 5,
            disturbance: 5,
            month_of_year: 8,
        };
        assert_eq!(count(&c, &o, &s, &ctx, &["downtown", "hills"], |_| true), 0);
    }

    #[test]
    fn burglary_is_rarer_with_an_alarm_and_milder() {
        let (c, o, mut s) = world();
        let ctx = Context::default();
        let before = count(
            &c,
            &o,
            &s,
            &ctx,
            &[],
            |e| matches!(e, Event::Burglary { id, .. } if id == "loft_01"),
        );
        let w = s
            .prepare_upgrade(&c, "loft_01", "alarm_pro", i64::MAX)
            .unwrap();
        s.commit_work(&w);
        let after = count(
            &c,
            &o,
            &s,
            &ctx,
            &[],
            |e| matches!(e, Event::Burglary { id, .. } if id == "loft_01"),
        );
        assert!(before > after * 2, "{before} vs {after}");
        let severe = (0..2000)
            .flat_map(|m| roll_month(&s, &c, &o, m, &ctx, &[]))
            .any(|e| matches!(e, Event::Burglary { id, severity, .. } if id == "loft_01" && severity > 1));
        assert!(!severe, "a protected home loses little");
    }

    fn burglaries(s: &State, c: &Catalog, o: &Options, id: &str) -> Vec<(u32, i64)> {
        (0..2000)
            .flat_map(|m| roll_month(s, c, o, m, &Context::default(), &[]))
            .filter_map(|e| match e {
                Event::Burglary {
                    id: x,
                    severity,
                    loss,
                } if x == id => Some((severity, loss)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn insurance_halves_the_cash_a_burglar_takes() {
        let (c, o, mut s) = world();
        let insured = burglaries(&s, &c, &o, "bungalow_03");
        assert!(!insured.is_empty());
        s.owned
            .iter_mut()
            .find(|x| x.id == "bungalow_03")
            .unwrap()
            .insured = false;
        let uninsured = burglaries(&s, &c, &o, "bungalow_03");
        assert_eq!(insured.len(), uninsured.len(), "the same rolls");
        for ((sev_a, a), (sev_b, b)) in insured.iter().zip(&uninsured) {
            assert_eq!(sev_a, sev_b);
            assert_eq!(*a, b / 2);
            assert!(*a > 0);
        }
        let e = Event::Burglary {
            id: "bungalow_03".into(),
            severity: 2,
            loss: 900,
        };
        assert_eq!(cost(&e), 900);
        let before = s.owned("bungalow_03").unwrap().condition;
        apply(&mut s, &e);
        assert_eq!(s.owned("bungalow_03").unwrap().condition, before - 100);
    }

    #[test]
    fn renters_face_burglary_and_complaints_but_no_storms() {
        let (c, o, _) = world();
        let mut s = State::new(5, &c);
        for id in ["bungalow_03", "boat_05", "fixer_09"] {
            let r = s.prepare_rent(&c, &o, id, 0, i64::MAX).unwrap();
            s.commit_rent(r, 0);
        }
        let ctx = Context {
            max_wanted: 5,
            disturbance: 5,
            month_of_year: 9,
        };
        let all: Vec<Event> = (0..2000)
            .flat_map(|m| roll_month(&s, &c, &o, m, &ctx, &["ocean_view", "marina"]))
            .collect();
        assert!(all.iter().any(|e| matches!(e, Event::Burglary { .. })));
        assert!(all.iter().any(|e| matches!(e, Event::Complaint { .. })));
        assert!(all
            .iter()
            .all(|e| matches!(e, Event::Burglary { .. } | Event::Complaint { .. })));
        let rent = s.lease("bungalow_03").unwrap().rent;
        for e in &all {
            if let Event::Burglary { id, severity, loss } = e {
                if id == "bungalow_03" {
                    assert_eq!(*loss, rent * i64::from(*severity));
                }
            }
        }
    }

    #[test]
    fn raids_need_a_high_wanted_level() {
        let (c, o, s) = world();
        let raid = |w| {
            count(
                &c,
                &o,
                &s,
                &Context {
                    max_wanted: w,
                    ..Context::default()
                },
                &[],
                |e| matches!(e, Event::Raid { .. }),
            )
        };
        assert_eq!(raid(3), 0);
        let (four, five) = (raid(4), raid(5));
        assert!(four > 0 && five > four, "{four} {five}");
    }

    #[test]
    fn storms_hit_the_coast_in_the_season_only() {
        let (c, o, s) = world();
        let storms = |month| {
            (0..2000)
                .flat_map(|m| {
                    roll_month(
                        &s,
                        &c,
                        &o,
                        m,
                        &Context {
                            month_of_year: month,
                            ..Context::default()
                        },
                        &[],
                    )
                })
                .filter_map(|e| match e {
                    Event::WeatherDamage { id, cost } => Some((id, cost)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(storms(2).is_empty(), "no storms in February");
        let hits = storms(9);
        assert!(!hits.is_empty());
        assert!(
            hits.iter()
                .all(|(id, _)| id == "bungalow_03" || id == "boat_05"),
            "only coastal homes"
        );
        assert!(hits
            .iter()
            .all(|(id, cost)| *cost >= 1_250_000 * 5 / 1000 || id == "boat_05"));
    }

    #[test]
    fn gangs_attack_rival_districts_and_complaints_follow_the_noise() {
        let (c, o, s) = world();
        let ctx = Context::default();
        let gang = |rivals: &[&str]| {
            count(&c, &o, &s, &ctx, rivals, |e| {
                matches!(e, Event::GangAttack { .. })
            })
        };
        assert_eq!(gang(&[]), 0);
        assert!(gang(&["hills"]) > 0);
        let loud = |d| {
            count(
                &c,
                &o,
                &s,
                &Context {
                    disturbance: d,
                    ..ctx
                },
                &[],
                |e| matches!(e, Event::Complaint { .. }),
            )
        };
        assert_eq!(loud(0), 0);
        assert!(loud(5) > loud(1) && loud(1) > 0);
    }

    #[test]
    fn costs_and_lasting_damage() {
        let (c, _, mut s) = world();
        let attack = Event::GangAttack {
            id: "villa_07".into(),
            damage: 300,
        };
        let storm = Event::WeatherDamage {
            id: "boat_05".into(),
            cost: 4_000,
        };
        let fine = Event::Complaint {
            id: "loft_01".into(),
            fine: 350,
            condition_loss: 50,
        };
        assert_eq!((cost(&attack), cost(&storm), cost(&fine)), (0, 4_000, 350));
        assert_eq!(cost(&Event::Raid { id: "x".into() }), 0);
        apply(&mut s, &attack);
        assert_eq!(s.owned("villa_07").unwrap().condition, 600);
        apply(&mut s, &fine);
        assert_eq!(s.owned("loft_01").unwrap().condition, 750);
        apply(
            &mut s,
            &Event::GangAttack {
                id: "nowhere".into(),
                damage: 9,
            },
        );
        let _ = c;
    }
}
