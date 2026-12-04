# Fehlermöglichkeits- und Einflussanalyse (FMEA)

[English](fmea.md)

Erzeugt aus `fmea.toml`. B Bedeutung, A Auftreten, E Entdeckung (1 gut bis 10 schlecht), RPZ ist ihr Produkt. Die Zahlen sind Schätzungen des Autors, keine Messwerte. Jeder genannte Test existiert und läuft mit `cargo test`.

## Verbleibende Risiken

- **A5** (RPZ 140): Feed-Geheimnis landet im Log eines Reverse Proxys. Dokumentiert: Zugriffslog abschalten oder mit allow_from verbinden. Der Reverse Proxy von DSM protokolliert keine Zugriffe, nur Fehler, wenn spkfeed nicht antwortet (Datei für root). In spkfeed nicht lösbar.
- **P6** (RPZ 189): Konto am Server dahinter wird übernommen und veröffentlicht ein bösartiges Paket. Dokumentiert: Zwei-Faktor-Anmeldung, wenige Schreibrechte, eigene Quelle je Vertrauensstufe. Eine Signaturprüfung gehört noch nicht zu spkfeed.
- **P7** (RPZ 72): Downloads im Umleitungsmodus werden nicht geprüft. Ab Werk aus; `check` weist darauf hin.
- **S3** (RPZ 63): Token geht unverschlüsselt übers Netz. `check` weist darauf hin; innerhalb eines Rechners in Ordnung.
- **S7** (RPZ 84): Feed-Adresse samt Geheimnis steht im Container-Log. Nur ohne Konfigurationsdatei; das Log ist nur für Administratoren, die den Ordner ohnehin lesen könnten.
- **V10** (RPZ 90): Kein Ordner für die Daten gewählt. Warnung im Log bei jedem Start (setup::mountinfo_tells_volumes_folders_and_the_container_apart); die README nennt den Ordner Pflicht.
- **V11** (RPZ 28): Ein Update des DSM-Pakets oder von DSM verliert die Einstellungen. Einstellungen, Token, Feed-Geheimnis und Cache liegen im var-Ordner des Pakets, den DSM behält; Fehlendes wird angelegt, Vorhandenes nie ersetzt. Gemessen in Virtual DSM 7.4.1 (Update über den eigenen Feed, Neustart), nicht mit einem DSM-Versionsupdate.
- **L1** (RPZ 108): Abhängigkeit ist kompromittiert. Feste Versionen, cargo deny und cargo audit, festgelegtes Build-Image. Noch kein Nachweis reproduzierbarer Builds.
- **L2** (RPZ 64): Lücke in spkfeed wird genutzt, um den Rest des Rechners zu erreichen. Kein unsicherer Code, Container ohne Root (oder root nur, bis der Datenordner vorbereitet ist, siehe S8), Rechte und beschreibbare Dateien; gehärtete systemd-Unit. Landlock ist zuschaltbar, bisher ungetestet.

## Zugriff

| | Fehler | Folge | Ursache | Maßnahme | B·A·E vorher | nachher | Tests |
|---|---|---|---|---|---|---|---|
| A1 | Gefälschte Client-Adresse öffnet einen beschränkten Feed | Fremde sehen und laden private Pakete | Unlesbare Teile von X-Forwarded-For wurden übersprungen, oder der Proxy selbst ist zugelassen | Beim ersten unlesbaren Teil ist Schluss; allow_from darf keinen Proxy enthalten | 9·5·8 = 360 | 9·1·2 = 18 | `security::forged_addresses_do_not_open_a_feed` `config::allow_from_must_not_contain_a_proxy` `server::reads_forwarded_addresses` |
| A2 | Geheimnis eines privaten Feeds wird erraten | Fremde laden private Pakete | Kurzes Geheimnis, verschiedene Antworten, keine Grenze | Mindestens 24 Zeichen, gleiche Antwort wie bei unbekanntem Pfad, Vergleich in konstanter Zeit, Ratenbegrenzung | 8·4·6 = 192 | 8·2·2 = 32 | `security::a_private_feed_looks_like_nothing` `security::guessing_is_slowed_down` `security::weak_secrets_are_refused` `sign::compares_secrets` |
| A3 | Downloadlink wird gefälscht oder ewig benutzt | Zugriff ohne den Feed | Erratbare Links | HMAC-SHA256 mit Ablauf, an Feed und Datei gebunden; Regeln des Feeds werden erneut geprüft | 7·4·5 = 140 | 7·1·2 = 14 | `sign::signatures_verify_and_expire` `end_to_end::serves_feed_downloads_and_icons` |
| A4 | Fremde lösen Einlesen aus | Last auf dem Server dahinter | Offener Webhook | HMAC-Signatur, Ratenbegrenzung, mehrere Aufrufe ergeben ein Einlesen | 5·4·4 = 80 | 5·1·2 = 10 | `sign::webhook_signatures` `end_to_end::serves_feed_downloads_and_icons` |
| A5 | Feed-Geheimnis landet im Log eines Reverse Proxys | Fremde laden private Pakete | Das Paket-Zentrum kann es nur in der Adresse senden | Dokumentiert: Zugriffslog abschalten oder mit allow_from verbinden. Der Reverse Proxy von DSM protokolliert keine Zugriffe, nur Fehler, wenn spkfeed nicht antwortet (Datei für root). In spkfeed nicht lösbar | 7·4·7 = 196 | 7·4·5 = 140 | – |
| A6 | Jemand anderes ändert die Einstellungen über die App des DSM-Pakets | Der Feed bietet fremde Pakete an oder fällt aus | Eine Weboberfläche auf der NAS | Nur POST-Anfragen angemeldeter DSM-Administratoren (von DSM selbst geprüft), mit einem Header, den keine andere Seite senden kann; Eingaben werden vor dem Schreiben geprüft | 9·4·6 = 216 | 9·1·2 = 18 | `ui_api::only_administrators_get_in` `ui_api::bad_input_changes_nothing` |
| A7 | Das Token gelangt in den Browser | Es lässt sich von der Seite oder aus dem Browser-Cache kopieren | Die App zeigt und ändert die Einstellungen | Das Token wird angenommen und gespeichert (0600), aber nie zurückgeschickt; die App erfährt nur, ob eines gespeichert ist | 7·3·6 = 126 | 7·1·2 = 14 | `ui_api::settings_are_saved_and_read_back` |

## Pakete

| | Fehler | Folge | Ursache | Maßnahme | B·A·E vorher | nachher | Tests |
|---|---|---|---|---|---|---|---|
| P1 | Paket wird nach der Prüfung ausgetauscht | Anderer Code als angeboten erreicht Geräte | Der Server dahinter liefert unter derselben Adresse eine andere Datei | Größe und SHA-256 werden beim Senden geprüft; der letzte Teil wartet, bis sie stimmen | 10·4·9 = 360 | 10·1·2 = 20 | `security::a_package_changed_after_the_check_is_not_delivered` |
| P2 | Andere Quelle übernimmt ein Paket mit höherer Version | Geräte installieren fremden Code als Update | Paketnamen sind keiner Quelle zugeordnet | Der Name gehört der ersten Quelle der Konfiguration | 9·4·7 = 252 | 9·1·2 = 18 | `feed::another_source_cannot_take_over_a_package` |
| P3 | Beschädigtes oder unvollständiges Paket wird angeboten | Fehlgeschlagene Installationen | Upload läuft noch, Übertragung bricht ab, Speicherfehler | Größe und angegebene SHA-256 müssen stimmen; neuer Versuch nach wachsenden Pausen | 8·3·5 = 120 | 8·1·2 = 16 | `security::a_package_that_is_not_what_the_registry_states_is_not_offered` `live::cut_off_downloads_are_not_offered_and_are_tried_again` |
| P4 | Bösartiges Paket bringt den Dienst zum Absturz oder erschöpft ihn | Keine Paketquelle | Bombe, kaputtes Archiv, riesige Felder | Nichts wird entpackt; Grenzen für Einträge, Felder, Icons und entpackte Größe; 30.000 beschädigte Proben je Testlauf; speichersichere Sprache | 8·4·5 = 160 | 8·2·2 = 32 | `spk::survives_damaged_packages` `spk::a_gzip_bomb_is_cut_off` `spk::rejects_garbage` |
| P5 | Texte eines Pakets werden als Code ausgeführt oder täuschen | Angriff auf den Browser des Administrators | Markup, Skript-Links, unsichtbare Zeichen | Maskierung, strenge Content-Policy, nur Webadressen als Links, schlichte Namen, unsichtbare Zeichen sichtbar | 6·4·6 = 144 | 6·1·2 = 12 | `security::texts_of_packages_stay_texts` `feed::only_web_addresses_become_links` `spk::hidden_characters_are_made_visible` `spk::rejects_names_that_are_not_plain` |
| P6 | Konto am Server dahinter wird übernommen und veröffentlicht ein bösartiges Paket | Schadcode auf Geräten | spkfeed vertraut seinen Quellen; das Paket-Zentrum prüft keine Signatur Dritter | Dokumentiert: Zwei-Faktor-Anmeldung, wenige Schreibrechte, eigene Quelle je Vertrauensstufe. Eine Signaturprüfung gehört noch nicht zu spkfeed | 9·3·9 = 243 | 9·3·7 = 189 | – |
| P7 | Downloads im Umleitungsmodus werden nicht geprüft | Anderer Code als angeboten erreicht Geräte | Die Datei läuft nicht durch spkfeed | Ab Werk aus; `check` weist darauf hin | 6·4·6 = 144 | 6·3·4 = 72 | – |
| P8 | Gelöschtes Paket wird weiter angeboten | Geräte installieren eine zurückgezogene Version | Papierkorb und versteckte Ordner der NAS wurden mit durchsucht | Namen, die mit #, @ oder einem Punkt beginnen, werden übersprungen | 7·5·6 = 210 | 7·1·2 = 14 | `source::deleted_and_hidden_packages_are_not_listed` |
| P9 | Eine Testversion wird als neueste angeboten | Geräte aktualisieren auf eine Version, die nicht für sie gedacht war | Testversionen mit höherer Nummer als das nächste Release | exclude_versions oder SPKFEED_EXCLUDE_VERSIONS lassen einzelne Versionen oder mit * am Ende eine Reihe von Testversionen aus; Einträge, die nie passen können, werden abgelehnt | 6·5·6 = 180 | 6·2·3 = 36 | `source::single_versions_can_be_left_out` `versions::a_test_build_with_a_higher_number_is_left_out` `variables::variables_make_a_configuration_and_secrets_stay_in_the_data_folder` |

## Geheimnisse

| | Fehler | Folge | Ursache | Maßnahme | B·A·E vorher | nachher | Tests |
|---|---|---|---|---|---|---|---|
| S1 | Token gelangt an einen anderen Server | Zugriff auf den Server dahinter | Umleitung durch den Server dahinter | Die API folgt keiner Umleitung auf andere Server; Downloads verlieren dort das Token; nie von HTTPS zu HTTP | 9·4·8 = 288 | 9·1·2 = 18 | `security::the_token_stays_with_its_server` |
| S2 | Geänderte Konfiguration verschickt eine beliebige lesbare Datei als Token | Verlust anderer Geheimnisse | token_file nahm jeden Pfad an | Geheimnisse nur aus festen Ordnern, die die Konfiguration nicht ändern kann; Verknüpfungen werden vorher aufgelöst | 9·3·8 = 216 | 9·1·2 = 18 | `secrets::secrets_outside_their_folders_are_refused` |
| S3 | Token geht unverschlüsselt übers Netz | Es kann unterwegs mitgelesen werden | base_url mit http | `check` weist darauf hin; innerhalb eines Rechners in Ordnung | 7·4·7 = 196 | 7·3·3 = 63 | – |
| S4 | Geheimnisse oder gefälschte Zeilen im Log | Verlust von Geheimnissen, getäuschter Administrator | Adressen und fremde Texte in Meldungen | Query-Teile entfernt, Steuerzeichen ersetzt, Tokens als vertraulich markiert | 6·3·6 = 108 | 6·1·2 = 12 | `source::redacts_queries` `i18n::arguments_cannot_forge_log_lines` |
| S5 | Signaturschlüssel ist für andere lesbar | Gefälschte Links | Dateirechte | Angelegt mit 0600, oder aus dem Ordner für Geheimnisse | 8·3·5 = 120 | 8·1·3 = 24 | `sign::key_file_is_created_once` |
| S6 | Token bleibt in den Container-Einstellungen | Jeder Administrator und jede exportierte Container-Einstellung zeigt es | Der Container Manager bietet nur Variablen, keine Dateien | Beim ersten Start in den Datenordner übernommen (0600); das Log warnt bei jedem Start, bis die Variable heraus ist; ein neuer Wert ersetzt das gespeicherte Token | 7·7·5 = 245 | 7·3·2 = 42 | `variables::variables_make_a_configuration_and_secrets_stay_in_the_data_folder` |
| S7 | Feed-Adresse samt Geheimnis steht im Container-Log | Wer das Log liest, lädt private Pakete | Ohne SSH ist das Log der einzige Ort, sie zu zeigen | Nur ohne Konfigurationsdatei; das Log ist nur für Administratoren, die den Ordner ohnehin lesen könnten | 7·4·6 = 168 | 7·3·4 = 84 | – |
| S8 | Ein Fehler in spkfeed wirkt als root | Kontrolle über die NAS | Container-Verwaltungen ohne Benutzereinstellung starten das Image als root | root übergibt nur den Datenordner an spkfeed (0700) und wird abgegeben, bevor ein anderer Thread existiert; geprüft wird, dass es nicht zurückkommt | 8·5·5 = 200 | 8·1·3 = 24 | `privileges::a_test_process_is_not_root_and_has_threads` |
| S9 | spkfeed behält eine Gruppe der NAS | Ein Fehler in spkfeed könnte die Rechte dieser Gruppe nutzen | Die DSM-Berechtigungen des Datenordners lassen weder den Besitzer noch Jeden hinein | Nur wenn die Berechtigungen es verlangen, nur eine Gruppe mit Lese- und Schreibrecht dort, nie root; steht im Log; im Container sind nur die eingebundenen Ordner erreichbar | 6·4·4 = 96 | 6·2·2 = 24 | `privileges::picks_a_group_the_acl_lets_read_and_write` |

## Verfügbarkeit

| | Fehler | Folge | Ursache | Maßnahme | B·A·E vorher | nachher | Tests |
|---|---|---|---|---|---|---|---|
| V1 | Ein Client belegt alle Downloadplätze | Andere können nicht aktualisieren | Langsame oder viele Downloads | Grenze je Client, Plätze werden nach einer Minute ohne Fortschritt frei | 6·5·4 = 120 | 6·2·3 = 36 | `security::one_client_cannot_take_all_downloads` |
| V2 | Dienst wird mit Anfragen überlastet | Keine Paketquelle | Aus dem Internet erreichbar | Ratenbegrenzung (IPv6 je /64), Größen- und Zeitgrenzen, nur nötige Methoden | 6·5·4 = 120 | 6·2·3 = 36 | `security::oversized_and_unusual_requests_are_refused` `security::guessing_is_slowed_down` `server::ipv6_rate_keys_cover_a_64` |
| V3 | Viele Geräte gleichzeitig überlasten den Server dahinter | Der Server dahinter wird langsam | Jede Anfrage löste ein Einlesen aus | Prüfen und Vormerken in einem Schritt: ein Einlesen für alle | 5·4·6 = 120 | 5·1·2 = 10 | `live::an_old_index_is_refreshed_once_for_many_devices` |
| V4 | Pakete verschwinden, während der Server dahinter ausfällt | Geräte sehen eine leere Quelle | Index durch Fehler ersetzt | Das bisherige Angebot bleibt, auch über ein Neuladen hinweg | 5·4·4 = 80 | 5·1·2 = 10 | `live::packages_stay_while_the_backend_is_down` `live::configuration_is_replaced_while_running` |
| V5 | Fehlerhafte Konfiguration legt den Dienst lahm | Keine Paketquelle, oder versehentlich offen | Tippfehler im laufenden Betrieb | Vor der Übernahme vollständig geprüft; die laufende bleibt; unbekannte Schlüssel sind Fehler | 7·3·4 = 84 | 7·1·2 = 14 | `live::configuration_is_replaced_while_running` `config::rejects_unknown_fields_and_bad_values` |
| V6 | Neues Paket wird nicht bemerkt | Updates kommen spät | Datei wird nach der Meldung angehängt, oder der Webhook geht verloren | Nachschau nach einem Webhook; ein fragendes Gerät erneuert einen alten Index | 4·5·5 = 100 | 4·2·3 = 24 | `live::a_file_attached_after_the_announcement_is_found` |
| V7 | besitzer/* findet keine oder nur einige Repositorys | Pakete fehlen | Das Token darf Organisationen und Benutzer nicht auflisten, oder der Server sendet kleinere Seiten | Suche als letzter Ausweg, die nur read:repository braucht; Seiten werden nach Angabe des Servers verfolgt; eine unvollständige Liste ist ein Fehler | 5·7·6 = 210 | 5·1·2 = 10 | `wildcard::a_token_that_may_only_read_repositories_is_enough` `wildcard::small_pages_are_followed` `wildcard::a_wrong_token_is_not_tried_elsewhere` `wildcard::an_unknown_owner_is_an_error` |
| V8 | Modelle mit Pluszeichen werden abgewiesen | Keine Pakete auf diesen Geräten | Ein nicht kodiertes Pluszeichen kommt als Leerzeichen an, und gemessen wurde nur Virtual DSM ohne Pluszeichen | Das Leerzeichen im Modell wird als Pluszeichen gelesen, alles andere wird wie bisher geprüft | 5·5·7 = 175 | 5·1·2 = 10 | `feed::plus_models_with_and_without_encoding` `end_to_end::serves_feed_downloads_and_icons` |
| V9 | Konfigurationsdatei und Variablen sagen Verschiedenes | Es gelten Einstellungen, die niemand erwartet | Zwei Wege der Einrichtung | Mit Datei verhindern Variablen, die etwas ändern, den Start und werden genannt; Platzhalter und Standards des Images zählen nicht | 6·4·6 = 144 | 6·1·2 = 12 | `variables::a_file_and_variables_together_are_refused` `setup::only_real_changes_conflict_with_a_file` |
| V10 | Kein Ordner für die Daten gewählt | Mit dem nächsten neuen Container ändert sich die Feed-Adresse, das gespeicherte Token ist weg | Der Container Manager bietet den Ordner des Images nicht an | Warnung im Log bei jedem Start (setup::mountinfo_tells_volumes_folders_and_the_container_apart); die README nennt den Ordner Pflicht | 6·6·7 = 252 | 6·5·3 = 90 | – |
| V11 | Ein Update des DSM-Pakets oder von DSM verliert die Einstellungen | Neue Feed-Adresse, Geräte bekommen nichts | Paketdateien werden beim Update ersetzt | Einstellungen, Token, Feed-Geheimnis und Cache liegen im var-Ordner des Pakets, den DSM behält; Fehlendes wird angelegt, Vorhandenes nie ersetzt. Gemessen in Virtual DSM 7.4.1 (Update über den eigenen Feed, Neustart), nicht mit einem DSM-Versionsupdate | 7·4·5 = 140 | 7·1·4 = 28 | – |

## Festplatten

| | Fehler | Folge | Ursache | Maßnahme | B·A·E vorher | nachher | Tests |
|---|---|---|---|---|---|---|---|
| D1 | Platten bleiben ohne Neuigkeiten wach | Verschleiß, Lärm, Strom | Polling, erneut gelesene Cache-Ordner, Logzeilen | Alles im Speicher, ab Werk kein Polling, keine Logzeile ohne Änderung | 4·8·6 = 192 | 4·1·2 = 8 | `live::nothing_is_asked_or_written_without_a_reason` `live::icons_and_feed_do_not_need_the_disk` |
| D2 | Fremde Änderungen in einem beobachteten Ordner lösen Lesen aus | Verschleiß, Lärm | Jedes Ereignis im Ordner zählte | Nur Ereignisse der eigenen Dateien zählen | 4·5·6 = 120 | 4·1·2 = 8 | `watch::only_our_own_files_count` `watch::only_packages_count_in_a_folder` |
| D3 | Ein Einlesen fragt mehr als nötig | Last auf dem Server dahinter und dessen Platten | Jedes Repository wird nach Releases gefragt | Repositorys ohne Releases werden übersprungen; Ordner nur nach einer Änderung gelesen | 4·5·5 = 100 | 4·1·2 = 8 | `security::repositories_without_releases_are_not_asked` `live::folders_report_changes_themselves` |
| D4 | Cache nutzt Flash-Speicher ab | Kürzere Lebensdauer | Downloads wurden zwischengespeichert | Pakete werden als Datenstrom geprüft; persist = false schreibt gar nichts | 3·5·5 = 75 | 3·1·2 = 6 | `live::memory_only_mode_writes_nothing` |

## Lieferkette

| | Fehler | Folge | Ursache | Maßnahme | B·A·E vorher | nachher | Tests |
|---|---|---|---|---|---|---|---|
| L1 | Abhängigkeit ist kompromittiert | Schadcode in spkfeed | Öffentliche Paketregistry | Feste Versionen, cargo deny und cargo audit, festgelegtes Build-Image. Noch kein Nachweis reproduzierbarer Builds | 9·3·7 = 189 | 9·3·4 = 108 | – |
| L2 | Lücke in spkfeed wird genutzt, um den Rest des Rechners zu erreichen | Übernahme des Rechners | Aus dem Internet erreichbarer Dienst | Kein unsicherer Code, Container ohne Root (oder root nur, bis der Datenordner vorbereitet ist, siehe S8), Rechte und beschreibbare Dateien; gehärtete systemd-Unit. Landlock ist zuschaltbar, bisher ungetestet | 8·3·6 = 144 | 8·2·4 = 64 | – |
