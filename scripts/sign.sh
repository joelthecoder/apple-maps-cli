#!/bin/sh
set -eu
identities=$(/usr/bin/security find-identity -v -p codesigning | /usr/bin/awk '/"Apple Development: / {print $2}')
if [ -n "${SIGNING_IDENTITY:-}" ]; then
    identities=$(printf '%s\n' "$identities" | /usr/bin/grep -Fxi -- "$SIGNING_IDENTITY" || true)
fi
if [ "$(printf '%s\n' "$identities" | /usr/bin/grep -c .)" != 1 ]; then
    echo 'Expected one valid Apple Development identity. Set SIGNING_IDENTITY to its SHA-1 fingerprint.' >&2
    exit 1
fi
for binary do
    /usr/bin/codesign --force --sign "$identities" "$binary"
    /usr/bin/codesign --verify --strict "$binary"
done
