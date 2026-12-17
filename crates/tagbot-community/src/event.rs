//! El evento del token (TOKEN_EVENT_*): cada mensaje bueno y cada invitación que se
//! queda dan boletos, y al terminar se sortea un único ganador entre todos los
//! boletos. El premio es dinero real, así que todo lo dudoso no cuenta, y el
//! ganador queda pendiente hasta que un admin lo verifica.
use crate::{guild, points::points, random, titled};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use chrono_tz::America::Lima;
use parking_lot::Mutex;
use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::Duration,
};
use tagbot_app::{App, TokenEvent, app};
use tagbot_core::{StoreResult, storage::Draw};
use tagbot_discord::{
    Bot, Builder, Context, Error, Out, Result, id, json,
    messages::notice,
    ui::{View, button, row},
};

/// Mensajes con boleto por persona y día.
pub(crate) const MESSAGE_CAP: i64 = 75;
/// Boletos por cada invitación acreditada.
pub(crate) const INVITE_TICKETS: i64 = 20;
/// Las cuentas más nuevas no juegan: es la defensa principal contra las multicuentas.
const MIN_ACCOUNT_DAYS: i64 = 30;
/// Una invitación se acredita si la persona sigue dentro tras estos días…
const INVITE_STAY_DAYS: i64 = 5;
/// …y cumplió la meta de la racha al menos estos días.
const INVITE_GOAL_DAYS: i64 = 2;
/// Si no lo consigue en este plazo, la invitación se descarta.
const INVITE_GIVE_UP_DAYS: i64 = 14;
const INVITES_PER_WEEK: i64 = 5;
/// Un mensaje necesita al menos dos palabras y seis letras o cifras.
const MIN_WORDS: usize = 2;
const MIN_CHARS: usize = 6;
/// No cuenta un mensaje igual a uno de los últimos de la misma persona.
const REMEMBERED: usize = 5;

const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
pub(crate) fn created(snowflake: u64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(((snowflake >> 22) as i64).checked_add(DISCORD_EPOCH_MS)?)
}
fn old_enough(user: u64, at: DateTime<Utc>) -> bool {
    created(user).is_some_and(|c| at - c >= TimeDelta::days(MIN_ACCOUNT_DAYS))
}
fn lima(t: DateTime<Utc>) -> NaiveDate {
    t.with_timezone(&Lima).date_naive()
}
fn days(e: &TokenEvent) -> (String, String) {
    (lima(e.start).to_string(), lima(e.end).to_string())
}

/// La parte del mensaje que es texto de verdad: sin enlaces, menciones ni emojis
/// propios. None si es demasiado poco para contar.
pub(crate) fn substance(text: &str) -> Option<String> {
    let mut words = vec![];
    let mut chars = 0;
    for token in text.split_whitespace() {
        let lower = token.to_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            continue;
        }
        // <@id>, <#id>, <@&id>, <:emoji:id>, <a:emoji:id>, <t:…>
        if token.starts_with('<') && token.ends_with('>') {
            continue;
        }
        let word: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
        if word.is_empty() {
            continue;
        }
        chars += word.chars().count();
        words.push(word);
    }
    (words.len() >= MIN_WORDS && chars >= MIN_CHARS).then(|| words.join(" "))
}

/// Los últimos mensajes de cada persona, para no contar repeticiones.
#[derive(Default)]
struct Recent(Mutex<HashMap<(u64, u64), VecDeque<u64>>>);
impl Recent {
    fn fresh(&self, key: (u64, u64), text: &str) -> bool {
        let mut h = DefaultHasher::new();
        text.hash(&mut h);
        let hash = h.finish();
        let mut map = self.0.lock();
        let seen = map.entry(key).or_default();
        if seen.contains(&hash) {
            return false;
        }
        if seen.len() >= REMEMBERED {
            seen.pop_front();
        }
        seen.push_back(hash);
        true
    }
}

/// Si un mensaje que ya cuenta para la racha da además un boleto.
/// Sin E/S: se llama antes de ir a la base.
pub(crate) fn eligible(ctx: &Context, now: DateTime<Utc>) -> bool {
    let (Ok(state), Some(g)) = (app(ctx), ctx.guild_id()) else {
        return false;
    };
    let Some(e) = state.config.economy.event_in(g) else {
        return false;
    };
    let u = ctx.user_id();
    if now < e.start || now >= e.end || state.config.ai_admins.contains(&u) || !old_enough(u, now) {
        return false;
    }
    let Some(text) = substance(ctx.raw["content"].as_str().unwrap_or_default()) else {
        return false;
    };
    ctx.bot
        .try_state::<Arc<Recent>>()
        .is_some_and(|r| r.fresh((g, u), &text))
}

pub(crate) fn tickets(state: &App, e: &TokenEvent, u: u64) -> StoreResult<i64> {
    let (from, to) = days(e);
    state
        .store
        .event_user(e.guild, u, &from, &to, INVITE_TICKETS)
}

/// Un solo sorteo a la vez: el automático y «volver a sortear» no se pisan.
#[derive(Default)]
struct Drawing(tokio::sync::Mutex<()>);

/// Usos de cada invitación del servidor la última vez que se miró: código → (quien invitó, usos).
#[derive(Default)]
struct Invites(Mutex<Option<HashMap<String, (u64, u64)>>>);

async fn fetch_invites(bot: &Bot, g: u64) -> Result<HashMap<String, (u64, u64)>> {
    let list = bot.rest().get(format!("guilds/{g}/invites")).await?;
    Ok(list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            Some((
                i["code"].as_str()?.to_owned(),
                (id(&i["inviter"]["id"])?, i["uses"].as_u64()?),
            ))
        })
        .collect())
}

/// Quién invitó a quien acaba de entrar: la única invitación cuyo uso subió en uno.
/// Con dos entradas a la vez o sin datos de antes no se sabe, y no se acredita a nadie.
fn inviter_of(
    before: &HashMap<String, (u64, u64)>,
    after: &HashMap<String, (u64, u64)>,
) -> Option<u64> {
    let mut grown = after.iter().filter_map(|(code, &(inviter, uses))| {
        let old = before.get(code).map_or(0, |x| x.1);
        (uses > old).then_some((inviter, uses - old))
    });
    match (grown.next(), grown.next()) {
        (Some((inviter, 1)), None) => Some(inviter),
        _ => None,
    }
}

/// El mensaje de sistema «X se unió» (tipo 7) en el servidor del evento.
async fn on_join(ctx: Context) -> Result {
    let g = guild(&ctx)?;
    let state = app(&ctx)?.clone();
    let Some(e) = state.config.economy.event_in(g).cloned() else {
        return Ok(());
    };
    let now = Utc::now();
    let joiner = ctx.user_id();
    let cache = ctx.bot.state::<Arc<Invites>>()?.clone();
    let after = match fetch_invites(&ctx.bot, g).await {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!(%e, "No se pudieron leer las invitaciones de {g}");
            return Ok(());
        }
    };
    let before = cache.0.lock().replace(after.clone());
    if ctx.author()["bot"] == true || now < e.start || now >= e.end {
        return Ok(());
    }
    let Some(inviter) = before.and_then(|b| inviter_of(&b, &after)) else {
        return Ok(());
    };
    if inviter == joiner {
        return Ok(());
    }
    let new =
        tokio::task::spawn_blocking(move || state.store.event_join(g, joiner, inviter)).await??;
    if new {
        tracing::info!("Evento: {joiner} entró a {g} invitado por {inviter}");
    }
    Ok(())
}

async fn still_member(bot: &Bot, g: u64, u: u64) -> Result<bool> {
    match bot.rest().get(format!("guilds/{g}/members/{u}")).await {
        Ok(_) => Ok(true),
        Err(Error::Http(404, _)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Acredita o descarta las invitaciones que ya cumplieron su plazo.
async fn settle(bot: &Bot, state: &Arc<App>, e: &TokenEvent) -> Result {
    let now = Utc::now();
    let g = e.guild;
    let worker = state.clone();
    let pending = tokio::task::spawn_blocking(move || worker.store.event_pending(g)).await??;
    let goal = i64::from(state.goal(g)?);
    for (user, inviter, joined) in pending {
        let Ok(joined) = DateTime::parse_from_rfc3339(&joined).map(|t| t.to_utc()) else {
            continue;
        };
        let waited = now - joined;
        let over = now >= e.end;
        if waited < TimeDelta::days(INVITE_STAY_DAYS) && !over {
            continue;
        }
        let mut credit = !over
            && old_enough(user, joined)
            && old_enough(inviter, joined)
            && !state.config.ai_admins.contains(&inviter);
        if credit {
            let worker = state.clone();
            let active = tokio::task::spawn_blocking(move || worker.store.goal_days(g, user, goal))
                .await??;
            if active < INVITE_GOAL_DAYS {
                if waited < TimeDelta::days(INVITE_GIVE_UP_DAYS) {
                    continue;
                }
                credit = false;
            }
        }
        // Lo último, porque es una llamada a Discord.
        if credit {
            credit = still_member(bot, g, user).await?;
        }
        let week = tagbot_core::storage::isoformat(now - TimeDelta::days(7));
        let worker = state.clone();
        let today = lima(now).to_string();
        tokio::task::spawn_blocking(move || {
            worker.store.transaction(|tx| {
                let ok = credit && tx.event_credited_since(g, inviter, &week)? < INVITES_PER_WEEK;
                tx.event_settle(g, user, inviter, ok.then_some(today.as_str()))
            })
        })
        .await??;
        tracing::info!(
            "Evento: invitación de {inviter} a {user} {}",
            if credit { "revisada" } else { "descartada" }
        );
    }
    Ok(())
}

/// Sortea entre todos los boletos, sin quienes ya se descartaron al verificar.
pub(crate) async fn draw(
    bot: &Bot,
    state: &Arc<App>,
    e: &TokenEvent,
    mut excluded: Vec<u64>,
) -> Result<Draw> {
    let (g, (from, to)) = (e.guild, days(e));
    let worker = state.clone();
    let totals = tokio::task::spawn_blocking(move || {
        worker.store.event_totals(g, &from, &to, INVITE_TICKETS)
    })
    .await??;
    let mut result = Draw::default();
    for _ in 0..20 {
        let pool: Vec<_> = totals
            .iter()
            .filter(|(u, t)| {
                *t > 0
                    && !excluded.contains(u)
                    && !state.config.ai_admins.contains(u)
                    && old_enough(*u, e.start)
            })
            .collect();
        let total: i64 = pool.iter().map(|(_, t)| t).sum();
        result = Draw {
            total,
            ..Draw::default()
        };
        let Some(mut pick) = random::below(total.max(0) as u64).map(|x| x as i64) else {
            break;
        };
        let Some(&&(winner, tickets)) = pool.iter().find(|(_, t)| {
            if pick < *t {
                return true;
            }
            pick -= t;
            false
        }) else {
            break;
        };
        // Quien ya no está en el servidor no puede cobrar: se sortea otra vez.
        if !still_member(bot, g, winner).await.unwrap_or(true) {
            excluded.push(winner);
            continue;
        }
        result.winner_id = Some(winner);
        result.tickets = tickets;
        break;
    }
    result.excluded = excluded
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    result.drawn = Some(tagbot_core::storage::isoformat(Utc::now()));
    let worker = state.clone();
    let saved = result.clone();
    tokio::task::spawn_blocking(move || worker.store.event_set_draw(g, &saved)).await??;
    tracing::info!(
        "Evento: sorteo en {g}: {:?} ({} de {})",
        result.winner_id,
        result.tickets,
        result.total
    );
    Ok(result)
}

fn announcement(d: &Draw) -> Out {
    let text = match d.winner_id {
        Some(w) => {
            let percent = if d.total > 0 {
                100. * d.tickets as f64 / d.total as f64
            } else {
                0.
            };
            format!(
                "Ganó <@{w}> con {} de {} boletos ({percent:.1} %).\n-# Pendiente de verificación.",
                points(d.tickets),
                points(d.total)
            )
        }
        None => "Nadie tenía boletos.".into(),
    };
    let rows = if d.winner_id.is_some() {
        vec![row(vec![button("event:redraw", "Volver a sortear", 2)])]
    } else {
        vec![]
    };
    Out::embed(titled("🎟️ Sorteo del token", &text)).components(rows)
}

/// Solo un admin principal: descarta al ganador actual y sortea otra vez.
async fn redraw(c: Context) -> Result {
    let state = app(&c)?.clone();
    if !state.config.ai_admins.contains(&c.user_id()) {
        c.send_ephemeral(notice("Solo un admin principal puede volver a sortear."))
            .await;
        return Ok(());
    }
    let g = guild(&c)?;
    let Some(e) = state.config.economy.event_in(g).cloned() else {
        return c.defer(false).await;
    };
    c.defer(false).await?;
    let drawing = c.bot.state::<Arc<Drawing>>()?.clone();
    let _turn = drawing.0.lock().await;
    let worker = state.clone();
    let Some(old) = tokio::task::spawn_blocking(move || worker.store.event_draw(g)).await?? else {
        return Ok(());
    };
    let mut excluded: Vec<u64> = old
        .excluded
        .split(',')
        .filter_map(|s| s.parse().ok())
        .collect();
    excluded.extend(old.winner_id);
    tracing::info!(
        "Evento: {} descarta a {:?} y vuelve a sortear",
        c.user_id(),
        old.winner_id
    );
    let d = draw(&c.bot, &state, &e, excluded).await?;
    c.update(announcement(&d)).await?;
    Ok(())
}

/// `review`: revisar también las invitaciones (cada media hora, no cada minuto).
async fn tick(bot: &Bot, review: bool) -> Result {
    let state = bot.state::<Arc<App>>()?.clone();
    let Some(e) = state.config.economy.event.clone() else {
        return Ok(());
    };
    if review {
        settle(bot, &state, &e).await?;
    }
    if Utc::now() < e.end {
        return Ok(());
    }
    let drawing = bot.state::<Arc<Drawing>>()?.clone();
    let _turn = drawing.0.lock().await;
    let worker = state.clone();
    let g = e.guild;
    if tokio::task::spawn_blocking(move || worker.store.event_draw(g))
        .await??
        .is_some()
    {
        return Ok(());
    }
    let d = draw(bot, &state, &e, vec![]).await?;
    let ctx = bot.context(
        "EVENT",
        json!({"guild_id":g.to_string(),"channel_id":e.channel.to_string()}),
    );
    if let Err(err) = ctx.channel_send(e.channel, announcement(&d)).await {
        tracing::warn!(%err, "No se pudo anunciar el sorteo en {}", e.channel);
    }
    Ok(())
}

pub(crate) fn install(b: &mut Builder, state: &Arc<App>) -> Result {
    b.dynamic_item("event:redraw", View::persistent(redraw))?;
    let Some(e) = state.config.economy.event.clone() else {
        return Ok(());
    };
    b.state(Arc::new(Recent::default()));
    b.state(Arc::new(Invites::default()));
    b.state(Arc::new(Drawing::default()));
    let g = e.guild;
    b.listen_if(
        "MESSAGE_CREATE",
        move |m| m["type"] == 7 && id(&m["guild_id"]) == Some(g),
        on_join,
    );
    let started = std::sync::atomic::AtomicBool::new(false);
    b.listen_if(
        "READY",
        move |_| !started.swap(true, std::sync::atomic::Ordering::Relaxed),
        move |ctx| async move {
            // Foto inicial de las invitaciones para poder comparar en la primera entrada.
            match fetch_invites(&ctx.bot, g).await {
                Ok(list) => *ctx.bot.state::<Arc<Invites>>()?.0.lock() = Some(list),
                Err(e) => tracing::warn!(%e, "No se pudieron leer las invitaciones de {g}: hace falta Gestionar servidor"),
            }
            // La tarea de fondo se cancela al apagar el bot y suelta este clon.
            let bot = ctx.bot.clone();
            ctx.bot.background(async move {
                let mut every = tokio::time::interval(Duration::from_secs(60));
                let mut n = 0u64;
                loop {
                    every.tick().await;
                    n = n.wrapping_add(1);
                    if let Err(e) = tick(&bot, n % 30 == 1).await {
                        tracing::warn!(%e, "Fallo en la revisión del evento del token");
                    }
                }
            });
            Ok(())
        },
    );
    Ok(())
}

#[cfg(test)]
pub(crate) async fn tick_now(bot: &Bot) -> Result {
    tick(bot, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_text_counts() {
        assert_eq!(substance("hola qué tal"), Some("hola qué tal".into()));
        for spam in [
            "a",
            "jajaja",
            "<@123> <:kek:456>",
            "https://x.y/z hola",
            "😀 😀 😀",
            "a b c",
        ] {
            assert_eq!(substance(spam), None, "{spam}");
        }
        assert_eq!(substance("HOLA, Mundo!!"), Some("hola mundo".into()));
    }

    #[test]
    fn repeated_messages_do_not_count_twice() {
        let r = Recent::default();
        assert!(r.fresh((1, 2), "hola mundo"));
        assert!(!r.fresh((1, 2), "hola mundo"));
        assert!(r.fresh((1, 3), "hola mundo"));
        for i in 0..REMEMBERED {
            assert!(r.fresh((1, 2), &format!("otro {i}")));
        }
        assert!(r.fresh((1, 2), "hola mundo"));
    }

    #[test]
    fn the_inviter_is_only_known_when_one_invite_grew_by_one() {
        let before = HashMap::from([("a".to_owned(), (7, 3)), ("b".to_owned(), (8, 0))]);
        let mut after = before.clone();
        after.insert("a".into(), (7, 4));
        assert_eq!(inviter_of(&before, &after), Some(7));
        after.insert("b".into(), (8, 1));
        assert_eq!(inviter_of(&before, &after), None);
        let fresh = HashMap::from([("c".to_owned(), (9, 1))]);
        assert_eq!(inviter_of(&before, &fresh), Some(9));
        let two = HashMap::from([("c".to_owned(), (9, 2))]);
        assert_eq!(inviter_of(&before, &two), None);
    }

    #[test]
    fn young_accounts_are_out() {
        // Un snowflake de hoy frente a uno de 2016.
        let now = Utc::now();
        let today = ((now.timestamp_millis() - DISCORD_EPOCH_MS) as u64) << 22;
        assert!(!old_enough(today, now));
        assert!(old_enough(123456789012345678, now));
    }
}
