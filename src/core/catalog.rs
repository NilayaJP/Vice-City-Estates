//! The properties on offer and the upgrades they can get.
//!
//! The list of properties is data, not code: `estates-properties.txt` next to the DLL, one block
//! per property (a sample with made-up places ships with the mod; where a property really is in
//! the game world belongs in the player's own file).
//!
//! ```text
//! property bungalow_03
//! name Ocean View Bungalow
//! type beach_house          # apartment, beach_house, villa, penthouse, houseboat, fixer
//! district ocean_view
//! price 1250000
//! condition 700             # 0 to 1000 (per mille)
//! garage 4
//! storage 60
//! features pool alarm_basic
//! entrance 100.0 200.0 5.0  # where the player buys and enters
//! interior some_interior    # the game interior behind the door (without one: not offered)
//! zone outdoor 105.0 210.0 5.0 8.0 2   # parking: outdoor|garage x y z radius capacity
//! end
//! ```

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Apartment,
    BeachHouse,
    Villa,
    Penthouse,
    Houseboat,
    /// A run-down property that is cheap and good for flipping.
    Fixer,
}

impl Kind {
    pub fn parse(text: &str) -> Option<Kind> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "apartment" | "loft" => Kind::Apartment,
            "beach_house" | "bungalow" => Kind::BeachHouse,
            "villa" => Kind::Villa,
            "penthouse" => Kind::Penthouse,
            "houseboat" | "marina" => Kind::Houseboat,
            "fixer" | "fixer_upper" => Kind::Fixer,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Apartment => "apartment",
            Kind::BeachHouse => "beach_house",
            Kind::Villa => "villa",
            Kind::Penthouse => "penthouse",
            Kind::Houseboat => "houseboat",
            Kind::Fixer => "fixer",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub district: String,
    pub base_price: i64,
    /// 0 to 1000.
    pub condition: u32,
    pub garage_slots: u32,
    pub storage_slots: u32,
    pub features: Vec<String>,
    pub entrance: [f32; 3],
    pub interior: Option<String>,
    /// Where the player's cars count as parked at this property.
    pub zones: Vec<ParkingZone>,
}

impl Property {
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }

    /// Only properties with a walkable interior are offered for viewing, buying and renting.
    pub fn offered(&self) -> bool {
        self.interior.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZoneKind {
    /// On the property, in the open.
    Outdoor,
    Garage,
}

impl ZoneKind {
    pub fn parse(text: &str) -> Option<ZoneKind> {
        match text.trim().to_ascii_lowercase().as_str() {
            "outdoor" => Some(ZoneKind::Outdoor),
            "garage" => Some(ZoneKind::Garage),
            _ => None,
        }
    }
}

/// An area where a car counts as parked: a sphere around `centre`. The capacity is only
/// counted; a full zone warns, it never removes a car.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParkingZone {
    pub kind: ZoneKind,
    pub centre: [f32; 3],
    pub radius: f32,
    pub capacity: u32,
}

/// What an upgrade costs and gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Upgrade {
    pub id: &'static str,
    /// Cost as per mille of the property's base price.
    pub cost_per_mille: i64,
    pub garage_bonus: u32,
    pub storage_bonus: u32,
    /// Raises the protection against burglary.
    pub security: u32,
    /// Share of the cost that comes back when the property is sold, per cent.
    pub resale_percent: i64,
}

pub const UPGRADES: [Upgrade; 6] = [
    Upgrade {
        id: "alarm_basic",
        cost_per_mille: 8,
        garage_bonus: 0,
        storage_bonus: 0,
        security: 1,
        resale_percent: 50,
    },
    Upgrade {
        id: "alarm_pro",
        cost_per_mille: 25,
        garage_bonus: 0,
        storage_bonus: 0,
        security: 3,
        resale_percent: 50,
    },
    Upgrade {
        id: "garage_extension",
        cost_per_mille: 60,
        garage_bonus: 4,
        storage_bonus: 0,
        security: 0,
        resale_percent: 70,
    },
    Upgrade {
        id: "storage_extension",
        cost_per_mille: 30,
        garage_bonus: 0,
        storage_bonus: 40,
        security: 0,
        resale_percent: 60,
    },
    Upgrade {
        id: "furnishing_basic",
        cost_per_mille: 20,
        garage_bonus: 0,
        storage_bonus: 0,
        security: 0,
        resale_percent: 40,
    },
    Upgrade {
        id: "furnishing_premium",
        cost_per_mille: 70,
        garage_bonus: 0,
        storage_bonus: 0,
        security: 0,
        resale_percent: 60,
    },
];

pub fn upgrade(id: &str) -> Option<&'static Upgrade> {
    UPGRADES.iter().find(|u| u.id == id)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub properties: Vec<Property>,
    index: HashMap<String, usize>,
}

impl Catalog {
    pub fn get(&self, id: &str) -> Option<&Property> {
        self.index.get(id).map(|i| &self.properties[*i])
    }

    pub fn districts(&self) -> Vec<String> {
        let mut d: Vec<String> = self.properties.iter().map(|p| p.district.clone()).collect();
        d.sort();
        d.dedup();
        d
    }
}

/// Reads the property file; blocks with problems are skipped and noted.
pub fn parse(text: &str) -> (Catalog, Vec<String>) {
    let mut catalog = Catalog::default();
    let mut notes = Vec::new();
    let mut current: Option<(usize, Draft)> = None;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(k, r)| (k, r.trim()));
        let key = key.to_ascii_lowercase();
        if key == "property" {
            if let Some((at, _)) = current.take() {
                notes.push(format!("line {}: property block without end", at + 1));
            }
            current = Some((
                n,
                Draft {
                    id: rest.to_string(),
                    ..Draft::default()
                },
            ));
            continue;
        }
        let Some((_, draft)) = current.as_mut() else {
            notes.push(format!("line {}: {key} outside a property block", n + 1));
            continue;
        };
        if key == "end" {
            let (start, draft) = current.take().expect("inside a block");
            if draft.broken {
                continue; // the bad line was noted already
            }
            match draft.finish() {
                Ok(p) if catalog.index.contains_key(&p.id) => notes.push(format!(
                    "line {}: property {} is listed twice",
                    start + 1,
                    p.id
                )),
                Ok(p) => {
                    catalog.index.insert(p.id.clone(), catalog.properties.len());
                    catalog.properties.push(p);
                }
                Err(e) => notes.push(format!("line {}: {e}", start + 1)),
            }
            continue;
        }
        if let Err(e) = draft.set(&key, rest) {
            notes.push(format!("line {}: {e}", n + 1));
            draft.broken = true;
        }
    }
    if let Some((at, _)) = current {
        notes.push(format!("line {}: property block without end", at + 1));
    }
    (catalog, notes)
}

#[derive(Default)]
struct Draft {
    id: String,
    name: Option<String>,
    kind: Option<Kind>,
    district: Option<String>,
    price: Option<i64>,
    condition: Option<u32>,
    garage: u32,
    storage: u32,
    features: Vec<String>,
    entrance: Option<[f32; 3]>,
    interior: Option<String>,
    zones: Vec<ParkingZone>,
    broken: bool,
}

/// `outdoor|garage X Y Z RADIUS CAPACITY`: finite numbers, a radius above 0, a capacity of 1 or
/// more.
fn parse_zone(value: &str) -> Result<ParkingZone, String> {
    const USAGE: &str = "zone needs outdoor|garage x y z radius capacity";
    let w: Vec<&str> = value.split_whitespace().collect();
    let [kind, x, y, z, radius, capacity] = w.as_slice() else {
        return Err(USAGE.into());
    };
    let kind = ZoneKind::parse(kind).ok_or_else(|| format!("unknown zone kind {kind}"))?;
    let f = |v: &str| {
        v.parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| USAGE.to_string())
    };
    let radius = f(radius)?;
    if radius <= 0.0 {
        return Err("zone radius must be above 0".into());
    }
    let capacity = capacity
        .parse::<u32>()
        .ok()
        .filter(|c| *c > 0)
        .ok_or("zone capacity must be 1 or more")?;
    Ok(ParkingZone {
        kind,
        centre: [f(x)?, f(y)?, f(z)?],
        radius,
        capacity,
    })
}

impl Draft {
    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let num = |v: &str| {
            v.parse::<i64>()
                .map_err(|_| format!("{key} needs a whole number"))
        };
        match key {
            "name" => self.name = Some(value.to_string()),
            "type" => {
                self.kind = Some(Kind::parse(value).ok_or_else(|| format!("unknown type {value}"))?)
            }
            "district" => self.district = Some(value.to_ascii_lowercase()),
            "price" => {
                self.price = Some(num(value).and_then(|v| {
                    if v > 0 {
                        Ok(v)
                    } else {
                        Err("price must be above 0".to_string())
                    }
                })?)
            }
            "condition" => {
                self.condition = Some(num(value).and_then(|v| {
                    u32::try_from(v)
                        .ok()
                        .filter(|v| *v <= 1000)
                        .ok_or("condition is 0 to 1000".to_string())
                })?)
            }
            "garage" => {
                self.garage = num(value).and_then(|v| {
                    u32::try_from(v).map_err(|_| "garage cannot be negative".to_string())
                })?
            }
            "storage" => {
                self.storage = num(value).and_then(|v| {
                    u32::try_from(v).map_err(|_| "storage cannot be negative".to_string())
                })?
            }
            "features" => {
                self.features = value
                    .split_whitespace()
                    .map(str::to_ascii_lowercase)
                    .collect()
            }
            "entrance" => {
                let f: Vec<f32> = value
                    .split_whitespace()
                    .filter_map(|w| w.parse().ok())
                    .collect();
                match f.as_slice() {
                    [x, y, z] if value.split_whitespace().count() == 3 => {
                        self.entrance = Some([*x, *y, *z])
                    }
                    _ => return Err("entrance needs x y z".into()),
                }
            }
            "interior" => self.interior = Some(value.to_string()).filter(|v| !v.is_empty()),
            "zone" => self.zones.push(parse_zone(value)?),
            other => return Err(format!("unknown key {other}")),
        }
        Ok(())
    }

    fn finish(self) -> Result<Property, String> {
        let id = self.id.trim().to_ascii_lowercase();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("bad property id '{}'", self.id));
        }
        if self.broken {
            return Err(format!("property {id} has a bad line and is skipped"));
        }
        let need = |what: &str| format!("property {id} has no {what}");
        Ok(Property {
            name: self.name.clone().unwrap_or_else(|| id.clone()),
            kind: self.kind.ok_or_else(|| need("type"))?,
            district: self.district.ok_or_else(|| need("district"))?,
            base_price: self.price.ok_or_else(|| need("price"))?,
            condition: self.condition.unwrap_or(800),
            garage_slots: self.garage,
            storage_slots: self.storage,
            features: self.features,
            entrance: self.entrance.ok_or_else(|| need("entrance"))?,
            interior: self.interior,
            zones: self.zones,
            id,
        })
    }
}

/// The properties that come with the mod (made-up places and prices).
pub const SAMPLE: &str = "\
property loft_01
name Downtown Loft
type apartment
district downtown
price 350000
condition 800
garage 2
storage 20
features alarm_basic
entrance 10.0 20.0 3.0
interior sample_loft_room
end

property bungalow_03
name Ocean View Bungalow
type beach_house
district ocean_view
price 1250000
condition 700
garage 4
storage 60
features pool alarm_basic
entrance 110.5 -240.0 4.5
interior sample_bungalow_room
zone outdoor 115.0 -235.0 4.5 8.0 2
zone garage 104.0 -246.0 4.5 5.0 2
end

property villa_07
name Hillside Villa
type villa
district hills
price 4800000
condition 900
garage 12
storage 120
features pool alarm_pro garden
entrance -300.0 410.0 55.0
interior sample_villa_room
zone outdoor -290.0 420.0 55.0 15.0 6
zone garage -312.0 404.0 55.0 9.0 6
end

property penthouse_02
name Skyline Penthouse
type penthouse
district downtown
price 9500000
condition 950
garage 6
storage 80
features helipad alarm_pro
entrance 12.0 25.0 120.0
interior sample_penthouse_room
end

property boat_05
name Marina Houseboat
type houseboat
district marina
price 780000
condition 600
garage 1
storage 30
features dock
entrance 220.0 -80.0 0.5
interior sample_houseboat_room
end

property fixer_09
name Run-down Duplex
type fixer
district ocean_view
price 210000
condition 250
garage 1
storage 10
entrance 130.0 -260.0 4.0
interior sample_duplex_room
end
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_catalog_is_complete_and_valid() {
        let (c, notes) = parse(SAMPLE);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(c.properties.len(), 6);
        let b = c.get("bungalow_03").unwrap();
        assert_eq!(
            (b.kind, b.base_price, b.garage_slots),
            (Kind::BeachHouse, 1_250_000, 4)
        );
        assert!(b.has("pool") && !b.has("helipad"));
        assert_eq!(
            c.districts(),
            vec!["downtown", "hills", "marina", "ocean_view"]
        );
        assert!(c.get("nope").is_none());
    }

    #[test]
    fn broken_blocks_are_skipped_and_explained() {
        let text = "\
property ok_1
type villa
district a
price 100
entrance 1 2 3
end
property no_price
type villa
district a
entrance 1 2 3
end
property bad_type
type castle
district a
price 5
entrance 1 2 3
end
property ok_1
type villa
district a
price 100
entrance 1 2 3
end
property no_end
type villa
name outside
price 7 # fine
stray 5
";
        let (c, notes) = parse(text);
        assert_eq!(c.properties.len(), 1, "{notes:?}");
        assert_eq!(notes.len(), 5, "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("no price")));
        assert!(notes.iter().any(|n| n.contains("unknown type")));
        assert!(notes.iter().any(|n| n.contains("listed twice")));
        assert!(notes.iter().any(|n| n.contains("without end")));
    }

    #[test]
    fn values_are_checked() {
        let bad = |line: &str| {
            let text = format!(
                "property p\ntype villa\ndistrict d\nprice 5\nentrance 1 2 3\n{line}\nend\n"
            );
            let (c, notes) = parse(&text);
            assert!(
                c.properties.is_empty() && !notes.is_empty(),
                "{line}: {notes:?}"
            );
        };
        bad("condition 2000");
        bad("price -4");
        bad("garage -1");
        bad("entrance 1 2");
        bad("colour red");
        let (c, _) = parse(
            "property Mixed_Case_1\ntype Loft\ndistrict Down\nprice 5\nentrance 0 0 0\nend\n",
        );
        assert_eq!(c.get("mixed_case_1").unwrap().district, "down");
    }

    #[test]
    fn parking_zones_are_read_and_checked() {
        let base = "property p\ntype villa\ndistrict d\nprice 5\nentrance 1 2 3\n";
        let (c, notes) = parse(&format!(
            "{base}zone outdoor 1.5 2 3 8 2\nzone GARAGE -4 5 6.25 3.5 1\ninterior made_up_room\nend\n"
        ));
        assert!(notes.is_empty(), "{notes:?}");
        let p = c.get("p").unwrap();
        assert_eq!(
            p.zones,
            vec![
                ParkingZone {
                    kind: ZoneKind::Outdoor,
                    centre: [1.5, 2.0, 3.0],
                    radius: 8.0,
                    capacity: 2
                },
                ParkingZone {
                    kind: ZoneKind::Garage,
                    centre: [-4.0, 5.0, 6.25],
                    radius: 3.5,
                    capacity: 1
                }
            ]
        );
        assert!(p.offered());
        let (c, notes) = parse(&format!("{base}end\n"));
        assert!(notes.is_empty());
        let p = c.get("p").unwrap();
        assert!(p.zones.is_empty() && !p.offered(), "no zones, no interior");
        for bad in [
            "zone sky 0 0 0 5 1",
            "zone outdoor 0 0 0 -5 1",
            "zone outdoor 0 0 0 5 0",
            "zone outdoor 0 0 0 5",
            "zone garage 0 0 0 nan 1",
            "zone garage 0 0 inf 5 1",
            "zone",
        ] {
            let (c, notes) = parse(&format!("{base}{bad}\nend\n"));
            assert!(
                c.properties.is_empty() && !notes.is_empty(),
                "{bad}: {notes:?}"
            );
        }
    }

    #[test]
    fn every_sample_property_has_an_interior_and_some_have_zones() {
        let (c, _) = parse(SAMPLE);
        assert!(c.properties.iter().all(Property::offered));
        assert!(!c.get("bungalow_03").unwrap().zones.is_empty());
        assert!(!c.get("villa_07").unwrap().zones.is_empty());
    }

    #[test]
    fn upgrades_are_found_by_id() {
        assert_eq!(upgrade("garage_extension").unwrap().garage_bonus, 4);
        assert!(upgrade("moat").is_none());
        let mut ids: Vec<&str> = UPGRADES.iter().map(|u| u.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), UPGRADES.len(), "ids are unique");
    }
}
