import { open, readFile, symlink } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

// An Ollama tag selects a manifest. Only its model layer contains the weights.
async function findWeights(model) {
  const parts = model.split("/");
  const [name, tag = "latest"] = parts.pop().split(":");
  const registry = parts.length && /[.:]|^localhost$/.test(parts[0]) ? parts.shift() : "registry.ollama.ai";
  const namespace = parts.length ? parts : ["library"];
  if ([registry, ...namespace, name, tag].some((part) => !part || part === "." || part === "..")) {
    throw new Error(`Invalid Ollama model name ${model}`);
  }
  const root = resolve(process.env.OLLAMA_MODELS || join(homedir(), ".ollama", "models"));
  const manifest = join(root, "manifests", registry, ...namespace, name, tag);
  const { layers } = JSON.parse(await readFile(manifest, "utf8"));
  const weights = layers.filter((layer) => layer.mediaType === "application/vnd.ollama.image.model");
  if (weights.length !== 1 || !/^sha256:[a-f0-9]{64}$/.test(weights[0].digest)) {
    throw new Error(`Expected a single Ollama model layer in ${manifest}`);
  }
  console.error(`Using ${model} model layer ${weights[0].digest}`);
  return join(root, "blobs", weights[0].digest.replace(":", "-"));
}

try {
  const source = process.env.REJUDGE_LLAMA_GGUF
    ? resolve(process.env.REJUDGE_LLAMA_GGUF)
    : await findWeights(process.env.OLLAMA_MODEL);
  const file = await open(source);
  try {
    const header = Buffer.alloc(4);
    await file.read(header, 0, header.length, 0);
    if (header.toString("ascii") !== "GGUF") throw new Error(`Expected a GGUF file at ${source}`);
  } finally {
    await file.close();
  }
  await symlink(source, process.argv[2]);
  console.error(`llama.cpp will load ${source}`);
} catch (error) {
  console.error(`Could not select the GGUF for llama.cpp (${error.message}). Set REJUDGE_LLAMA_GGUF to its absolute path to specify it directly.`);
  process.exitCode = 1;
}
