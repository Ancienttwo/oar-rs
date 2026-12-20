//! Public host lifecycle against disposable protocol peers.
#[path = "common/node_executable.rs"]
mod node_peer;

use oar::{
    Environment, Error, RejectionCode,
    local::{
        Agent, Login, Model, Pool, PoolOptions, Prompt, QueueEvent, SearchPath, Target,
        antigravity_error,
    },
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::{sleep, timeout};

struct Fixture {
    dir: tempfile::TempDir,
    target: Target,
}

impl Fixture {
    fn new(agent: Agent, mode: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = node_peer::executable(dir.path(), include_str!("fixtures/local-agents.mjs"));
        let mut target = Target::new(agent, path);
        target.env.insert("SCENARIO".into(), Some(mode.to_string()));
        for key in ["HOME", "USERPROFILE", "CODEX_HOME"] {
            target
                .env
                .insert(key.into(), Some(dir.path().to_str().unwrap().to_owned()));
        }
        Self { dir, target }
    }
    fn trace(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.path().join("messages"))
            .unwrap_or_default()
            .lines()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect()
    }
    fn launches(&self) -> Vec<Value> {
        self.trace()
            .into_iter()
            .filter(|m| m.get("args").is_some())
            .collect()
    }
    async fn prompt(&self, pool: &Pool, model: Option<&str>) -> oar::Result<String> {
        let request = Prompt {
            text: "hello",
            instructions: "only text",
            model,
            effort: None,
        };
        pool.complete(&self.target, request, Default::default(), |_| {}, |_| {})
            .await
    }
}

#[test]
fn profiles_have_unique_stable_selectors() {
    assert_eq!(Agent::ALL.len(), 23);
    for &profile in Agent::ALL {
        assert_eq!(Agent::parse(profile.id()), Some(profile));
        assert_eq!(Agent::parse(profile.exe()), Some(profile));
        assert_eq!(json!(profile), profile.id());
    }
    assert_eq!(Agent::parse(" OpenCode2 "), Some(Agent::Opencode));
    assert_eq!(Agent::parse("qodercli"), Some(Agent::QoderCn));
    assert_eq!(Agent::parse("unknown"), None);
}

#[test]
fn search_ignores_relative_locations_and_skips_unlaunchable_files() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("a");
    let second = root.path().join("b");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let name = if cfg!(windows) {
        "opencode2.exe"
    } else {
        "opencode2"
    };
    let shadow = if cfg!(windows) {
        "opencode.cmd"
    } else {
        "opencode"
    };
    fs::write(first.join(shadow), "broken").unwrap();
    let expected = second.join(name);
    fs::write(&expected, "example").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&expected, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let paths = std::env::join_paths([
        PathBuf::from(""),
        PathBuf::from("relative"),
        first.clone(),
        first,
        second,
    ])
    .unwrap();
    let env = Environment::from([
        ("PATH".into(), Some(paths.to_str().unwrap().to_owned())),
        ("HOME".into(), None),
        ("USERPROFILE".into(), None),
    ]);
    let search = SearchPath::new(&env);
    assert!(std::env::split_paths(&search.child_path()).all(|p| p.is_absolute()));
    assert_eq!(search.find(Agent::Opencode), Some(expected));
}

#[tokio::test]
async fn inspection_stays_out_of_sessions_and_private_files() {
    let pool = Pool::default();
    for (scenario, login) in [("configured", Login::Ready), ("missing", Login::NeedsLogin)] {
        let f = Fixture::new(Agent::Claude, scenario);
        let info = pool.inspect(&f.target).await.unwrap();
        assert_eq!(info.version, "agent 9.7");
        assert_eq!(info.login, login);
        assert_eq!(f.launches()[1]["args"], json!(["auth", "status", "--json"]));
        assert_eq!(f.trace().len(), 2);
    }
    let f = Fixture::new(Agent::Codex, "normal");
    assert_eq!(pool.probe(&f.target).await.unwrap(), Login::NeedsLogin);
    fs::write(f.dir.path().join("auth.json"), "not even json").unwrap();
    assert_eq!(pool.probe(&f.target).await.unwrap(), Login::Ready);
    assert!(f.trace().is_empty());
    let models = pool.models(&f.target).await.unwrap();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert!(!f.trace().iter().any(|m| m["method"] == "turn/start"));
}

#[test]
fn grouped_and_legacy_models_preserve_native_ids_and_efforts() {
    let menu = json!({"configOptions":[
        {"category":"model","options":[{"options":[{"value":"a"}]}, {"value":"a"},{"value":"b-low"}]},
        {"category":"thought_level","options":[{"value":"high"}, {"options":[{"value":"low"},{"value":"high"}]}],"currentValue":"low"}
    ]});
    let rows = Model::from_acp(&menu);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        json!(rows[0]),
        json!({"id":"a","name":"a","efforts":["high","low"],"defaultEffort":"low"})
    );
    assert_eq!(json!(rows[1]), json!({"id":"b-low","name":"b-low"}));
    let codex = Model::from_codex(&[
        json!({"id":"x","supportedReasoningEfforts":["medium",{"reasoningEffort":"medium"},"high"]}),
        json!({"model":"internal","hidden":true}),
    ]);
    assert_eq!(codex.len(), 1);
    assert_eq!(codex[0].efforts, ["medium", "high"]);
}

#[tokio::test]
async fn acp_switch_negotiation_never_replays_prompts() {
    let pool = Pool::default();
    for agent in [Agent::Qwen, Agent::Gemini] {
        let f = Fixture::new(agent, "alternate");
        assert_eq!(pool.probe(&f.target).await.unwrap(), Login::Ready);
        assert_eq!(pool.models(&f.target).await.unwrap()[0].id, "alpha");
        let starts = f.launches();
        assert_eq!(starts.len(), 3);
        assert_eq!(starts[0]["args"], json!(["--acp"]));
        assert!(
            starts[1..]
                .iter()
                .all(|s| s["args"] == json!(["--experimental-acp"]))
        );
        if agent == Agent::Gemini {
            assert_eq!(starts[0]["browser"], "true");
        }
    }
    for mode in ["unrelated", "exit-prompt", "exit-config"] {
        let f = Fixture::new(Agent::Gemini, mode);
        assert!(matches!(
            f.prompt(&pool, Some("a")).await,
            Err(Error::Rejected {
                code: RejectionCode::RuntimeExited,
                ..
            })
        ));
        assert_eq!(f.launches().len(), 1);
        assert_eq!(
            f.trace()
                .iter()
                .filter(|m| m["method"] == "session/prompt")
                .count(),
            usize::from(mode == "exit-prompt")
        );
    }
    let f = Fixture::new(Agent::Gemini, "ancient");
    assert!(matches!(
        pool.models(&f.target).await,
        Err(Error::UnsupportedOption { .. })
    ));
    assert_eq!(f.launches().len(), 2);
}

#[tokio::test]
async fn antigravity_uses_a_private_profile_and_checks_readback() {
    let pool = Pool::default();
    let f = Fixture::new(Agent::Antigravity, "normal");
    assert_eq!(f.prompt(&pool, Some("alpha-high")).await.unwrap(), "1");
    let starts = f.launches();
    assert_eq!(starts.len(), 2);
    assert_eq!(
        starts[1]["args"],
        json!([
            "acp",
            "--agent",
            "oar",
            "--include-default-customizations=false",
            "--disable-telemetry"
        ])
    );
    assert_eq!(starts[1]["update"], "1");
    let config = starts[1]["config"].as_str().unwrap();
    assert!(config.contains("tools: []") && config.contains("inheritMcp: false"));
    let settings: Vec<_> = f
        .trace()
        .into_iter()
        .filter(|m| m["method"] == "session/set_config_option")
        .map(|v| json!([v["params"]["configId"], v["params"]["value"]]))
        .collect();
    assert_eq!(
        settings,
        [
            json!(["model", "alpha-high"]),
            json!(["model", "alpha"]),
            json!(["budget", "high"])
        ]
    );
    pool.reset(None).await;
    assert!(matches!(
        f.prompt(&pool, Some("not-listed")).await,
        Err(Error::ModelConfirmation(_))
    ));
    assert_eq!(f.launches().len(), 3);
    assert_eq!(
        f.trace()
            .iter()
            .filter(|m| m["method"] == "session/prompt")
            .count(),
        1
    );
    let f = Fixture::new(Agent::Antigravity, "old");
    assert!(matches!(
        pool.models(&f.target).await,
        Err(Error::UnsupportedOption { .. })
    ));
    let f = Fixture::new(Agent::Antigravity, "quota");
    assert!(
        f.prompt(&pool, None)
            .await
            .unwrap_err()
            .to_string()
            .contains("quota")
    );
    assert!(antigravity_error("⚠ RESOURCE_EXHAUSTED\nactual answer").is_none());
    let unsafe_name = Pool::new(PoolOptions {
        client_name: "../elsewhere".into(),
        ..PoolOptions::default()
    });
    assert!(matches!(
        f.prompt(&unsafe_name, None).await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn warm_processes_are_partitioned_by_environment_and_expire() {
    let pool = Pool::new(PoolOptions {
        idle_ttl: Duration::from_millis(500),
        ..PoolOptions::default()
    });
    let mut f = Fixture::new(Agent::Copilot, "normal");
    f.target
        .env
        .insert("COPILOT_ALLOW_ALL".into(), Some("true".into()));
    f.target
        .env
        .insert("COPILOT_ASSISTED_APPROVAL".into(), Some("true".into()));
    pool.warm(&f.target).await.unwrap();
    assert_eq!(f.prompt(&pool, None).await.unwrap(), "1");
    assert_eq!(f.prompt(&pool, None).await.unwrap(), "2");
    f.target.env.insert("SCOPE".into(), Some("new".into()));
    assert_eq!(f.prompt(&pool, None).await.unwrap(), "1");
    let starts = f.launches();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[1]["inherit"], false);
    assert_eq!(starts[1]["scope"], "new");
    let dir = PathBuf::from(starts[1]["cwd"].as_str().unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    timeout(Duration::from_secs(10), async {
        while dir.exists() {
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(pool.status(Agent::Copilot).idle, 0);
}

#[tokio::test]
async fn claude_is_single_use_by_default() {
    let f = Fixture::new(Agent::Claude, "normal");
    let pool = Pool::default();
    for _ in 0..2 {
        assert_eq!(f.prompt(&pool, None).await.unwrap(), "ok");
        assert_eq!(pool.status(Agent::Claude).idle, 0);
    }
    assert_eq!(f.launches().len(), 2);
    for launch in f.launches() {
        let pair = launch["args"]
            .as_array()
            .unwrap()
            .windows(2)
            .find(|w| w[0] == "--system-prompt-file")
            .unwrap();
        assert!(!PathBuf::from(pair[1].as_str().unwrap()).exists());
    }
}

#[tokio::test]
async fn shutdown_cancels_launch_and_queue_then_reopens_admission() {
    let pool = Pool::default();
    let f = Fixture::new(Agent::Kimi, "stuck");
    let flag = Arc::<AtomicBool>::default();
    let first = pool.complete(&f.target, Prompt::default(), flag.clone(), |_| {}, |_| {});
    let mut events = Vec::new();
    let pending = pool.complete(
        &f.target,
        Prompt::default(),
        Default::default(),
        |e| events.push(e),
        |_| {},
    );
    let quit = async {
        while !f.dir.path().join("messages").is_file() {
            sleep(Duration::from_millis(10)).await;
        }
        assert!(pool.shutdown(Duration::from_secs(3)).await);
    };
    let (first, pending, ()) = timeout(Duration::from_secs(12), async {
        tokio::join!(biased; first, pending, quit)
    })
    .await
    .unwrap();
    assert!(matches!(first, Err(Error::Cancelled)) && matches!(pending, Err(Error::Cancelled)));
    assert!(flag.load(Ordering::Acquire));
    assert_eq!(
        events,
        [QueueEvent::Queued {
            position: 1,
            active: 1,
            limit: 1
        }]
    );
    assert_eq!(pool.status(Agent::Kimi).active, 0);
    let fresh = Fixture::new(Agent::Kimi, "normal");
    assert_eq!(fresh.prompt(&pool, None).await.unwrap(), "1");
    assert!(pool.shutdown(Duration::from_secs(3)).await);
}
#[tokio::test]
async fn inline_and_deferred_images_never_share_a_text_process() {
    use oar::local::ImageRequest;
    let pool = Pool::default();
    for scenario in ["inline", "reference", "failed"] {
        let f = Fixture::new(Agent::Codex, scenario);
        pool.warm(&f.target).await.unwrap();
        let reply = pool
            .codex_image(
                &f.target,
                ImageRequest {
                    cwd: f.dir.path(),
                    text: "mock",
                    model: None,
                    service_name: None,
                    timeout: Duration::from_secs(8),
                },
            )
            .await;
        if scenario == "failed" {
            assert!(reply.is_err());
        } else {
            let response = reply.unwrap();
            assert_eq!(response.revised_prompt.as_deref(), Some("revised"));
            assert_eq!(
                response.base64.as_deref(),
                Some(if scenario == "inline" { "YQ==" } else { "Yg==" })
            );
            if scenario == "reference" {
                let messages = f.trace();
                let read = messages
                    .iter()
                    .find(|m| m["method"] == "thread/images/read")
                    .unwrap();
                assert_eq!(
                    read["params"],
                    json!({"threadId":"work","turnId":"active","itemId":"out","index":0})
                );
            }
        }
        assert_eq!(f.launches().len(), 2);
        assert_eq!(pool.status(Agent::Codex).idle, 1);
        pool.reset(None).await;
    }
}
#[tokio::test]
async fn maintenance_is_bounded_and_interrupts_a_split_prompt_without_newline() {
    use oar::local::run_command;
    let mut f = Fixture::new(Agent::Omp, "normal");
    let secret = "only-a-test-placeholder";
    f.target
        .env
        .insert("OAR_TEST_TOKEN".into(), Some(secret.into()));
    let command = |marker, budget| {
        run_command(
            &f.target.executable,
            &f.target.env,
            Some(f.dir.path()),
            ["maintenance"],
            budget,
            marker,
        )
    };
    let result = command(Some("Continue now?"), Duration::from_secs(6))
        .await
        .unwrap();
    assert!(result.prompted && !result.success && !result.timed_out);
    assert!(result.output.contains("更新済み"));
    assert!(!result.output.contains(secret));
    assert!(result.output.contains("[redacted]"));
    let result = command(None, Duration::from_millis(250)).await.unwrap();
    assert!(result.timed_out && !result.success && !result.prompted);
    assert!(command(Some(""), Duration::from_secs(1)).await.is_err());
    assert!(
        run_command(
            "relative".as_ref(),
            &f.target.env,
            None,
            ["--version"],
            Duration::from_secs(1),
            None
        )
        .await
        .is_err()
    );
}
