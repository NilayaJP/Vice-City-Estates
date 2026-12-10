<p align="center"><img src="assets/banner.jpeg" alt="Vice City Estates: property and real estate mod" width="100%"></p>

# Vice City Estates

A real-estate mod for the single-player game: buy, move into, furnish, upgrade, rent out and sell properties, each with a gameplay use (save, skip time, garage, storage, fast travel, rest, visitors).

Status: **planning**. The code so far is a measurement probe (`src/`, `cargo test`): it finds a game function by byte pattern, hooks it and logs timing, and it can find script commands in the game's code by id and call them in supervised experiments (read, skip an hour, autosave, cash, teleport, on-screen notices, vehicle). The rules of the mod (`src/core/`: catalog, economy, state, events, menu model, texts) are plain Rust with unit tests and do not need the game; they now include the first-round rules (viewing a house from inside, buying or renting, parking zones, three months of grace then eviction with a forced-sale payout for owners, and three mild events), still to be wired to the game. The patterns and ids stay in a private file (`estates.private.ini`, git-ignored). No gameplay yet. The design document is kept locally (German) and is not part of this repository.

## How it will run
The mod is a self-contained DLL (or ASI) for the `mods\` folder. It is loaded by the community larp mod loader (`xinput1_4.dll` proxy by Koscheiles, used unchanged), which loads every DLL and ASI file of the mods folders and gives mods no API. So the mod brings its own runtime layer: byte-pattern search, hooks, script commands by hash and a small menu. It keeps its own save file next to the game save and never writes the original save. Removing the mod loses no data.

## Ground rules
- No game files, assets, offsets or data tables in this repository. Everything the mod needs from the game is found at run time (patterns, hashes) by the loader.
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
