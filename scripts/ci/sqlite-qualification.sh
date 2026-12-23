#!/usr/bin/env bash
# Exercise the exact same isolated Linux candidate across all three workflows.
set -euo pipefail
cd "$(dirname "$0")/../.."
if [[ $# != 4 || $1 != --bin || $3 != --chrome || $2 != /* || $4 != /* || ! -x $2 || ! -x $4 ]]; then
  echo 'Usage: scripts/ci/sqlite-qualification.sh --bin /absolute/candidate --chrome /absolute/chrome' >&2
  exit 2
fi
identity=$(sha256sum -- "$2" "$4")
python3 -I scripts/ci/sqlite-migration.py --bin "$2"
scripts/ci/sqlite-recovery.sh --bin "$2"
python3 -I scripts/ci/sqlite-maintenance.py --bin "$2" --chrome "$4"
sha256sum --check <<< "$identity"
