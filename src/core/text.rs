//! Every sentence the mod shows, in English and German.

use super::skip::SkipRefusal;
use super::state::Refusal;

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
    Foreclosed {
        name: String,
    },
    LoanPaidOff {
        name: String,
    },
    Burglary {
        name: String,
        severity: u32,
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
    Saved,
    SaveFailed,
    NotAtAProperty,
    StateFileTooNew(u32),
    StateFileDamaged,
    StateFileRestored,
}

fn money(v: i64) -> String {
    let digits = v.abs().to_string();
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
        Msg::Foreclosed { name } => pick(format!("The bank took {name} back."), format!("Die Bank hat {name} zurückgeholt.")),
        Msg::LoanPaidOff { name } => pick(format!("The loan on {name} is paid off."), format!("Der Kredit für {name} ist abbezahlt.")),
        Msg::Burglary { name, severity } => pick(
            format!("Burglary at {name}: {}.", ["a few things are gone", "a lot is gone", "the store is almost empty"][(*severity as usize).clamp(1, 3) - 1]),
            format!("Einbruch bei {name}: {}.", ["ein paar Dinge fehlen", "vieles fehlt", "das Lager ist fast leer"][(*severity as usize).clamp(1, 3) - 1]),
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
            Msg::Foreclosed { name: "A".into() },
            Msg::LoanPaidOff { name: "A".into() },
            Msg::Burglary {
                name: "A".into(),
                severity: 3,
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
        assert_eq!(Lang::parse("Deutsch"), Some(Lang::De));
        assert_eq!(Lang::parse("fr"), None);
    }
}
