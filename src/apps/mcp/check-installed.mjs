// Probe a fresh stdio connection to the installed launcher without sending a message.
import { Client } from "@modelcontextprotocol/client";
import { StdioClientTransport } from "@modelcontextprotocol/client/stdio";

const client = new Client({
  name: "agent-hud-install-check",
  version: "1.0.0",
});
try {
  await client.connect(
    new StdioClientTransport({
      command: process.argv[2],
      args: ["--mcp", "--client=codex"],
    }),
  );
  const { tools } = await client.listTools();
  for (const name of [
    "read_session",
    "list_sessions",
    "start_session",
    "get_message",
    "list_messages",
  ]) {
    if (!tools.some((tool) => tool.name === name))
      throw new Error("Missing MCP tool: " + name);
  }
  const result = await client.callTool({
    name: "list_sessions",
    arguments: { limit: 1 },
  });
  if (result.isError)
    throw new Error("The installed HUD failed list_sessions.");
  const data = result.structuredContent ?? JSON.parse(result.content[0].text);
  if (!Array.isArray(data.sessions))
    throw new Error("Invalid list_sessions response.");
} finally {
  await client.close();
}
