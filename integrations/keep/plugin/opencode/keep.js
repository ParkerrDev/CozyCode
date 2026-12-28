// OpenCode uses CozyCode's password hooks.
import { spawn } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";

const COZYCODE = join(homedir(), ".local/bin/cozycode");

// Leave the tool unchanged if the hook cannot run.
function hook(name, payload) {
  return new Promise((resolve) => {
    const child = spawn(COZYCODE, ["passwords", "hook", name], { stdio: ["pipe", "pipe", "ignore"], timeout: 15000 });
    let out = "";
    child.stdout.on("data", (part) => (out += part));
    child.stdin.on("error", () => {});
    child.on("error", () => resolve(undefined));
    child.on("close", () => {
      try {
        resolve(JSON.parse(out).hookSpecificOutput);
      } catch {
        resolve(undefined);
      }
    });
    child.stdin.end(JSON.stringify(payload));
  });
}

export default {
  id: "cozycode-passwords",
  async setup(ctx) {
    await ctx.tool.hook("execute.before", async (event) => {
      const input = event.input ?? {};
      const said = await hook("pre-tool-use", {
        tool_name: event.tool,
        tool_input: { ...input, file_path: input.filePath ?? input.file_path },
      });
      if (said?.permissionDecision === "deny") throw new Error(said.permissionDecisionReason);
    });
    await ctx.tool.hook("execute.after", async (event) => {
      const field = event.status === "completed" ? "result" : "error";
      const held = field === "error" ? { message: event.error?.message } : event.result;
      const said = await hook("post-tool-use", { tool_name: event.tool, tool_response: held });
      if (said?.updatedToolOutput === undefined) return;
      if (field === "error") event.error.message = said.updatedToolOutput.message;
      else event.result = said.updatedToolOutput;
    });
  },
};
