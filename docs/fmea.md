# Failure mode and effects analysis

[Deutsch](fmea.de.md)

Made from `fmea.toml`. S severity, O occurrence, D detection (1 good to 10 bad), RPN is their product. The numbers are estimates of the author, not measurements. Every named test exists and runs with `cargo test`.

## Remaining risks

- **A5** (RPN 140): The feed secret ends up in the log of a reverse proxy. Documented: switch off access logs or combine with allow_from. The DSM reverse proxy logs no access, only errors when spkfeed does not answer (file for root). Cannot be solved in spkfeed.
- **A8** (RPN 12): Setting up access from outside breaks another site. A rule for the same name that leads elsewhere stops the setup with a message; rules are only added, never changed or removed. Checked in Virtual DSM.
- **P6** (RPN 189): The account at the backend is taken over and publishes a malicious package. Documented: two-factor login, few people with write access, own source per trust level. A signature check is not part of spkfeed yet.
- **P7** (RPN 72): Downloads in redirect mode are not checked. Off by default; `check` points it out.
- **S3** (RPN 63): The token travels unencrypted. `check` points it out; fine inside one machine.
- **S7** (RPN 84): The feed address with its secret is in the container log. Only without a configuration file; the log is for administrators only, who could read the folder anyway.
- **V10** (RPN 90): No folder chosen for the data. A warning in the log on every start (setup::mountinfo_tells_volumes_folders_and_the_container_apart); the README calls the folder required.
- **V11** (RPN 28): An update of the DSM package or of DSM loses the settings. Settings, token, feed secret and cache live in the package's var folder, which DSM keeps; missing files are created, existing ones never replaced. Measured in Virtual DSM 7.4.1 (update through the own feed, reboot), not with a DSM version update.
- **L1** (RPN 108): A dependency is compromised. Locked versions, cargo deny and cargo audit, pinned build image. No reproducible-build attestation yet.
- **L2** (RPN 64): A hole in spkfeed is used to reach the rest of the machine. No unsafe code, container without root (or root only until the data folder is prepared, see S8), rights and writable files; hardened systemd unit. Landlock can be switched on, untested so far.

## Access

| | Failure | Effect | Cause | Measure | S·O·D before | after | Tests |
|---|---|---|---|---|---|---|---|
| A1 | A forged client address opens a restricted feed | Strangers see and load private packages | Unreadable parts of X-Forwarded-For were skipped, or the proxy itself is allowed | Reading stops at the first unreadable part; allow_from must not contain a proxy | 9·5·8 = 360 | 9·1·2 = 18 | `security::forged_addresses_do_not_open_a_feed` `config::allow_from_must_not_contain_a_proxy` `server::reads_forwarded_addresses` |
| A2 | The secret of a private feed is guessed | Strangers load private packages | Short secret, answers that differ, no limit | At least 24 characters, same answer as an unknown path, constant-time comparison, rate limit | 8·4·6 = 192 | 8·2·2 = 32 | `security::a_private_feed_looks_like_nothing` `security::guessing_is_slowed_down` `security::weak_secrets_are_refused` `sign::compares_secrets` |
| A3 | A download link is forged or used forever | Access without the feed | Links that can be guessed | HMAC-SHA256 with expiry, bound to feed and file; feed rules are checked again | 7·4·5 = 140 | 7·1·2 = 14 | `sign::signatures_verify_and_expire` `end_to_end::serves_feed_downloads_and_icons` |
| A4 | Strangers trigger refreshes | Load on the backend | Open webhook | HMAC signature, rate limit, several calls become one refresh | 5·4·4 = 80 | 5·1·2 = 10 | `sign::webhook_signatures` `end_to_end::serves_feed_downloads_and_icons` |
| A5 | The feed secret ends up in the log of a reverse proxy | Strangers load private packages | Package Center can only send it in the address | Documented: switch off access logs or combine with allow_from. The DSM reverse proxy logs no access, only errors when spkfeed does not answer (file for root). Cannot be solved in spkfeed | 7·4·7 = 196 | 7·4·5 = 140 | – |
| A6 | Someone else changes the settings through the app of the DSM package | The feed offers foreign packages or stops | A web interface on the NAS | Only POST requests of signed-in DSM administrators (checked by DSM itself), with a header no other site can send; input is checked before anything is written | 9·4·6 = 216 | 9·1·2 = 18 | `ui_api::only_administrators_get_in` `ui_api::bad_input_changes_nothing` |
| A7 | The token reaches the browser | It can be copied from the page or the browser cache | The app shows and edits the settings | The token is accepted and stored (0600), but never sent back; the app only learns whether one is stored | 7·3·6 = 126 | 7·1·2 = 14 | `ui_api::settings_are_saved_and_read_back` |
| A8 | Setting up access from outside breaks another site | A reverse proxy rule of another app now leads to SPK Feed | The app adds a rule to the DSM reverse proxy | A rule for the same name that leads elsewhere stops the setup with a message; rules are only added, never changed or removed. Checked in Virtual DSM | 6·3·5 = 90 | 6·1·2 = 12 | – |

## Packages

| | Failure | Effect | Cause | Measure | S·O·D before | after | Tests |
|---|---|---|---|---|---|---|---|
| P1 | A package is exchanged after it was checked | Other code than offered reaches devices | The backend serves another file under the same address | Size and SHA-256 are checked while sending; the last part is held back until they match | 10·4·9 = 360 | 10·1·2 = 20 | `security::a_package_changed_after_the_check_is_not_delivered` |
| P2 | Another source takes over a package with a higher version | Devices install foreign code as an update | Package names are not bound to a source | The first source in the configuration owns the name | 9·4·7 = 252 | 9·1·2 = 18 | `feed::another_source_cannot_take_over_a_package` |
| P3 | A damaged or incomplete package is offered | Failed installations | Upload still running, transfer cut off, storage fault | Size and stated SHA-256 have to match; retried after growing pauses | 8·3·5 = 120 | 8·1·2 = 16 | `security::a_package_that_is_not_what_the_registry_states_is_not_offered` `live::cut_off_downloads_are_not_offered_and_are_tried_again` |
| P4 | A malicious package crashes or exhausts the service | No package source | Bomb, broken archive, huge fields | Nothing is unpacked; limits for entries, fields, icons and unpacked size; 30,000 damaged samples per test run; memory-safe language | 8·4·5 = 160 | 8·2·2 = 32 | `spk::survives_damaged_packages` `spk::a_gzip_bomb_is_cut_off` `spk::rejects_garbage` |
| P5 | Texts of a package run as code or deceive | Attack on the administrator's browser | Markup, script links, hidden characters | Escaping, strict content policy, only web addresses as links, plain names, hidden characters made visible | 6·4·6 = 144 | 6·1·2 = 12 | `security::texts_of_packages_stay_texts` `feed::only_web_addresses_become_links` `spk::hidden_characters_are_made_visible` `spk::rejects_names_that_are_not_plain` |
| P6 | The account at the backend is taken over and publishes a malicious package | Malicious code on devices | spkfeed trusts its sources; Package Center checks no signature of third parties | Documented: two-factor login, few people with write access, own source per trust level. A signature check is not part of spkfeed yet | 9·3·9 = 243 | 9·3·7 = 189 | – |
| P7 | Downloads in redirect mode are not checked | Other code than offered reaches devices | The file does not pass through spkfeed | Off by default; `check` points it out | 6·4·6 = 144 | 6·3·4 = 72 | – |
| P8 | A deleted package is still offered | Devices install a version that was withdrawn | Recycle bin and hidden folders of the NAS were searched as well | Names starting with #, @ or a dot are skipped | 7·5·6 = 210 | 7·1·2 = 14 | `source::deleted_and_hidden_packages_are_not_listed` |
| P9 | A test build is offered as the newest version | Devices update to a build that was not meant for them | Test builds numbered above the next release | exclude_versions or SPKFEED_EXCLUDE_VERSIONS leave single versions or, with * at the end, a series of test builds out; entries that cannot match are refused | 6·5·6 = 180 | 6·2·3 = 36 | `source::single_versions_can_be_left_out` `versions::a_test_build_with_a_higher_number_is_left_out` `variables::variables_make_a_configuration_and_secrets_stay_in_the_data_folder` |
| P10 | Download links point to an address the device cannot reach | Package Center lists the package, but the installation fails | The first public URL is a name on the internet, the device asks in the home network or on the NAS itself | A device that asks spkfeed directly gets links to the host it asked; only requests through a proxy fall back to the first public URL. Found in Virtual DSM | 6·4·5 = 120 | 6·1·2 = 12 | `server::links_follow_the_way_the_request_came` |

## Secrets

| | Failure | Effect | Cause | Measure | S·O·D before | after | Tests |
|---|---|---|---|---|---|---|---|
| S1 | The token reaches another server | Access to the backend | Redirect by the backend | The API follows no redirect to another server; downloads lose the token there; never from HTTPS to HTTP | 9·4·8 = 288 | 9·1·2 = 18 | `security::the_token_stays_with_its_server` |
| S2 | A changed configuration sends any readable file away as a token | Loss of other secrets | token_file accepted every path | Secrets only from fixed folders, which the configuration cannot change; links are resolved first | 9·3·8 = 216 | 9·1·2 = 18 | `secrets::secrets_outside_their_folders_are_refused` |
| S3 | The token travels unencrypted | It can be read along the way | base_url with http | `check` points it out; fine inside one machine | 7·4·7 = 196 | 7·3·3 = 63 | – |
| S4 | Secrets or forged lines in the log | Loss of secrets, misled administrator | Addresses and foreign texts in messages | Query strings removed, control characters replaced, tokens marked as sensitive | 6·3·6 = 108 | 6·1·2 = 12 | `source::redacts_queries` `i18n::arguments_cannot_forge_log_lines` |
| S5 | The signing key is readable for others | Forged links | File permissions | Created with 0600, or from the folder for secrets | 8·3·5 = 120 | 8·1·3 = 24 | `sign::key_file_is_created_once` |
| S6 | The token stays in the container settings | Every administrator and every exported container setting shows it | Container Manager offers only variables, no files | Taken over into the data folder (0600) on the first start; the log warns on every start until the variable is taken out; a new value replaces the stored token | 7·7·5 = 245 | 7·3·2 = 42 | `variables::variables_make_a_configuration_and_secrets_stay_in_the_data_folder` |
| S7 | The feed address with its secret is in the container log | Whoever reads the log loads private packages | Without SSH the log is the only place to show it | Only without a configuration file; the log is for administrators only, who could read the folder anyway | 7·4·6 = 168 | 7·3·4 = 84 | – |
| S8 | A flaw in spkfeed acts as root | Control over the NAS | Container managers without a user setting start the image as root | Root only makes the data folder spkfeed's (0700) and is given up before any other thread exists; it is checked that it cannot come back | 8·5·5 = 200 | 8·1·3 = 24 | `privileges::a_test_process_is_not_root_and_has_threads` |
| S9 | spkfeed keeps a group of the NAS | A flaw in spkfeed could use that group's rights | The DSM permissions of the data folder let in neither the owner nor everyone | Only when the permissions require it, only a group they allow to read and write, never root; logged; in the container only the mounted folders are reachable | 6·4·4 = 96 | 6·2·2 = 24 | `privileges::picks_a_group_the_acl_lets_read_and_write` |

## Availability

| | Failure | Effect | Cause | Measure | S·O·D before | after | Tests |
|---|---|---|---|---|---|---|---|
| V1 | One client takes all download slots | Others cannot update | Slow or many downloads | Limit per client, slots are released after a minute without progress | 6·5·4 = 120 | 6·2·3 = 36 | `security::one_client_cannot_take_all_downloads` |
| V2 | The service is overloaded by requests | No package source | Open to the internet | Rate limit (IPv6 per /64), size and time limits, only needed methods | 6·5·4 = 120 | 6·2·3 = 36 | `security::oversized_and_unusual_requests_are_refused` `security::guessing_is_slowed_down` `server::ipv6_rate_keys_cover_a_64` |
| V3 | Many devices at once overload the backend | The backend becomes slow | Each request caused a refresh | Checked and claimed in one step: one refresh for all | 5·4·6 = 120 | 5·1·2 = 10 | `live::an_old_index_is_refreshed_once_for_many_devices` |
| V4 | Packages disappear while the backend is down | Devices see an empty source | Index replaced by an error | The previous offer stays, also across a reload | 5·4·4 = 80 | 5·1·2 = 10 | `live::packages_stay_while_the_backend_is_down` `live::configuration_is_replaced_while_running` |
| V5 | A wrong configuration takes the service down | No package source, or open by mistake | Typing error in live operation | Checked completely before use; the running one stays; unknown keys are errors | 7·3·4 = 84 | 7·1·2 = 14 | `live::configuration_is_replaced_while_running` `config::rejects_unknown_fields_and_bad_values` |
| V6 | A new package is not noticed | Updates arrive late | The file is attached after the announcement, or the webhook is lost | Extra looks after a webhook; a device that asks refreshes an old index | 4·5·5 = 100 | 4·2·3 = 24 | `live::a_file_attached_after_the_announcement_is_found` |
| V7 | owner/* finds no or only some repositories | Packages are missing | The token may not list organizations and users, or the server sends smaller pages | Search as a last resort, which needs read:repository only; pages are followed as the server states them; an incomplete list is an error | 5·7·6 = 210 | 5·1·2 = 10 | `wildcard::a_token_that_may_only_read_repositories_is_enough` `wildcard::small_pages_are_followed` `wildcard::a_wrong_token_is_not_tried_elsewhere` `wildcard::an_unknown_owner_is_an_error` |
| V8 | Models with a plus sign are refused | No packages on these devices | A plus sign that is not encoded arrives as a space, and only virtual DSM without a plus sign was measured | The space in the model is read as a plus sign; everything else is checked as before | 5·5·7 = 175 | 5·1·2 = 10 | `feed::plus_models_with_and_without_encoding` `end_to_end::serves_feed_downloads_and_icons` |
| V9 | A configuration file and variables say different things | Settings apply that nobody expects | Two ways to configure | With a file, variables that change something stop the start and are named; placeholders and defaults of the image do not count | 6·4·6 = 144 | 6·1·2 = 12 | `variables::a_file_and_variables_together_are_refused` `setup::only_real_changes_conflict_with_a_file` |
| V10 | No folder chosen for the data | With the next new container the feed address changes and the stored token is gone | Container Manager does not offer the folder of the image | A warning in the log on every start (setup::mountinfo_tells_volumes_folders_and_the_container_apart); the README calls the folder required | 6·6·7 = 252 | 6·5·3 = 90 | – |
| V11 | An update of the DSM package or of DSM loses the settings | New feed address, devices get nothing | Package files are replaced on update | Settings, token, feed secret and cache live in the package's var folder, which DSM keeps; missing files are created, existing ones never replaced. Measured in Virtual DSM 7.4.1 (update through the own feed, reboot), not with a DSM version update | 7·4·5 = 140 | 7·1·4 = 28 | – |

## Disks

| | Failure | Effect | Cause | Measure | S·O·D before | after | Tests |
|---|---|---|---|---|---|---|---|
| D1 | Disks are kept awake without news | Wear, noise, power | Polling, cache folders read again, log lines | Everything in memory, no polling by default, no log line without a change | 4·8·6 = 192 | 4·1·2 = 8 | `live::nothing_is_asked_or_written_without_a_reason` `live::icons_and_feed_do_not_need_the_disk` |
| D2 | Foreign changes in a watched folder cause reading | Wear, noise | Every event in the folder counted | Only events of the own files count | 4·5·6 = 120 | 4·1·2 = 8 | `watch::only_our_own_files_count` `watch::only_packages_count_in_a_folder` |
| D3 | A refresh asks for more than needed | Load on the backend and its disks | Every repository is asked for releases | Repositories without releases are skipped; folders are read only after a change | 4·5·5 = 100 | 4·1·2 = 8 | `security::repositories_without_releases_are_not_asked` `live::folders_report_changes_themselves` |
| D4 | The cache wears out flash memory | Shorter life | Downloads were stored temporarily | Packages are checked as a stream; persist = false writes nothing at all | 3·5·5 = 75 | 3·1·2 = 6 | `live::memory_only_mode_writes_nothing` |

## Supply chain

| | Failure | Effect | Cause | Measure | S·O·D before | after | Tests |
|---|---|---|---|---|---|---|---|
| L1 | A dependency is compromised | Malicious code in spkfeed | Public package registry | Locked versions, cargo deny and cargo audit, pinned build image. No reproducible-build attestation yet | 9·3·7 = 189 | 9·3·4 = 108 | – |
| L2 | A hole in spkfeed is used to reach the rest of the machine | Takeover of the host | Service reachable from the internet | No unsafe code, container without root (or root only until the data folder is prepared, see S8), rights and writable files; hardened systemd unit. Landlock can be switched on, untested so far | 8·3·6 = 144 | 8·2·4 = 64 | – |
