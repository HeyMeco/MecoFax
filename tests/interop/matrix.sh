#!/usr/bin/env bash
# Runs the interop bench in several configurations against spandsp.
BIN=${1:?linux binary}
cd "$(dirname "$0")/../.."
run() { echo "######## $1"; shift; env "$@" tests/interop/run.sh "$BIN" 2>&1 | grep -E "^==|^ok|^sent|^failed|^retry|timeout" | grep -v registration; }
run "ECM, V.17 14400 (default)"
run "no ECM (both sides), V.17 14400" AST_ECM=no APP_ENV="-e MECOFAX_FAX_ECM=false"
run "ECM, V.29 9600"  APP_ENV="-e MECOFAX_FAX_MAX_SPEED=v29_9600"
run "no ECM, V.27ter 4800" AST_ECM=no APP_ENV="-e MECOFAX_FAX_ECM=false -e MECOFAX_FAX_MAX_SPEED=v27ter4800"
