// Written next to each Pi turn by Vimbatim (src/ai/pi.rs) and loaded with
// `pi -e`. Pi has no MCP client, so this registers each tool of Vimbatim's
// local MCP server as a Pi tool and forwards calls to it over HTTP.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";

const url = process.env.VIMBATIM_MCP_URL;
const token = process.env.VIMBATIM_MCP_TOKEN;
let nextId = 0;

async function rpc(method: string, params: unknown): Promise<any> {
  const res = await fetch(url!, {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: `Bearer ${token}` },
    body: JSON.stringify({ jsonrpc: "2.0", id: ++nextId, method, params }),
  }).catch((e: any) => {
    // Node's "fetch failed" hides the real reason in `cause`.
    throw new Error(`Vimbatim's tool server (${url}): ${e.cause?.message ?? e.message}`);
  });
  if (!res.ok) throw new Error(`Vimbatim's tool server answered ${res.status}`);
  const body: any = await res.json();
  if (body.error) throw new Error(body.error.message);
  return body.result;
}

export default async function (pi: ExtensionAPI) {
  if (!url || !token) return;
  await rpc("initialize", {
    protocolVersion: "2025-06-18",
    capabilities: {},
    clientInfo: { name: "pi", version: "1" },
  });
  const { tools } = await rpc("tools/list", {});
  for (const tool of tools) {
    // Claude Code's permission hook; Pi has no permission prompts.
    if (tool.name === "permission_prompt") continue;
    pi.registerTool({
      name: tool.name,
      label: tool.name,
      description: tool.description,
      promptSnippet: tool.description,
      parameters: Type.Unsafe(tool.inputSchema),
      // ponytail: Node's fetch gives up on a reply after 5 minutes, so an
      // approval card left that long fails the call; raise it with an
      // undici Agent if that bites.
      async execute(_toolCallId: string, params: unknown) {
        const result = await rpc("tools/call", { name: tool.name, arguments: params });
        const text = (result.content ?? []).map((c: any) => c.text ?? "").join("\n");
        if (result.isError) throw new Error(text);
        return { content: [{ type: "text", text }], details: {} };
      },
    });
  }
}
