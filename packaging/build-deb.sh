#!/bin/sh
# Builds a .deb from a static spkfeed binary.
#   packaging/build-deb.sh path/to/spkfeed amd64|arm64 [output-dir]
# A static binary comes out of the Docker build stage:
#   docker build --target binary -o out .   (BuildKit; binary: out/spkfeed)
# or with the classic builder:
#   docker create --name spkfeed-bin spkfeed && docker cp spkfeed-bin:/usr/local/bin/spkfeed . && docker rm spkfeed-bin
set -eu

bin=${1:?binary}
arch=${2:?architecture (amd64 or arm64)}
out=${3:-dist}
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# mktemp creates 0700; the archive root must not carry that over.
chmod 0755 "$work"

install -Dm0755 "$bin" "$work/usr/bin/spkfeed"
install -Dm0644 "$root/deploy/systemd/spkfeed.service" "$work/lib/systemd/system/spkfeed.service"
install -Dm0644 "$root/config.example.toml" "$work/usr/share/doc/spkfeed/config.example.toml"
install -Dm0644 "$root/README.md" "$work/usr/share/doc/spkfeed/README.md"
install -Dm0644 "$root/README.de.md" "$work/usr/share/doc/spkfeed/README.de.md"
install -Dm0644 "$root/assets/logo.svg" "$work/usr/share/doc/spkfeed/assets/logo.svg"
install -Dm0644 "$root/LICENSE" "$work/usr/share/doc/spkfeed/copyright"
install -d -m0755 "$work/etc/spkfeed"
install -d -m0700 "$work/etc/spkfeed/secrets"

mkdir -p "$work/DEBIAN"
cat > "$work/DEBIAN/control" <<CONTROL
Package: spkfeed
Version: $version
Architecture: $arch
Maintainer: SoulInfernoDE <3682343+SoulInfernoDE@users.noreply.github.com>
Section: net
Priority: optional
Depends: ca-certificates
Description: package source for Synology Package Center
 spkfeed serves SPK packages from Forgejo or Gitea package registries,
 Forgejo, Gitea or GitHub releases, or a local directory as a package
 source that Synology DSM Package Center can add, with per-device
 filtering, signed download links and rate limiting.
CONTROL
cat > "$work/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
if [ "$1" = configure ] && [ ! -e /etc/spkfeed/config.toml ]; then
    echo "spkfeed: copy /usr/share/doc/spkfeed/config.example.toml to /etc/spkfeed/config.toml, then: systemctl enable --now spkfeed"
fi
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    if systemctl is-active --quiet spkfeed; then systemctl restart spkfeed || true; fi
fi
POSTINST
cat > "$work/DEBIAN/prerm" <<'PRERM'
#!/bin/sh
set -e
if [ -d /run/systemd/system ] && [ "$1" = remove ]; then
    systemctl stop spkfeed || true
    systemctl disable spkfeed || true
fi
PRERM
chmod 0755 "$work/DEBIAN/postinst" "$work/DEBIAN/prerm"

mkdir -p "$out"
dpkg-deb --root-owner-group --build "$work" "$out/spkfeed_${version}_${arch}.deb"
