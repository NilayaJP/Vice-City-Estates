# Vice City Estates: the game connection

Status: built by an agent while the owner was away (2026-12-11); written and unit-tested against fakes, **not yet tried in the game**. Every choice marked "agent's call" is reversible and waits for the owner's review. No game data, offsets, ids, interior names or real coordinates belong in this file (public repository); the values live only in the private settings file.

## What exists

- `src/estates/host.rs`: `GameHost`, the real `Host`. It is built from the existing adapters: script commands by name (`run2::Game`, the private `[natives]` map), memory reads through the checked `win` helpers (`scripts::Mem`), the cash purse of run 3 (`money::Purse`), the vehicle list (`fleet::Fleet`), the interior pool (`estates::pool`), the notices of run 4 (`run4::Engine`). At start it writes one log line per feature: ready, or unavailable with the private entries it lacks.
- `src/estates/mover.rs`: moves the player over several frames with the run 4 teleport recipe (world kept loaded, ground probed, 10 s timeout without moving anything, one height correction, 2 s settle) and reports `Busy`, `Done` or `Failed`. Entering counts as done only when the player ends inside one of the interior's boxes; leaving and travel only when the player ends within 3 m (flat) of the target.
- `src/estates/pool.rs`: reads the interior pool (the same `[layout]` entries as the query channel's `interiors` command) in blocks and caches it for 2 s.
- `src/estates/driver.rs`: `Driver` runs the menu every frame and the rules at most four times a second; `Guard` catches a panic.
- `src/estates/settings.rs`: the `[estates]` section of the private settings file.
- `src/estates/mod.rs`: files, start, the per-frame entry `on_frame` (called from the frame hook after the probe's own step).
- Core extension (the only change in `src/core`): `Host::move_state()` (default `Idle`) and `MoveState`; the controller keeps a pending move, refuses other moves meanwhile (`Refusal::Moving`, `TravelRefusal::Moving`) and finishes it in `tick`.

## How it works

**Switch.** `[estates] estates_enabled = on` in the private settings file; default off. Off, the DLL does exactly what the probe did before (the `[estates]` section is only read). On, it also needs `[frame] patch = on` (the frame hook drives it) and a catalog file.

**Files** (next to the DLL): `estates-properties.txt` (catalog, name from `core::catalog`), `estates.ini` (options, name from `core::options`), `estates-state.txt` (the mod's state, written atomically with a `.bak` by `core::persist`). No catalog: one log line, the feature stays idle. No options file: defaults.

**Frame.** Per frame: readings (position, wanted level, seated, any interior), the menu step, then the rules every 250 ms. While the player does not exist (loading) nothing runs and an open menu is closed and the input given back; not playable for 3 s counts as a new load, after which the start-up work runs again. While the clock is paused (only if the private file names the pause bytes) the menu works but the rules wait. Start-up work, once the game was playable for 3 s: the start-up notices, then `restore_after_load` (an interrupted viewing is ended at its door, retried every 10 s while a viewing stays open). After the logic the running move and the vehicle list advance. Only the first thread that runs the frame hook drives the mod; calls on any other thread are skipped (logged once).

**Panic guard.** The whole step runs inside `catch_unwind`. After the first panic the feature stops for the session, a running move is stopped (focus cleared), the menu is hidden and the input lock released (itself guarded), and a log line says so. Release builds now use `panic = "unwind"` (with `abort` the guard could never act; agent's call).

**Money.** The mod pays from and into the wallet only (the bank stack cannot be changed through the game's transactions). Wallet = the game's own count of the cash item (its count function), the figure the screen shows. The first live measurement proved the earlier rule (the stacks below the bank size) wrong: the cash stacks hold the wallet, the bank (capped stacks plus remainders) and a further group of stacks that no display shows, so the small stacks summed to over a thousand times the cash on screen and the large ones to more than the bank. The host neither counts nor touches the bank; `lt money SCREEN_CASH SCREEN_BANK` checks the wallet and the bank view (stacks grouped by the optional `[layout] ITEM_GROUP_TAG`) against the screen and lists every stack that is not a capped one. A charge is refused when it is more than the wallet (the game would take the whole stack). A queued change counts at once when it is a loss and only once the game shows it when it is a gain; a change the game never shows is logged after 3 s. Credits need `[estates] wallet_limit` (below the bank stack size, else refused at start) and are refused when they would pass it (the game would cut them off). A refusal is logged once per amount until a money step goes through. The money rule of the core stays: check, the host charges or credits, then the state commits.

**Entering and leaving.** `enter_interior(key)`: the catalog interior is the pool's name key in hex; the record with that key nearest to the player is the target (a house is several records, and some keys repeat elsewhere); the move is refused while the player sits in a vehicle. `leave_interior(spot)` and `travel_to(spot)` use the same mover (travel takes a seated vehicle along, like run 4). A record whose spot lies outside its own box is refused (logged once). The player is looked up every frame; a different one (death, a vehicle) stops the move. A move that ends in the wrong place (fell, outside the box) puts the player back where it started through the same ground wait, and still counts as failed. The height correction starts at zero for every move. `player_in_interior(key)`: the player's position inside the box of any record with that key.

**Menu.** The existing overlay window, menu drawing and action lock (`overlay_menu`). Keys: `F6` opens and closes, NumPad 8 / 2 move, 5 selects, 4 goes back; all five can be changed in `[estates]` (names like `F6`, `NUMPAD8`, `HOME`, or a hex key code). While the menu is open the probe's NumPad keys rest. All keys are read system-wide, so they count only while a window of the game's process is in front: otherwise the menu closes and the keys are ignored (a key still held when the game comes back is no press). If the overlay window's thread dies (its panic is logged, nothing restarts it), the menu stays closed and the input unlocked. The input lock needs `[funcs] ACT_FIND` and the `ACT_*` layout entries; without them the hint line says "Game input is NOT locked" and the keys also reach the game.

## Host methods

| Method | Configured | Not configured / not proven |
|---|---|---|
| available_money, charge | wallet through the cash purse | 0 / false |
| credit | wallet, up to `wallet_limit` | false |
| today, clock | date and time commands | None (no bills run) |
| add_time, skip_time | clock add command (skip at most 24 h) | false |
| autosave | only when no save is running | false |
| real_seconds | time since the mod started | - |
| is_calm, calm | wanted level is 0 | false (unknown is not calm) |
| progress_percent | - | 0 (agent's call: not read) |
| player_position | player and position commands | None |
| event_context | month, highest wanted level since the last call | - |
| notify | log + on-screen notice | log only |
| enter_interior, leave_interior, travel_to, move_state | mover + pool | false |
| player_in_interior | pool boxes | false |
| tracked_vehicles | fleet list (refreshed about once a minute) | empty |
| move_vehicle | - | false always (unproven; cars stay, the core says where) |
| apply_rest | - | false always (no health or armour command known) |
| item_count, take_item, give_item, carried_items | - | 0 / false / empty always (item mapping unproven) |
| in_vehicle | seated check on the player's vehicle | false |
| in_any_interior | interior-of-entity command | false |
| set_furnishing | entity-set commands, set name = 8-hex key, interior loaded and unchanged in a fresh read | false |

## Private keys (names only)

- `[estates]`: `estates_enabled`, `menu_key`, `up_key`, `down_key`, `select_key`, `back_key`, `wallet_limit`.
- `[natives]`: the run 2 and run 4 commands, plus `GET_CLOCK_DAY_OF_MONTH`, `GET_CLOCK_MONTH`, `GET_CLOCK_YEAR`, `GET_PED_WANTED_LEVEL`, `IS_PED_IN_VEHICLE`, `GET_INTERIOR_FROM_ENTITY`, `ACTIVATE_INTERIOR_ENTITY_SET`, `DEACTIVATE_INTERIOR_ENTITY_SET`.
- `[layout]`: `QRY_INT_*` (pool), `QRY_INT_READY` (loaded state), the fleet entries (`QRY_FLEET*`, `SELF_*`, `TRK_*`, `SCR_*` ...), optional `EST_PAUSE_A`, `EST_PAUSE_B` (image-relative), optional `ACT_*` (input lock).
- `[funcs]`: `UI_SHOW_TEXT` / `UI_SHOW_TEXT_TIMED`, `ACT_FIND`, the run 3 cash functions; `[globals]` `UI_QUEUE` and the run 3 globals; `[ids]` the run 3 cash ids.

## Agent's calls

- `move_state` is a new trait method with a default, so hosts that move at once need no change; a host that forgets a move (`Idle` while one is pending) counts as a failure, never as success.
- A failed entry keeps the viewing only if the player ended inside the interior anyway (so the menu can bring them out); otherwise the viewing is dropped and the player is told.
- The fare of a trip stays charged while the move runs and is refunded when it fails. It is written to the state file as owed back before the move starts and taken off when the trip is done, so a crash mid-trip refunds it on the next start (in the player's favour if the trip had in fact arrived).
- Unknown wanted level = not calm. Unknown date = no bills (the tick waits).
- Interior keys must be hex; furnishing set names must be 8-hex keys. No string hashing is guessed.
- The bank is never touched; credits are refused without a known wallet limit.
- The rules run every 250 ms; the start-up work waits 3 s after the game became playable; 3 s without a player counts as a reload.
- The probe keys rest while the menu is open (they share the NumPad); otherwise the probe is unchanged.
- Release builds unwind on panic (see above).

## Risks and safeguards

- Keys typed into another program: ignored unless the game's window is in front (above).
- The wrong thing moved: the last-vehicle command also returns a parked car, so a vehicle is moved only when `IS_PED_IN_VEHICLE` says the player sits in it and it is near (live bug: on foot beside the car, the car was teleported away); without that command the player is always moved alone.
- A move cut short (error, death, vehicle change): stopped, focus cleared, counted as failed; the core undoes or refunds as for any failed move.
- A move that lands wrong: the way back runs once; if that fails too, the log says the player could not be put back and nothing more is tried.
- A stale interior record (pool cache up to 2 s old): furnishing re-reads the slot just before the command.
- Several frame threads: one drives the mod, the others are skipped.
- A dead logger thread (its own error ends it, nothing restarts it): the log buffer keeps the newest 4096 lines and drops older ones. A dead overlay thread: see Menu.
- Real game values stay out of this repository: tests and examples use made-up offsets, hashes and sizes.
- Money read from the wrong figure: the wallet is only the game's own count (measured equal to the screen); a sum of stacks is never used, as the stacks include the bank and a hidden group (measured: a split by size put about 1.1 million in a wallet of a few hundred dollars). Charges never exceed that count; credits go through the game's add, which was seen to raise that count, and stay under `wallet_limit`. The bank view of `lt money` is a probe only; whether the wallet stack sits in the bank's group is still open (the check line says which rule matched).

## What stays unproven

Everything in the game: no run has used this code yet. In particular: the date commands and their month base, the wanted-level command, the bank view by group tag (the wallet as the game's count was measured right once), the wallet limit, the HUD refresh after a mod charge, the 24-hour skip, the readiness value, the entity-set commands, the input lock layout, the pause bytes, and whether the first thread that runs the frame hook is always the game's update thread. Leaving a viewing still goes back to where the player stood when it started (core behaviour), not to the catalog door spot. Moving parked vehicles, rest effects and item storage are off by design until proven.
