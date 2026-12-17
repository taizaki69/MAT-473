//! Tienda privada, moneda por servidor, starboard, bote, tokens y evento, por dispatch.
use crate::{
    event,
    points::{Rescue, live_streak, rescue, timestamp, today},
    pot,
    tests::{CLICK, Fixture, G, OWNER, U, V, choose, desc},
    tokens::{self, Prize},
};
use chrono::{TimeDelta, Utc};
use std::sync::Arc;
use tagbot_app::{App, Config, Currency, TokenEvent};
use tagbot_core::storage::Tegc;
use tagbot_discord::{Value, json, testkit::*};

const BOARD: u64 = 900;
const RETO: u64 = 591000000000000001;

fn config() -> Config {
    let mut c = Config::default();
    c.ai_admins.insert(OWNER);
    c
}
fn post(id: u64, author: Value, link: &str) -> Value {
    json!({"id":id.to_string(),"channel_id":BOARD.to_string(),"guild_id":G.to_string(),"type":0,
        "author":author,"content":"⭐ 3","attachments":[],"mentions":[],
        "embeds":[{"author":{"name":"br3k0n and r.4.n"},"description":"hola"}],
        "components":[{"type":1,"components":[{"type":2,"style":5,"label":"Jump to message","url":link}]}]})
}
fn bot_user(id: u64, name: &str) -> Value {
    let mut u = user(id, name);
    u["bot"] = json!(true);
    u
}
fn as_user(mut m: Value, id: u64) -> Value {
    m["member"]["user"] = user(id, "Otra");
    m
}

#[tokio::test]
async fn the_shop_command_only_leaves_a_button() -> anyhow::Result<()> {
    let f = Fixture::with(config(), false).await?;
    f.say(",tienda").await;
    let out = f.one();
    assert!(out["embeds"].as_array().is_none_or(Vec::is_empty), "{out}");
    assert_eq!(
        out["components"][0]["components"][0]["custom_id"],
        "shop:open"
    );
    // Cada clic abre una tienda privada para quien pulsa.
    let shop = f.interact(click(10001, "shop:open")).await;
    assert!(shop.ephemeral());
    assert!(
        shop.data()["embeds"][0]["title"]
            .as_str()
            .unwrap()
            .contains("Tienda")
    );
    let stranger = f.interact(as_user(click(10002, "shop:back"), 17)).await;
    assert!(stranger.ephemeral());
    assert_eq!(desc(stranger.data()), "Esto es de otra persona.");
    Ok(())
}

#[tokio::test]
async fn the_roulette_button_is_next_to_buy() -> anyhow::Result<()> {
    let f = Fixture::with(config(), false).await?;
    f.s.store.tegc_add(G, U, 1000, "inicio")?;
    f.shop().await;
    let out = f.update(choose("shop:item", "uwu")).await;
    let buttons = &out["components"][1]["components"];
    assert_eq!(buttons[1]["custom_id"], "shop:roll:uwu");
    assert_eq!(buttons[1]["label"], "Ruleta · 300");
    assert_eq!(buttons[1]["disabled"], true);
    let out = f.update(crate::tests::person(V)).await;
    assert_eq!(out["components"][1]["components"][1]["disabled"], false);
    f.bot.dispatch(CLICK, click(10001, "shop:roll:uwu")).await;
    let calls = f.rest.take();
    let sent = calls
        .iter()
        .find(|c| c.path == "channels/300/messages")
        .unwrap();
    let title = sent.data()["embeds"][0]["title"].as_str().unwrap();
    assert!(title == "✅ ¡Ruleta!" || title == "¡Te salió el tiro por la culata!");
    assert_eq!(f.s.store.tegc(G, U)?.balance, 700);
    let out = f.update(choose("shop:item", "escudo")).await;
    assert_eq!(
        out["components"][0]["components"].as_array().unwrap().len(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn each_server_can_name_its_own_currency() -> anyhow::Result<()> {
    let mut c = config();
    c.economy.currencies.insert(
        G,
        Currency {
            name: "ELIZApoints".into(),
            emoji: "oksi".into(),
        },
    );
    let f = Fixture::with(c, false).await?;
    let mut other = guild(201);
    other["emojis"] = json!([{"id":"6","name":"tegcoin","available":true}]);
    f.bot.dispatch("GUILD_CREATE", other).await;
    // Sin :oksi: no se toma prestado el :tegcoin: de otro servidor.
    let e = f.command(",perfil").await;
    let text = e["description"].as_str().unwrap();
    assert!(text.contains("🪙 0 ELIZApoints"), "{text}");
    let mut g = guild(G);
    g["emojis"] = json!([{"id":"7","name":"oksi","available":true}]);
    f.bot.dispatch("GUILD_CREATE", g).await;
    let e = f.command(",perfil").await;
    assert!(
        e["description"]
            .as_str()
            .unwrap()
            .contains("<:oksi:7> 0 ELIZApoints")
    );
    f.say(",top puntos").await;
    assert_eq!(f.one()["embeds"][0]["title"], "<:oksi:7> ELIZApoints");
    let shop = f.shop().await;
    assert_eq!(shop["embeds"][0]["title"], "🛒 Tienda de ELIZApoints");
    Ok(())
}

#[tokio::test]
async fn the_starboard_pays_the_real_author_once_an_hour() -> anyhow::Result<()> {
    let mut c = config();
    c.economy.starboard_bots.insert(RETO);
    c.economy.starboard_channels.insert(BOARD);
    let f = Fixture::with(c, false).await?;
    let original = |m: u64, author: u64| {
        f.rest.reply(
            &format!("channels/300/messages/{m}"),
            Ok(json!({"id":m.to_string(),"author":user(author,"Pepe")})),
        )
    };
    original(400, V);
    f.send(post(
        5000,
        bot_user(RETO, "Reto"),
        "https://discord.com/channels/200/300/400",
    ))
    .await;
    assert_eq!(f.s.store.tegc(G, V)?.balance, 100);
    // Silencio: solo la lectura del mensaje original.
    let calls = f.rest.take();
    assert_eq!(calls.len(), 1, "{calls:?}");
    // El mismo mensaje otra vez, u otro antes de una hora: nada.
    original(400, V);
    f.send(post(
        5001,
        bot_user(RETO, "Reto"),
        "https://discord.com/channels/200/300/400",
    ))
    .await;
    original(401, V);
    f.send(post(
        5002,
        bot_user(RETO, "Reto"),
        "https://discord.com/channels/200/300/401",
    ))
    .await;
    assert_eq!(f.s.store.tegc(G, V)?.balance, 100);
    // Otra persona sí cobra; un bot que no es el starboard, no.
    original(402, U);
    f.send(post(
        5003,
        bot_user(778, "Otro"),
        "https://discord.com/channels/200/300/402",
    ))
    .await;
    assert_eq!(f.s.store.tegc(G, U)?.balance, 0);
    original(402, U);
    f.send(post(
        5004,
        bot_user(RETO, "Reto"),
        "https://discord.com/channels/200/300/402",
    ))
    .await;
    assert_eq!(f.s.store.tegc(G, U)?.balance, 100);
    // Si el original no se puede leer, no se paga a nadie.
    f.rest.take();
    f.send(post(
        5005,
        bot_user(RETO, "Reto"),
        "https://discord.com/channels/200/300/403",
    ))
    .await;
    assert_eq!(
        f.s.store.tegc(G, U)?.balance + f.s.store.tegc(G, V)?.balance,
        200
    );
    Ok(())
}

fn active(s: &App, u: u64, days: i64) -> anyhow::Result<()> {
    for d in 0..days {
        let day = (today() - TimeDelta::days(d + 1)).to_string();
        for _ in 0..10 {
            s.store.tegc_message(G, u, &day, 1, 60)?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_pot_grows_votes_and_buys() -> anyhow::Result<()> {
    let mut c = config();
    c.economy.pot = Some((G, BOARD));
    let f = Fixture::with(c, false).await?;
    f.s.store.set_setting(G, "streak_goal", "1")?;
    f.say("hola").await;
    assert_eq!(f.s.store.pot(G)?.balance, pot::PER_GOAL);
    f.rest.take();
    f.s.store.pot_add(G, 0, 5000, "prueba")?;
    // Abrir el bote desde la tienda privada y proponer rebajas.
    let shop = f.shop().await;
    assert_eq!(
        shop["components"][1]["components"][0]["custom_id"],
        "pot:open"
    );
    let panel = f.interact(click(10001, "pot:open")).await;
    assert!(panel.ephemeral());
    let mut pick = choose("pot:item", "rebajas");
    pick["message"]["id"] = json!("10002");
    f.update(pick).await;
    let mut go = click(10002, "pot:propose");
    let no = f.interact(go.clone()).await;
    assert!(desc(no.data()).contains("cumplido la meta 3 días"));
    active(&f.s, U, 3)?;
    go["id"] = json!("102");
    f.bot.dispatch(CLICK, go).await;
    let calls = f.rest.take();
    let ballot = calls
        .iter()
        .find(|c| c.path == format!("channels/{BOARD}/messages"))
        .expect("la votación se publica en el canal del bote");
    assert_eq!(
        ballot.data()["components"][0]["components"][0]["custom_id"],
        "pot:vote:1:si"
    );
    // Votos: sin historial no cuenta; cinco personas activas a favor.
    let vote = |u: u64, v: &str| {
        let mut c = click(10010, &format!("pot:vote:1:{v}"));
        c["member"]["user"] = user(u, "Votante");
        c
    };
    assert!(f.interact(vote(17, "si")).await.ephemeral());
    for u in [U, 11, 12, 13, 14] {
        active(&f.s, u, 3)?;
        assert_eq!(f.interact(vote(u, "si")).await.body["type"], 7);
    }
    f.interact(vote(14, "no")).await;
    f.interact(vote(14, "si")).await;
    assert_eq!(f.s.store.pot_tally(1)?, (5, 0));
    f.s.store
        .db()
        .lock()
        .execute("UPDATE pot_proposals SET closes=0", [])?;
    pot::close_now(&f.bot).await?;
    let p = f.s.store.pot(G)?;
    assert_eq!(p.balance, 5000 + pot::PER_GOAL - 3000);
    assert!(p.sale_until > timestamp(Utc::now()) + 86000.);
    assert_eq!(f.s.store.pot_proposal(1)?.unwrap().status, "passed");
    let calls = f.rest.take();
    let message = f.s.store.pot_proposal(1)?.unwrap().message_id.unwrap();
    let closed = calls
        .iter()
        .find(|c| c.path == format!("channels/{BOARD}/messages/{message}"))
        .expect("se cierra el mensaje de la votación");
    assert_eq!(closed.data()["components"], json!([]));
    assert!(desc(closed.data()).contains("✅ Aprobado."));
    assert!(
        calls
            .iter()
            .any(|c| c.path == format!("channels/{BOARD}/messages")),
        "{calls:?}"
    );
    // Ya no se puede votar.
    assert!(f.interact(vote(U, "no")).await.ephemeral());
    Ok(())
}

#[tokio::test]
async fn a_vote_without_enough_people_buys_nothing() -> anyhow::Result<()> {
    let mut c = config();
    c.economy.pot = Some((G, BOARD));
    let f = Fixture::with(c, false).await?;
    f.s.store.pot_add(G, 0, 5000, "prueba")?;
    let id =
        f.s.store
            .pot_propose(G, "escudos", None, U, 4000, 0.)?
            .unwrap();
    f.s.store.pot_vote(id, U, true, -1.)?;
    pot::close_now(&f.bot).await?;
    assert_eq!(f.s.store.pot(G)?.balance, 5000);
    assert_eq!(f.s.store.pot_proposal(id)?.unwrap().status, "failed");
    Ok(())
}

#[test]
fn broken_streaks_can_be_rescued_for_a_week() -> anyhow::Result<()> {
    let day = today();
    let ago = |d: i64| (day - TimeDelta::days(d)).to_string();
    // Sin volver a cumplir la meta: sigue como si ayer la hubiera cumplido.
    let p = Tegc {
        streak: 10,
        best: 10,
        last_day: Some(ago(4)),
        ..Default::default()
    };
    assert!(matches!(rescue(&p, None, day)?, Some(Rescue::Resume)));
    let s = App::memory(Config::default())?;
    s.store
        .tegc_set(G, U, &[("streak", &10), ("last_day", &ago(4))])?;
    let r = rescue(&p, None, day)?.unwrap();
    assert_eq!(s.store.transaction(|tx| r.apply(tx, G, U, &p, day))?, 10);
    assert_eq!(live_streak(&s.store.tegc(G, U)?, day)?, 10);
    // Demasiado tarde.
    let old = Tegc {
        last_day: Some(ago(9)),
        ..p.clone()
    };
    assert!(rescue(&old, None, day)?.is_none());
    // Ya empezó otra: se suman.
    let now = Tegc {
        streak: 2,
        best: 10,
        last_day: Some(ago(0)),
        ..Default::default()
    };
    let r = rescue(&now, Some((10, ago(3))), day)?.unwrap();
    s.store.tegc_lost_set(G, V, 10, &ago(3))?;
    s.store
        .tegc_set(G, V, &[("streak", &2), ("last_day", &ago(0))])?;
    assert_eq!(s.store.transaction(|tx| r.apply(tx, G, V, &now, day))?, 12);
    assert_eq!(s.store.tegc(G, V)?.best, 12);
    assert!(s.store.tegc_lost(G, V)?.is_none());
    assert!(rescue(&now, Some((10, ago(8))), day)?.is_none());
    Ok(())
}

#[tokio::test]
async fn a_broken_streak_is_remembered() -> anyhow::Result<()> {
    let f = Fixture::with(config(), false).await?;
    f.s.store.set_setting(G, "streak_goal", "1")?;
    let last = today() - TimeDelta::days(5);
    f.s.store
        .tegc_set(G, U, &[("streak", &7), ("last_day", &last.to_string())])?;
    f.say("hola").await;
    assert_eq!(f.s.store.tegc(G, U)?.streak, 1);
    assert_eq!(
        f.s.store.tegc_lost(G, U)?,
        Some((7, (last + TimeDelta::days(1)).to_string()))
    );
    Ok(())
}

#[test]
fn token_prizes() -> anyhow::Result<()> {
    let mut c = config();
    c.economy.pot = Some((G, BOARD));
    let s = App::memory(c)?;
    let coin = crate::points::Coin {
        text: "🪙".into(),
        emoji: json!({"name":"🪙"}),
        name: "TEGCpoints".into(),
    };
    let open = |prize| {
        s.store
            .transaction(|tx| tokens::open(tx, &s, G, U, prize, &coin))
    };
    assert_eq!(open(Prize::Big)?, None, "sin token no hay premio");
    s.store.token_add(G, U, 7, 0)?;
    open(Prize::Coins(150))?;
    open(Prize::Big)?;
    assert_eq!(s.store.tegc(G, U)?.balance, 1150);
    open(Prize::Shield)?;
    assert_eq!(s.store.tegc(G, U)?.shields, 1);
    s.store.tegc_set(G, U, &[("freezes", &3)])?;
    assert!(open(Prize::Freeze)?.unwrap().contains("ya tenías 3"));
    assert_eq!(s.store.tegc(G, U)?.balance, 1150 + 400);
    open(Prize::Lock)?;
    assert_eq!(s.store.tokens(G, U)?, (2, 1));
    s.store.pot_add(G, 0, 5000, "prueba")?;
    assert!(open(Prize::Jackpot)?.unwrap().contains("500"));
    assert_eq!(s.store.pot(G)?.balance, 4500);
    assert_eq!(s.store.tegc(G, U)?.balance, 1150 + 400 + 500);
    // El reparto sale como se anunció.
    let mut seen = std::collections::HashSet::new();
    for _ in 0..2000 {
        if let Some(p) = tokens::roll() {
            if let Prize::Coins(n) = p {
                assert!((100..=300).contains(&n) && n % 10 == 0);
                seen.insert("coins");
            } else {
                seen.insert(match p {
                    Prize::Shield => "shield",
                    Prize::Freeze => "freeze",
                    Prize::Big => "big",
                    Prize::Lock => "lock",
                    _ => "jackpot",
                });
            }
        }
    }
    assert_eq!(seen.len(), 6);
    Ok(())
}

#[tokio::test]
async fn opening_a_token_from_the_profile() -> anyhow::Result<()> {
    let mut c = config();
    c.economy.token_guilds.insert(G);
    let f = Fixture::with(c, false).await?;
    f.s.store.token_add(G, U, 1, 1)?;
    f.say(",perfil").await;
    let out = f.one();
    assert!(desc(&out).contains("🎟️ 1 token · 🎁 1 lock de caja"));
    let buttons = &out["components"][0]["components"];
    assert_eq!(buttons[0]["custom_id"], "token:open");
    assert_eq!(buttons[1]["custom_id"], "token:lock");
    f.bot.dispatch(CLICK, click(10001, "token:open")).await;
    let calls = f.rest.take();
    assert!(
        calls
            .iter()
            .any(|c| c.data()["embeds"][0]["title"] == "🎟️ Token abierto"),
        "{calls:?}"
    );
    assert_eq!(f.s.store.tokens(G, U)?.0, 0);
    // El lock de caja: elegir a quién en el mismo perfil.
    let out = f.update(click(10001, "token:lock")).await;
    let picker = &out["components"].as_array().unwrap().last().unwrap()["components"][0];
    assert_eq!(picker["custom_id"], "token:target");
    let mut pick = crate::tests::person(V);
    pick["data"]["custom_id"] = json!("token:target");
    f.bot.dispatch(CLICK, pick).await;
    f.rest.take();
    assert_eq!(f.s.uwu_mode(G, V), Some("uwu"));
    assert_eq!(f.s.store.tokens(G, U)?.1, 0);
    // Otra persona ve el perfil sin botones.
    f.say(&format!(",perfil <@{V}>")).await;
    Ok(())
}

fn event_config(start: i64, end: i64) -> Config {
    let mut c = config();
    let now = Utc::now();
    c.economy.event = Some(TokenEvent {
        guild: G,
        channel: BOARD,
        start: now + TimeDelta::hours(start),
        end: now + TimeDelta::hours(end),
    });
    c
}

#[tokio::test]
async fn good_messages_give_event_tickets() -> anyhow::Result<()> {
    let f = Fixture::with(event_config(-1, 24), false).await?;
    f.say("hola a todos qué tal").await;
    let mut other = message("jajaja");
    other["author"] = user(V, "Pepe");
    f.send(other).await;
    let mut admin = message("hola a todos qué tal");
    admin["author"] = user(OWNER, "Dueño");
    f.send(admin).await;
    let e = f.s.config.economy.event.clone().unwrap();
    assert_eq!(event::tickets(&f.s, &e, U)?, 1);
    assert_eq!(event::tickets(&f.s, &e, V)?, 0, "texto de relleno");
    assert_eq!(
        event::tickets(&f.s, &e, OWNER)?,
        0,
        "los admins principales no juegan"
    );
    let mut young = message("hola a todos qué tal");
    let id = ((Utc::now().timestamp_millis() - 1_420_070_400_000) as u64) << 22;
    young["author"] = user(id, "Nueva");
    f.send(young).await;
    assert_eq!(event::tickets(&f.s, &e, id)?, 0, "cuenta nueva");
    f.rest.take();
    let card = f.command(",perfil").await;
    assert!(
        card["description"]
            .as_str()
            .unwrap()
            .contains("🎟️ 1 boleto para el sorteo")
    );
    Ok(())
}

#[tokio::test]
async fn no_tickets_outside_the_event() -> anyhow::Result<()> {
    let f = Fixture::with(event_config(1, 24), false).await?;
    f.say("hola a todos qué tal").await;
    let e = f.s.config.economy.event.clone().unwrap();
    assert_eq!(event::tickets(&f.s, &e, U)?, 0);
    Ok(())
}

#[tokio::test]
async fn the_draw_picks_one_member_by_tickets() -> anyhow::Result<()> {
    let f = Fixture::with(event_config(-48, -1), false).await?;
    let e = f.s.config.economy.event.clone().unwrap();
    let day = |t: chrono::DateTime<Utc>| {
        t.with_timezone(&chrono_tz::America::Lima)
            .date_naive()
            .to_string()
    };
    for _ in 0..3 {
        f.s.store.event_spin(G, U, &day(e.start), 75)?;
    }
    f.s.store.event_spin(G, V, &day(e.start), 75)?;
    f.s.store.event_spin(G, OWNER, &day(e.start), 75)?;
    // V ya no está en el servidor (404): el sorteo lo salta.
    f.rest
        .reply(&format!("guilds/200/members/{U}"), Ok(json!({})));
    let state: Arc<App> = f.s.clone();
    for _ in 0..5 {
        f.rest
            .reply(&format!("guilds/200/members/{U}"), Ok(json!({})));
        let d = event::draw(&f.bot, &state, &e, vec![]).await?;
        // OWNER es admin principal y V ya no está: siempre gana U con sus 3 boletos.
        assert_eq!((d.winner_id, d.tickets), (Some(U), 3), "{d:?}");
    }
    // Descartado U, solo queda V, que no está: nadie.
    let d = event::draw(&f.bot, &state, &e, vec![U]).await?;
    assert_eq!(d.winner_id, None);
    // El sorteo automático se anuncia una sola vez, con el botón para volver a sortear.
    f.s.store
        .db()
        .lock()
        .execute("DELETE FROM event_draws", [])?;
    f.rest.take();
    f.rest
        .reply(&format!("guilds/200/members/{U}"), Ok(json!({})));
    f.rest
        .reply(&format!("guilds/200/members/{V}"), Ok(json!({})));
    event::tick_now(&f.bot).await?;
    event::tick_now(&f.bot).await?;
    let calls = f.rest.take();
    let sent: Vec<_> = calls
        .iter()
        .filter(|c| c.path == format!("channels/{BOARD}/messages"))
        .collect();
    assert_eq!(sent.len(), 1, "{calls:?}");
    assert_eq!(
        sent[0].data()["components"][0]["components"][0]["custom_id"],
        "event:redraw"
    );
    // Volver a sortear es solo para admins principales.
    let refused = f.interact(click(10050, "event:redraw")).await;
    assert!(refused.ephemeral());
    Ok(())
}
