<p align="center"><img src="assets/banner.jpeg" alt="Vice City Estates: property and real estate mod" width="100%"></p>

# Vice City Estates

A real-estate mod for the single-player game: buy, move into, furnish, upgrade, rent out and sell properties, each with a gameplay use (save, skip time, garage, storage, fast travel, rest, visitors).
Status: **early development.** The game-independent logic of the first round (viewing, buying, renting, bills, eviction, events, save file, menu pages) is written and tested. The game side that carries it out (entering and leaving interiors, moving vehicles, paying) is still being found out with read-only probes; until it exists the mod does not change the game.

## What the first round does
- **Viewing.** Look at any property from the inside for free, as often as you like, and buy or rent from inside it.
- **Buy or rent.** Buying can be financed with a loan. Renting costs a monthly rent that includes the running costs, plus a deposit of two months that is refunded minus any arrears.
- **Patient eviction.** Three missed months are tolerated, the fourth loses the home. An owner is not wiped out: the property is sold at market value and the rest after loan and fees is paid out. A renter loses the deposit that covers the arrears.
- **Parking.** Each property has parking zones (outdoor and garage). Cars stay where they are; the mod counts the registered vehicles per zone and warns when a zone is full.
- **Events.** Burglary (cash and damage, reduced by alarm and insurance), weather damage (season and coast) and neighbour complaints. Raids and gang attacks exist but are off by default.
- **Save file.** A small versioned text file next to the game save; a newer file is never overwritten and a broken one is moved aside.
- **Catalog and checker** (round 2). Only houses checked as usable on a supervised visit are offered; the rest say why not. `cargo run --example catalog_check -- FILE` checks a catalog; the format is in [`docs/catalog-format.md`](docs/catalog-format.md).
- **Rest and wait** (round 2). At a home you own or rent: until morning, noon, evening or night, or 1, 3 or 6 hours (12 at most), with a recovery effect that grows with the house. Bills of a month end it crosses are charged once, as usual.

- **Storage** (round 2). Every home you own or rent has a stash for items (slots by price, 999 per slot) and a safe for cash. Goods of a home you lose or give up are kept in custody until you claim them at any of your homes. Burglars only take the cash you carry. Limit: loading an older game save after storing something can leave stash and pockets out of step; the mod warns only when the game did not confirm saving.
- **Fast travel** (round 2). From outside, travel to the door spot of any other home you own or rent; a fare and a cooldown on the game clock can be set in the options (both off by default).
- **Upgrades and furnishing** (round 2). At a home: alarm, security, comfort, storage and parking upgrades in levels (renters only the first alarm and comfort level, lost with the lease), and furnishing sets named in the catalog that you buy and switch on and off. Never refunded.
- **Value and selling** (round 2). A home is worth its market price plus half of what its upgrades cost. Sell standing at it, after a page that shows price, loan, agent's fee and what you get. Optional buyer offers twice a game year (off by default).

Later rounds: save, phone app.

Design and plan: [`docs/superpowers/specs/2026-12-10-first-round-design.md`](docs/superpowers/specs/2026-12-10-first-round-design.md), [`docs/superpowers/plans/2026-12-10-first-round-logic.md`](docs/superpowers/plans/2026-12-10-first-round-logic.md). The long-term design document is in [`docs/Designdokument-de.md`](docs/Designdokument-de.md) (German).

## How it runs
The mod is a self-contained Rust DLL (no dependencies) for the `mods\` folder. It is loaded by the community larp mod loader (`xinput1_4.dll` proxy by Koscheiles, used unchanged). Everything the mod needs from the game is found at run time by byte patterns and hashes; the values that identify the game build live in a private settings file that is not part of this repository.

The code is split in two:
- `src/core/`: pure logic (state, economy, events, parking, menu, save file) behind a `Host` trait. It has no game access and is tested with a fake host.
- the rest of `src/`: probes and the game-side host that will implement `Host` (script command calls, memory reads, a read-only query channel used for investigation).

## Game connection
Status: **written and unit-tested against fakes, not yet tried in the game.** `src/estates/` holds the real host for the rules (script commands, memory reads, the cash wallet, the interior pool, the vehicle list), a mover that puts the player into and out of interiors over several frames, and the driver that runs the menu and the rules from the frame hook behind a panic guard. It is off unless the private settings file says `estates_enabled = on`; without a catalog file it stays idle. Features the private file does not configure, or that are not proven in the game (moving parked cars, rest effects, item storage), are refused and named in the log. The menu keys count only while the game's window is in front; a move that lands wrong puts the player back, and a trip's fare is saved as owed back until the trip is done. Design: [`docs/superpowers/specs/2026-12-11-game-connection-design.md`](docs/superpowers/specs/2026-12-11-game-connection-design.md).

## Build and test
```
cargo test
cargo build --release   # target/release/estates.dll
```
Tests never start the game.

## Ground rules
- No game files, assets, offsets or data tables in this repository. Everything the mod needs from the game is found at run time.
- Only original code, original data files and original text.
- The mod must work with the unmodified loader on stock larp. It may use extra help from our port's own mod API when that is present, but never requires it.

## Milestones (from the design document)
1. Prototype: buy one property, save there, skip time
2. Vertical slice: five properties, garage, storage, fast travel, menu
3. Economy: running costs, financing, value changes, selling
4. Furnishing: renovation and props inside existing interiors
5. Events: burglary, raid, rivals, storms (separate modules)
6. Polish: more properties, texts, balancing, options

## License
Not chosen yet (all rights reserved until then).
