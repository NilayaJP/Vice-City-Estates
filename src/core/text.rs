//! Every sentence the mod shows, in English and German.

use super::calendar::GameDate;
use super::rest::RestRefusal;
use super::skip::SkipRefusal;
use super::state::Refusal;
use super::storage::StorageRefusal;
use super::travel::TravelRefusal;
use super::upgrades::{Kind as UpgradeKind, UpgradeRefusal};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    De,
}

impl Lang {
    pub fn parse(text: &str) -> Option<Lang> {
        match text.trim().to_ascii_lowercase().as_str() {
            "en" | "english" => Some(Lang::En),
            "de" | "german" | "deutsch" => Some(Lang::De),
            _ => None,
        }
    }
}

/// What the mod has to say. Names are the catalog's, amounts whole dollars.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Bought {
        name: String,
        price: i64,
        financed: bool,
    },
    Sold {
        name: String,
        net: i64,
    },
    Upgraded {
        name: String,
        upgrade: String,
    },
    Renovated {
        name: String,
    },
    Refused(Refusal),
    ChargeFailed,
    MissedPayment {
        name: String,
        in_a_row: u32,
    },
    LeaseMissed {
        name: String,
        in_a_row: u32,
    },
    /// The bank sold an owner's property after too many missed payments.
    ForcedSale {
        name: String,
        payout: i64,
    },
    /// The payout of a forced sale could not be credited; the property stays until it can.
    PayoutPending {
        name: String,
    },
    /// A renter lost the lease after too many missed rents.
    Evicted {
        name: String,
    },
    /// Cars in the property's parking zones that the game could not move to the door.
    CarsLeftBehind {
        name: String,
        count: u32,
    },
    Viewing {
        name: String,
    },
    ViewingEnded {
        name: String,
    },
    Rented {
        name: String,
        rent: i64,
        deposit: i64,
    },
    LeaseEnded {
        name: String,
        refund: i64,
    },
    LoanPaidOff {
        name: String,
    },
    Burglary {
        name: String,
        /// Cash taken.
        loss: i64,
    },
    Raid {
        name: String,
    },
    GangAttack {
        name: String,
    },
    Storm {
        name: String,
        cost: i64,
    },
    Complaint {
        name: String,
        fine: i64,
    },
    Slept {
        hours: u32,
        minutes: u32,
    },
    SkipRefused(SkipRefusal),
    /// A rest or wait at home; `level` is the recovery given (0: none).
    Rested {
        hours: u32,
        level: u8,
    },
    RestRefused(RestRefusal),
    /// The clock moved but the game could not give the recovery effect.
    RestNoEffect,
    StorageRefused(StorageRefusal),
    ItemStored {
        item: String,
        count: u32,
    },
    ItemTaken {
        item: String,
        count: u32,
    },
    CashStored {
        amount: i64,
    },
    CashTaken {
        amount: i64,
    },
    /// The goods stored at a home the player no longer holds went into custody.
    GoodsInCustody {
        name: String,
    },
    /// Handed over from custody: this many kinds of item and this much cash.
    CustodyClaimed {
        kinds: u32,
        cash: i64,
    },
    /// The game did not take everything; this stays in custody.
    CustodyLeft {
        kinds: u32,
        cash: i64,
    },
    /// Arrived at a home by fast travel; `fare` was charged.
    Travelled {
        name: String,
        fare: i64,
    },
    TravelRefused(TravelRefusal),
    /// The game did not move the player and the fare could not be given back.
    TravelRefundFailed {
        amount: i64,
    },
    /// A fare kept after a failed trip was paid back.
    TravelRefunded {
        amount: i64,
    },
    /// The last storage change may be missing from the game save (shown after a load).
    StorageNotInGameSave,
    /// The goods of a lost home do not fit custody's limits; they stay where they are.
    CustodyFull {
        name: String,
    },
    UpgradeRefused(UpgradeRefusal),
    /// A buyer offers this much for a home, open until `until`.
    OfferMade {
        name: String,
        price: i64,
        until: GameDate,
    },
    /// The offer was not taken in time.
    OfferLapsed {
        name: String,
    },
    /// The home is sold but the game could not put the player outside.
    SoldStillInside {
        name: String,
    },
    /// An upgrade level was fitted.
    LevelFitted {
        name: String,
        kind: UpgradeKind,
        level: u8,
    },
    /// A furnishing set was bought and the game set it up.
    SetBought {
        name: String,
        set: String,
    },
    /// A furnishing set was bought but the game could not set it up now (it stays switched off).
    SetBoughtInactive {
        name: String,
        set: String,
    },
    SetSwitched {
        set: String,
        active: bool,
    },
    /// The switched-on furnishing of a home could not be set up again (after a load or arrival).
    FurnishingNotSetUp {
        name: String,
    },
    Saved,
    SaveFailed,
    NotAtAProperty,
    StateFileTooNew(u32),
    StateFileDamaged,
    StateFileRestored,
}

fn money(v: i64) -> String {
    let digits = v.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}${out}", if v < 0 { "-" } else { "" })
}

pub fn render(lang: Lang, msg: &Msg) -> String {
    let de = lang == Lang::De;
    let pick = |en: String, de_text: String| if de { de_text } else { en };
    match msg {
        Msg::Bought { name, price, financed } => pick(
            format!("You bought {name} for {}{}.", money(*price), if *financed { " (financed)" } else { "" }),
            format!("Du hast {name} für {} gekauft{}.", money(*price), if *financed { " (finanziert)" } else { "" }),
        ),
        Msg::Sold { name, net } => pick(
            format!("{name} sold. You receive {} after the agent and the loan.", money(*net)),
            format!("{name} verkauft. Du erhältst {} nach Makler und Kredit.", money(*net)),
        ),
        Msg::Upgraded { name, upgrade } => pick(format!("{name}: {upgrade} installed."), format!("{name}: {upgrade} eingebaut.")),
        Msg::Renovated { name } => pick(format!("{name} is renovated."), format!("{name} ist renoviert.")),
        Msg::Refused(r) => refusal(de, r),
        Msg::ChargeFailed => pick("The payment did not go through.".into(), "Die Zahlung ist nicht durchgegangen.".into()),
        Msg::MissedPayment { name, in_a_row } => pick(
            format!("Payment for {name} missed ({in_a_row} in a row). {} are tolerated; one more and you lose it.", super::economy::GRACE_MONTHS),
            format!("Zahlung für {name} ausgeblieben ({in_a_row} in Folge). {} werden geduldet; eine mehr und du verlierst sie.", super::economy::GRACE_MONTHS),
        ),
        Msg::LeaseMissed { name, in_a_row } => pick(
            format!("Rent for {name} missed ({in_a_row} in a row). {} are tolerated; one more and you are evicted.", super::economy::GRACE_MONTHS),
            format!("Miete für {name} ausgeblieben ({in_a_row} in Folge). {} werden geduldet; eine mehr und du fliegst raus.", super::economy::GRACE_MONTHS),
        ),
        Msg::ForcedSale { name, payout } => pick(
            format!("The bank sold {name} because of the missed payments. You receive {} after the loan and the fees.", money(*payout)),
            format!("Die Bank hat {name} wegen der ausgebliebenen Zahlungen verkauft. Du erhältst {} nach Kredit und Gebühren.", money(*payout)),
        ),
        Msg::PayoutPending { name } => pick(
            format!("The bank is selling {name}, but the payout could not be paid yet; it will try again."),
            format!("Die Bank verkauft {name}, aber die Auszahlung ging noch nicht durch; sie versucht es erneut."),
        ),
        Msg::Evicted { name } => pick(
            format!("You were evicted from {name}. The deposit is kept."),
            format!("Du wurdest aus {name} geworfen. Die Kaution ist einbehalten."),
        ),
        Msg::CarsLeftBehind { name, count } => pick(
            format!("{count} car(s) could not be moved from {name}; they still stand in its parking."),
            format!("{count} Auto(s) konnten nicht von {name} weggebracht werden; sie stehen noch dort."),
        ),
        Msg::Viewing { name } => pick(format!("Viewing {name}. Leave through the menu."), format!("Besichtigung von {name}. Verlassen über das Menü.")),
        Msg::ViewingEnded { name } => pick(format!("You left {name}."), format!("Du hast {name} verlassen.")),
        Msg::Rented { name, rent, deposit } => pick(
            format!("You rent {name} for {} a month (utilities included). Deposit paid: {}.", money(*rent), money(*deposit)),
            format!("Du mietest {name} für {} im Monat (Nebenkosten inklusive). Kaution bezahlt: {}.", money(*rent), money(*deposit)),
        ),
        Msg::LeaseEnded { name, refund } => pick(
            format!("The lease of {name} has ended. Deposit returned: {}.", money(*refund)),
            format!("Der Mietvertrag für {name} ist beendet. Kaution zurück: {}.", money(*refund)),
        ),
        Msg::LoanPaidOff { name } => pick(format!("The loan on {name} is paid off."), format!("Der Kredit für {name} ist abbezahlt.")),
        Msg::Burglary { name, loss } => pick(
            format!("Burglary at {name}: the thieves took {} in cash.", money(*loss)),
            format!("Einbruch bei {name}: die Diebe haben {} Bargeld mitgenommen.", money(*loss)),
        ),
        Msg::Raid { name } => pick(format!("The police searched {name}."), format!("Die Polizei hat {name} durchsucht.")),
        Msg::GangAttack { name } => pick(format!("Rivals attacked {name}."), format!("Rivalen haben {name} angegriffen.")),
        Msg::Storm { name, cost } => pick(
            format!("A storm damaged {name}. Repairs: {}.", money(*cost)),
            format!("Ein Sturm hat {name} beschädigt. Reparatur: {}.", money(*cost)),
        ),
        Msg::Complaint { name, fine } => pick(
            format!("The neighbours of {name} complained. Fine: {}.", money(*fine)),
            format!("Die Nachbarn von {name} haben sich beschwert. Strafe: {}.", money(*fine)),
        ),
        Msg::Slept { hours, minutes } => pick(
            format!("You slept for {hours} h {minutes} min."),
            format!("Du hast {hours} Std. {minutes} Min. geschlafen."),
        ),
        Msg::SkipRefused(r) => skip_refusal(de, r),
        Msg::Rested { hours, level: 0 } => pick(format!("{hours} h passed."), format!("{hours} Std. sind vergangen.")),
        Msg::Rested { hours, level } => pick(
            format!("You rested for {hours} h (recovery {level} of 3)."),
            format!("Du hast {hours} Std. ausgeruht (Erholung {level} von 3)."),
        ),
        Msg::RestRefused(r) => rest_refusal(de, r),
        Msg::RestNoEffect => pick(
            "Time passed, but resting had no effect right now.".into(),
            "Die Zeit ist vergangen, aber das Ausruhen hat gerade nichts bewirkt.".into(),
        ),
        Msg::StorageRefused(r) => storage_refusal(de, r),
        Msg::ItemStored { item, count } => pick(format!("Stored: {count} x {item}."), format!("Eingelagert: {count} x {item}.")),
        Msg::ItemTaken { item, count } => pick(format!("Taken: {count} x {item}."), format!("Entnommen: {count} x {item}.")),
        Msg::CashStored { amount } => pick(format!("{} put in the safe.", money(*amount)), format!("{} in den Tresor gelegt.", money(*amount))),
        Msg::CashTaken { amount } => pick(format!("{} taken from the safe.", money(*amount)), format!("{} aus dem Tresor genommen.", money(*amount))),
        Msg::GoodsInCustody { name } => pick(
            format!("The goods stored at {name} are kept in custody. Claim them at any of your homes."),
            format!("Die in {name} gelagerten Sachen werden verwahrt. Hol sie in einem deiner Zuhause ab."),
        ),
        Msg::CustodyClaimed { kinds, cash } => pick(
            format!("Claimed from custody: {kinds} kind(s) of item and {}.", money(*cash)),
            format!("Aus der Verwahrung abgeholt: {kinds} Sorte(n) Gegenstände und {}.", money(*cash)),
        ),
        Msg::CustodyLeft { kinds, cash } => pick(
            format!("Still in custody (the game could not take it now): {kinds} kind(s) of item and {}.", money(*cash)),
            format!("Noch in Verwahrung (das Spiel konnte es gerade nicht annehmen): {kinds} Sorte(n) Gegenstände und {}.", money(*cash)),
        ),
        Msg::Travelled { name, fare: 0 } => pick(format!("You travelled to {name}."), format!("Du bist nach {name} gereist.")),
        Msg::Travelled { name, fare } => pick(
            format!("You travelled to {name} for {}.", money(*fare)),
            format!("Du bist für {} nach {name} gereist.", money(*fare)),
        ),
        Msg::TravelRefused(r) => travel_refusal(de, r),
        Msg::TravelRefundFailed { amount } => pick(
            format!("The trip did not happen, and the fare of {} could not be given back yet; it is paid back as soon as the game allows.", money(*amount)),
            format!("Die Reise hat nicht stattgefunden, und der Fahrpreis von {} konnte noch nicht zurückgegeben werden; er wird erstattet, sobald das Spiel es zulässt.", money(*amount)),
        ),
        Msg::TravelRefunded { amount } => pick(
            format!("The fare of {} was paid back.", money(*amount)),
            format!("Der Fahrpreis von {} wurde erstattet.", money(*amount)),
        ),
        Msg::StorageNotInGameSave => pick(
            "Your last storage change may not be in the game save (the game did not confirm saving). Check your stash and pockets.".into(),
            "Deine letzte Lager-Änderung ist vielleicht nicht im Spielstand (das Spiel hat das Speichern nicht bestätigt). Prüfe Lager und Taschen.".into(),
        ),
        Msg::CustodyFull { name } => pick(
            format!("The goods stored at {name} do not fit into custody right now; they stay where they are and are tried again later."),
            format!("Die in {name} gelagerten Sachen passen gerade nicht in die Verwahrung; sie bleiben, wo sie sind, und es wird später erneut versucht."),
        ),
        Msg::UpgradeRefused(r) => upgrade_refusal(de, r),
        Msg::OfferMade { name, price, until } => {
            let date = format!("{}-{:02}-{:02}", until.year, until.month, until.day);
            pick(
                format!("A buyer offers {} for {name}. Accept it on the Sell page until {date}.", money(*price)),
                format!("Ein Käufer bietet {} für {name}. Annehmen auf der Seite Verkaufen bis {date}.", money(*price)),
            )
        }
        Msg::OfferLapsed { name } => pick(
            format!("The buyer's offer for {name} has lapsed."),
            format!("Das Kaufangebot für {name} ist verfallen."),
        ),
        Msg::SoldStillInside { name } => pick(
            format!("{name} is sold, but the game could not take you outside right now. Leave on foot."),
            format!("{name} ist verkauft, aber das Spiel konnte dich gerade nicht nach draußen bringen. Geh zu Fuß hinaus."),
        ),
        Msg::LevelFitted { name, kind, level } => {
            let label = kind_label(lang, *kind);
            pick(format!("{name}: {label} level {level} fitted."), format!("{name}: {label} Stufe {level} eingebaut."))
        }
        Msg::SetBought { name, set } => pick(
            format!("{name}: furnishing {set} bought and set up."),
            format!("{name}: Einrichtung {set} gekauft und aufgestellt."),
        ),
        Msg::SetBoughtInactive { name, set } => pick(
            format!("{name}: furnishing {set} bought, but the game could not set it up right now. Switch it on later on the Furnishing page."),
            format!("{name}: Einrichtung {set} gekauft, aber das Spiel konnte sie gerade nicht aufstellen. Schalte sie später auf der Seite Einrichtung ein."),
        ),
        Msg::SetSwitched { set, active: true } => pick(format!("Furnishing {set} switched on."), format!("Einrichtung {set} eingeschaltet.")),
        Msg::SetSwitched { set, active: false } => pick(format!("Furnishing {set} switched off."), format!("Einrichtung {set} ausgeschaltet.")),
        Msg::FurnishingNotSetUp { name } => pick(
            format!("The furnishing of {name} could not be set up right now; it stays saved and is tried again when you come back."),
            format!("Die Einrichtung von {name} konnte gerade nicht aufgestellt werden; sie bleibt gespeichert und wird erneut versucht, wenn du zurückkommst."),
        ),
        Msg::Saved => pick("Game saved.".into(), "Spiel gespeichert.".into()),
        Msg::SaveFailed => pick("Saving was not possible right now.".into(), "Speichern war gerade nicht möglich.".into()),
        Msg::NotAtAProperty => pick("You are not at one of your properties.".into(), "Du bist an keiner deiner Immobilien.".into()),
        Msg::StateFileTooNew(v) => pick(
            format!("The Estates save file is from a newer version ({v}). The mod is paused to protect it."),
            format!("Die Estates-Datei ist von einer neueren Version ({v}). Der Mod pausiert, um sie zu schützen."),
        ),
        Msg::StateFileDamaged => pick(
            "The Estates save file was damaged and moved aside; you start fresh.".into(),
            "Die Estates-Datei war beschädigt und wurde beiseite gelegt; du beginnst neu.".into(),
        ),
        Msg::StateFileRestored => pick("The Estates save file was restored from its backup.".into(), "Die Estates-Datei wurde aus der Sicherung wiederhergestellt.".into()),
    }
}

fn refusal(de: bool, r: &Refusal) -> String {
    let pick = |en: String, d: String| if de { d } else { en };
    match r {
        Refusal::UnknownProperty => pick(
            "There is no such property.".into(),
            "Diese Immobilie gibt es nicht.".into(),
        ),
        Refusal::AlreadyOwned => pick("You already own it.".into(), "Sie gehört dir schon.".into()),
        Refusal::NotOwned => pick("You do not own it.".into(), "Sie gehört dir nicht.".into()),
        Refusal::NotEnoughMoney { needed, available } => pick(
            format!(
                "Not enough money: {} needed, {} available.",
                money(*needed),
                money(*available)
            ),
            format!(
                "Nicht genug Geld: {} nötig, {} vorhanden.",
                money(*needed),
                money(*available)
            ),
        ),
        Refusal::DownPaymentTooLow { minimum } => pick(
            format!("The down payment must be at least {}.", money(*minimum)),
            format!(
                "Die Anzahlung muss mindestens {} betragen.",
                money(*minimum)
            ),
        ),
        Refusal::BadTerm => pick(
            "The loan term must be 12 to 360 months.".into(),
            "Die Laufzeit muss 12 bis 360 Monate betragen.".into(),
        ),
        Refusal::LoansOff => pick(
            "Loans are switched off in the options.".into(),
            "Kredite sind in den Optionen ausgeschaltet.".into(),
        ),
        Refusal::UnknownUpgrade => pick(
            "There is no such upgrade.".into(),
            "Diesen Ausbau gibt es nicht.".into(),
        ),
        Refusal::AlreadyInstalled => pick(
            "It is already installed.".into(),
            "Er ist schon eingebaut.".into(),
        ),
        Refusal::NothingToDo => pick(
            "Nothing to do there.".into(),
            "Da gibt es nichts zu tun.".into(),
        ),
        Refusal::InArrears => pick(
            "Clear the missed payments first.".into(),
            "Zuerst die ausgebliebenen Zahlungen begleichen.".into(),
        ),
        Refusal::TooRunDownForTenant => pick(
            "Too run down to find a tenant.".into(),
            "Zu heruntergekommen für einen Mieter.".into(),
        ),
        Refusal::AlreadyRented => pick(
            "You rent it already.".into(),
            "Du mietest sie schon.".into(),
        ),
        Refusal::NotRented => pick("You do not rent it.".into(), "Du mietest sie nicht.".into()),
        Refusal::NoInterior => pick(
            "Not available: this property cannot be entered.".into(),
            "Nicht verfügbar: diese Immobilie kann man nicht betreten.".into(),
        ),
        Refusal::NotChecked => pick(
            "Not available: this house has not been checked yet.".into(),
            "Nicht verfügbar: dieses Haus wurde noch nicht geprüft.".into(),
        ),
        Refusal::NotUsable => pick(
            "Not available: this house cannot be lived in.".into(),
            "Nicht verfügbar: in diesem Haus kann man nicht wohnen.".into(),
        ),
        Refusal::NoDoorSpot => pick(
            "Not available: there is no safe way back out of this house yet.".into(),
            "Nicht verfügbar: aus diesem Haus gibt es noch keinen sicheren Weg hinaus.".into(),
        ),
        Refusal::NotAtEntrance => pick(
            "Stand at the entrance of the property first.".into(),
            "Stell dich zuerst an den Eingang der Immobilie.".into(),
        ),
        Refusal::DoorFailed => pick(
            "Going in or out is not possible right now.".into(),
            "Hinein- oder Hinausgehen ist gerade nicht möglich.".into(),
        ),
        Refusal::WhileViewing => pick(
            "Not during a viewing.".into(),
            "Nicht während einer Besichtigung.".into(),
        ),
        Refusal::NotCalm => pick(
            "Not now: you are wanted or in a fight.".into(),
            "Jetzt nicht: du wirst gesucht oder bist in einem Kampf.".into(),
        ),
        Refusal::NoOffer => pick(
            "No buyer's offer is open for it.".into(),
            "Dafür liegt kein Kaufangebot vor.".into(),
        ),
        Refusal::Moving => pick(
            "Wait a moment: you are still being moved.".into(),
            "Warte kurz: du wirst noch bewegt.".into(),
        ),
    }
}

/// The name of an upgrade kind.
pub fn kind_label(lang: Lang, kind: UpgradeKind) -> &'static str {
    let de = lang == Lang::De;
    match kind {
        UpgradeKind::Alarm => {
            if de {
                "Alarmanlage"
            } else {
                "Alarm"
            }
        }
        UpgradeKind::Security => {
            if de {
                "Sicherheit"
            } else {
                "Security"
            }
        }
        UpgradeKind::Comfort => {
            if de {
                "Komfort"
            } else {
                "Comfort"
            }
        }
        UpgradeKind::Storage => {
            if de {
                "Lagerausbau"
            } else {
                "Storage"
            }
        }
        UpgradeKind::Parking => {
            if de {
                "Parkplätze"
            } else {
                "Parking"
            }
        }
    }
}

fn upgrade_refusal(de: bool, r: &UpgradeRefusal) -> String {
    let pick = |en: String, d: String| if de { d } else { en };
    match r {
        UpgradeRefusal::Off => pick(
            "Upgrades are switched off in the options.".into(),
            "Ausbauten sind in den Optionen ausgeschaltet.".into(),
        ),
        UpgradeRefusal::Viewing => pick(
            "Not during a viewing.".into(),
            "Nicht während einer Besichtigung.".into(),
        ),
        UpgradeRefusal::NotHeld => pick(
            "Only at a home you own or rent.".into(),
            "Nur in einem Zuhause, das dir gehört oder das du mietest.".into(),
        ),
        UpgradeRefusal::NotAtHome => pick(
            "Go to that home first.".into(),
            "Geh zuerst zu diesem Zuhause.".into(),
        ),
        UpgradeRefusal::MaxLevel => pick(
            "That is at the highest level already.".into(),
            "Das ist schon auf der höchsten Stufe.".into(),
        ),
        UpgradeRefusal::RentersLimit => pick(
            "As a renter you can only fit the first alarm and comfort level.".into(),
            "Als Mieter kannst du nur die erste Stufe von Alarmanlage und Komfort einbauen.".into(),
        ),
        UpgradeRefusal::NotPossibleHere => pick(
            "This home has no room for that.".into(),
            "Dieses Zuhause hat dafür keinen Platz.".into(),
        ),
        UpgradeRefusal::NotEnoughMoney { needed, available } => pick(
            format!(
                "Not enough money: {} needed, {} available.",
                money(*needed),
                money(*available)
            ),
            format!(
                "Nicht genug Geld: {} nötig, {} vorhanden.",
                money(*needed),
                money(*available)
            ),
        ),
        UpgradeRefusal::ChargeFailed => pick(
            "The payment did not go through; nothing changed.".into(),
            "Die Zahlung ist nicht durchgegangen; nichts hat sich geändert.".into(),
        ),
        UpgradeRefusal::UnknownSet => pick(
            "There is no such furnishing here.".into(),
            "Diese Einrichtung gibt es hier nicht.".into(),
        ),
        UpgradeRefusal::SetOwned => pick(
            "You own that furnishing already.".into(),
            "Diese Einrichtung gehört dir schon.".into(),
        ),
        UpgradeRefusal::SetNotOwned => pick(
            "Buy that furnishing first.".into(),
            "Kauf diese Einrichtung zuerst.".into(),
        ),
        UpgradeRefusal::TooManySets => pick(
            "This home has all the furnishing it can keep.".into(),
            "Dieses Zuhause hat schon so viel Einrichtung, wie es aufnehmen kann.".into(),
        ),
        UpgradeRefusal::GameRefused => pick(
            "The game could not change the furnishing right now; nothing changed.".into(),
            "Das Spiel konnte die Einrichtung gerade nicht ändern; nichts hat sich geändert."
                .into(),
        ),
    }
}

fn rest_refusal(de: bool, r: &RestRefusal) -> String {
    let pick = |en: String, d: String| if de { d } else { en };
    match r {
        RestRefusal::Off => pick(
            "Resting is switched off in the options.".into(),
            "Ausruhen ist in den Optionen ausgeschaltet.".into(),
        ),
        RestRefusal::NotAtHome => pick(
            "You can only rest at a home you own or rent.".into(),
            "Ausruhen geht nur in einem Zuhause, das dir gehört oder das du mietest.".into(),
        ),
        RestRefusal::Viewing => pick(
            "Not during a viewing.".into(),
            "Nicht während einer Besichtigung.".into(),
        ),
        RestRefusal::NotCalm => pick(
            "Not now: you are wanted or in a fight.".into(),
            "Jetzt nicht: du wirst gesucht oder bist in einem Kampf.".into(),
        ),
        RestRefusal::TooLong { max_hours } => pick(
            format!("That is longer than {max_hours} hours."),
            format!("Das ist länger als {max_hours} Stunden."),
        ),
        RestRefusal::AlreadyThere => pick(
            "It is that time already.".into(),
            "Es ist schon diese Uhrzeit.".into(),
        ),
        RestRefusal::BadTarget => pick(
            "That is not a time to rest until.".into(),
            "Bis dahin kann man nicht ausruhen.".into(),
        ),
        RestRefusal::GameRefused => pick(
            "The game did not let time pass right now.".into(),
            "Das Spiel hat die Zeit gerade nicht vorgestellt.".into(),
        ),
    }
}

fn storage_refusal(de: bool, r: &StorageRefusal) -> String {
    let pick = |en: String, d: String| if de { d } else { en };
    match r {
        StorageRefusal::Off => pick(
            "Storage is switched off in the options.".into(),
            "Lagern ist in den Optionen ausgeschaltet.".into(),
        ),
        StorageRefusal::Viewing => pick(
            "Not during a viewing.".into(),
            "Nicht während einer Besichtigung.".into(),
        ),
        StorageRefusal::NotAtHome => pick(
            "You can only use storage at a home you own or rent.".into(),
            "Lagern geht nur in einem Zuhause, das dir gehört oder das du mietest.".into(),
        ),
        StorageRefusal::NoStorage => pick(
            "This home has no room for that.".into(),
            "Dieses Zuhause hat dafür keinen Platz.".into(),
        ),
        StorageRefusal::BadItem => pick(
            "That item cannot be stored.".into(),
            "Dieser Gegenstand kann nicht eingelagert werden.".into(),
        ),
        StorageRefusal::Nothing => pick("Nothing to move.".into(), "Nichts zu bewegen.".into()),
        StorageRefusal::NotCarried { have } => pick(
            format!("You only carry {have}."),
            format!("Du trägst nur {have} bei dir."),
        ),
        StorageRefusal::SlotsFull { slots } => pick(
            format!("All {slots} storage slots are taken."),
            format!("Alle {slots} Lagerplätze sind belegt."),
        ),
        StorageRefusal::StackFull { room } => pick(
            format!("That slot has room for {room} more."),
            format!("In diesen Platz passen nur noch {room}."),
        ),
        StorageRefusal::SafeFull { room } => pick(
            format!("The safe has room for {} more.", money(*room)),
            format!("In den Tresor passen nur noch {}.", money(*room)),
        ),
        StorageRefusal::NotStored { have } => pick(
            format!("Only {have} stored here."),
            format!("Hier sind nur {have} eingelagert."),
        ),
        StorageRefusal::NotEnoughInSafe { have } => pick(
            format!("The safe holds only {}.", money(*have)),
            format!("Im Tresor sind nur {}.", money(*have)),
        ),
        StorageRefusal::NotEnoughMoney { have } => pick(
            format!("You only have {}.", money(*have)),
            format!("Du hast nur {}.", money(*have)),
        ),
        StorageRefusal::GameRefused => pick(
            "The game did not move it right now; nothing changed.".into(),
            "Das Spiel hat es gerade nicht bewegt; nichts hat sich geändert.".into(),
        ),
        StorageRefusal::NothingInCustody => pick(
            "Nothing is waiting in custody.".into(),
            "In der Verwahrung liegt nichts.".into(),
        ),
    }
}

fn travel_refusal(de: bool, r: &TravelRefusal) -> String {
    let pick = |en: String, d: String| if de { d } else { en };
    match r {
        TravelRefusal::Off => pick(
            "Fast travel is switched off in the options.".into(),
            "Schnellreisen ist in den Optionen ausgeschaltet.".into(),
        ),
        TravelRefusal::Viewing => pick(
            "Not during a viewing.".into(),
            "Nicht während einer Besichtigung.".into(),
        ),
        TravelRefusal::NotCalm => pick(
            "Not now: you are wanted or in a fight.".into(),
            "Jetzt nicht: du wirst gesucht oder bist in einem Kampf.".into(),
        ),
        TravelRefusal::NotHeld => pick(
            "You can only travel to a home you own or rent.".into(),
            "Reisen geht nur zu einem Zuhause, das dir gehört oder das du mietest.".into(),
        ),
        TravelRefusal::NoDoorSpot => pick(
            "That home has no spot to arrive at yet.".into(),
            "Dieses Zuhause hat noch keinen Ankunftsplatz.".into(),
        ),
        TravelRefusal::AlreadyThere => pick(
            "You are there already.".into(),
            "Du bist schon dort.".into(),
        ),
        TravelRefusal::Inside => pick(
            "Go outside first.".into(),
            "Geh zuerst nach draußen.".into(),
        ),
        TravelRefusal::TooSoon { minutes } => pick(
            format!("Too soon: wait {minutes} more game minutes."),
            format!("Zu früh: noch {minutes} Spielminuten warten."),
        ),
        TravelRefusal::NoClock => pick(
            "The game time is unknown right now.".into(),
            "Die Spielzeit ist gerade unbekannt.".into(),
        ),
        TravelRefusal::ChargeFailed => pick(
            "The fare could not be paid; you stay here.".into(),
            "Der Fahrpreis konnte nicht bezahlt werden; du bleibst hier.".into(),
        ),
        TravelRefusal::GameRefused => pick(
            "The game could not move you right now.".into(),
            "Das Spiel konnte dich gerade nicht bewegen.".into(),
        ),
        TravelRefusal::Moving => pick(
            "Wait a moment: you are still being moved.".into(),
            "Warte kurz: du wirst noch bewegt.".into(),
        ),
    }
}

fn skip_refusal(de: bool, r: &SkipRefusal) -> String {
    let pick = |en: String, d: String| if de { d } else { en };
    match r {
        SkipRefusal::TooSoon(s) => pick(
            format!("Too soon: wait {s} more seconds."),
            format!("Zu früh: noch {s} Sekunden warten."),
        ),
        SkipRefusal::NotCalm => pick(
            "Not now: you are wanted or on a mission.".into(),
            "Jetzt nicht: du wirst gesucht oder bist in einer Mission.".into(),
        ),
        SkipRefusal::TooLong { max_hours } => pick(
            format!("That is longer than {max_hours} hours."),
            format!("Das ist länger als {max_hours} Stunden."),
        ),
        SkipRefusal::AlreadyThere => pick(
            "It is that time already.".into(),
            "Es ist schon diese Uhrzeit.".into(),
        ),
        SkipRefusal::BadTime => pick(
            "That is not a time of day.".into(),
            "Das ist keine Uhrzeit.".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_has_thousands_separators() {
        assert_eq!(money(0), "$0");
        assert_eq!(money(999), "$999");
        assert_eq!(money(1_000), "$1,000");
        assert_eq!(money(1_250_000), "$1,250,000");
        assert_eq!(money(-4_300), "-$4,300");
        assert_eq!(
            money(i64::MIN),
            "-$9,223,372,036,854,775,808",
            "no overflow"
        );
    }

    #[test]
    fn both_languages_render_every_message() {
        let msgs = vec![
            Msg::Bought {
                name: "A".into(),
                price: 5,
                financed: true,
            },
            Msg::Sold {
                name: "A".into(),
                net: 5,
            },
            Msg::Upgraded {
                name: "A".into(),
                upgrade: "alarm".into(),
            },
            Msg::Renovated { name: "A".into() },
            Msg::Refused(Refusal::NotEnoughMoney {
                needed: 2,
                available: 1,
            }),
            Msg::Refused(Refusal::LoansOff),
            Msg::ChargeFailed,
            Msg::MissedPayment {
                name: "A".into(),
                in_a_row: 2,
            },
            Msg::LeaseMissed {
                name: "A".into(),
                in_a_row: 1,
            },
            Msg::ForcedSale {
                name: "A".into(),
                payout: 5,
            },
            Msg::Evicted { name: "A".into() },
            Msg::PayoutPending { name: "A".into() },
            Msg::CarsLeftBehind {
                name: "A".into(),
                count: 2,
            },
            Msg::Viewing { name: "A".into() },
            Msg::ViewingEnded { name: "A".into() },
            Msg::Rented {
                name: "A".into(),
                rent: 5,
                deposit: 10,
            },
            Msg::LeaseEnded {
                name: "A".into(),
                refund: 10,
            },
            Msg::LoanPaidOff { name: "A".into() },
            Msg::Burglary {
                name: "A".into(),
                loss: 3,
            },
            Msg::Raid { name: "A".into() },
            Msg::GangAttack { name: "A".into() },
            Msg::Storm {
                name: "A".into(),
                cost: 9,
            },
            Msg::Complaint {
                name: "A".into(),
                fine: 9,
            },
            Msg::Slept {
                hours: 7,
                minutes: 30,
            },
            Msg::SkipRefused(SkipRefusal::TooSoon(5)),
            Msg::SkipRefused(SkipRefusal::NotCalm),
            Msg::Rested { hours: 8, level: 2 },
            Msg::Rested { hours: 3, level: 0 },
            Msg::RestRefused(RestRefusal::Off),
            Msg::RestRefused(RestRefusal::NotAtHome),
            Msg::RestRefused(RestRefusal::Viewing),
            Msg::RestRefused(RestRefusal::NotCalm),
            Msg::RestRefused(RestRefusal::TooLong { max_hours: 12 }),
            Msg::RestRefused(RestRefusal::AlreadyThere),
            Msg::RestRefused(RestRefusal::BadTarget),
            Msg::RestRefused(RestRefusal::GameRefused),
            Msg::RestNoEffect,
            Msg::ItemStored {
                item: "x".into(),
                count: 2,
            },
            Msg::ItemTaken {
                item: "x".into(),
                count: 2,
            },
            Msg::CashStored { amount: 100 },
            Msg::CashTaken { amount: 100 },
            Msg::GoodsInCustody { name: "A".into() },
            Msg::CustodyClaimed { kinds: 1, cash: 5 },
            Msg::CustodyLeft { kinds: 1, cash: 0 },
            Msg::Travelled {
                name: "A".into(),
                fare: 0,
            },
            Msg::Travelled {
                name: "A".into(),
                fare: 50,
            },
            Msg::TravelRefundFailed { amount: 50 },
            Msg::TravelRefunded { amount: 50 },
            Msg::StorageNotInGameSave,
            Msg::CustodyFull { name: "A".into() },
            Msg::UpgradeRefused(UpgradeRefusal::RentersLimit),
            Msg::LevelFitted {
                name: "A".into(),
                kind: UpgradeKind::Parking,
                level: 2,
            },
            Msg::SetBought {
                name: "A".into(),
                set: "s".into(),
            },
            Msg::SetBoughtInactive {
                name: "A".into(),
                set: "s".into(),
            },
            Msg::SetSwitched {
                set: "s".into(),
                active: true,
            },
            Msg::SetSwitched {
                set: "s".into(),
                active: false,
            },
            Msg::FurnishingNotSetUp { name: "A".into() },
            Msg::OfferMade {
                name: "A".into(),
                price: 5,
                until: GameDate::new(2027, 1, 30).unwrap(),
            },
            Msg::OfferLapsed { name: "A".into() },
            Msg::SoldStillInside { name: "A".into() },
            Msg::Saved,
            Msg::SaveFailed,
            Msg::NotAtAProperty,
            Msg::StateFileTooNew(3),
            Msg::StateFileDamaged,
            Msg::StateFileRestored,
        ];
        for m in &msgs {
            let (en, de) = (render(Lang::En, m), render(Lang::De, m));
            assert!(!en.is_empty() && !de.is_empty(), "{m:?}");
            assert_ne!(en, de, "{m:?} is translated");
        }
        assert!(render(
            Lang::En,
            &Msg::Bought {
                name: "Loft".into(),
                price: 350_000,
                financed: false
            }
        )
        .contains("$350,000"));
        assert!(render(
            Lang::De,
            &Msg::Slept {
                hours: 7,
                minutes: 30
            }
        )
        .contains("7 Std. 30 Min."));
    }

    #[test]
    fn every_refusal_and_skip_refusal_has_text() {
        use Refusal::*;
        for r in [
            UnknownProperty,
            AlreadyOwned,
            NotOwned,
            BadTerm,
            LoansOff,
            UnknownUpgrade,
            AlreadyInstalled,
            NothingToDo,
            InArrears,
            TooRunDownForTenant,
            AlreadyRented,
            NotRented,
            NoInterior,
            NotChecked,
            NotUsable,
            NoDoorSpot,
            NotAtEntrance,
            DoorFailed,
            WhileViewing,
            NotCalm,
            NoOffer,
            Moving,
            DownPaymentTooLow { minimum: 1 },
        ] {
            assert!(!refusal(false, &r).is_empty() && !refusal(true, &r).is_empty());
        }
        for r in [
            SkipRefusal::TooLong { max_hours: 4 },
            SkipRefusal::AlreadyThere,
            SkipRefusal::BadTime,
        ] {
            assert!(!skip_refusal(false, &r).is_empty() && !skip_refusal(true, &r).is_empty());
        }
        use StorageRefusal as S;
        for r in [
            S::Off,
            S::Viewing,
            S::NotAtHome,
            S::NoStorage,
            S::BadItem,
            S::Nothing,
            S::NotCarried { have: 1 },
            S::SlotsFull { slots: 4 },
            S::StackFull { room: 3 },
            S::SafeFull { room: 50 },
            S::NotStored { have: 2 },
            S::NotEnoughInSafe { have: 9 },
            S::NotEnoughMoney { have: 9 },
            S::GameRefused,
            S::NothingInCustody,
        ] {
            let (en, de) = (storage_refusal(false, &r), storage_refusal(true, &r));
            assert!(!en.is_empty() && !de.is_empty() && en != de, "{r:?}");
        }
        use TravelRefusal as T;
        for r in [
            T::Off,
            T::Viewing,
            T::NotCalm,
            T::NotHeld,
            T::NoDoorSpot,
            T::AlreadyThere,
            T::Inside,
            T::TooSoon { minutes: 5 },
            T::NoClock,
            T::ChargeFailed,
            T::GameRefused,
            T::Moving,
        ] {
            let (en, de) = (travel_refusal(false, &r), travel_refusal(true, &r));
            assert!(!en.is_empty() && !de.is_empty() && en != de, "{r:?}");
        }
        use UpgradeRefusal as U;
        for r in [
            U::Off,
            U::Viewing,
            U::NotHeld,
            U::NotAtHome,
            U::MaxLevel,
            U::RentersLimit,
            U::NotPossibleHere,
            U::NotEnoughMoney {
                needed: 2,
                available: 1,
            },
            U::ChargeFailed,
            U::UnknownSet,
            U::SetOwned,
            U::SetNotOwned,
            U::TooManySets,
            U::GameRefused,
        ] {
            let (en, de) = (upgrade_refusal(false, &r), upgrade_refusal(true, &r));
            assert!(!en.is_empty() && !de.is_empty() && en != de, "{r:?}");
        }
        for k in UpgradeKind::ALL {
            assert_ne!(kind_label(Lang::En, k), kind_label(Lang::De, k), "{k:?}");
        }
        assert_eq!(Lang::parse("Deutsch"), Some(Lang::De));
        assert_eq!(Lang::parse("fr"), None);
    }
}
