# Rejudge hackathon demo

Compare Pi and oi-kit on one fresh review of a small JavaScript change. Both use the same diff, model configuration, prompts, and read-only file tool. The Rust worker embeds `oi-kit-agent` directly.

## Run the demo locally

Install Node 22.19 or later, Bun, `just`, Rust via `rustup`, and Ollama. Start Ollama, then run these commands from the fork checkout.

```sh
bun install --frozen-lockfile
just build-cli
(cd oi-kit-worker && cargo build --locked)
ollama pull qwen3:4b-instruct
./demo/setup-fixture.sh
./demo/run-ollama.sh
```

The setup script creates a separate Git repo at `../rejudge-fixture`. Its `HEAD` passes all three tests. The working tree contains the one-line change under review. Run `node --test` inside the fixture after the demo to reveal the single failing test. Both scripts accept the path to the fixture as their first argument.

Use the helper with a dedicated Ollama instance. It unloads and reloads the model before each backend, giving each warm weights and an empty prompt cache. It runs Pi’s entire review followed by oi-kit’s. Each verdict reports wall time from the start of that backend’s review to its judge’s answer, including agent setup, both reviewers, file reads, and the judge. Within each review the two reviewers can run concurrently. Shared CLI startup and model preparation happen outside the timers.

Look for each backend reading `test/item-at.test.mjs` and check its verdict for the failing boundary case. To repeat in reverse order, run the helper again with oi-kit first.

```sh
REJUDGE_COMPARE_ORDER=oi-kit-first ./demo/run-ollama.sh
```

The Ollama helper uses temporary Pi and Rejudge config, with `qwen3:4b-instruct` in every role. Keep the fixture outside a tree with an existing `.rejudge/config.json`, since Rejudge gives project config priority. For another tool-capable model, set `OLLAMA_MODEL` to its tag and adjust `REJUDGE_OLLAMA_REASONING_EFFORT` if needed. To use your own Ollama, OpenCode Go, or OpenAI configuration, run the CLI directly from the fixture.

```sh
git diff | node ../rejudge/bin/rejudge.js --compare 'Review this change for regressions.'
```

Use `--compare-order oi-kit-first` to reverse the order when calling the CLI directly. Set `REJUDGE_OI_KIT_WORKER` to use a worker built at a different path. The comparison handles fresh reviews and disables judge follow-ups for both backends.
