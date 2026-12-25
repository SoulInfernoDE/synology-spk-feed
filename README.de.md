<h1 align="center">SPK Feed für Synology DSM</h1>

<p align="center">
  <img src="assets/logo.svg" width="128" alt="SPK-Feed-Logo: ein offenes Paket, darüber Feed-Wellen">
</p>

<p align="center">
  <a href="README.md">English</a>
</p>

*Inoffizielles Projekt, nicht mit Synology Inc. verbunden oder von Synology unterstützt.*

Eine kleine, selbst betriebene **Paketquelle für das Synology-Paket-Zentrum**.
spkfeed holt SPK-Dateien von Orten, die du ohnehin nutzt: aus einer Forgejo-
oder Gitea-Paket-Registry, aus Forgejo-, Gitea- oder GitHub-Releases oder aus
einem einfachen Verzeichnis. Es bietet sie DSM so an, wie es SynoCommunity
tut. Jedes Gerät bekommt nur die Pakete, die zu seiner Architektur und
DSM-Version passen, und das Paket-Zentrum zeigt die Updates dafür von selbst an.

Es ist ein einzelnes statisches Programm ohne Datenbank. Es läuft als DSM-Paket
mit eigener App, als Docker-Container (zum Beispiel im Synology Container
Manager),
als systemd-Dienst in einem LXC-Container oder einer VM, oder es exportiert
einen statischen Feed für einen beliebigen Webspace.

## Warum spkfeed

- **In Rust geschrieben:** speichersicher und zu einem einzigen statischen
  Programm von etwa 11 MB übersetzt, das weder Interpreter noch eigenen
  Webserver oder Datenbank braucht. Klassische Paketserver wie spkrepo (Python
  und PostgreSQL) oder SSPKS (PHP) brauchen einen Interpreter und einen
  Webserver.
- **Schlank:** etwa 8 MB Arbeitsspeicher im Betrieb. Das Docker-Image ist zum
  Herunterladen etwa 5 MB groß, das DSM-Paket ebenfalls etwa 5 MB.
- **Flott:** Die Paketliste liegt im Arbeitsspeicher, eine Antwort des Feeds
  dauert deutlich unter einer Millisekunde (lokal gemessen etwa 0,3 ms).

## Für wen es gedacht ist

Für Entwickler und kleine Gruppen, deren SPKs schon irgendwo liegen, in einer
Paket-Registry, in Releases oder in einem Verzeichnis, und die davor nur noch
eine Paketquelle brauchen. spkfeed liest und filtert; es speichert keine Pakete,
nimmt keine an und prüft oder gibt keine frei. Wer Prüfungen, Uploads, Konten
oder eine Freigabe braucht, nimmt eine vollständige Paket-Registry wie Smart NAS
Depot vom selben Autor oder [spkrepo](https://github.com/SynoCommunity/spkrepo).

<p align="center">
  <a href="https://github.com/SoulInfernoDE/synology-nas-depot"><img src="assets/nas-depot.de.svg" width="400" alt="Smart NAS Depot: die vollständige Paket-Registry mit Prüfung und Freigabe"></a>
</p>

## Funktionen

- **Quellen:** Generic-Paket-Registry von Forgejo/Gitea, Release-Anhänge von
  Forgejo/Gitea, Release-Assets von GitHub (auch `besitzer/*`), lokales
  Verzeichnis (Papierkörbe und Verstecktes werden übersprungen). Mehrere Quellen lassen sich in einem Feed kombinieren.
- **Auswahl pro Gerät:** Die Architektur, die DSM meldet (zum Beispiel `geminilake`
  oder `rtd1296`), wird mit dem `arch` des Pakets abgeglichen (`noarch`, eine
  CPU-Familie wie `x86_64`/`aarch64` oder genaue Plattformen), dazu
  `os_min_ver`/`os_max_ver` und `model`. Jedes Paket wird in seiner neuesten
  passenden Version angeboten.
- **Beta-Kanal:** Als Beta gilt ein Paket, wenn es eine Vorabversion ist, in
  seiner INFO `beta="yes"` steht oder seine Quelle `beta = true` setzt. Geräte
  mit eingeschalteten Beta-Updates bekommen Beta-Versionen; pro Feed lässt sich
  auch festlegen, dass Beta-Versionen immer oder nie erscheinen.
- **Mehrsprachig:** `displayname_<sprache>`, `description_<sprache>` und
  `changelog_<sprache>` aus der INFO werden passend zur DSM-Sprache verwendet.
- **Private Feeds:** Das Paket-Zentrum kann sich nicht anmelden. Ein Feed kann
  deshalb ein geheimes Pfadstück tragen und auf Netze beschränkt werden
  (`allow_from`). Downloads laufen standardmäßig über spkfeed, das dahinter
  liegende System (zum Beispiel ein privater Git-Server) bleibt verborgen.
- **Live und leise:** Webhooks melden neue Pakete, geänderte Einstellungen gelten
  ohne Neustart. Ohne Neuigkeiten kein Plattenzugriff und keine Abfragen.
- **Statischer Export:** `spkfeed export` schreibt `packages.json`, die SPKs und
  die Icons für GitHub Pages, Codeberg Pages oder jeden Webspace (nur
  noarch-Pakete).

## So funktioniert es

```
 Paket-Zentrum ──GET /?arch=geminilake&build=90080&major=7&language=ger&…──▶ spkfeed
               ◀── {"packages":[{package, version, dname, desc, link, md5, …}]} ──┘
 Paket-Zentrum ──GET /_spkfeed/dl/<feed>/<id>/<datei>.spk?e=…&s=… ──────▶ spkfeed ──▶ Forgejo / GitHub / Verzeichnis
```

spkfeed listet die Dateien jeder Quelle, lädt jedes neue SPK einmal herunter,
liest `INFO` und die Icons aus dem Archiv, berechnet die MD5-Summe und legt das
Ergebnis im Cache ab. Neustarts und spätere Durchläufe holen nur geänderte
Dateien. Das genaue Format von Anfrage und Antwort, gemessen an DSM 7.4, steht
in [docs/protocol.de.md](docs/protocol.de.md).

## Live und leise

Solange sich nichts ändert, liest und schreibt spkfeed keine Datei, schreibt
nichts ins Log und fragt die Server dahinter nicht. Index, Icons und
Konfiguration liegen im Speicher, Pakete werden beim Durchströmen geprüft, und
Änderungen meldet der Kernel (inotify), statt dass nach ihnen gesucht wird.

| Ereignis | Was geschieht |
|---|---|
| Start | die Quellen werden einmal gelesen |
| Webhook | sie werden nach 3 Sekunden und noch einmal nach 2 und 10 Minuten gelesen (`recheck`), weil Dateien oft erst nach der Meldung eines Releases angehängt werden |
| Ein Gerät fragt, und der Index ist älter als `max_age` (1 Stunde) | sie werden einmal gelesen, egal wie viele Geräte fragen |
| Eine Quelle ließ sich nicht lesen, zum Beispiel weil das Netz noch nicht bereit ist | diese Quelle wird nach 30 Sekunden wieder gelesen, danach immer seltener, höchstens eine Stunde auseinander, bis sie antwortet |
| In einer Verzeichnisquelle ändert sich eine Datei | dieser Ordner wird gelesen |
| `config.toml`, ein Geheimnis oder Zertifikat ändert sich | es wird geprüft und übernommen. Ist es fehlerhaft, bleibt die laufende Konfiguration |
| *Index auffrischen* in der App des DSM-Pakets | alle Quellen werden sofort gelesen |
| `SIGHUP` (`docker kill -s HUP spkfeed`) | die Quellen werden gelesen und `config.toml` geprüft |

Ganz ohne Arbeit, solange es nichts Neues gibt: Webhooks und `max_age = "off"`.
Skripte können Neues selbst melden:

```sh
body='{}'; sig=$(printf %s "$body" | openssl dgst -sha256 -hmac "$SECRET" -r | cut -d' ' -f1)
curl -H "X-Forgejo-Signature: $sig" -d "$body" https://packages.example.com/hooks/refresh
```

In einen Container den Ordner von `config.toml` einhängen, nicht die einzelne
Datei. Viele Editoren ersetzen die Datei, und der Container sieht dann weiter die
alte. inotify meldet keine Änderungen, die andere Rechner auf Netzlaufwerken
machen; dort hilft `SIGHUP`. `listen`, die Pfade unter `tls`, `signing_key_file`,
`cache.dir` und `persist` brauchen einen Neustart. Docker führt seine eigene
Logdatei; Teile des Programms kann das Betriebssystem erneut lesen, wenn es sie
aus dem Speicher verdrängt hat.

## Als DSM-Paket

SPK Feed gibt es auch als natives Paket für DSM 7 auf x86_64, mit eigener App im
DSM-Hauptmenü. Ein kurzer Assistent richtet es ein, die Übersicht zeigt
Feed-Adresse und Pakete, das Protokoll, was passiert ist. Hell und dunkel,
Deutsch und Englisch.

![SPK-Feed-Übersicht](docs/screenshots/overview-de.png)

1. `SPKFeed-<version>-x86_64.spk` aus den Releases laden.
2. Paket-Zentrum › *Manuelle Installation*. DSM installiert Pakete anderer
   Herausgeber nur, wenn *Einstellungen › Allgemein › Vertrauensebene* das
   erlaubt.
3. SPK Feed im Hauptmenü öffnen. Der Assistent fragt nach der Quelle, prüft das
   Token sofort und markiert die Repositorys, deren Releases SPK-Dateien
   tragen, danach nach ein paar Optionen.
4. *In diesem Paket-Zentrum eintragen* trägt den Feed auf dieser NAS ein. Andere
   Geräte nutzen die Adresse aus der Übersicht.

![SPK-Feed-Assistent](docs/screenshots/setup-de.png)

Das Paket läuft als eigener Benutzer ohne root und lauscht auf Port 8095.
Einstellungen, Token und Feed-Geheimnis liegen im Datenordner des Pakets, den
DSM bei Updates von SPK Feed und von DSM selbst behält; die Feed-Adresse bleibt
also gleich, bis du im Reiter *Einstellungen* eine neue erzeugst. Nur DSM-Administratoren können die App öffnen und Einstellungen
ändern.

![SPK-Feed-Quellen](docs/screenshots/sources-de.png)

Quellen: Der Reiter *Quellen* zeigt jede Quelle mit ihren Repositorys; jede lässt
sich ändern oder entfernen, und weitere lassen sich hinzufügen, zum Beispiel ein
Forgejo- und ein GitHub-Konto nebeneinander. Jede Quelle behält ihr eigenes Token.
Lässt eine Quelle Releases nur deshalb aus, weil sie als Vorabversion markiert
sind, sagen Übersicht und Liste das und bieten an, Vorabversionen zu nutzen; der
Assistent schaltet sie selbst ein, wenn die gewählten Repositorys nur dort
SPK-Dateien haben. Ohne Token erlaubt GitHub 60 Anfragen pro Stunde: Der Assistent
prüft zuerst die zuletzt geänderten Repositorys und sagt, wenn die Grenze erreicht
ist. Optionen für den ganzen Feed stehen im Reiter *Einstellungen*.

Sofort: *Index auffrischen* in der Übersicht liest alle Quellen gleich, statt auf die
nächste Anfrage nach `max_age` zu warten, sagt, was neu ist, und lässt das
Paket-Zentrum derselben NAS den Feed neu lesen. Ohne Token zählt jeder Druck gegen
die 60 Anfragen, die GitHub pro Stunde erlaubt, eine oder mehr je Repository.

![Hinweise mit einem Knopf, der die Ursache behebt](docs/screenshots/help-de.png)

Paket-Zentrum: Es führt eine eigene Liste der Paketquellen und merkt sich deren
Antworten. Die Übersicht sagt, wenn der Feed dort fehlt, mit einer alten Adresse
eingetragen ist oder Beta-Versionen auf dieser NAS nicht ankommen, jeweils mit
einem Knopf, der das behebt. Nach einer Änderung lässt die App das Paket-Zentrum
derselben NAS den Feed neu lesen. Zeigen andere Geräte noch den alten Stand, dort
die Adresse unter *Einstellungen › Paketquellen* entfernen und neu eintragen.

Von außen: *Von außen erreichbar machen* in der Übersicht fragt nach einem Namen
deiner Domain, legt im Reverse Proxy von DSM eine Regel an (HTTPS auf Port 443 für
diesen Namen zu SPK Feed), macht `https://name` zur ersten Adresse des Feeds und
vertraut dem Reverse Proxy. Eine vorhandene Regel für den Namen, die woanders
hinführt, wird nie geändert. Ist
[Advanced DNS](https://github.com/SoulInfernoDE/synology-advanced-dns) ab 0.3.0
installiert, öffnet es sich danach mit eingetragenem Namen und bietet den
DNS-Eintrag, die DNS-Rebind-Ausnahme und die Portfreigabe einer FRITZ!Box an; dort
passiert nichts, bevor du bestätigst. Ohne Advanced DNS richtest du DNS-Eintrag
und Weiterleitung von Port 443 zur NAS selbst ein. Ein passendes Zertifikat für
den Namen wählst du in DSM unter Systemsteuerung › Sicherheit › Zertifikat ›
Einstellungen.

Updates: Enthält die Quelle auch die Releases von SPK Feed selbst, bietet das
Paket-Zentrum neue Versionen wie bei jedem anderen Paket an. Sonst installierst
du ein neues SPK auf dieselbe Weise von Hand; dabei geht nichts verloren.

## Schnellstart mit Docker

```sh
mkdir -p spkfeed/config spkfeed/secrets spkfeed/cache && cd spkfeed
cp /pfad/zu/spkfeed/config.example.toml config/config.toml        # anpassen
cp /pfad/zu/spkfeed/deploy/docker/compose.yaml compose.yaml
printf '%s' 'LESE_TOKEN' > secrets/source_token
docker run --rm spkfeed gen-secret > secrets/webhook_secret
docker run --rm spkfeed gen-secret > secrets/private_feed
chmod 600 secrets/*
sudo chown -R 65532:65532 cache secrets   # unter diesem Benutzer läuft der Container
docker compose up -d
```

Das Image baust du im Quellverzeichnis mit `docker build -t spkfeed .`. Es
basiert auf `scratch` und enthält nur das Programm und die CA-Zertifikate. Mit
der Compose-Datei läuft es als Benutzer ohne Rechte mit schreibgeschütztem
Wurzeldateisystem.

## Synology Container Manager ohne Konfigurationsdatei

spkfeed lässt sich auch vollständig in den Dialogen des Container Managers
einrichten, ohne SSH und ohne Dateien. Eine Quelle und ein Feed werden dann
über Variablen beschrieben; Token und Feed-Geheimnis liegen im Datenordner.

1. Image holen: die Registry unter Registrierung › Einstellungen hinzufügen und
   `spkfeed` herunterladen, oder die Image-Datei unter Image › Aktion ›
   Importieren laden.
2. Container › Erstellen, das Image wählen.
3. **Port:** den Container-Port `8080` auf einen freien Port der NAS legen, zum
   Beispiel `8085`.
4. **Ordner (Pflicht):** einen Ordner hinzufügen, zum Beispiel `docker/spkfeed`,
   eingebunden unter `/var/cache/spkfeed`. Ohne ihn legt Docker ein eigenes
   Volume an, und die Feed-Adresse ändert sich mit dem nächsten neuen Container
   (das Log warnt davor).
5. **Variablen:** Das Image bringt sie mit `-` mit, das heißt „nicht gesetzt“.
   Den Strich in `SPKFEED_SOURCE_URL`, `SPKFEED_REPOS` und `SPKFEED_TOKEN`
   ersetzen, und in `SPKFEED_PUBLIC_URL`, wenn Geräte spkfeed unter einem Namen
   erreichen.
6. Den Container starten. Im Log steht die Zeile *Adresse für das
   Paket-Zentrum*: Diese Adresse im Paket-Zentrum eintragen.

Beim ersten Start kopiert spkfeed das Token in den Datenordner. Danach darf
`SPKFEED_TOKEN` wieder auf `-` stehen oder entfernt werden; lässt der Container
Manager das nicht zu, den Container löschen und mit demselben Ordner neu
anlegen. Dabei geht nichts verloren: Token, Feed-Adresse und Signaturschlüssel
bleiben im Ordner. Ein neuer Wert in `SPKFEED_TOKEN` ersetzt das gespeicherte
Token.

| Variable | Bedeutung | Standard |
|---|---|---|
| `SPKFEED_SOURCE_KIND` | `forgejo-releases`, `forgejo-packages`, `github-releases` oder `directory` | `forgejo-releases` |
| `SPKFEED_SOURCE_URL` | Adresse von Forgejo oder Gitea; bei GitHub Enterprise dessen API-Adresse | – |
| `SPKFEED_REPOS` | Repositorys, mit Komma oder Leerzeichen getrennt: `besitzer/name` oder `besitzer/*` | – |
| `SPKFEED_OWNER` | Besitzer der Paket-Registry (`forgejo-packages`) | – |
| `SPKFEED_SOURCE_PATH` | Ordner mit SPK-Dateien im Container (`directory`) | – |
| `SPKFEED_TOKEN` | Token nur zum Lesen; liegt nach dem ersten Start im Datenordner | – |
| `SPKFEED_PRERELEASES` | Auch Releases nutzen, die als Vorabversion markiert sind | `false` |
| `SPKFEED_PRIVATE` | Feed unter `/private/<geheimnis>`; `false` macht ihn öffentlich unter `/` | `true` |
| `SPKFEED_BETA` | Beta-Versionen: `channel`, `always` oder `never` | `channel` |
| `SPKFEED_PUBLIC_URL` | Adressen, unter denen Geräte spkfeed erreichen, mit Komma getrennt | – |
| `SPKFEED_TRUSTED_PROXIES` | Netze von Reverse Proxys, deren weitergereichten Adressen vertraut wird | – |
| `SPKFEED_EXCLUDE_VERSIONS` | Versionen, die nie angeboten werden, als `paket=version`, mit Leerzeichen getrennt, z. B. eine Testversion mit höherer Nummer. Ein `*` am Ende lässt eine Reihe aus: `AdvancedACME=0.1.9*` erfasst 0.1.90, 0.1.91, 0.1.900 …, aber nicht 0.1.9 | – |
| `SPKFEED_MAX_AGE` | Quellen neu lesen, wenn ein Gerät fragt und der Index älter ist | `1h` |
| `SPKFEED_LISTEN` | Adresse und Port im Container | `0.0.0.0:8080` |
| `SPKFEED_LANGUAGE` | Sprache des Logs: `en` oder `de` | Umgebung |

Gibt es eine Konfigurationsdatei, gilt sie, und spkfeed startet nicht, wenn eine
dieser Variablen (außer `SPKFEED_LANGUAGE`) auf etwas anderes als `-` oder ihren
Standard gesetzt ist. So ist immer klar, welche Einstellungen gelten.

In einem Container übernimmt spkfeed als root nur den Datenordner (`0700`,
Benutzer 65532) und gibt root danach endgültig ab, bevor es irgendetwas anderes
tut. Manche DSM-Versionen behalten auch dann die Berechtigungen eines in der
File Station angelegten Ordners; spkfeed behält dann eine Gruppe, die dort lesen
und schreiben darf (meist `administrators`), und meldet das im Log. Im Container
erreicht diese Gruppe nur die eingebundenen Ordner. Mit `user: "65532:65532"` wie in der Compose-Datei startet es gleich ohne
Rechte.

## Betrieb hinter einem Reverse Proxy

1. **Quelle:** die SPKs in eine Paket-Registry oder als Release hochladen und,
   falls die Quelle privat ist, für spkfeed ein Lese-Token anlegen.
2. **Container:** als Vorlage dienen
   [deploy/docker/compose.yaml](deploy/docker/compose.yaml) und
   [config.example.toml](config.example.toml). Der Container muss die `base_url`
   der Quelle erreichen.
3. **HTTPS:** ein Reverse Proxy mit gültigem Zertifikat leitet
   `https://packages.example.com` an Port 8085 weiter. Seine Adresse, wie der
   Container sie sieht (oft das Gateway des Docker-Netzes), gehört in
   `trusted_proxies`, damit die Grenzen pro Client gelten und nicht pro Proxy.
4. **Webhook (optional):** in der Quelle einen Webhook auf
   `https://packages.example.com/hooks/refresh` mit dem Geheimnis aus
   `secrets/webhook_secret` für Paket- und Release-Ereignisse anlegen.

Auf einer Synology-NAS sind die Schritte 2 und 3 der Container Manager und der
Reverse Proxy im Anmeldeportal der Systemsteuerung. Dort ist das noch nicht
getestet.

## Pakete veröffentlichen

Generic-Registry von Forgejo oder Gitea:

```sh
curl --user BENUTZER:TOKEN --upload-file meinpaket-1.2.0-1-noarch.spk \
  https://forgejo.example.com/api/packages/example-org/generic/meinpaket/1.2.0-1/meinpaket-1.2.0-1-noarch.spk
```

Pro SPK-Version eine Paketversion verwenden. Builds für verschiedene
Architekturen kommen als mehrere Dateien in dieselbe Version. Bei
Release-Quellen die `.spk`-Dateien an ein Release hängen.

Für `besitzer/*` genügt ein Token mit `read:repository`. Mit `read:organization`
oder `read:user` dazu fragt spkfeed direkt nach den Repositorys des Besitzers,
statt alle zu durchsuchen, die das Token sehen darf. Pakete aus der
Generic-Registry brauchen `read:package`.

## Die Quelle in DSM eintragen

Paket-Zentrum › Einstellungen › Paketquellen › Hinzufügen, beliebiger Name,
Speicherort `https://packages.example.com/` (für einen privaten Feed
`https://packages.example.com/private/<geheimnis>`). DSM 7 zeigt bei jedem Paket,
das nicht von Synology stammt, einen Hinweis; das ist eine Regel von DSM und
lässt sich auch durch Signieren nicht umgehen. Öffnest du die Adresse im
Browser, bekommst du eine kurze Seite mit diesen Schritten und den angebotenen
Paketen.

## Als Dienst (LXC, VM, direkt auf dem Rechner)

`packaging/build-deb.sh` baut aus dem statischen Programm (`docker build --target
binary -o out .`) ein `.deb`. Es installiert `/usr/bin/spkfeed` und eine
gehärtete systemd-Unit (`DynamicUser`, `ProtectSystem=strict`, keine
Capabilities, Systemaufruf-Filter). `/usr/share/doc/spkfeed/config.example.toml`
nach `/etc/spkfeed/config.toml` kopieren und mit `systemctl enable --now spkfeed`
starten.

## Statischer Export

```sh
spkfeed export --feed public --out site --base-url https://example.github.io/spk
```

Eine statische Datei sieht nicht, welches Gerät fragt. Exportiert werden darum
nur `noarch`-Pakete für DSM 7, jeweils in der neuesten Version mit englischen
Texten. Als Speicherort in DSM gilt dann `https://example.github.io/spk/packages.json`.

## Sicherheit

- **Keine Uploads, keine Verwaltungsoberfläche:** spkfeed liest nur.
  Veröffentlicht wird im System dahinter, mit dessen eigener Zugriffskontrolle.
- **Geheimnisse nur aus Dateien in festen Ordnern** (`/run/secrets`,
  `/run/credentials`, `/etc/spkfeed/secrets` oder `SPKFEED_SECRETS_DIRS`). Eine
  geänderte Konfiguration kann also keine andere Datei verschicken. Tokens landen
  nie im Log; Adressen im Log verlieren ihren Query-Teil.
- **Signierte, ablaufende Links** (HMAC-SHA256) für Downloads und Icons, an den
  Feed gebunden. Der Signaturschlüssel entsteht beim ersten Start (`0600`).
- **Private Feeds** vergleichen ihr Geheimnis in konstanter Zeit und antworten
  bei falschem Geheimnis oder falschem Netz wie bei einem unbekannten Pfad.
- **Grenzen:** Anfragen pro Client-Adresse (IPv6 pro /64), gleichzeitige
  Downloads, Größe des Anfrage-Inhalts, Timeout für die Header,
  HTTP/2-Stream-Grenzen, maximale SPK-Größe. SPKs werden im Speicher gelesen,
  mit begrenzter Zahl und Größe der Einträge, und nie auf die Platte entpackt.
- **`X-Forwarded-For`** wird nur von `trusted_proxies` übernommen.
- **Die App des DSM-Pakets** beantwortet nur POST-Anfragen angemeldeter
  DSM-Administratoren, wie DSM selbst bestätigt, und nur mit einem Header, den
  andere Seiten nicht senden können. Ein Token wird angenommen und gespeichert,
  nie zurückgeschickt.
- **HTTP-Header:** strenge `Content-Security-Policy`, `nosniff`,
  `X-Frame-Options`, `Referrer-Policy`, auf Wunsch HSTS. TLS über rustls (nur
  TLS 1.2 und 1.3); geänderte Zertifikate werden neu geladen.
- **Lieferkette:** `#![forbid(unsafe_code)]`, festgeschriebene Abhängigkeiten,
  `cargo deny check` und `cargo audit` ohne bekannte Schwachstellen zum Zeitpunkt des Releases.
- **Zuschaltbar:** `SPKFEED_SANDBOX=landlock` begrenzt Dateizugriffe über den
  Kernel. Ab Werk aus, weil es noch auf keinem Kernel mit Landlock getestet ist.
- **Container:** `scratch`-Image, ohne Root (oder nur, bis der Datenordner
  vorbereitet ist), schreibgeschützte Wurzel, `cap_drop: ALL`,
  `no-new-privileges`, Speicher- und Prozessgrenzen.

- **Fehleranalyse:** [docs/fmea.de.md](docs/fmea.de.md) nennt, was schiefgehen
  kann, die Maßnahme dagegen, den Test dazu und die verbleibenden Risiken.

Was spkfeed nicht lösen kann: Das Geheimnis eines privaten Feeds ist Teil seiner
Adresse. Also das Zugriffslog eines Reverse Proxys dafür abschalten oder den Feed
mit `allow_from` verbinden. Der Reverse Proxy von Synology DSM (gemessen mit DSM
7.4.1) führt kein Zugriffslog; nur wenn spkfeed nicht antwortet, hält sein
Fehlerlog (`/var/log/nginx/error.log`, nur für root lesbar) die ganze Adresse fest. Und spkfeed vertraut seinen Quellen. Wer dort
veröffentlichen darf, veröffentlicht für deine Geräte: Zwei-Faktor-Anmeldung,
wenige Schreibrechte, und die vertrauenswürdigste Quelle zuerst, denn ein
Paketname gehört der ersten Quelle, die ihn hat.

Sicherheitsprobleme bitte vertraulich an den Maintainer melden statt in einem
öffentlichen Issue.

## Entwicklung

```sh
cargo test                 # Unit-Tests und ein Ende-zu-Ende-Test gegen ein nachgebautes Forgejo
cargo clippy --all-targets
cargo deny check && cargo audit
```

Die Programmtexte liegen in `locales/<sprache>/spkfeed.ftl` (Fluent); Englisch
ist die Basis und die Rückfallsprache.

## Lizenz

GPL-3.0-or-later, siehe [LICENSE](LICENSE).

Synology, DSM und Paket-Zentrum (Package Center) sind Marken der Synology Inc.
Dieses Projekt ist nicht mit der Synology Inc. verbunden.
