#!/usr/bin/env bash
set -euo pipefail

manifest_path="${CARGO_MANIFEST_PATH:-cli/Cargo.toml}"
profile="${CARGO_TEST_PROFILE:-}"
test_stack_bytes="${RUST_TEST_STACK_SIZE_BYTES:-16777216}"
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"

export RUST_MIN_STACK="$test_stack_bytes"

if [[ ! "$RUST_MIN_STACK" =~ ^[0-9]+$ ]] ||
  ((RUST_MIN_STACK < 2097152 || RUST_MIN_STACK > 67108864)); then
  echo "RUST_TEST_STACK_SIZE_BYTES must be an integer from 2097152 through 67108864" >&2
  exit 2
fi

cargo_test=("$script_dir/cargo-safe.sh" test --manifest-path "$manifest_path")
candidate_cargo_test=("$script_dir/cargo-safe.sh" test -p agent-browser-candidate --manifest-path "$repo_root/Cargo.toml")
challenge_control_cargo_test=("$script_dir/cargo-safe.sh" test -p agent-browser-challenge-control --manifest-path "$repo_root/Cargo.toml")
cdp_cargo_test=("$script_dir/cargo-safe.sh" test -p agent-browser-cdp --manifest-path "$repo_root/Cargo.toml")
desktop_services_cargo_test=("$script_dir/cargo-safe.sh" test -p agent-browser-desktop-services --manifest-path "$repo_root/Cargo.toml")
lease_authority_cargo_test=("$script_dir/cargo-safe.sh" test -p agent-browser-lease-authority --manifest-path "$repo_root/Cargo.toml")
if [[ -n "$profile" ]]; then
  cargo_test+=(--profile "$profile")
  candidate_cargo_test+=(--profile "$profile")
  challenge_control_cargo_test+=(--profile "$profile")
  cdp_cargo_test+=(--profile "$profile")
  desktop_services_cargo_test+=(--profile "$profile")
  lease_authority_cargo_test+=(--profile "$profile")
fi

usage() {
  echo "Usage: scripts/ci/rust-tests.sh [--focused <filter> | --compartment <name> | --list-compartments]"
  echo "Compartments: candidate, challenge-control, desktop-services, lease-authority, transport, cli-native, cli-native-actions, cli-native-browser, cli-native-service, cli-native-stream, cli-native-other, cli-workstation, cli-core, cli-integration"
}

focused_test_requires_dashboard() {
  # libtest matches a filter anywhere in the full test name. These four tests
  # probe the dashboard asset manifest as part of current-installation proof.
  local module="workstation_install::current_selection::tests" test_name
  for test_name in \
    recovery_observes_selected_dashboard_assets_not_controller_assets \
    recovery_rejects_dashboard_claiming_another_executable \
    accepted_upgrade_recovery_allows_absent_presentation_with_live_physical_proof \
    unrelated_terminal_history_requires_current_payload_host_and_dashboard_proof; do
    if [[ "$module::$test_name" == *"$1"* ]]; then
      return 0
    fi
  done
  return 1
}

require_built_dashboard() {
  # The physical current-installation tests are compiled only on Linux.
  if [[ "$(uname -s)" != Linux ]]; then
    return 0
  fi

  local dashboard_out="$repo_root/packages/dashboard/out"
  local index="$dashboard_out/index.html" javascript placeholder_status=0
  if [[ -f "$index" && -s "$index" && -r "$index" ]]; then
    # Use the placeholder marker and script layout from dashboard_assets_built
    # in cli/src/native/stream/http.rs.
    LC_ALL=C grep -aFq -- "Dashboard not built." "$index" || placeholder_status=$?
    if [[ "$placeholder_status" -eq 1 ]] &&
      javascript="$(find "$dashboard_out/_next/static" -type f -name '*.js' -size +0c -print -quit 2>/dev/null)" &&
      [[ -n "$javascript" ]]; then
      return 0
    fi
  fi

  printf '%s\n' \
    "dashboard_test_setup_required: Dashboard-dependent installation tests require a built dashboard in $dashboard_out." \
    "Run pnpm build:dashboard from $repo_root, then retry the same test command." >&2
  return 78
}

run_cli_isolated() {
  local test_root status
  test_root="$(mktemp -d "${TMPDIR:-/tmp}/agent-browser-rust-home.XXXXXX")"
  mkdir -p "$test_root/home" "$test_root/config" "$test_root/data" \
    "$test_root/state" "$test_root/cache" "$test_root/runtime"
  chmod 700 "$test_root/runtime"
  status=0
  env \
    HOME="$test_root/home" \
    XDG_CONFIG_HOME="$test_root/config" \
    XDG_DATA_HOME="$test_root/data" \
    XDG_STATE_HOME="$test_root/state" \
    XDG_CACHE_HOME="$test_root/cache" \
    AGENT_BROWSER_CARGO_ADMISSION_DIR="${AGENT_BROWSER_CARGO_ADMISSION_DIR:-${XDG_RUNTIME_DIR:-/tmp}/agent-browser-cargo-${UID}}" \
    XDG_RUNTIME_DIR="$test_root/runtime" \
    CARGO_HOME="$cargo_home" \
    RUSTUP_HOME="$rustup_home" \
    "${cargo_test[@]}" "$@" || status=$?
  rm -rf "$test_root"
  return "$status"
}

run_transport() {
  echo "Running Rust compartment: transport"
  "${cdp_cargo_test[@]}"
}

run_candidate() {
  echo "Running Rust compartment: candidate"
  "${candidate_cargo_test[@]}"
}

run_challenge_control() {
  echo "Running Rust compartment: challenge-control"
  "${challenge_control_cargo_test[@]}"
}

run_lease_authority() {
  echo "Running Rust compartment: lease-authority"
  "${lease_authority_cargo_test[@]}"
}

run_desktop_services() {
  echo "Running Rust compartment: desktop-services"
  "${desktop_services_cargo_test[@]}"
}

run_cli_native() {
  echo "Running Rust compartment: cli-native"
  run_cli_isolated --bin agent-browser native:: -- --test-threads=1
}

run_cli_native_actions() {
  echo "Running Rust compartment: cli-native-actions"
  run_cli_isolated --bin agent-browser native::action -- --test-threads=1
}

run_cli_native_browser() {
  echo "Running Rust compartment: cli-native-browser"
  run_cli_isolated --bin agent-browser native::browser -- --test-threads=1
}

run_cli_native_service() {
  echo "Running Rust compartment: cli-native-service"
  run_cli_isolated --bin agent-browser native::service -- --test-threads=1
}

run_cli_native_service_without_performance_oracle() {
  echo "Running Rust compartment: cli-native-service"
  run_cli_isolated --bin agent-browser native::service -- \
    --skip native::service_store::tests::production_scale_independent_mutations_do_not_timeout_behind_slow_preparation \
    --skip native::service_store::tests::sqlite_production_scale_independent_mutations_do_not_timeout_behind_slow_preparation \
    --test-threads=1
}

run_cli_native_service_performance_oracle() {
  echo "Running Rust compartment: cli-native-service-performance"
  run_cli_isolated --bin agent-browser \
    -- --exact \
    native::service_store::tests::production_scale_independent_mutations_do_not_timeout_behind_slow_preparation \
    native::service_store::tests::sqlite_production_scale_independent_mutations_do_not_timeout_behind_slow_preparation \
    --test-threads=1
}

run_cli_native_stream() {
  echo "Running Rust compartment: cli-native-stream"
  run_cli_isolated --bin agent-browser native::stream -- --test-threads=1
}

run_cli_native_other() {
  echo "Running Rust compartment: cli-native-other"
  run_cli_isolated --bin agent-browser native:: -- \
    --skip native::action \
    --skip native::browser \
    --skip native::service \
    --skip native::stream \
    --test-threads=1
}

run_cli_core() {
  echo "Running Rust compartment: cli-core"
  run_cli_isolated --bin agent-browser -- \
    --skip native:: \
    --skip workstation \
    --test-threads=1
}

run_cli_workstation() {
  echo "Running Rust compartment: cli-workstation"
  run_cli_isolated --bin agent-browser workstation -- --test-threads=1
}

run_cli_integration() {
  echo "Running Rust compartment: cli-integration"
  run_cli_isolated \
    --test close_scope \
    --test remote_view_doctor_scope \
    --test service_state_validation \
    --test session_supervisor \
    -- --test-threads=1
}

run_compartment() {
  case "$1" in
    candidate) run_candidate ;;
    challenge-control) run_challenge_control ;;
    desktop-services) run_desktop_services ;;
    lease-authority) run_lease_authority ;;
    transport) run_transport ;;
    cli-native) run_cli_native ;;
    cli-native-actions) run_cli_native_actions ;;
    cli-native-browser) run_cli_native_browser ;;
    cli-native-service) run_cli_native_service ;;
    cli-native-stream) run_cli_native_stream ;;
    cli-native-other) run_cli_native_other ;;
    cli-workstation) run_cli_workstation ;;
    cli-core) run_cli_core ;;
    cli-integration) run_cli_integration ;;
    *)
      echo "Unknown Rust test compartment: $1" >&2
      usage >&2
      return 2
      ;;
  esac
}

run_and_record() {
  local name="$1" runner="$2" log_root="$3" started_at status
  started_at=$SECONDS
  status=0
  "$runner" >"$log_root/$name.log" 2>&1 || status=$?
  printf '%s=%s elapsedSeconds=%s\n' "$name" "$status" "$((SECONDS - started_at))" \
    >"$log_root/$name.result"
  return "$status"
}

run_comprehensive() {
  local log_root native_pid support_pid native_status support_status performance_status started_at
  local base_target_dir native_target_dir support_target_dir
  log_root="$(mktemp -d "${TMPDIR:-/tmp}/agent-browser-rust-tests.XXXXXX")"
  trap 'rm -rf "$log_root"' RETURN
  started_at=$SECONDS
  base_target_dir="${CARGO_TARGET_DIR:-$repo_root/cli/target}"
  native_target_dir="$base_target_dir/comprehensive-native"
  support_target_dir="$base_target_dir/comprehensive-support"

  echo "Running comprehensive Rust tests in two isolated serial lanes"
  echo "Rust test thread stack: $RUST_MIN_STACK bytes"

  set +e
  (
    export CARGO_TARGET_DIR="$native_target_dir"
    lane_status=0
    run_and_record cli-native-actions run_cli_native_actions "$log_root" || lane_status=1
    run_and_record cli-native-service run_cli_native_service_without_performance_oracle "$log_root" || lane_status=1
    run_and_record cli-native-other run_cli_native_other "$log_root" || lane_status=1
    run_and_record cli-core run_cli_core "$log_root" || lane_status=1
    exit "$lane_status"
  ) &
  native_pid=$!
  (
    export CARGO_TARGET_DIR="$support_target_dir"
    lane_status=0
    run_and_record cli-workstation run_cli_workstation "$log_root" || lane_status=1
    run_and_record cli-native-browser run_cli_native_browser "$log_root" || lane_status=1
    run_and_record cli-native-stream run_cli_native_stream "$log_root" || lane_status=1
    run_and_record candidate run_candidate "$log_root" || lane_status=1
    run_and_record challenge-control run_challenge_control "$log_root" || lane_status=1
    run_and_record desktop-services run_desktop_services "$log_root" || lane_status=1
    run_and_record lease-authority run_lease_authority "$log_root" || lane_status=1
    run_and_record transport run_transport "$log_root" || lane_status=1
    run_and_record cli-integration run_cli_integration "$log_root" || lane_status=1
    exit "$lane_status"
  ) &
  support_pid=$!

  wait "$native_pid"
  native_status=$?
  wait "$support_pid"
  support_status=$?

  performance_status=0
  CARGO_TARGET_DIR="$native_target_dir" \
    run_and_record cli-native-service-performance \
      run_cli_native_service_performance_oracle "$log_root" || performance_status=1
  if [[ "$performance_status" -ne 0 ]]; then
    native_status=1
  fi
  set -e

  for compartment in cli-native-actions cli-native-service cli-native-other \
    cli-workstation cli-native-browser cli-native-stream cli-core candidate challenge-control desktop-services lease-authority transport cli-integration \
    cli-native-service-performance; do
    cat "$log_root/$compartment.log"
    cat "$log_root/$compartment.result"
  done
  printf 'Rust comprehensive result: nativeLane=%s supportLane=%s elapsedSeconds=%s\n' \
    "$native_status" "$support_status" "$((SECONDS - started_at))"

  if [[ "$native_status" -ne 0 || "$support_status" -ne 0 ]]; then
    return 1
  fi
}

case "${1:-}" in
  "")
    require_built_dashboard
    run_comprehensive
    ;;
  --focused)
    if [[ $# -ne 2 || -z "$2" || "$2" == -* ]]; then
      usage >&2
      exit 2
    fi
    if focused_test_requires_dashboard "$2"; then
      require_built_dashboard
    fi
    echo "Running focused CLI Rust tests: $2"
    run_cli_isolated --bin agent-browser "$2" -- --test-threads=1
    ;;
  --compartment)
    if [[ $# -ne 2 || -z "$2" ]]; then
      usage >&2
      exit 2
    fi
    if [[ "$2" == cli-workstation ]]; then
      require_built_dashboard
    fi
    run_compartment "$2"
    ;;
  --list-compartments)
    printf '%s\n' candidate challenge-control desktop-services lease-authority transport cli-native cli-native-actions cli-native-browser \
      cli-native-service cli-native-stream cli-native-other cli-workstation cli-core cli-integration
    ;;
  -h|--help)
    usage
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac
