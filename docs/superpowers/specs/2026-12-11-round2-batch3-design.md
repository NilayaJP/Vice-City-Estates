# Vice City Estates: round 2, batch 3 (upgrades, furnishing, value, sale, offers)

Status: built by an agent while the owner was away (2026-12-11); every choice marked "agent's call" is reversible and waits for the owner's review. No game data, offsets, interior names, hashes or real coordinates belong in this file (public repository).

## What was built

### Task E: upgrades and furnishing

- `src/core/upgrades.rs`: `Kind` (Alarm, Security, Comfort, Storage, Parking), `Levels`, `Improvements` (levels, money spent, furnishing sets bought and switched on), `UpgradeRefusal`, `level_cost`, the effects and the checks.
- Levels: alarm, security, comfort and storage 0 to 3, parking 0 to 2. A level costs a share of the catalog price (alarm 1, security 2, comfort 3, storage 1, parking 2 percent for level 1; level 2 costs 1.5 times and level 3 twice that), scaled by `upgrade_cost_percent`, kept between $1 and $100,000,000, counted in a wide type so no price overflows.
- Where: only at a held home (owned or leased, not in a pending forced sale), standing at it by the same test as Rest (`home_here`), not while viewing, with `upgrades_enabled`. The order is always: check, the game charges, then the state records it. A refused charge changes nothing and says so. Nothing is refunded.
- Renters may fit only alarm 1 and comfort 1 (`RentersLimit` otherwise) and lose them with the lease; the menu says "owners only".
- Effects:
  - Alarm: each level counts like one point of the existing burglary protection (3 percent a month, 0.8 percentage points less per point, at least 0.2 percent). It does not make a burglary milder.
  - Security: a quarter less damage per level (cash taken and condition lost), applied before insurance halves the cash. With every level at 0 the old numbers are unchanged (tested).
  - Comfort: level 3 adds one rest level (at most 3); for an owner each level adds 1 percent of the catalog price to the value.
  - Storage: 4, 8 or 16 more stash slots at levels 1 to 3 (totals), together with everything else at most 200; none for a home with `storage 0`.
  - Parking: 2 or 4 more places in the first outdoor zone (shown on the detail page); not possible without an outdoor zone.
- The old flat upgrades (`alarm_basic`, `storage_extension`, ...) of older saves keep their effects and their resale; the menu no longer offers them (`Controller::upgrade` still exists).
- Furnishing: catalog key `furnish NAME COST` (NAME 1 to 48 letters, digits, `_ - .`; COST 0 to 100,000,000; at most 8 per property; a repeated name or anything else wrong drops the block and the checker reports it). New `Host::set_furnishing(property, set, active) -> bool`. Buying a set: the game charges, the set is recorded, then the game is asked to set it up; if it cannot, the set stays bought and switched off and the player is told. Switching: the game first, then the state; a refusal changes nothing. Switched-on sets are set up again by `restore_after_load` and when the player arrives at the home (the tick notices the change of `home_here`); a refusal there keeps the state and is told once per home until it works again. When a home is no longer held its upgrades and sets are dropped and its switched-on sets are switched off (best effort).
- Menu: the detail page of an owned or rented home has "Upgrades" (one line per kind: `Alarm 1/3 - $5,250: fewer burglaries`, or why not: highest level, owners only, not possible here) and "Furnishing" (only if the catalog names sets: `set - $price`, `set (on)`, `set (off)`). Both pages stay open after a purchase.
- Options: `upgrades_enabled` (on), `upgrade_cost_percent` (100, 10 to 300).
- Save file version 5: `upgrade ID ALARM SECURITY COMFORT STORAGE PARKING SPENT` and `furnish ID SET 0|1`. Versions 1 to 4 load without them (tested for each).

### Task F: value, sale, end of lease, offers

- `State::market_value`: catalog price times the district's market index (an unknown district counts as neutral), reduced for condition as before, plus the old upgrades' resale, half of the money spent on upgrade levels and the comfort bonus; never negative, at most $10,000,000,000,000 (`MAX_VALUE`). `economy::sale_value`, `broker_fee_at` and `sale_net` count in `i128` and clamp.
- `Controller::sell(host, id)`: refused while viewing, when not calm, when not owned, while the bank is selling it (`InArrears`) and when the player is not at the home (inside its bounds or interior, or within the entrance radius of its entrance or door spot). `sale_quote` gives price, loan payoff, agent's fee (option `broker_fee_percent`, default 3, 0 to 10) and net (never below 0). Order: check, the game credits the net, then the home is gone; a refused credit leaves home, stash, upgrades, furnishing and money as they were. After the sale the player is put outside through the eviction path (door spot, else entrance), cars in its zones are moved to the entrance, the stash goes to custody; if the game cannot move the player the sale still stands and the player is told.
- Menu: "Sell (you get $N)" on the detail page now opens a confirm page `Sell` with price, loan payoff, agent's fee and net, then "Sell now"; an open offer adds its own numbers and "Accept the offer".
- Ending a lease from the menu already existed (deposit back minus open rents, a refused refund keeps the lease); it now also drops the renter's upgrades and sets, and custody works as before (tested).
- `src/core/offers.rs`: with `offers_enabled` (default off), every January and July one owned home (not in a forced sale) gets an offer of 90 to 110 percent of its value, chosen from the month and the property id (FNV hash, no random source), open from the first of the month for 30 days. It is told once; the player accepts it from the Sell page on the same terms as a sale. It lapses after its last day (told once), goes with the home when it is sold or lost, and is saved as `offer ID PRICE LAST_DAY`.
- `calendar::civil_from_days` (the inverse of `days_from_civil`) to show the last day.

## Defaults and choices

- Agent's call: one `Improvements` record per held home, for owners and renters alike; it is dropped whenever the home stops being held (the same sweep as custody), so a sale, an end of lease, an eviction and a forced sale all lose upgrades and sets the same way.
- Agent's call: a renter's stored levels above the renter limit (a hand-edited file) do not count; effects always use the allowed level.
- Agent's call: the cost cap is $100,000,000 per level and the minimum $1, so every level is a real charge. The cost option is clamped again when used, so a hand-set value outside 10 to 300 cannot make upgrades free or huge.
- Agent's call: storage and parking levels give totals (4/8/16, 2/4), not steps. Storage and parking cannot be bought where they would do nothing.
- Agent's call: security takes a quarter of the damage off per level (level 3 leaves a quarter); the alarm upgrade lowers only the chance, the existing alarm features still also make a burglary milder.
- Agent's call: comfort adds 1 percent of the catalog price per level to the value, but the whole upgrade bonus (half the spend plus comfort) never exceeds what was spent, so buying and selling upgrades cannot profit at any cost option (review fix); a renter's comfort 1 has no effect (the menu says "no effect while renting"). It is offered because the task allows it.
- Agent's call: comfort 3 also lifts a `rest 0` house to rest level 1.
- Agent's call: furnishing prices are the catalog's and are not scaled by `upgrade_cost_percent`; a `0` price is free (no charge). Furnishing spend does not add to the value. Renters may buy sets; they are lost with the lease.
- Agent's call: buying a set also switches it on; `upgrades_enabled = off` stops buying and switching, but sets already on are still set up after a load.
- Agent's call: `set_furnishing` is a required `Host` method (only the fake host implements `Host` today), like `travel_to`.
- Agent's call: a malformed `upgrade` or `furnish` line is a load error (backup, else moved aside, never deleted), like a stash line, because dropping it would lose paid upgrades; an all-zero `upgrade` line is dropped. A bad `offer` line is dropped like a bad viewing line.
- Agent's call: the value keeps the existing condition factor (a renovation still pays off) in addition to the task's market price and half of the upgrade spend.
- Agent's call: net is never below 0: a loan larger than price minus fee is settled by the sale, as the bank's forced sale already did. Before, a sale with such a loan charged the shortfall; that test was changed. The forced sale keeps the fixed 3 percent agent's cut.
- Agent's call: the sale refuses a home in a pending forced sale (`InArrears`); a home in arrears but not yet in a forced sale can be sold.
- Agent's call: after the sale a confirmed credit cannot be undone, so no pending queue is needed: every credit in this batch (sale, offer, lease refund) comes before the state changes, and a refused one changes nothing.
- Agent's call: offers come in January and July of the game calendar, not six months after the last one; the offer opens on the 1st and its last day is the 30th (29 days later). A catch-up whose end is past that window makes no offer at all; one that ends inside it makes the offer. Only one offer is open at a time.
- Agent's call (review fix): a clock that goes back keeps an open offer (an older game save was loaded); it is dropped only when its last day has passed or the home is no longer held. A clock that goes back makes no new offer because the billing month does not move back.
- Review fix: with `offers_enabled = off` an offer already open cannot be accepted or seen; switched on again before its last day, it can.
- Review fix: the sale value starts from the price the same options would ask (`price_percent`, progress markup, market index), then the condition factor; at condition 1000 and no fee, buying and selling at once returns exactly what was paid. The bank's forced sale uses the player's price level too.
- Review fix: the state file is saved right after a sale or forced sale is committed and before the game is asked to move the player or cars, so a crash there cannot leave a sold home owned in the file.
- Review fix: a home's set list (which can hold sets the catalog no longer names) takes at most `MAX_FURNISH_SETS`; a full list refuses another set. Sets the catalog dropped are not set up after a load or on arrival and give no notice; the state keeps them.
- Agent's call: the agent's fee applies to an accepted offer too.

## Open points

- The game side must implement `set_furnishing` (switch the named interior entity sets of a property's interior) and decide what happens to switched-on props of a house that is sold.
- Whether a renter's comfort level should give anything (for example a smaller rest bonus) is the owner's decision.
- The old flat upgrades are no longer offered in the menu but still count for older saves; the owner may want them converted to levels.
- The parking bonus only changes the shown capacity (capacity is never enforced, as before).
- The two `Sleep until` and Rest paths from batch 1 are unchanged.
- Flaky test outside `src/core`: `tracking::tests::the_thread_local_blocks_of_this_process_are_found` aborted the first full run again (0xc0000409); the rerun passed (369 lib tests, 7 integration tests).
