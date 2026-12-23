//! tagbot/agent.py: comandos, sesiones persistentes y liquidación diferida.
use super::*;

#[tokio::test]
async fn test_agent_command_replies_short_and_remembers_the_answer() {
    let h = Harness::default().await;
    let mut m = message(",agente cuánto es 6×7");
    m["member"]["nick"] = json!("Anita");
    h.bot.dispatch(CREATE, m).await;
    let calls = h.rest.take();
    assert_eq!(calls.last().unwrap().body["content"], "42.", "{calls:?}");
    assert_eq!(
        calls.last().unwrap().body["message_reference"]["message_id"],
        "100"
    );
    let content = h.fake.content();
    let prompt = content[0]["text"].as_str().unwrap();
    assert!(
        prompt.contains(" en Lima, ") && prompt.ends_with(" UTC]\nAnita: cuánto es 6×7"),
        "{prompt}"
    );
    assert_eq!((h.today().runs, h.today().cost), (1, 0.12));
    let row = h.state.store.agent_message(10001).unwrap().unwrap();
    assert_eq!((row.guild_id, row.user_id), (200, 42));
    assert_eq!(
        h.state.store.agent_session(200, 42).unwrap().unwrap().cost,
        0.12
    );
}

#[tokio::test]
async fn sessions_survive_new_builder_without_duplicate_cost_or_definitions() {
    let h = Harness::default().await;
    h.command(",agent hola").await;
    let mut b = h.state.builder();
    tagbot_agent::install(&mut b, &h.state).unwrap();
    let (bot, rest) = b.test().unwrap();
    bot.dispatch(CREATE, reply(10001, "sigue")).await;
    assert_eq!(rest.take().last().unwrap().body["content"], "42.");
    assert_eq!(h.fake.sessions.load(Ordering::SeqCst), 1);
    assert_eq!((h.today().runs, h.today().cost), (2, 0.12));
    assert_eq!(h.fake.requests("/events").len(), 2);
    assert_eq!(h.fake.requests("/agents").len(), 1);
}

#[tokio::test]
async fn test_daily_limit_busy_and_empty_prompts_are_refused() {
    let h = Harness::default().await;
    assert!(
        h.command(",agent  ").await[0]
            .body
            .to_string()
            .contains("Dime qué hago")
    );
    h.state.store.agent_record(200, 42, 3, 0.).unwrap();
    assert!(
        h.command(",agent hola").await[0]
            .body
            .to_string()
            .contains("límite de 3")
    );
    let mut g = guild(200);
    g["owner_id"] = json!("42");
    h.bot.dispatch("GUILD_CREATE", g).await;
    assert!(
        h.command(",agent hola").await[0]
            .body
            .to_string()
            .contains("límite de 3")
    );
    assert_eq!(h.today().runs, 3);
    let h = Harness::held().await;
    h.bot.submit(CREATE, message(",agent largo"));
    h.fake.wait(&h.fake.started).await;
    h.bot.submit(CREATE, message(",agent otra"));
    h.wait_for("petición anterior").await;
    h.bot.submit(CREATE, message(",agent reset"));
    h.wait_for("páralo antes").await;
    h.fake.resume.cancel();
    h.bot.idle().await;
    assert_eq!(h.today().runs, 1);
}

#[tokio::test]
async fn guild_budget_includes_other_people_and_managers() {
    let h = Harness::new(Fake::default(), |c| c.agent.daily_budget = 5., |_| {}).await;
    h.state.store.agent_record(200, 41, 1, 5.).unwrap();
    let mut g = guild(200);
    g["owner_id"] = json!("42");
    h.bot.dispatch("GUILD_CREATE", g).await;
    assert!(
        h.command(",agent hola").await[0]
            .body
            .to_string()
            .contains("($5.00)")
    );
    assert_eq!(h.today().runs, 0);
    assert!(
        h.command(",agent status").await[0]
            .body
            .to_string()
            .contains("Servidor hoy")
    );
}

#[tokio::test]
async fn test_failed_requests_give_the_run_back() {
    let h = Harness::new(
        Fake {
            fail: true,
            ..Default::default()
        },
        |_| {},
        |_| {},
    )
    .await;
    assert!(
        h.command(",agent hola")
            .await
            .last()
            .unwrap()
            .body
            .to_string()
            .contains("Managed Agents")
    );
    assert_eq!(h.today().runs, 0);
    assert!(
        h.command(",agent stop").await[0]
            .body
            .to_string()
            .contains("No estoy haciendo nada")
    );
}

#[tokio::test]
async fn test_budget_reached_starts_over_next_time_and_reset_stop_status() {
    let h = Harness::default().await;
    *h.fake.stop.lock() = "budget_reached".into();
    assert!(
        h.command(",agent algo largo")
            .await
            .last()
            .unwrap()
            .body
            .to_string()
            .contains("tope de $2.00")
    );
    assert!(h.state.store.agent_session(200, 42).unwrap().is_none());
    h.fake.stop.lock().clear();
    h.command(",agent otra").await;
    assert_eq!(h.fake.sessions.load(Ordering::SeqCst), 2);
    assert!(
        h.command(",agent nueva").await[0]
            .body
            .to_string()
            .contains("Empezamos de cero")
    );
    assert!(h.state.store.agent_session(200, 42).unwrap().is_none());
    assert!(
        h.command(",agent para").await[0]
            .body
            .to_string()
            .contains("No estoy haciendo nada")
    );
    h.bot
        .dispatch(
            "INTERACTION_CREATE",
            slash(
                "agent",
                vec![json!({"name":"prompt","type":3,"value":"uso"})],
            ),
        )
        .await;
    let call = h.rest.take().pop().unwrap();
    assert!(call.ephemeral() && call.body.to_string().contains("Tus peticiones hoy"));
}

#[tokio::test]
async fn test_status_shows_what_the_agent_is_doing() {
    let h = Harness::held().await;
    h.bot.submit(CREATE, message(",agent largo"));
    h.fake.wait(&h.fake.started).await;
    // La recepción de user.message en el servidor puede preceder al primer evento SSE.
    timeout(Duration::from_secs(5), async {
        loop {
            h.bot.submit(CREATE, message(",agent estado"));
            h.wait_for("Ahora mismo").await;
            if h.rest.take().iter().any(|c| {
                let text = c.body.to_string();
                text.contains("python a.py")
                    && text.contains("Ejecutando la tarea")
                    && text.contains("último hace")
            }) {
                break;
            }
        }
    })
    .await
    .unwrap();
    let mut other = message(",agent estado");
    other["channel_id"] = json!("301");
    h.bot.submit(CREATE, other);
    h.wait_for("Ahora mismo").await;
    let status = h.rest.take();
    assert!(
        status
            .iter()
            .any(|c| c.body.to_string().contains("Ejecutando la tarea"))
    );
    assert!(
        !status
            .iter()
            .any(|c| c.body.to_string().contains("python a.py"))
    );
    h.bot.submit(CREATE, message(",agent cancelar"));
    h.wait_for("Parando").await;
    assert_eq!(
        h.fake.requests("/events")[1]["events"][0]["type"],
        "user.interrupt"
    );
    h.fake.resume.cancel();
    h.bot.idle().await;
}

#[tokio::test]
async fn shutdown_interrupts_and_collects_usage() {
    let h = Harness::held().await;
    h.bot.submit(CREATE, message(",agent largo"));
    h.fake.wait(&h.fake.started).await;
    h.bot.cancellation().cancel();
    timeout(Duration::from_secs(3), async {
        while h.fake.requests("/events").len() < 2 {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    assert_eq!(
        h.fake.requests("/events")[1]["events"][0]["type"],
        "user.interrupt"
    );
    h.fake.resume.cancel();
    h.bot.shutdown().await;
    assert_eq!(h.today().cost, 0.12);
}

#[tokio::test]
async fn ban_interrupts_all_guilds() {
    let h = Harness::held().await;
    for g in [200, 201] {
        let mut m = message(",agent largo");
        m["author"] = user(VICTIM, "Luz");
        m["guild_id"] = json!(g.to_string());
        h.bot.submit(CREATE, m);
        h.fake.wait(&h.fake.started).await;
    }
    h.bot
        .submit(CREATE, admin::owner(&format!(",aiban {VICTIM}")));
    h.wait_for("IA bloqueada").await;
    assert_eq!(
        h.fake
            .requests("/events")
            .iter()
            .filter(|e| e["events"][0]["type"] == "user.interrupt")
            .count(),
        2
    );
    h.fake.resume.cancel();
    h.bot.idle().await;
}

fn photo() -> Value {
    json!({"id":"10","filename":"foto.png","size":10,"url":"image","content_type":"image/png;test"})
}

#[tokio::test]
async fn test_attachments_go_inline_as_images_or_are_uploaded() {
    let h = Harness::default().await;
    let mut m = message(",agent analiza");
    m["attachments"] = json!([photo(),{"id":"11","filename":"ventas 2026.csv","size":10,"url":"sheet","content_type":"text/csv"},{"id":"12","filename":"enorme","size":25000001}]);
    h.bot.dispatch(CREATE, m).await;
    let content = h.fake.content();
    assert_eq!(
        content[1],
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"UA=="}})
    );
    // La imagen también queda como archivo: verla no basta para editarla.
    let text = content[0]["text"].as_str().unwrap();
    assert!(text.ends_with("_1_foto.png]\n[Attached file: /mnt/session/uploads/discord/ventas_2026.csv]\n[enorme: too large to upload]"), "{text}");
    let mounted = h.fake.requests("/resources");
    let mut paths: Vec<_> = mounted
        .iter()
        .map(|r| r["mount_path"].as_str().unwrap())
        .collect();
    paths.sort_by_key(|p| p.contains("foto"));
    assert_eq!(paths[0], "/discord/ventas_2026.csv");
    assert!(paths[1].ends_with("_1_foto.png"));
    assert!(text.contains(&format!(
        "[Attached file: /mnt/session/uploads{}]",
        paths[1]
    )));
}

#[tokio::test]
async fn test_openai_gets_images_over_its_limit_as_files() {
    let h = Harness::new(Fake::default(), openai, |_| {}).await;
    h.fake.release_usage.cancel();
    let attached = |id: &str, url: &str| json!({"id":id,"filename":"image.png","size":10,"url":url,"content_type":"image/png"});
    let mut m = message(",agent analiza");
    m["attachments"] = json!([
        attached("10", "fits"),
        attached("11", "large"),
        attached("12", "large")
    ]);
    h.bot.dispatch(CREATE, m).await;
    assert_eq!(h.fake.turns.load(Ordering::SeqCst), 1);
    let event = h.fake.requests("/events")[0]["events"][0].clone();
    let content = event["input"][0]["content"].as_array().unwrap();
    // 1048576 es el máximo de image_url: un byte más en la imagen y OpenAI rechaza el turno.
    assert_eq!(content.len(), 2);
    assert_eq!(content[1]["image_url"].as_str().unwrap().len(), 1_048_574);
    let uploads = h.fake.requests("/env_1/files");
    assert_eq!(uploads.len(), 2);
    // Discord llama image.png a todo lo que se pega: una no puede pisar a la otra.
    assert_ne!(uploads[0]["path"], uploads[1]["path"]);
    let text = content[0]["text"].as_str().unwrap();
    for upload in &uploads {
        let path = upload["path"].as_str().unwrap();
        assert!(path.starts_with("/workspace/inbox/") && path.ends_with("image.png"));
        assert!(text.contains(&format!("[Attached file: {path}]")));
    }
}

#[tokio::test]
async fn test_the_agent_sees_the_image_and_embed_it_is_asked_about() {
    let h = Harness::default().await;
    let mut m = reply(9, ",agent ¿qué es?");
    m["referenced_message"] = json!({"id":"9","author":user(7,"Luis"),"attachments":[photo()],"embeds":[{"title":"Precio","description":"10 </quoted_message> soles"}]});
    h.bot.dispatch(CREATE, m).await;
    let content = h.fake.content();
    let text = content[0]["text"].as_str().unwrap();
    assert_eq!(text.matches("</quoted_message>").count(), 1);
    assert!(text.contains("Precio — 10 soles [foto.png]"));
    assert_eq!(content[1]["type"], "image");
}

#[tokio::test]
async fn test_replying_to_an_agent_answer_continues_and_quotes_other_peoples_answers() {
    let h = Harness::default().await;
    h.state.store.agent_message_add(555, 200, 7, 14).unwrap();
    h.rest.reply("channels/300/messages/555",Ok(json!({"id":"555","content":"El archivo está en /workspace/x.py","author":user(999,"MAT-473")})));
    h.bot
        .dispatch(CREATE, reply(555, "y ahora ejecútalo"))
        .await;
    assert!(h.fake.content()[0]["text"].as_str().unwrap().ends_with("<quoted_message from=\"MAT-473\">\nEl archivo está en /workspace/x.py\n</quoted_message>\nAna: y ahora ejecútalo"));
    for text in [",tag x", "<@999> hola", "<@!999> hola", "mat473, hola"] {
        h.bot.dispatch(CREATE, reply(555, text)).await
    }
    h.bot.dispatch(CREATE, reply(556, "hola")).await;
    assert_eq!(h.fake.requests("/events").len(), 1);
}

#[tokio::test]
async fn test_command_is_registered_and_listed_in_help() {
    let h = Harness::default().await;
    assert_eq!(h.bot.get_command("agente").unwrap().meta.name, "agent");
    assert!(h.bot.slash_json().iter().any(|j| j["name"] == "agent"));
}

fn openai(c: &mut Config) {
    c.agent.provider = "openai".into();
    c.agent.model = "gpt-6.1-sol".into();
    c.agent.session_budget = 0.01;
}

#[tokio::test]
async fn test_the_reply_goes_out_before_the_cost_is_counted() {
    let h = Harness::new(Fake::default(), openai, |_| {}).await;
    h.bot.submit(CREATE, message(",agent algo"));
    h.fake.wait(&h.fake.usage).await;
    assert_eq!(h.rest.take().last().unwrap().body["content"], "Hecho.");
    assert_eq!(h.today().cost, 0.);
    h.bot.submit(CREATE, message(",agent estado"));
    h.wait_for("calculando el coste").await;
    let body = h.rest.take()[0].body.to_string();
    assert!(body.contains("calculando el coste") && body.contains("large"));
    h.fake.release_usage.cancel();
    h.bot.idle().await;
    assert!((h.today().cost - 0.124).abs() < 1e-10);
    let calls = h.rest.take();
    assert_eq!(calls[0].method, Method::Patch);
    assert!(calls[0].body.to_string().contains("tope de $0.01"));
    assert!(h.state.store.agent_session(200, 42).unwrap().is_none());
}

#[tokio::test]
async fn reset_during_settlement_leaves_new_session_untouched() {
    let h = Harness::new(Fake::default(), openai, |_| {}).await;
    h.bot.submit(CREATE, message(",agent algo"));
    h.fake.wait(&h.fake.usage).await;
    h.bot.submit(CREATE, message(",agent reset"));
    h.wait_for("Empezamos de cero").await;
    h.state
        .store
        .agent_session_set(200, 42, "sess_new")
        .unwrap();
    h.fake.release_usage.cancel();
    h.bot.idle().await;
    assert!((h.today().cost - 0.124).abs() < 1e-10);
    let row = h.state.store.agent_session(200, 42).unwrap().unwrap();
    assert_eq!(row.session_id, "sess_new");
    assert_eq!(row.cost, 0.);
}

#[tokio::test]
async fn failed_discord_delivery_still_bills_openai() {
    let h = Harness::new(Fake::default(), openai, |_| {}).await;
    h.rest
        .reply("channels/300/messages", Err(Error::Http(403, 50013)));
    h.fake.release_usage.cancel();
    h.command(",agent algo").await;
    assert_eq!(h.today().runs, 1);
    assert!((h.today().cost - 0.124).abs() < 1e-10);
}

struct Seal;
impl Sealer for Seal {
    fn seal<'a>(
        &'a self,
        _: &'a Context,
        _: Delivery,
        mut out: Out,
        _: &'static str,
        files: bool,
    ) -> BoxFuture<'a, Result<Vec<Out>>> {
        Box::pin(async move {
            assert!(files);
            out.body["content"] = json!("sellado");
            Ok(vec![out])
        })
    }
}
#[tokio::test]
async fn expired_interaction_still_seals_channel_fallback() {
    let h = Harness::new(
        Fake::default(),
        |_| {},
        |b| b.state::<Arc<dyn Sealer>>(Arc::new(Seal)),
    )
    .await;
    h.state.put_lock(200, 42, 1, None, "uwu", false).unwrap();
    h.rest
        .reply("webhooks/999/test?wait=true", Err(Error::Http(404, 10015)));
    h.bot
        .dispatch(
            "INTERACTION_CREATE",
            slash(
                "agent",
                vec![json!({"name":"prompt","type":3,"value":"hola"})],
            ),
        )
        .await;
    let calls = h.rest.take();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(calls[2].path, "channels/300/messages");
    assert!(calls[1..].iter().all(|c| c.data()["content"] == "sellado"));
}

#[tokio::test]
async fn test_work_starts_without_waiting_for_the_typing_indicator() -> anyhow::Result<()> {
    let h = Harness::default().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let client = twilight_http::Client::builder()
        .token("local".into())
        .proxy(addr.to_string(), true)
        .build();
    let mut b = h.state.builder();
    tagbot_agent::install(&mut b, &h.state)?;
    let bot = b.build(Rest::with_client(client))?;
    let fake = h.fake.clone();
    let server = Router::new()
        .route(
            "/api/v10/channels/300/typing",
            axum::routing::post(move || async move {
                fake.started.notified().await;
                fake.resume.cancel();
                axum::http::StatusCode::NO_CONTENT
            }),
        )
        .route(
            "/api/v10/channels/300/messages",
            axum::routing::post(|| async { Json(json!({"id":"1234"})) }),
        );
    let worker = tokio::spawn(async move { axum::serve(listener, server).await });
    timeout(
        Duration::from_secs(2),
        bot.dispatch(CREATE, message(",agent hola")),
    )
    .await?;
    assert!(h.fake.resume.is_cancelled());
    assert!(h.state.store.agent_message(1234)?.is_some());
    worker.abort();
    Ok(())
}

#[tokio::test]
async fn output_file_is_cleaned_and_remembered() {
    let h = Harness::new(
        Fake {
            file: true,
            ..Default::default()
        },
        |_| {},
        |_| {},
    )
    .await;
    let call = h.command(",agent gráfica").await.pop().unwrap();
    assert_eq!(call.files[0].filename, "gráfica_1.png");
    assert_eq!(&*call.files[0].data, b"PNG");
    assert!(h.state.store.agent_message(10001).unwrap().is_some());
}

#[tokio::test]
async fn next_request_waits_for_usage_before_checking_budget() {
    let h = Harness::new(
        Fake::default(),
        |c| {
            openai(c);
            c.agent.daily_budget = 0.01;
        },
        |_| {},
    )
    .await;
    h.bot.submit(CREATE, message(",agent algo"));
    h.fake.wait(&h.fake.usage).await;
    h.bot.submit(
        "INTERACTION_CREATE",
        slash(
            "agent",
            vec![json!({"name":"prompt","type":3,"value":"otra"})],
        ),
    );
    h.wait_for("\"type\":5").await;
    assert_eq!(h.today().runs, 1);
    h.fake.release_usage.cancel();
    h.bot.idle().await;
    assert!(
        h.rest
            .take()
            .iter()
            .any(|c| c.body.to_string().contains("presupuesto del agente"))
    );
    assert_eq!(h.today().runs, 1);
}

#[tokio::test]
async fn unlock_before_usage_does_not_restore_unsealed_content() {
    let h = Harness::new(Fake::default(), openai, |b| {
        b.state::<Arc<dyn Sealer>>(Arc::new(Seal))
    })
    .await;
    h.state.put_lock(200, 42, 1, None, "uwu", false).unwrap();
    h.bot.submit(CREATE, message(",agent algo"));
    h.fake.wait(&h.fake.usage).await;
    assert_eq!(h.rest.take().last().unwrap().body["content"], "sellado");
    h.state.remove_lock(200, 42).unwrap();
    h.fake.release_usage.cancel();
    h.bot.idle().await;
    let patch = h.rest.take().pop().unwrap();
    assert_eq!(patch.method, Method::Patch);
    assert!(
        patch.body["content"]
            .as_str()
            .unwrap()
            .starts_with("sellado\n\n-# 💸")
    );
}

#[tokio::test]
async fn ban_during_download_never_sends_input_and_refunds() {
    #[derive(Default)]
    struct Block(Notify);
    impl TagHttp for Block {
        fn fetch<'a>(
            &'a self,
            _: &'a str,
            _: FetchOptions,
        ) -> BoxFuture<'a, tagbot_core::Result<Download>> {
            self.0.notify_one();
            Box::pin(std::future::pending())
        }
    }
    let stalled = Arc::new(Block::default());
    let h = Harness::new(
        Fake::default(),
        |_| {},
        |b| b.state::<Arc<dyn TagHttp>>(stalled.clone()),
    )
    .await;
    let mut m = message(",agent con foto");
    m["author"] = user(VICTIM, "Luz");
    m["attachments"] = json!([photo()]);
    h.bot.submit(CREATE, m);
    h.fake.wait(&stalled.0).await;
    h.bot
        .submit(CREATE, admin::owner(&format!(",aiban {VICTIM}")));
    timeout(Duration::from_secs(3), h.bot.idle()).await.unwrap();
    assert_eq!(h.state.store.agent_today(200, VICTIM).unwrap().runs, 0);
    assert!(h.fake.requests("/events").is_empty());
}

#[tokio::test]
async fn both_providers_resume_on_disk_without_rebilling() -> anyhow::Result<()> {
    for use_openai in [false, true] {
        let h = Harness::default().await;
        let dir = tempfile::tempdir()?;
        let mut cfg = h.state.config.clone();
        cfg.database_path = dir
            .path()
            .join("sesiones.sqlite3")
            .to_string_lossy()
            .into_owned();
        if use_openai {
            openai(&mut cfg);
            cfg.agent.session_budget = 5.;
            h.fake.release_usage.cancel();
        }
        let mut session = None;
        for turn in 1..=2 {
            let state = App::open(cfg.clone())?;
            let mut b = state.builder();
            tagbot_agent::install(&mut b, &state)?;
            let (bot, _) = b.test()?;
            let m = if turn == 1 {
                message(",agent primera")
            } else {
                reply(10001, "segunda")
            };
            bot.dispatch(CREATE, m).await;
            bot.shutdown().await;
            let row = state.store.agent_session(200, 42)?.unwrap();
            if let Some(sid) = &session {
                assert_eq!(sid, &row.session_id)
            }
            session = Some(row.session_id);
            let today = state.store.agent_today(200, 42)?;
            let expected = if use_openai {
                0.124 * turn as f64
            } else {
                0.12
            };
            assert_eq!(today.runs, turn);
            assert!((today.cost - expected).abs() < 1e-10);
            assert!((row.cost - expected).abs() < 1e-10);
            state.store.close()?;
        }
        assert_eq!(h.fake.sessions.load(Ordering::SeqCst), 1);
    }
    Ok(())
}

#[tokio::test]
async fn broken_event_stream_interrupts_remote_execution_and_refunds() {
    let h = Harness::new(
        Fake {
            stream_error: true,
            ..Default::default()
        },
        |_| {},
        |_| {},
    )
    .await;
    h.command(",agent hola").await;
    let events = h.fake.requests("/events");
    assert_eq!(events[0]["events"][0]["type"], "user.message");
    assert_eq!(events[1]["events"][0]["type"], "user.interrupt");
    assert_eq!(h.today().runs, 0);
}

#[tokio::test]
async fn daily_and_weekly_limits_cover_replies_and_survive_reset() {
    let h = Harness::new(
        Fake::default(),
        |c| c.agent.daily_limit = AgentSettings::default().daily_limit,
        |_| {},
    )
    .await;
    let store = &h.state.store;
    store.set_clock(|| "2026-12-17T10:00:00Z".parse().unwrap());
    let day = store.utc_day();
    for n in 1..=3 {
        store
            .agent_record_on(day - chrono::Days::new(n), 200, 42, 1, 0.)
            .unwrap();
    }
    h.command(",agent tarea").await;
    h.bot.dispatch(CREATE, reply(10001, "otra")).await;
    assert!(
        h.rest
            .take()
            .iter()
            .any(|call| call.body.to_string().contains("medianoche UTC"))
    );
    h.command(",agent reset").await;
    store.set_clock(|| "2026-12-18T00:00:00Z".parse().unwrap());
    h.command(",agent quinta").await;
    store.set_clock(|| "2026-12-20T23:59:59Z".parse().unwrap());
    assert!(
        h.command(",agent estado").await[0]
            .body
            .to_string()
            .contains("5 de 5")
    );
    assert!(
        h.command(",agent sexta").await[0]
            .body
            .to_string()
            .contains("lunes")
    );
    assert_eq!(h.fake.requests("/events").len(), 2);
    store.set_clock(|| "2026-12-21T00:00:00Z".parse().unwrap());
    h.command(",agent lunes").await;
    assert_eq!(h.fake.requests("/events").len(), 3);
}
