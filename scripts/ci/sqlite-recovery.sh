#!/usr/bin/env bash
# Service State recovery qualification. All exercised stores are disposable.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

case "$#:${1:-}" in
  0:)
    scripts/ci/rust-tests.sh --focused native::service_store::sqlite::
    scripts/ci/rust-tests.sh --focused native::service_store::tests::sqlite_production_scale_independent_mutations
    scripts/ci/rust-tests.sh --focused native::service_health::tests::previous_boot_reconciliation
    scripts/ci/rust-tests.sh --focused native::service_health::tests::reconcile_marks_target_list_failure_degraded
    scripts/ci/rust-tests.sh --focused native::service_health::tests::reconciliation_cannot_erase_newer_tab_custody
    ;;
  2:--bin)
    exec python3 -I scripts/ci/sqlite-recovery.py --bin "$2"
    ;;
  *)
    echo "Usage: scripts/ci/sqlite-recovery.sh [--bin <absolute-candidate-binary>]" >&2
    exit 2
    ;;
esac
