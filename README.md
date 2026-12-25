<h1 align="center">SPK Feed for Synology DSM</h1>

<p align="center">
  <img src="assets/logo.svg" width="128" alt="SPK Feed logo: an open package with feed waves above it">
</p>

<p align="center">
  <a href="README.de.md">Deutsch</a>
</p>

*Unofficial project, not affiliated with or endorsed by Synology Inc.*

A small, self-hosted **package source for Synology Package Center**. spkfeed
takes SPK files from places you already use, such as a Forgejo or Gitea
package registry, Forgejo, Gitea or GitHub releases, or a plain directory,
and offers them to DSM like SynoCommunity does. It serves each device only the
packages that fit its architecture and DSM version, and Package Center then
shows updates for them on its own.

It is a single static binary with no database. It runs as a DSM package with
its own app, as a Docker container (for example in Synology Container Manager), as a systemd
service in an LXC container or VM, or it can export a static feed for any web
host.

## Why spkfeed

- **Written in Rust:** memory-safe and compiled to one static binary of about
  11 MB that needs no interpreter, separate web server or database. Classic
  package servers such as spkrepo (Python and PostgreSQL) or SSPKS (PHP) need
  an interpreter and a web server.
- **Lean:** about 8 MB of memory while running. The Docker image is about 5 MB
  to download, the DSM package about 5 MB.
- **Fast:** the package list is kept in memory, so a feed answer takes well
  under a millisecond (about 0.3 ms measured locally).

## Who it is for

For developers and small groups who already keep their SPKs somewhere, in a
package registry, in releases or in a directory, and only need a package source
in front of it. spkfeed reads and filters; it does not store, accept, review or
approve packages. If you need checks, uploads, accounts or an approval step,
use a full package registry such as Smart NAS Depot, by the same author, or
[spkrepo](https://github.com/SynoCommunity/spkrepo).

<p align="center">
  <a href="https://github.com/SoulInfernoDE/synology-nas-depot"><img src="assets/nas-depot.svg" width="400" alt="Smart NAS Depot: the full package registry with checks and approval"></a>
</p>

## Features

- **Sources:** Forgejo/Gitea generic package registry, Forgejo/Gitea release
  attachments, GitHub release assets (also `owner/*`), local directory (recycle bins and hidden
  files are skipped). You can
  combine several sources in one feed.
- **Per-device filtering:** the architecture DSM reports (for example `geminilake` or
  `rtd1296`) is matched against the package's `arch` (`noarch`, a CPU family such
  as `x86_64`/`aarch64`, or exact platforms), along with `os_min_ver`/`os_max_ver`
  and `model`. Each package is offered in its newest suitable version.
- **Beta channel:** a package counts as beta if it is a pre-release, its INFO
  says `beta="yes"`, or its source sets `beta = true`. Devices with beta
  updates enabled get beta versions; you can also set per feed whether beta
  versions are always or never shown.
- **Localized:** `displayname_<lang>`, `description_<lang>` and `changelog_<lang>`
  from INFO are used according to the DSM language.
- **Private feeds:** Package Center cannot log in, so a feed can carry a secret
  path segment and be limited to networks (`allow_from`). Downloads go through
  spkfeed by default, so the backend (for example a private Git server) is never
  exposed.
- **Live and quiet:** webhooks announce new packages and changed settings apply
  without a restart. Without news there is no disk access and no polling.
- **Static export:** `spkfeed export` writes `packages.json`, the SPKs and the icons
  for GitHub Pages, Codeberg Pages or any web space (noarch packages only).

## How it works

```
 Package Center ──GET /?arch=geminilake&build=90080&major=7&language=ger&…──▶ spkfeed
                ◀── {"packages":[{package, version, dname, desc, link, md5, …}]} ──┘
 Package Center ──GET /_spkfeed/dl/<feed>/<id>/<file>.spk?e=…&s=… ────────▶ spkfeed ──▶ Forgejo / GitHub / directory
```

spkfeed lists the files of every source, downloads each new SPK once, reads
`INFO` and the icons from the archive, computes the MD5 and caches the result.
Restarts and later refreshes only fetch files that changed. The exact request
and response format, measured on DSM 7.4, is described in
[docs/protocol.md](docs/protocol.md).

## Live and quiet

While nothing changes, spkfeed does not read or write any file, does not write
to the log and does not ask the servers behind it. Index, icons and
configuration are in memory, packages are checked while they stream in, and
changes are reported by the kernel (inotify) instead of being looked for.

| Event | What happens |
|---|---|
| Start | the sources are read once |
| Webhook | they are read after 3 seconds and again after 2 and 10 minutes (`recheck`), because files are often attached after a release was announced |
| A device asks and the index is older than `max_age` (1 hour) | they are read once, however many devices ask |
| A source could not be read, for example because the network is not up yet | that source is tried again after 30 seconds, then ever more rarely, at most an hour apart, until it answers |
| A file changes in a directory source | that folder is read |
| `config.toml`, a secret or certificate changes | it is checked and applied. If it is wrong, the running configuration stays |
| *Refresh index* in the app of the DSM package | all sources are read at once |
| `SIGHUP` (`docker kill -s HUP spkfeed`) | the sources are read and `config.toml` is checked |

For no work at all without news, use webhooks and `max_age = "off"`. Scripts
can report news themselves:

```sh
body='{}'; sig=$(printf %s "$body" | openssl dgst -sha256 -hmac "$SECRET" -r | cut -d' ' -f1)
curl -H "X-Forgejo-Signature: $sig" -d "$body" https://packages.example.com/hooks/refresh
```

Mount the folder of `config.toml` into a container, not the single file. Many
editors replace the file, and a container keeps seeing the old one then. inotify
does not report changes made on network shares by other machines; use `SIGHUP`
there. `listen`, `tls` paths, `signing_key_file`, `cache.dir` and `persist` need
a restart. Docker keeps its own log file; the operating system may read parts of
the program again after it dropped them from memory.

## As a DSM package

SPK Feed also comes as a native package for DSM 7 on x86_64, with its own app in
the DSM main menu. A short assistant sets it up, the overview shows the feed
address and the packages, and the log what happened. Light and dark, English and
German.

![SPK Feed overview](docs/screenshots/overview-en.png)

1. Download `SPKFeed-<version>-x86_64.spk` from the releases.
2. Package Center › *Manual Install*. DSM only installs packages of other
   publishers when *Settings › General › Trust Level* allows them.
3. Open SPK Feed from the main menu. The assistant asks for the source, checks
   the token at once and marks the repositories whose releases carry SPK files,
   then for a few options.
4. *Add to this Package Center* enters the feed on this NAS. Other devices use
   the address shown in the overview.

![SPK Feed assistant](docs/screenshots/setup-en.png)

The package runs as its own user without root and listens on port 8095. Its
settings, the token and the feed secret live in the package's data folder,
which DSM keeps when SPK Feed or DSM itself is updated, so the feed address
stays the same until you create a new one in the *Settings* tab. Only DSM administrators can open the app and change settings.

![SPK Feed sources](docs/screenshots/sources-en.png)

Sources: the *Sources* tab lists every source with its repositories; each can be
changed or removed, and further ones added, for example a Forgejo and a GitHub
account side by side. Each source keeps its own token. When a source leaves
releases out only because they are marked as pre-releases, the overview and the
list say so and offer to use pre-releases; the assistant switches them on by
itself when the chosen repositories have SPK files only in pre-releases. Without
a token GitHub allows 60 requests an hour: the assistant checks the most recently
changed repositories first and says when the limit is reached. Options for the
whole feed are in the *Settings* tab.

Right away: *Refresh index* in the overview reads all sources at once instead of
waiting for the next request after `max_age`, says what is new and makes Package
Center on the same NAS read the feed again. Without a token every press counts
against the 60 requests an hour GitHub allows, one or more per repository.

![Notices with a button that fixes the cause](docs/screenshots/help-en.png)

Package Center: it keeps its own list of sources and remembers what they
answered. The overview says when the feed is missing there, when it is entered
with an old address, or when beta versions do not reach this NAS, each with a
button that fixes it. After a change the app makes Package Center on the same NAS
read the feed again. On other devices, remove the address under *Settings ›
Package Sources* and add it again if they still show the old state.

From outside: *Reach from outside* in the overview asks for a name of your
domain, adds a rule to the DSM reverse proxy (HTTPS on port 443 for that name to
SPK Feed), makes `https://name` the first address of the feed and trusts the
reverse proxy. An existing rule for the name that leads elsewhere is never
changed. If [Advanced DNS](https://github.com/SoulInfernoDE/synology-advanced-dns)
0.3.0 or newer is installed, it opens next with the name filled in and offers the
DNS record, the DNS rebind exception and the port sharing of a FRITZ!Box; nothing
happens there before you confirm. Without it, set up the DNS record and the port
forwarding of port 443 to the NAS yourself. Choose a certificate for the name in
DSM under Control Panel › Security › Certificate › Settings.

Updates: if the source includes the releases of SPK Feed itself, Package Center
offers new versions like for any other package. Otherwise install a new SPK by
hand the same way; nothing is lost.

## Quick start with Docker

```sh
mkdir -p spkfeed/config spkfeed/secrets spkfeed/cache && cd spkfeed
cp /path/to/spkfeed/config.example.toml config/config.toml        # edit it
cp /path/to/spkfeed/deploy/docker/compose.yaml compose.yaml
printf '%s' 'READ_ONLY_TOKEN' > secrets/source_token
docker run --rm spkfeed gen-secret > secrets/webhook_secret
docker run --rm spkfeed gen-secret > secrets/private_feed
chmod 600 secrets/*
sudo chown -R 65532:65532 cache secrets   # the container runs as this user
docker compose up -d
```

Build the image with `docker build -t spkfeed .` from the source tree. The image
is built from `scratch` and holds only the binary and CA certificates. With the
compose file it runs as an unprivileged user with a read-only root file system.

## Synology Container Manager without a configuration file

spkfeed can also be set up entirely in Container Manager's dialogs, without SSH
and without files. One source and one feed are described by variables then;
the token and the feed secret are kept in the data folder.

1. Get the image: add the registry under Registry › Settings and download
   `spkfeed`, or import the image file under Image › Action › Import.
2. Container › Create, choose the image.
3. **Port:** map container port `8080` to a free port of the NAS, for example `8085`.
4. **Folder (required):** add a folder, for example `docker/spkfeed`, mounted at
   `/var/cache/spkfeed`. Without it, Docker makes a volume of its own, and the
   feed address changes with the next new container (the log warns about it).
5. **Variables:** the image brings them with `-`, which means "not set". Replace
   the dash in `SPKFEED_SOURCE_URL`, `SPKFEED_REPOS` and `SPKFEED_TOKEN`, and in
   `SPKFEED_PUBLIC_URL` if devices reach spkfeed under a name.
6. Start the container. Its log shows the line *Address for Package Center*:
   enter that address in Package Center.

On the first start spkfeed copies the token into the data folder. Afterwards
`SPKFEED_TOKEN` may be set back to `-` or removed; if Container Manager does not
let you change it, delete the container and create it again with the same
folder. Nothing is lost: the token, the feed address and the signing key stay in
the folder. A new value in `SPKFEED_TOKEN` replaces the stored token.

| Variable | Meaning | Default |
|---|---|---|
| `SPKFEED_SOURCE_KIND` | `forgejo-releases`, `forgejo-packages`, `github-releases` or `directory` | `forgejo-releases` |
| `SPKFEED_SOURCE_URL` | Address of Forgejo or Gitea; for GitHub Enterprise its API address | – |
| `SPKFEED_REPOS` | Repositories, separated by commas or spaces: `owner/name` or `owner/*` | – |
| `SPKFEED_OWNER` | Owner of the package registry (`forgejo-packages`) | – |
| `SPKFEED_SOURCE_PATH` | Folder with SPK files in the container (`directory`) | – |
| `SPKFEED_TOKEN` | Read-only token; kept in the data folder after the first start | – |
| `SPKFEED_PRERELEASES` | Also use releases marked as pre-release | `false` |
| `SPKFEED_PRIVATE` | Feed under `/private/<secret>`; `false` makes it public under `/` | `true` |
| `SPKFEED_BETA` | Beta versions: `channel`, `always` or `never` | `channel` |
| `SPKFEED_PUBLIC_URL` | Addresses under which devices reach spkfeed, separated by commas | – |
| `SPKFEED_TRUSTED_PROXIES` | Networks of reverse proxies whose forwarded addresses are trusted | – |
| `SPKFEED_EXCLUDE_VERSIONS` | Versions never offered, as `package=version`, separated by spaces, e.g. a test build with a higher number. A `*` at the end leaves out a series: `AdvancedACME=0.1.9*` covers 0.1.90, 0.1.91, 0.1.900 …, but not 0.1.9 | – |
| `SPKFEED_MAX_AGE` | Read the sources again when a device asks and the index is older | `1h` |
| `SPKFEED_LISTEN` | Address and port inside the container | `0.0.0.0:8080` |
| `SPKFEED_LANGUAGE` | Language of the log: `en` or `de` | environment |

When a configuration file exists, it applies, and spkfeed refuses to start if
any of these variables (except `SPKFEED_LANGUAGE`) is set to something other
than `-` or its default, so that it is always clear which settings apply.

In a container, spkfeed started as root only makes the data folder its own
(`0700`, user 65532), and then gives up root for good before it does anything
else. Some DSM versions keep the permissions of a folder made in File Station
even then; spkfeed then keeps one group that these permissions allow to read
and write (usually `administrators`) and says so in the log. Inside the
container that group reaches nothing but the mounted folders.
With `user: "65532:65532"`, as in the compose file, it starts unprivileged
right away.

## Running behind a reverse proxy

1. **Source:** upload the SPKs to a package registry or to releases and, if the
   source is private, create a read-only token for spkfeed.
2. **Container:** start from [deploy/docker/compose.yaml](deploy/docker/compose.yaml)
   and [config.example.toml](config.example.toml). The container needs to reach
   the source's `base_url`.
3. **HTTPS:** let a reverse proxy with a valid certificate forward
   `https://packages.example.com` to port 8085. List the proxy's address as the
   container sees it (often the gateway of the Docker network) under
   `trusted_proxies`, so that limits apply per client and not per proxy.
4. **Webhook (optional):** add a webhook to
   `https://packages.example.com/hooks/refresh` in the source, with the secret
   from `secrets/webhook_secret`, for package and release events.

On a Synology NAS, steps 2 and 3 are Container Manager and the reverse proxy in
the Control Panel's login portal. This has not been tested there yet.

## Publishing packages

Forgejo or Gitea generic registry:

```sh
curl --user USER:TOKEN --upload-file mypkg-1.2.0-1-noarch.spk \
  https://forgejo.example.com/api/packages/example-org/generic/mypkg/1.2.0-1/mypkg-1.2.0-1-noarch.spk
```

Use one package version per SPK version. Put several files into the same
version for builds for different architectures. With release sources, attach
the `.spk` files to a release.

For `owner/*` a token with `read:repository` is enough. With `read:organization`
or `read:user` in addition, spkfeed asks for the owner's repositories directly
instead of searching all that the token may see. Packages from the generic
registry need `read:package`.

## Adding the source in DSM

Package Center › Settings › Package Sources › Add, name of your choice,
location `https://packages.example.com/` (for a private feed
`https://packages.example.com/private/<secret>`). DSM 7 shows a notice for every
package that is not from Synology; this is a DSM rule and cannot be avoided by
signing. If you open the address in a browser, you get a short page with
these steps and the packages on offer.

## Running as a service (LXC, VM, bare metal)

`packaging/build-deb.sh` builds a `.deb` from the static binary (`docker build
--target binary -o out .`). It installs `/usr/bin/spkfeed` and a hardened systemd
unit (`DynamicUser`, `ProtectSystem=strict`, no capabilities, system call
filter). Copy `/usr/share/doc/spkfeed/config.example.toml` to
`/etc/spkfeed/config.toml` and start with `systemctl enable --now spkfeed`.

## Static export

```sh
spkfeed export --feed public --out site --base-url https://example.github.io/spk
```

A static file cannot see which device is asking, so only `noarch` packages for
DSM 7 are exported, each in its newest version with English texts. The
location in DSM is then `https://example.github.io/spk/packages.json`.

## Security

- **No uploads, no admin interface:** spkfeed only reads. Packages are
  published in the backend, with its own access control.
- **Secrets only from files in fixed folders** (`/run/secrets`,
  `/run/credentials`, `/etc/spkfeed/secrets`, or `SPKFEED_SECRETS_DIRS`), so a
  changed configuration cannot send any other file away. Tokens are never
  logged; URLs in logs have their query strings removed.
- **Signed, expiring links** (HMAC-SHA256) for downloads and icons, bound to
  the feed. The signing key is generated on first start (`0600`).
- **Private feeds** compare their secret in constant time and answer like an
  unknown path when the secret or client network does not match.
- **Limits:** rate limits per client address (IPv6 per /64), concurrent
  downloads, request body size, header timeout, HTTP/2 stream limits, maximum
  SPK size. SPKs are read in memory with bounded entry and file sizes and are
  never unpacked to disk.
- **`X-Forwarded-For`** is only honoured from `trusted_proxies`.
- **The app of the DSM package** answers only POST requests of signed-in DSM
  administrators, as DSM itself confirms, and only with a header that other
  sites cannot send. A token is accepted and stored, never sent back.
- **HTTP headers:** strict `Content-Security-Policy`, `nosniff`,
  `X-Frame-Options`, `Referrer-Policy`, optional HSTS. TLS through rustls
  (TLS 1.2 and 1.3 only), with certificates reloaded when they change.
- **Supply chain:** `#![forbid(unsafe_code)]`, locked dependencies,
  `cargo deny check` and `cargo audit` without vulnerabilities at release time.
- **Optional:** `SPKFEED_SANDBOX=landlock` limits file access through the kernel.
  Off by default, because it has not been tested on a kernel with Landlock yet.
- **Container:** `scratch` image, non-root (or root only until the data folder
  is prepared), read-only root, `cap_drop: ALL`, `no-new-privileges`, memory
  and process limits.

- **Failure analysis:** [docs/fmea.md](docs/fmea.md) lists what can go wrong, the
  measure against it, the test that proves it, and the risks that remain.

What spkfeed cannot solve: the secret of a private feed is part of its address,
so switch off the access log of a reverse proxy for it, or combine it with
`allow_from`. The reverse proxy of Synology DSM (measured on DSM 7.4.1) keeps no
access log; only when spkfeed does not answer, its error log
(`/var/log/nginx/error.log`, readable by root only) records the full address. And spkfeed trusts its sources. Whoever can publish there can
publish for your devices: use two-factor login, few people with write access,
and put the most trusted source first, because a package name belongs to the
first source that has it.

Please report security problems privately to the maintainer instead of in a
public issue.

## Development

```sh
cargo test                 # unit tests and an end-to-end test against a stand-in Forgejo
cargo clippy --all-targets
cargo deny check && cargo audit
```

Program texts live in `locales/<lang>/spkfeed.ftl` (Fluent); English is the base
and the fallback.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE).

Synology, DSM and Package Center are trademarks of Synology Inc. This project is
not affiliated with Synology Inc.
