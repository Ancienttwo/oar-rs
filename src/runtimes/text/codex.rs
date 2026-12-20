use super::*;
use std::collections::HashSet;

pub struct Codex {
    cwd: PathBuf,
}

/// Each prompt starts a new ephemeral thread. Use the agent's own model and
/// effort identifiers. An absent value leaves the choice to the server.
#[derive(Default)]
pub struct CodexPrompt<'a> {
    pub text: &'a str,
    pub instructions: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
}

impl Client<Codex> {
    /// Connect to app-server with user MCP servers disabled.
    pub async fn codex(opts: Options) -> Result<Self> {
        let args = vec!["app-server".into(), "-c".into(), "mcp_servers={}".into()];
        let peer = Peer::open(&opts, args, Codec::Codex)?;
        peer.wire
            .startup(async {
                peer.call("initialize", json!({"clientInfo":opts.client_info(),"capabilities":{"experimentalApi":true}}), 30)
                    .await?;
                peer.wire.notify("initialized", json!({})).await
            })
            .await?;
        Ok(Self {
            peer,
            protocol: Codex { cwd: opts.cwd },
        })
    }

    /// Collect native model entries, retaining vendor effort metadata.
    pub async fn models(&mut self) -> Result<Vec<Value>> {
        let mut entries = Vec::new();
        let mut params = json!({});
        let mut seen = HashSet::new();
        loop {
            let page = self.peer.call("model/list", params, 30).await?;
            let values = page["data"]
                .as_array()
                .or_else(|| page["models"].as_array())
                .ok_or_else(|| Error::protocol("missing Codex model list"))?;
            entries.extend(values.iter().cloned());
            let Some(cursor) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                return Ok(entries);
            };
            if !seen.insert(cursor.to_owned()) {
                return Err(Error::protocol("repeated Codex model cursor"));
            }
            params = json!({"cursor":cursor});
        }
    }

    pub async fn prompt(
        &mut self,
        prompt: CodexPrompt<'_>,
        cancel: impl Future<Output = ()>,
        on_delta: impl FnMut(&str),
    ) -> Result<String> {
        let peer = &self.peer;
        // A read-only sandbox alone still offers shell and network tools.
        // Native isolation requires explicit instructions and no environments.
        let mut thread = json!({
            "cwd": self.protocol.cwd, "sandbox": "read-only", "ephemeral": true,
            "approvalPolicy": "never", "baseInstructions": prompt.instructions,
            "isolatedDynamicTools": true, "dynamicTools": [], "environments": [],
            "developerInstructions": ""
        });
        if let Some(model) = prompt.model {
            thread["model"] = json!(model);
        }
        let mut interrupts = None;
        let mut turn = peer.listen();
        let result = peer
            .run(
                async {
                    let opened = peer.call("thread/start", thread, 60).await?;
                    let id = opened["thread"]["id"]
                        .as_str()
                        .or_else(|| opened["threadId"].as_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| Error::protocol("missing Codex thread id"))?;
                    if opened["approvalPolicy"]
                        .as_str()
                        .is_some_and(|s| s != "never")
                        || opened["sandbox"]["type"]
                            .as_str()
                            .or_else(|| opened["sandbox"].as_str())
                            .is_some_and(|s| !matches!(s, "readOnly" | "read-only"))
                    {
                        return Err(Error::protocol(
                            "Codex did not confirm the requested read-only policy",
                        ));
                    }
                    let mut input =
                        json!({"threadId":id,"input":[{"type":"text","text":prompt.text}]});
                    if let Some(effort) = prompt.effort {
                        input["effort"] = json!(effort);
                    }
                    interrupts = Some(json!({"threadId":id}));
                    let started = peer.call("turn/start", input, 60).await?;
                    let turn_id = started["turn"]["id"].as_str();
                    if let Some(t) = turn_id {
                        interrupts = Some(json!({"threadId":id,"turnId":t}));
                    }
                    turn.collect(
                        |packet| {
                            let p = &packet.native;
                            if p["threadId"].as_str().is_some_and(|s| s != id)
                                || turn_id
                                    .zip(p["turnId"].as_str().or_else(|| p["turn"]["id"].as_str()))
                                    .is_some_and(|(a, b)| a != b)
                            {
                                return Step::Ignore;
                            }
                            match packet.method.as_str() {
                                "item/agentMessage/delta" => {
                                    p["delta"].as_str().map_or(Step::Progress, Step::Delta)
                                }
                                "item/completed" if p["item"]["type"] == "agentMessage" => {
                                    p["item"]["text"]
                                        .as_str()
                                        .map_or(Step::Progress, Step::Fallback)
                                }
                                "turn/completed" => match p["turn"]["status"].as_str() {
                                    Some("failed" | "interrupted" | "cancelled") => Step::Failed(
                                        p["turn"]["error"]["message"]
                                            .as_str()
                                            .unwrap_or("Codex turn did not complete"),
                                    ),
                                    _ => Step::Done,
                                },
                                "error" if p["willRetry"] != true => Step::Failed(
                                    p["error"]["message"]
                                        .as_str()
                                        .or_else(|| p["message"].as_str())
                                        .unwrap_or("Codex error"),
                                ),
                                _ => Step::Progress,
                            }
                        },
                        on_delta,
                    )
                    .await
                },
                cancel,
            )
            .await;
        if matches!(result, Err(Error::Cancelled | Error::Timeout(_)))
            && let Some(params) = interrupts
        {
            let _ = timeout(
                Duration::from_secs(1),
                peer.wire.call("turn/interrupt", params),
            )
            .await;
        }
        turn.finish(result)
    }
}
