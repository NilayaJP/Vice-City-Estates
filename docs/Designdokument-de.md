# Vice City Estates – Designdokument

Immobilien-Mod für GTA VI (Konzept, Stand: Dezember 2026)

---

## 1. Überblick

**Vision:** Ein vollständiges Immobiliensystem für das Endgame von GTA VI. Der Spieler kauft, bezieht, richtet ein, baut aus, vermietet und verkauft Immobilien. Jede Immobilie hat einen spielerischen Nutzen und ist nicht nur ein Preisschild.

**Problem, das der Mod löst:**
- Im Endgame gibt es kaum Möglichkeiten, Geld auszugeben (laut Spielerberichten nur Garagen und Lagerplätze, keine Häuser, Villen, Geschäfte, Boote oder Flugzeuge).
- Es gibt nur ein Safehouse zum Speichern und Zeitvorspulen.
- Eine Menü-Funktion zum Zeitüberspringen fehlt.

**Zielgruppe:** Spieler, die nach der Story weiterspielen wollen und Geld, aber keinen Verwendungszweck haben.



---

## 3. Kernschleife

1. Immobilie finden (Verkaufsschild in der Welt, Makler-App, Handy-Website)
2. Besichtigen: Preis und Zustand prüfen
3. Kaufen oder finanzieren
4. Einrichten, renovieren, ausbauen
5. Nutzen: speichern, Zeit überspringen, Fahrzeuge und Waffen lagern, Besuch empfangen
6. Optional: vermieten oder weiterverkaufen

---

## 4. Immobilientypen

| Typ | Preisklasse | Besonderheit |
|---|---|---|
| Apartment / Loft | niedrig | zentral, wenig Platz, kleine Garage |
| Strandhaus / Bungalow | mittel | Wasserzugang, mittlere Garage |
| Villa | hoch | großes Grundstück, Pool, große Garage |
| Penthouse | sehr hoch | Skyline-Blick, Heli-Landeplatz |
| Hausboot / Marina-Liegeplatz | mittel bis hoch | Bootsstellplatz, Lage am Wasser |
| Renovierungsobjekt | niedrig | heruntergekommen, gut zum Weiterverkauf |

---

## 5. Funktionen einer Immobilie

- **Speichern und Zeit überspringen.** Löst das Problem mit dem einzigen Safehouse. Zeitüberspringen wählt eine Zieluhrzeit.
- **Garage.** Kapazität je nach Typ (z. B. 2 bis 20 Fahrzeuge), Tuning-Zugriff.
- **Lager.** Waffen, Beute, Kleidung.
- **Schnellreise.** Von jeder eigenen Immobilie zu jeder anderen.
- **Erholung.** Besserer Schlaf-Bonus als in Notunterkünften (mildert die Müdigkeits-Vignette).
- **Besuch.** Partnerfigur, Freunde und NPCs kommen vorbei, angebunden an das Beziehungssystem des Spiels.

---

## 6. Wirtschaftssystem

**Einnahmen**
- Verkaufserlös
- Mieteinnahmen (optional)

**Ausgaben**
- Kaufpreis, optional mit Anzahlung und Finanzierung
- Monatliche Nebenkosten und Grundsteuer
- Renovierung, Möbel, Dekoration, Sicherheitstechnik
- Versicherung (Einbruch, Sturmschäden)

**Marktmechanik**
- Wertentwicklung je Stadtviertel (Aufwertung, Abwertung)
- Spekulation: kaufen, renovieren, verkaufen
- Preise skalieren mit dem Spielfortschritt, um Inflation durch Endgame-Geld abzufangen

---

## 7. Ereignisse (Zufall und Konsequenzen)

| Ereignis | Auslöser | Folge |
|---|---|---|
| Einbruch | Keine Alarmanlage, viele wertvolle Lagergüter | Verlust von Besitz |
| Polizei-Razzia | Hohe Fahndungsstufe, bekannter Wohnsitz | Durchsuchung, Beschlagnahme |
| Banden-Angriff | Immobilie in Rivalengebiet | Verteidigungs-Szenario, Schaden |
| Wetterschaden | Hurrikan, Küstenlage | Reparaturkosten |
| Nachbarbeschwerde | Lärm, auffälliges Verhalten | Strafe oder Wertverlust |

Jedes Ereignis ist ein eigenes Modul, einzeln abschaltbar.

---

## 8. Technische Architektur

### 8.1 Module

- **Core:** Immobilien-Datenbank, Besitzstatus, Preislogik
- **Economy:** Einnahmen, Ausgaben, Marktentwicklung, Finanzierung
- **World:** Verkaufsschilder, Eintritt und Verlassen von Interiors, Fahrzeug-Spawns
- **Interior:** Möbel-Platzierung, Renovierungsstufen
- **Events:** Einbruch, Razzia, Rivalen, Wetter
- **UI:** Handy-App (Karte, Filter, Angebote, Verwaltung)
- **Persistence:** Eigene Speicherdatei

### 8.2 Datenmodell (Entwurf)

```json
{
  "id": "vc_beach_bungalow_03",
  "type": "beach_house",
  "district": "ocean_view",
  "basePrice": 1250000,
  "condition": 0.7,
  "garageSlots": 4,
  "storageSlots": 60,
  "features": ["pool", "alarm_basic"],
  "owned": false,
  "upgrades": [],
  "tenant": null
}
```

Besitz- und Fortschrittsdaten liegen in einer separaten Datei neben dem Spielstand, damit der Original-Spielstand unangetastet bleibt.

### 8.3 Schnittstellen (abhängig von der späteren Modding-API)

- Hook für „Spieler betritt/verlässt Bereich"
- Hook für Speichern, Zeit überspringen und Uhrzeit setzen
- Hook für Fahrzeug-Spawn und Fahrzeug-Persistenz
- Hook für Handy-UI oder eigene Overlay-UI
- Zugriff auf das Fahndungs- und Beziehungssystem (für Razzien und Besuch)

---

## 9. UI-Konzept

**Handy-App „Estates"**
- Kartenansicht mit Angeboten und eigenen Immobilien
- Filter: Preis, Typ, Viertel, Zustand
- Detailseite: Fotos oder Beschreibung, Ausstattung, Kosten pro Monat
- Verwaltung: Upgrades, Mieter, Versicherung, Verkauf
- Finanzübersicht: Einnahmen und Ausgaben nach Monat

---

## 10. Meilensteine

| # | Meilenstein | Ergebnis |
|---|---|---|
| 1 | Prototyp | Eine Immobilie kaufen, speichern, Zeit überspringen |
| 2 | Vertikaler Schnitt | Fünf Immobilien, Garage, Lager, Schnellreise, Handy-UI |
| 3 | Wirtschaft | Nebenkosten, Finanzierung, Wertentwicklung, Verkauf |
| 4 | Einrichtung | Möbel-Platzierung, Renovierung |
| 5 | Ereignisse | Einbruch, Razzia, Rivalen, Wetter |
| 6 | Politur | Mehr Immobilien, Texte, Balancing, Konfigurationsoptionen |

**Reihenfolge-Prinzip:** Zuerst alles, was das Kernproblem löst (Meilenstein 1 und 2), danach Tiefe und Abwechslung.

---

## 11. Konfigurationsoptionen (für Spieler)

- Preisfaktor und Nebenkosten (Aus bis Hoch)
- Ereignisse einzeln ein- oder ausschalten
- Zeitüberspringen: Schrittweite und Einschränkungen
- UI-Größe und Sprache

---

## 12. Offene Fragen

- Welche Modding-API und Skriptsprache wird es offiziell geben?
- Dürfen bestehende Innenräume wiederverwendet werden?
- Welche Immobilien-Features liefert Rockstar eventuell selbst nach?
- Wie werden Mod-Daten bei Spielupdates versioniert und migriert?
- Wie wird mit Ultimate-Edition-Inhalten umgegangen (nicht nachbauen, nur eigene Inhalte)?

---

## 13. Qualitätskriterien

- Spielstand-Sicherheit: Mod darf den Originalspielstand nicht beschädigen
- Performance: Keine spürbaren FPS-Einbußen
- Kompatibilität: Läuft neben anderen Mods (z. B. Performance-, UI-Mods)
- Deinstallierbar ohne Datenverlust

