# Vice City Estates: round 2, batch 1 (catalog format, checker, rest)

Status: built by an agent while the owner was away (2026-12-10/11); every choice marked "agent's call" is reversible and waits for the owner's review. No game data, offsets, interior names, hashes or real coordinates belong in this file (public repository).

## What was built

### Task A: catalog format and checker

- New catalog keys (all optional, old files still load): `usable yes|no|unclear`, `access door|teleport`, `door X Y Z` (safe outdoor spot), `bounds MINX MINY MINZ MAXX MAXY MAXZ`, `note TEXT`. The existing `interior` key is reused as the interior name key.
- `Property::availability()` gives the reason a house is not offered (`Unavailable::NotChecked`, `NotUsable`, `NoInterior`, `NoDoorSpot`); `offered()` is "usable yes AND interior AND (access door OR a door spot)". The listing reads "Not available (not checked yet | not usable | no interior | no spot outside)". `Refusal` gained `NotChecked`, `NotUsable`, `NoDoorSpot` (with English and German texts); `NoInterior` is kept.
- `catalog::validate(text) -> Vec<Problem>` (line, text; sorted by line): every line the loader skips (parse errors, unknown keys, non-finite numbers, bounds with a minimum above the maximum, missing price/type/district/entrance, duplicate ids, blocks without `end`), plus `access teleport` without a door spot, `usable yes` without an interior, parking zones of two different properties that overlap, and interior bounds of two properties that overlap.
- `Catalog::property_at(pos)`: the first property whose bounds contain the position (inclusive; NaN is nowhere). `Catalog::offered_count()`.
- `examples/catalog_check.rs`: prints the problems and exits 1, or `ok N properties, M offered` and exits 0 (2 for a usage or read error). It includes `src/core/catalog.rs` by `#[path]`, so `src/lib.rs` stays untouched.
- `docs/catalog-format.md`: the format for the owner with a made-up sample; a unit test keeps that sample valid.
- An eviction puts a player who is inside at the door spot when there is one (`Property::outside()`), else at the entrance as before.

### Task B: rest and wait

- `src/core/rest.rs`: `RestTarget::Until(hour)` / `Hours(n)`, `PRESETS` (06:00, 12:00, 18:00, 22:00, 1 h, 3 h, 6 h), `RestRefusal`, `hours()`.
- New `Host` methods: `skip_time(hours_forward) -> bool`, `calm(&self) -> bool`, `apply_rest(level) -> bool`. The existing methods are unchanged.
- `Controller::rest(host, target)`: refused when switched off, while a viewing is open, away from a held home, when not calm, for a bad or too long target, or when the game refuses the skip (state, clock and money unchanged, a message says so). After the skip it applies the rest level, announces it, then runs the normal `tick`, so a month end crossed by the rest is billed exactly once by the existing billing (tested, also that a later tick bills nothing more). Resting in arrears is allowed; the month it crosses can evict (tested).
- `Controller::home_here(host)`: a held (owned or leased) property the player is at: within the entrance radius of its entrance or door spot, inside its bounds, or inside its interior as the host reports.
- Rest level: catalog key `rest 0..3`, else by base price. A failed `apply_rest` still keeps the skipped time and says the rest had no effect.
- Options: `time_skip_enabled` (on), `rest_max_hours` (12, range 1 to 12; the first name `max_skip_hours` is still read), `rest_effect_enabled` (on).
- Menu: "Rest" on the main page (only with a held home and resting on), page `Page::Rest` with the seven presets in both languages.
- Nothing new is saved; the save file version is unchanged.

## Defaults and choices

- Agent's call: `usable` missing means `unclear`, so the properties of an old catalog file are **not offered** until they are marked `usable yes` (the task's offering rule applied strictly). The sample catalog marks all six made-up houses `usable yes`.
- Agent's call: the availability reason is checked in the order usable, interior, door spot.
- Agent's call: `interior` stays any non-empty word; it is not checked to be hex (the sample uses readable made-up names).
- Agent's call: a problem is anything `validate` returns; there is no warning level, so the checker exits 1 on any of them.
- Agent's call: zones of one property may overlap (as in round 1); only zones of two different properties count. Zones overlap when the centres are closer than the sum of the radii. Boxes that only touch are not an overlap.
- Agent's call: entrance numbers must now be finite too (before, `nan` was accepted); such a block was unusable anyway.
- Agent's call: the clock moves in whole hours counted from the current hour, so "until 06:00" at 22:30 lands at 06:30.
- Agent's call: a rest longer than the limit is refused, not shortened ("until morning" at 15:00 is 15 hours and is refused with "longer than 12 hours").
- Agent's call: `rest_max_hours` (first called `max_skip_hours`, still read as an alias) is a new option next to the older `skip_max_hours` (1 to 24) of the existing "Sleep until" action, which stays unchanged. The rest cap of 12 hours (`MAX_REST_HOURS`) holds even if the option struct is set higher by hand.
- Agent's call: rest level price tiers: below $500,000 is 1, below $3,000,000 is 2, from $3,000,000 is 3, from the catalog base price (not the market price, so the level does not drift).
- Agent's call: a viewing refuses the rest completely (the player holds nothing there).
- Agent's call: resting does not ask the game to save (the existing "save" action does that); the mod's own state is saved by the tick when bills ran.
- Agent's call: `calm` is a new host method as asked, next to the existing `is_calm` used by "Sleep until"; the game side can implement one with the other.

## Open points

- Two time-skip paths now exist: the older "Sleep until 08:00" (owned only, cooldown, partial skips, autosave) and the new Rest page. The owner should decide whether "Sleep until" goes away.
- `view()` still puts the player inside through `enter_interior` for both access kinds; for `access door` houses the game side may instead let the player walk in and use `property_at`. To be decided with the game part.
- Leaving a viewing still uses the spot where the player stood, not the catalog door spot.
- What `apply_rest` does in the game (health, armour, anything else) is up to the game part; level 1 to 3 is only a scale.
- The checker does not yet warn about `usable yes` + `access door` without `bounds` (the host then cannot tell where the player stands); add it if the owner wants it.
- Flaky test outside `src/core`: `tracking::tests::the_thread_local_blocks_of_this_process_are_found` sometimes panics and aborts the lib test binary (exit 0xc0000409), also before this batch; the next runs pass (276 lib tests, 7 integration tests). Not investigated here.
