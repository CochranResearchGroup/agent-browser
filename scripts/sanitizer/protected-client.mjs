/** Supervisor-bound clients for the private Sanitizer session gateway. */
import { chmod, lstat } from "node:fs/promises";
import { createServer } from "node:http";
import { createConnection } from "node:net";
import { dirname, isAbsolute, normalize } from "node:path";
import { pathToFileURL } from "node:url";

const requestLimit = 65535;
const responseLimit = 2000001;
const timeout = 30000;
const decoder = new TextDecoder("utf-8", { fatal: true });
const refusal = Object.freeze({ refused: true });
const retainedRefusal = Object.freeze({ refused: "retained_observation_withheld" });
const retainedPattern = "^[0-9a-f]{32}$";
const retainedId = new RegExp(retainedPattern);
const refPattern = "^@e[0-9]{1,20}$";
const ref = new RegExp(refPattern);
const expressionLimit = 4096;
const operations = new Map([
  ["status", { argv: ["sanitizer", "status"] }],
  ["snapshot", { argv: ["snapshot"] }],
  ["title", { argv: ["get", "title"] }],
  ["url", { argv: ["get", "url"] }],
  ["text", { argv: ["get", "text"], needsRef: true }],
  ["value", { argv: ["get", "value"], needsRef: true }],
  ["visible", { argv: ["is", "visible"], needsRef: true }],
  ["html", { argv: ["get", "html"], needsRef: true }],
  ["click", { argv: ["click"], needsRef: true }],
  ["screenshot", { argv: ["screenshot"] }],
  ["eval", { argv: ["eval"], ordinaryOnly: true }],
  ["retained_read", { argv: ["retained", "read"], needsRecord: true }],
]);

function hasKeys(value, ...keys) {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    && Object.keys(value).length === keys.length
    && keys.every((key) => Object.hasOwn(value, key));
}

function command(name, args) {
  const operation = operations.get(name);
  if (!operation) return undefined;
  if (operation.ordinaryOnly) {
    const expression = args?.expression;
    if (!hasKeys(args, "expression") || typeof expression !== "string"
        || expression.length === 0 || expression.length > expressionLimit) return undefined;
    // The gateway applies current policy at execution and delivery. A catalog
    // read provides discovery only and must never authorize this operation.
    return [...operation.argv, expression];
  }
  if (operation.needsRecord) {
    const { recordId } = args ?? {};
    if (!hasKeys(args, "recordId") || typeof recordId !== "string"
        || recordId.length !== 32 || !retainedId.test(recordId)) return undefined;
    return [...operation.argv, recordId];
  }
  if (!operation.needsRef) return hasKeys(args) ? operation.argv : undefined;
  if (!hasKeys(args, "ref")) return undefined;
  const { ref: target } = args;
  if (typeof target !== "string" || target.length > 22 || !ref.test(target)
      || target.trimEnd() !== target) return undefined;
  return [...operation.argv, target];
}

async function privateParent(path) {
  if (typeof path !== "string" || !isAbsolute(path) || normalize(path) !== path) return false;
  const dir = await lstat(dirname(path));
  return dir.isDirectory() && dir.uid === process.geteuid() && (dir.mode & 0o077) === 0;
}

function exchange(socket, argv) {
  return new Promise((resolve) => {
    const client = createConnection({ path: socket });
    const chunks = [];
    let length = 0;
    const timer = setTimeout(() => finish(refusal), timeout);

    function finish(result) {
      clearTimeout(timer);
      client.destroy();
      resolve(result);
    }

    client.on("error", () => finish(refusal));
    client.on("connect", () => client.write(JSON.stringify(argv) + "\n"));
    client.on("data", (chunk) => {
      length += chunk.length;
      if (length > responseLimit) {
        finish(refusal);
        return;
      }
      chunks.push(chunk);
    });
    client.on("end", () => {
      try {
        const bytes = Buffer.concat(chunks, length);
        if (bytes.indexOf(10) !== bytes.length - 1 || bytes.length < 2) {
          return finish(refusal);
        }
        const result = JSON.parse(decoder.decode(bytes));
        if (hasKeys(result, "result")) return finish(result);
        if (hasKeys(result, "refused") && result.refused === retainedRefusal.refused) {
          return finish(retainedRefusal);
        }
        finish(refusal);
      } catch {
        finish(refusal);
      }
    });
    client.on("close", () => finish(refusal));
  });
}

/** The supervisor sets the socket before creating the client. Requests only select primitives. */
export function createProtectedClient() {
  const socket = process.env.AGENT_BROWSER_SANITIZER_SOCKET;
  return async function request(name, args = {}) {
    try {
      const argv = command(name, args);
      if (!argv || !await privateParent(socket)) return refusal;
      const entry = await lstat(socket);
      if (!entry.isSocket() || entry.uid !== process.geteuid()) return refusal;
      return await exchange(socket, argv);
    } catch {
      return refusal;
    }
  };
}

function dispatch(request, body) {
  if (!hasKeys(body, "operation", "arguments")) return refusal;
  return request(body.operation, body.arguments);
}

async function readBody(input) {
  const chunks = [];
  let length = 0;
  for await (const chunk of input) {
    length += chunk.length;
    if (length > requestLimit) throw new Error("request too large");
    chunks.push(chunk);
  }
  return JSON.parse(decoder.decode(Buffer.concat(chunks, length)));
}

/** A job consumes one preconfigured operation and emits exactly one gateway envelope. */
async function runProtectedJob(request) {
  try {
    return await dispatch(request, await readBody(process.stdin));
  } catch {
    return refusal;
  }
}

async function serveHttp(request) {
  const path = process.env.AGENT_BROWSER_SANITIZER_HTTP_SOCKET;
  if (!await privateParent(path)) throw new Error("private HTTP directory required");
  const server = createServer({ requestTimeout: timeout }, async (incoming, outgoing) => {
    let reply = refusal;
    if (incoming.method === "POST" && incoming.url === "/protected"
        && incoming.headers["content-type"] === "application/json") {
      try {
        reply = await dispatch(request, await readBody(incoming));
      } catch {
        // Use the same refusal for malformed input and unavailable protection.
      }
    }
    const body = JSON.stringify(reply);
    outgoing.writeHead(Object.hasOwn(reply, "refused") ? 403 : 200, {
      "Cache-Control": "no-store",
      "Content-Type": "application/json",
      "Content-Length": Buffer.byteLength(body),
      Connection: "close",
    });
    outgoing.end(body);
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(path, resolve);
  });
  // Private directory already protects the listener while Unix applies its socket mode.
  await chmod(path, 0o600);
  for (const signal of ["SIGTERM", "SIGINT"]) {
    process.once(signal, () => server.close());
  }
  process.stdout.write("ready\n");
}

const toolList = [...operations].map(([name, operation]) => ({
  name,
  description: operation.ordinaryOnly ? "Evaluate JavaScript when integration is disabled" : "Browser " + name,
  inputSchema: {
    type: "object",
    properties: operation.ordinaryOnly
      ? { expression: { type: "string", minLength: 1, maxLength: expressionLimit } }
      : operation.needsRecord ? { recordId: { type: "string", pattern: retainedPattern } }
      : operation.needsRef ? { ref: { type: "string", pattern: refPattern } } : {},
    required: operation.ordinaryOnly ? ["expression"]
      : operation.needsRecord ? ["recordId"] : operation.needsRef ? ["ref"] : [],
    additionalProperties: false,
  },
}));

async function mcpReply(request, message) {
  if (message?.jsonrpc !== "2.0" || !Object.hasOwn(message, "id")) return undefined;
  const { id, method, params } = message;
  if (typeof id !== "string" && !Number.isSafeInteger(id)) return undefined;
  const base = { jsonrpc: "2.0", id };
  if (method === "initialize") {
    const version = params?.protocolVersion;
    return { ...base, result: {
      protocolVersion: version === "2024-11-05" ? version : "2025-06-18",
      capabilities: { tools: {} },
      serverInfo: { name: "protected-agent-browser", version: "1" },
    } };
  }
  if (method === "ping") return { ...base, result: {} };
  if (method === "tools/list") {
    const status = await request("status");
    const tools = status.result?.enabled === false ? toolList
      : toolList.filter((tool) => !operations.get(tool.name).ordinaryOnly);
    return { ...base, result: { tools } };
  }
  if (method !== "tools/call") {
    return { ...base, error: { code: -32601, message: "Method not found" } };
  }
  const reply = hasKeys(params, "name", "arguments") || hasKeys(params, "name")
    ? await request(params.name, params.arguments) : refusal;
  return { ...base, result: {
    content: [{ type: "text", text: JSON.stringify(reply) }],
    structuredContent: reply,
    isError: Object.hasOwn(reply, "refused"),
  } };
}

async function serveMcp(request) {
  let pending = Buffer.alloc(0);
  for await (let chunk of process.stdin) {
    while (chunk.length) {
      const newline = chunk.indexOf(10);
      const end = newline < 0 ? chunk.length : newline;
      if (pending.length + end > requestLimit) throw new Error("request too large");
      pending = Buffer.concat([pending, chunk.subarray(0, end)]);
      if (newline < 0) break;
      let message;
      try {
        message = JSON.parse(decoder.decode(pending));
      } catch {
        process.stdout.write('{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}\n');
      }
      if (message !== undefined) {
        const reply = await mcpReply(request, message);
        if (reply) process.stdout.write(JSON.stringify(reply) + "\n");
      }
      pending = Buffer.alloc(0);
      chunk = chunk.subarray(end + 1);
    }
  }
}

/** The supervisor selects the entry point from a fixed set at process launch. */
export async function main(adapter) {
  const request = createProtectedClient();
  if (adapter === "mcp") return serveMcp(request);
  if (adapter === "http") return serveHttp(request);
  if (adapter === "job") {
    const reply = await runProtectedJob(request);
    process.stdout.write(JSON.stringify(reply) + "\n");
    return;
  }
  throw new Error("Unknown protected adapter");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    await main(process.argv[2]);
  } catch {
    process.stderr.write("Protected client unavailable.\n");
    process.exitCode = 1;
  }
}
