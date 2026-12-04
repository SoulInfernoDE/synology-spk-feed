#!/bin/sh
# Builds a native DSM 7 package (SPK) from a static spkfeed binary.
#   packaging/build-spk.sh path/to/spkfeed x86_64|aarch64 [build number] [output-dir]
# The binary comes out of the Docker build stage, see build-deb.sh.
set -eu

bin=${1:?binary}
arch=${2:?architecture (x86_64 or aarch64)}
build=${3:-0001}
out=${4:-dist}
root=$(cd "$(dirname "$0")/.." && pwd)
src="$root/packaging/synology"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/target/bin" "$work/spk"
install -m 0755 "$bin" "$work/target/bin/spkfeed"
# The DSM app: a window with the web interface and its CGI program.
cp -R "$src/ui" "$work/target/ui"
find "$work/target/ui" -type d -exec chmod 755 {} +
find "$work/target/ui" -type f -exec chmod 644 {} +
chmod 755 "$work/target/ui/api.cgi"
# DSM serves the files without cache headers: new URLs after every update.
sed -i "s/\"\(app\.js\|app\.css\|theme\.js\)\"/\"\1?v=${version}-${build}\"/" "$work/target/ui/index.html"
install -m 0644 "$root/LICENSE" "$work/target/LICENSE"
# No LICENSE next to INFO: DSM would ask to accept it again on every update.
tar --owner=0 --group=0 --numeric-owner --sort=name -C "$work/target" -czf "$work/spk/package.tgz" .

cp -R "$src/conf" "$src/scripts" "$work/spk/"
chmod 755 "$work/spk/scripts/"*
cp "$src/PACKAGE_ICON.PNG" "$src/PACKAGE_ICON_256.PNG" "$work/spk/"

descriptions="description=\"$(tr -d '\n"' < "$src/descriptions/enu.txt")\""
for f in "$src"/descriptions/*.txt; do
  code=$(basename "$f" .txt)
  descriptions="$descriptions
description_${code}=\"$(tr -d '\n"' < "$f")\""
done
cat > "$work/spk/INFO" <<INFO
package="SPKFeed"
version="${version}-${build}"
os_min_ver="7.0-40000"
displayname="SPK Feed"
$descriptions
maintainer="SoulInfernoDE"
arch="$arch"
thirdparty="yes"
dsmuidir="ui"
dsmappname="SYNO.SDS.SPKFeed.Application"
startable="yes"
ctl_stop="yes"
silent_upgrade="yes"
support_center="no"
checksum="$(md5sum "$work/spk/package.tgz" | cut -d' ' -f1)"
INFO

mkdir -p "$out"
spk="$out/SPKFeed-${version}-${build}-${arch}.spk"
tar --owner=0 --group=0 --numeric-owner -C "$work/spk" -cf "$spk" INFO package.tgz conf scripts PACKAGE_ICON.PNG PACKAGE_ICON_256.PNG
echo "$spk"
