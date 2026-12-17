//! Pruebas de rachas y pagos de test_points.py.
use super::*;
use crate::tests::{Fixture, G, OWNER, U, V, golden};
use std::time::Duration;
use tagbot_app::Config;
use tagbot_discord::testkit::{message, user};
use tokio::time::advance as wait;

fn now() -> DateTime<Utc> {
    "2026-12-10T20:00:00Z".parse().unwrap()
}

#[test]
fn test_streak_rules() -> anyhow::Result<()> {
    let data = golden();
    for case in data["streak"].as_array().unwrap() {
        let p = Tegc {
            streak: case[0].as_i64().unwrap(),
            last_day: case[1].as_str().map(str::to_owned),
            freezes: case[2].as_i64().unwrap(),
            ..Default::default()
        };
        assert_eq!(json!(advance(&p, now().date_naive())?), case[3]);
        assert_eq!(live_streak(&p, now().date_naive())?, case[4]);
    }
    for case in data["bar"].as_array().unwrap() {
        assert_eq!(
            bar(case[0].as_i64().unwrap(), case[1].as_i64().unwrap()),
            case[2]
        );
    }
    for case in data["points"].as_array().unwrap() {
        assert_eq!(points(case[0].as_i64().unwrap()), case[1]);
    }
    assert_eq!((goal_reward(1), goal_reward(100)), (25, 120));
    Ok(())
}
#[test]
fn test_reject_invalid_amounts() {
    for c in golden()["amount"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x[1].is_null())
    {
        assert_eq!(amount(c[0].as_str().unwrap()), None, "{c}");
    }
}
#[test]
fn test_valid_amounts() {
    for c in golden()["amount"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| !x[1].is_null())
    {
        assert_eq!(amount(c[0].as_str().unwrap()), c[1].as_i64(), "{c}");
    }
}
#[test]
fn python_goal_awards_and_announcements() -> anyhow::Result<()> {
    let s = App::memory(Config::default())?;
    s.store.set_setting(G, "streak_goal", "1")?;
    for c in golden()["count"].as_array().unwrap() {
        let u = c[0].as_u64().unwrap();
        s.store.tegc_set(
            G,
            u,
            &[
                ("streak", &c[1].as_i64().unwrap()),
                ("last_day", &c[2].as_str().unwrap()),
                ("boost_until", &c[3].as_i64().unwrap()),
                ("freezes", &2),
            ],
        )?;
        let award = count(&s, G, u, now())?.unwrap();
        let p = s.store.tegc(G, u)?;
        assert_eq!(p.streak, c[4]);
        assert_eq!(p.balance, c[5]);
        assert_eq!(p.freezes, c[6]);
        let coin = Coin {
            text: "🪙".into(),
            emoji: json!({"name":"🪙"}),
            name: "TEGCpoints".into(),
        };
        assert_eq!(json!(award.announcement(u, &coin)), c[7]);
    }
    Ok(())
}
#[tokio::test(start_paused = true)]
async fn test_daily_goal_builds_a_streak_and_pays() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for _ in 0..9 {
        f.say("mensaje").await;
        wait(Duration::from_secs(15)).await;
    }
    assert_eq!(f.s.store.tegc(G, U)?.streak, 0);
    f.say("el décimo").await;
    let calls = f.rest.take();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].path.contains("/reactions/%F0%9F%94%A5/@me"));
    let p = f.s.store.tegc(G, U)?;
    assert_eq!((p.streak, p.balance), (1, 35));
    assert_eq!(p.last_day, Some(today().to_string()));
    for d in 0..=2 {
        for _ in 0..10 {
            count(&f.s, G, V, now() + chrono::TimeDelta::days(d))?;
        }
        assert!(count(&f.s, G, V, now() + chrono::TimeDelta::days(d))?.is_none());
    }
    let p = f.s.store.tegc(G, V)?;
    assert_eq!(
        (p.streak, p.best, p.balance),
        (3, 3, 33 + 25 + 30 + 35 + 50)
    );
    Ok(())
}
#[tokio::test(start_paused = true)]
async fn test_what_does_not_count() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for text in [",tienda", " ", ", TP dar", " ,SHOP ", ",help", " , profile"] {
        f.say(text).await
    }
    for (key, value) in [("webhook_id", json!("5")), ("guild_id", Value::Null)] {
        let mut m = message("hola");
        m[key] = value;
        f.send(m).await;
    }
    let mut m = message("hola");
    m["author"]["bot"] = json!(true);
    f.send(m).await;
    assert_eq!(f.s.store.tegc(G, U)?.balance, 0);
    f.say("uno").await;
    wait(Duration::from_millis(14999)).await;
    f.say("dos").await;
    assert_eq!(f.s.store.tegc(G, U)?.balance, 1);
    wait(Duration::from_millis(1)).await;
    let mut m = message("");
    m["attachments"] = json!([{"id":"5"}]);
    f.send(m).await;
    f.say(",desconocido").await;
    assert_eq!(f.s.store.tegc(G, U)?.balance, 2);
    wait(Duration::from_secs(15)).await;
    f.say(",desconocido").await;
    assert_eq!(f.s.store.tegc(G, U)?.balance, 3);
    Ok(())
}
#[test]
fn late_message_cannot_rewind_a_paid_day() -> anyhow::Result<()> {
    let s = App::memory(Config::default())?;
    s.store.set_setting(G, "streak_goal", "1")?;
    let midnight = "2026-12-11T05:00:00Z".parse()?;
    assert!(count(&s, G, U, midnight)?.is_some());
    assert!(count(&s, G, U, midnight - chrono::TimeDelta::seconds(16))?.is_none());
    assert!(count(&s, G, U, midnight + chrono::TimeDelta::seconds(16))?.is_none());
    let p = s.store.tegc(G, U)?;
    assert_eq!(p.last_day.as_deref(), Some("2026-12-11"));
    assert_eq!((p.streak, p.balance), (1, 28));
    assert_eq!(s.store.tegc_today(G, U, "2026-12-10")?, 1);
    Ok(())
}

#[test]
fn lima_midnight_resets_the_day_but_utc_midnight_does_not() -> anyhow::Result<()> {
    let s = App::memory(Config::default())?;
    s.store.set_setting(G, "streak_goal", "1")?;
    for t in [
        "2026-12-10T23:59:59Z",
        "2026-12-11T00:00:00Z",
        "2026-12-11T04:59:59Z",
        "2026-12-11T05:00:00Z",
    ] {
        count(&s, G, U, t.parse()?)?;
    }
    assert_eq!(s.store.tegc_today(G, U, "2026-12-10")?, 3);
    assert_eq!(s.store.tegc_today(G, U, "2026-12-11")?, 1);
    assert_eq!(s.store.tegc(G, U)?.balance, 59);
    Ok(())
}
#[tokio::test]
async fn test_a_freeze_saves_a_missed_day() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.set_setting(G, "streak_goal", "1")?;
    let last = (today() - chrono::TimeDelta::days(2)).to_string();
    f.s.store.tegc_set(
        G,
        U,
        &[
            ("streak", &6),
            ("best", &6),
            ("freezes", &1),
            ("last_day", &last),
        ],
    )?;
    f.say("hola").await;
    let p = f.s.store.tegc(G, U)?;
    assert_eq!((p.streak, p.freezes), (7, 0));
    let calls = f.rest.take();
    let text = calls[1].data()["content"].as_str().unwrap();
    assert!(text.contains("protector") && text.contains("7 días"));
    assert_eq!(calls[1].data()["allowed_mentions"]["parse"], json!([]));
    Ok(())
}
#[test]
fn test_boost_doubles_message_points() -> anyhow::Result<()> {
    let s = App::memory(Config::default())?;
    s.store
        .tegc_set(G, U, &[("boost_until", &(now().timestamp() + 100))])?;
    count(&s, G, U, now())?;
    assert_eq!(s.store.tegc(G, U)?.balance, 2);
    Ok(())
}
#[test]
fn test_boost_only_affects_eligible_messages() -> anyhow::Result<()> {
    let s = App::memory(Config::default())?;
    s.store.set_setting(G, "streak_goal", "500")?;
    for (u, first) in [(U, true), (V, false)] {
        for boost in [first, !first] {
            let until = if boost { now().timestamp() + 1000 } else { 0 };
            s.store.tegc_set(G, u, &[("boost_until", &until)])?;
            for _ in 0..MESSAGE_CAP / 2 {
                count(&s, G, u, now())?;
            }
        }
        assert_eq!(s.store.tegc(G, u)?.balance, 90);
        count(&s, G, u, now())?;
        assert_eq!(s.store.tegc(G, u)?.balance, 90);
        assert_eq!(s.store.tegc_today(G, u, "2026-12-10")?, 61);
    }
    Ok(())
}
#[test]
fn test_failed_goal_award_does_not_consume_the_goal() -> anyhow::Result<()> {
    let s = App::memory(Config::default())?;
    s.store.set_setting(G, "streak_goal", "1")?;
    s.store.db().lock().execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON tegc_log BEGIN SELECT RAISE(ABORT,'fallo'); END;",
    )?;
    assert!(count(&s, G, U, now()).is_err());
    assert_eq!(s.store.tegc_today(G, U, "2026-12-10")?, 0);
    assert_eq!(s.store.tegc(G, U)?.balance, 0);
    s.store.db().lock().execute_batch("DROP TRIGGER fail")?;
    count(&s, G, U, now())?;
    assert_eq!(s.store.tegc(G, U)?.balance, 26);
    Ok(())
}
fn target(sender: u64, to: u64, command: &str, bot: bool) -> Value {
    let mut m = message(&command.replace("@persona", &format!("<@{to}>")));
    m["author"] = user(sender, "Ana");
    m["mentions"] = json!([user(to, "Pepe")]);
    m["mentions"][0]["bot"] = json!(bot);
    m
}
#[tokio::test]
async fn test_profile_rankings_and_paying() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_set(
        G,
        U,
        &[
            ("streak", &5),
            ("best", &9),
            ("last_day", &today().to_string()),
            ("title", &"Gato"),
            ("balance", &500),
        ],
    )?;
    let e = f.command(",perfil").await;
    assert_eq!(e["title"], "🔥 Ana · «Gato»");
    assert!(
        e["description"]
            .as_str()
            .unwrap()
            .contains("5 días** · mejor 9")
    );
    f.send(target(U, V, ",pagar @persona 200", false)).await;
    assert_eq!(f.one()["embeds"][0]["title"], "✅ Pagado");
    assert_eq!(f.s.store.tegc(G, V)?.balance, 200);
    f.send(target(U, V, ",pagar 9999 @persona", false)).await;
    assert!(
        f.one()["embeds"][0]["description"]
            .as_str()
            .unwrap()
            .contains("No te llega")
    );
    assert_eq!(f.s.store.tegc(G, U)?.balance, 300);
    assert!(
        f.command(",pagar 100").await["description"]
            .as_str()
            .unwrap()
            .contains(",pagar @persona 100")
    );
    Ok(())
}
#[tokio::test]
async fn self_bot_negative_and_huge_payments() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, V, 20_000_000, "inicio")?;
    for (id, bot, value) in [
        (V, false, "100"),
        (OWNER, true, "100"),
        (OWNER, false, "-100"),
        (OWNER, false, "10.000.001"),
        (OWNER, false, "0"),
    ] {
        f.send(target(V, id, &format!(",pay @persona {value}"), bot))
            .await;
        let e = f.one();
        assert!(e["embeds"][0]["title"].is_null());
    }
    assert_eq!(f.s.store.tegc(G, V)?.balance, 20_000_000);
    assert_eq!(f.s.store.tegc(G, OWNER)?.balance, 0);
    Ok(())
}
#[tokio::test]
async fn test_only_admins_give_points() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.send(target(U, V, ",tp dar @persona 100", false)).await;
    assert!(f.rest.take().is_empty());
    assert_eq!(f.s.store.tegc(G, V)?.balance, 0);
    f.send(target(OWNER, V, ",tp dar @persona 1.000 premio", false))
        .await;
    assert_eq!(f.s.store.tegc(G, V)?.balance, 1000);
    f.send(target(OWNER, V, ",tp quitar @persona 300", false))
        .await;
    assert_eq!(f.s.store.tegc(G, V)?.balance, 700);
    Ok(())
}
#[tokio::test]
async fn test_deduction_reports_and_logs_only_the_available_points() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, V, 20, "inicio")?;
    f.send(target(OWNER, V, ",tp quitar @persona 100", false))
        .await;
    assert_eq!(f.one()["embeds"][0]["title"], "✅ Quitados 20 TEGCpoints");
    assert_eq!(
        f.s.store
            .db()
            .lock()
            .query_row("SELECT SUM(delta) FROM tegc_log", [], |r| r
                .get::<_, i64>(0))?,
        0
    );
    Ok(())
}
#[tokio::test]
async fn overflowing_recipient_balance_rolls_back_payment() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 100, "inicio")?;
    f.s.store.tegc_set(G, V, &[("balance", &i64::MAX)])?;
    f.send(target(U, V, ",pagar @persona 1", false)).await;
    assert_eq!(f.s.store.tegc(G, U)?.balance, 100);
    assert_eq!(f.s.store.tegc(G, V)?.balance, i64::MAX);
    Ok(())
}
