//! tagbot/agent.py: sesiones, flujo SSE, facturación y archivos.
use super::*;
const AGENT: &str = "POST /v1/agents";
const SKILLS: &str = "POST /v1/skills";
const HISTORY: &str = "GET /v1/sessions/sesn_1/events?order=desc&limit=100";
const ENV: &str = "POST /v1/environments";
const CREATE: &str = "POST /v1/sessions";
const SESSION: &str = "GET /v1/sessions/sesn_1";
const STREAM: &str = "GET /v1/sessions/sesn_1/events/stream";
const EVENTS: &str = "POST /v1/sessions/sesn_1/events";
const FILES: &str = "GET /v1/files?scope_id=sesn_1";
fn message(text: &str) -> Value {
    json!({"type":"agent.message","content":[{"type":"text","text":text}]})
}
fn tool(name: &str) -> Value {
    json!({"type":"agent.tool_use","name":name,"evaluated_permission":"allow"})
}
fn idle(reason: &str) -> Value {
    json!({"type":"session.status_idle","stop_reason":{"type":reason}})
}
fn chart() -> Value {
    json!({"id":"file_chart","filename":"chart.png","size_bytes":3,"downloadable":true,"created_at":chrono::Utc::now()})
}
impl Fake {
    fn definitions(&self) {
        self.json(SKILLS, json!({"id":"skill_1"}));
        self.json(AGENT, json!({"id":"agent_1","version":1}));
        self.json(ENV, json!({"id":"env_1"}));
    }
    fn stream(&self, events: &[Value], hang: bool) {
        let mut raw =
            String::from(": inicio\r\nevent: ping\r\ndata: ignored\r\n\r\ndata: ignored\n\n");
        for event in events {
            raw.push_str(&format!(
                "event: {}\r\ndata: \r\ndata: {event}\r\n\r\n",
                event["type"].as_str().unwrap()
            ));
        }
        let chunks = raw
            .as_bytes()
            .chunks(7)
            .map(|s| Ok::<_, std::io::Error>(Bytes::copy_from_slice(s)))
            .collect::<Vec<_>>();
        let body = if hang {
            Body::from_stream(stream::iter(chunks).chain(stream::pending()))
        } else {
            Body::from_stream(stream::iter(chunks))
        };
        self.queue(
            STREAM,
            Response::builder()
                .header("content-type", "text/event-stream")
                .body(body)
                .unwrap(),
        );
        self.json(EVENTS, json!({"data":[]}));
    }
    fn cost(&self, cents: &str) {
        self.json(SESSION,json!({"id":"sesn_1","status":"idle","archived_at":null,"usage":{"list_cost":{"amount":cents,"currency":"USD"}}}))
    }
    fn chart(&self) {
        self.json(FILES, json!({"data":[chart()]}));
        self.queue(
            "GET /v1/files/file_chart/content",
            b"PNG".as_slice().into_response(),
        )
    }
}

#[tokio::test]
async fn test_agent_and_environment_are_created_once_and_updated_when_config_changes() {
    let mut f = Fake::new().await;
    f.definitions();
    let first = f.claude();
    let (a, b) = tokio::join!(first.ensure(), first.ensure());
    assert_eq!(a.unwrap(), ("agent_1".into(), "env_1".into()));
    assert_eq!(b.unwrap(), f.claude().ensure().await.unwrap());
    let mut definition = agent_definition(&f.settings);
    definition["skills"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"custom","skill_id":"skill_1","version":"latest"}));
    assert_eq!(f.calls(AGENT)[0].json(), definition);
    assert_eq!(f.calls(SKILLS).len(), 1);
    let upload = String::from_utf8(f.calls(SKILLS)[0].body.to_vec()).unwrap();
    for part in [
        "name=\"files[]\"; filename=\"video-production/SKILL.md\"",
        "name=\"files[]\"; filename=\"video-production/scripts/review.py\"",
        "/mnt/session/outputs/",
    ] {
        assert!(upload.contains(part), "{part}");
    }
    assert!(!upload.contains("/workspace/outputs/"));
    assert_eq!(
        f.calls(ENV)[0].json(),
        json!({"name":"tagbot-agent","config":environment_config(&f.settings)})
    );
    f.settings.effort = "high".into();
    f.json(
        "POST /v1/agents/agent_1",
        json!({"id":"agent_1","version":2}),
    );
    assert_eq!(f.claude().ensure().await.unwrap().0, "agent_1");
    assert_eq!(
        f.calls("POST /v1/agents/agent_1")[0].json()["model"]["effort"],
        "high"
    );
    f.settings.agent_id = "agent_x".into();
    f.settings.environment_id = "env_x".into();
    assert_eq!(
        f.claude().ensure().await.unwrap(),
        ("agent_x".into(), "env_x".into())
    );
    f.done();
}

#[tokio::test]
async fn definitions_missing_on_update_are_recreated() {
    let mut f = Fake::new().await;
    f.definitions();
    f.claude().ensure().await.unwrap();
    f.settings.network = "limited".into();
    f.settings.bot_name = "Otro".into();
    f.status("POST /v1/agents/agent_1", 404, json!({}));
    f.status("POST /v1/environments/env_1", 404, json!({}));
    f.json(AGENT, json!({"id":"agent_2"}));
    f.json(ENV, json!({"id":"env_2"}));
    assert_eq!(
        f.claude().ensure().await.unwrap(),
        ("agent_2".into(), "env_2".into())
    );
    assert_eq!(
        f.calls("POST /v1/environments/env_1")[0].json(),
        json!({"config":environment_config(&f.settings)})
    );
    f.done();
}

#[tokio::test]
async fn test_sessions_are_per_person_with_a_budget_and_expire_when_idle() {
    let mut f = Fake::new().await;
    f.settings.session_budget = 2.5;
    f.settings.idle_hours = 1.;
    f.definitions();
    for i in 1..=4 {
        f.json(CREATE, json!({"id":format!("sesn_{i}"),"status":"idle"}))
    }
    let agent = f.claude();
    let first = agent.session_for(200, 42).await.unwrap();
    assert_eq!(first, ("sesn_1".into(), 0., true));
    assert_eq!(
        f.calls(CREATE)[0].json(),
        json!({"agent":"agent_1","environment_id":"env_1","title":"Discord 200 · 42",
        "metadata":{"guild_id":"200","user_id":"42"},"budget":{"type":"limit","max_list_cost":{"amount":"250","currency":"USD"}}})
    );
    f.cost("0");
    assert_eq!(
        agent.session_for(200, 42).await.unwrap(),
        ("sesn_1".into(), 0., false)
    );
    assert_eq!(agent.session_for(200, 7).await.unwrap().0, "sesn_2");
    f.store
        .db()
        .lock()
        .execute(
            "UPDATE agent_sessions SET last_used='2020-01-01T00:00:00+00:00' WHERE user_id='42'",
            [],
        )
        .unwrap();
    assert_eq!(agent.session_for(200, 42).await.unwrap().0, "sesn_3");
    f.json("GET /v1/sessions/sesn_2", json!({"status":"terminated"}));
    assert_eq!(agent.session_for(200, 7).await.unwrap().0, "sesn_4");
    f.done()
}

#[tokio::test]
async fn test_run_returns_the_text_after_the_last_tool_with_files_and_cost() {
    let f = Fake::new().await;
    let agent = f.claude();
    f.stream(&[message("Voy a mirarlo."),tool("web_search"),json!({"type":"agent.tool_use","name":"bash","evaluated_permission":"ask","id":"sevt_ask"}),idle("requires_action"),message("BTC: **$97k**."),idle("end_turn")],false);
    f.json(EVENTS, json!({"data":[]}));
    f.cost("75");
    f.chart();
    let content = [json!({"type":"text","text":"hola"})];
    let result = agent.run("sesn_1", &content, 0.25, None).await.unwrap();
    assert_eq!(result.text, "BTC: **$97k**.");
    assert_eq!(result.stop, "end_turn");
    assert_eq!(json!(result.tools), json!({"web_search":1,"bash":1}));
    assert_eq!(
        result.files,
        [("chart.png".into(), Bytes::from_static(b"PNG"))]
    );
    assert_eq!((result.cost, result.total_cost), (0.5, 0.75));
    assert_eq!(&f.routes()[..3], [STREAM, EVENTS, EVENTS]);
    assert_eq!(
        f.calls(EVENTS)[0].json(),
        json!({"events":[{"type":"user.message","content":content}]})
    );
    let denial = f.calls(EVENTS)[1].json();
    assert_eq!(denial["events"][0]["tool_use_id"], "sevt_ask");
    assert_eq!(denial["events"][0]["result"], "deny");
    assert_eq!(
        f.calls("GET /v1/files/file_chart/content")[0].headers["accept"],
        "application/binary"
    );
    f.stream(&[message("Se llama chart.png."), idle("end_turn")], false);
    f.cost("75");
    f.json(FILES, json!({"data":[chart()]}));
    let again = agent.run("sesn_1", &[], 0.75, None).await.unwrap();
    assert!(again.files.is_empty() && again.text == "Se llama chart.png.");
    f.done()
}

#[tokio::test]
async fn test_run_times_out_interrupts_and_skips_big_files() {
    let mut f = Fake::new().await;
    f.settings.timeout = 1;
    f.stream(&[message("Parcial")], true);
    f.json(EVENTS, json!({}));
    f.cost("0");
    f.json(FILES,json!({"data":[{"id":"big","filename":"video.mp4","size_bytes":50000000,"created_at":chrono::Utc::now()}]}));
    let result = f.claude().run("sesn_1", &[], 0., None).await.unwrap();
    assert!(result.stop == "timeout" && result.text == "Parcial");
    assert_eq!(
        f.calls(EVENTS)[1].json(),
        json!({"events":[{"type":"user.interrupt"}]})
    );
    assert_eq!(result.skipped_files, ["video.mp4"]);
    assert!(result.files.is_empty());
    f.done()
}

#[tokio::test]
async fn test_claude_tool_calls_are_reported_as_progress() {
    let f = Fake::new().await;
    f.stream(
        &[
            message("Voy a buscarlo."),
            json!({"type":"agent.tool_use","name":"web_search","input":{"query":"btc"}}),
            message("Listo."),
            idle("end_turn"),
        ],
        false,
    );
    f.cost("0");
    f.chart();
    let mut steps = vec![];
    let result = f
        .claude()
        .run(
            "sesn_1",
            &[],
            0.,
            Some(&mut |s| {
                steps.push(s);
                Box::pin(async {})
            }),
        )
        .await
        .unwrap();
    assert_eq!(result.text, "Listo.");
    assert_eq!(steps, ["💬 Voy a buscarlo.", "🔎 Buscando «btc»"]);
    f.done()
}

#[tokio::test]
async fn test_files_that_show_up_late_are_waited_for_briefly() {
    let f = Fake::new().await;
    let client = f.claude();
    f.stream(&[tool("bash"), message("Hecho."), idle("end_turn")], false);
    f.cost("0");
    f.json(FILES, json!({"data":[]}));
    f.chart();
    let result = client.run("sesn_1", &[], 0., None).await.unwrap();
    assert_eq!(result.files.len(), 1);
    assert_eq!(f.calls(FILES).len(), 2);
    f.stream(&[tool("bash"), message("Nada."), idle("end_turn")], false);
    f.cost("0");
    for _ in 0..3 {
        f.json(FILES, json!({"data":[]}))
    }
    assert!(
        client
            .run("sesn_1", &[], 0., None)
            .await
            .unwrap()
            .files
            .is_empty()
    );
    f.done()
}

#[tokio::test]
async fn upload_mount_pagination_custom_tool_and_session_errors() {
    let f = Fake::new().await;
    let client = f.claude();
    f.json("POST /v1/files", json!({"id":"f1"}));
    let mount = "POST /v1/sessions/sesn_1/resources";
    f.json(mount, json!({"id":"r"}));
    assert_eq!(
        client.upload("sesn_1", "ventas.csv", b"a,b").await.unwrap(),
        "/mnt/session/uploads/discord/ventas.csv"
    );
    let call = &f.calls("POST /v1/files")[0];
    let boundary = call.headers["content-type"]
        .to_str()
        .unwrap()
        .strip_prefix("multipart/form-data; boundary=")
        .unwrap();
    assert_eq!(
        call.body,
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"ventas.csv\"\r\nContent-Type: text/csv\r\n\r\na,b\r\n--{boundary}--\r\n"
        )
    );
    assert_eq!(
        f.calls(mount)[0].json(),
        json!({"type":"file","file_id":"f1","mount_path":"/discord/ventas.csv"})
    );
    f.stream(
        &[
            message("¡Listo!"),
            json!({"type":"agent.mcp_tool_use","name":"go"}),
            json!({"type":"agent.custom_tool_use","id":"ct"}),
            json!({"type":"session.error","error":{"type":"oops"}}),
            json!({"type":"session.status_terminated"}),
        ],
        false,
    );
    f.json(EVENTS, json!({}));
    f.status(SESSION, 403, json!({}));
    f.json(
        FILES,
        json!({"data":[{"id":"old","created_at":"2020-01-01T00:00:00Z"}],"next_page":"abc+="}),
    );
    f.json(
        &format!("{FILES}&page=abc%2B%3D"),
        json!({"data":[chart()],"next_page":null}),
    );
    f.queue(
        "GET /v1/files/file_chart/content",
        b"PNG".as_slice().into_response(),
    );
    let r = client.run("sesn_1", &[], 1., None).await.unwrap();
    assert!(
        r.stop == "terminated" && r.text == "¡Listo!" && r.total_cost == 1. && r.files.len() == 1
    );
    assert_eq!(r.errors, ["oops"]);
    assert_eq!(r.tools["go"], 1);
    assert_eq!(
        f.calls(EVENTS)[1].json(),
        json!({"events":[{"type":"user.custom_tool_result","custom_tool_use_id":"ct","content":[{"type":"text","text":"Not available."}],"is_error":true}]})
    );
    f.done()
}

#[tokio::test]
async fn sdk_retries_and_errors() {
    let f = Fake::new().await;
    for status in [409, 400, 529] {
        f.queue(
            EVENTS,
            Response::builder()
                .status(status)
                .header("retry-after-ms", "1")
                .header(
                    "x-should-retry",
                    if status == 529 { "false" } else { "true" },
                )
                .body(Body::empty())
                .unwrap(),
        );
    }
    let e = f.claude().interrupt("sesn_1").await.unwrap_err();
    assert_eq!(e.message, explain(Some(529), "").message);
    assert_eq!(f.calls(EVENTS)[2].headers["x-stainless-retry-count"], "2");
    f.queue(
        STREAM,
        "event: error\ndata: {\"message\":\"credit\"}\n\n".into_response(),
    );
    f.json(EVENTS, json!({}));
    let e = f.claude().run("sesn_1", &[], 0., None).await.unwrap_err();
    assert!(e.message.contains("sin crédito"));
    f.done()
}

#[tokio::test]
async fn sdk_mime_and_missing_downloadable() {
    let f = Fake::new().await;
    let c = f.claude();
    for (i, (name, mime)) in [
        ("test.py", "text/x-python"),
        ("x.ts", "text/vnd.trolltech.linguist"),
        ("a.tar.gz", "application/x-tar"),
        ("f.unknown", "application/octet-stream"),
    ]
    .into_iter()
    .enumerate()
    {
        f.json("POST /v1/files", json!({"id":"file"}));
        f.json(
            "POST /v1/sessions/sesn_1/resources",
            json!({"id":"resource"}),
        );
        c.upload("sesn_1", name, b"xxx").await.unwrap();
        assert!(
            String::from_utf8_lossy(&f.calls("POST /v1/files")[i].body)
                .contains(&format!("Content-Type: {mime}\r\n"))
        );
    }
    let mut item = chart();
    item.as_object_mut().unwrap().shift_remove("downloadable");
    f.json(FILES, json!({"data":[item]}));
    f.cost("0");
    let mut result = AgentResult::default();
    c.collect(
        "sesn_1",
        &mut result,
        chrono::Utc::now() - chrono::TimeDelta::seconds(5),
        0.,
    )
    .await;
    assert_eq!(result.skipped_files, ["chart.png"]);
    f.done()
}

#[tokio::test]
async fn concurrent_session_and_encoded_id() {
    let f = Fake::new().await;
    let c = f.claude();
    f.definitions();
    f.json(CREATE, json!({"id":"sesn_1"}));
    f.cost("0");
    let (a, b) = tokio::join!(c.session_for(200, 42), c.session_for(200, 42));
    let a = a.unwrap();
    let b = b.unwrap();
    assert_eq!(a.0, b.0);
    assert_ne!(a.2, b.2);
    f.json("POST /v1/sessions/a%2Fb%3F/events", json!({}));
    c.interrupt("a/b?").await.unwrap();
    assert!(c.interrupt("..").await.is_err());
    f.done()
}

#[tokio::test]
async fn lower_session_cap_and_stale_costs_do_not_reopen_spent_credit() {
    let f = Fake::new().await;
    let agent = f.claude();
    f.store.agent_session_set(200, 42, "sesn_old").unwrap();
    f.store
        .agent_session_touch(200, 42, agent.settings.session_budget)
        .unwrap();
    f.definitions();
    f.json(CREATE, json!({"id":"sesn_1"}));
    assert_eq!(
        agent.session_for(200, 42).await.unwrap(),
        ("sesn_1".into(), 0., true)
    );
    f.cost("20");
    f.json(FILES, json!({"data":[]}));
    let mut result = AgentResult::default();
    agent
        .collect("sesn_1", &mut result, chrono::Utc::now(), 0.5)
        .await;
    assert_eq!((result.cost, result.total_cost), (0., 0.5));
    f.done();
}

#[tokio::test]
async fn cancelled_while_opening_stream_does_not_send_user_message() {
    let f = Fake::new().await;
    f.queue(STREAM, ": inicio\n\n".into_response());
    assert!(
        f.claude()
            .run_guarded("sesn_1", &[], 0., None, || false)
            .await
            .is_err()
    );
    assert!(f.calls(EVENTS).is_empty());
    f.done();
}

#[tokio::test]
async fn eof_without_terminal_event_interrupts_and_collects_partial_usage() {
    let f = Fake::new().await;
    f.stream(&[message("parcial")], false);
    f.status(STREAM, 404, json!({}));
    f.json(EVENTS, json!({"data":[]}));
    f.json(FILES, json!({"data":[]}));
    f.cost("12");
    let result = f.claude().run("sesn_1", &[], 0., None).await.unwrap();
    assert_eq!(result.stop, "retries_exhausted");
    assert_eq!(result.cost, 0.12);
    assert_eq!(result.text, "parcial");
    assert_eq!(
        f.calls(EVENTS)[1].json()["events"][0]["type"],
        "user.interrupt"
    );
    f.done();
}

fn stamped(id: &str, mut event: Value) -> Value {
    event["id"] = json!(id);
    event["processed_at"] = json!(chrono::Utc::now());
    event
}

#[tokio::test]
async fn a_dropped_stream_is_resumed_without_losing_or_repeating_events() {
    let f = Fake::new().await;
    let bash = stamped("e2", tool("bash"));
    let search = stamped("e3", tool("web_search"));
    // El primer flujo se corta tras e2; e3 solo queda en el historial.
    f.json(EVENTS, json!({"data":[{"id":"u2","type":"user.message"}]}));
    f.stream(&[stamped("e1", message("Voy.")), bash.clone()], false);
    f.stream(
        &[
            search.clone(),
            stamped("e4", message("Hecho.")),
            stamped("e5", idle("end_turn")),
        ],
        false,
    );
    f.json(
        HISTORY,
        json!({"data":[{"id":"q","type":"user.interrupt","processed_at":null},search],"next_page":"p2"}),
    );
    // Lo anterior a nuestro mensaje es de otro turno: su final no puede cerrar este.
    f.json(
        &format!("{HISTORY}&page=p2"),
        json!({"data":[bash,stamped("e1", message("Voy.")),stamped("u2", json!({"type":"user.message"})),stamped("e0", idle("end_turn"))]}),
    );
    f.cost("10");
    f.json(FILES, json!({"data":[chart()]}));
    f.queue(
        "GET /v1/files/file_chart/content",
        b"PNG".as_slice().into_response(),
    );
    let result = f.claude().run("sesn_1", &[], 0., None).await.unwrap();
    assert_eq!(
        (result.stop.as_str(), result.text.as_str()),
        ("end_turn", "Hecho.")
    );
    assert_eq!(json!(result.tools), json!({"bash":1,"web_search":1}));
    assert_eq!(f.calls(EVENTS).len(), 1);
}

#[tokio::test]
async fn a_rewritten_file_is_sent_once_in_its_last_version() {
    let f = Fake::new().await;
    let now = chrono::Utc::now();
    let file = |id: &str, name: &str, secs: i64| json!({"id":id,"filename":name,"size_bytes":3,"downloadable":true,"created_at":now + chrono::TimeDelta::seconds(secs)});
    let mut mounted = file("mounted", "foto.png", 0);
    mounted["downloadable"] = json!(false);
    f.json(
        FILES,
        json!({"data":[mounted,file("new","a.png",9),file("old","a.png",1),file("other","b.png",5)]}),
    );
    f.cost("0");
    for (id, data) in [("other", "B"), ("new", "A2")] {
        f.queue(&format!("GET /v1/files/{id}/content"), data.into_response());
    }
    let mut result = AgentResult::default();
    f.claude().collect("sesn_1", &mut result, now, 0.).await;
    // El adjunto que montamos nosotros no es una entrega fallida.
    assert!(result.skipped_files.is_empty());
    assert_eq!(
        result.files,
        [
            ("b.png".into(), Bytes::from_static(b"B")),
            ("a.png".into(), Bytes::from_static(b"A2"))
        ]
    );
    f.done();
}

#[tokio::test]
async fn a_session_from_the_other_provider_is_replaced() {
    let f = Fake::new().await;
    f.store.agent_session_set(200, 42, "sess_openai").unwrap();
    f.status("GET /v1/sessions/sess_openai", 400, json!({}));
    f.definitions();
    f.json(CREATE, json!({"id":"sesn_1"}));
    assert_eq!(
        f.claude().session_for(200, 42).await.unwrap(),
        ("sesn_1".into(), 0., true)
    );
    f.done();
}

#[tokio::test]
async fn the_video_skill_is_versioned_and_its_failure_does_not_stop_the_agent() {
    let f = Fake::new().await;
    f.status(SKILLS, 400, json!({}));
    f.json(AGENT, json!({"id":"agent_1"}));
    assert_eq!(f.claude().ensure_agent().await.unwrap(), "agent_1");
    assert_eq!(f.calls(AGENT)[0].json(), agent_definition(&f.settings));
    f.store.set_state("agent_skill_id", "skill_1").unwrap();
    f.store.set_state("agent_skill_hash", "vieja").unwrap();
    f.json("POST /v1/skills/skill_1/versions", json!({"id":"v2"}));
    f.json("POST /v1/agents/agent_1", json!({"id":"agent_1"}));
    f.claude().ensure_agent().await.unwrap();
    assert_eq!(
        f.calls("POST /v1/agents/agent_1")[0].json()["skills"][4]["skill_id"],
        "skill_1"
    );
    // Con todo guardado, un reinicio no vuelve a subir nada.
    f.claude().ensure_agent().await.unwrap();
    f.done();
}
