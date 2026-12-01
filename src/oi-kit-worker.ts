import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

interface WorkerRequest {
  cwd: string;
  model: string;
  reasoning: string;
  prompt: string;
  systemPrompt: string;
  tools: boolean;
}

interface PendingTurn {
  resolve: (text: string) => void;
  reject: (error: Error) => void;
  onTool?: (name: string, path?: string) => void;
}

/** One worker multiplexes all the oi-kit turns, identified by their request IDs. */
export function startOiKitWorker() {
  const executable = process.platform === "win32" ? "rejudge-oi-kit-worker.exe" : "rejudge-oi-kit-worker";
  const binary = process.env.REJUDGE_OI_KIT_WORKER ||
    fileURLToPath(new URL(`../oi-kit-worker/target/debug/${executable}`, import.meta.url));
  const worker = spawn(binary, [], { stdio: ["pipe", "pipe", "inherit"] });
  const lines = createInterface({ input: worker.stdout });
  const pending = new Map<string, PendingTurn>();
  let failed: Error | undefined;

  const fail = (error: Error): void => {
    failed ??= error;
    for (const turn of pending.values()) {
      turn.reject(failed);
    }
    pending.clear();
  };

  worker.on("error", (error) => {
    const message = error.message;
    fail(new Error(`could not start oi-kit worker at ${binary} (${message}). Run cargo build --locked in oi-kit-worker or set REJUDGE_OI_KIT_WORKER.`));
  });
  worker.stdin.on("error", (error) => fail(new Error(`oi-kit worker input failed: ${error.message}`)));
  const closed = new Promise<void>((resolve) => {
    worker.once("close", (code, signal) => {
      fail(new Error(`oi-kit worker exited (${signal ?? code})`));
      resolve();
    });
  });

  lines.on("line", (line) => {
    try {
      const reply = JSON.parse(line) as { id?: unknown; type?: unknown; name?: unknown; path?: unknown; text?: unknown; error?: unknown };
      const turn = typeof reply?.id === "string" ? pending.get(reply.id) : undefined;
      if (!turn || typeof reply.id !== "string") throw new Error("unknown request ID");

      if (reply.type === "tool" && typeof reply.name === "string") {
        turn.onTool?.(reply.name, typeof reply.path === "string" ? reply.path : undefined);
      } else if (reply.type === "result" && typeof reply.text === "string") {
        pending.delete(reply.id);
        turn.resolve(reply.text);
      } else if (reply.type === "error" && typeof reply.error === "string") {
        pending.delete(reply.id);
        turn.reject(new Error(reply.error));
      } else {
        throw new Error("unexpected reply type");
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      fail(new Error(`invalid oi-kit worker reply: ${message}`));
      worker.kill();
    }
  });

  function send(id: string, options: WorkerRequest | { type: "preload"; model: string }, onTool?: PendingTurn["onTool"]): Promise<string> {
    if (failed) return Promise.reject(failed);
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject, onTool });
      worker.stdin.write(`${JSON.stringify({ id, ...options })}\n`);
    });
  }

  return {
    prompt: send,
    preload(model: string): Promise<string> {
      return send("warmup", { type: "preload", model });
    },
    close(): Promise<void> {
      worker.stdin.end();
      return closed;
    },
  };
}
