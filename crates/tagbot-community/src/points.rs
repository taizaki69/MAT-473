//! Rachas, perfiles y pagos de tagbot/points.py.
use crate::{arg, blocking, guild, titled};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::America::Lima;
use parking_lot::RwLock;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use tagbot_app::{App, DEFAULT_GOAL, app, find_person, parse_goal};
use tagbot_core::{StoreError, StoreResult, storage::Tegc};
use tagbot_discord::{
    Bot, Builder, Command, Context, Error, Guild, Out, Result, Value, id, json,
    messages::{code, notice, success},
};
mod filter;
pub(crate) use filter::{COOLDOWN, space};
use filter::{Filter, command_word};

pub(crate) const MESSAGE_CAP: i64 = 60;
pub(crate) const NAME: &str = "TEGCpoints";

#[derive(Clone)]
pub(crate) struct Coin {
    pub text: String,
    pub emoji: Value,
}

fn find_coin(emojis: &Value) -> Option<Coin> {
    emojis.as_array()?.iter().find_map(|e| {
        let name = e["name"].as_str()?;
        if !name.eq_ignore_ascii_case("tegcoin") || e["available"] == false {
            return None;
        }
        let id = id(&e["id"])?;
        let animated = e["animated"] == true;
        let a = if animated { "a" } else { "" };
        Some(Coin {
            text: format!("<{a}:{name}:{id}>"),
            emoji: json!({"name":name,"id":id.to_string(),"animated":animated}),
        })
    })
}

// La caché general recibe GUILD_CREATE pero no GUILD_EMOJIS_UPDATE.
// Una nueva instancia del servidor invalida la actualización anterior.
type GuildCoin = (Weak<Guild>, Option<Coin>);
#[derive(Default)]
struct EmojiUpdates(RwLock<HashMap<u64, GuildCoin>>);

pub(crate) fn coin(bot: &Bot, g: u64) -> Coin {
    let updates = bot.try_state::<EmojiUpdates>().map(|x| x.0.read());
    let lookup = |guild: Arc<Guild>| {
        if let Some((weak, coin)) = updates.as_ref().and_then(|m| m.get(&guild.id))
            && weak.ptr_eq(&Arc::downgrade(&guild))
        {
            return coin.clone();
        }
        find_coin(&guild.info()["emojis"])
    };
    bot.cache()
        .guild(g)
        .and_then(&lookup)
        .or_else(|| {
            bot.cache()
                .guilds()
                .into_iter()
                .filter(|x| x.id != g)
                .find_map(lookup)
        })
        .unwrap_or_else(|| Coin {
            text: "🪙".into(),
            emoji: json!({"name":"🪙"}),
        })
}

pub(crate) fn today() -> NaiveDate {
    Utc::now().with_timezone(&Lima).date_naive()
}

pub(crate) fn timestamp(now: DateTime<Utc>) -> f64 {
    now.timestamp_micros() as f64 / 1e6
}

fn goal_reward(streak: i64) -> i64 {
    20 + 5 * streak.clamp(0, 20)
}
fn milestone(streak: i64) -> i64 {
    match streak {
        3 => 50,
        7 => 150,
        14 => 300,
        30 => 750,
        60 => 1500,
        100 => 3000,
        200 => 6000,
        365 => 10000,
        _ => 0,
    }
}
fn gap(p: &Tegc, day: NaiveDate) -> StoreResult<Option<i64>> {
    p.last_day
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| {
            let date = s.parse::<NaiveDate>().map_err(|_| StoreError::Date)?;
            Ok((day - date).num_days())
        })
        .transpose()
}
pub(crate) fn live_streak(p: &Tegc, day: NaiveDate) -> StoreResult<i64> {
    Ok(
        if p.streak != 0 && gap(p, day)?.is_some_and(|d| d <= 1 || p.freezes >= d - 1) {
            p.streak
        } else {
            0
        },
    )
}
fn advance(p: &Tegc, day: NaiveDate) -> StoreResult<(i64, i64)> {
    Ok(match gap(p, day)? {
        Some(d) if d <= 0 => (p.streak, 0),
        Some(d) if d == 1 || (p.streak != 0 && p.freezes >= d - 1) => {
            (p.streak.saturating_add(1), d - 1)
        }
        _ => (1, 0),
    })
}
fn amount(text: &str) -> Option<i64> {
    let text = text.trim_matches(space);
    if text.is_empty() || text.len() > 11 {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return (text.len() <= 8)
            .then(|| text.parse().ok())
            .flatten()
            .filter(|v| (1..=10_000_000).contains(v));
    }
    let sep = text.chars().find(|c| matches!(c, '.' | ',' | '_'))?;
    let mut n = 0;
    for (i, group) in text.split(sep).enumerate() {
        if i > 2
            || !(1..=3).contains(&group.len())
            || (i != 0 && group.len() != 3)
            || !group.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        n = n * 1000 + group.parse::<i64>().ok()?;
    }
    (1..=10_000_000).contains(&n).then_some(n)
}

pub(crate) fn points(value: i64) -> String {
    let mut s = value.to_string();
    let mut i = s.len();
    while i > 3 + usize::from(value < 0) {
        i -= 3;
        s.insert(i, '.');
    }
    s
}
fn bar(done: i64, goal: i64) -> String {
    let filled = if goal == 0 {
        10
    } else {
        (10.0 * done as f64 / goal as f64)
            .round_ties_even()
            .clamp(0., 10.) as usize
    };
    format!("{}{}", "▰".repeat(filled), "▱".repeat(10 - filled))
}

pub(crate) fn install(b: &mut Builder, state: &Arc<App>) -> Result {
    b.command(Command::port("perfil", profile)?);
    b.command(Command::port("pagar", pay)?);
    for name in ["tp", "tp dar", "tp quitar"] {
        b.command(Command::port(name, admin)?);
    }
    b.state(EmojiUpdates::default());
    b.listen("GUILD_EMOJIS_UPDATE", |ctx| async move {
        if let Some(g) = ctx.guild_id().and_then(|id| ctx.bot.cache().guild(id)) {
            ctx.bot
                .state::<EmojiUpdates>()?
                .0
                .write()
                .insert(g.id, (Arc::downgrade(&g), find_coin(&ctx.raw["emojis"])));
        }
        Ok(())
    });
    let filter = Arc::new(Filter::default());
    let ready = filter.clone();
    b.listen("READY", move |c| {
        ready.init(&c.bot);
        async { Ok(()) }
    });
    let prefix = state.config.prefix.clone();
    let gate = filter.clone();
    b.listen_if(
        "MESSAGE_CREATE",
        move |m| gate.accept(m, &prefix),
        move |ctx| {
            let filter = filter.clone();
            async move {
                let text = ctx.raw["content"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_matches(space);
                if let Some(name) = command_word(text, ctx.bot.prefix()) {
                    filter.init(&ctx.bot);
                    if filter.known(name) || !filter.take((guild(&ctx)?, ctx.user_id())) {
                        return Ok(());
                    }
                }
                if let Err(e) = on_message(&ctx).await {
                    let message = ctx.message_id().unwrap_or_default();
                    tracing::error!(%e, "No se pudo contar el mensaje {message} para la racha");
                }
                Ok(())
            }
        },
    );
    Ok(())
}

#[derive(Debug)]
struct Award {
    streak: i64,
    used: i64,
    reward: i64,
    bonus: i64,
    balance: i64,
}
fn count(state: &App, g: u64, u: u64, now: DateTime<Utc>) -> StoreResult<Option<Award>> {
    let day = now.with_timezone(&Lima).date_naive();
    let iso = day.to_string();
    state.store.transaction(|tx| {
        let p = tx.tegc(g, u)?;
        let factor = if p.boost_until > timestamp(now) { 2 } else { 1 };
        let (sent, _) = tx.tegc_message(g, u, &iso, factor, MESSAGE_CAP)?;
        // No volver a adquirir la conexión con App::goal dentro de la transacción.
        // Dos trabajadores pueden llegar en orden inverso al cruzar medianoche.
        // Contar el mensaje en su día sin retroceder la racha ni repetir premios.
        if p.last_day.as_ref().is_some_and(|last| last >= &iso)
            || sent
                < i64::from(
                    parse_goal(&tx.setting(g, "streak_goal", "10")?).unwrap_or(DEFAULT_GOAL),
                )
        {
            return Ok(None);
        }
        let (streak, used) = advance(&p, day)?;
        let reward = goal_reward(streak) * factor;
        let bonus = milestone(streak);
        tx.tegc_set(
            g,
            u,
            &[
                ("streak", &streak),
                ("best", &p.best.max(streak)),
                ("last_day", &iso),
                ("freezes", &(p.freezes - used)),
            ],
        )?;
        let balance = tx.tegc_add(g, u, reward + bonus, &format!("racha {streak}"))?;
        Ok(Some(Award {
            streak,
            used,
            reward,
            bonus,
            balance,
        }))
    })
}

impl Award {
    fn announcement(&self, u: u64, money: &str) -> Option<String> {
        let Self {
            streak,
            used,
            reward,
            bonus,
            balance,
        } = *self;
        if bonus == 0 && used == 0 {
            return None;
        }
        let mut lines = vec![];
        if bonus != 0 {
            lines.push(format!("<@{u}> lleva **{streak} días** de racha 🔥"));
            lines.push(format!(
                "+{} {NAME} (meta {reward} + hito {})",
                points(reward + bonus),
                points(bonus)
            ));
        }
        if used != 0 {
            let plural = if used > 1 { "es" } else { "" };
            lines.push(format!(
                "🧊 <@{u}> usó {used} protector{plural} y su racha sigue: {streak} días."
            ));
        }
        lines.push(format!("-# {money} {} en total", points(balance)));
        Some(lines.join("\n"))
    }
}
async fn on_message(ctx: &Context) -> Result {
    let (g, u) = (guild(ctx)?, ctx.user_id());
    // Fijar el día antes de esperar al pool. Incluso un índice puede esperar
    // a una copia de seguridad o al COMMIT de otro escritor.
    let now = Utc::now();
    let Some(a) = blocking(ctx, move |s| count(s, g, u, now)).await? else {
        return Ok(());
    };
    tracing::info!(
        "Racha de {u} en {g}: {} días (+{})",
        a.streak,
        a.reward + a.bonus
    );
    if let Some(text) = a.announcement(u, &coin(&ctx.bot, g).text)
        && ctx.send(text).await.is_err()
    {
        tracing::warn!("No se pudo anunciar la racha en {}", ctx.channel_id());
    }
    Ok(())
}

pub(crate) fn display<'a>(user: &'a Value, member: &'a Value) -> &'a str {
    [&member["nick"], &user["global_name"], &user["username"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}
async fn reply(ctx: &Context, e: Value) -> Result {
    ctx.reply(Out::embed(e)).await?;
    Ok(())
}
async fn profile(ctx: Context) -> Result {
    let target = arg(&ctx, "target");
    let person;
    let (user, member) = if target.is_empty() {
        (ctx.author(), &ctx.raw["member"])
    } else {
        let Some(found) = find_person(&ctx, target, "perfil").await? else {
            return Ok(());
        };
        person = found;
        (&person, &Value::Null)
    };
    if user["bot"] == true {
        return reply(&ctx, notice("Los bots no tienen racha.")).await;
    }
    let (g, u) = (guild(&ctx)?, id(&user["id"]).ok_or(Error::Input)?);
    let state = app(&ctx)?;
    let day = today();
    let iso = day.to_string();
    let p = state.store.tegc(g, u)?;
    let goal = i64::from(state.goal(g)?);
    let sent = state.store.tegc_today(g, u, &iso)?.min(goal);
    let streak = live_streak(&p, day)?;
    let done = p.last_day.as_ref() == Some(&iso);
    let mut title = format!("🔥 {}", display(user, member));
    if !p.title.is_empty() {
        title.push_str(&format!(" · «{}»", p.title))
    }
    let plural = if streak == 1 { "" } else { "s" };
    let check = if done { " ✅" } else { "" };
    let mut lines = vec![
        format!("Racha: **{streak} día{plural}** · mejor {}", p.best),
        format!("Hoy: {} {sent}/{goal}{check}", bar(sent, goal)),
        format!("{} {} {NAME}", coin(&ctx.bot, g).text, points(p.balance)),
    ];
    let mut extras = vec![];
    if p.freezes != 0 {
        extras.push(format!(
            "🧊 {} protector{}",
            p.freezes,
            if p.freezes > 1 { "es" } else { "" }
        ))
    }
    if p.shields != 0 {
        extras.push(format!(
            "🛡️ {} escudo{}",
            p.shields,
            if p.shields > 1 { "s" } else { "" }
        ))
    }
    if p.boost_until > timestamp(Utc::now()) {
        extras.push(format!(
            "⚡ doble puntos hasta <t:{}:t>",
            p.boost_until as i64
        ))
    }
    if !extras.is_empty() {
        lines.push(extras.join(" · "))
    }
    if !done && streak != 0 {
        lines.push(format!(
            "-# Faltan {} mensajes hoy para mantener la racha.",
            goal - sent
        ))
    } else if !done && p.streak != 0 {
        lines.push("-# La racha se rompió. Cumple la meta hoy para empezar otra.".into())
    }
    reply(&ctx, titled(&title, &lines.join("\n"))).await
}
async fn pay(ctx: Context) -> Result {
    let (mut target, mut value) = (arg(&ctx, "target"), arg(&ctx, "value"));
    if amount(target).is_some() && amount(value).is_none() {
        std::mem::swap(&mut target, &mut value)
    }
    let Some(q) = amount(value).filter(|_| !target.is_empty()) else {
        return reply(
            &ctx,
            notice(&format!(
                "Uso: {}",
                code(&format!("{}pagar @persona 100", ctx.bot.prefix()))
            )),
        )
        .await;
    };
    let Some(person) = find_person(&ctx, target, "pagar").await? else {
        return Ok(());
    };
    let (g, u, to) = (
        guild(&ctx)?,
        ctx.user_id(),
        id(&person["id"]).ok_or(Error::Input)?,
    );
    if person["bot"] == true || to == u {
        return reply(&ctx, notice("Tiene que ser otra persona.")).await;
    }
    let short = blocking(&ctx, move |s| {
        s.store.transaction(|tx| {
            if tx.tegc_transfer(g, u, to, q)? {
                // SQLite promociona un entero desbordado a REAL. Comprobar
                // que el saldo sigue siendo entero antes de confirmar el pago.
                tx.tegc(g, to)?;
                Ok(None)
            } else {
                Ok(Some(tx.tegc(g, u)?.balance))
            }
        })
    })
    .await?;
    let e = if let Some(n) = short {
        notice(&format!("No te llega: tienes {}.", points(n)))
    } else {
        success(
            "Pagado",
            &format!(
                "{} {} {NAME} para <@{to}>.",
                coin(&ctx.bot, g).text,
                points(q)
            ),
        )
    };
    reply(&ctx, e).await
}

async fn admin(ctx: Context) -> Result {
    let (g, u) = (guild(&ctx)?, ctx.user_id());
    if !app(&ctx)?.is_bot_admin(u)? {
        return Ok(());
    }
    let cmd = &ctx.command.as_ref().ok_or(Error::Input)?.meta.name;
    if cmd == "tp" {
        let p = ctx.bot.prefix();
        return reply(
            &ctx,
            notice(&format!(
                "{} · {}",
                code(&format!("{p}tp dar @persona 100")),
                code(&format!("{p}tp quitar @persona 100"))
            )),
        )
        .await;
    }
    let Some(person) = find_person(&ctx, arg(&ctx, "target"), cmd).await? else {
        return Ok(());
    };
    let to = id(&person["id"]).ok_or(Error::Input)?;
    let Some(q) = amount(arg(&ctx, "value")) else {
        return reply(
            &ctx,
            notice(&format!(
                "Pon una cantidad: {}",
                code(",tp dar @persona 100")
            )),
        )
        .await;
    };
    let reason = arg(&ctx, "reason").trim_matches(space);
    let log = format!(
        "admin {u}: {}",
        if reason.is_empty() { "-" } else { reason }
    );
    let (verb, delta) = if cmd == "tp dar" {
        ("Dados", q)
    } else {
        ("Quitados", -q)
    };
    let (balance, delta) = blocking(&ctx, move |s| s.store.tegc_adjust(g, to, delta, &log)).await?;
    reply(
        &ctx,
        success(
            &format!("{verb} {} {NAME}", points(delta.abs())),
            &format!(
                "<@{to}> tiene ahora {} {}.",
                coin(&ctx.bot, g).text,
                points(balance)
            ),
        ),
    )
    .await
}

#[cfg(test)]
#[path = "points_tests.rs"]
mod tests;
