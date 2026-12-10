//! The menu as data: pages of selectable lines, driven by four keys (up, down, select, back).
//! Whatever draws it (an overlay, the game's own UI) only has to show a [`Screen`] and pass keys.

use super::catalog;
use super::controller::{Controller, Host};
use super::state::Payment;
use super::text::Lang;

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
    Upgrades(String),
    Statement,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Next {
    Go(Page),
    BuyCash(String),
    BuyFinanced(String),
    Sell(String),
    Renovate(String),
    Upgrade(String, &'static str),
    Tenant(String),
    EndTenancy(String),
    Sleep,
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

fn dollars(v: i64) -> String {
    let d = v.abs().to_string();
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
                for p in c
                    .catalog
                    .properties
                    .iter()
                    .filter(|p| c.state.owned(&p.id).is_none())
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
            Page::Owned => {
                title = tr(l, "My properties", "Meine Immobilien");
                for o in &c.state.owned {
                    let name = c.property(&o.id).map_or(o.id.clone(), |p| p.name.clone());
                    items.push((name, Next::Go(Page::OwnedDetail(o.id.clone()))));
                }
            }
            Page::OwnedDetail(id) => {
                title = c.property(&id).map_or(id.clone(), |p| p.name.clone());
                if let Some(o) = c.state.owned(&id) {
                    items.push((
                        tr(
                            l,
                            &format!("Condition {}%", o.condition / 10),
                            &format!("Zustand {}%", o.condition / 10),
                        ),
                        Next::Info,
                    ));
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
                    items.push((
                        tr(l, "Upgrades", "Ausbauten"),
                        Next::Go(Page::Upgrades(id.clone())),
                    ));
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
                    if let Ok(s) = c.state.prepare_sell(&c.catalog, &id) {
                        items.push((
                            tr(
                                l,
                                &format!("Sell (you get {})", dollars(s.net)),
                                &format!("Verkaufen (du erhältst {})", dollars(s.net)),
                            ),
                            Next::Sell(id.clone()),
                        ));
                    }
                }
            }
            Page::Upgrades(id) => {
                title = tr(l, "Upgrades", "Ausbauten");
                for u in catalog::UPGRADES.iter() {
                    let installed = c
                        .state
                        .owned(&id)
                        .is_some_and(|o| o.upgrades.iter().any(|x| x == u.id));
                    let cost = c
                        .property(&id)
                        .map_or(0, |p| p.base_price * u.cost_per_mille / 1000);
                    let text = if installed {
                        format!("{} [x]", u.id)
                    } else {
                        format!("{} - {}", u.id, dollars(cost))
                    };
                    items.push((
                        text,
                        if installed {
                            Next::Info
                        } else {
                            Next::Upgrade(id.clone(), u.id)
                        },
                    ));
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
                Next::Sell(id) => {
                    if c.sell(host, &id).is_ok() {
                        self.back();
                    }
                }
                Next::Renovate(id) => {
                    let _ = c.renovate(host, &id);
                }
                Next::Upgrade(id, u) => {
                    let _ = c.upgrade(host, &id, u);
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
            },
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        select(&mut m, &mut c, &mut h, "Upgrades");
        select(&mut m, &mut c, &mut h, "alarm_pro");
        assert!(c
            .state
            .owned("loft_01")
            .unwrap()
            .upgrades
            .contains(&"alarm_pro".to_string()));
        assert!(texts(&m.screen(&c, &mut h))
            .iter()
            .any(|t| t == &"alarm_pro [x]"));
        m.press(Key::Back, &mut c, &mut h);
        select(&mut m, &mut c, &mut h, "Find a tenant");
        assert!(c.state.owned("loft_01").unwrap().tenant_rent > 0);
        assert!(texts(&m.screen(&c, &mut h))
            .iter()
            .any(|t| t.contains("End the tenancy")));
        select(&mut m, &mut c, &mut h, "Sell (you get");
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
