//! Casos de test_config.py, test_ai_guilds.py, test_aiadmin.py, test_bot.py y test_uwulock.py.
use futures::future::BoxFuture;
use std::sync::Arc;
use tagbot_app::{ports::Sealer, *};
use tagbot_core::{Store, TagError, config::Env};
use tagbot_discord::{Command, Context, Delivery, Out, Result, Value, json, testkit::*};
use tempfile::tempdir;

#[test]
fn test_defaults_come_from_the_dataclasses() {
    let c = load_config(&Env::new()).unwrap();
    assert_eq!((&*c.prefix, c.backup_keep, c.guild_id), (",", 7, None));
    assert_eq!(c.chat.model, "gpt-6.1-sol");
    assert!(!c.chat.enabled());
    assert_eq!(
        (&*c.chat.reasoning, &*c.chat.reasoning_hard),
        ("low", "medium")
    );
    assert!(c.chat.channel_context == 25 && c.chat.web_search && c.chat.code);
    assert_eq!(c.guess_user_id, Some(100000000000000001));
    assert_eq!(c.guess_name, "Kert");
}
#[test]
fn test_values_are_read_and_cleaned() {
    let c = load_config(&Env::from_pairs([
        ("COMMAND_PREFIX", "!"),
        ("DISCORD_GUILD_ID", "123"),
        ("BACKUP_KEEP", "0"),
        ("OPENAI_API_KEY", " sk-x "),
        ("CHAT_MODEL", "gpt-6.1-terra"),
        ("CHAT_REASONING", "MEDIUM"),
        ("CHAT_WEB_SEARCH", "off"),
        ("CHAT_LORE", "none"),
        ("CHAT_DAILY_BUDGET", "2.5"),
        ("GUESS_USER_ID", "off"),
        ("IMAGE_USER_LIMIT", "5"),
        ("CHAT_BOT_NAME", "Gato"),
        ("AI_GUILD_IDS", "6"),
    ]))
    .unwrap();
    assert_eq!((&*c.prefix, c.guild_id, c.backup_keep), ("!", Some(123), 0));
    assert!(c.chat.enabled() && c.chat.api_key == "sk-x");
    assert!(c.chat.model == "gpt-6.1-terra" && c.chat.reasoning == "medium");
    assert!(!c.chat.web_search && c.chat.lore.is_empty() && c.chat.daily_budget == 2.5);
    assert!(c.guess_user_id.is_none() && c.images.user_daily_limit == 5);
    assert_eq!(c.agent.bot_name, "Gato");
    assert_eq!(c.web.guild_id, c.guild_id);
}
#[test]
fn economy_is_off_by_default_and_read_per_server() {
    let c = load_config(&Env::new()).unwrap();
    assert_eq!(c.economy, Economy::default());
    assert_eq!(c.economy.currency(1).name, "TEGCpoints");
    let c = load_config(&Env::from_pairs([
        ("POINTS_CURRENCIES", "200:ELIZApoints:oksi; 201:Gatos:gato"),
        ("STARBOARD_BOT_IDS", "777"),
        ("STARBOARD_CHANNEL_IDS", "900,901"),
        ("POT_GUILD_ID", "201"),
        ("POT_CHANNEL_ID", "902"),
        ("TOKEN_GUILD_IDS", "201"),
        ("TOKEN_EVENT_GUILD_ID", "200"),
        ("TOKEN_EVENT_CHANNEL_ID", "903"),
        ("TOKEN_EVENT_START", "2026-12-17T12:00:00-05:00"),
        ("TOKEN_EVENT_END", "2026-12-31T23:59:59-05:00"),
    ]))
    .unwrap();
    let e = &c.economy;
    assert_eq!(
        (&*e.currency(200).name, &*e.currency(200).emoji),
        ("ELIZApoints", "oksi")
    );
    assert_eq!(e.currency(202), Currency::default());
    assert!(e.starboard_bots.contains(&777) && e.starboard_channels.len() == 2);
    assert!(e.pot_guild(201) && !e.pot_guild(200));
    assert!(e.tokens_in(201) && !e.tokens_in(200));
    let ev = e.event_in(200).unwrap();
    assert_eq!(ev.end.to_rfc3339(), "2027-01-01T04:59:59+00:00");
    for (key, value) in [
        ("POINTS_CURRENCIES", "200:ELIZA points:oksi"),
        ("POINTS_CURRENCIES", "200:ELIZApoints"),
        ("POT_GUILD_ID", "201"),
        ("TOKEN_EVENT_GUILD_ID", "200"),
    ] {
        assert!(
            load_config(&Env::from_pairs([(key, value)])).is_err(),
            "{key}={value}"
        );
    }
    let backwards = load_config(&Env::from_pairs([
        ("TOKEN_EVENT_GUILD_ID", "200"),
        ("TOKEN_EVENT_CHANNEL_ID", "903"),
        ("TOKEN_EVENT_START", "2026-12-31T00:00:00Z"),
        ("TOKEN_EVENT_END", "2026-12-17T00:00:00Z"),
    ]));
    assert!(backwards.err().unwrap().0.contains("antes"));
}
fn bad(key: &str, value: &str) {
    assert!(
        load_config(&Env::from_pairs([(key, value)]))
            .err()
            .unwrap()
            .0
            .contains(key)
    )
}
#[test]
fn test_bad_values_explain_which_variable_is_wrong() {
    for (key, v) in [
        ("COMMAND_PREFIX", ""),
        ("DISCORD_GUILD_ID", "abc"),
        ("BACKUP_KEEP", "999"),
        ("CHAT_DAILY_LIMIT", "-1"),
        ("CHAT_DAILY_BUDGET", "lots"),
        ("CHAT_CHANNEL_CONTEXT", "500"),
        ("CHAT_CHANNEL_CHARS", "10"),
        ("CHAT_REASONING", "turbo"),
        ("GUESS_USER_ID", "kert"),
    ] {
        bad(key, v)
    }
}
#[test]
fn test_invalid_discord_ids_raise_named_config_errors() {
    for key in [
        "WEB_GUILD_ID",
        "AI_ADMIN_IDS",
        "DISCORD_GUILD_ID",
        "AI_GUILD_IDS",
    ] {
        for v in ["0", "²", "18446744073709551616"] {
            bad(key, v)
        }
    }
}
#[test]
fn test_id_lists_accept_whitespace_and_deduplicate() {
    let c = load_config(&Env::from_pairs([
        ("AI_ADMIN_IDS", "11;22, 11\t33\n44"),
        ("AI_GUILD_IDS", "11; 11"),
    ]))
    .unwrap();
    assert_eq!(c.ai_admins, [11, 22, 33, 44].into());
    assert_eq!(c.web.guild_id, Some(11))
}
#[test]
fn config_reference() {
    let data: Value = serde_json::from_str(include_str!("../golden/reference.json")).unwrap();
    for row in data["config"].as_array().unwrap() {
        let result = load_config(&Env::from_pairs([(
            row[0].as_str().unwrap(),
            row[1].as_str().unwrap(),
        )]));
        let actual = match result {
            Err(e) => json!(e.0),
            Ok(c) => json!([
                c.prefix,
                c.guess_user_id,
                c.ai_guilds,
                c.backup_keep,
                c.web.guild_id,
                c.web.url,
                c.chat.provider,
                c.agent.model,
                c.images.quality
            ]),
        };
        assert_eq!(actual, row[2], "{row}")
    }
}
#[test]
fn test_ai_only_works_in_the_allowed_server() -> anyhow::Result<()> {
    let state = App::memory(load_config(&Env::from_pairs([
        ("AI_GUILD_IDS", "123"),
        ("AI_ADMIN_IDS", "88"),
        ("OPENAI_API_KEY", "fixture"),
        ("IMAGE_USER_LIMIT", "1"),
    ]))?)?;
    assert!(state.ai_allowed(123) && !state.ai_allowed(200) && !state.ai_allowed(None));
    assert!(!state.images_enabled_in(200)? && state.images_enabled_in(123)?);
    assert!(state.reserve_images(200, 42, 1, 0).is_err());
    state.check_images_ready(123, 42)?;
    assert!(!state.ai_banned(None)? && !state.is_bot_admin(None)?);
    state.store.bot_admin_add(77, 88)?;
    assert!(state.is_bot_admin(77)? && state.is_bot_admin(88)?);
    state.store.ai_ban(42, 88, "prueba")?;
    assert!(
        state.ai_banned(42)?
            && state.check_images_ready(123, 42).is_err()
            && state.reserve_images(123, 42, 1, 0).is_err()
    );
    state.store.ai_unban(42)?;
    let reserve = state.reserve_images(123, 42, 1, 0)?;
    assert!(state.reserve_images(123, 42, 1, 0).is_err());
    drop(reserve);
    state.reserve_images(123, 42, 1, 0)?.charge(0.2)?;
    assert_eq!(state.store.image_today(123, 42)?.cost, 0.2);
    state.store.set_setting(123, "images", "off")?;
    assert!(state.check_images_ready(123, 42).is_err());
    Ok(())
}
#[test]
fn test_everything_is_allowed_without_a_list() -> anyhow::Result<()> {
    let state = App::memory(Config::default())?;
    assert!(state.ai_allowed(200) && state.ai_allowed(None));
    assert!(
        state.name_pattern.is_match(" mat 473, hola") && state.name_pattern.is_match("MAT473!")
    );
    assert!(!state.name_pattern.is_match("MAT4730"));
    state
        .store
        .set_setting(200, "chat_channels", "9, basura, 10")?;
    assert!(state.channel_allowed(200, 1, Some(10))? && !state.channel_allowed(200, 1, None)?);
    state.store.set_setting(200, "chat", "off")?;
    assert!(!state.guild_enabled(200)?);
    for (s, n) in [
        ("501", 10),
        ("0001", 10),
        ("0", 10),
        ("001", 1),
        ("500", 500),
    ] {
        state.store.set_setting(200, "streak_goal", s)?;
        assert_eq!(state.goal(200)?, n)
    }
    Ok(())
}
#[test]
fn test_locks_expire_and_survive_a_restart() -> anyhow::Result<()> {
    let store = Store::memory()?;
    store.uwu_lock(200, 42, 1, Some("2000-01-01T00:00:00+00:00"), "uwu", false)?;
    store.uwu_lock(200, 556, 1, None, "mock", true)?;
    let state = App::with_store(Config::default(), store.clone())?;
    assert_eq!(state.lock(200, 42)?, None);
    assert_eq!(store.uwu_locks(None)?.len(), 1);
    assert_eq!(state.uwu_mode(200, 556), Some("mock"));
    assert_eq!(state.uwu_mode(None, 556), None);
    let old = state.lock(200, 556)?.unwrap();
    assert!(old.bought);
    assert_eq!(
        store
            .create(200, "x", "hola", 556, None, false)
            .unwrap_err()
            .to_string(),
        LOCKED
    );
    assert!(
        store
            .transaction(|tx| tx.create(200, "x", "hola", 556, None, false))
            .is_err()
    );
    let new = state.put_lock(200, 556, 1, Some(35.), "uwu", false)?;
    assert_eq!(new.since, old.since);
    assert!(new.expires.is_some());
    assert_eq!(state.locks.keys(), [(200, 556)]);
    assert!(state.remove_lock(200, 556)?);
    store.create(200, "x", "hola", 556, None, false)?;
    Ok(())
}
#[test]
fn lock_and_payment_commit_or_roll_back_together() -> anyhow::Result<()> {
    let app = App::memory(Config::default())?;
    app.put_lock(1, 2, 3, None, "mock", true)?;
    let bad = app.lock_transaction::<()>(1, 2, |tx, _| {
        tx.set_setting(1, "payment", "charged")?;
        Err(TagError::new("fallo").into())
    });
    assert!(bad.is_err());
    assert!(app.lock(1, 2)?.is_some());
    assert_eq!(app.store.setting(1, "payment", "none")?, "none");
    app.lock_transaction(1, 2, |tx, old| {
        assert!(old.unwrap().bought);
        tx.set_setting(1, "payment", "charged")?;
        Ok(((), LockChange::Remove))
    })?;
    assert_eq!(app.store.setting(1, "payment", "none")?, "charged");
    assert!(app.locks.is_empty() && app.store.uwu_locks(None)?.is_empty());
    Ok(())
}
struct Seal;
impl Sealer for Seal {
    fn seal<'a>(
        &'a self,
        _: &'a Context,
        _: Delivery,
        mut out: Out,
        mode: &'static str,
        files: bool,
    ) -> BoxFuture<'a, Result<Vec<Out>>> {
        Box::pin(async move {
            out.body["content"] = json!(format!("{mode}/{files}"));
            Ok(vec![out])
        })
    }
}
#[tokio::test]
async fn send_hook_and_write_check_precede_argument_parsing() -> anyhow::Result<()> {
    let state = App::memory(Config::default())?;
    state.put_lock(200, 42, 1, None, "mock", false)?;
    let (missing, r) = state.builder().test()?;
    assert!(
        missing
            .context("MESSAGE_CREATE", message(""))
            .send("privado")
            .await
            .is_err()
    );
    assert!(r.take().is_empty());
    missing.shutdown().await;
    let mut b = state.builder();
    b.state::<Arc<dyn Sealer>>(Arc::new(Seal));
    for name in ["tag", "tag create", "help"] {
        b.command(Command::port(name, |c| async move {
            c.send("texto").await?;
            Ok(())
        })?);
    }
    let (bot, r) = b.test()?;
    bot.dispatch("MESSAGE_CREATE", message(",t add")).await;
    let calls = r.take();
    assert_eq!(calls[0].data()["embeds"][0]["description"], LOCKED);
    assert_eq!(calls[0].data()["content"], "mock/true");
    bot.dispatch("MESSAGE_CREATE", message(",help")).await;
    assert_eq!(r.take()[0].data()["content"], "mock/false");
    state.remove_lock(200, 42)?;
    bot.dispatch("MESSAGE_CREATE", message(",t add")).await;
    assert!(
        r.take()[0].data()["embeds"][0]["description"]
            .as_str()
            .unwrap()
            .contains("Uso:")
    );
    bot.shutdown().await;
    Ok(())
}
#[test]
fn test_backup_loop_makes_one_daily_copy() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let app = App::open(Config {
        database_path: dir.path().join("tags.sqlite3").display().to_string(),
        ..Default::default()
    })?;
    let first = app.backup_if_due()?.unwrap();
    assert!(app.backup_if_due()?.is_none());
    std::fs::File::open(first)?.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
    assert!(app.backup_if_due()?.is_some());
    Ok(())
}
#[tokio::test(start_paused = true)]
async fn test_backup_loop_survives_sqlite_errors() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let app = App::open(Config {
        database_path: dir.path().join("tags.sqlite3").display().to_string(),
        ..Default::default()
    })?;
    app.store.close()?;
    assert!(app.backup_if_due().is_err());
    let stop = tagbot_discord::CancellationToken::new();
    let task = tokio::spawn(app.backup_loop(stop.clone()));
    tokio::time::advance(std::time::Duration::from_secs(3601)).await;
    assert!(!task.is_finished());
    stop.cancel();
    task.await?;
    Ok(())
}

#[test]
fn concurrent_reservations_cannot_exceed_guild_quota() -> anyhow::Result<()> {
    let state = App::memory(load_config(&Env::from_pairs([("IMAGE_GUILD_LIMIT", "1")]))?)?;
    let gate = Arc::new(std::sync::Barrier::new(4));
    let workers = (1..=4)
        .map(|user| {
            let gate = gate.clone();
            let state = state.clone();
            std::thread::spawn(move || {
                gate.wait();
                state.reserve_images(200, user, 1, 0)
            })
        })
        .collect::<Vec<_>>();
    let reservations = workers
        .into_iter()
        .filter_map(|worker| worker.join().unwrap().ok())
        .collect::<Vec<_>>();
    assert_eq!(reservations.len(), 1);
    drop(reservations);
    assert_eq!(state.store.image_today(200, 1)?.guild_images, 0);
    Ok(())
}

#[test]
fn refund_and_cost_stay_on_the_reserved_utc_day() -> anyhow::Result<()> {
    let app = App::memory(Config::default())?;
    let before = "2026-01-31T23:59:59.999999Z".parse::<chrono::DateTime<chrono::Utc>>()?;
    app.store.set_clock(move || before);
    let canceled = app.reserve_images(200, 42, 1, 1)?;
    let finished = app.reserve_images(200, 42, 1, 0)?;
    app.store
        .set_clock(move || before + chrono::TimeDelta::microseconds(1));
    drop(canceled);
    finished.charge(0.063)?;
    let today = app.store.image_today(200, 42)?;
    assert_eq!((today.images, today.describes, today.cost), (0, 0, 0.));
    let yesterday = app.store.image_usage_on(before.date_naive(), 200, 42)?;
    assert_eq!(
        (yesterday.images, yesterday.describes, yesterday.cost),
        (1, 0, 0.063)
    );
    Ok(())
}

#[test]
fn unknown_quality_is_rejected_before_contacting_images() {
    let mut cfg = Config::default();
    cfg.images.quality = "ultra".into();
    let error = App::memory(cfg).err().unwrap().to_string();
    assert_eq!(error, "IMAGE_QUALITY debe ser low, medium, high.");
    assert_eq!(
        load_config(&Env::from_pairs([("IMAGE_QUALITY", "ultra")]))
            .err()
            .unwrap()
            .0,
        error
    );
}
