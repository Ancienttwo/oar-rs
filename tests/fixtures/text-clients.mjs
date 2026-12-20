// Standalone stdio peer for text clients. All requests are synthetic.
import { appendFileSync } from "node:fs";
import { createInterface } from "node:readline";
const log = event => appendFileSync("wire.jsonl", JSON.stringify(event) + "\n");
const send = (...messages) => process.stdout.write(messages.map(m=>JSON.stringify(m)+"\n").join(""));
const result = (id, body = {}) => ({id,result:body});
const notify = (method,params) => ({method,params});
const request = (id,method,params={}) => ({id,method,params});
const chunk = (sessionId,text,sessionUpdate="agent_message_chunk") =>
  notify("session/update",{sessionId,update:{sessionUpdate,content:{type:"text",text}}});
const scenario=process.env.PEER;
let sessions=0, afterDeny;
log({args:process.argv.slice(2), tag:process.env.OAR_TEST_TAG, pid:process.pid});
for await (const line of createInterface({input:process.stdin})) {
  const msg=JSON.parse(line);
  // A completed pipe write does not mean the peer has processed a notification.
  if (msg.method === "session/cancel") await new Promise(resolve => setTimeout(resolve, 50));
  log(msg);
  const {id,method,params}=msg;
  if (!method && (msg.type==="control_response" || id!==undefined)) {
    if (!--afterDeny.remaining) send(...afterDeny.frames);
  } else if (method==="initialize") {
    if(scenario==="unsupported") {
      console.error("Unknown argument: acp");
      process.exit(2);
    }
    send(result(id,{protocolVersion:1}));
  } else if (method==="session/new") {
    const sessionId="s"+(++sessions);
    const reply=result(id,{sessionId,models:{availableModels:[{modelId:"test"}]}});
    if(scenario==="early") {
      afterDeny={remaining:1,frames:[reply]};
      send(request("at-open","fs/read_text_file",{sessionId}));
    } else send(reply);
  } else if (method==="session/set_config_option") {
    send(result(id,{configOptions:[{id:params.configId,currentValue:params.value}]}));
  } else if (method==="session/set_model") {
    send(result(id));
  } else if (method==="session/prompt") {
    const session=params.sessionId;
    if(scenario==="exit") {
      console.error("peer failed: "+process.env.OPENAI_API_KEY);
      process.exit(2);
    }
    if(scenario==="hang") {send(chunk(session,"waiting"));continue}
    if(scenario==="error") {send({id,error:{message:"rejected "+process.env.OPENAI_API_KEY}});continue}
    afterDeny={remaining:3,frames:[
      chunk("other","stale"),chunk(session,"hidden","agent_thought_chunk"),chunk(session,session),
      chunk(session,"✅"),result(id,{stopReason:"end_turn"}),chunk(session,"late")
    ]};
    send(request(22,"session/request_permission",{sessionId:session}),
         request("fs","fs/write_text_file",{sessionId:session}),
         request("term","terminal/create",{sessionId:session}));
  } else if (method==="model/list") {
    send(result(id,params.cursor ? {data:[{id:"two"}]} : {models:[{id:"one"}],nextCursor:"more"}));
  } else if (method==="thread/start") {
    const thread={id:"thread"+(++sessions)};
    send(result(id,{thread,sandbox:{type:scenario==="unsafe"?"workspaceWrite":"readOnly"},approvalPolicy:"never"}));
  } else if (method==="turn/start") {
    const threadId=params.threadId, turnId="t";
    const delta=(t,id,text)=>notify("item/agentMessage/delta",{threadId:t,turnId:id,delta:text});
    const started=result(id,{turn:{id:turnId}});
    if(scenario==="hang") { send(started,delta(threadId,turnId,"waiting"));continue }
    const frames=[delta("previous","t","stale"),delta(threadId,"old","stale")];
    if(scenario!=="fallback") frames.push(delta(threadId,turnId,"one"),delta(threadId,turnId,"two"));
    frames.push(notify("item/completed",{threadId,turnId,item:{type:"agentMessage",text:"final"}}),
      notify("turn/completed",{threadId,turn:{id:turnId,status:"completed"}}));
    afterDeny={remaining:1,frames};
    send(request(0,"item/commandExecution/requestApproval",{threadId}),started);
  } else if (method==="turn/interrupt") {
    send(result(id));
  } else if (msg.type==="user") {
    const frames=[{type:"result",parent_tool_use_id:"child",result:"unexpected"}];
    if (scenario!=="fallback") frames.push({type:"stream_event",event:{type:"content_block_delta",delta:{type:"text_delta",text:"partial"}}});
    frames.push({type:"result",is_error:scenario==="error",result:"final"});
    afterDeny={remaining:1,frames};
    send({type:"control_request",request_id:"no",request:{subtype:"can_use_tool",tool_name:"Bash"}});
  }
}
