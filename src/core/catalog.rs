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
//! storage 60                # stash item slots, 0 to 200 (default: by price tier, 0: none)
//! safe 100000               # cash the safe holds, 0 to 100000000 (default: by price tier)
//! features pool alarm_basic
//! entrance 100.0 200.0 5.0  # where the player buys and enters
//! interior some_interior    # the game interior behind the door (without one: not offered)
//! zone outdoor 105.0 210.0 5.0 8.0 2   # parking: outdoor|garage x y z radius capacity
//! usable yes                # yes, no, unclear (default): checked on a supervised visit
//! access door               # door (default): walk in; teleport: the host moves the player
//! door 101.0 201.0 5.0      # a safe outdoor spot in front of the house (needed for teleport)
//! bounds 90 190 0 110 215 12   # min x y z, max x y z of the interior
//! rest 2                    # 0 to 3: how well the player rests there (default: by price)
//! furnish set_a 25000       # a furnishing set the game can switch: NAME COST (at most 8)
//! note free text, ignored by the mod
//! end
//! ```
//!
//! A property is offered only when it is `usable yes`, has an `interior`, and either is entered
//! through a real door or has a `door` spot. Files from before these keys still load; their
//! properties read "not checked yet" until they are marked usable. `docs/catalog-format.md`
//! describes every key for the owner. This file needs nothing outside `std`, so the checker in
//! `examples/catalog_check.rs` can include it on its own.

use std::collections::HashMap;
use std::fmt;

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
    /// Item slots of the stash: the `storage` key, else by price tier (0: no storage).
    pub storage_slots: u32,
    /// The most cash the safe holds: the `safe` key, else by price tier (0: no safe).
    pub safe_limit: i64,
    pub features: Vec<String>,
    pub entrance: [f32; 3],
    pub interior: Option<String>,
    /// Where the player's cars count as parked at this property.
    pub zones: Vec<ParkingZone>,
    /// What a supervised visit found.
    pub usable: Usable,
    pub access: Access,
    /// A safe outdoor spot in front of the house.
    pub door: Option<[f32; 3]>,
    /// The box the interior fills, so the host can tell which property the player is in.
    pub bounds: Option<Bounds>,
    /// The owner's own remark; the rules ignore it.
    pub note: Option<String>,
    /// Overrides the rest level that follows from the price (0 to 3).
    pub rest: Option<u8>,
    /// Furnishing sets the player can buy and switch, at most [`MAX_FURNISH_SETS`].
    pub furnish: Vec<FurnishSet>,
}

/// A furnishing set: an opaque name of interior entity sets the game side switches, and its price.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FurnishSet {
    pub name: String,
    pub cost: i64,
}

/// The most furnishing sets one property may name.
pub const MAX_FURNISH_SETS: usize = 8;
/// The highest price of one furnishing set.
pub const MAX_FURNISH_COST: i64 = 100_000_000;
/// The longest furnishing set name.
pub const MAX_SET_NAME: usize = 48;

/// A furnishing set name: 1 to [`MAX_SET_NAME`] letters, digits, `_`, `-` and `.`.
pub fn valid_set_name(name: &str) -> bool {
    (1..=MAX_SET_NAME).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Below this base price a house rests at level 1.
pub const REST_CHEAP_BELOW: i64 = 500_000;
/// Below this base price (and not cheap) a house rests at level 2; from here on level 3.
pub const REST_MID_BELOW: i64 = 3_000_000;

/// Stash item slots by price tier (cheap, mid, expensive), when the catalog sets none.
pub const STORAGE_BY_TIER: [u32; 3] = [4, 12, 30];
/// Safe limits by price tier (cheap, mid, expensive), when the catalog sets none.
pub const SAFE_BY_TIER: [i64; 3] = [10_000, 100_000, 1_000_000];
/// The most stash slots a property can have (the `storage` key and upgrades together).
pub const MAX_STORAGE_SLOTS: u32 = 200;
/// The largest safe limit the `safe` key may set.
pub const MAX_SAFE_LIMIT: i64 = 100_000_000;

/// 0 (cheap), 1 (mid) or 2 (expensive), from the base price; the same bounds as the rest level.
pub fn price_tier(base_price: i64) -> usize {
    match base_price {
        p if p < REST_CHEAP_BELOW => 0,
        p if p < REST_MID_BELOW => 1,
        _ => 2,
    }
}

impl Property {
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }

    /// Why the property is not offered, if it is not. Offered means: usable, an interior, and
    /// either a real door or a door spot to come back out to.
    pub fn availability(&self) -> Result<(), Unavailable> {
        match self.usable {
            Usable::Unclear => return Err(Unavailable::NotChecked),
            Usable::No => return Err(Unavailable::NotUsable),
            Usable::Yes => {}
        }
        if self.interior.is_none() {
            return Err(Unavailable::NoInterior);
        }
        if self.access == Access::Teleport && self.door.is_none() {
            return Err(Unavailable::NoDoorSpot);
        }
        Ok(())
    }

    /// Only these properties can be viewed, bought and rented.
    pub fn offered(&self) -> bool {
        self.availability().is_ok()
    }

    /// How well the player rests here, 0 (not at all) to 3: the `rest` key, else by price tier.
    pub fn rest_level(&self) -> u8 {
        self.rest.unwrap_or(match self.base_price {
            p if p < REST_CHEAP_BELOW => 1,
            p if p < REST_MID_BELOW => 2,
            _ => 3,
        })
    }

    /// Where a player who is put outside goes: the door spot if there is one, else the entrance.
    pub fn outside(&self) -> [f32; 3] {
        self.door.unwrap_or(self.entrance)
    }
}

/// What a supervised visit found out about the house.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Usable {
    Yes,
    No,
    #[default]
    Unclear,
}

impl Usable {
    pub fn parse(text: &str) -> Option<Usable> {
        match text.trim().to_ascii_lowercase().as_str() {
            "yes" => Some(Usable::Yes),
            "no" => Some(Usable::No),
            "unclear" => Some(Usable::Unclear),
            _ => None,
        }
    }
}

/// How the player gets in and out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    /// A real door: the player walks in, the interior is found by its bounds.
    #[default]
    Door,
    /// No usable door: the host moves the player in, and back out to the door spot.
    Teleport,
}

impl Access {
    pub fn parse(text: &str) -> Option<Access> {
        match text.trim().to_ascii_lowercase().as_str() {
            "door" => Some(Access::Door),
            "teleport" => Some(Access::Teleport),
            _ => None,
        }
    }
}

/// Why a property is not offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// `usable` is not set or `unclear`.
    NotChecked,
    /// `usable no`.
    NotUsable,
    NoInterior,
    /// Doorless (`access teleport`) without a spot to come back out to.
    NoDoorSpot,
}

/// An axis-aligned box, `min` to `max` (inclusive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Bounds {
    /// False for a position with NaN in it.
    pub fn contains(&self, p: [f32; 3]) -> bool {
        (0..3).all(|i| p[i] >= self.min[i] && p[i] <= self.max[i])
    }

    /// True when the two boxes share more than a face.
    pub fn overlaps(&self, o: &Bounds) -> bool {
        (0..3).all(|i| self.min[i] < o.max[i] && o.min[i] < self.max[i])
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

    /// The property whose interior bounds contain `pos` (the first one in the file if bounds
    /// overlap, which `validate` reports). None for a position with NaN in it. Any property
    /// with bounds counts, offered or not, held or not: callers must filter by
    /// [`Property::offered`] or by what the player owns or rents.
    pub fn property_at(&self, pos: [f32; 3]) -> Option<&str> {
        self.properties
            .iter()
            .find(|p| p.bounds.is_some_and(|b| b.contains(pos)))
            .map(|p| p.id.as_str())
    }

    /// How many properties are offered (see [`Property::availability`]).
    pub fn offered_count(&self) -> usize {
        self.properties.iter().filter(|p| p.offered()).count()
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
    let (catalog, problems, _) = read(text);
    (catalog, problems.iter().map(Problem::to_string).collect())
}

/// Something wrong in a catalog file, with the line it is on (1-based).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub text: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.text)
    }
}

/// Checks a catalog file more strictly than loading does: every line the loader skips, plus
/// what loads but cannot work (a doorless house without a door spot, usable without an
/// interior, two properties with the same interior, parking zones or interior bounds of two
/// properties that overlap). Sorted by line.
pub fn validate(text: &str) -> Vec<Problem> {
    let (catalog, mut problems, starts) = read(text);
    let props = &catalog.properties;
    for (i, p) in props.iter().enumerate() {
        let line = starts[i];
        let mut say = |text: String| problems.push(Problem { line, text });
        if p.access == Access::Teleport && p.door.is_none() {
            say(format!(
                "property {} has access teleport but no door spot",
                p.id
            ));
        }
        if p.usable == Usable::Yes && p.interior.is_none() {
            say(format!("property {} is usable but has no interior", p.id));
        }
        for (j, q) in props[..i].iter().enumerate() {
            if let (Some(a), Some(b)) = (&p.interior, &q.interior) {
                if a == b {
                    say(format!(
                        "properties {} (line {}) and {} (line {line}) share the interior {a}",
                        q.id, starts[j], p.id
                    ));
                }
            }
            let zones_meet = p.zones.iter().any(|a| {
                q.zones
                    .iter()
                    .any(|b| distance(a.centre, b.centre) < a.radius + b.radius)
            });
            if zones_meet {
                say(format!(
                    "parking zones of {} and {} overlap (a car would count for both)",
                    q.id, p.id
                ));
            }
            if let (Some(a), Some(b)) = (&p.bounds, &q.bounds) {
                if a.overlaps(b) {
                    say(format!("bounds of {} and {} overlap", q.id, p.id));
                }
            }
        }
    }
    problems.sort_by_key(|p| p.line);
    problems
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The catalog, the problems, and the line each loaded property starts on.
fn read(text: &str) -> (Catalog, Vec<Problem>, Vec<usize>) {
    let mut catalog = Catalog::default();
    let mut notes = Vec::new();
    let mut starts = Vec::new();
    let mut note = |line: usize, text: String| notes.push(Problem { line, text });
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
                note(at + 1, "property block without end".into());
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
            note(n + 1, format!("{key} outside a property block"));
            continue;
        };
        if key == "end" {
            let (start, draft) = current.take().expect("inside a block");
            if draft.broken {
                continue; // the bad line was noted already
            }
            match draft.finish() {
                Ok(p) if catalog.index.contains_key(&p.id) => {
                    note(start + 1, format!("property {} is listed twice", p.id))
                }
                Ok(p) => {
                    catalog.index.insert(p.id.clone(), catalog.properties.len());
                    catalog.properties.push(p);
                    starts.push(start + 1);
                }
                Err(e) => note(start + 1, e),
            }
            continue;
        }
        if let Err(e) = draft.set(&key, rest) {
            note(n + 1, e);
            draft.broken = true;
        }
    }
    if let Some((at, _)) = current {
        note(at + 1, "property block without end".into());
    }
    (catalog, notes, starts)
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
    storage: Option<u32>,
    safe: Option<i64>,
    features: Vec<String>,
    entrance: Option<[f32; 3]>,
    interior: Option<String>,
    zones: Vec<ParkingZone>,
    usable: Usable,
    access: Access,
    door: Option<[f32; 3]>,
    bounds: Option<Bounds>,
    note: Option<String>,
    rest: Option<u8>,
    furnish: Vec<FurnishSet>,
    broken: bool,
}

/// The highest price a catalog may ask (keeps every price formula far from overflow).
pub const MAX_PRICE: i64 = 1_000_000_000_000;
/// The most garage or storage slots.
pub const MAX_SLOTS: u32 = 1_000;
/// The most cars one parking zone counts.
pub const MAX_CAPACITY: u32 = 1_000;
/// The largest parking zone radius.
pub const MAX_RADIUS: f32 = 1_000.0;
/// No coordinate is further from the origin than this on any axis.
pub const MAX_COORD: f32 = 100_000.0;

/// Exactly `N` finite coordinates, each within [`MAX_COORD`].
fn numbers<const N: usize>(value: &str, usage: &str) -> Result<[f32; N], String> {
    let words: Vec<&str> = value.split_whitespace().collect();
    if words.len() != N {
        return Err(usage.to_string());
    }
    let mut out = [0.0f32; N];
    for (slot, w) in out.iter_mut().zip(&words) {
        *slot = w
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| usage.to_string())?;
        if slot.abs() > MAX_COORD {
            return Err(format!("coordinates are -{MAX_COORD} to {MAX_COORD}"));
        }
    }
    Ok(out)
}

/// `MINX MINY MINZ MAXX MAXY MAXZ`, each minimum at most its maximum.
fn parse_bounds(value: &str) -> Result<Bounds, String> {
    let v: [f32; 6] = numbers(value, "bounds needs min x y z and max x y z")?;
    let b = Bounds {
        min: [v[0], v[1], v[2]],
        max: [v[3], v[4], v[5]],
    };
    if (0..3).any(|i| b.min[i] > b.max[i]) {
        return Err("bounds minimum is above the maximum".into());
    }
    Ok(b)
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
    let radius = radius
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| USAGE.to_string())?;
    if radius <= 0.0 || radius > MAX_RADIUS {
        return Err(format!(
            "zone radius must be above 0 and at most {MAX_RADIUS}"
        ));
    }
    let capacity = capacity
        .parse::<u32>()
        .ok()
        .filter(|c| (1..=MAX_CAPACITY).contains(c))
        .ok_or_else(|| format!("zone capacity must be 1 to {MAX_CAPACITY}"))?;
    Ok(ParkingZone {
        kind,
        centre: numbers(&format!("{x} {y} {z}"), USAGE)?,
        radius,
        capacity,
    })
}

/// `NAME COST`: a valid set name not used yet in the block, a whole price from 0 to
/// [`MAX_FURNISH_COST`], at most [`MAX_FURNISH_SETS`] sets.
fn parse_furnish(value: &str, have: &[FurnishSet]) -> Result<FurnishSet, String> {
    const USAGE: &str = "furnish needs a set name and a cost";
    let w: Vec<&str> = value.split_whitespace().collect();
    let [name, cost] = w.as_slice() else {
        return Err(USAGE.into());
    };
    if !valid_set_name(name) {
        return Err(format!(
            "furnish set name is 1 to {MAX_SET_NAME} letters, digits, _ - or ."
        ));
    }
    let cost = cost
        .parse::<i64>()
        .ok()
        .filter(|c| (0..=MAX_FURNISH_COST).contains(c))
        .ok_or_else(|| format!("furnish cost is 0 to {MAX_FURNISH_COST}"))?;
    if have.iter().any(|f| f.name == *name) {
        return Err(format!("furnish set {name} is listed twice"));
    }
    if have.len() >= MAX_FURNISH_SETS {
        return Err(format!("at most {MAX_FURNISH_SETS} furnish sets"));
    }
    Ok(FurnishSet {
        name: (*name).to_string(),
        cost,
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
                    if (1..=MAX_PRICE).contains(&v) {
                        Ok(v)
                    } else {
                        Err(format!("price must be 1 to {MAX_PRICE}"))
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
                    u32::try_from(v)
                        .ok()
                        .filter(|v| *v <= MAX_SLOTS)
                        .ok_or_else(|| format!("garage is 0 to {MAX_SLOTS}"))
                })?
            }
            "storage" => {
                self.storage = Some(num(value).and_then(|v| {
                    u32::try_from(v)
                        .ok()
                        .filter(|v| *v <= MAX_STORAGE_SLOTS)
                        .ok_or_else(|| format!("storage is 0 to {MAX_STORAGE_SLOTS}"))
                })?)
            }
            "safe" => {
                self.safe = Some(num(value).and_then(|v| {
                    if (0..=MAX_SAFE_LIMIT).contains(&v) {
                        Ok(v)
                    } else {
                        Err(format!("safe is 0 to {MAX_SAFE_LIMIT}"))
                    }
                })?)
            }
            "features" => {
                self.features = value
                    .split_whitespace()
                    .map(str::to_ascii_lowercase)
                    .collect()
            }
            "entrance" => self.entrance = Some(numbers(value, "entrance needs x y z")?),
            "interior" => self.interior = Some(value.to_string()).filter(|v| !v.is_empty()),
            "zone" => self.zones.push(parse_zone(value)?),
            "usable" => {
                self.usable = Usable::parse(value)
                    .ok_or_else(|| format!("usable is yes, no or unclear, not {value}"))?
            }
            "access" => {
                self.access = Access::parse(value)
                    .ok_or_else(|| format!("access is door or teleport, not {value}"))?
            }
            "door" => self.door = Some(numbers(value, "door needs x y z")?),
            "bounds" => self.bounds = Some(parse_bounds(value)?),
            "note" => self.note = Some(value.to_string()).filter(|v| !v.is_empty()),
            "rest" => {
                self.rest = Some(
                    value
                        .parse::<u8>()
                        .ok()
                        .filter(|v| *v <= 3)
                        .ok_or("rest is 0 to 3")?,
                )
            }
            "furnish" => self.furnish.push(parse_furnish(value, &self.furnish)?),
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
        let kind = self.kind.ok_or_else(|| need("type"))?;
        let district = self.district.ok_or_else(|| need("district"))?;
        let base_price = self.price.ok_or_else(|| need("price"))?;
        let tier = price_tier(base_price);
        Ok(Property {
            name: self.name.clone().unwrap_or_else(|| id.clone()),
            kind,
            district,
            base_price,
            condition: self.condition.unwrap_or(800),
            garage_slots: self.garage,
            storage_slots: self.storage.unwrap_or(STORAGE_BY_TIER[tier]),
            safe_limit: self.safe.unwrap_or(SAFE_BY_TIER[tier]),
            features: self.features,
            entrance: self.entrance.ok_or_else(|| need("entrance"))?,
            interior: self.interior,
            zones: self.zones,
            usable: self.usable,
            access: self.access,
            door: self.door,
            bounds: self.bounds,
            note: self.note,
            rest: self.rest,
            furnish: self.furnish,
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
usable yes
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
usable yes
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
usable yes
furnish set_modern 25000
furnish set_classic 40000
bounds -320.0 400.0 50.0 -280.0 440.0 70.0
note a made-up sample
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
usable yes
access teleport
door 14.0 27.0 3.0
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
usable yes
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
usable yes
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
            "{base}zone outdoor 1.5 2 3 8 2\nzone GARAGE -4 5 6.25 3.5 1\ninterior made_up_room\nusable yes\nend\n"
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

    const BASE: &str = "property p\ntype villa\ndistrict d\nprice 5\nentrance 1 2 3\n";

    fn one(extra: &str) -> Result<Property, Vec<String>> {
        let (c, notes) = parse(&format!("{BASE}{extra}end\n"));
        c.get("p").cloned().ok_or(notes)
    }

    #[test]
    fn the_visit_keys_are_read() {
        let p = one("interior made_up_room\nusable yes\naccess teleport\ndoor 4 5.5 -6\nbounds -1 -2 -3 1 2 3\nnote dusty # a comment\n")
            .unwrap();
        assert_eq!(
            (p.usable, p.access, p.door),
            (Usable::Yes, Access::Teleport, Some([4.0, 5.5, -6.0]))
        );
        assert_eq!(
            p.bounds,
            Some(Bounds {
                min: [-1.0, -2.0, -3.0],
                max: [1.0, 2.0, 3.0]
            })
        );
        assert_eq!(p.note.as_deref(), Some("dusty"));
        assert_eq!(p.outside(), [4.0, 5.5, -6.0], "the door spot");
        assert!(p.offered());
        let p = one("usable NO\naccess Door\n").unwrap();
        assert_eq!((p.usable, p.access), (Usable::No, Access::Door));
        assert_eq!(p.outside(), [1.0, 2.0, 3.0], "no spot: the entrance");
    }

    #[test]
    fn an_old_file_still_loads_and_its_houses_read_not_checked() {
        let p = one("interior some_room\nzone outdoor 1 2 3 4 1\n").unwrap();
        assert_eq!(
            (p.usable, p.access, p.door, p.bounds, p.note.as_deref()),
            (Usable::Unclear, Access::Door, None, None, None)
        );
        assert_eq!(p.availability(), Err(Unavailable::NotChecked));
        assert!(!p.offered());
    }

    #[test]
    fn offered_needs_usable_an_interior_and_a_way_out() {
        let why = |extra: &str| one(extra).unwrap().availability();
        assert_eq!(why("interior r\nusable yes\n"), Ok(()), "a real door");
        assert_eq!(
            why("interior r\nusable unclear\n"),
            Err(Unavailable::NotChecked)
        );
        assert_eq!(why("interior r\nusable no\n"), Err(Unavailable::NotUsable));
        assert_eq!(why("usable yes\n"), Err(Unavailable::NoInterior));
        assert_eq!(
            why("interior r\nusable yes\naccess teleport\n"),
            Err(Unavailable::NoDoorSpot)
        );
        assert_eq!(
            why("interior r\nusable yes\naccess teleport\ndoor 0 0 0\n"),
            Ok(())
        );
    }

    #[test]
    fn the_rest_level_follows_the_price_unless_set() {
        let (c, _) = parse(SAMPLE);
        let level = |id: &str| c.get(id).unwrap().rest_level();
        assert_eq!(
            [level("loft_01"), level("bungalow_03"), level("villa_07")],
            [1, 2, 3]
        );
        let at = |price: i64, extra: &str| {
            parse(&format!(
                "property p\ntype villa\ndistrict d\nprice {price}\nentrance 1 2 3\n{extra}end\n"
            ))
            .0
            .get("p")
            .map(Property::rest_level)
        };
        assert_eq!(at(REST_CHEAP_BELOW - 1, ""), Some(1));
        assert_eq!(at(REST_CHEAP_BELOW, ""), Some(2));
        assert_eq!(at(REST_MID_BELOW - 1, ""), Some(2));
        assert_eq!(at(REST_MID_BELOW, ""), Some(3));
        assert_eq!(at(9_000_000, "rest 0\n"), Some(0), "the key wins");
        assert_eq!(at(10, "rest 3\n"), Some(3));
        for bad in ["rest 4", "rest -1", "rest", "rest high"] {
            assert_eq!(at(10, &format!("{bad}\n")), None, "{bad}");
        }
    }

    #[test]
    fn storage_slots_and_the_safe_follow_the_price_unless_set() {
        let at = |price: i64, extra: &str| {
            parse(&format!(
                "property p\ntype villa\ndistrict d\nprice {price}\nentrance 1 2 3\n{extra}end\n"
            ))
            .0
            .get("p")
            .map(|p| (p.storage_slots, p.safe_limit))
        };
        assert_eq!(at(REST_CHEAP_BELOW - 1, ""), Some((4, 10_000)));
        assert_eq!(at(REST_CHEAP_BELOW, ""), Some((12, 100_000)));
        assert_eq!(at(REST_MID_BELOW, ""), Some((30, 1_000_000)));
        assert_eq!(at(10, "storage 0\nsafe 0\n"), Some((0, 0)), "0 is none");
        assert_eq!(
            at(10, "storage 200\nsafe 100000000\n"),
            Some((200, 100_000_000))
        );
        for bad in ["storage 201", "storage -1", "safe x", "safe 1.5", "storage"] {
            assert_eq!(at(10, &format!("{bad}\n")), None, "{bad}");
        }
    }

    #[test]
    fn huge_numbers_are_refused_with_their_line() {
        let max = i64::MAX;
        for bad in [
            format!("price {max}"),
            format!("price {}", MAX_PRICE + 1),
            format!("garage {}", MAX_SLOTS + 1),
            format!("storage {}", MAX_STORAGE_SLOTS + 1),
            format!("safe {}", MAX_SAFE_LIMIT + 1),
            "safe -1".to_string(),
            format!("zone outdoor 0 0 0 5 {}", MAX_CAPACITY + 1),
            "zone outdoor 0 0 0 1001 1".to_string(),
            "zone outdoor 0 0 1e30 5 1".to_string(),
            "entrance 100001 0 0".to_string(),
            "door 0 -100001 0".to_string(),
            "bounds 0 0 0 1 1 1e38".to_string(),
        ] {
            assert!(one(&format!("{bad}\n")).is_err(), "{bad}");
            let p = validate(&format!("{BASE}{bad}\nend\n"));
            assert!(p.iter().any(|x| x.line == 6), "{bad}: {p:?}");
        }
        let ok = format!(
            "price {MAX_PRICE}\ngarage {MAX_SLOTS}\nstorage {MAX_STORAGE_SLOTS}\nsafe {MAX_SAFE_LIMIT}\nzone garage 100000 -100000 0 1000 {MAX_CAPACITY}\n"
        );
        assert!(one(&ok).is_ok(), "the limits themselves are fine");
    }

    #[test]
    fn bad_visit_keys_drop_the_property() {
        for bad in [
            "usable maybe",
            "access window",
            "door 1 2",
            "door 1 2 nan",
            "door 1 2 3 4",
            "bounds 0 0 0 1 1",
            "bounds 0 0 0 1 1 inf",
            "bounds 2 0 0 1 1 1",
            "bounds 0 0 5 1 1 1",
            "entrance 1 2 NaN",
            "entrance inf 2 3",
        ] {
            assert!(one(&format!("{bad}\n")).is_err(), "{bad}");
        }
        assert!(one("bounds 0 0 0 0 0 0\n").is_ok(), "a flat box is allowed");
    }

    fn block(id: &str, extra: &str) -> String {
        format!("property {id}\ntype villa\ndistrict d\nprice 5\nentrance 1 2 3\n{extra}end\n")
    }

    fn lines(problems: &[Problem]) -> Vec<String> {
        problems.iter().map(Problem::to_string).collect()
    }

    #[test]
    fn the_sample_validates_cleanly() {
        assert_eq!(validate(SAMPLE), vec![]);
        let (c, _) = parse(SAMPLE);
        assert_eq!(c.offered_count(), 6);
    }

    #[test]
    fn the_sample_in_the_format_document_is_valid() {
        let doc = include_str!("../../docs/catalog-format.md");
        let sample = doc.split("## Sample").nth(1).expect("a sample section");
        let text = sample
            .split("```text\n")
            .nth(1)
            .and_then(|s| s.split("```").next())
            .expect("a text block");
        assert_eq!(lines(&validate(text)), Vec::<String>::new());
        let (c, _) = parse(text);
        assert_eq!((c.properties.len(), c.offered_count()), (3, 2));
    }

    #[test]
    fn validate_reports_parse_errors_with_their_lines() {
        let text = format!(
            "{}{}property no_price\ntype villa\ndistrict d\nentrance 0 0 0\nend\n{}stray 1\n",
            block("a", ""),
            block("a", ""),
            block("b", "door 1 nan 3\n"),
        );
        let p = validate(&text);
        let l = lines(&p);
        assert!(
            l.contains(&"line 7: property a is listed twice".to_string()),
            "{l:?}"
        );
        assert!(
            l.contains(&"line 13: property no_price has no price".to_string()),
            "{l:?}"
        );
        assert!(
            l.contains(&"line 23: door needs x y z".to_string()),
            "{l:?}"
        );
        assert!(l.iter().any(|x| x.starts_with("line 25: stray")), "{l:?}");
        assert_eq!(p.len(), 4, "{l:?}");
        assert!(p.windows(2).all(|w| w[0].line <= w[1].line), "sorted");
        assert_eq!(
            validate("property x\ntype villa\nbounds 5 0 0 1 1 1\nend\n")[0].to_string(),
            "line 3: bounds minimum is above the maximum"
        );
        assert_eq!(
            validate("property open\n")[0].to_string(),
            "line 1: property block without end"
        );
    }

    #[test]
    fn validate_reports_what_loads_but_cannot_work() {
        let text = format!(
            "{}{}",
            block("a", "usable yes\naccess teleport\ninterior r\n"),
            block("b", "usable yes\n"),
        );
        let l = lines(&validate(&text));
        assert_eq!(
            l,
            vec![
                "line 1: property a has access teleport but no door spot",
                "line 10: property b is usable but has no interior",
            ]
        );
        assert!(
            parse(&text).1.is_empty(),
            "loading itself does not complain"
        );
    }

    #[test]
    fn validate_reports_overlaps_between_properties_only() {
        let text = format!(
            "{}{}{}",
            block(
                "a",
                "zone outdoor 0 0 0 5 1\nzone garage 3 0 0 5 1\nbounds 0 0 0 10 10 10\n"
            ),
            block("b", "zone outdoor 9.9 0 0 5 1\nbounds 9 9 9 20 20 20\n"),
            block("c", "zone outdoor 30 0 0 5 1\nbounds 10 0 0 12 1 1\n"),
        );
        let l = lines(&validate(&text));
        assert_eq!(
            l,
            vec![
                "line 10: parking zones of a and b overlap (a car would count for both)",
                "line 10: bounds of a and b overlap",
            ],
            "zones inside one property may overlap; boxes that only touch do not count"
        );
    }

    #[test]
    fn validate_reports_two_properties_with_the_same_interior() {
        let text = format!(
            "{}{}{}",
            block("a", "interior room_one\n"),
            block("b", "interior room_two\n"),
            block("c", "interior room_one\n"),
        );
        assert_eq!(
            lines(&validate(&text)),
            vec!["line 15: properties a (line 1) and c (line 15) share the interior room_one"]
        );
    }

    #[test]
    fn property_at_finds_the_box_the_position_is_in() {
        let text = format!(
            "{}{}{}",
            block("a", "bounds 0 0 0 10 10 10\n"),
            block("b", "bounds 20 0 0 30 10 10\n"),
            block("c", ""),
        );
        let (c, _) = parse(&text);
        assert_eq!(c.property_at([5.0, 5.0, 5.0]), Some("a"));
        assert_eq!(c.property_at([10.0, 10.0, 10.0]), Some("a"), "edges count");
        assert_eq!(c.property_at([25.0, 0.0, 10.0]), Some("b"));
        assert_eq!(c.property_at([15.0, 5.0, 5.0]), None);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            assert_eq!(c.property_at([bad, 5.0, 5.0]), None);
        }
        assert_eq!(Catalog::default().property_at([0.0; 3]), None);
    }

    #[test]
    fn furnishing_sets_are_read_and_bad_ones_drop_the_block() {
        let (c, notes) = parse(SAMPLE);
        assert!(notes.is_empty(), "{notes:?}");
        let v = c.get("villa_07").unwrap();
        assert_eq!(
            v.furnish,
            vec![
                FurnishSet {
                    name: "set_modern".into(),
                    cost: 25_000
                },
                FurnishSet {
                    name: "set_classic".into(),
                    cost: 40_000
                }
            ]
        );
        assert!(c.get("loft_01").unwrap().furnish.is_empty());
        let block = |lines: &str| {
            format!("property p1\ntype villa\ndistrict d\nprice 1000\nentrance 1 2 3\n{lines}end\n")
        };
        let long = "a".repeat(MAX_SET_NAME);
        let ok = block(&format!(
            "furnish {long} 0\nfurnish a.b-c_9 {MAX_FURNISH_COST}\n"
        ));
        let (c, notes) = parse(&ok);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(c.get("p1").unwrap().furnish.len(), 2);
        let eight: String = (0..MAX_FURNISH_SETS)
            .map(|i| format!("furnish s{i} 1\n"))
            .collect();
        assert_eq!(parse(&block(&eight)).0.properties.len(), 1, "eight fit");
        for bad in [
            "furnish\n".to_string(),
            "furnish only_name\n".to_string(),
            "furnish a 1 2\n".to_string(),
            format!("furnish {}a 1\n", long),
            "furnish a/b 1\n".to_string(),
            "furnish a 1.5\n".to_string(),
            "furnish a -1\n".to_string(),
            "furnish a nan\n".to_string(),
            format!("furnish a {}\n", MAX_FURNISH_COST + 1),
            "furnish a 99999999999999999999\n".to_string(),
            "furnish a 1\nfurnish a 2\n".to_string(),
            format!("{eight}furnish one_more 1\n"),
        ] {
            let text = block(&bad);
            let (c, notes) = parse(&text);
            assert!(c.properties.is_empty() && !notes.is_empty(), "{bad}");
            assert!(!validate(&text).is_empty(), "the checker reports {bad}");
        }
        assert!(valid_set_name("x") && !valid_set_name("") && !valid_set_name("a b"));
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
