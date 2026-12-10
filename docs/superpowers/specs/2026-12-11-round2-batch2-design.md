# Vice City Estates: round 2, batch 2 (storage, fast travel)

Status: built by an agent while the owner was away (2026-12-11); every choice marked "agent's call" is reversible and waits for the owner's review. No game data, offsets, interior names, hashes or real coordinates belong in this file (public repository).

## What was built

### Task C: storage at a property

- `src/core/storage.rs`: `Goods` (cash plus `(item id, count)` pairs in the order first stored), `Stash` (the goods of one property), `Capacity` (slots, safe limit), `StorageRefusal`, the checks `check_store_item`, `check_take_item`, `check_store_cash`, `check_take_cash` and the limits (`MAX_STACK` 999, item ids, custody limits).
- Catalog: `storage SLOTS` is now 0 to 200 (`MAX_STORAGE_SLOTS`) and defaults to the price tier (cheap 4, mid 12, expensive 30); new key `safe LIMIT`, 0 to 100,000,000, default by tier (10,000, 100,000, 1,000,000). `0` means no stash or no safe. `catalog::price_tier()` uses the same bounds as the rest level.
- `State` gained `stashes` (only non-empty ones are kept) and `custody`; `holds`, `stash`, `with_stash`, `stash_capacity`, `sweep_to_custody`.
- New `Host` methods: `item_count`, `take_item`, `give_item`, and `carried_items` (default: empty list). `FakeHost` has an inventory, `refuse_take`, `refuse_give` and a `carry_limit` per item.
- `Controller::store_item`, `take_item`, `store_cash(Option<i64>)`, `take_cash(Option<i64>)` (`None` = all), `claim_custody`, `storage_here`. The order is always: check, the game takes/charges or gives/credits, then the stash records it. A refused game call leaves state, inventory and money unchanged and says "nothing changed".
- Storage is only at a home from `home_here` (owned or leased, not in a pending forced sale), never during a viewing, and only with `storage_enabled` (new option, default on).
- Custody: whenever a property is no longer held (sale, end of lease, eviction, forced sale) its stash moves into the custody list at the end of the action or tick, with the message "kept in custody". The player claims it at any held home ("Claim goods in custody" on the main page). Each item kind and the cash leave custody only when the game took them; the rest stays, with a "Still in custody" message.
- Burglary is unchanged: it charges wallet cash through the host and never touches the safe (tested).
- Menu: "Storage" on the main page (at a held home), pages `Storage` (slots used/total, safe cash/limit), `Deposit` ($100, $1,000, $10,000, all cash, then every item the host lists) and `Withdraw` (fixed amounts up to the safe's cash, all cash, then every stored item). The pages stay open after a move.
- Save file version 3: `stash_cash ID CASH`, `stash_item ID ITEM COUNT`, `custody_cash CASH`, `custody_item ITEM COUNT`. Version 1 and 2 files load with empty stashes.

### Task D: fast travel between homes

- `src/core/travel.rs`: `TravelRefusal`, `cost`, `cooldown_left`, `metres`.
- `Clock::minute_index()` (minutes since 1970-01-01 of the game calendar) in `calendar.rs`, for the cooldown.
- New `Host` methods: `travel_to(pos) -> bool` and `in_vehicle() -> bool` (default false). `FakeHost` records every trip and can refuse it or report no clock.
- `Controller::travel(host, id)`: refused when switched off, while viewing, when not calm, when the destination is not held (or in a pending forced sale), has no door spot, is where the player already is (same test as `home_here`), when the player is inside any catalog interior, during the cooldown, or without a clock while a cooldown is set. Then: the fare is charged; the game moves the player to the door spot; if it does not, the fare is credited back, and a refund the game refuses is reported (`TravelRefundFailed`). The trip time is saved for the cooldown. Cars are never moved by the rules; a vehicle the player sits in comes along only if the game side does it.
- `Controller::travel_targets(host)`: held homes with a door spot, with whole metres from the player.
- Options: `fast_travel_enabled` (on), `fast_travel_cost` (0, 0 to 10,000), `fast_travel_cooldown_minutes` (0, 0 to 1440).
- Menu: "Travel" on the main page when a held home has a door spot; page `Travel` lists "Name - N m" (just the name when the position is unknown); a trip returns to the main page, a refusal stays on the page.
- Save file: `last_travel MINUTE`; a bad value is dropped like a bad viewing line (it only ends a cooldown).

### Review fixes

- A fare whose refund the game refuses is kept as `refund_pending` (saved) and credited by the next tick that the game accepts; the player is told when the refund fails and when it is paid, never twice. Other money steps are not blocked meanwhile.
- `Host::in_any_interior()` (default false): any interior the game reports also refuses a trip ("Go outside first"), besides the catalog interiors.
- `game_save_pending`: every stash, safe or custody change sets it before the game save is asked for and a confirmed save clears it. If it is still set at the next start, the player is told once that the last storage change may not be in the game save. Nothing is repaired.
- A stash that custody cannot take (its limits) is reported once per property ("do not fit into custody") instead of staying silent.
- A custody claim that moves nothing gives one message ("nothing changed").
- Save file version 4 (`refund_pending N`, `game_save_pending`); versions 1 to 3 still load.

## Known limit: storage and older game saves

The mod's file and the game save are separate. If the player stores or takes something and then loads an older game save, the stash and the player's pockets can disagree (an item can exist twice or be gone). The mod only warns when the game did not confirm the save after a storage change; it cannot see which game save is loaded.

## Defaults and choices

- Agent's call: the save version went from 2 to 3 because a version 2 reader refuses unknown lines; with the new number an older mod leaves the file alone (TooNew) instead of moving it aside.
- Agent's call: a malformed stash or custody line (bad number, count 0 or above the limit, bad item id, duplicate, too many entries) is a load error like a bad lease line, so the loader falls back to the backup or moves the file aside; it never panics and never deletes it. Dropping the line silently would lose goods.
- Agent's call: item ids are 1 to 64 characters of letters, digits, `_`, `-` and `.`, so they fit a save line; anything else is refused (`BadItem`).
- Agent's call: the older `storage` range (0 to 1000) is now 0 to 200; a catalog with a larger value drops that block, like any other out-of-range key. A missing `storage` key used to mean 0 slots; now it means the tier default.
- Agent's call: the existing `storage_extension` upgrade still adds 40 slots for an owner, capped at 200 in total, and adds nothing to a house with `storage 0`.
- Agent's call: the stash belongs to the property, not to the way it is held; a lease and a purchase of the same house would see the same stash (only one can exist at a time).
- Agent's call: a stash with more items than a lowered capacity keeps them; it only refuses new kinds, and items can still be taken out.
- Agent's call: "deposit all cash" puts in as much as the player has (`available_money`) and the safe still takes. A deposit of an item from the menu offers the whole carried stack, limited to what the slot still takes.
- Agent's call: claiming custody works also with `storage_enabled = off` (the goods are the player's) but not while viewing, and only at a held home. Custody gives each item kind whole (all of one kind or none).
- Agent's call: custody limits are 10,000 item kinds, 1,000,000 of one item and $1,000,000,000,000 cash; a stash that would break them stays where it is (not lost) and is tried again on the next tick. The save file accepts at most 1,000 stashes.
- Agent's call: every storage move also asks the game to save (like a money change), so the player's inventory and the stash cannot drift apart after a crash.
- Agent's call: fast travel is refused while the player is inside any catalog interior ("Go outside first"); the task says trips start outside, and leaving an interior is the viewing/door path's job.
- Agent's call: refusal order is off, viewing, not calm, not held, no door spot, already there, inside, cooldown, no clock, fare.
- Agent's call: a clock earlier than the last trip (an older game save was loaded) ends the cooldown instead of stretching it; the next trip stores the new time.
- Agent's call: with a cooldown set and no clock the trip is refused; with no cooldown it goes ahead and no trip time is stored.
- Agent's call (revised after review): the version went to 4 for the review fixes, again because an older reader refuses unknown lines. Pending refunds add up, capped at $1,000,000,000.
- Agent's call: a free trip saves only the mod's state; a paid one also asks the game to save, like every money change.
- Agent's call: `in_vehicle` is part of the host interface but the rules do not use it yet; travelling in a vehicle is allowed and handled by the game side.
- Agent's call: the travel list shows every held home with a door spot, including the one the player is at (choosing it says "You are there already").

## Open points

- The game side must still map item ids to the game's inventory and implement `item_count`, `take_item`, `give_item` and `carried_items`.
- Whether weapons, ammunition or special items may be stored at all is a game-side decision (the host can refuse them in `take_item`).
- The game side must implement `travel_to` (keep the world loaded, wait for ground and collision, bring a vehicle along if it can) and decide whether a trip in a vehicle puts the vehicle at the door spot too.
- Door spots are optional in the catalog; only houses that have one can be travel targets. The owner may want a separate arrival spot for vehicles later.
- A catalog with more than 1,000 properties that all have stashes would write a save file this version cannot read back; raise `MAX_STASHES` if the catalog ever grows that large.
