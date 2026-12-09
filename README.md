<p align="center"><img src="assets/banner.jpeg" alt="Vice City Estates: property and real estate mod" width="100%"></p>

# Vice City Estates

A real-estate mod for the single-player game: buy, move into, furnish, upgrade, rent out and sell properties, each with a gameplay use (save, skip time, garage, storage, fast travel, rest, visitors).

Status: **planning**. Nothing is implemented yet. The design is in [`docs/Designdokument-de.md`](docs/Designdokument-de.md) (German).

## How it will run
The mod is a DLL for the `mods\` folder of the larp port's mod loader (`larp_mod_init`), so other players can install it by copying one folder. It keeps its own save file next to the game save and never writes the original save. Removing the mod loses no data.

## Ground rules
- No game files, assets, offsets or data tables in this repository. Everything the mod needs from the game is found at run time (patterns, hashes) by the loader.
- Only original code, original data files and original text.
- The mod needs the port's mod API v2 (pattern scan, native calls by hash, data folder, drawing); it is being added to the port.

## Milestones (from the design document)
1. Prototype: buy one property, save there, skip time
2. Vertical slice: five properties, garage, storage, fast travel, menu
3. Economy: running costs, financing, value changes, selling
4. Furnishing: renovation and props inside existing interiors
5. Events: burglary, raid, rivals, storms (separate modules)
6. Polish: more properties, texts, balancing, options

## License
Not chosen yet (all rights reserved until then).
