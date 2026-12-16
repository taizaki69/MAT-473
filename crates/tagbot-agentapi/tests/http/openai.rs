//! tagbot/agent_openai.py: turnos, plantillas, espera, cancelación y liquidación.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::HashSet;
const TEMPLATE: &str = "POST /v1/agents/environments/templates";
const CREATE: &str = "POST /v1/agents/sessions";
const SESSION: &str = "GET /v1/agents/sessions/sess_1";
const EVENT: &str = "POST /v1/agents/sessions/sess_1/events";
const LATEST: &str = "GET /v1/agents/sessions/sess_1/turns?order=desc&limit=1";
const USAGE: &str = "GET /v1/agents/sessions/sess_1/turns?order=desc&limit=20";
const RECENT: &str = "GET /v1/agents/sessions/sess_1/items?order=desc&limit=10";
const ITEMS: &str = "GET /v1/agents/sessions/sess_1/items?order=desc&limit=100";
const ARTIFACTS: &str = "GET /v1/agents/sessions/sess_1/artifacts?limit=100";
const ENV: &str = "GET /v1/agents/environments/env_sess_1";
const UPLOAD: &str = "POST /v1/agents/environments/env_sess_1/files";

fn answer(turn: &str, text: &str) -> Value {
    json!({"type":"message","role":"assistant","turn_id":turn,"phase":"final_answer","content":[{"type":"output_text","text":text}]})
}
fn usage() -> Value {
    json!({"input_tokens":11000,"input_tokens_details":{"cached_tokens":10000},"output_tokens":100})
}
fn turn(id: &str, status: &str) -> Value {
    json!({"id":id,"status":status,"usage":usage(),"started_at":100,"completed_at":160,"error":null})
}
impl Fake {
    fn next_session(&self, n: u32) {
        self.status(CREATE,201,json!({"id":format!("sess_{n}"),"status":"idle","environment":{"id":format!("env_sess_{n}")}}))
    }
    async fn session(&self) -> OpenAIAgentClient {
        self.status(TEMPLATE, 201, json!({"id":"envtmpl_1"}));
        self.next_session(1);
        let client = self.openai();
        assert_eq!(
            client.session_for(200, 42).await.unwrap(),
            ("sess_1".into(), 0., true)
        );
        client
    }
    fn latest(&self, turn: Value) {
        self.json(LATEST, json!({"data":[turn]}))
    }
    fn event(&self) {
        self.queue(
            EVENT,
            Response::builder().status(202).body(Body::empty()).unwrap(),
        )
    }
    fn turn(&self, id: &str, status: &str, text: &str) {
        self.event();
        self.latest(turn(id, status));
        self.json(ITEMS, json!({"data":[answer(id,text)]}));
        self.json(ARTIFACTS, json!({"data":[]}));
    }
}

#[tokio::test]
async fn test_a_turn_runs_in_a_session_from_the_template_and_returns_files_and_cost() {
    let f = Fake::new().await;
    let c = f.session().await;
    let sid = "sess_1";
    assert_eq!(f.calls(TEMPLATE)[0].json(), template_config(&c.settings));
    let body = f.calls(CREATE)[0].json();
    assert_eq!(
        body["agent"],
        json!({"model":"gpt-6.1-sol","reasoning":{"effort":"medium"},"tools":[{"type":"web_search"}],"instructions":format!("{}\n\n{}",system_prompt(&c.settings),include_str!("../../src/codex.txt").trim())})
    );
    let mut environment = body["environment"].clone();
    let files = environment
        .as_object_mut()
        .unwrap()
        .remove("files")
        .unwrap();
    assert_eq!(
        environment,
        json!({"type":"openai_hosted","environment_template_id":"envtmpl_1","container_size":"large","capability_directories":["/workspace/skills"]})
    );
    let files = files.as_array().unwrap();
    assert_eq!(files.len(), 2);
    for (name, expected) in [
        (
            "SKILL.md",
            include_str!("../../skills/video-production/SKILL.md"),
        ),
        (
            "scripts/review.py",
            include_str!("../../skills/video-production/scripts/review.py"),
        ),
    ] {
        let path = format!("/workspace/skills/video-production/{name}");
        let file = files.iter().find(|f| f["path"] == path).unwrap();
        assert_eq!(file["type"], "inline");
        assert_eq!(
            STANDARD.decode(file["data"].as_str().unwrap()).unwrap(),
            expected.as_bytes()
        );
    }
    assert_eq!(
        body["metadata"],
        json!({"app":"tagbot","guild_id":"200","user_id":"42"})
    );
    let prompt = body["agent"]["instructions"].as_str().unwrap();
    assert!(
        prompt.contains("an OpenAI model")
            && !prompt.contains("Claude")
            && prompt.contains("/workspace/outputs/")
            && !prompt.contains("/mnt/session")
    );
    for state in ["provisioning", "provisioning", "connected"] {
        f.json(ENV, json!({"status":state}))
    }
    f.status(UPLOAD, 201, json!({"path":"x"}));
    assert_eq!(
        c.upload(sid, "datos.csv", b"a,b").await.unwrap().as_deref(),
        Some("/workspace/inbox/datos.csv")
    );
    assert_eq!(f.calls(ENV).len(), 3);
    assert_eq!(
        f.calls(UPLOAD)[0].json(),
        json!({"path":"/workspace/inbox/datos.csv","type":"inline","data":"YSxi"})
    );
    assert_eq!(
        c.upload(sid, "huge.bin", &vec![0; 6 * 1024 * 1024])
            .await
            .unwrap(),
        None
    );
    let first = turn("turn_1", "completed");
    f.event();
    f.latest(first.clone());
    f.json(ITEMS,json!({"data":[answer("turn_1","BTC: **$65k**."),{"type":"command_execution","turn_id":"turn_1"},{"type":"web_search_call","turn_id":"turn_1"}]}));
    let artifacts = json!({"data":[{"turn_id":"turn_1","id":"art_1","path":"/workspace/outputs/chart.png","size_bytes":10,"created_at":1}]});
    f.json(ARTIFACTS, artifacts.clone());
    f.queue(
        "GET /v1/agents/sessions/sess_1/artifacts/art_1/content",
        "PNG-art_1".into_response(),
    );
    let content = [json!({"type":"text","text":"Ana: precio"})];
    let mut result = c.run(sid, &content, 0., None).await.unwrap();
    assert!(result.text == "BTC: **$65k**." && result.stop == "end_turn" && result.cost == 0.);
    assert_eq!(
        result.files,
        [("chart.png".into(), Bytes::from_static(b"PNG-art_1"))]
    );
    assert!(f.calls(USAGE).is_empty());
    f.json(USAGE, json!({"data":[first]}));
    c.settle(sid, &mut result, 0.).await.unwrap();
    assert!((result.cost - 0.134).abs() < 1e-12);
    let event = &f.calls(EVENT)[0];
    assert_eq!(
        event.json(),
        json!({"events":[{"type":"agent.session.input.message","input":to_input(&content)}]})
    );
    assert_eq!(event.headers["idempotency-key"].len(), 32);
    let second = json!({"id":"turn_2","status":"completed","usage":null});
    f.latest(first.clone());
    f.event();
    f.latest(second.clone());
    f.json(
        ITEMS,
        json!({"data":[answer("turn_2","Se llama chart.png."),answer("turn_1","BTC")]}),
    );
    f.json(ARTIFACTS, artifacts);
    let mut again = c.run(sid, &[], result.total_cost, None).await.unwrap();
    for _ in 0..2 {
        f.json(USAGE, json!({"data":[second,first]}))
    }
    c.settle(sid, &mut again, result.total_cost).await.unwrap();
    assert!(again.text == "Se llama chart.png." && again.files.is_empty() && again.cost == 0.);
    f.json(SESSION, json!({"status":"idle"}));
    assert_eq!(c.session_for(200, 42).await.unwrap().0, sid);
    assert_eq!(f.calls(TEMPLATE).len(), 1);
    f.done();
}

#[tokio::test]
async fn test_timeout_cancels_the_turn_and_budget_or_failed_session_start_over() {
    let f = Fake::new().await;
    let mut c = f.session().await;
    c.settings.timeout = 1;
    f.event();
    f.event();
    for _ in 0..2 {
        f.json(LATEST, json!({"data":[]}))
    }
    f.latest(turn("turn_x", "cancelled"));
    f.json(ITEMS, json!({"data":[answer("turn_x","Parcial")]}));
    f.json(ARTIFACTS, json!({"data":[]}));
    let result = c.run("sess_1", &[], 0., None).await.unwrap();
    assert!(result.stop == "timeout" && result.text == "Parcial");
    assert_eq!(
        f.calls(EVENT)[1].json(),
        json!({"events":[{"type":"agent.session.input.cancel"}]})
    );
    c.settings.timeout = 0;
    c.settings.session_budget = 0.001;
    f.latest(turn("turn_x", "cancelled"));
    f.turn("t2", "completed", "ok");
    let mut result = c.run("sess_1", &[], 0., None).await.unwrap();
    assert_eq!(result.stop, "end_turn");
    f.json(USAGE, json!({"data":[turn("t2","completed")]}));
    c.settle("sess_1", &mut result, 0.).await.unwrap();
    assert_eq!(result.stop, "budget_reached");
    f.store.agent_session_touch(200, 42, 5.).unwrap();
    f.next_session(2);
    assert_eq!(c.session_for(200, 42).await.unwrap().0, "sess_2");
    c.settings.session_budget = 2.;
    f.json("GET /v1/agents/sessions/sess_2", json!({"status":"idle"}));
    assert_eq!(c.session_for(200, 42).await.unwrap().0, "sess_2");
    f.json("GET /v1/agents/sessions/sess_2", json!({"status":"failed"}));
    f.next_session(3);
    assert_eq!(c.session_for(200, 42).await.unwrap().0, "sess_3");
    f.done();
}

#[tokio::test]
async fn test_failed_turns_and_openai_errors_are_explained() {
    let f = Fake::new().await;
    let c = f.session().await;
    f.turn("t", "failed", "");
    let r = c.run("sess_1", &[], 0., None).await.unwrap();
    assert_eq!(r.stop, "retries_exhausted");
    assert_eq!(r.errors, ["failed"]);
    f.status(
        CREATE,
        429,
        json!({"error":{"code":"insufficient_quota","message":"quota"}}),
    );
    assert!(
        c.session_for(200, 7)
            .await
            .unwrap_err()
            .message
            .contains("sin crédito")
    );
    f.status(CREATE, 401, json!({"error":{"message":"bad key"}}));
    assert!(
        c.session_for(200, 8)
            .await
            .unwrap_err()
            .message
            .contains("OPENAI_API_KEY")
    );
    f.done();
}

#[tokio::test]
async fn test_progress_reports_the_steps_of_the_running_turn() {
    let f = Fake::new().await;
    let c = f.session().await;
    let data = json!({"data":[
        {"id":"i5","type":"mcp_call","turn_id":"live","arguments":"privado"},
        {"id":"i4","type":"command_execution","turn_id":"old","command":"ls"},
        {"id":"i3","type":"message","turn_id":"live","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Voy a hacer la gráfica."}]},
        {"id":"i2","type":"web_search_call","turn_id":"live","action":{"query":"btc hoy"}},
        {"id":"i1","type":"command_execution","turn_id":"live","command":"/bin/bash -lc 'python plot.py'"}]});
    let mut seen = HashSet::new();
    let mut steps = Vec::new();
    for _ in 0..2 {
        f.json(RECENT, data.clone());
        c.report("sess_1", "live", &mut seen, &mut |step| {
            steps.push(step);
            Box::pin(async {})
        })
        .await;
    }
    assert_eq!(
        steps,
        [
            "💻 `python plot.py`",
            "🔎 Buscando «btc hoy»",
            "💬 Voy a hacer la gráfica.",
            "🛠️ Usando una herramienta externa"
        ]
    );
    f.done()
}

#[tokio::test]
async fn test_new_sessions_skip_the_turn_lookup_and_usage_is_read_again_if_late() {
    let f = Fake::new().await;
    let c = f.session().await;
    f.turn("t1", "completed", "ok");
    c.run("sess_1", &[], 0., None).await.unwrap();
    assert_eq!(f.routes()[2], EVENT);
    let before = f.routes().len();
    f.latest(turn("t1", "completed"));
    f.turn("t2", "completed", "ok");
    let mut r = c.run("sess_1", &[], 0., None).await.unwrap();
    assert_eq!(f.routes()[before], LATEST);
    f.json(USAGE, json!({"data":[{"id":"t2","usage":null}]}));
    f.json(USAGE, json!({"data":[turn("t2","completed")]}));
    c.settle("sess_1", &mut r, 0.).await.unwrap();
    assert!(f.calls(USAGE).len() == 2 && r.cost > 0.);
    f.done()
}

#[tokio::test]
async fn test_each_session_is_priced_with_the_model_it_was_created_with() {
    let f = Fake::new().await;
    let mut c = f.session().await;
    c.settings.model = "gpt-6.3-astra".into();
    f.next_session(2);
    let new = c.session_for(200, 2).await.unwrap().0;
    assert_eq!(f.calls(CREATE)[1].json()["agent"]["model"], "gpt-6.3-astra");
    for (sid, cost) in [("sess_1", 0.004), (new.as_str(), 0.016)] {
        f.json(
            &USAGE.replace("sess_1", sid),
            json!({"data":[{"id":"t1","status":"completed","usage":usage()}]}),
        );
        assert!((c.cost(sid, &AgentResult::default()).await.unwrap() - cost).abs() < 1e-12);
    }
    f.done()
}

#[tokio::test]
async fn retries_preserve_idempotency_and_dropping_run_stops_polling() {
    let f = Fake::new().await;
    let c = f.session().await;
    f.status(EVENT, 503, json!({}));
    f.event();
    c.interrupt("sess_1").await.unwrap();
    let calls = f.calls(EVENT);
    assert_eq!(
        calls[0].headers["idempotency-key"],
        calls[1].headers["idempotency-key"]
    );
    f.event();
    f.latest(turn("running", "in_progress"));
    f.json(
        RECENT,
        json!({"data":[{"turn_id":"running","type":"command_execution","id":"i","command":"ls"}]}),
    );
    let mut steps = Vec::new();
    let run = tokio::time::timeout(
        Duration::from_millis(800),
        c.run(
            "sess_1",
            &[],
            0.,
            Some(&mut |s| {
                steps.push(s);
                Box::pin(async {})
            }),
        ),
    )
    .await;
    assert!(run.is_err());
    assert_eq!(steps, ["💻 `ls`"]);
    tokio::time::sleep(Duration::from_millis(550)).await;
    f.done()
}

#[tokio::test]
async fn template_reuse_change_and_environment_failures() {
    let mut f = Fake::new().await;
    f.session().await;
    assert_eq!(f.openai().ensure().await.unwrap().1, "envtmpl_1");
    f.settings.network = "limited".into();
    f.json(TEMPLATE, json!({"id":"tmpl_2"}));
    assert_eq!(f.openai().ensure().await.unwrap().1, "tmpl_2");
    f.settings.environment_id = "pin".into();
    let c = f.openai();
    assert_eq!(c.ensure().await.unwrap().1, "pin");
    f.json(ENV, json!({"status":"failed"}));
    assert!(
        c.wait_ready("env_sess_1", 90.)
            .await
            .unwrap_err()
            .message
            .contains("no pudo arrancar")
    );
    f.json(ENV, json!({"status":"provisioning"}));
    assert!(
        c.wait_ready("env_sess_1", 0.)
            .await
            .unwrap_err()
            .message
            .contains("tarda demasiado")
    );
    f.done();
}

#[tokio::test]
async fn artifact_limits_order_fallback_and_download_failure() {
    let f = Fake::new().await;
    let c = f.openai();
    f.json(
        ARTIFACTS,
        json!({"data":[
            {"id":"z","turn_id":"turn","path":"/skip.txt","created_at":9},
            {"id":"i","turn_id":"turn","path":"/img.png","created_at":6},
            {"id":"a","turn_id":"turn","path":"/","created_at":2},
            {"id":"old","turn_id":"old","path":"old","created_at":0},
            {"id":"b","turn_id":"turn","path":"big.mp4","size_bytes":10000001,"created_at":3},
            {"id":"c","turn_id":"turn","path":"missing","created_at":4}
        ]}),
    );
    for aid in ["a", "i"] {
        f.queue(
            &format!("GET /v1/agents/sessions/sess_1/artifacts/{aid}/content"),
            "x".into_response(),
        );
    }
    f.status(
        "GET /v1/agents/sessions/sess_1/artifacts/c/content",
        404,
        json!({}),
    );
    let mut result = AgentResult::default();
    c.collect("sess_1", "turn", &mut result).await;
    assert_eq!(
        result.files,
        [
            ("archivo".into(), Bytes::from_static(b"x")),
            ("img.png".into(), Bytes::from_static(b"x"))
        ]
    );
    assert_eq!(result.skipped_files, ["big.mp4", "missing", "skip.txt"]);
    f.done();
}

#[tokio::test]
async fn recent_opaque_ids_and_late_search_charges_survive_restart() {
    let f = Fake::new().await;
    let c = f.session().await;
    let sid = "sess_1";
    let old: Vec<_> = (0..50).map(|i| format!("z{i}")).collect();
    c.save(sid, json!({"billed":old})).unwrap();
    let mut result = AgentResult {
        turn_id: "a".into(),
        stop: "end_turn".into(),
        ..Default::default()
    };
    result.tools.insert("web_search".into(), 1);
    for _ in 0..2 {
        f.json(USAGE, json!({"data":[{"id":"a","usage":null}]}));
    }
    c.settle_and_record(sid, &mut result, 0., (200, 42))
        .await
        .unwrap();
    assert_eq!(result.cost, 0.01);
    for expected in [0.124, 0.] {
        f.json(USAGE, json!({"data":[turn("a","completed")]}));
        let previous = result.total_cost;
        f.openai()
            .settle_and_record(sid, &mut result, previous, (200, 42))
            .await
            .unwrap();
        assert!((result.cost - expected).abs() < 1e-10);
    }
    assert_eq!(
        c.state(sid).unwrap()["billed"].as_array().unwrap().len(),
        50
    );
    assert!((f.store.agent_today(200, 42).unwrap().cost - 0.134).abs() < 1e-10);
    assert!((f.store.agent_session(200, 42).unwrap().unwrap().cost - 0.134).abs() < 1e-10);
    f.done();
}

#[tokio::test]
async fn failed_accounting_rolls_back_the_billed_marker() {
    let f = Fake::new().await;
    let c = f.session().await;
    let mut result = AgentResult {
        turn_id: "t".into(),
        ..Default::default()
    };
    f.store.db().lock().execute_batch("CREATE TRIGGER interrumpir BEFORE INSERT ON agent_usage BEGIN SELECT RAISE(ABORT,'prueba'); END;").unwrap();
    f.json(USAGE, json!({"data":[turn("t","completed")]}));
    assert!(
        c.settle_and_record("sess_1", &mut result, 0., (200, 42))
            .await
            .is_err()
    );
    assert_eq!(c.state("sess_1").unwrap()["billed"], json!([]));
    f.store
        .db()
        .lock()
        .execute_batch("DROP TRIGGER interrumpir")
        .unwrap();
    f.json(USAGE, json!({"data":[turn("t","completed")]}));
    f.openai()
        .settle_and_record("sess_1", &mut result, 0., (200, 42))
        .await
        .unwrap();
    assert!((f.store.agent_today(200, 42).unwrap().cost - 0.124).abs() < 1e-10);
    f.done();
}

#[tokio::test]
async fn undeclared_oversized_artifact_is_discarded_while_streaming() {
    let f = Fake::new().await;
    f.json(
        ARTIFACTS,
        json!({"data":[{"id":"a","turn_id":"t","path":"/a.png","size_bytes":3}]}),
    );
    let chunks =
        stream::iter((0..11).map(|_| Ok::<_, std::io::Error>(Bytes::from(vec![0; 1_000_000]))));
    f.queue(
        "GET /v1/agents/sessions/sess_1/artifacts/a/content",
        Response::new(Body::from_stream(chunks)),
    );
    let mut result = AgentResult::default();
    f.openai().collect("sess_1", "t", &mut result).await;
    assert!(result.files.is_empty());
    assert_eq!(result.skipped_files, ["a.png"]);
    f.done();
}

#[tokio::test]
async fn cancelled_while_looking_up_turn_does_not_send_user_message() {
    let f = Fake::new().await;
    f.latest(turn("old", "completed"));
    assert!(
        f.openai()
            .run_guarded("sess_1", &[], 0., None, || false)
            .await
            .is_err()
    );
    assert!(f.calls(EVENT).is_empty());
    f.done();
}
