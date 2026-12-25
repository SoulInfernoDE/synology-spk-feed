# Protokoll des Paket-Zentrums

[English](protocol.md)

Was das Paket-Zentrum von DSM 7 an eine fremde Paketquelle schickt und was es
zurück erwartet. Gemessen an DSM 7.4.1-90080; die Antwort folgt dem spkrepo von
SynoCommunity, das DSM seit Jahren annimmt.

## Anfrage

Das Paket-Zentrum ruft den eingetragenen Speicherort per **GET** ab und behält
dessen Pfad bei. Einfaches HTTP wird angenommen; HTTPS ist empfohlen. Beispiel
(Virtual DSM):

```
GET /feed?package_update_channel=beta&unique=synology_kvmx64_virtualdsm&build=90080&language=enu&major=7&micro=1&arch=kvmx64&minor=4&timezone=UTC&nano=0
User-Agent: synology_kvmx64_virtualdsm DSM7.4-90080 (package)
Accept-Encoding: deflate, gzip
```

| Parameter | Bedeutung |
|---|---|
| `arch` | Name der Plattform, zum Beispiel `geminilake`, `apollolake`, `rtd1296`, `kvmx64`. Keine CPU-Familie. |
| `build` | DSM-Build, zum Beispiel `90080`. |
| `major`, `minor`, `micro`, `nano` | DSM-Version, zum Beispiel 7.4.1. |
| `language` | DSM-Sprache in drei Buchstaben, zum Beispiel `enu`, `ger`, `fre`. |
| `unique` | `synology_<plattform>_<modell>`, zum Beispiel `synology_geminilake_920+`. Ob DSM das `+` kodiert (`%2B`), wurde nicht beobachtet, spkfeed nimmt beides an. |
| `package_update_channel` | `beta`, wenn im Paket-Zentrum Beta-Updates eingeschaltet sind. |
| `timezone`, `group_id` | Braucht spkfeed nicht. |

spkfeed nimmt dieselben Felder auch als POST-Formular an; beobachtet wurde nur GET.

## Antwort

`Content-Type: application/json`, ein Objekt mit der Liste `packages` (bei DSM 7
ohne `keyrings`). Die Antwort enthält kein Architektur-Feld, der Server muss
also selbst nach `arch` filtern.

```json
{"packages": [{
  "package": "demo", "version": "1.0.0-1",
  "dname": "Demo", "desc": "Übersetzte Beschreibung",
  "link": "https://…/demo-1.0.0-1-noarch.spk", "size": 20480, "md5": "…",
  "thumbnail": ["https://…/72.png", "https://…/256.png"],
  "thumbnail_retina": ["https://…/256.png", "https://…/256.png"],
  "snapshot": [], "price": 0, "download_count": 0, "recent_download_count": 0,
  "qinst": true, "qupgrade": true, "qstart": true,
  "deppkgs": null, "conflictpkgs": null, "depsers": null,
  "maintainer": "…", "maintainer_url": "…", "changelog": "…"
}]}
```

Das Paket-Zentrum lädt `thumbnail` nicht selbst. Es fragt auf der NAS
`SYNO.Core.Package.Thumb.Server` `get` mit Name, Version und Link, und DSM holt das
Bild nur, wenn der Link dem in seiner gespeicherten Liste gleicht; sonst antwortet es
mit seiner eigenen Einkaufstasche, ohne den Server zu fragen. Links der Logos dürfen
sich deshalb zwischen zwei Antworten nicht ändern. Das Logo des installierten Pakets
nimmt das Paket-Zentrum nur, solange die installierte Version die angebotene ist;
steht ein Update an, fragt es nach dem Logo aus der Liste, wie bei nicht
installierten Paketen.

spkfeed sendet kein Feld `beta`. DSM 7.4 legt Pakete anderer Quellen mit
`"beta": true` unter `beta_packages` von `SYNO.Core.Package.Server` `list` ab,
und die Oberfläche des Paket-Zentrums sieht dort nicht nach: Ein installiertes
Paket zeigt dann „Update verfügbar“, sein Knopf öffnet es aber nur. Welche
Geräte Beta-Versionen bekommen, entscheidet stattdessen die Einstellung `beta`
des Feeds.

DSM liest `conflictpkgs`/`deppkgs` im Textformat der INFO
(`"PaketA PaketB>=1.0"`). `qinst`/`qupgrade` sollten false sein, wenn das SPK eine
`LICENSE` oder einen Installations- bzw. Update-Assistenten enthält.

## Ablauf der Installation

Was das Paket-Zentrum nach einem Klick auf Installieren tut (aus `PkgManApp.js`):

1. `SYNO.Core.Package.Installation` `install` (oder `upgrade`) mit `name`, `url`
   (dem `link`), `checksum` (der `md5`), `filesize`, `is_syno=false`,
   `blqinst=false`. DSM lädt die Datei in eine temporäre Aufgabe
   `@SYNOPKG_DOWNLOAD_<paket>`. Ob sie eine falsche Größe oder MD5 ablehnt, wurde nicht getestet.
2. `SYNO.Core.Package.Installation.Download` `check` mit dieser Aufgaben-ID. Bei
   einem fremden SPK kommt `codesign_error: 4532` zurück, und das Paket-Zentrum
   bittet um Zustimmung.
3. Erneut `install` (oder `upgrade`) mit `path` (der heruntergeladenen Datei),
   `volume_path`, `check_codesign=false`, `force=true`.

Eine Schnellinstallation (`blqinst=true`) eines fremden SPK scheitert mit Fehler
289, „spk is not from synology“. DSM 7 verlangt bei Paketen, die Synology nicht
signiert hat, immer die Zustimmung des Benutzers; eine Signatur mit eigenem
Schlüssel ändert daran nichts.
