// No network or credential access. One peer script can represent many installed profiles.
import { appendFileSync, readFileSync, existsSync } from "node:fs";
import { createInterface } from "node:readline";
import { join } from "node:path";

const args = process.argv.slice(2);
const scenario = process.env.SCENARIO;
const log = event => appendFileSync(join(import.meta.dirname, "messages"), JSON.stringify(event) + "\n");
const reply = (id, result) => console.log(JSON.stringify({ id, result }));
const fail = id => console.log(JSON.stringify({ id, error: { code: -32601, message: "unsupported" } }));
const emit = (sessionId, text) => console.log(JSON.stringify({
  method: "session/update",
  params: { sessionId, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } } }
}));
const def = join(process.cwd(), ".agents/agents/oar/agent.md");
log({ args, cwd: process.cwd(), pid: process.pid, scope: process.env.SCOPE,
  config: existsSync(def) ? readFileSync(def, "utf8") : null,
  inherit: "COPILOT_ALLOW_ALL" in process.env || "COPILOT_ASSISTED_APPROVAL" in process.env,
  browser: process.env.NO_BROWSER, update: process.env.AGY_CLI_DISABLE_AUTO_UPDATE });
if (args[0] === "maintenance") {
  process.stdout.write("更新済み\n");
  process.stderr.write(process.env.OAR_TEST_TOKEN + "\n");
  process.stderr.write("Continue ");
  setTimeout(() => process.stderr.write("now?"),50);
  setTimeout(() => process.exit(1), 20000);
  await new Promise(() => {});
}
if (args[0] === "--version") {
  console.log("agent 9.7\nsecond line");
  process.exit(0);
}
if (args[0] === "auth") {
  console.log("diagnostic\n" + JSON.stringify({ loggedIn: scenario === "configured" }));
  process.exit(0);
}
if (args[1] === "--help") {
  console.log(scenario === "old" ? "usage: agy" : "Agent Client Protocol --agent --disable_telemetry --include-default-customizations");
  process.exit(0);
}
if ((scenario === "alternate" && args[0] === "--acp") || scenario === "ancient") {
  console.error("Unknown arguments: " + args[0]);
  process.exit(2);
}
if (scenario === "unrelated") {
  console.error("Unknown argument: format\nCannot start ACP");
  process.exit(2);
}
let count = 0;
for await (const line of createInterface({ input: process.stdin })) {
  const m = JSON.parse(line);
  const { method, params, id } = m;
  log(m);
  if (method === "initialize" && scenario !== "stuck") {
    reply(id, {});
  } else if (method === "session/new") {
    reply(id, { sessionId: String(++count), configOptions: [
      { category: "model", id: "model", options: [{ options: [{ value: "alpha" }] }] },
      { category: "thought_level", id: "budget", options: [{ value: "high" }] }
    ]});
  } else if (method === "session/set_config_option") {
    if (scenario === "exit-config") {
      console.error("configuration disconnected");
      process.exit(2);
    }
    const model = params.configId === "model";
    reply(id, { configOptions: [{
      id: params.configId, category: model ? "model" : "thought_level",
      currentValue: model ? "alpha" : params.value, options: [{ value: "alpha" }]
    }]});
  } else if (method === "session/set_model") {
    fail(id);
  } else if (method === "session/prompt") {
    if (scenario === "exit-prompt") {
      console.error("Unknown argument: acp");
      process.exit(2);
    }
    if (scenario === "hang") {
      emit(params.sessionId, "pending");
      continue;
    }
    emit(params.sessionId, scenario === "quota" ? "⚠ Individual quota reached" : params.sessionId);
    reply(id, { stopReason: "end_turn" });
  } else if (method === "thread/start") {
    reply(id, { thread: { id: "work" }, sandbox: { type: "workspaceWrite" }, approvalPolicy: "never" });
  } else if (method === "turn/start") {
    const done = (turnId, item) => console.log(JSON.stringify({
      method: "item/completed", params: { threadId: "work", turnId, item }
    }));
    const payload = scenario === "reference" ? {fileId:"asset"} : {result:"data:image/png;base64,YQ=="};
    // A fast notification can precede the turn/start receipt.
    done("active", {type:"imageGeneration", id:"out", ...payload, revisedPrompt:"revised"});
    reply(id, {turn:{id:"active"}});
    done("old", {type:"imageGeneration", id:"other", result:"stale"});
    console.log(JSON.stringify({method:"turn/completed",params:{
      threadId:"work",turn:{id:"active",status: scenario === "failed" ? "failed" : "completed"}
    }}));
  } else if (method === "thread/images/read") {
    reply(id, {result:"Yg=="});
  } else if (method === "model/list") {
    reply(id, params.cursor ? { data: [{ id: "b" }] } : { data: [{ model: "a" }], nextCursor: "2" });
  } else if (m.type === "user") {
    console.log(JSON.stringify({ type: "result", result: "ok" }));
  }
}
