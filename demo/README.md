# Rejudge hackathon demo

Compare Pi on Ollama with oi-kit on Eredu, the native engine in [oi-kit-inference](https://github.com/aaif-goose/oi-kit-inference). Both review the same JavaScript diff using the same Qwen GGUF weights and a read-only file tool. The Rust worker runs both the oi-kit agent and Eredu inference in-process.

## Run the demo locally

The native demo targets an Apple Silicon Mac with Metal. Install Node 22.19 or later, Bun, `just`, Rust via `rustup`, Ollama, CMake, and Xcode 26.2 or newer with the Metal toolchain. See the engine’s [macOS setup](https://github.com/aaif-goose/oi-kit-inference/blob/94a832f46822561c00e5d953a57b922ecb10f388/oi-kit-inference-backend-mlx/doc/platforms.md#macos-on-apple-silicon).

Start a dedicated Ollama instance, then run these commands from the fork checkout.

```sh
bun install --frozen-lockfile
just build-cli
(cd oi-kit-worker && cargo build --locked --release --features eredu)
ollama pull qwen3:4b-instruct
./demo/setup-fixture.sh
./demo/run-eredu.sh
```

The helper reads the `qwen3:4b-instruct` manifest from `OLLAMA_MODELS` (default `~/.ollama/models`), prints the model layer digest, and creates a temporary `.gguf` symlink to that layer for Eredu. For a custom model store you can also set `REJUDGE_EREDU_GGUF` to the absolute path of the matching GGUF.

The setup script creates a separate Git repo at `../rejudge-fixture`. Its `HEAD` passes all three tests. The working tree contains the one-line change under review. Run `node --test` inside the fixture after the demo to reveal the single failing test. The setup and run scripts accept the path to the fixture as their first argument.

Each engine starts its review with warm weights and no cached review prompts. Both can reuse prompt prefixes within a review. Eredu’s in-memory store belongs to that worker, which exits after the judge finishes. The helper unloads Ollama before each backend starts and reports model preparation time separately. The verdict timer covers agent setup, both reviewers, tool calls, and the judge. The two reviewer tasks can run concurrently within a backend. Look for each backend reading `test/item-at.test.mjs` and check its verdict for the failing boundary case.

To reverse the order, run the same fixture with oi-kit first.

```sh
REJUDGE_COMPARE_ORDER=oi-kit-first ./demo/run-eredu.sh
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

On December 1, 2026, both backends ran the fixture on one 16 GB M3 Mac with the same Qwen3-4B-Instruct-2507 Q4_K_M weights. The verified GGUF SHA-256 was `85e4a5b7b8ef0e48af0e8658f5aaab9c2324c76c1641493f4d1e25fce54b18b9`. Eredu used MLX on Metal at [revision 94a832f](https://github.com/aaif-goose/oi-kit-inference/commit/94a832f46822561c00e5d953a57b922ecb10f388).

| Order | Pi on Ollama | oi-kit on Eredu | Output tokens (Pi / oi-kit) |
| --- | ---: | ---: | ---: |
| Pi first | 44.9 s | 50.9 s | 432 / 432 |
| oi-kit first | 40.5 s | 54.6 s | 414 / 399 |

Each review made five model calls. Both reviewers on each backend read the test, and both judges identified the off-by-one regression in both runs. Their line citations were inaccurate. The changed guard is on line 2 of `src/item-at.mjs` and the failing assertion is on line 16 of `test/item-at.test.mjs`.

In a separate file-read check with Ollama unreachable, the native worker returned a randomly generated four-word phrase from disk. Exact ID copying was less reliable. Asked for the contents of a file holding `review-903e87a1`, oi-kit on Eredu answered `42` and the same oi-kit worker on Ollama answered `903e87a1`.
