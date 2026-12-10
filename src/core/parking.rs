//! Which of the player's tracked vehicles stand in a property's parking zones.
//!
//! The game side reads the positions (a snapshot that can be up to a minute old) and converts
//! them to [`Tracked`]; this module only counts. Capacity is never enforced: a full zone is a
//! warning in the menu, never a removed car.

use super::catalog::{ParkingZone, Property, ZoneKind};

/// A vehicle the game tracks for the player: its key and where it stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracked {
    pub key: u32,
    pub pos: [f32; 3],
}

/// The vehicles parked in one zone, in the order of `Property::zones`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneCount {
    pub kind: ZoneKind,
    pub parked: Vec<u32>,
    pub capacity: u32,
}

/// True when `pos` lies inside the zone (3D distance). Positions that are not finite are in no
/// zone; huge ones are computed in `f64` so they cannot overflow into a false hit.
pub fn inside(zone: &ParkingZone, pos: [f32; 3]) -> bool {
    if !pos.iter().all(|v| v.is_finite()) {
        return false;
    }
    let d2: f64 = (0..3)
        .map(|i| (f64::from(pos[i]) - f64::from(zone.centre[i])).powi(2))
        .sum();
    let r = f64::from(zone.radius);
    d2 <= r * r
}

/// Counts the vehicles per zone. A car inside two overlapping zones is listed in both.
pub fn count(property: &Property, vehicles: &[Tracked]) -> Vec<ZoneCount> {
    property
        .zones
        .iter()
        .map(|z| ZoneCount {
            kind: z.kind,
            parked: vehicles
                .iter()
                .filter(|v| inside(z, v.pos))
                .map(|v| v.key)
                .collect(),
            capacity: z.capacity,
        })
        .collect()
}

pub fn over_capacity(counts: &[ZoneCount]) -> bool {
    counts.iter().any(|c| c.parked.len() > c.capacity as usize)
}

/// The keys of all vehicles in any zone of the property, each once.
pub fn parked_keys(property: &Property, vehicles: &[Tracked]) -> Vec<u32> {
    let mut keys: Vec<u32> = vehicles
        .iter()
        .filter(|v| property.zones.iter().any(|z| inside(z, v.pos)))
        .map(|v| v.key)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::catalog;

    fn property(zones: Vec<ParkingZone>) -> Property {
        let (c, _) = catalog::parse(catalog::SAMPLE);
        let mut p = c.get("loft_01").unwrap().clone();
        p.zones = zones;
        p
    }

    fn zone(kind: ZoneKind, centre: [f32; 3], radius: f32, capacity: u32) -> ParkingZone {
        ParkingZone {
            kind,
            centre,
            radius,
            capacity,
        }
    }

    fn car(key: u32, pos: [f32; 3]) -> Tracked {
        Tracked { key, pos }
    }

    #[test]
    fn the_radius_is_a_3d_distance() {
        let p = property(vec![zone(ZoneKind::Outdoor, [10.0, 10.0, 10.0], 5.0, 2)]);
        let counts = count(
            &p,
            &[
                car(1, [14.9, 10.0, 10.0]),
                car(2, [15.1, 10.0, 10.0]),
                car(3, [10.0, 10.0, 14.9]),
                car(4, [10.0, 10.0, 15.1]),
                car(5, [13.0, 13.0, 13.0]),
            ],
        );
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].parked, vec![1, 3]);
        assert_eq!((counts[0].kind, counts[0].capacity), (ZoneKind::Outdoor, 2));
    }

    #[test]
    fn overlapping_zones_both_list_the_car() {
        let p = property(vec![
            zone(ZoneKind::Outdoor, [0.0, 0.0, 0.0], 5.0, 1),
            zone(ZoneKind::Garage, [3.0, 0.0, 0.0], 5.0, 1),
        ]);
        let counts = count(&p, &[car(7, [1.5, 0.0, 0.0])]);
        assert_eq!(counts[0].parked, vec![7]);
        assert_eq!(counts[1].parked, vec![7]);
        assert_eq!(counts[1].kind, ZoneKind::Garage);
        assert_eq!(parked_keys(&p, &[car(7, [1.5, 0.0, 0.0])]), vec![7], "once");
    }

    #[test]
    fn broken_positions_are_nowhere_and_do_not_panic() {
        let p = property(vec![
            zone(ZoneKind::Outdoor, [0.0, 0.0, 0.0], 5.0, 1),
            zone(ZoneKind::Garage, [f32::MAX, f32::MAX, f32::MAX], 5.0, 1),
        ]);
        let cars = [
            car(1, [f32::NAN, 0.0, 0.0]),
            car(2, [f32::INFINITY, 0.0, 0.0]),
            car(3, [f32::NEG_INFINITY, f32::NAN, 0.0]),
            car(4, [f32::MAX, f32::MAX, f32::MAX]),
            car(5, [f32::MIN, f32::MIN, f32::MIN]),
        ];
        let counts = count(&p, &cars);
        assert!(counts[0].parked.is_empty());
        assert_eq!(counts[1].parked, vec![4], "a huge but finite spot is exact");
        assert!(!counts.iter().any(|c| c.parked.contains(&1)));
    }

    #[test]
    fn over_capacity_only_when_a_zone_holds_too_many() {
        let p = property(vec![
            zone(ZoneKind::Outdoor, [0.0, 0.0, 0.0], 5.0, 1),
            zone(ZoneKind::Garage, [100.0, 0.0, 0.0], 5.0, 2),
        ]);
        let empty = count(&p, &[]);
        assert!(empty.iter().all(|c| c.parked.is_empty()));
        assert!(!over_capacity(&empty));
        let full = count(&p, &[car(1, [0.0; 3]), car(2, [100.0, 0.0, 0.0])]);
        assert!(!over_capacity(&full), "at capacity is fine");
        let over = count(&p, &[car(1, [0.0; 3]), car(2, [1.0, 0.0, 0.0])]);
        assert!(over_capacity(&over));
        assert!(count(&property(vec![]), &[car(1, [0.0; 3])]).is_empty());
    }
}
