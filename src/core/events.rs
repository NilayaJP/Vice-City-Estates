//! Random events and their consequences, one small module each (the player can switch each off).
//!
//! `roll_month` decides what happens to the player's properties this month; the same seed and
//! month always give the same answer. The game side turns an [`Event`] into a scene or a notice
//! and charges what it costs.

use super::catalog::{Catalog, Kind};
use super::state::State;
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
    /// Thieves take stored goods: 1 (a few items) to 3 (most of the store).
    Burglary { id: String, severity: u32 },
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
    for o in &state.owned {
        let Some(p) = catalog.get(&o.id) else {
            continue;
        };
        let mut rng = Rng::for_month(state.seed, month_index, fnv64(o.id.as_bytes()));
        let sw = options.events;
        if sw.burglary {
            let security = state.security(catalog, &o.id);
            let chance = (30 + state.storage_slots(catalog, &o.id) / 4)
                .saturating_sub(security * 8)
                .max(2);
            if rng.chance(chance) {
                let severity = if security == 0 { rng.range(2, 3) } else { 1 } as u32;
                out.push(Event::Burglary {
                    id: o.id.clone(),
                    severity,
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
    out
}

/// What an event costs the player right now (dollars to charge).
pub fn cost(event: &Event) -> i64 {
    match event {
        Event::WeatherDamage { cost, .. } => *cost,
        Event::Complaint { fine, .. } => *fine,
        _ => 0,
    }
}

/// Applies the lasting part of an event to the state (condition loss).
pub fn apply(state: &mut State, event: &Event) {
    let loss = match event {
        Event::GangAttack { damage, .. } => *damage,
        Event::Complaint { condition_loss, .. } => *condition_loss,
        Event::WeatherDamage { .. } => 100,
        _ => 0,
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
        let o = Options::default();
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
            .any(|e| matches!(e, Event::Burglary { id, severity } if id == "loft_01" && severity > 1));
        assert!(!severe, "a protected home loses little");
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
