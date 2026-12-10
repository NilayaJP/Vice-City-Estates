# The property catalog file

The catalog lists the properties the mod offers. It is a plain text file, `estates-properties.txt`, next to the DLL. Your own catalog describes real places in your game and stays on your PC; it never goes into this repository. Everything below is made up.

## Checking a file

```text
cargo run --example catalog_check -- path\to\estates-properties.txt
```

It prints every problem with its line number and exits with code 1, or prints `ok N properties, M offered` and exits with 0. The mod itself loads a file with problems too: it skips the broken blocks and keeps the rest.

## Format

One block per property, from `property ID` to `end`. One key per line, then its value. `#` starts a comment. Keys are not case sensitive; the id is lower-cased and may contain letters, digits and `_`.

| Key | Value | Needed | Meaning |
|---|---|---|---|
| `property` | id | yes | starts the block |
| `name` | text | no (the id) | shown in the menu |
| `type` | `apartment`, `beach_house`, `villa`, `penthouse`, `houseboat`, `fixer` | yes | |
| `district` | word | yes | the market moves prices per district |
| `price` | whole dollars, 1 to 1,000,000,000,000 | yes | base price |
| `condition` | 0 to 1000 | no (800) | per mille |
| `garage` | whole number, 0 to 1000 | no (0) | slots |
| `storage` | whole number, 0 to 200 | no (by price: 4, 12 or 30) | item slots of the stash; `0` means no storage |
| `safe` | whole dollars, 0 to 100,000,000 | no (by price: 10,000, 100,000 or 1,000,000) | the most cash the safe holds; `0` means no safe |
| `features` | words | no | for example `pool alarm_basic` |
| `entrance` | x y z | yes | where the player stands to use the menu for this house |
| `interior` | name key | for offering | the game interior behind the door |
| `zone` | `outdoor`/`garage` x y z radius capacity | no, several allowed | parking: a sphere; radius above 0 and at most 1000, capacity 1 to 1000 |
| `usable` | `yes`, `no`, `unclear` | no (`unclear`) | what a supervised visit found |
| `access` | `door`, `teleport` | no (`door`) | `door`: the player walks in through a real door and the mod finds the interior by its bounds. `teleport`: no usable door; the game side moves the player in and back out to the door spot |
| `door` | x y z | for `teleport` | a safe outdoor spot in front of the house; eviction puts the player here (else at the entrance) |
| `bounds` | min x y z, max x y z | no | the box the interior fills, so the mod can tell which house the player is in |
| `rest` | 0 to 3 | no (from the price) | how well the player rests there (see below) |
| `furnish` | set name, cost | no, at most 8 | a furnishing set the player can buy and switch on and off: the name (1 to 48 letters, digits, `_`, `-`, `.`) is the set of interior props the game side switches, the cost is whole dollars, 0 to 100,000,000. A name listed twice in one block is an error |
| `note` | text | no | your own remark; the mod ignores it |
| `end` | | yes | ends the block |

All numbers must be finite (`nan` and `inf` are errors), and every coordinate lies between -100,000 and 100,000. A bad line drops the whole block.

## When a property is offered

Only when all of these hold:

1. `usable yes`,
2. it has an `interior`,
3. `access door`, or `access teleport` with a `door` spot.

Everything else shows "Not available" in the menu with the reason: not checked yet, not usable, no interior, or no spot outside. Files written before `usable` existed still load; their houses read "not checked yet" until you add `usable yes`.

## What the checker reports

- every line the mod would skip (unknown key, bad number, missing price, type or district, a block without `end`, an id listed twice),
- `access teleport` without a `door` spot,
- `usable yes` without an `interior`,
- two properties with the same `interior`,
- parking zones of two different properties that overlap (a car would count for both; zones of one property may overlap),
- interior `bounds` of two properties that overlap (boxes that only touch are fine).

## Rest level

Resting in your own or rented house gives a recovery level from 0 to 3. Without a `rest` key it follows the base price: below $500,000 gives 1, below $3,000,000 gives 2, from $3,000,000 gives 3. `rest 0` turns it off for that house.

## Storage and safe

Every home you own or rent has a stash for items and a safe for cash. Without `storage` and `safe` keys they follow the same price tiers: below $500,000 gives 4 slots and $10,000, below $3,000,000 gives 12 slots and $100,000, from $3,000,000 gives 30 slots and $1,000,000. A slot holds one kind of item, at most 999 of it. The `storage_extension` upgrade of older saves adds 40 slots to an owned home, and the Storage upgrade adds 4, 8 or 16 at its three levels (200 at most together), but neither adds any to a home with `storage 0`.

## Furnishing

Each `furnish` line names a set of props the game side can switch on and off in the interior, and its price. The player buys a set at the home (owned or rented) and switches it on or off from the Furnishing page; switched-on sets are set up again after loading and when the player arrives. Sets bought for a rented home are lost with the lease, and none are refunded.

## Sample

```text
# A made-up sample with every key.
property harbour_loft_01
name Harbour Loft
type apartment
district harbour
price 420000
condition 850
garage 2
storage 20
safe 50000
features alarm_basic
entrance 100.0 200.0 5.0
interior made_up_loft_room # the interior's name key
zone outdoor 105.0 210.0 5.0 8.0 2
zone garage 95.0 205.0 5.0 4.0 1
usable yes
access door
bounds 90.0 190.0 4.0 110.0 215.0 14.0
rest 2
furnish loft_modern 15000
furnish loft_plain 0
note visited once, kitchen is dark
end

property cliff_house_02
name Cliff House
type villa
district cliffs
price 3600000
entrance -500.0 300.0 40.0
interior made_up_cliff_room
usable yes
access teleport            # no usable door
door -498.0 305.0 40.0     # safe spot outside
end

property shack_03
name Old Shack
type fixer
district cliffs
price 90000
entrance -700.0 320.0 10.0
usable unclear             # not visited yet: shows "Not available (not checked yet)"
end
```
