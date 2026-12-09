# Art prompts for Vice City Estates

Prompts for an image generator (any), so the mod gets a consistent set of icons and pictures. Nothing here
needs game assets: every prompt describes original artwork. Do not feed the generator screenshots, logos or
fonts from the game, and avoid asking for any publisher's logo or lettering.

How to use: paste the **style block** in front of every prompt (it keeps the set consistent), then the
prompt of the item. Generate 4 variants, keep the best, and save it under the file name given next to the
prompt. Sizes are what the mod needs; generate larger and downscale if the generator has fixed sizes.

## 0. Style block (put this in front of every prompt)

> Retro-modern 1980s coastal-city real-estate look: warm sunset gradient (coral, hot pink, teal, deep
> purple), soft neon glow, clean flat vector shapes with subtle grain, thick friendly outlines, high
> contrast, readable at small size. No text, no letters, no logos, no watermarks, no real brands, no
> people's faces. Centered subject, plain background.

Variants of the block:
- **Icon set:** add "single object, flat vector icon, 2 px consistent outline, rounded corners, no
  gradient background, transparent background, square canvas with 10 % margin".
- **Illustration:** add "wide establishing shot, golden hour, soft haze, slightly stylized, not photographic".
- **Banner/background:** add "wide panoramic composition with empty space on the left third for UI text".

Palette to keep across the set (hex): coral `#FF6B6B`, hot pink `#FF2E93`, teal `#2EC4B6`,
deep purple `#2B1B4A`, sand `#F6E7C8`, warm white `#FFF8EE`. Match the existing `assets/banner.jpeg` when
in doubt.

## 1. Mod identity

| File | Size | Prompt |
|---|---|---|
| `assets/logo-mark.png` | 1024x1024, transparent | A single emblem: a stylized house silhouette with a palm tree growing from its roof and a small key in front, inside a rounded shield; flat vector, glowing teal and pink outline. |
| `assets/logo-wide.png` | 2048x512, transparent | The same emblem on the left, empty space on the right (text is added later in an editor). |
| `assets/banner.jpeg` | 1920x640 | Panoramic skyline of low pastel apartment blocks, a beach house and a marina at sunset, palm trees, empty space on the left third. (A banner already exists; this is a variant.) |
| `assets/social-preview.png` | 1280x640 | Square-ish emblem centered on the sunset gradient, large safe margin for a repository preview. |
| `assets/favicon.png` | 256x256 | The house-and-palm emblem reduced to the simplest possible shape, two colors. |

## 2. Property pictures (one per kind, shown in the phone app and menu)

Size 1024x640, illustration variant. One picture per property kind in the catalog.

| File | Kind | Prompt |
|---|---|---|
| `assets/prop-apartment.png` | Apartment / loft | A pastel art-deco apartment building with balconies and a neon rooftop sign shape (no letters), a small street with palms in front. |
| `assets/prop-beach-house.png` | Beach house | A single-storey beach bungalow on stilts with a wooden deck, hammock, surfboard against the wall, ocean behind. |
| `assets/prop-villa.png` | Villa | A large white villa with terraced pool, columns, red tile roof and a private driveway with a gate. |
| `assets/prop-penthouse.png` | Penthouse | The top floor of a glass tower at night, rooftop terrace with a small pool, city lights below. |
| `assets/prop-houseboat.png` | Houseboat | A two-deck houseboat moored at a marina pier, string lights, small dinghy, calm water. |
| `assets/prop-fixer.png` | Run-down property | A shabby house with boarded windows, peeling paint, overgrown yard and a "for sale" sign shape (no letters). |

## 3. Menu and phone UI icons

Icon set variant, 256x256, transparent. These match the pages of the phone menu.

| File | Meaning | Prompt |
|---|---|---|
| `assets/ui-for-sale.png` | Properties for sale | A yard sign on a post with a small house on it. |
| `assets/ui-owned.png` | My properties | A ring of keys with a house-shaped tag. |
| `assets/ui-upgrades.png` | Upgrades | A hammer crossed with a paint roller. |
| `assets/ui-statement.png` | Account statement | A ledger page with coin stack and a check mark. |
| `assets/ui-buy-cash.png` | Pay in cash | A banknote with a dollar sign shape (no text), simple. |
| `assets/ui-finance.png` | Finance / mortgage | A house with a calendar page and a coin. |
| `assets/ui-sell.png` | Sell | A house with an arrow pointing out and a coin. |
| `assets/ui-travel.png` | Travel to the property | A map pin with a dotted path and a small car. |
| `assets/ui-time-skip.png` | Skip time | A clock with a fast-forward arrow. |
| `assets/ui-settings.png` | Options | A gear with a small slider. |
| `assets/ui-back.png` | Back | A rounded left arrow. |
| `assets/ui-phone-app.png` | The phone app icon | A rounded square app tile: house silhouette over a sunset gradient, coin in the corner; this is the app's icon in the phone list. |

## 4. Upgrade icons (6, one per upgrade)

Icon set variant, 256x256, transparent.

| File | Upgrade | Prompt |
|---|---|---|
| `assets/up-alarm-basic.png` | Basic alarm | A small siren with one sound wave. |
| `assets/up-alarm-pro.png` | Pro alarm | A siren plus a camera dome, three sound waves. |
| `assets/up-garage.png` | Garage extension | A garage door half open with a plus sign. |
| `assets/up-storage.png` | Storage extension | A stack of crates and a shelf with a plus sign. |
| `assets/up-furnishing-basic.png` | Basic furnishing | A simple sofa and a lamp. |
| `assets/up-furnishing-premium.png` | Premium furnishing | A designer sofa, a chandelier and a framed picture, sparkle accent. |

## 5. Event notices (5, shown as a small banner when something happens)

Icon set variant, 256x256, transparent. Use red and amber accents for these.

| File | Event | Prompt |
|---|---|---|
| `assets/ev-burglary.png` | Burglary | A masked silhouette (no face) climbing through a window, crowbar. |
| `assets/ev-raid.png` | Police raid | A police light bar with a door ram. |
| `assets/ev-gang.png` | Gang attack | A broken window with a thrown brick and a spray-paint tag shape (no letters). |
| `assets/ev-weather.png` | Storm damage | A house with a lightning bolt and torn roof tiles flying off. |
| `assets/ev-complaint.png` | Neighbour complaint | A speech bubble with an exclamation mark above a small house, a fine slip beside it. |

## 6. Map pins and world markers

Icon set variant, 128x128, transparent, very simple (they are tiny on the map).

| File | Meaning | Prompt |
|---|---|---|
| `assets/pin-for-sale.png` | Property for sale | A teal map pin with a tiny house cut-out. |
| `assets/pin-owned.png` | Owned property | A gold map pin with a key cut-out. |
| `assets/pin-garage.png` | Garage / vehicle slot | A pink map pin with a car silhouette cut-out. |
| `assets/pin-boat.png` | Houseboat | A blue map pin with a boat silhouette cut-out. |

## 7. Backgrounds

Banner/background variant. They sit behind the menu and in the launcher page.

| File | Size | Prompt |
|---|---|---|
| `assets/bg-menu.jpg` | 1920x1080 | Soft blurred skyline at dusk with palm silhouettes, low contrast so text stays readable, empty center. |
| `assets/bg-night.jpg` | 1920x1080 | The same skyline at night, neon reflections on water, even lower contrast. |
| `assets/bg-paper.png` | 1024x1024, tileable | A faint paper-grain pattern with tiny pastel house outlines, seamless tile, very low contrast. |

## 8. Optional extras

- **Sticker pack (6, 512x512 transparent):** a smiling house character holding a key, a coin, a sold sign,
  a "keys!" gesture, a worried face in a storm, a sleeping house. Flat vector, no text.
- **Loading tip art (1920x1080):** a quiet street of villas with a golden glow; used behind short tips.
- **Trophy/milestone badges (6, 256x256):** first property, five properties, first sale with profit, a
  paid-off loan, a full garage, a year as landlord. Medal shapes with the matching icon inside.

## 9. After generating

1. Keep only your own generations; do not edit in anything from the game.
2. Save PNGs with transparency where marked; JPEG for the large backgrounds.
3. Keep the files under `assets/` with the names above; the mod reads them only when a loader exists, so
   adding files is safe.
4. If something looks off-style, regenerate with the style block plus "match the previous image's palette
   and line weight".
