#!/bin/sh
set -eu
sh scripts/sign.sh "$1"
exec "$@"
