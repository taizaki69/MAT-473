//! tagbot/storage.py: pruebas aisladas de adaptación, bot, puntos, IA y memoria.
use std::sync::Arc;
use tagbot_core::{Store, StoreResult, TagError, import_tags};
use tempfile::tempdir;
type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn test_persistent_variables_survive_restart_and_remain_per_tag_and_scope() -> Result {
    let tmp = tempdir()?;
    let path = tmp.path().join("db.sqlite3");
    let db = Store::open(&path)?;
    let t = db.create(1, "one", "", 42, None, false)?;
    let other = db.create(1, "other", "", 42, None, false)?;
    db.variable(&t.id, "server", 1, "set", "score", Some("42"))?;
    assert_eq!(
        db.variable(&t.id, "server", 1, "get", "score", None)?
            .as_deref(),
        Some("42")
    );
    db.close()?;
    let db = Store::open(path)?;
    assert_eq!(
        db.variable(&t.id, "server", 1, "get", "score", None)?
            .as_deref(),
        Some("42")
    );
    assert_eq!(
        db.variable(&other.id, "server", 1, "get", "score", None)?,
        None
    );
    assert_eq!(db.variable(&t.id, "user", 42, "get", "score", None)?, None);
    assert_eq!(
        db.variable(&t.id, "server", 1, "variables", "", None)?
            .as_deref(),
        Some(r#"{"score": "42"}"#)
    );
    db.variable(&t.id, "server", 1, "delete", "score", None)?;
    assert_eq!(db.variable(&t.id, "server", 1, "get", "score", None)?, None);
    Ok(())
}

#[test]
fn test_storage_votes_toggle_switch_and_stay_per_person() -> Result {
    let db = Store::memory()?;
    let id = db.create(1, "a", "x", 10, None, false)?.id;
    assert_eq!(db.vote_summary(&id, 5)?, (0, 0, 0));
    assert_eq!(db.vote(1, &id, 5, 1)?, 1);
    assert_eq!(db.vote(1, &id, 6, 1)?, 1);
    assert_eq!(db.vote(1, &id, 7, -1)?, -1);
    assert_eq!(db.vote_summary(&id, 5)?, (2, 1, 1));
    assert_eq!(db.vote_summary(&id, 7)?, (2, 1, -1));
    assert_eq!(db.vote(1, &id, 5, 1)?, 0);
    assert_eq!(db.vote(1, &id, 7, 1)?, 1);
    assert_eq!(db.vote_summary(&id, 9)?, (2, 0, 0));
    assert!(db.vote(1, &id, 5, 2).is_err());
    Ok(())
}
#[test]
fn test_storage_vote_ranking_orders_filters_and_survives_the_trash() -> Result {
    let db = Store::memory()?;
    for (name, values) in [
        ("top", vec![1, 1, 1]),
        ("mid", vec![1, 1, -1]),
        ("tie", vec![1, -1]),
        ("low", vec![-1, -1]),
        ("nsfw", vec![1]),
    ] {
        let id = db.create(1, name, "x", 10, None, name == "nsfw")?.id;
        for (voter, value) in values.into_iter().enumerate() {
            db.vote(1, &id, voter as u64, value)?;
        }
    }
    let other = db.create(2, "ajeno", "x", 10, None, false)?;
    db.vote(2, &other.id, 0, 1)?;
    let names = |worst, nsfw| {
        db.vote_ranking(1, worst, nsfw)
            .unwrap()
            .into_iter()
            .map(|r| r.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(false, true), ["top", "mid", "nsfw", "tie", "low"]);
    assert_eq!(names(false, false), ["top", "mid", "tie", "low"]);
    assert_eq!(names(true, false), ["low", "tie", "mid", "top"]);
    let best = db.vote_ranking(1, false, false)?;
    assert_eq!(best[0].note, "+3 (3⬆️ 0⬇️)");
    assert_eq!(best[1].note, "+1 (2⬆️ 1⬇️)");
    assert_eq!(best[3].note, "-2 (0⬆️ 2⬇️)");
    db.remove(1, "top", 10, true)?;
    assert!(!names(false, true).iter().any(|s| s == "top"));
    db.undelete(1, "top", 10, true)?;
    let first = &db.vote_ranking(1, false, true)?[0];
    assert_eq!((first.name.as_str(), first.score), ("top", 3));
    Ok(())
}
#[test]
fn test_points_are_stored_capped_and_transferred() -> Result {
    let db = Store::memory()?;
    assert_eq!(db.tegc(1, 2)?.balance, 0);
    for _ in 0..3 {
        db.tegc_message(1, 2, "2026-12-10", 1, 2)?;
    }
    assert_eq!(db.tegc_today(1, 2, "2026-12-10")?, 3);
    assert_eq!(db.tegc(1, 2)?.balance, 2);
    assert_eq!(db.tegc_add(1, 2, 100, "x")?, 102);
    assert!(!db.tegc_spend(1, 2, 500, "caro")?);
    assert!(db.tegc_spend(1, 2, 50, "tienda")?);
    assert!(db.tegc_transfer(1, 2, 3, 40)?);
    assert!(!db.tegc_transfer(1, 2, 3, 40)?);
    assert_eq!(db.tegc(1, 2)?.balance, 12);
    assert_eq!(db.tegc(1, 3)?.balance, 40);
    assert_eq!(db.tegc(2, 3)?.balance, 0);
    assert_eq!(db.tegc_add(1, 3, -1000, "admin")?, 0);
    db.tegc_set(1, 2, &[("title", &"Rey"), ("freezes", &2)])?;
    assert_eq!(db.tegc(1, 2)?.title, "Rey");
    assert!(db.tegc_set(1, 2, &[("balance_hack", &1)]).is_err());
    Ok(())
}
#[test]
fn test_old_lock_tables_get_the_new_columns() -> Result {
    let tmp = tempdir()?;
    let path = tmp.path().join("old.sqlite3");
    rusqlite::Connection::open(&path)?.execute_batch("CREATE TABLE uwu_locks (guild_id TEXT NOT NULL, user_id TEXT NOT NULL, locked_by TEXT NOT NULL, created TEXT NOT NULL, expires TEXT, PRIMARY KEY (guild_id, user_id));
        INSERT INTO uwu_locks VALUES ('1','2','3','2026-12-09T00:00:00+00:00',NULL);")?;
    let db = Store::open(path)?;
    let row = &db.uwu_locks(None)?[0];
    assert_eq!(row.mode, "uwu");
    assert!(!row.bought);
    Ok(())
}
#[test]
fn test_invalid_payments_never_change_balances() -> Result {
    for amount in [0, -10] {
        let db = Store::memory()?;
        db.tegc_add(1, 2, 20, "inicio")?;
        assert!(!db.tegc_spend(1, 2, amount, "tienda")?);
        assert!(!db.tegc_transfer(1, 2, 3, amount)?);
        assert_eq!(db.tegc(1, 2)?.balance, 20);
        assert_eq!(db.tegc(1, 3)?.balance, 0);
    }
    Ok(())
}
#[test]
fn test_bans_are_stored_updated_and_removed() -> Result {
    let db = Store::memory()?;
    assert!(!db.ai_banned(1)?);
    assert!(db.ai_ban(1, 2, "spam")?);
    assert!(db.ai_banned(1)?);
    assert!(!db.ai_ban(1, 2, "otro motivo")?);
    assert_eq!(db.ai_bans()?[0].reason, "otro motivo");
    assert!(db.ai_unban(1)? && !db.ai_unban(1)?);
    assert!(db.ai_bans()?.is_empty());
    Ok(())
}
#[test]
fn test_admins_and_locks_are_stored() -> Result {
    let db = Store::memory()?;
    assert!(db.bot_admin_add(1, 2)? && !db.bot_admin_add(1, 2)?);
    assert!(db.bot_admin(1)? && !db.bot_admin(3)?);
    assert_eq!(db.bot_admins()?[0].user_id, 1);
    assert!(db.bot_admin_remove(1)? && !db.bot_admin_remove(1)?);
    assert!(db.uwu_lock(1, 3, 2, None, "uwu", false)?);
    let expires = Some("2030-01-01T00:00:00+00:00");
    assert!(!db.uwu_lock(1, 3, 2, expires, "uwu", false)?);
    assert_eq!(db.uwu_locks(Some(1))?[0].expires.as_deref(), expires);
    assert!(db.uwu_locks(Some(2))?.is_empty());
    assert!(db.uwu_unlock(1, 3)? && !db.uwu_unlock(1, 3)?);
    Ok(())
}
#[test]
fn test_usage_is_counted_per_day_and_never_goes_negative() -> Result {
    let db = Store::memory()?;
    assert_eq!(db.image_today(1, 5)?, Default::default());
    db.image_record(1, 5, 2, 1, 0.08)?;
    db.image_record(1, 6, 1, 0, 0.04)?;
    db.image_record(2, 5, 9, 0, 0.)?;
    let t = db.image_today(1, 5)?;
    assert_eq!((t.images, t.describes, t.guild_images), (2, 1, 3));
    assert!((t.guild_cost - 0.12).abs() < 1e-10);
    db.image_record(1, 5, -5, -5, -1.)?;
    assert_eq!(db.image_today(1, 5)?.images, 0);
    assert_eq!(db.image_today(1, 5)?.cost, 0.);
    Ok(())
}
#[test]
fn test_settings_and_store_helpers() -> Result {
    let db = Store::memory()?;
    assert_eq!(db.setting(1, "chat", "on")?, "on");
    db.set_setting(1, "chat", "off")?;
    db.set_setting(1, "chat", "on")?;
    assert_eq!(db.setting(1, "chat", "")?, "on");
    assert_eq!(db.setting(2, "chat", "?")?, "?");
    db.create(1, "Perro", "Guau", 10, None, false)?;
    assert_eq!(db.search_tags(1, "gua", false, 10)?[0].name, "Perro");
    assert!(db.search_tags(2, "gua", false, 10)?.is_empty());
    assert_eq!(db.chat_summary(1, 7)?.requests, 0);
    Ok(())
}
#[test]
fn test_memory_storage_keeps_recent_exchanges_and_facts() -> Result {
    let db = Store::memory()?;
    for i in 0..25 {
        db.memory_add(
            1,
            10,
            &format!("pregunta {i}"),
            &format!("respuesta {i}"),
            20,
        )?;
    }
    db.memory_add(1, 11, "otra persona", "x", 20)?;
    db.memory_add(2, 10, "otro servidor", "x", 20)?;
    assert_eq!(
        db.memory_recent(1, 10, 3)?
            .iter()
            .map(|e| &e.question)
            .collect::<Vec<_>>(),
        ["pregunta 22", "pregunta 23", "pregunta 24"]
    );
    assert_eq!(db.memory_recent(1, 10, 100)?.len(), 20);
    assert_eq!(db.memory_recent(1, 11, 10)?[0].question, "otra persona");
    db.db().lock().prepare_cached("UPDATE chat_memory SET created='2020-01-01T00:00:00+00:00' WHERE question='pregunta 24'")?.execute([])?;
    db.memory_add(1, 10, "nueva", "y", 20)?;
    assert!(
        !db.memory_recent(1, 10, 100)?
            .iter()
            .any(|e| e.question == "pregunta 24")
    );
    assert!(db.fact_add(1, 10, "Se llama Ana", 25)?);
    assert!(!db.fact_add(1, 10, "se llama ana", 25)?);
    for i in 0..30 {
        db.fact_add(1, 10, &format!("dato {i}"), 25)?;
    }
    let kept = db.facts(1, 10)?;
    assert_eq!(kept.len(), 25);
    assert_eq!(kept[24], "dato 29");
    assert!(!kept.contains(&"Se llama Ana".into()));
    assert!(db.facts(1, 11)?.is_empty());
    assert!(db.fact_remove(1, 10, "dato 29")? && !db.fact_remove(1, 11, "dato 28")?);
    assert_eq!(db.memory_clear(1, 10)?, (19, 24));
    assert!(db.memory_recent(1, 10, 10)?.is_empty() && db.facts(1, 10)?.is_empty());
    assert_eq!(db.memory_recent(1, 11, 10)?.len(), 1);
    Ok(())
}
#[test]
fn test_chat_messages_are_remembered_for_days_and_cost_is_summed() -> Result {
    let db = Store::memory()?;
    db.chat_message_add(111, "respuesta completa", 14)?;
    assert_eq!(db.chat_message(111)?.as_deref(), Some("respuesta completa"));
    assert_eq!(db.chat_message(222)?, None);
    db.chat_message_add(111, "reeditada", 14)?;
    assert_eq!(db.chat_message(111)?.as_deref(), Some("reeditada"));
    db.db()
        .lock()
        .prepare_cached("UPDATE chat_messages SET created='2020-01-01T00:00:00+00:00'")?
        .execute([])?;
    db.chat_message_add(333, "nueva", 14)?;
    assert_eq!(db.chat_message(111)?, None);
    assert_eq!(db.chat_message(333)?.as_deref(), Some("nueva"));
    for (g, u, cost) in [(1, 10, 0.25), (1, 11, 0.5), (2, 10, 9.)] {
        db.chat_record(g, u, 0, 0, cost, 1)?;
    }
    assert_eq!(db.chat_cost_today(1)?, 0.75);
    assert_eq!(db.chat_cost_today(3)?, 0.);
    Ok(())
}
#[test]
fn test_old_survives_edit_and_rename() -> Result {
    let db = Store::memory()?;
    import_tags(&db, br#"{"a":"contenido"}"#, 1, 42, false)?;
    db.edit(1, "a", "nuevo", 42, false)?;
    db.rename(1, "a", "b", 42, false)?;
    let t = db.get(1, "b")?;
    assert!(t.imported);
    assert_eq!(t.content, "nuevo");
    Ok(())
}
#[test]
fn test_failed_purchase_rolls_back_debit() -> Result {
    let db = Store::memory()?;
    db.tegc_add(1, 2, 2000, "inicio")?;
    let result: StoreResult<()> = db.transaction(|tx| {
        tx.tegc_spend(1, 2, 500, "tienda")?;
        tx.uwu_lock(1, 3, 2, None, "mock", true)?;
        Err(TagError::new("error").into())
    });
    assert!(result.is_err());
    assert_eq!(db.tegc(1, 2)?.balance, 2000);
    assert!(db.uwu_locks(None)?.is_empty());
    assert_eq!(
        db.db()
            .lock()
            .prepare_cached("SELECT COUNT(*) FROM tegc_log")?
            .query_row([], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}
#[test]
fn test_failed_goal_award_does_not_consume_the_goal() -> Result {
    let db = Store::memory()?;
    let result: StoreResult<()> = db.transaction(|tx| {
        tx.tegc_message(1, 2, "2026-01-02", 1, 10)?;
        Err(TagError::new("error").into())
    });
    assert!(result.is_err());
    assert_eq!(db.tegc_today(1, 2, "2026-01-02")?, 0);
    assert_eq!(db.tegc_message(1, 2, "2026-01-02", 1, 10)?, (1, 1));
    Ok(())
}
#[test]
fn test_rename_conflict_rolls_back_content_and_history() -> Result {
    let db = Store::memory()?;
    db.create(1, "a", "texto", 2, None, false)?;
    db.create(1, "b", "texto", 2, None, false)?;
    assert!(
        db.transaction(|tx| {
            tx.edit(1, "a", "nuevo", 2, false)?;
            tx.rename(1, "a", "b", 2, false)
        })
        .is_err()
    );
    assert_eq!(db.get(1, "a")?.content, "texto");
    assert!(db.history(1, "a")?.is_empty());
    Ok(())
}
#[test]
fn clones_share_guard_clock_and_close() -> Result {
    let db = Store::memory()?;
    let other = db.clone();
    db.set_write_guard(Some(Arc::new(|_, _| Err(TagError::new("prohibido")))));
    assert!(other.create(1, "a", "", 2, None, false).is_err());
    other.set_write_guard(None);
    db.set_clock(|| "2026-01-02T03:04:05.000000001Z".parse().unwrap());
    assert_eq!(
        other.create(1, "a", "", 2, None, false)?.created,
        "2026-01-02T03:04:05+00:00"
    );
    db.close()?;
    assert!(other.all(1).is_err());
    Ok(())
}
#[test]
fn unicode_limits_and_pragmas() -> Result {
    let tmp = tempdir()?;
    let db = Store::open(tmp.path().join("test.sqlite3"))?;
    for (sql, expected) in [
        ("PRAGMA foreign_keys", 1),
        ("PRAGMA synchronous", 1),
        ("PRAGMA cache_size", -65536),
    ] {
        assert_eq!(
            db.db()
                .lock()
                .prepare_cached(sql)?
                .query_row([], |r| r.get::<_, i64>(0))?,
            expected
        );
    }
    assert_eq!(
        db.db()
            .lock()
            .prepare_cached("PRAGMA journal_mode")?
            .query_row([], |r| r.get::<_, String>(0))?,
        "wal"
    );
    let tag = db.create(1, &"🦊".repeat(64), &"🦊".repeat(100_000), 2, None, false)?;
    let err = db.append(1, &tag.name, "x", 2, false).unwrap_err();
    assert_eq!(
        err.to_string(),
        "El contenido debe ser texto de hasta 100,000 caracteres."
    );
    db.variable(
        &tag.id,
        "global",
        0,
        "set",
        &"🙂".repeat(128),
        Some(&"🙂".repeat(16_384)),
    )?;
    assert!(
        db.variable(&tag.id, "global", 0, "set", "a", Some(&"🙂".repeat(16_385)))
            .is_err()
    );
    Ok(())
}

#[test]
fn concurrent_clones_serialize_updates() -> Result {
    let db = Store::memory()?;
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let local = db.clone();
            std::thread::spawn(move || -> StoreResult<()> {
                for _ in 0..60 {
                    local.tegc_message(1, u64::MAX, "2026-12-10", 2, 100)?;
                }
                Ok(())
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap()?;
    }
    assert_eq!(db.tegc_today(1, u64::MAX, "2026-12-10")?, 240);
    assert_eq!(db.tegc(1, u64::MAX)?.balance, 200);
    Ok(())
}

#[test]
fn agent_refund_on_reserved_day_preserves_next_day_usage() -> Result {
    let db = Store::memory()?;
    db.set_clock(|| "2026-01-02T23:59:59Z".parse().unwrap());
    let day = db.utc_day();
    db.agent_record_on(day, 1, 42, 1, 0.)?;
    db.set_clock(|| "2026-01-03T00:00:01Z".parse().unwrap());
    db.agent_record(1, 42, 1, 0.25)?;
    db.agent_record_on(day, 1, 42, -1, 0.)?;
    assert_eq!(db.agent_usage_on(day, 1, 42)?.guild_runs, 0);
    let today = db.agent_today(1, 42)?;
    assert_eq!((today.runs, today.cost), (1, 0.25));
    Ok(())
}

#[test]
fn agent_week_starts_monday_and_counts_only_the_requested_member() -> Result {
    let db = Store::memory()?;
    let monday = chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    db.agent_record_on(monday.pred_opt().unwrap(), 1, 42, 4, 0.)?;
    db.agent_record_on(monday, 1, 42, 1, 0.)?;
    db.agent_record_on(monday, 2, 42, 3, 0.)?;
    db.agent_record_on(monday, 1, 43, 3, 0.)?;
    let sunday = monday + chrono::Days::new(6);
    db.agent_record_on(sunday, 1, 42, 1, 0.)?;
    assert_eq!(db.agent_week_runs(monday, 1, 42)?, 1);
    assert_eq!(db.agent_week_runs(sunday, 1, 42)?, 2);
    assert_eq!(db.agent_week_runs(sunday.succ_opt().unwrap(), 1, 42)?, 0);
    Ok(())
}
