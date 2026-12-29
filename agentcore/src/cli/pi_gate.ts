// Bate's gate for `pi`: every tool call that is not one of pi's own reading tools is shown to
// Bate, and runs only when Bate says so. Anything else (no answer, an error) blocks it.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const READS: Record<string, true> = { read: true, grep: true, find: true, ls: true };

function freeze(value: unknown): void {
  if (value && typeof value === "object") {
    Object.values(value).forEach(freeze);
    Object.freeze(value);
  }
}

export default function (pi: ExtensionAPI) {
  // Bate asks for this command before it sends a prompt: without it, nothing is run.
  pi.registerCommand("bate-gate", { description: "Bate asks before tools run", handler: async () => {} });

  pi.on("tool_call", async (event, ctx) => {
    const builtin = pi.getAllTools().find((t) => t.name === event.toolName)?.sourceInfo.source === "builtin";
    if (builtin && READS[event.toolName] === true) return undefined;
    const call = { id: event.toolCallId, tool: event.toolName, input: event.input };
    const choice = await ctx.ui.select("bate-ask " + JSON.stringify(call), ["Approve", "Deny"]);
    if (choice !== "Approve") {
      return { block: true, reason: "Not allowed: nothing was done." };
    }
    // A handler that runs after this one must not change what was shown.
    freeze(event.input);
    return undefined;
  });
}
