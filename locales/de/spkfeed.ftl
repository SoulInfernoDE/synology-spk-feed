# Befehlszeile
cli-about = Paketquelle für das Synology-Paket-Zentrum, gespeist aus Forgejo, Gitea, GitHub oder einem Verzeichnis
cli-config = Konfigurationsdatei
cli-serve = Paketquelle betreiben (Standard)
cli-check = Konfiguration prüfen und beenden
cli-scan = Alle Quellen einmal einlesen und die gefundenen Pakete auflisten
cli-export = Einen Feed als statische Dateien schreiben (nur noarch-Pakete)
cli-export-feed = Kennung des Feeds, der exportiert wird
cli-export-out = Zielverzeichnis
cli-export-base = Öffentliche Adresse, unter der das Zielverzeichnis erreichbar sein wird
cli-export-beta = Beta-Versionen mit aufnehmen
cli-healthcheck = Prüfen, ob der lokale Server antwortet (für Container-Healthchecks)
cli-healthcheck-url = Diese Adresse statt des lokalen Health-Endpunkts prüfen
cli-gen-secret = Ein neues zufälliges Geheimnis für einen Feed-Pfad oder Webhook ausgeben
cli-ui-api = JSON-Schnittstelle für die Oberfläche des DSM-Pakets (von DSM als CGI gestartet)
check-ok = Konfiguration ist gültig: { $sources } Quellen, { $feeds } Feeds.

# Konfiguration
config-no-sources = Mindestens eine [[source]] ist nötig.
config-no-feeds = Mindestens ein [[feed]] ist nötig.
config-bad-source-id = Ungültige oder doppelte Quellen-Kennung: { $id }
config-bad-feed-id = Ungültige oder doppelte Feed-Kennung: { $id }
config-bad-feed-path = Ungültiger, reservierter oder doppelter Pfad: { $path }
config-unknown-source = Feed { $feed } verweist auf die unbekannte Quelle { $source }.
config-redirect-needs-public-url = Quelle { $id } nutzt download = "redirect", hat aber keine öffentliche Adresse.
config-bad-url = Ungültige Adresse: { $url }
config-bad-repo = Repository bitte als besitzer/name oder besitzer/* angeben: { $repo }
config-bad-token = Das Token enthält Zeichen, die in einem HTTP-Header nicht erlaubt sind.
config-bad-exclude-version = Eine ausgelassene Version muss als paket=version geschrieben werden, wahlweise mit einem * am Ende für eine Reihe (paket=0.1.9* lässt 0.1.90, 0.1.91 … aus): { $entry }
config-unknown-key = Unbekannter Schlüssel { $key } in einer [[source]] der Art { $kind }.
config-empty-secret = Die Geheimnis-Datei ist leer: { $path }
cache-dir-failed = Das Cache-Verzeichnis { $path } ist nicht nutzbar: { $error }
signing-key-failed = Der Signaturschlüssel kann nicht gelesen oder angelegt werden: { $error }

# Einlesen
index-refreshed = Index aktualisiert: { $count } Paketdateien in { $seconds } s.
index-source-failed = Quelle { $source } war nicht lesbar, ihre bisherigen Pakete bleiben: { $error }
index-file-failed = { $file } wird übersprungen: { $error }

index-unchanged = Nichts Neues in den Quellen.
index-source-recovered = Quelle { $source } ist wieder lesbar.
watch-failed = Änderungen an { $path } lassen sich nicht beobachten: { $error }
reload-done = Konfiguration neu geladen.
reload-failed = Die geänderte Konfiguration wird nicht verwendet, die bisherige bleibt aktiv: { $error }
reload-needs-restart = listen, tls, signing_key_file, cache.dir und cache.persist brauchen einen Neustart.
config-secret-folder = Geheimnisse dürfen nur aus den Ordnern für Geheimnisse kommen (SPKFEED_SECRETS_DIRS): { $path }
index-wrong-size = die Größe weicht von der Angabe der Quelle ab
index-too-large = größer als max_spk_bytes

# Hardening
http-changed = { $file } ist nicht mehr die geprüfte Datei. Der Download wurde abgebrochen.
index-wrong-hash = die SHA-256 weicht von der Angabe der Quelle ab
config-weak-secret = Ein Feed- oder Webhook-Geheimnis braucht mindestens 24 Buchstaben, Ziffern oder -_.~ (gen-secret erzeugt eines): { $path }
config-allow-proxy = allow_from von Feed { $feed } enthält einen vertrauten Proxy, damit wäre jeder dahinter zugelassen.
advice = Hinweis: { $text }
advice-plain-token = Quelle { $id } sendet ihr Token unverschlüsselt. Innerhalb eines Rechners in Ordnung, über ein Netz nicht.
advice-redirect = Quelle { $id } leitet Downloads weiter, spkfeed kann sie dann nicht prüfen.
advice-public = Alle Feeds sind öffentlich.
advice-wide-proxy = trusted_proxies enthält ein sehr großes Netz. Jeder darin kann Adressen fälschen.
advice-writable = Andere können { $path } ändern.
sandbox-active = Landlock-Sandbox aktiv.
sandbox-unavailable = Der Kernel bietet kein Landlock, es läuft ohne diese Sandbox.
sandbox-failed = Die Sandbox ließ sich nicht einrichten: { $error }

# Server
server-listening = Lausche auf { $address } ({ $tls }).
server-stopping = Wird beendet.
tls-load-failed = Das TLS-Zertifikat kann nicht geladen werden: { $error }
tls-reloaded = TLS-Zertifikat neu geladen.
http-not-found = Nicht gefunden.
http-method = Methode nicht erlaubt.
http-rate-limited = Zu viele Anfragen, bitte später erneut versuchen.
http-missing-params = Die Parameter arch und build sind nötig.
http-invalid-param = Ungültiger Parameter: { $name }
http-timeout = Die Anfrage hat zu lange gedauert.
http-bad-signature = Ungültige oder abgelaufene Signatur.
http-busy = Gerade laufen zu viele Downloads, bitte gleich erneut versuchen.
http-upstream = Das Paket konnte nicht aus seiner Quelle geholt werden.
http-upstream-failed = Ein Paket konnte nicht aus seiner Quelle geholt werden: { $error }
http-download = Download aus Feed { $feed }: { $file }
http-feed-served = Feed { $feed } für { $platform } (Build { $build }): { $count } Pakete

# Browser-Seite
page-title = Synology-Paketquelle
page-intro = Diese Adresse ist eine Paketquelle für das Synology-Paket-Zentrum:
page-steps = In DSM das Paket-Zentrum öffnen, dann Einstellungen, Paketquellen, Hinzufügen, und diese Adresse als Speicherort eintragen.
page-packages = Pakete
page-name = Name
page-version = Version
page-arch = Architektur

# Statischer Export
export-unknown-feed = Unbekannter Feed: { $feed }
export-skipped = { $count } Paketdateien wurden ausgelassen, weil sie keine noarch-Pakete für DSM 7 sind.
export-done = { $count } Pakete nach { $path } exportiert.

# Einrichtung ohne Konfigurationsdatei
setup-conflict = { $path } wird benutzt, aber zusätzlich sind diese Variablen gesetzt: { $names }. Bitte die Variablen oder die Datei entfernen, damit klar ist, welche Einstellungen gelten.
setup-missing = Es gibt keine Konfigurationsdatei, und { $name } ist nicht gesetzt. Die Variablen SPKFEED_* setzen (siehe README) oder eine Konfigurationsdatei bereitstellen.
setup-bad-flag = { $name } muss true oder false sein, nicht „{ $value }“.
setup-bad-kind = SPKFEED_SOURCE_KIND muss forgejo-releases, forgejo-packages, github-releases oder directory sein, nicht „{ $value }“.
setup-write-failed = { $path } lässt sich nicht schreiben: { $error }
setup-invalid = Die Variablen SPKFEED_* ergeben keine gültige Konfiguration: { $error }
setup-token-stored = Das Token aus SPKFEED_TOKEN liegt jetzt im Datenordner.
setup-token-variable = Bitte das Token aus den Container-Einstellungen nehmen: SPKFEED_TOKEN auf „-“ setzen (oder entfernen) und Container bzw. Projekt neu erstellen. Das gespeicherte Token bleibt in Gebrauch; diese Meldung erscheint, solange die Variable gesetzt ist. Ein neuer Wert in der Variable ersetzt das gespeicherte Token.
setup-feed-created = Für den privaten Feed wurde ein neues Geheimnis im Datenordner angelegt.
setup-feed-address = Adresse für das Paket-Zentrum: { $address }
setup-address-placeholder = http://NAS-ADRESSE:PORT
setup-storage-volume = { $path } liegt in einem Volume, das Docker selbst angelegt hat. Ein neuer Container bekommt ein neues: Feed-Adresse und gespeichertes Token sind dann weg. In den Container-Einstellungen einen Ordner für { $path } wählen.
setup-storage-container = { $path } ist kein eingebundener Ordner. Ein neuer Container beginnt leer: Feed-Adresse und gespeichertes Token sind dann weg. In den Container-Einstellungen einen Ordner für { $path } wählen.
privileges-threads = Root lässt sich nicht abgeben: Es laufen schon andere Threads.
privileges-folder = Der Datenordner { $path } lässt sich nicht vorbereiten: { $error }. Die Fähigkeiten CHOWN und FOWNER erlauben oder den Container mit dem Benutzer 65532:65532 starten und den Ordner von Hand diesem Benutzer geben.
privileges-not-folder = es ist kein Ordner
privileges-failed = Root lässt sich nicht abgeben ({ $error }). Die Fähigkeiten SETUID und SETGID erlauben oder den Container mit dem Benutzer 65532:65532 starten.
privileges-dropped = Läuft als Benutzer { $id }.
privileges-acl-group = Die DSM-Berechtigungen von { $path } lassen den Besitzer nicht hinein, deshalb nutzt spkfeed dafür die Gruppe { $group }, die dort lesen und schreiben darf.
privileges-acl = spkfeed darf nicht in { $path } schreiben, und die DSM-Berechtigungen nennen keine Gruppe mit Lese- und Schreibrecht. In der File Station unter Eigenschaften › Berechtigung des Ordners „Besitzer“ mit Lesen/Schreiben hinzufügen.
status-write-failed = Die Statusdatei { $path } lässt sich nicht schreiben: { $error }
