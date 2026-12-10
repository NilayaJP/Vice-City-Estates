<p align="center"><img src="assets/banner.jpeg" alt="Vice City Estates: property and real estate mod" width="100%"></p>

<h1 align="center">🏝️ Vice City Estates</h1>

<p align="center">
  <b>Buy, rent, furnish, upgrade and sell homes in the single-player game.</b><br>
  Every home is a place to save, sleep, store your things, park your cars and travel from.
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-no%20dependencies-b7410e?logo=rust&logoColor=white">
  <img alt="Platform" src="https://img.shields.io/badge/Windows-x64-0078d4?logo=windows&logoColor=white">
  <img alt="Languages" src="https://img.shields.io/badge/texts-English%20%7C%20Deutsch-2ea44f">
  <img alt="Mod loader" src="https://img.shields.io/badge/loader-larp-8a2be2">
</p>

<p align="center">
  <a href="#-features">Features</a> ·
  <a href="#-installation">Installation</a> ·
  <a href="#-playing">Playing</a> ·
  <a href="#-options">Options</a> ·
  <a href="#-documents">Documents</a>
</p>

---

A small, self-contained mod for the larp mod loader, written in Rust. Texts are in English and German.

## ✨ Features

### 🔑 Find a home
| | |
|---|---|
| 👀 **View first** | Look at any listed property from the inside, as often as you like, for free. Buy or rent from inside it. |
| 💰 **Buy or rent** | Buy outright or with a loan. Rent for a monthly rate that includes the running costs, with a deposit of two months that comes back minus any arrears. |
| ✅ **Only real, checked houses** | The catalog offers houses that were visited and found usable. Everything else says why it is not available. |

### 🛋️ Live there
| | |
|---|---|
| 😴 **Rest and wait** | In your own or rented home, sleep until morning, noon, evening or night, or wait 1, 3 or 6 hours (12 at most). The recovery effect grows with the house. Bills that fall due while you wait are charged once, as always. |
| 📦 **Storage** | Every home has a stash for items (slots by price, 999 of a kind per slot) and a safe for cash. If you lose or give up a home, your things wait in custody until you claim them at any of your other homes. |
| 🚗 **Parking** | Each property has outdoor and garage parking zones. The mod counts your registered vehicles per zone and warns when a zone is full. It never removes a car. |
| ⚡ **Fast travel** | From outside, travel to the door of any other home you own or rent. Fare and cooldown are options. |

### 🔧 Make it yours
| | |
|---|---|
| 🛠️ **Upgrades** | Alarm, security, comfort, storage and parking, each in levels. Renters get the first alarm and comfort level, which end with the lease. |
| 🪑 **Furnishing sets** | Houses can offer sets of furniture that you buy once and switch on and off. |

### 📈 Money and risk
| | |
|---|---|
| 🧾 **Bills and patience** | Three missed months are tolerated, the fourth loses the home. An owner is not wiped out: the property is sold at market value and the rest after loan and fees is paid out. A renter loses the deposit that covers the arrears. |
| 🏙️ **Market value** | A home is worth its market price, which moves per district, plus half of what you spent on upgrades. |
| 🏷️ **Selling** | Sell standing at the home. A page shows the price, your loan, the agent's fee and what you get before you confirm. Optional buyer offers can arrive twice a game year. |
| ⚠️ **Events** | Burglary (cash and damage, reduced by alarm and insurance), weather damage by season and coast, and neighbour complaints. Raids and gang attacks exist but are off by default. Every event type can be switched off. |

## 🛡️ Safe by design
- 💾 **Your save is protected.** The mod keeps its own small versioned text file next to the game save. A newer file is never overwritten, and a damaged one is moved aside, not deleted.
- 🧮 **Money is handled in order.** The mod checks, the game charges or pays, and only then the mod records it. A refused payment changes nothing; a refund that could not be paid is kept and retried.
- 🧯 **It cannot take the game down.** The rules run behind a panic guard. If something goes wrong, the mod switches itself off and logs why.
- 🔌 **Off until you turn it on.** The mod does nothing unless the settings file says so.

## 📥 Installation
You need the game, the **larp mod loader** (the `xinput1_4.dll` proxy by Koscheiles, used unchanged) and these files in the loader's `mods` folder:

| File | What it is |
|---|---|
| 🧩 `estates.dll` | the mod (build it, see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)) |
| 🏠 `estates-properties.txt` | your property catalog ([format](docs/catalog-format.md)) |
| ⚙️ `estates-options.txt` | optional settings, see [Options](#-options) |
| 🔐 `estates.private.ini` | values that identify your game build; they are not part of this repository |

> 📝 The catalog describes real places in your game. You write it on your own PC after visiting houses, and it never goes into the repository. Check it with `cargo run --example catalog_check -- estates-properties.txt` before you play.

To switch the mod on, set `estates_enabled = on` in the `[estates]` section of the settings file.

## 🎮 Playing
Press **F6** while the game window is in front to open and close the menu.

| Key | Action |
|---|---|
| `F6` | open / close the menu |
| `NumPad 8` / `NumPad 2` | up / down |
| `NumPad 5` | select |
| `NumPad 4` | back |

All five keys can be changed in the `[estates]` section of the settings file (`menu_key`, `up_key`, `down_key`, `select_key`, `back_key`). The keys only count while the game window is in front.

The menu shows what is possible where you stand: viewing and buying, then the **Rest**, **Storage**, **Upgrades** and **Furnishing** pages at home, plus **Travel** and **Sell**.

## 🎛️ Options
Put these in `estates-options.txt`, one `key value` per line.

| Option | Meaning |
|---|---|
| 🌐 `language` | `en` or `de` |
| 💲 `price_percent` | scales all prices (25 to 400) |
| 🧾 `running_costs`, `interest` | `off`, `low`, `normal`, `high` |
| ⚠️ `events` | `all`, `none`, or a list of `burglary raid gang weather complaint` |
| 😴 `time_skip_enabled`, `rest_effect_enabled` | switch rest and waiting, and its recovery effect |
| ⏱️ `skip_max_hours`, `skip_cooldown_s`, `skip_needs_calm` | limits for waiting |
| 🕰️ `rest_max_hours` | longest wait from the Rest page |
| 📦 `storage_enabled` | switch storage |
| ⚡ `fast_travel_enabled`, `fast_travel_cost`, `fast_travel_cooldown_minutes` | fast travel, its fare and its cooldown (fare and cooldown off by default) |
| 🛠️ `upgrades_enabled`, `upgrade_cost_percent` | upgrades and their price (10 to 300 percent) |
| 🤝 `broker_fee_percent` | agent's fee when selling (0 to 10) |
| 📬 `offers_enabled` | buyer offers, off by default |

## 📚 Documents
- 🏠 [Property catalog format](docs/catalog-format.md)
- 🧑‍💻 [Development notes: architecture, build, tests, rules, milestones](docs/DEVELOPMENT.md)
- 🇩🇪 [Design document (German)](docs/Designdokument-de.md)
- 📐 Design notes per round: [`docs/superpowers/specs/`](docs/superpowers/specs/)

## 📄 License
Not chosen yet (all rights reserved until then).
