#!/usr/bin/env bash
set -euo pipefail

if [[ $# -gt 1 ]]; then
  printf 'Usage: %s [fixture-directory]\n' "$0" >&2
  exit 2
fi

rejudge_root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
fixture=${1:-"$rejudge_root/../rejudge-fixture"}
cd -- "$fixture"
if git diff --quiet -- src/item-at.mjs; then
  printf 'The fixture needs the unstaged change in src/item-at.mjs.\n' >&2
  exit 1
fi

export OLLAMA_HOST=${OLLAMA_HOST:-http://127.0.0.1:11434}
export OLLAMA_MODEL=${OLLAMA_MODEL:-qwen3:4b-instruct}
export REJUDGE_DEMO_OLLAMA_MODEL="$OLLAMA_MODEL"
export REJUDGE_OLLAMA_REASONING_EFFORT=${REJUDGE_OLLAMA_REASONING_EFFORT:-none}

demo_config=$(mktemp -d "${TMPDIR:-/tmp}/rejudge-demo.XXXXXX")
trap 'rm -rf -- "$demo_config"' EXIT
export XDG_CONFIG_HOME="$demo_config/config"
export PI_CODING_AGENT_DIR="$demo_config/pi"

unset REJUDGE_DEMO_LOCAL_GGUF
if [[ ${REJUDGE_DEMO_OI_ENGINE:-ollama} == local-inference ]]; then
  export REJUDGE_DEMO_LOCAL_GGUF="$demo_config/model.gguf"
  node "$rejudge_root/demo/link-ollama-gguf.mjs" "$REJUDGE_DEMO_LOCAL_GGUF"
fi

node --input-type=module <<'EOF'
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const { OLLAMA_HOST, OLLAMA_MODEL, PI_CODING_AGENT_DIR, XDG_CONFIG_HOME } = process.env;
const host = (OLLAMA_HOST.includes("://") ? OLLAMA_HOST : `http://${OLLAMA_HOST}`).replace(/\/+$/, "");
const baseUrl = host.endsWith("/v1") ? host : `${host}/v1`;
const role = `ollama/${OLLAMA_MODEL}@low`;

mkdirSync(PI_CODING_AGENT_DIR, { recursive: true });
writeFileSync(join(PI_CODING_AGENT_DIR, "models.json"), JSON.stringify({
  providers: {
    ollama: {
      baseUrl,
      api: "openai-completions",
      apiKey: "ollama",
      compat: { supportsDeveloperRole: false, supportsReasoningEffort: true, maxTokensField: "max_tokens" },
      models: [{
        id: OLLAMA_MODEL,
        name: OLLAMA_MODEL,
        reasoning: true,
        thinkingLevelMap: { low: process.env.REJUDGE_OLLAMA_REASONING_EFFORT },
        input: ["text"],
        contextWindow: 8192,
        maxTokens: 2048,
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
      }],
    },
  },
}));

const rejudgeConfig = join(XDG_CONFIG_HOME, "rejudge");
mkdirSync(rejudgeConfig, { recursive: true });
writeFileSync(join(rejudgeConfig, "config.json"), JSON.stringify({
  reviewers: [role, role],
  judge: role,
}));
EOF

git diff -- src/item-at.mjs | node "$rejudge_root/bin/rejudge.js" --compare --compare-order "${REJUDGE_COMPARE_ORDER:-pi-first}" \
  'Review this diff. Use the read tool to inspect test/item-at.test.mjs. Report any regression in two or three sentences with its file and line.'
