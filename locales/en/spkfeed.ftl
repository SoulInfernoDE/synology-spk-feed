# Command line
cli-about = Package source for Synology Package Center, backed by Forgejo, Gitea, GitHub or a directory
cli-config = Configuration file
cli-serve = Run the package source (default)
cli-check = Check the configuration and exit
cli-scan = Index all sources once and list the packages found
cli-export = Write a feed as static files (noarch packages only)
cli-export-feed = Feed id to export
cli-export-out = Output directory
cli-export-base = Public URL under which the output directory will be served
cli-export-beta = Include beta versions
cli-healthcheck = Check that the local server answers (for container health checks)
cli-healthcheck-url = URL to probe instead of the local health endpoint
cli-gen-secret = Print a new random secret for a feed path or webhook
cli-ui-api = JSON interface for the web interface of the DSM package (run by DSM as CGI)
check-ok = Configuration is valid: { $sources } sources, { $feeds } feeds.

# Configuration
config-no-sources = At least one [[source]] is required.
config-no-feeds = At least one [[feed]] is required.
config-bad-source-id = Invalid or duplicate source id: { $id }
config-bad-feed-id = Invalid or duplicate feed id: { $id }
config-bad-feed-path = Invalid, reserved or duplicate path: { $path }
config-unknown-source = Feed { $feed } refers to unknown source { $source }.
config-redirect-needs-public-url = Source { $id } uses download = "redirect" but has no public URL.
config-bad-url = Invalid URL: { $url }
config-bad-repo = Repository must be written as owner/name or owner/*: { $repo }
config-bad-token = The token contains characters that are not allowed in an HTTP header.
config-bad-exclude-version = A version to leave out must be written as package=version, optionally with one * at the end for a series (package=0.1.9* leaves out 0.1.90, 0.1.91 ...): { $entry }
config-unknown-key = Unknown key { $key } in a [[source]] of kind { $kind }.
config-empty-secret = Secret file is empty: { $path }
cache-dir-failed = Cannot use the cache directory { $path }: { $error }
signing-key-failed = Cannot read or create the signing key: { $error }

# Indexing
index-refreshed = Index refreshed: { $count } package files in { $seconds } s.
index-source-failed = Source { $source } could not be read, keeping its previous packages: { $error }
index-file-failed = Skipping { $file }: { $error }

index-unchanged = Nothing new in the sources.
index-source-recovered = Source { $source } can be read again.
watch-failed = Changes to { $path } cannot be watched: { $error }
reload-done = Configuration reloaded.
reload-failed = The changed configuration is not used, the previous one stays active: { $error }
reload-needs-restart = listen, tls, signing_key_file, cache.dir and cache.persist need a restart.
config-secret-folder = Secrets may only come from the folders for secrets (SPKFEED_SECRETS_DIRS): { $path }
index-wrong-size = the size differs from what the source states
index-too-large = larger than max_spk_bytes

# Hardening
http-changed = { $file } is not the file that was checked any more. The download was broken off.
index-wrong-hash = the SHA-256 differs from what the source states
config-weak-secret = A feed or webhook secret needs at least 24 letters, digits or -_.~ (create one with gen-secret): { $path }
config-allow-proxy = allow_from of feed { $feed } contains a trusted proxy, so everyone behind it would be allowed.
advice = Advice: { $text }
advice-plain-token = Source { $id } sends its token unencrypted. Fine inside one machine, not across a network.
advice-redirect = Source { $id } redirects downloads, so spkfeed cannot check them.
advice-public = Every feed is public.
advice-wide-proxy = trusted_proxies contains a very large network. Anyone in it can fake addresses.
advice-writable = Others can change { $path }.
sandbox-active = Landlock sandbox active.
sandbox-unavailable = The kernel offers no Landlock, running without this sandbox.
sandbox-failed = The sandbox could not be set up: { $error }

# Server
server-listening = Listening on { $address } ({ $tls }).
server-stopping = Shutting down.
tls-load-failed = Cannot load the TLS certificate: { $error }
tls-reloaded = TLS certificate reloaded.
http-not-found = Not found.
http-method = Method not allowed.
http-rate-limited = Too many requests, please try again later.
http-missing-params = The parameters arch and build are required.
http-invalid-param = Invalid parameter: { $name }
http-timeout = The request took too long.
http-bad-signature = Invalid or expired signature.
http-busy = Too many downloads at the moment, please try again shortly.
http-upstream = The package could not be fetched from its source.
http-upstream-failed = Fetching a package from its source failed: { $error }
http-download = Download from feed { $feed }: { $file }
http-feed-served = Feed { $feed } for { $platform } (build { $build }): { $count } packages

# Browser page
page-title = Synology package source
page-intro = This address is a package source for Synology Package Center:
page-steps = In DSM, open Package Center, then Settings, Package Sources, Add, and enter this address as the location.
page-packages = Packages
page-name = Name
page-version = Version
page-arch = Architecture

# Static export
export-unknown-feed = Unknown feed: { $feed }
export-skipped = { $count } package files were left out because they are not noarch packages for DSM 7.
export-done = Exported { $count } packages to { $path }.

# Setup without a configuration file
setup-conflict = { $path } is in use, but these variables are set too: { $names }. Remove the variables or the file, so that it is clear which settings apply.
setup-missing = No configuration file was found, and { $name } is not set. Set the SPKFEED_* variables (see the README) or provide a configuration file.
setup-bad-flag = { $name } must be true or false, not "{ $value }".
setup-bad-kind = SPKFEED_SOURCE_KIND must be forgejo-releases, forgejo-packages, github-releases or directory, not "{ $value }".
setup-write-failed = Cannot write { $path }: { $error }
setup-invalid = The SPKFEED_* variables do not make a valid configuration: { $error }
setup-token-stored = The token from SPKFEED_TOKEN is now kept in the data folder.
setup-token-variable = Please take the token out of the container settings: set SPKFEED_TOKEN to "-" (or remove it) and create the container or project again. The stored token stays in use; this message appears as long as the variable is set. A new value in the variable replaces the stored token.
setup-feed-created = A new secret for the private feed was created in the data folder.
setup-feed-address = Address for Package Center: { $address }
setup-address-placeholder = http://NAS-ADDRESS:PORT
setup-storage-volume = { $path } is in a volume that Docker created by itself. A new container gets a new one: the feed address and the stored token are lost then. Choose a folder for { $path } in the container settings.
setup-storage-container = { $path } is not a mounted folder. A new container starts empty: the feed address and the stored token are lost then. Choose a folder for { $path } in the container settings.
privileges-threads = Cannot give up root: other threads are already running.
privileges-folder = Cannot prepare the data folder { $path }: { $error }. Allow the capabilities CHOWN and FOWNER, or start the container with the user 65532:65532 and give the folder to that user by hand.
privileges-not-folder = it is not a folder
privileges-failed = Cannot give up root ({ $error }). Allow the capabilities SETUID and SETGID, or start the container with the user 65532:65532.
privileges-dropped = Running as user { $id }.
privileges-acl-group = The DSM permissions of { $path } do not let its owner in, so spkfeed uses the group { $group } for it, which they allow to read and write.
privileges-acl = spkfeed may not write to { $path }, and its DSM permissions name no group that may read and write. In File Station, open Properties › Permission of the folder and add "Owner" with Read/Write.
status-write-failed = Cannot write the status file { $path }: { $error }
