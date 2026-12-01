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

During the run, look for file-read events from both backends and check each verdict for the failing boundary case. The recorded times reflect a concurrent run against one model server. Rejudge’s standard CLI remains available without `--compare`.

The Ollama helper uses temporary Pi and Rejudge config, with `qwen3:4b-instruct` in every role. Keep the fixture outside a tree with an existing `.rejudge/config.json`, since Rejudge gives project config priority. For another tool-capable model, set `OLLAMA_MODEL` to its tag and adjust `REJUDGE_OLLAMA_REASONING_EFFORT` if needed. To use your own Ollama, OpenCode Go, or OpenAI configuration, run the CLI directly from the fixture.

```sh
git diff | node ../rejudge/bin/rejudge.js --compare 'Review this change for regressions.'
```

Set `REJUDGE_OI_KIT_WORKER` to use a worker built at a different path. The comparison handles fresh reviews and disables judge follow-ups for both backends.
