# Development notes

Status: the game-independent logic is complete and tested; the game connection is written and unit-tested and has been exercised in supervised read-only and small write probes (time skip, wallet charge and credit, teleport). Features that depend on game behaviour that is not yet proven (moving parked cars, item storage, rest effects) are refused and named in the log until they are.

## Architecture
The mod is a self-contained Rust DLL with no dependencies. Everything it needs from the game is found at run time by byte patterns and hashes; the values that identify the game build live in a private settings file that is not part of this repository.

- `src/core/`: pure logic (state, economy, events, parking, storage, travel, upgrades, market, offers, menu, save file) behind a `Host` trait. It has no game access and is tested with a fake host.
- `src/estates/`: the real host (script command calls, memory reads, the cash wallet, the interior pool, the vehicle list), a mover that puts the player into and out of interiors over several frames, and the driver that runs the menu and the rules from the frame hook behind a panic guard.
- the rest of `src/`: probes, a read-only query channel and the live test commands used for investigation.

Design notes are in [`docs/superpowers/specs/`](superpowers/specs/), starting with the first round and the game connection.

## Build and test
```
cargo test
cargo build --release   # target/release/estates.dll
cargo run --example catalog_check -- FILE
```
Tests never start the game.

## Ground rules
- No game files, assets, offsets or data tables in this repository. Everything the mod needs from the game is found at run time.
- Only original code, original data files and original text.
- The mod must work with the unmodified loader on stock larp. It may use extra help from the port's own mod API when that is present, but never requires it.

## Milestones (from the design document)
1. Prototype: buy one property, save there, skip time
2. Vertical slice: five properties, garage, storage, fast travel, menu
3. Economy: running costs, financing, value changes, selling
4. Furnishing: renovation and props inside existing interiors
5. Events: burglary, raid, rivals, storms (separate modules)
6. Polish: more properties, texts, balancing, options
