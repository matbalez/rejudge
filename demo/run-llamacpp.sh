#!/usr/bin/env bash
set -euo pipefail

demo_dir=$(cd -- "$(dirname -- "$0")" && pwd -P)
export REJUDGE_DEMO_OI_ENGINE=local-inference
export REJUDGE_OI_KIT_WORKER=${REJUDGE_OI_KIT_WORKER:-"$demo_dir/../oi-kit-worker/target/release/rejudge-oi-kit-worker"}
exec "$demo_dir/run-ollama.sh" "$@"
