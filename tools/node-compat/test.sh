#!/usr/bin/env bash
# Compare observable output with Node. The caller may point TSN at an installed compiler.
set -euo pipefail
cd "$(dirname "$0")/../.."
export TSN_NO_TELEMETRY=1 TSN_LIB="$PWD/lib" NODE_NO_DEPRECATION=1
compiler=${TSN:-"$PWD/target/release/tsn"}
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
# macOS doesn't ship GNU timeout. Bound both compiler runs and EOF waits.
if ! command -v timeout >/dev/null; then
  timeout() { perl -e 'alarm shift; exec @ARGV or die $!' "$@"; }
fi
cases=(
  v2_node_23_readline_fs_streams
  v2_node_readstream_eof
  v2_node_readable_iterator
  v2_node_builtin_registry
  v2_mod_15_node_star
  v2_node_http2_settings
  v2_node_events_listener_count
  v2_node_sys
  v2_node_reporters
  v2_node_mock
  v2_node_wasi
  v2_node_cluster_primary
  v2_node_punycode
  v2_node_inspector_promises
  v2_node_trace_events
  v2_node_util_timing
  v2_node_inspector_idle
  v2_node_repl_idle
  v2_node_module_global_paths
  v2_node_elu
  v2_node_elu_global
  v2_node_child_ipc
  v2_node_child_ipc_lifecycle
  v2_node_child_ipc_pending
  v2_node_dns_constants
  v2_node_fs_disposable
  v2_node_fs_vectors
  v2_node_fs_watch_signal
  v2_node_process_ref
  v2_node_stream_bytes
  v2_node_writable_call
  v2_node_stream_util_predicates
  v2_node_url_domain
  v2_node_util_parse_env
  v2_node_vm_context
  v2_node_vm_literal
  v2_node_vm_literal_refusals
  v2_node_vm_refusals
)
if (( $# )); then cases=("$@"); fi
for name in "${cases[@]}"; do
  file="tests/v2/$name.ts"
  if [[ -d "tests/v2/$name" ]]; then file="tests/v2/$name/main.ts"; fi
  timeout 30 node --no-deprecation "$file" > "$dir/node"
  test -s "$dir/node"
  timeout 180 "$compiler" run "$file" > "$dir/forge"
  diff -u "$dir/node" "$dir/forge"
  echo "Forge PASS $name"
  if [[ ${CHECK_RELEASE:-1} == 1 ]]; then
    timeout 300 "$compiler" build --release "$file" -o "$dir/program"
    timeout 30 "$dir/program" > "$dir/c"
    diff -u "$dir/node" "$dir/c"
    echo "Release PASS $name"
  fi
done
