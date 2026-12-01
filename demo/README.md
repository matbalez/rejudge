# Rejudge hackathon demo

Compare Pi on Ollama with oi-kit’s standard in-process llama.cpp provider. Both review the same JavaScript diff using the same Qwen GGUF weights and a read-only file tool.

## Run the demo locally

On Apple Silicon, install Node 22.19 or later, Bun, `just`, Rust via `rustup`, CMake, the Xcode command-line tools, and Ollama.

Start a dedicated Ollama instance, then run these commands from the fork checkout.

```sh
bun install --frozen-lockfile
just build-cli
(cd oi-kit-worker && cargo build --locked --release --features local-inference)
ollama pull qwen3:4b-instruct
./demo/setup-fixture.sh
./demo/run-llamacpp.sh
```

The helper reads the `qwen3:4b-instruct` manifest from `OLLAMA_MODELS` (default `~/.ollama/models`), prints the model layer digest, and creates a temporary `.gguf` symlink to that layer for llama.cpp. For a custom model store you can also set `REJUDGE_LLAMA_GGUF` to the absolute path of the matching GGUF.

The setup script creates a separate Git repo at `../rejudge-fixture`. Its `HEAD` passes all three tests. The working tree contains the one-line change under review. Run `node --test` inside the fixture after the demo to reveal the single failing test. The setup and run scripts accept the path to the fixture as their first argument.

Each backend starts its review with warm weights and a fresh agent session. The helper unloads Ollama before each backend and gives the selected engine the same unrelated one-token warmup. Preparation is timed separately. The review timer starts just before the reviewers begin and includes both reviewers, file reads, and the judge’s answer.

oi-kit’s reviewers and judge share one resident llama.cpp model. Its standard provider creates a fresh inference context for each model call. Ollama can reuse prompt prefixes across calls within its review. Look for both reviewers reading `test/item-at.test.mjs` and check each verdict against the failing boundary case.

To reverse the order, run the same fixture with oi-kit first.

```sh
REJUDGE_COMPARE_ORDER=oi-kit-first ./demo/run-llamacpp.sh
```

To run the both-Ollama control with the same release worker and fixture, use the original helper.

```sh
REJUDGE_OI_KIT_WORKER="$PWD/oi-kit-worker/target/release/rejudge-oi-kit-worker" ./demo/run-ollama.sh
```

The Ollama helper uses temporary Pi and Rejudge config, with `qwen3:4b-instruct` in every role. Keep the fixture outside a tree with an existing `.rejudge/config.json`, since Rejudge gives project config priority. For another tool-capable model, set `OLLAMA_MODEL` to its tag and adjust `REJUDGE_OLLAMA_REASONING_EFFORT` if needed. To use your own Ollama, OpenCode Go, or OpenAI configuration, run the CLI directly from the fixture.

```sh
git diff | node ../rejudge/bin/rejudge.js --compare 'Review this change for regressions.'
```

Use `--compare-order oi-kit-first` to reverse the order when calling the CLI directly. Set `REJUDGE_OI_KIT_WORKER` to use a worker built at a different path. The comparison handles fresh reviews and disables judge follow-ups for both backends.

## Measured on Apple M3

On December 1, 2026, both backends used the same Qwen3-4B-Instruct-2507 Q4_K_M GGUF on a 16 GB M3 Mac. Its verified SHA-256 was `85e4a5b7b8ef0e48af0e8658f5aaab9c2324c76c1641493f4d1e25fce54b18b9`. The worker used oi-kit’s standard local provider from `0.1.0-alpha.15` with `llama-cpp-2` `0.1.146` and Metal enabled.

| Order | Pi / Ollama | oi-kit / llama.cpp | Output tokens (Pi / oi-kit) |
| --- | ---: | ---: | ---: |
| Pi first | 55.7 s | 59.0 s | 457 / 441 |
| oi-kit first | 51.7 s | 67.3 s | 430 / 404 |

Each review used five model calls. Ollama evaluated 1,059 and 1,032 uncached prompt tokens in the two runs. The in-process provider processed 2,514 and 2,481 input tokens. Both reviewers on each backend read the test, and all four verdicts identified the missed `index === items.length` boundary. Their line citations were inaccurate. The changed guard is on line 2 of `src/item-at.mjs`, and the failing assertion is on line 16 of `test/item-at.test.mjs`.

With Ollama unreachable, oi-kit on llama.cpp read and quoted a newly generated four-word phrase from disk. In the separate exact-ID check it called the read tool on a file containing `review-903e87a1` and answered `42`.
