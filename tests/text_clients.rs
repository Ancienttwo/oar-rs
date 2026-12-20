//! Stdio peers exercise the public text API without user accounts.
#[path = "common/node_peer.rs"]
mod node_peer;

use oar::{
    Error,
    text::{Client, CodexPrompt, Options},
};
use serde_json::{Value, json};
use std::{fs, future::pending, time::Duration};
use tokio::sync::Notify;

const SECRET: &str = "oar-synthetic-test-key";
struct Peer {
    dir: tempfile::TempDir,
    opts: Options,
}

impl Peer {
    fn new(mode: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ins = node_peer::install(
            dir.path(),
            include_str!("fixtures/text-clients.mjs"),
            "1.0.0",
        );
        let mut opts = Options::new(ins.command().unwrap(), dir.path());
        opts.timeout = Duration::from_secs(6);
        opts.env.insert("PEER".into(), Some(mode.into()));
        opts.env
            .insert("OPENAI_API_KEY".into(), Some(SECRET.into()));
        opts.env.insert("OAR_TEST_TAG".into(), Some("test".into()));
        Self { dir, opts }
    }
    fn messages(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.path().join("wire.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn params(&self, method: &str) -> Vec<Value> {
        self.messages()
            .into_iter()
            .filter(|m| m["method"] == method)
            .map(|m| m["params"].clone())
            .collect()
    }
}

#[tokio::test]
async fn warm_acp_claims_one_fresh_session_per_prompt_and_rejects_reverse_calls() {
    let p = Peer::new("early");
    let mut c = Client::acp(p.opts.clone(), ["--acp"]).await.unwrap();
    for i in 1..=2 {
        c.prepare();
        c.prepare();
        let s = c.session().await.unwrap();
        assert_eq!(
            s.metadata()["models"]["availableModels"][0]["modelId"],
            "test"
        );
        let r = s.set_config_option("thought_level", "high").await.unwrap();
        assert_eq!(r["configOptions"][0]["currentValue"], "high");
        s.set_model("test").await.unwrap();
        let mut parts = Vec::new();
        let answer = s
            .prompt("你好\n;$HOME", pending(), |d| parts.push(d.to_owned()))
            .await
            .unwrap();
        assert_eq!(answer, format!("s{i}✅"));
        assert_eq!(parts, [format!("s{i}"), "✅".to_string()]);
    }
    c.close().await.unwrap();
    let wire = p.messages();
    assert_eq!(wire[0]["tag"], "test");
    assert_eq!(wire[0]["args"], json!(["--acp"]));
    assert_eq!(
        p.params("initialize")[0]["clientCapabilities"],
        json!({"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false})
    );
    assert_eq!(
        p.params("session/new"),
        vec![json!({"cwd":p.dir.path(),"mcpServers":[]}); 2]
    );
    assert_eq!(
        p.params("session/prompt")[1]["prompt"][0]["text"],
        "你好\n;$HOME"
    );
    assert_eq!(p.params("session/set_model")[1]["sessionId"], "s2");
    for id in ["fs", "term", "at-open"] {
        assert_eq!(
            wire.iter()
                .filter(|m| m["id"] == id && m["error"]["code"] == -32601)
                .count(),
            2
        );
    }
    assert_eq!(
        wire.iter()
            .filter(|m| m["id"] == 22 && m["result"]["outcome"]["outcome"] == "cancelled")
            .count(),
        2
    );
}

#[tokio::test]
async fn acp_rejected_requests_and_exit_diagnostics_are_redacted() {
    for mode in ["error", "exit"] {
        let p = Peer::new(mode);
        let mut c = Client::acp(p.opts.clone(), ["acp"]).await.unwrap();
        let result = c
            .session()
            .await
            .unwrap()
            .prompt("go", pending(), |_| {})
            .await
            .unwrap_err();
        let detail = result.to_string();
        assert!(!detail.contains(SECRET));
        assert!(
            detail.contains(if mode == "error" {
                "rejected"
            } else {
                "peer failed"
            }),
            "{detail}"
        );
        assert!(!c.is_alive());
        c.close().await.unwrap();
    }
    let p = Peer::new("unsupported");
    let err = Client::acp(p.opts.clone(), ["--acp"]).await.err().unwrap();
    assert!(err.to_string().contains("Unknown argument: acp"));
}

#[tokio::test]
async fn acp_cancellation_timeout_and_dropped_future_retire_the_process() {
    for mode in ["cancel", "idle", "deadline", "drop"] {
        let mut p = Peer::new("hang");
        if mode == "idle" {
            p.opts.idle_timeout = Some(Duration::from_millis(200));
        }
        if mode == "deadline" {
            p.opts.timeout = Duration::from_millis(200);
        }
        let mut c = Client::acp(p.opts.clone(), ["acp"]).await.unwrap();
        let s = c.session().await.unwrap();
        let sent = Notify::new();
        if mode == "drop" {
            tokio::select! {
                _ = s.prompt("go", pending(), |_|sent.notify_one())=>panic!("unexpected completion"),
                _ = sent.notified()=>{}
            }
        } else {
            let err = s
                .prompt("go", sent.notified(), |_| {
                    if mode == "cancel" {
                        sent.notify_one()
                    }
                })
                .await
                .unwrap_err();
            if mode == "cancel" {
                assert!(matches!(err, Error::Cancelled));
            } else {
                assert!(matches!(err, Error::Timeout(_)));
            }
        }
        assert!(!c.is_alive());
        c.close().await.unwrap();
        if mode != "drop" {
            assert_eq!(
                p.params("session/cancel"),
                [json!({"sessionId":"s1"})],
                "{mode}"
            );
        }
    }
}
#[tokio::test]
async fn codex_preserves_model_metadata_and_isolates_ephemeral_threads() {
    for (mode, expected) in [("normal", "onetwo"), ("fallback", "final")] {
        let p = Peer::new(mode);
        let mut c = Client::codex(p.opts.clone()).await.unwrap();
        assert_eq!(
            c.models().await.unwrap(),
            vec![json!({"id":"one"}), json!({"id":"two"})]
        );
        for _ in 0..2 {
            let mut chunks = String::new();
            let prompt = CodexPrompt {
                text: "question",
                instructions: "system",
                model: Some("gpt"),
                effort: Some("high"),
            };
            let answer = c
                .prompt(prompt, pending(), |t| chunks.push_str(t))
                .await
                .unwrap();
            assert_eq!(answer, expected);
            assert_eq!(chunks, answer);
        }
        c.close().await.unwrap();
        let log = p.messages();
        assert_eq!(
            log[0]["args"],
            json!(["app-server", "-c", "mcp_servers={}"])
        );
        assert_eq!(
            p.params("thread/start"),
            vec![
                json!({
                    "cwd":p.dir.path(),"ephemeral":true,"isolatedDynamicTools":true,"dynamicTools":[],"developerInstructions":"","environments":[],"sandbox":"read-only",
                    "approvalPolicy":"never","baseInstructions":"system","model":"gpt"
                });
                2
            ]
        );
        assert_eq!(
            p.params("turn/start")[1],
            json!({
                "threadId":"thread2","input":[{"type":"text","text":"question"}],"effort":"high"
            })
        );
        assert_eq!(
            log.iter()
                .filter(|m| m["id"] == 0 && m["error"]["code"] == -32601)
                .count(),
            2
        );
    }
}

#[tokio::test]
async fn codex_interrupts_the_right_turn_and_rejects_weaker_readback() {
    for mode in ["hang", "unsafe"] {
        let p = Peer::new(mode);
        let mut c = Client::codex(p.opts.clone()).await.unwrap();
        let cancel = Notify::new();
        let error = c
            .prompt(
                CodexPrompt {
                    text: "go",
                    ..Default::default()
                },
                cancel.notified(),
                |_| cancel.notify_one(),
            )
            .await
            .unwrap_err();
        c.close().await.unwrap();
        if mode == "unsafe" {
            assert!(matches!(error, Error::Protocol(_)));
            assert!(p.params("turn/start").is_empty());
        } else {
            assert!(matches!(error, Error::Cancelled));
            assert_eq!(
                p.params("turn/interrupt"),
                [json!({"threadId":"thread1","turnId":"t"})]
            );
        }
    }
}

#[tokio::test]
async fn claude_retains_its_launch_policy_and_does_not_repeat_the_result() {
    for (mode, expected) in [("normal", "partial"), ("fallback", "final"), ("error", "")] {
        let p = Peer::new(mode);
        let path = p.dir.path().join("system prompt.txt");
        fs::write(&path, "no tools").unwrap();
        let mut c = Client::claude(p.opts.clone(), &path, Some("sonnet")).unwrap();
        let mut chunks = String::new();
        let answer = c.prompt("hello", pending(), |t| chunks.push_str(t)).await;
        if mode == "error" {
            assert!(answer.is_err());
        } else {
            assert_eq!(answer.unwrap(), expected);
            assert_eq!(chunks, expected);
        }
        c.close().await.unwrap();
        let wire = p.messages();
        let args = wire[0]["args"].as_array().unwrap();
        assert!(args.windows(2).any(|p| p == [json!("--tools"), json!("")]));
        assert!(args.contains(&json!("--strict-mcp-config")));
        assert!(args.contains(&json!("--no-session-persistence")));
        assert!(args.contains(&json!(path)));
        assert_eq!(wire[1]["message"]["content"], "hello");
        assert_eq!(wire[2]["response"]["response"]["behavior"], "deny");
    }
}
