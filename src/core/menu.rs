//! The menu as data: pages of selectable lines, driven by four keys (up, down, select, back).
//! Whatever draws it (an overlay, the game's own UI) only has to show a [`Screen`] and pass keys.

use super::catalog::{Unavailable, ZoneKind};
use super::controller::{Controller, Host};
use super::economy;
use super::parking;
use super::rest::{self, RestTarget};
use super::state::Payment;
use super::storage::{self, Capacity, Goods};
use super::text::{self, Lang};
use super::upgrades::{self, Kind as UpgradeKind, UpgradeRefusal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Select,
    Back,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Main,
    ForSale,
    Listing(String),
    Owned,
    OwnedDetail(String),
    /// The upgrade levels of a held home: level, next cost, effect.
    Upgrades(String),
    /// The furnishing sets of a held home: price, or switched on or off.
    Furnishing(String),
    /// Confirming a sale: value, loan payoff, agent's cut, net; and an open buyer offer.
    Sell(String),
    Statement,
    /// Inside a property during a viewing: buy, rent or leave.
    Viewing(String),
    /// Rest or wait at a home: the presets of [`rest::PRESETS`].
    Rest,
    /// The stash and safe of the home the player is at.
    Storage,
    /// Cash amounts and carried items to put into the stash.
    Deposit,
    /// The safe's cash and the stash's items to take out.
    Withdraw,
    /// The held homes fast travel can reach.
    Travel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Next {
    Go(Page),
    View(String),
    LeaveView,
    Rent(String),
    EndLease(String),
    BuyCash(String),
    BuyFinanced(String),
    Sell(String),
    AcceptOffer,
    Renovate(String),
    Level(String, UpgradeKind),
    BuySet(String, String),
    SwitchSet(String, String, bool),
    Tenant(String),
    EndTenancy(String),
    Sleep,
    Rest(RestTarget),
    /// `None`: all.
    StoreCash(Option<i64>),
    TakeCash(Option<i64>),
    StoreItem(String, u32),
    TakeItem(String, u32),
    ClaimCustody,
    Travel(String),
    Info,
    Back,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub title: String,
    pub lines: Vec<Line>,
}

/// The loan the menu offers: the smallest down payment, twenty years.
pub const OFFER_YEARS: u32 = 20;

pub struct Menu {
    stack: Vec<Page>,
    cursor: usize,
    /// The hour the "sleep" line wakes the player at.
    pub wake_hour: u32,
}

impl Default for Menu {
    fn default() -> Menu {
        Menu {
            stack: vec![Page::Main],
            cursor: 0,
            wake_hour: 8,
        }
    }
}

fn tr(lang: Lang, en: &str, de: &str) -> String {
    if lang == Lang::De { de } else { en }.to_string()
}

/// One line per parking zone: how many of the player's tracked cars stand there, and a warning
/// when there are more than the zone holds (nothing is ever removed).
fn parking_lines(c: &Controller, host: &mut dyn Host, id: &str, l: Lang) -> Vec<(String, Next)> {
    let Some(p) = c.property(id).filter(|p| !p.zones.is_empty()) else {
        return Vec::new();
    };
    let vehicles = host.tracked_vehicles();
    let mut counts = parking::count(p, &vehicles);
    // the parking upgrade adds places to the first outdoor zone
    if let Some(z) = counts.iter_mut().find(|z| z.kind == ZoneKind::Outdoor) {
        z.capacity = z
            .capacity
            .saturating_add(c.state.parking_bonus(&c.catalog, id));
    }
    counts
        .iter()
        .map(|z| {
            let (en, de) = match z.kind {
                ZoneKind::Outdoor => ("Outdoor parking", "Stellplatz"),
                ZoneKind::Garage => ("Garage", "Garage"),
            };
            let n = z.parked.len();
            let over = n > z.capacity as usize;
            (
                tr(
                    l,
                    &format!(
                        "{en} {n} of {}{}",
                        z.capacity,
                        if over { " (over capacity)" } else { "" }
                    ),
                    &format!(
                        "{de} {n} von {}{}",
                        z.capacity,
                        if over { " (überbelegt)" } else { "" }
                    ),
                ),
                Next::Info,
            )
        })
        .collect()
}

/// The deposit page: fixed cash amounts and "all" (with a safe), then what the player carries.
fn deposit_lines(
    items: &mut Vec<(String, Next)>,
    goods: &Goods,
    cap: Capacity,
    host: &mut dyn Host,
    l: Lang,
) {
    if cap.safe > 0 {
        for amount in storage::CASH_STEPS {
            let a = dollars(amount);
            items.push((
                tr(
                    l,
                    &format!("Put {a} in the safe"),
                    &format!("{a} in den Tresor legen"),
                ),
                Next::StoreCash(Some(amount)),
            ));
        }
        items.push((
            tr(
                l,
                "Put all cash in the safe",
                "Alles Bargeld in den Tresor legen",
            ),
            Next::StoreCash(None),
        ));
    }
    let carried = host.carried_items();
    if carried.is_empty() {
        items.push((
            tr(
                l,
                "No carried items to list",
                "Keine mitgeführten Gegenstände aufgelistet",
            ),
            Next::Info,
        ));
    }
    for (item, n) in carried {
        // as much as the slot still takes; a full slot asks for all, so the refusal says why
        let room = storage::MAX_STACK.saturating_sub(goods.count(&item));
        let count = if room == 0 { n } else { n.min(room) };
        items.push((format!("{item} x{n}"), Next::StoreItem(item, count)));
    }
}

/// The withdraw page: the safe's cash (fixed amounts and all), then every stored item.
fn withdraw_lines(items: &mut Vec<(String, Next)>, goods: &Goods, l: Lang) {
    if goods.cash > 0 {
        for amount in storage::CASH_STEPS.into_iter().filter(|a| *a <= goods.cash) {
            let a = dollars(amount);
            items.push((
                tr(l, &format!("Take {a}"), &format!("{a} nehmen")),
                Next::TakeCash(Some(amount)),
            ));
        }
        let all = dollars(goods.cash);
        items.push((
            tr(
                l,
                &format!("Take all cash ({all})"),
                &format!("Alles Bargeld nehmen ({all})"),
            ),
            Next::TakeCash(None),
        ));
    }
    for (item, n) in &goods.items {
        items.push((format!("{item} x{n}"), Next::TakeItem(item.clone(), *n)));
    }
    if goods.is_empty() {
        items.push((
            tr(l, "The stash is empty", "Das Lager ist leer"),
            Next::Info,
        ));
    }
}

/// The Upgrades and Furnishing lines of a held home's detail page (with upgrades switched on).
fn home_lines(items: &mut Vec<(String, Next)>, c: &Controller, id: &str, l: Lang) {
    if !c.options.upgrades_enabled {
        return;
    }
    items.push((
        tr(l, "Upgrades", "Ausbauten"),
        Next::Go(Page::Upgrades(id.to_string())),
    ));
    if c.property(id).is_some_and(|p| !p.furnish.is_empty()) {
        items.push((
            tr(l, "Furnishing", "Einrichtung"),
            Next::Go(Page::Furnishing(id.to_string())),
        ));
    }
}

/// What the next level of an upgrade does.
fn effect_text(l: Lang, kind: UpgradeKind, next: u8, renter: bool) -> String {
    let n = usize::from(next);
    match kind {
        UpgradeKind::Alarm => tr(l, "fewer burglaries", "weniger Einbrüche"),
        UpgradeKind::Security => tr(l, "less burglary damage", "weniger Einbruchschaden"),
        UpgradeKind::Comfort if renter => {
            tr(l, "no effect while renting", "ohne Wirkung zur Miete")
        }
        UpgradeKind::Comfort if next >= 3 => tr(
            l,
            "better rest, higher value",
            "bessere Erholung, höherer Wert",
        ),
        UpgradeKind::Comfort => tr(l, "higher value", "höherer Wert"),
        UpgradeKind::Storage => {
            let s = upgrades::STORAGE_SLOTS[n.min(3)];
            tr(
                l,
                &format!("{s} more stash slots"),
                &format!("{s} Lagerplätze mehr"),
            )
        }
        UpgradeKind::Parking => {
            let s = upgrades::PARKING_PLACES[n.min(2)];
            tr(
                l,
                &format!("{s} more outdoor places"),
                &format!("{s} Stellplätze mehr"),
            )
        }
    }
}

/// One line per upgrade kind: the level, then the next level's price and effect, or why there is
/// none.
fn upgrade_lines(items: &mut Vec<(String, Next)>, c: &Controller, id: &str, l: Lang) {
    let renter = c.state.owned(id).is_none();
    for kind in UpgradeKind::ALL {
        let (level, max) = (c.state.level(id, kind), kind.max_level());
        let label = text::kind_label(l, kind);
        let head = format!("{label} {level}/{max}");
        let plan = c
            .state
            .prepare_level(&c.catalog, &c.options, id, kind, i64::MAX);
        let line = match plan {
            Ok(p) => (
                format!(
                    "{head} - {}: {}",
                    dollars(p.cost),
                    effect_text(l, kind, p.level, renter)
                ),
                Next::Level(id.to_string(), kind),
            ),
            Err(r) => {
                let (en, de) = match r {
                    UpgradeRefusal::MaxLevel => ("highest level", "höchste Stufe"),
                    UpgradeRefusal::RentersLimit => ("owners only", "nur für Eigentümer"),
                    UpgradeRefusal::NotPossibleHere => ("not possible here", "hier nicht möglich"),
                    _ => ("not available", "nicht verfügbar"),
                };
                (
                    tr(l, &format!("{head} ({en})"), &format!("{head} ({de})")),
                    Next::Info,
                )
            }
        };
        items.push(line);
    }
}

/// The numbers of a sale (value, loan, agent, net) and the lines to sell now or accept an open
/// offer.
fn sale_lines(
    items: &mut Vec<(String, Next)>,
    c: &Controller,
    host: &mut dyn Host,
    id: &str,
    l: Lang,
) {
    let Ok(s) = c.sale_quote(host, id, None) else {
        items.push((
            tr(l, "You do not own it", "Sie gehört dir nicht"),
            Next::Info,
        ));
        return;
    };
    let numbers = |items: &mut Vec<(String, Next)>, s: &crate::core::state::Sale| {
        let (v, p, f, n) = (
            dollars(s.value),
            dollars(s.payoff),
            dollars(s.fee),
            dollars(s.net),
        );
        items.push((
            tr(l, &format!("Price {v}"), &format!("Preis {v}")),
            Next::Info,
        ));
        items.push((
            tr(
                l,
                &format!("Loan payoff {p}"),
                &format!("Kreditablösung {p}"),
            ),
            Next::Info,
        ));
        items.push((
            tr(l, &format!("Agent's fee {f}"), &format!("Maklergebühr {f}")),
            Next::Info,
        ));
        items.push((
            tr(l, &format!("You get {n}"), &format!("Du erhältst {n}")),
            Next::Info,
        ));
    };
    numbers(items, &s);
    items.push((
        tr(l, "Sell now", "Jetzt verkaufen"),
        Next::Sell(id.to_string()),
    ));
    if let Some(o) = c.open_offer(host, id) {
        let until = super::calendar::civil_from_days(o.expires);
        let date = format!("{}-{:02}-{:02}", until.year, until.month, until.day);
        items.push((
            tr(
                l,
                &format!("Buyer's offer until {date}:"),
                &format!("Kaufangebot bis {date}:"),
            ),
            Next::Info,
        ));
        if let Ok(s) = c.sale_quote(host, id, Some(o.price)) {
            numbers(items, &s);
            items.push((
                tr(l, "Accept the offer", "Angebot annehmen"),
                Next::AcceptOffer,
            ));
        }
    }
}

/// One line per furnishing set of the catalog: its price, or whether it is switched on.
fn furnishing_lines(items: &mut Vec<(String, Next)>, c: &Controller, id: &str, l: Lang) {
    let sets = c
        .property(id)
        .map(|p| p.furnish.clone())
        .unwrap_or_default();
    if sets.is_empty() {
        items.push((
            tr(
                l,
                "No furnishing for this home",
                "Keine Einrichtung für dieses Zuhause",
            ),
            Next::Info,
        ));
    }
    let imp = c.state.improvements(id);
    for s in sets {
        let owned = imp.is_some_and(|i| i.sets.contains(&s.name));
        let on = imp.is_some_and(|i| i.active.contains(&s.name));
        let name = s.name.clone();
        items.push(match (owned, on) {
            (false, _) => (
                format!("{name} - {}", dollars(s.cost)),
                Next::BuySet(id.to_string(), name),
            ),
            (true, true) => (
                tr(l, &format!("{name} (on)"), &format!("{name} (an)")),
                Next::SwitchSet(id.to_string(), name, false),
            ),
            (true, false) => (
                tr(l, &format!("{name} (off)"), &format!("{name} (aus)")),
                Next::SwitchSet(id.to_string(), name, true),
            ),
        });
    }
}

fn dollars(v: i64) -> String {
    let d = v.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}${out}", if v < 0 { "-" } else { "" })
}

impl Menu {
    pub fn page(&self) -> &Page {
        self.stack.last().expect("the stack never empties")
    }

    pub fn is_at_top(&self) -> bool {
        self.stack.len() == 1
    }

    fn items(&self, c: &Controller, host: &mut dyn Host) -> (String, Vec<(String, Next)>) {
        let l = c.options.language;
        let mut items: Vec<(String, Next)> = Vec::new();
        let title;
        match self.page().clone() {
            Page::Main => {
                title = "Vice City Estates".to_string();
                if let Some(v) = &c.state.viewing {
                    let name = c.property(&v.id).map_or(v.id.clone(), |p| p.name.clone());
                    items.push((
                        tr(
                            l,
                            &format!("Viewing: {name}"),
                            &format!("Besichtigung: {name}"),
                        ),
                        Next::Go(Page::Viewing(v.id.clone())),
                    ));
                }
                items.push((
                    tr(l, "Properties for sale", "Immobilien zum Verkauf"),
                    Next::Go(Page::ForSale),
                ));
                items.push((
                    tr(l, "My properties", "Meine Immobilien"),
                    Next::Go(Page::Owned),
                ));
                items.push((
                    tr(l, "Statement", "Finanzübersicht"),
                    Next::Go(Page::Statement),
                ));
                if c.options.time_skip_enabled
                    && !(c.state.owned.is_empty() && c.state.leases.is_empty())
                {
                    items.push((tr(l, "Rest", "Ausruhen"), Next::Go(Page::Rest)));
                }
                if c.options.storage_enabled && c.home_here(host).is_some() {
                    items.push((tr(l, "Storage", "Lager"), Next::Go(Page::Storage)));
                }
                if c.options.fast_travel_enabled && !c.travel_targets(host).is_empty() {
                    items.push((tr(l, "Travel", "Reisen"), Next::Go(Page::Travel)));
                }
                if !c.state.custody.is_empty() {
                    items.push((
                        tr(l, "Claim goods in custody", "Verwahrte Sachen abholen"),
                        Next::ClaimCustody,
                    ));
                }
                items.push((
                    tr(
                        l,
                        &format!("Sleep until {:02}:00", self.wake_hour),
                        &format!("Schlafen bis {:02}:00", self.wake_hour),
                    ),
                    Next::Sleep,
                ));
            }
            Page::ForSale => {
                title = tr(l, "For sale", "Zu verkaufen");
                let progress = host.progress_percent();
                for p in
                    c.catalog.properties.iter().filter(|p| {
                        c.state.owned(&p.id).is_none() && c.state.lease(&p.id).is_none()
                    })
                {
                    let price = c
                        .state
                        .quote(&c.catalog, &c.options, &p.id, progress)
                        .map_or(0, |q| q.price);
                    items.push((
                        format!("{} - {}", p.name, dollars(price)),
                        Next::Go(Page::Listing(p.id.clone())),
                    ));
                }
            }
            Page::Listing(id) => {
                let progress = host.progress_percent();
                let name = c.property(&id).map_or(id.clone(), |p| p.name.clone());
                title = name;
                if let Ok(q) = c.state.quote(&c.catalog, &c.options, &id, progress) {
                    items.push((
                        tr(
                            l,
                            &format!("Price {}", dollars(q.price)),
                            &format!("Preis {}", dollars(q.price)),
                        ),
                        Next::Info,
                    ));
                    items.push((
                        tr(
                            l,
                            &format!("Running costs {} a month", dollars(q.running.total())),
                            &format!("Nebenkosten {} im Monat", dollars(q.running.total())),
                        ),
                        Next::Info,
                    ));
                    let why = c.property(&id).map(|p| p.availability());
                    if let Some(Err(why)) = why {
                        let (en, de) = match why {
                            Unavailable::NotChecked => ("not checked yet", "noch nicht geprüft"),
                            Unavailable::NotUsable => ("not usable", "nicht bewohnbar"),
                            Unavailable::NoInterior => ("no interior", "kein Innenraum"),
                            Unavailable::NoDoorSpot => ("no spot outside", "kein Platz draußen"),
                        };
                        items.push((
                            tr(
                                l,
                                &format!("Not available ({en})"),
                                &format!("Nicht verfügbar ({de})"),
                            ),
                            Next::Info,
                        ));
                    } else {
                        items.push((
                            tr(l, "View inside", "Innen besichtigen"),
                            Next::View(id.clone()),
                        ));
                        let rent = economy::monthly_rent(q.price, c.options.running_costs);
                        items.push((
                            tr(
                                l,
                                &format!(
                                    "Rent ({} a month, {} deposit)",
                                    dollars(rent),
                                    dollars(economy::deposit(rent))
                                ),
                                &format!(
                                    "Mieten ({} im Monat, {} Kaution)",
                                    dollars(rent),
                                    dollars(economy::deposit(rent))
                                ),
                            ),
                            Next::Rent(id.clone()),
                        ));
                        items.push((
                            tr(l, "Buy with cash", "Bar kaufen"),
                            Next::BuyCash(id.clone()),
                        ));
                        items.push((
                            tr(
                                l,
                                &format!(
                                    "Finance ({} down, {OFFER_YEARS} years)",
                                    dollars(q.min_down)
                                ),
                                &format!(
                                    "Finanzieren ({} Anzahlung, {OFFER_YEARS} Jahre)",
                                    dollars(q.min_down)
                                ),
                            ),
                            Next::BuyFinanced(id.clone()),
                        ));
                    }
                }
            }
            Page::Owned => {
                title = tr(l, "My properties", "Meine Immobilien");
                for o in &c.state.owned {
                    let name = c.property(&o.id).map_or(o.id.clone(), |p| p.name.clone());
                    items.push((name, Next::Go(Page::OwnedDetail(o.id.clone()))));
                }
                for le in &c.state.leases {
                    let name = c.property(&le.id).map_or(le.id.clone(), |p| p.name.clone());
                    items.push((
                        tr(
                            l,
                            &format!("{name} (rented)"),
                            &format!("{name} (gemietet)"),
                        ),
                        Next::Go(Page::OwnedDetail(le.id.clone())),
                    ));
                }
            }
            Page::OwnedDetail(id) => {
                title = c.property(&id).map_or(id.clone(), |p| p.name.clone());
                if let Some(le) = c.state.lease(&id) {
                    items.push((
                        tr(
                            l,
                            &format!("Rent {} a month", dollars(le.rent)),
                            &format!("Miete {} im Monat", dollars(le.rent)),
                        ),
                        Next::Info,
                    ));
                    items.push((
                        tr(
                            l,
                            &format!("Deposit {}", dollars(le.deposit)),
                            &format!("Kaution {}", dollars(le.deposit)),
                        ),
                        Next::Info,
                    ));
                    items.extend(parking_lines(c, host, &id, l));
                    home_lines(&mut items, c, &id, l);
                    items.push((
                        tr(l, "End lease", "Mietvertrag beenden"),
                        Next::EndLease(id.clone()),
                    ));
                }
                if let Some(o) = c.state.owned(&id) {
                    items.push((
                        tr(
                            l,
                            &format!("Condition {}%", o.condition / 10),
                            &format!("Zustand {}%", o.condition / 10),
                        ),
                        Next::Info,
                    ));
                    items.extend(parking_lines(c, host, &id, l));
                    if let Some(loan) = o.loan {
                        items.push((
                            tr(
                                l,
                                &format!("Loan left {}", dollars(loan.left)),
                                &format!("Restschuld {}", dollars(loan.left)),
                            ),
                            Next::Info,
                        ));
                    }
                    home_lines(&mut items, c, &id, l);
                    items.push((tr(l, "Renovate", "Renovieren"), Next::Renovate(id.clone())));
                    if o.tenant_rent > 0 {
                        items.push((
                            tr(
                                l,
                                &format!("End the tenancy (rent {})", dollars(o.tenant_rent)),
                                &format!(
                                    "Mietverhältnis beenden (Miete {})",
                                    dollars(o.tenant_rent)
                                ),
                            ),
                            Next::EndTenancy(id.clone()),
                        ));
                    } else {
                        items.push((
                            tr(l, "Find a tenant", "Mieter suchen"),
                            Next::Tenant(id.clone()),
                        ));
                    }
                    if let Ok(s) = c.sale_quote(host, &id, None) {
                        items.push((
                            tr(
                                l,
                                &format!("Sell (you get {})", dollars(s.net)),
                                &format!("Verkaufen (du erhältst {})", dollars(s.net)),
                            ),
                            Next::Go(Page::Sell(id.clone())),
                        ));
                    }
                }
            }
            Page::Upgrades(id) => {
                title = tr(l, "Upgrades", "Ausbauten");
                upgrade_lines(&mut items, c, &id, l);
            }
            Page::Furnishing(id) => {
                title = tr(l, "Furnishing", "Einrichtung");
                furnishing_lines(&mut items, c, &id, l);
            }
            Page::Sell(id) => {
                title = tr(l, "Sell", "Verkaufen");
                sale_lines(&mut items, c, host, &id, l);
            }
            Page::Viewing(id) => {
                title = c.property(&id).map_or(id.clone(), |p| p.name.clone());
                if c.state.viewing.as_ref().is_some_and(|v| v.id == id) {
                    items.push((
                        tr(l, "Buy (cash)", "Kaufen (bar)"),
                        Next::BuyCash(id.clone()),
                    ));
                    items.push((
                        tr(l, "Buy (loan)", "Kaufen (Kredit)"),
                        Next::BuyFinanced(id.clone()),
                    ));
                    items.push((tr(l, "Rent", "Mieten"), Next::Rent(id.clone())));
                    items.push((tr(l, "Leave", "Verlassen"), Next::LeaveView));
                }
            }
            Page::Rest => {
                title = tr(l, "Rest", "Ausruhen");
                for t in rest::PRESETS {
                    let (en, de) = match t {
                        RestTarget::Until(6) => (
                            "Until morning (about 06:00)".into(),
                            "Bis zum Morgen (gegen 06:00)".into(),
                        ),
                        RestTarget::Until(12) => (
                            "Until noon (about 12:00)".into(),
                            "Bis Mittag (gegen 12:00)".into(),
                        ),
                        RestTarget::Until(18) => (
                            "Until evening (about 18:00)".into(),
                            "Bis zum Abend (gegen 18:00)".into(),
                        ),
                        RestTarget::Until(22) => (
                            "Until night (about 22:00)".into(),
                            "Bis zur Nacht (gegen 22:00)".into(),
                        ),
                        RestTarget::Until(h) => (
                            format!("Until about {h:02}:00"),
                            format!("Bis gegen {h:02}:00"),
                        ),
                        RestTarget::Hours(1) => ("Wait 1 hour".into(), "1 Stunde warten".into()),
                        RestTarget::Hours(n) => {
                            (format!("Wait {n} hours"), format!("{n} Stunden warten"))
                        }
                    };
                    items.push((tr(l, &en, &de), Next::Rest(t)));
                }
            }
            Page::Storage | Page::Deposit | Page::Withdraw => {
                let page = self.page().clone();
                title = match page {
                    Page::Deposit => tr(l, "Deposit", "Einlagern"),
                    Page::Withdraw => tr(l, "Withdraw", "Entnehmen"),
                    _ => tr(l, "Storage", "Lager"),
                };
                match c.storage_here(host) {
                    Err(_) => items.push((
                        tr(
                            l,
                            "Only at a home you own or rent",
                            "Nur in einem Zuhause, das dir gehört oder das du mietest",
                        ),
                        Next::Info,
                    )),
                    Ok((_, goods, cap)) => match page {
                        Page::Deposit => deposit_lines(&mut items, &goods, cap, host, l),
                        Page::Withdraw => withdraw_lines(&mut items, &goods, l),
                        _ => {
                            let (used, slots) = (goods.slots_used(), cap.slots);
                            items.push((
                                tr(
                                    l,
                                    &format!("Slots used {used} of {slots}"),
                                    &format!("Lagerplätze belegt {used} von {slots}"),
                                ),
                                Next::Info,
                            ));
                            let (cash, safe) = (dollars(goods.cash), dollars(cap.safe));
                            items.push((
                                tr(
                                    l,
                                    &format!("Safe {cash} of {safe}"),
                                    &format!("Tresor {cash} von {safe}"),
                                ),
                                Next::Info,
                            ));
                            items.push((tr(l, "Deposit", "Einlagern"), Next::Go(Page::Deposit)));
                            items.push((tr(l, "Withdraw", "Entnehmen"), Next::Go(Page::Withdraw)));
                        }
                    },
                }
            }
            Page::Travel => {
                title = tr(l, "Travel", "Reisen");
                for (id, name, metres) in c.travel_targets(host) {
                    let text = match metres {
                        Some(m) => format!("{name} - {m} m"),
                        None => name,
                    };
                    items.push((text, Next::Travel(id)));
                }
            }
            Page::Statement => {
                title = tr(l, "Statement", "Finanzübersicht");
                for m in c.state.history.iter().rev().take(6) {
                    let date = super::calendar::GameDate::from_month_index(m.month, 1);
                    items.push((
                        format!(
                            "{}-{:02}  +{}  -{}",
                            date.year,
                            date.month,
                            dollars(m.income),
                            dollars(m.expense)
                        ),
                        Next::Info,
                    ));
                }
                if items.is_empty() {
                    items.push((
                        tr(l, "Nothing booked yet", "Noch nichts gebucht"),
                        Next::Info,
                    ));
                }
            }
        }
        items.push((tr(l, "Back", "Zurück"), Next::Back));
        (title, items)
    }

    pub fn screen(&self, c: &Controller, host: &mut dyn Host) -> Screen {
        let (title, items) = self.items(c, host);
        let cursor = self.cursor.min(items.len() - 1);
        Screen {
            title,
            lines: items
                .into_iter()
                .enumerate()
                .map(|(i, (text, _))| Line {
                    text,
                    selected: i == cursor,
                })
                .collect(),
        }
    }

    fn go(&mut self, page: Page) {
        self.stack.push(page);
        self.cursor = 0;
    }

    fn back(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
        self.cursor = 0;
    }

    /// Handles a key. Returns true when the menu should close (back at the top page).
    pub fn press(&mut self, key: Key, c: &mut Controller, host: &mut dyn Host) -> bool {
        let (_, items) = self.items(c, host);
        let cursor = self.cursor.min(items.len() - 1);
        match key {
            Key::Up => {
                self.cursor = if cursor == 0 {
                    items.len() - 1
                } else {
                    cursor - 1
                }
            }
            Key::Down => self.cursor = (cursor + 1) % items.len(),
            Key::Back => {
                if self.is_at_top() {
                    return true;
                }
                self.back();
            }
            Key::Select => match items[cursor].1.clone() {
                Next::Info => {}
                Next::Back => {
                    if self.is_at_top() {
                        return true;
                    }
                    self.back();
                }
                Next::Go(p) => self.go(p),
                Next::View(id) => {
                    if c.view(host, &id).is_ok() {
                        self.go(Page::Viewing(id));
                    }
                }
                Next::LeaveView => {
                    if c.leave_view(host) {
                        self.back();
                    }
                }
                Next::Rent(id) => {
                    if c.rent(host, &id).is_ok() {
                        self.back();
                    }
                }
                Next::EndLease(id) => {
                    if c.end_lease(host, &id).is_ok() {
                        self.back();
                    }
                }
                Next::BuyCash(id) => {
                    if c.buy(host, &id, Payment::Cash).is_ok() {
                        self.back();
                    }
                }
                Next::BuyFinanced(id) => {
                    let progress = host.progress_percent();
                    let down = c
                        .state
                        .quote(&c.catalog, &c.options, &id, progress)
                        .map_or(0, |q| q.min_down);
                    if c.buy(
                        host,
                        &id,
                        Payment::Financed {
                            down,
                            months: OFFER_YEARS * 12,
                        },
                    )
                    .is_ok()
                    {
                        self.back();
                    }
                }
                // a sale leaves the confirm page and the gone home's page
                Next::Sell(id) => {
                    if c.sell(host, &id).is_ok() {
                        self.back();
                        self.back();
                    }
                }
                Next::AcceptOffer => {
                    if c.accept_offer(host).is_ok() {
                        self.back();
                        self.back();
                    }
                }
                Next::Renovate(id) => {
                    let _ = c.renovate(host, &id);
                }
                // the upgrade pages stay open after a purchase, to see the new level
                Next::Level(id, kind) => {
                    let _ = c.upgrade_level(host, &id, kind);
                }
                Next::BuySet(id, set) => {
                    let _ = c.buy_furnishing(host, &id, &set);
                }
                Next::SwitchSet(id, set, on) => {
                    let _ = c.switch_furnishing(host, &id, &set, on);
                }
                Next::Tenant(id) => {
                    if let Err(r) = c.state.let_to_tenant(&c.catalog, &id) {
                        host.notify(&super::text::render(
                            c.options.language,
                            &super::text::Msg::Refused(r),
                        ));
                    }
                }
                Next::EndTenancy(id) => c.state.end_tenancy(&id),
                Next::Sleep => {
                    c.sleep_until(host, (self.wake_hour, 0), true);
                }
                Next::Rest(t) => {
                    if c.rest(host, t).is_ok() {
                        self.back();
                    }
                }
                // the storage pages stay open after a move, to move more
                Next::StoreCash(a) => {
                    let _ = c.store_cash(host, a);
                }
                Next::TakeCash(a) => {
                    let _ = c.take_cash(host, a);
                }
                Next::StoreItem(item, n) => {
                    let _ = c.store_item(host, &item, n);
                }
                Next::TakeItem(item, n) => {
                    let _ = c.take_item(host, &item, n);
                }
                Next::ClaimCustody => {
                    let _ = c.claim_custody(host);
                }
                Next::Travel(id) => {
                    if c.travel(host, &id).is_ok() {
                        self.back();
                    }
                }
            },
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::catalog;
    use crate::core::controller::tests::{controller, FakeHost};

    fn texts(s: &Screen) -> Vec<&str> {
        s.lines.iter().map(|l| l.text.as_str()).collect()
    }

    fn select(m: &mut Menu, c: &mut Controller, h: &mut FakeHost, label_part: &str) {
        let screen = m.screen(c, h);
        let at = screen
            .lines
            .iter()
            .position(|l| l.text.contains(label_part))
            .unwrap_or_else(|| panic!("no '{label_part}' in {:?}", texts(&screen)));
        while m.screen(c, h).lines.iter().position(|l| l.selected) != Some(at) {
            m.press(Key::Down, c, h);
        }
        m.press(Key::Select, c, h);
    }

    #[test]
    fn the_cursor_wraps_and_back_leaves_the_top_page() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        let s = m.screen(&c, &mut h);
        assert_eq!(s.title, "Vice City Estates");
        assert_eq!(s.lines.len(), 5, "four entries and Back");
        assert!(s.lines[0].selected);
        m.press(Key::Up, &mut c, &mut h);
        assert!(
            m.screen(&c, &mut h).lines[4].selected,
            "up from the top wraps to the last line"
        );
        m.press(Key::Down, &mut c, &mut h);
        assert!(m.screen(&c, &mut h).lines[0].selected);
        assert!(
            m.press(Key::Back, &mut c, &mut h),
            "back at the top closes the menu"
        );
    }

    #[test]
    fn buying_through_the_menu_and_managing_the_property() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        select(&mut m, &mut c, &mut h, "Properties for sale");
        let s = m.screen(&c, &mut h);
        assert_eq!(s.lines.len(), 7, "six properties and Back");
        assert!(texts(&s)
            .iter()
            .any(|t| t.contains("Ocean View Bungalow - $1,250,000")));
        select(&mut m, &mut c, &mut h, "Downtown Loft");
        assert_eq!(m.page(), &Page::Listing("loft_01".into()));
        select(&mut m, &mut c, &mut h, "Buy with cash");
        assert!(c.state.owned("loft_01").is_some());
        assert_eq!(
            m.page(),
            &Page::ForSale,
            "back at the list after the purchase"
        );
        assert_eq!(
            m.screen(&c, &mut h).lines.len(),
            6,
            "the bought one is gone from the list"
        );
        m.press(Key::Back, &mut c, &mut h);
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Downtown Loft");
        assert!(texts(&m.screen(&c, &mut h))
            .iter()
            .any(|t| t.contains("Condition 80%")));
        h.position = c.property("loft_01").unwrap().entrance;
        select(&mut m, &mut c, &mut h, "Upgrades");
        select(&mut m, &mut c, &mut h, "Alarm 0/3");
        assert_eq!(c.state.level("loft_01", UpgradeKind::Alarm), 1);
        assert!(texts(&m.screen(&c, &mut h))
            .iter()
            .any(|t| t.starts_with("Alarm 1/3 - $5,250")));
        m.press(Key::Back, &mut c, &mut h);
        select(&mut m, &mut c, &mut h, "Find a tenant");
        assert!(c.state.owned("loft_01").unwrap().tenant_rent > 0);
        assert!(texts(&m.screen(&c, &mut h))
            .iter()
            .any(|t| t.contains("End the tenancy")));
        select(&mut m, &mut c, &mut h, "Sell (you get");
        assert_eq!(m.page(), &Page::Sell("loft_01".into()));
        assert_eq!(c.state.owned.len(), 1, "only the confirm page so far");
        select(&mut m, &mut c, &mut h, "Sell now");
        assert!(c.state.owned.is_empty());
        assert_eq!(m.page(), &Page::Owned);
    }

    #[test]
    fn financing_uses_the_smallest_down_payment_and_a_failed_purchase_stays_on_the_page() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        select(&mut m, &mut c, &mut h, "Properties for sale");
        select(&mut m, &mut c, &mut h, "Marina Houseboat");
        select(&mut m, &mut c, &mut h, "Finance ($156,000 down, 20 years)");
        let o = c.state.owned("boat_05").unwrap();
        assert_eq!(o.loan.unwrap().left, 780_000 - 156_000);
        let mut poor = FakeHost {
            money: 10,
            ..FakeHost::new()
        };
        select(&mut m, &mut c, &mut poor, "Villa");
        select(&mut m, &mut c, &mut poor, "Buy with cash");
        assert!(
            matches!(m.page(), Page::Listing(id) if id == "villa_07"),
            "still on the listing"
        );
        assert!(poor.notes.last().unwrap().contains("Not enough money"));
    }

    #[test]
    fn sleeping_from_the_menu_and_the_german_menu() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.position = c.property("loft_01").unwrap().entrance;
        select(&mut m, &mut c, &mut h, "Sleep until 08:00");
        assert_eq!(h.minutes, 8 * 60);
        c.options.language = Lang::De;
        let s = m.screen(&c, &mut h);
        assert!(
            texts(&s).contains(&"Meine Immobilien") && texts(&s).contains(&"Zurück"),
            "{:?}",
            texts(&s)
        );
    }

    #[test]
    fn viewing_renting_and_leaving_through_the_menu() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        let door = c.property("loft_01").unwrap().entrance;
        h.position = door;
        select(&mut m, &mut c, &mut h, "Properties for sale");
        select(&mut m, &mut c, &mut h, "Downtown Loft");
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(
            s.contains("View inside") && s.contains("Rent ($1,050 a month"),
            "{s}"
        );
        select(&mut m, &mut c, &mut h, "View inside");
        assert_eq!(m.page(), &Page::Viewing("loft_01".into()));
        assert!(c.state.viewing.is_some());
        let s = texts(&m.screen(&c, &mut h)).join("|");
        for line in ["Buy (cash)", "Buy (loan)", "Rent", "Leave"] {
            assert!(s.contains(line), "{line} in {s}");
        }
        h.position = [0.0; 3];
        select(&mut m, &mut c, &mut h, "Leave");
        assert_eq!(m.page(), &Page::Listing("loft_01".into()));
        assert_eq!((h.position, c.state.viewing.is_none()), (door, true));
        // in again, and rent from inside
        select(&mut m, &mut c, &mut h, "View inside");
        let money = h.money;
        select(&mut m, &mut c, &mut h, "Rent");
        assert!(c.state.lease("loft_01").is_some());
        assert!(c.state.viewing.is_none(), "renting ends the viewing");
        assert_eq!(money - h.money, 2_100, "the deposit");
        assert_eq!(m.page(), &Page::Listing("loft_01".into()));
        // the leased home is in "My properties" with its own detail page
        let mut m = Menu::default();
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Downtown Loft (rented)");
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(s.contains("End lease") && s.contains("Rent $1,050"), "{s}");
        assert!(!s.contains("Sell") && !s.contains("tenant"));
        assert!(s.contains("Upgrades"), "a renter may fit a little: {s}");
        select(&mut m, &mut c, &mut h, "End lease");
        assert!(c.state.leases.is_empty());
        assert_eq!(m.page(), &Page::Owned);
    }

    #[test]
    fn the_main_page_leads_back_into_an_open_viewing() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        h.position = c.property("villa_07").unwrap().entrance;
        c.view(&mut h, "villa_07").unwrap();
        select(&mut m, &mut c, &mut h, "Viewing: Hillside Villa");
        assert_eq!(m.page(), &Page::Viewing("villa_07".into()));
        select(&mut m, &mut c, &mut h, "Buy (cash)");
        assert!(c.state.owned("villa_07").is_some() && c.state.viewing.is_none());
    }

    #[test]
    fn a_property_without_interior_is_not_available() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        let text = catalog::SAMPLE.replace("interior sample_loft_room\n", "");
        c.catalog = catalog::parse(&text).0;
        select(&mut m, &mut c, &mut h, "Properties for sale");
        select(&mut m, &mut c, &mut h, "Downtown Loft");
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(s.contains("Not available"), "{s}");
        assert!(
            !s.contains("View inside") && !s.contains("Buy with cash"),
            "{s}"
        );
    }

    #[test]
    fn the_listing_says_why_a_house_is_not_available() {
        for (replacement, reason) in [
            ("", "Not available (not checked yet)"),
            ("usable no\n", "Not available (not usable)"),
            (
                "usable yes\naccess teleport\n",
                "Not available (no spot outside)",
            ),
        ] {
            let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
            let text = catalog::SAMPLE.replace(
                "interior sample_loft_room\nusable yes\n",
                &format!("interior sample_loft_room\n{replacement}"),
            );
            c.catalog = catalog::parse(&text).0;
            select(&mut m, &mut c, &mut h, "Properties for sale");
            select(&mut m, &mut c, &mut h, "Downtown Loft");
            let s = texts(&m.screen(&c, &mut h)).join("|");
            assert!(s.contains(reason) && !s.contains("View inside"), "{s}");
        }
    }

    #[test]
    fn the_rest_page_appears_with_a_home_and_rests_from_it() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(!s.contains("Rest"), "no home, no rest line: {s}");
        c.rent(&mut h, "loft_01").unwrap();
        let e = c.property("loft_01").unwrap().entrance;
        h.position = e;
        select(&mut m, &mut c, &mut h, "Rest");
        assert_eq!(m.page(), &Page::Rest);
        let screen = m.screen(&c, &mut h);
        assert_eq!(
            texts(&screen),
            vec![
                "Until morning (about 06:00)",
                "Until noon (about 12:00)",
                "Until evening (about 18:00)",
                "Until night (about 22:00)",
                "Wait 1 hour",
                "Wait 3 hours",
                "Wait 6 hours",
                "Back"
            ]
        );
        select(&mut m, &mut c, &mut h, "Until morning");
        assert_eq!((h.minutes, h.date.day), (6 * 60, 11), "from 22:00");
        assert_eq!(m.page(), &Page::Main, "back after resting");
        select(&mut m, &mut c, &mut h, "Rest");
        select(&mut m, &mut c, &mut h, "Until morning");
        assert_eq!(m.page(), &Page::Rest, "a refusal stays on the page");
        assert!(h.notes.last().unwrap().contains("that time already"));
        c.options.language = Lang::De;
        let de = texts(&m.screen(&c, &mut h)).join("|");
        assert!(
            de.contains("3 Stunden warten") && de.contains("Bis zum Morgen (gegen 06:00)"),
            "{de}"
        );
        c.options.time_skip_enabled = false;
        m.press(Key::Back, &mut c, &mut h);
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(!s.contains("Ausruhen"), "switched off: {s}");
    }

    #[test]
    fn storage_pages_deposit_and_withdraw_at_home() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(!s.contains("Storage") && !s.contains("custody"), "{s}");
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.position = c.property("loft_01").unwrap().entrance;
        h.inventory = vec![("item_a".into(), 5)];
        select(&mut m, &mut c, &mut h, "Storage");
        assert_eq!(
            texts(&m.screen(&c, &mut h)),
            vec![
                "Slots used 0 of 20",
                "Safe $0 of $10,000",
                "Deposit",
                "Withdraw",
                "Back"
            ]
        );
        select(&mut m, &mut c, &mut h, "Deposit");
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(
            s.contains("Put $100 in the safe|Put $1,000 in the safe|Put $10,000 in the safe|Put all cash in the safe|item_a x5"),
            "{s}"
        );
        select(&mut m, &mut c, &mut h, "Put $1,000");
        select(&mut m, &mut c, &mut h, "item_a x5");
        assert_eq!(m.page(), &Page::Deposit, "stays to move more");
        assert_eq!(h.carried("item_a"), 0);
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(s.contains("No carried items to list"), "{s}");
        m.press(Key::Back, &mut c, &mut h);
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(
            s.contains("Slots used 1 of 20") && s.contains("Safe $1,000 of $10,000"),
            "{s}"
        );
        select(&mut m, &mut c, &mut h, "Withdraw");
        assert_eq!(
            texts(&m.screen(&c, &mut h)),
            vec![
                "Take $100",
                "Take $1,000",
                "Take all cash ($1,000)",
                "item_a x5",
                "Back"
            ]
        );
        select(&mut m, &mut c, &mut h, "item_a x5");
        select(&mut m, &mut c, &mut h, "Take all cash");
        assert_eq!(h.carried("item_a"), 5);
        assert_eq!(
            texts(&m.screen(&c, &mut h)),
            vec!["The stash is empty", "Back"]
        );
        c.options.language = Lang::De;
        assert_eq!(m.screen(&c, &mut h).title, "Entnehmen");
        h.position = [5000.0, 5000.0, 0.0];
        assert!(texts(&m.screen(&c, &mut h))[0].starts_with("Nur in einem Zuhause"));
    }

    #[test]
    fn goods_in_custody_are_claimed_from_the_main_page() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.position = c.property("loft_01").unwrap().entrance;
        h.inventory = vec![("item_a".into(), 2)];
        c.store_item(&mut h, "item_a", 2).unwrap();
        c.sell(&mut h, "loft_01").unwrap();
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(
            s.contains("Claim goods in custody") && !s.contains("Storage"),
            "{s}"
        );
        select(&mut m, &mut c, &mut h, "Claim goods in custody");
        assert!(h.notes.last().unwrap().contains("own or rent"));
        c.rent(&mut h, "fixer_09").unwrap();
        h.position = c.property("fixer_09").unwrap().entrance;
        select(&mut m, &mut c, &mut h, "Claim goods in custody");
        assert_eq!(h.carried("item_a"), 2);
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(!s.contains("custody") && s.contains("Storage"), "{s}");
    }

    #[test]
    fn the_travel_page_lists_homes_with_a_door_spot_and_travels() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(!s.contains("Travel"), "no home with a door spot: {s}");
        c.rent(&mut h, "penthouse_02").unwrap();
        h.position = [14.0, 27.0, 53.0]; // 50 m above the made-up door spot
        select(&mut m, &mut c, &mut h, "Travel");
        assert_eq!(
            texts(&m.screen(&c, &mut h)),
            vec!["Skyline Penthouse - 50 m", "Back"]
        );
        select(&mut m, &mut c, &mut h, "Skyline Penthouse");
        assert_eq!(h.position, [14.0, 27.0, 3.0]);
        assert_eq!(m.page(), &Page::Main, "back after the trip");
        select(&mut m, &mut c, &mut h, "Travel");
        select(&mut m, &mut c, &mut h, "Skyline Penthouse");
        assert_eq!(m.page(), &Page::Travel, "a refusal stays on the page");
        assert!(h.notes.last().unwrap().contains("there already"));
        c.options.language = Lang::De;
        assert_eq!(m.screen(&c, &mut h).title, "Reisen");
        c.options.fast_travel_enabled = false;
        m.press(Key::Back, &mut c, &mut h);
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(!s.contains("Reisen"), "switched off: {s}");
    }

    #[test]
    fn the_detail_page_counts_parked_cars_and_warns_when_full() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        c.buy(&mut h, "bungalow_03", crate::core::state::Payment::Cash)
            .unwrap();
        let spot = c.property("bungalow_03").unwrap().zones[0].centre;
        h.vehicles = (1..=3)
            .map(|key| crate::core::parking::Tracked { key, pos: spot })
            .collect();
        select(&mut m, &mut c, &mut h, "My properties");
        select(&mut m, &mut c, &mut h, "Ocean View Bungalow");
        let s = texts(&m.screen(&c, &mut h)).join("|");
        assert!(s.contains("Outdoor parking 3 of 2 (over capacity)"), "{s}");
        assert!(s.contains("Garage 0 of 2"), "{s}");
    }

    #[test]
    fn the_statement_lists_booked_months() {
        let (mut c, mut h, mut m) = (controller(None), FakeHost::new(), Menu::default());
        c.tick(&mut h);
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.date = crate::core::calendar::GameDate::new(2026, 7, 1).unwrap();
        c.tick(&mut h);
        select(&mut m, &mut c, &mut h, "Statement");
        let s = m.screen(&c, &mut h);
        assert!(
            texts(&s)[0].starts_with("2026-07") || texts(&s)[0].starts_with("2026-06"),
            "{:?}",
            texts(&s)
        );
        let empty = controller(None);
        let mut m2 = Menu::default();
        select(
            &mut m2,
            &mut controller(None),
            &mut FakeHost::new(),
            "Statement",
        );
        let _ = empty;
        assert_eq!(
            m2.screen(&controller(None), &mut FakeHost::new()).lines[0].text,
            "Nothing booked yet"
        );
    }
}
