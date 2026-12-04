#!/bin/sh
# Hands the request to spkfeed, which answers signed-in DSM administrators only.
pkg=${SCRIPT_NAME#*/3rdparty/}
pkg=${pkg%%/*}
case "$pkg" in '' | *[!A-Za-z0-9_-]*) pkg=SPKFeed ;; esac
exec "/var/packages/$pkg/target/bin/spkfeed" ui-api "/var/packages/$pkg/var"
