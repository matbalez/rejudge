// Pure CLI argument handling — no I/O, no side effects, so it can be unit-tested.
// `cli.ts` (the bin entry) imports these and does the actual file/config/review I/O.
import { parseArgs } from "node:util";

export const USAGE = `usage: rejudge ["your question"] | rejudge -f <file>
       command | rejudge ["instruction"]

  positional       the question/instruction; when stdin is piped, it comes first
                   and the piped content follows after a blank line
  -f, --file       read the prompt from a file instead of the command line
  (stdin)          with no -f, stdin is the prompt or the positional payload
                   (e.g. \`cmd | rejudge\` or \`cmd | rejudge "instruction"\`)
      --unsafe,    give reviewers the full tool set (edit/write/bash) — they can
      --full       change files and run shell in the cwd; default is read-only
                   (read/grep/find/ls)
      --resume ID  follow up on a prior run: resume its reviewer and judge sessions
                   with their earlier context (the prompt is the follow-up).
                   Run directories become eligible for best-effort cleanup after
                   ~24h after the last successful request when a later fresh run
                   starts; cleanup is not guaranteed.
      --history    list saved runs as JSON without models, config, or stdin input
      --compare    time fresh Pi and oi-kit reviews one at a time
      --compare-order pi-first|oi-kit-first
                   choose which backend runs first with --compare (default pi-first)
      --conversation-id ID
                   caller's conversation ID for history lookup and new runs;
                   resume keeps the saved run's original conversation
  -h, --help       show this help

Agents: pass your conversation ID whenever available. Before creating a new run,
check --history (with --conversation-id when available), including after compaction.
A known ID for the relevant review in this conversation can be resumed directly.
Follow-up code changes continue that review; independent questions start a new run.
Strongly discouraged: resuming another conversation's run mixes unrelated context.
Missing ID or no matches falls back to the latest five runs in this directory only.
Both scopes show at most five runs, ordered by last successful request, with bounded
question previews and total counts. Empty history succeeds. --history ignores stdin
and cannot be combined with a prompt, file, resume, or reviewer options.

Config: nearest .rejudge/config.json from <cwd> up through parent folders, else ~/.config/rejudge/config.json.
Key:    set OPENCODE_API_KEY in the environment (or use Pi's stored auth).`;

export type CompareOrder = "pi-first" | "oi-kit-first";

interface ReviewFlags {
  fullTools: boolean;
  resume?: string;
  promptAdds?: (string | undefined)[];
  conversationId?: string;
  compare?: true;
  compareOrder?: CompareOrder;
}

export type CliArgs =
  | { kind: "help" }
  | { kind: "history"; conversationId?: string }
  | ({ kind: "prompt"; text: string } & ReviewFlags)
  | ({ kind: "file"; path: string } & ReviewFlags)
  | ({ kind: "stdin" } & ReviewFlags)
  | { kind: "error"; message: string };

export function combinePromptInput(instruction: string, input: string): string {
  return input.trim() === "" ? instruction : `${instruction}\n\n${input}`;
}

/** Matches a `--prompt-add-<N>` flag, optionally with an `=value`. The `s` flag lets a `=value` span newlines. */
const PROMPT_ADD_RE = /^--prompt-add-(\d+)(?:=(.*))?$/s;

/**
 * TESTING-ONLY (not a product feature, never exposed by the `rejudge` tool): pull
 * `--prompt-add-<N>` flags out of argv before {@link parseArgs} sees them (it would reject them as
 * unknown). Each appends a per-panel instruction to the otherwise byte-identical prompt of panel
 * member N (1-based) — the only sanctioned way to break the "every agent gets the same input"
 * invariant, used to force panel divergence and reproduce cross-examination scenarios.
 *
 * Returns the remaining argv plus a `promptAdds` array index-aligned with the panel (0-based;
 * `undefined` in unset slots), or an `error` message. The N-vs-panel-size check needs the config,
 * so it happens later in `cli.ts`; here we only reject a 0 index, a missing value, or a duplicate.
 */
function extractPromptAdds(
  argv: string[],
): { rest: string[]; promptAdds?: (string | undefined)[] } | { error: string } {
  const rest: string[] = [];
  const byIndex = new Map<number, string>();

  for (let i = 0; i < argv.length; i++) {
    const match = PROMPT_ADD_RE.exec(argv[i]);
    if (!match) {
      rest.push(argv[i]);
      continue;
    }

    const n = Number(match[1]);
    if (n < 1) {
      return { error: `--prompt-add-${match[1]} must use a 1-based panel index (the first panel member is --prompt-add-1)` };
    }

    let value: string;
    if (match[2] !== undefined) {
      value = match[2];
    } else {
      if (i + 1 >= argv.length) return { error: `--prompt-add-${n} needs a text value` };
      value = argv[++i];
    }

    const idx = n - 1;
    if (byIndex.has(idx)) return { error: `--prompt-add-${n} given more than once` };
    byIndex.set(idx, value);
  }

  if (byIndex.size === 0) return { rest };

  const length = Math.max(...byIndex.keys()) + 1;
  const promptAdds = Array.from({ length }, (_, i) => byIndex.get(i));
  return { rest, promptAdds };
}

/**
 * Parse argv (without the node/script prefix) into an intent. Never throws — a parse
 * failure (unknown flag, `-f` without a value) comes back as `{ kind: "error" }`.
 * A prompt comes from a positional question, `-f`, or stdin. A positional question can also
 * carry piped stdin as its payload; `cli.ts` does the actual read and combines both parts.
 * With no positional and no `-f`, stdin is the whole prompt.
 * `--unsafe` and `--full` are synonyms that enable the full tool set; absent → false
 * (read-only default).
 */
export function parseCliArgs(argv: string[]): CliArgs {
  // Pull the testing-only --prompt-add-N flags out first; parseArgs would reject them as unknown.
  const extracted = extractPromptAdds(argv);
  if ("error" in extracted) return { kind: "error", message: extracted.error };
  const { rest, promptAdds } = extracted;

  let values: { file?: string; help?: boolean; unsafe?: boolean; full?: boolean; resume?: string; history?: boolean; compare?: boolean; "compare-order"?: string; "conversation-id"?: string };
  let positionals: string[];
  try {
    ({ values, positionals } = parseArgs({
      args: rest,
      options: {
        file: { type: "string", short: "f" },
        help: { type: "boolean", short: "h" },
        unsafe: { type: "boolean" },
        full: { type: "boolean" },
        resume: { type: "string" },
        history: { type: "boolean" },
        compare: { type: "boolean" },
        "compare-order": { type: "string" },
        "conversation-id": { type: "string" },
      },
      allowPositionals: true,
    }));
  } catch (err) {
    return { kind: "error", message: err instanceof Error ? err.message : String(err) };
  }

  if (values.help) return { kind: "help" };

  const compareOrder = values["compare-order"];
  if (compareOrder !== undefined) {
    if (!values.compare) return { kind: "error", message: "--compare-order requires --compare" };
    if (compareOrder !== "pi-first" && compareOrder !== "oi-kit-first") {
      return { kind: "error", message: "--compare-order must be pi-first or oi-kit-first" };
    }
  }

  const conversationId = values["conversation-id"]?.trim() || undefined;
  if (values.history) {
    if (values.compare) return { kind: "error", message: "--compare cannot be combined with --history" };
    if (positionals.length || values.file !== undefined || values.resume !== undefined || values.unsafe || values.full || promptAdds) {
      return { kind: "error", message: "--history cannot be combined with a prompt, file, resume, or reviewer options" };
    }
    return { kind: "history", conversationId };
  }

  // --unsafe and --full are synonyms: either one opts into the full (write) tool set.
  const fullTools = (values.unsafe ?? false) || (values.full ?? false);
  const fileVal = values.file;
  const question = positionals.join(" ").trim();

  // --resume <id>: follow up on a prior run. A follow-up still needs a prompt (the question),
  // so an empty --resume value is an error; the prompt itself is validated by the source below.
  let resume: string | undefined;
  if (values.resume !== undefined) {
    resume = values.resume.trim();
    if (resume === "") return { kind: "error", message: "--resume needs a run id" };
  }

  if (values.compare && (resume !== undefined || fullTools || promptAdds !== undefined || conversationId !== undefined)) {
    return { kind: "error", message: "--compare only runs fresh read-only reviews and cannot be combined with resume, conversation, or reviewer options" };
  }
  const flags: ReviewFlags = { fullTools, resume, promptAdds, conversationId };
  if (values.compare) {
    flags.compare = true;
    flags.compareOrder = compareOrder;
  }

  if (fileVal !== undefined && question !== "") {
    return { kind: "error", message: "use either -f <file> or a positional question, not both" };
  }
  if (fileVal !== undefined) {
    const path = fileVal.trim();
    if (path === "") return { kind: "error", message: "-f needs a file path" };
    return { kind: "file", path, ...flags };
  }

  // No positional and no -f → the prompt comes from stdin. The actual read and the
  // "is this a bare interactive terminal?" guard live in cli.ts (this stays I/O-free).
  if (question === "") return { kind: "stdin", ...flags };
  return { kind: "prompt", text: question, ...flags };
}
