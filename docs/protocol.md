# Package Center protocol

[Deutsch](protocol.de.md)

What DSM 7 Package Center sends to a third-party package source and what it
expects back. Measured on DSM 7.4.1-90080; the response follows SynoCommunity's
spkrepo, which DSM has accepted for years.

## Request

Package Center fetches the configured location with **GET** and keeps its path.
Plain HTTP is accepted; HTTPS is recommended. Example (Virtual DSM):

```
GET /feed?package_update_channel=beta&unique=synology_kvmx64_virtualdsm&build=90080&language=enu&major=7&micro=1&arch=kvmx64&minor=4&timezone=UTC&nano=0
User-Agent: synology_kvmx64_virtualdsm DSM7.4-90080 (package)
Accept-Encoding: deflate, gzip
```

| Parameter | Meaning |
|---|---|
| `arch` | Platform name, for example `geminilake`, `apollolake`, `rtd1296`, `kvmx64`. Not a CPU family. |
| `build` | DSM build number, for example `90080`. |
| `major`, `minor`, `micro`, `nano` | DSM version, for example 7.4.1. |
| `language` | Three-letter DSM language, for example `enu`, `ger`, `fre`. |
| `unique` | `synology_<platform>_<model>`, for example `synology_geminilake_920+`. Whether DSM encodes the `+` (`%2B`) was not observed, spkfeed accepts both. |
| `package_update_channel` | `beta` when beta updates are enabled in Package Center. |
| `timezone`, `group_id` | Not needed by spkfeed. |

spkfeed also accepts the same fields as a POST form; only GET was observed.

## Response

`Content-Type: application/json`, an object with a `packages` list (DSM 7 has no
`keyrings`). The response carries no architecture field, so the server has to
filter by `arch` itself.

```json
{"packages": [{
  "package": "demo", "version": "1.0.0-1",
  "dname": "Demo", "desc": "Localized description",
  "link": "https://…/demo-1.0.0-1-noarch.spk", "size": 20480, "md5": "…",
  "thumbnail": ["https://…/72.png", "https://…/256.png"],
  "thumbnail_retina": ["https://…/256.png", "https://…/256.png"],
  "snapshot": [], "price": 0, "download_count": 0, "recent_download_count": 0,
  "qinst": true, "qupgrade": true, "qstart": true,
  "deppkgs": null, "conflictpkgs": null, "depsers": null,
  "maintainer": "…", "maintainer_url": "…", "changelog": "…"
}]}
```

Package Center does not load `thumbnail` itself. It asks
`SYNO.Core.Package.Thumb.Server` `get` on the NAS with name, version and link,
and DSM fetches the picture only when the link equals the one in the list it has
stored; otherwise it answers with its own shopping bag, without asking the
server. Links of icons therefore must not change between two answers. Package
Center uses the icon of the installed package only while the installed version is
the offered one; with an update available it asks for the icon in the list, as for
packages that are not installed.

spkfeed sends no `beta` field. DSM 7.4 files packages of other sources with
`"beta": true` under `beta_packages` of `SYNO.Core.Package.Server` `list`, and
Package Center's interface does not look there: an installed package then shows
"Update available", but its button only opens it. Which devices get beta
versions is decided by the feed's `beta` setting instead.

DSM parses `conflictpkgs`/`deppkgs` from the INFO string format
(`"PkgA PkgB>=1.0"`). `qinst`/`qupgrade` should be false when the SPK has a
`LICENSE` or an install/upgrade wizard.

## Installation flow

What Package Center does after the user clicks Install (from `PkgManApp.js`):

1. `SYNO.Core.Package.Installation` `install` (or `upgrade`) with `name`, `url`
   (the `link`), `checksum` (the `md5`), `filesize`, `is_syno=false`,
   `blqinst=false`. DSM downloads the file into a temporary task
   `@SYNOPKG_DOWNLOAD_<package>`. Whether it rejects a wrong size or MD5 was not tested.
2. `SYNO.Core.Package.Installation.Download` `check` with that task id. For a
   third-party SPK it returns `codesign_error: 4532`, and Package Center asks the
   user to agree.
3. `install` (or `upgrade`) again with `path` (the downloaded file),
   `volume_path`, `check_codesign=false`, `force=true`.

Asking for a quick install (`blqinst=true`) of a third-party SPK fails with
error 289, "spk is not from synology". DSM 7 always needs the user's agreement
for packages that Synology did not sign, and signing with your own key changes
nothing.
