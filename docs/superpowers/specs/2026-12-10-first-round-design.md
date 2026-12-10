# Vice City Estates: first round design

Status: approved by the owner, 2026-12-10. Written after a brainstorming conversation with the owner. No game data, offsets or addresses belong in this file (public repository).

## Intent and why

The game has no real way to own a house. Only garages and safehouses can be bought, and the player lives in a story character's house. The owner wants to spend money on something that matters: a **better home** (a house the player can walk into and live in, in the open world, with no loading screen), **somewhere to park cars**, and **money as a sink in its own right**.

What the owner cares about most, in order of the conversation: a walkable house to live in, parking and garage, spending money. Saving, time skipping and the like are nice extras and come later.

## Goals (first round)

1. **Viewing.** The player walks to a house, opens the menu, chooses "view". It is free and has no time limit. The mod remembers the spot in front of the door and puts the player inside. Inside, the same menu offers "buy", "rent" and "leave". Leaving puts the player back at the remembered spot. Viewing changes no money and no ownership.
2. **Buy or rent.** Every house can be bought or rented.
   - Buy: a price (optionally with a down payment and a loan, as the existing economy already does), then monthly running costs. The house is the player's, can be sold, and can be upgraded.
   - Rent: an up-front deposit or first month, then a monthly rent that includes the utilities and is clearly lower than the monthly cost of owning on a loan (but above the bare running costs of owning in cash). The player never owns it, cannot sell it, and can end the lease at any time.
3. **Walkable open-world houses.** Entering is done by position (interior found by name, the world kept loaded around the target, wait for ground and collision, then place the player). The mod's own door is a menu action when the player stands in front of the house, not a game door.
4. **Parking.** A house has parking zones, each either "outdoor" (on the property) or "garage". A zone is an area (centre and radius, or a box). A tracked vehicle counts as parked there when its position lies inside. Cars stay where the player left them; the game keeps them, the mod never stores or respawns vehicles. A zone has a capacity that is only counted: over capacity gives a warning in the menu, never a removed car.
5. **Running costs and eviction.** Costs are due monthly. Up to **three months** in arrears are tolerated (a warning each month). In the fourth month the player is evicted. This applies to renters and to owners alike (an owner with a loan is foreclosed). An owner is **not** left with a total loss: the bank sells the house at market value, deducts the debt and fees, and pays out the rest. On eviction: a player standing inside is placed in front of the door, the property is released, and the player's cars that stand in the property's zones are moved in front of the door if the game allows it (see risks), otherwise they stay and the menu says where they are.
6. **Events.** Three events, each switchable on its own, all mild by default: **burglary** (takes cash, or causes damage; a burglar alarm and insurance reduce it), **weather damage** (repair cost, mostly coastal houses), **neighbour complaint** (a fine and a small loss of condition). **Raid** and **gang attack** stay in the code but are **off by default**.
7. **Menu.** Everything is operated through the existing overlay menu with the input lock. A phone app is later.

## Non-goals (first round)

- Saving the game from the house, skipping time, fast travel between houses, rest bonus, furnishing (switching interior prop sets). All are wanted, all come later.
- Storage of weapons, loot or clothes (no usable inventory data).
- Storing, respawning or deleting vehicles (burglary does not steal cars yet).
- The phone app, a world marker or for-sale sign.
- Removing residents or other NPCs from houses (open, see risks).
- Any content copied from the game, any data table or offset in this repository.

## Anti-goals

- Anything that costs the player a car, a house or a large sum without a warning first (the owner asked for a forgiving game).
- A feature that appears to work but silently fails in the game (an honest "not available" beats a fake success).
- Game numbers or hashes in the public repository.

## Constraints

- The mod is a zero-dependency DLL loaded by the unmodified community loader; game numbers come from the private settings file, game code is found at run time.
- The game is never launched by the assistant; runs are supervised by the owner.
- Money lives in the game. Every change is two steps (check, charge, then record), as the existing state module does.
- Vehicle positions are read from the script's tracking object (a snapshot refreshed about every 60 seconds, registered vehicles only). They can be up to a minute old.
- All text and code comments in English; player-facing text may be translated later.

## Approaches considered

- **A. Find houses first, then build in sequence.** Safe but slow; the rules wait for no reason.
- **B. One test house end to end first.** Shows early that entering, returning and paying work together, but there is no known interior yet and the rent and eviction rules would come last.
- **C. Rules offline, search in parallel, then wire one house, then more (chosen by the owner).** All logic that needs no game is built and tested first against the test host; the next supervised run is used to list interiors; then the real game side is wired for one house and extended.

## Decisions

Owner's decisions: the three goals above; viewing before buying; buy and rent both possible; monthly costs; three months grace then eviction; cars stay where parked and come to the door on eviction; parking outdoor and in a garage; events burglary, weather damage, neighbour complaint yes, raid and gang attack no; burglary takes cash or causes damage for now; saving, fast travel, rest, furnishing later; approach C; the logic is built by a separate agent, the interior search by the assistant.

Assistant's calls (proposals, to be checked): unlimited viewing, buying from inside the house; warnings each month during the grace period; the same eviction rule for owners and renters; capacity is only counted; events rare and mild with alarm and insurance reducing them; the state is reset on load if the player was "inside" while viewing.

## Decisions from the builder check (owner approved all)

- Owner: on eviction an owner gets a **forced sale with payout** (market value minus debt and fees), not a total loss.
- The existing landlord feature (rent coming in from an NPC tenant) stays optional and unchanged in behaviour, but is renamed in the code (for example `tenant_income`) so "rent" only means what the player pays.
- Only houses with a walkable interior are offered in the first round; viewing a property without one says "not available".
- The catalog file format grows backward compatibly (door spot, interior name, parking zones). Place data lives only in the private catalog file, never in this repository.
- The logic part defines the contract with the game part as `Host` methods: read tracked vehicles (id and position), enter an interior and leave it (the host does the waiting for ground and collision), move a vehicle (returns success or failure; failure falls back to a message that says where the car is).
- A renter bears neighbour complaint fines and the cash lost in a burglary; storm and building damage are the landlord's. The deposit is refunded when the lease ends, minus open arrears.
- Weather damage depends on season and coastal location; the live game weather is not read.
- "Inside while viewing" and the door spot are saved; after a crash the mod puts the player back in front of the door on load.
- `FORECLOSURE_AFTER` changes to the grace rule (three months tolerated, eviction in the fourth); the tests that assert the old value are updated on purpose.

## Two parts, two builders

**Logic part** (an agent, in `src/core`, no game needed): lease and rent model, viewing as a state, grace and eviction, parking zones and counting, the three events, their text, options, save file, tests against the test host. Must keep the existing two-step money rule, the save file format versioning and the existing tests green.

**Game part** (the assistant, later): a real host for the controller, entering and leaving an interior, interior search, vehicle placement on eviction, the menu wiring.

## Open items and risks

- Which houses exist as interiors and which are lived in by non-player characters. **Answered in part by the first interior run (2026-12-10, no game data recorded here):** the game keeps a world-wide pool of several thousand interior records, many of them named like houses, apartments and mansions. Findings from walking and moving the player into samples:
  - A building is several records (foyer, rooms, floors, roof); all of them are loaded when the player is near.
  - Moving the player by position into an interior works only when its floor is loaded; otherwise the player falls through the world.
  - Some house interiors are furnished, empty and have **no usable door**: the player can be placed inside but cannot walk out. Others are public buildings with staff, and some real walk-in houses exist that the game does not sell.
  - Moving the player out of such an interior to a point near it fell through the world at one point and worked at another. **Settled by the exit test (2026-12-10):** a doorless house can be entered by moving the player to its interior position and left by moving the player to a tested outdoor spot beside the house; the round trip repeated without trouble. An untested spot near the house may have no collision, so every such house needs one tested exit spot in the private catalog (`door`, `access teleport`). The game keeps an interior record box only slightly larger than the room, so leaving the box is not the problem; missing exterior collision at the chosen point is.
  - So "is it usable" cannot be read from the pool; the offered list comes from supervised visits (usable yes, no, unclear), kept in the private catalog.
  - Consequences for the design: a house with a real door needs only the menu (the interior under the player is found by its bounds); a house without a door needs a safe way in and out, still to be found by static analysis first. Moving the player outdoors (eviction) is proven only for ground the game has loaded.
- Moving an unoccupied or far away parked car (needed for eviction) is unproven. Fallback: leave the car and say where it is.
- Whether a car physically fits into a house's garage depends on the building; the search notes it per house.
- The money display (bank figure) may not refresh right after a charge; a known open point.
- Weather: which weather counts as storm damage still needs a rule (coastal houses, storm weather type).

## What is left to the builder

Names, file layout, the exact numbers (prices, rent ratio, fines, event chances, capacities), the message texts, and the format of the new save fields (with a version bump and migration of the old file).
