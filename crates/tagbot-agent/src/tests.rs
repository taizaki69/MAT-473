//! tagbot/agent.py: presentación y reloj de progreso frente a la referencia.
use super::*;
use tagbot_agentapi::{AgentResult, AgentSettings};
use tagbot_discord::{Value, testkit::*};
use tokio::time::{advance, sleep};

#[tokio::test(start_paused = true)]
async fn golden() -> anyhow::Result<()> {
    let data: Value = serde_json::from_str(include_str!("../tests/golden/agent.json"))?;
    let (bot, _) = Builder::default().test()?;
    let ctx = bot.context("MESSAGE_CREATE", message(""));
    for case in data["progress"].as_array().unwrap() {
        let p = Progress::new();
        advance(Duration::from_secs(case[0].as_u64().unwrap())).await;
        for step in case[2].as_array().unwrap() {
            p.step(step.as_str().unwrap().into())
        }
        assert_eq!(p.render(case[1].as_str().unwrap()), case[3]);
        assert_eq!(p.current(), case[4]);
    }
    for case in data["quote"].as_array().unwrap() {
        let files = case[2]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| json!({"filename":f}))
            .collect::<Vec<_>>();
        let parent = json!({"content":case[0],"author":{"username":case[1]},"attachments":files});
        assert_eq!(content::quote(&ctx, &parent), case[3]);
    }
    let s = AgentSettings {
        timeout: 200,
        session_budget: 1.235,
        ..Default::default()
    };
    for case in data["deliver"].as_array().unwrap() {
        let result = AgentResult {
            stop: case[0].as_str().unwrap().into(),
            text: case[1].as_str().unwrap().into(),
            skipped_files: serde_json::from_value(case[2].clone())?,
            ..Default::default()
        };
        assert_eq!(json!(delivery::chunks(&s, &result)), case[3]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn test_progress_message_appears_updates_and_is_deleted() -> Result {
    let (bot, rest) = Builder::default().test()?;
    let ctx = bot.context("MESSAGE_CREATE", message(",agent hola"));
    let p = Progress::new();
    p.phase(300, "Ejecutando la tarea");
    p.step("🔎 Buscando «btc»".into());
    p.track(&ctx, async {
        sleep(Duration::from_secs(7)).await;
        assert!(rest.calls().is_empty());
        sleep(Duration::from_secs(2)).await;
        let calls = rest.take();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].body["content"],
            "⏳ **Ejecutando la tarea · 8 s · avisos: 1 · último hace 8 s**\n-# 🔎 Buscando «btc»\n-# `,agent stop` lo para."
        );
        p.step("💻 `python a.py`".into());
        sleep(Duration::from_secs(2)).await;
        Ok(())
    })
    .await?;
    let calls = rest.take();
    assert_eq!(calls.len(), 2);
    assert!(
        calls[0].body["content"]
            .as_str()
            .unwrap()
            .contains("python a.py")
    );
    assert_eq!(calls[0].method, tagbot_discord::Method::Patch);
    assert_eq!(calls[1].method, tagbot_discord::Method::Delete);
    assert_eq!(calls[1].path, "channels/300/messages/10001");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn missing_progress_message_stops_edits_but_finishes_work() -> Result {
    for status in [403, 404] {
        let (bot, rest) = Builder::default().test()?;
        let ctx = bot.context("MESSAGE_CREATE", message(",agent hola"));
        rest.reply("channels/300/messages/10001", Err(Error::Http(status, 0)));
        let result = Progress::new()
            .track(&ctx, async {
                sleep(Duration::from_secs(40)).await;
                Ok(42)
            })
            .await?;
        assert_eq!(result, 42);
        assert_eq!(rest.calls().len(), 2);
    }
    Ok(())
}

#[tokio::test]
async fn waiting_agent_rechecks_guild_spend_before_network() -> anyhow::Result<()> {
    let mut cfg = tagbot_app::Config::default();
    cfg.agent.api_key = "local".into();
    cfg.agent.base_url = "http://127.0.0.1:1".into();
    cfg.agent.daily_budget = 0.1;
    let app = App::memory(cfg)?;
    let mut b = app.builder();
    install(&mut b, &app)?;
    let (bot, rest) = b.test()?;
    let agent = bot.state::<Arc<Agent>>()?;
    let held = agent.slots.acquire_many(6).await?;
    bot.submit("MESSAGE_CREATE", message(",agent hola"));
    timeout(Duration::from_secs(2), async {
        while app.store.agent_today(200, 42).unwrap().runs == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    app.store.agent_record(200, 43, 1, 0.1)?;
    drop(held);
    bot.idle().await;
    assert_eq!(app.store.agent_today(200, 42)?.runs, 0);
    assert!(
        rest.calls()
            .iter()
            .any(|c| c.body.to_string().contains("presupuesto del agente"))
    );
    Ok(())
}

#[tokio::test]
async fn failed_agent_run_crossing_midnight_refunds_the_original_day() -> anyhow::Result<()> {
    let app = App::memory(Default::default())?;
    let mut b = app.builder();
    install(&mut b, &app)?;
    let (bot, _) = b.test()?;
    let agent = bot.state::<Arc<Agent>>()?;
    app.store
        .set_clock(|| "2026-10-01T23:59:59Z".parse().unwrap());
    let (reservation, _) = agent.reserve((200, 42))?;
    app.store
        .set_clock(|| "2026-10-02T00:00:01Z".parse().unwrap());
    drop(reservation);
    assert_eq!(app.store.agent_today(200, 42)?.runs, 0);
    app.store
        .set_clock(|| "2026-10-01T23:59:59Z".parse().unwrap());
    assert_eq!(app.store.agent_today(200, 42)?.runs, 0);
    Ok(())
}

#[tokio::test]
async fn stop_while_waiting_refunds_without_starting_a_session() -> anyhow::Result<()> {
    let mut cfg = tagbot_app::Config::default();
    cfg.agent.api_key = "local".into();
    cfg.agent.base_url = "http://127.0.0.1:1".into();
    let app = App::memory(cfg)?;
    let mut b = app.builder();
    install(&mut b, &app)?;
    let (bot, rest) = b.test()?;
    let agent = bot.state::<Arc<Agent>>()?;
    let _held = agent.slots.acquire_many(6).await?;
    bot.submit("MESSAGE_CREATE", message(",agent hola"));
    timeout(Duration::from_secs(2), async {
        while app.store.agent_today(200, 42).unwrap().runs == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    bot.submit("MESSAGE_CREATE", message(",agent stop"));
    timeout(Duration::from_secs(2), bot.idle()).await?;
    assert_eq!(app.store.agent_today(200, 42)?.runs, 0);
    assert!(
        rest.calls()
            .iter()
            .any(|c| c.body.to_string().contains("Parando"))
    );
    Ok(())
}
