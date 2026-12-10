# First Round Logic Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add the first-round rules to the pure logic in `src/core`: viewing, buying or renting, parking zones, three months of grace then eviction with forced-sale payout, and the three mild events. Everything is tested against `FakeHost`; no game access.

**Architecture:** `State` keeps the money rules in the existing two-step form (prepare, charge, commit). Leases are a second list next to `owned`. The controller drives them through new `Host` methods (the contract with the later game part). Parking is a small pure module.

**Tech Stack:** Rust 2021, std only (no new dependencies), `cargo test`, `cargo fmt`, `cargo clippy`.

**Spec:** `docs/superpowers/specs/2026-12-10-first-round-design.md`

## Global Constraints

- No game numbers, offsets, hashes or real place data anywhere in the repository; sample places in tests and `catalog::SAMPLE` are made up.
- Money in whole dollars (`i64`). Every money change: `prepare_*` checks, the host charges or credits, then `commit_*` records (existing rule).
- Grace: **3 months** of arrears are tolerated (`GRACE_MONTHS = 3`); the **4th missed month** evicts. Applies to renters and owners.
- Owner eviction pays out: `sale_value` minus loan payoff minus `broker_fee`, never below 0, credited to the player.
- Rent: monthly rent = **30 per 10 000** of the current purchase price (so 0.30 percent), utilities included; deposit = **2 months** of rent; the deposit is refunded when the lease ends minus open arrears.
- Events default: burglary, weather, complaint **on**; raid and gang **off**. Raid and gang code stays.
- Save file: `VERSION` goes 1 to 2; a version 1 file must still load; a file from a newer version stays untouched (existing behaviour).
- Existing behaviour that stays: landlord income from an NPC tenant (renamed only), upgrades, sale, loans, skip, options file.
- All text and comments English; both `Lang::En` and `Lang::De` strings for every new message (`text.rs` already has both).
- `cargo fmt`, `cargo clippy --all-targets` (no new warnings in files you touch) and the full `cargo test` pass at the end of every task.

## Review Focus

- The clock goes backwards or jumps 24+ months in one tick: no double billing, at most one eviction per property, no panic.
- A property id in the save file that is no longer in the catalog (owned, leased or viewing): kept, never crashes, viewing is cleared.
- A host that refuses the deposit, the payout credit or a vehicle move: no state change on a refused charge; refused move falls back to a message with the car's place.
- Tracked vehicles with NaN, infinite or huge coordinates, or two zones that overlap: never panic, a car counts once per zone it lies in, NaN counts nowhere.
- Viewing while the property is bought, rented or evicted meanwhile, and a crash while viewing: after load the player is put back at the door and the flag is cleared.

---

## File structure

- `src/core/economy.rs`: add rent, deposit, grace and payout arithmetic.
- `src/core/catalog.rs`: add `ParkingZone` and the `zone` line.
- `src/core/parking.rs` (new): count tracked vehicles per zone.
- `src/core/state.rs`: rename tenant fields, add `Lease`, `Viewing`, new refusals and settle results.
- `src/core/events.rs`, `src/core/options.rs`: the three events, burglary rules, defaults.
- `src/core/persist.rs`: version 2 lines.
- `src/core/text.rs`, `src/core/controller.rs`, `src/core/menu.rs`: messages, host contract, flows, pages.
- `src/core/mod.rs`: `pub mod parking;`.

### Task 1: Rename the landlord feature

**Files:** Modify `src/core/state.rs`, `src/core/controller.rs`, `src/core/menu.rs`, `src/core/persist.rs`, tests in the same files.

**Interfaces:**
- Produces: `Owned.tenant_rent: i64` (was `rent`), `BillKind::TenantIncome` (was `Rent`). Save-file text is unchanged (the field keeps its column).

- [ ] **Step 1:** Rename the field and the variant everywhere (`rent` in `Owned`, `BillKind::Rent`, `Settled` stays). Keep `let_to_tenant` and `end_tenancy` names.
- [ ] **Step 2:** Run `cargo test`. Expected: all existing tests pass unchanged apart from the rename.
- [ ] **Step 3:** Commit `Core: rename tenant income so rent only means what the player pays`.

### Task 2: Economy arithmetic

**Files:** Modify `src/core/economy.rs` (tests inline).

**Interfaces:**
- Produces: `pub const GRACE_MONTHS: u32 = 3;` (replaces `FORECLOSURE_AFTER`, remove it), `pub fn monthly_rent(price: i64, level: Level) -> i64`, `pub fn deposit(rent: i64) -> i64`, `pub fn eviction_payout(value: i64, debt: i64) -> i64`.

- [ ] **Step 1: Tests**
  - `monthly_rent(350_000, Level::Normal) == 1_050` and scales with `level.percent()` like `running_costs` does.
  - `deposit(1_050) == 2_100`.
  - `eviction_payout(1_000_000, 200_000) == 1_000_000 - 200_000 - broker_fee(1_000_000)`; `eviction_payout(100_000, 500_000) == 0`.
- [ ] **Step 2:** Run them, expect compile failure, then implement; `eviction_payout` uses existing `broker_fee`.
- [ ] **Step 3:** Run `cargo test`; Commit `Core: rent, deposit, grace and eviction payout arithmetic`.

### Task 3: Parking zones in the catalog

**Files:** Modify `src/core/catalog.rs`; add a zone to `SAMPLE`'s `bungalow_03` and `villa_07` (made-up numbers); test inline.

**Interfaces:**
- Produces:
  - `pub enum ZoneKind { Outdoor, Garage }`
  - `pub struct ParkingZone { pub kind: ZoneKind, pub centre: [f32; 3], pub radius: f32, pub capacity: u32 }`
  - `Property.zones: Vec<ParkingZone>`
  - catalog line: `zone outdoor|garage X Y Z RADIUS CAPACITY` (several allowed per block).
  - `Property::offered(&self) -> bool` is `interior.is_some()`.

- [ ] **Step 1: Tests**
  - A block with two `zone` lines parses to two zones with the given kinds, centres, radius, capacity.
  - Bad lines (`zone sky 0 0 0 5 1`, negative radius, zero capacity, missing numbers) give a note and drop the whole property like other bad lines do.
  - A catalog without `zone` lines still parses (empty vec).
- [ ] **Step 2:** Implement in `Draft::set` and `Draft::finish`; run tests; Commit `Core: parking zones in the catalog`.

### Task 4: The parking counter

**Files:** Create `src/core/parking.rs`; modify `src/core/mod.rs`.

**Interfaces:**
- Consumes: `ParkingZone`, `Property`.
- Produces:
  - `pub struct Tracked { pub key: u32, pub pos: [f32; 3] }` (the game part converts its own type)
  - `pub struct ZoneCount { pub kind: ZoneKind, pub parked: Vec<u32>, pub capacity: u32 }`
  - `pub fn count(property: &Property, vehicles: &[Tracked]) -> Vec<ZoneCount>` (same order as `property.zones`)
  - `pub fn over_capacity(counts: &[ZoneCount]) -> bool`

- [ ] **Step 1: Tests**
  - A car 4.9 m from the centre of a 5 m zone counts, 5.1 m does not (3D distance).
  - Two overlapping zones both list the car.
  - NaN, infinite and `f32::MAX` positions are in no zone and do not panic.
  - `over_capacity` is true only when `parked.len() > capacity` in some zone; an empty vehicle list gives all zeros.
- [ ] **Step 2:** Implement, run, Commit `Core: count parked vehicles per zone`.

### Task 5: Leases, viewing, eviction in `State`

**Files:** Modify `src/core/state.rs`.

**Interfaces:**
- Consumes: Task 1 names, Task 2 functions, Task 3 `Property::offered`.
- Produces:
  - `pub struct Lease { pub id: String, pub since_month: i64, pub rent: i64, pub deposit: i64, pub arrears: u32 }`
  - `pub struct Viewing { pub id: String, pub door: [f32; 3] }`
  - `State.leases: Vec<Lease>`, `State.viewing: Option<Viewing>`, `State::lease(&self, id) -> Option<&Lease>`
  - `pub struct Rental { pub id: String, pub rent: i64, pub deposit: i64 }`
  - `State::prepare_rent(&self, catalog, options, id, progress_percent: u32, available: i64) -> Result<Rental, Refusal>` (charge is `deposit + rent`? no: the charge is the **deposit only**; the first rent comes with the next monthly bill)
  - `State::commit_rent(&mut self, r: Rental, month: i64)`
  - `pub struct LeaseEnd { pub id: String, pub refund: i64 }`
  - `State::prepare_end_lease(&self, id) -> Result<LeaseEnd, Refusal>` (refund = deposit minus rent times arrears, floor 0), `State::commit_end_lease(&mut self, e: &LeaseEnd)`
  - New `Refusal` variants: `AlreadyRented`, `NotRented`, `NoInterior`.
  - `BillKind::Lease` (a rent charge; `advance` emits one per lease each month, amount `lease.rent`).
  - `Settled` gains `Evicted { id: String }` (lease ended by arrears; the deposit is kept) and `ForcedSale { id: String, payout: i64 }`; `Settled::Foreclosed` is removed. `Settled::Missed(n)` is returned for the 1st to 3rd miss, eviction on the 4th (`arrears > GRACE_MONTHS`).
  - `State::prepare_buy` and `prepare_rent` return `Refusal::NoInterior` when `!property.offered()`, `AlreadyOwned`/`AlreadyRented` if the player holds the property in either way.

- [ ] **Step 1: Tests (replace the old foreclosure-after-three test)**
  - Rent at `loft_01` (every sample property in `catalog::SAMPLE` gets a made-up `interior` line in Task 3, so the existing buy tests keep working): deposit charged equals `deposit(monthly_rent(...))`; a second rent or a buy of the same id is refused.
  - Three missed lease bills give `Missed(1..=3)`, the fourth gives `Evicted`; a paid bill resets `arrears` to 0 first.
  - Owner: three misses give `Missed`, the fourth gives `ForcedSale` with `payout == economy::eviction_payout(sale_value, loan payoff)` and removes the property; with a loan larger than the value the payout is 0.
  - `prepare_end_lease` refund = deposit minus open arrears times rent, never negative; `commit_end_lease` removes the lease.
  - `advance` with a 30 month jump bills at most `MAX_CATCH_UP` months and never evicts a property twice.
- [ ] **Step 2:** Run, expect failures; implement; run `cargo test`; Commit `Core: leases, viewing state, grace and forced sale`.

### Task 6: Events

**Files:** Modify `src/core/events.rs`, `src/core/options.rs`.

**Interfaces:**
- Produces:
  - `Event::Burglary { id: String, severity: u32, loss: i64 }` (`loss` is cash taken; with `insured` the loss is halved; damage is a condition loss of `50 * severity`)
  - `Event::property()`, `cost()` and `apply()` updated; `cost(Burglary) == loss`.
  - `roll_month` also rolls leases: a **renter** can suffer `Burglary` (loss from the renter's side: `monthly_rent * severity`, no condition change) and `Complaint` (fine), never `WeatherDamage`. Owners as before. Chance of burglary: `(30).saturating_sub(security * 8).max(2)` per mille; the storage term is dropped.
  - `EventSwitches::default_set()`: burglary, weather, complaint on; raid and gang off; `Options::default()` uses it. The options file still can switch each one.

- [ ] **Step 1: Tests**
  - Same seed and month give the same events (existing determinism test keeps passing).
  - A renter never gets `WeatherDamage`; an insured owner's `loss` is half the uninsured one for the same roll.
  - `Options::default().events` has raid and gang off; `events = all` in the options file turns them on.
- [ ] **Step 2:** Implement, run, Commit `Core: three mild events, cash burglary, renters, new defaults`.

### Task 7: Save file version 2

**Files:** Modify `src/core/persist.rs`.

**Interfaces:** `VERSION = 2`; new lines `lease ID SINCE RENT DEPOSIT ARREARS` and `viewing ID X Y Z` (written only when present).

- [ ] **Step 1: Tests**
  - Round trip of a state with an owned property, a lease and a viewing.
  - A version 1 file (from a string literal in the test, with an `owned` line and no new lines) loads with empty leases and no viewing.
  - A version 3 file is `Loaded::Newer` (file untouched; existing test pattern).
  - A malformed `lease` or `viewing` line is a `LoadError`, not a panic.
- [ ] **Step 2:** Implement, run, Commit `Core: save file version 2 with leases and viewing`.

### Task 8: Host contract, controller flows and messages

**Files:** Modify `src/core/controller.rs`, `src/core/text.rs`; extend `FakeHost`.

**Interfaces:**
- Produces on `Host`:
  - `fn enter_interior(&mut self, interior: &str) -> bool`
  - `fn leave_interior(&mut self, door: [f32; 3]) -> bool`
  - `fn player_in_interior(&mut self, interior: &str) -> bool`
  - `fn tracked_vehicles(&mut self) -> Vec<parking::Tracked>`
  - `fn move_vehicle(&mut self, key: u32, to: [f32; 3]) -> bool`
- Produces on `Controller`:
  - `view(&mut self, host, id) -> Result<(), Refusal>`: needs `offered()`, the player at the entrance (`property_here`), host `enter_interior` true; stores `Viewing { id, door: player position }`; saves state.
  - `leave_view(&mut self, host)`: `leave_interior(door)`, clears viewing, saves.
  - `rent(&mut self, host, id) -> Result<(), Refusal>`: same shape as `buy` (prepare, charge deposit, commit, `after_money_change`); also clears a matching viewing without moving the player.
  - `buy` clears a matching viewing the same way.
  - `end_lease(&mut self, host, id) -> Result<(), Refusal>`: prepare, credit the refund, commit.
  - `restore_after_load(&mut self, host)`: if `state.viewing` is set, `leave_interior(door)` and clear it; if the property is no longer in the catalog it still clears it. Called from `Controller::start`'s caller path; document it.
  - `tick`: `BillKind::Lease` is charged; `Settled::Missed(n)` says `Msg::MissedPayment` (and for a lease `Msg::LeaseMissed`); `Settled::Evicted` and `Settled::ForcedSale` run `evict(host, id, payout)`.
  - `evict`: if `player_in_interior(interior)` then `leave_interior(entrance)`; for every vehicle `parking::count` puts in any zone of that property, `move_vehicle(key, entrance)`; any `false` gives `Msg::CarsLeftBehind { name, count }`; credit `payout` if > 0 (`Msg::ForcedSale { name, payout }`) or `Msg::Evicted { name }` for a lease.
- New `Msg` variants (both languages): `Viewing { name }`, `ViewingEnded { name }`, `Rented { name, rent, deposit }`, `LeaseEnded { name, refund }`, `LeaseMissed { name, in_a_row: u32 }`, `Evicted { name }`, `ForcedSale { name, payout: i64 }`, `CarsLeftBehind { name, count: u32 }`. `Foreclosed` is replaced by `ForcedSale`.
- `FakeHost` gets: `interior: Option<String>`, `vehicles: Vec<Tracked>`, `refuse_enter: bool`, `refuse_move: bool`, and the five methods recording what happened.

- [ ] **Step 1: Tests (FakeHost)**
  - view then leave puts the player back at the stored door and changes no money.
  - view away from the entrance, for a property without interior, or when `refuse_enter` is set: refusal, no viewing stored.
  - rent charges exactly the deposit; a refused charge leaves state untouched (`Msg::ChargeFailed`).
  - three missed months produce `LeaseMissed` messages, the fourth evicts; a car in a zone is moved to the entrance; with `refuse_move` the message `CarsLeftBehind` appears and nothing else changes.
  - owner eviction credits the payout and removes the property.
  - `restore_after_load` with a stored viewing moves the player to the door and clears it, also for an id missing from the catalog.
  - A 30 month clock jump evicts once.
- [ ] **Step 2:** Implement; run `cargo test`; Commit `Core: viewing, renting, eviction with forced sale in the controller`.

### Task 9: Menu pages

**Files:** Modify `src/core/menu.rs`.

**Interfaces:**
- `Page::Viewing(String)` (shown while `state.viewing` matches): lines `Buy (cash)`, `Buy (loan)`, `Rent`, `Leave`.
- `Page::Listing(id)` gains `View` and `Rent` lines above the buy lines; for a property that is not `offered()` the lines show `Not available`.
- `Page::Owned` lists owned and leased properties (leased with the suffix `(rented)`); `Page::OwnedDetail(id)` for a lease shows rent, deposit and `End lease`; owner-only actions (sell, upgrade, tenant) are hidden for leases.
- `Next` gains `View(String)`, `LeaveView`, `Rent(String)`, `EndLease(String)`.

- [ ] **Step 1: Tests (the existing menu test style)**: the listing offers `View` and `Rent`; selecting `View` calls the controller and opens `Page::Viewing`; `Leave` returns to the listing; `Rent` from inside the house rents and closes the viewing; a leased detail page has `End lease` and no `Sell`.
- [ ] **Step 2:** Implement; run `cargo test`, `cargo clippy --all-targets`, `cargo fmt --check`; Commit `Core: menu pages for viewing and renting`.

### Task 10: Whole-flow test and docs

**Files:** Create `tests/first_round_flow.rs` only if the core types are reachable from an integration test; otherwise add the test to `controller.rs` tests. Update `README.md` status line to mention the first-round rules.

- [ ] **Step 1: Test** one scripted month sequence on `FakeHost`: view, rent, drive a car into the outdoor zone, miss three months with a warning each, evict in the fourth, car moved to the entrance, deposit kept, state saved and reloaded identical.
- [ ] **Step 2:** Run the full suite (`cargo test`), `cargo clippy --all-targets`, `cargo fmt --check`; Commit `Core: first round flow test`.
