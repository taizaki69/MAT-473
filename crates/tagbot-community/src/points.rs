//! Rachas, perfiles y pagos de tagbot/points.py.
use crate::{arg, blocking, guild, menu, reply_view, shop, titled};
use crate::{event, pot, random, tokens};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::America::Lima;
use parking_lot::RwLock;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};
use tagbot_app::{App, Currency, DEFAULT_GOAL, app, find_person, parse_goal};
use tagbot_core::{
    Store, StoreError, StoreResult,
    storage::{Access, Tegc},
};
use tagbot_discord::{
    Bot, Builder, Command, Context, Error, Guild, Out, Result, Value, id, json,
    messages::{code, notice, success},
    ui::{button, row, user_select},
};
mod filter;
pub(crate) use filter::{COOLDOWN, space};
use filter::{Filter, command_word};

pub(crate) const MESSAGE_CAP: i64 = 60;

#[derive(Clone)]
pub(crate) struct Coin {
    pub text: String,
    pub emoji: Value,
    /// El nombre de la moneda en este servidor (TEGCpoints si no se configuró otro).
    pub name: String,
}

fn find_coin(emojis: &Value, wanted: &str) -> Option<Coin> {
    emojis.as_array()?.iter().find_map(|e| {
        let name = e["name"].as_str()?;
        if !name.eq_ignore_ascii_case(wanted) || e["available"] == false {
            return None;
        }
        let id = id(&e["id"])?;
        let animated = e["animated"] == true;
        let a = if animated { "a" } else { "" };
        Some(Coin {
            text: format!("<{a}:{name}:{id}>"),
            emoji: json!({"name":name,"id":id.to_string(),"animated":animated}),
            name: String::new(),
        })
    })
}

// La caché general recibe GUILD_CREATE pero no GUILD_EMOJIS_UPDATE.
// Una nueva instancia del servidor invalida la actualización anterior.
type GuildCoin = (Weak<Guild>, Option<Coin>);
#[derive(Default)]
struct EmojiUpdates(RwLock<HashMap<u64, GuildCoin>>);

fn currency(bot: &Bot, g: u64) -> Currency {
    bot.try_state::<Arc<App>>()
        .map(|s| s.config.economy.currency(g))
        .unwrap_or_default()
}

pub(crate) fn coin(bot: &Bot, g: u64) -> Coin {
    let currency = currency(bot, g);
    let updates = bot.try_state::<EmojiUpdates>().map(|x| x.0.read());
    let lookup = |guild: Arc<Guild>| {
        if let Some((weak, coin)) = updates.as_ref().and_then(|m| m.get(&guild.id))
            && weak.ptr_eq(&Arc::downgrade(&guild))
        {
            return coin.clone();
        }
        find_coin(&guild.info()["emojis"], &currency.emoji)
    };
    // Las actualizaciones guardan el emoji de la moneda del servidor que cambió.
    // Al buscarlo en otro servidor hay que comprobar que es el mismo nombre.
    let same = |c: &Coin| {
        c.emoji["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(&currency.emoji))
    };
    let mut coin = bot
        .cache()
        .guild(g)
        .and_then(&lookup)
        .or_else(|| {
            bot.cache()
                .guilds()
                .into_iter()
                .filter(|x| x.id != g)
                .find_map(|x| lookup(x).filter(same))
        })
        .unwrap_or_else(|| Coin {
            text: "🪙".into(),
            emoji: json!({"name":"🪙"}),
            name: String::new(),
        });
    coin.name = currency.name;
    coin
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
            ctx.bot.state::<EmojiUpdates>()?.0.write().insert(
                g.id,
                (
                    Arc::downgrade(&g),
                    find_coin(&ctx.raw["emojis"], &currency(&ctx.bot, g.id).emoji),
                ),
            );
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
/// Lo que pasó con un mensaje que cuenta para la racha.
#[derive(Debug, Default)]
pub(crate) struct Counted {
    award: Option<Award>,
    /// Le salió un token (solo en los servidores de TOKEN_GUILD_IDS).
    pub token: bool,
}

#[cfg(test)]
fn count(state: &App, g: u64, u: u64, now: DateTime<Utc>) -> StoreResult<Option<Award>> {
    Ok(tally(state, g, u, now, false)?.award)
}
/// `spin`: el mensaje ya pasó los filtros del evento y suma un boleto.
fn tally(state: &App, g: u64, u: u64, now: DateTime<Utc>, spin: bool) -> StoreResult<Counted> {
    let day = now.with_timezone(&Lima).date_naive();
    let iso = day.to_string();
    let economy = &state.config.economy;
    state.store.transaction(|tx| {
        let p = tx.tegc(g, u)?;
        let factor = if p.boost_until > timestamp(now) { 2 } else { 1 };
        let (sent, _) = tx.tegc_message(g, u, &iso, factor, MESSAGE_CAP)?;
        if spin {
            tx.event_spin(g, u, &iso, event::MESSAGE_CAP)?;
        }
        let token = economy.tokens_in(g) && random::one_in(tokens::MESSAGE_ODDS);
        if token {
            tx.token_add(g, u, 1, 0)?;
        }
        // No volver a adquirir la conexión con App::goal dentro de la transacción.
        // Dos trabajadores pueden llegar en orden inverso al cruzar medianoche.
        // Contar el mensaje en su día sin retroceder la racha ni repetir premios.
        if p.last_day.as_ref().is_some_and(|last| last >= &iso)
            || sent
                < i64::from(
                    parse_goal(&tx.setting(g, "streak_goal", "10")?).unwrap_or(DEFAULT_GOAL),
                )
        {
            return Ok(Counted { award: None, token });
        }
        let (streak, used) = advance(&p, day)?;
        // Una racha que se rompe se guarda unos días por si el bote la salva.
        if streak == 1
            && p.streak > 1
            && let Some(last) = p
                .last_day
                .as_deref()
                .and_then(|d| d.parse::<NaiveDate>().ok())
            && let Some(lost) = last.succ_opt()
        {
            tx.tegc_lost_set(g, u, p.streak, &lost.to_string())?;
        }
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
        if economy.pot_guild(g) {
            tx.pot_add(g, u, pot::PER_GOAL, "meta diaria")?;
        }
        Ok(Counted {
            award: Some(Award {
                streak,
                used,
                reward,
                bonus,
                balance,
            }),
            token,
        })
    })
}

/// Cómo «racha salvada» devuelve una racha rota.
pub(crate) enum Rescue {
    /// Todavía no ha vuelto a cumplir la meta: la racha sigue como si ayer la hubiera cumplido.
    Resume,
    /// Ya empezó otra: se suman las dos.
    Join { lost: i64 },
}
/// Si hay una racha rota en los últimos 7 días que se pueda devolver.
pub(crate) fn rescue(
    p: &Tegc,
    lost: Option<(i64, String)>,
    day: NaiveDate,
) -> StoreResult<Option<Rescue>> {
    let live = live_streak(p, day)?;
    if live == 0 && p.streak > 0 && gap(p, day)?.is_some_and(|d| d <= 8) {
        return Ok(Some(Rescue::Resume));
    }
    if live > 0
        && let Some((n, broke)) = lost
        && n > 0
        && let Ok(broke) = broke.parse::<NaiveDate>()
        && (day - broke).num_days() <= 7
    {
        return Ok(Some(Rescue::Join { lost: n }));
    }
    Ok(None)
}
impl Rescue {
    /// Devuelve la racha que queda.
    pub(crate) fn apply(
        &self,
        tx: &Store<impl Access>,
        g: u64,
        u: u64,
        p: &Tegc,
        day: NaiveDate,
    ) -> StoreResult<i64> {
        match self {
            Rescue::Resume => {
                let yesterday = day.pred_opt().ok_or(StoreError::Date)?;
                tx.tegc_set(g, u, &[("last_day", &yesterday.to_string())])?;
                Ok(p.streak)
            }
            Rescue::Join { lost } => {
                let streak = lost.saturating_add(live_streak(p, day)?);
                tx.tegc_set(g, u, &[("streak", &streak), ("best", &p.best.max(streak))])?;
                tx.tegc_lost_clear(g, u)?;
                Ok(streak)
            }
        }
    }
}

impl Award {
    fn announcement(&self, u: u64, coin: &Coin) -> Option<String> {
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
                "+{} {} (meta {reward} + hito {})",
                points(reward + bonus),
                coin.name,
                points(bonus)
            ));
        }
        if used != 0 {
            let plural = if used > 1 { "es" } else { "" };
            lines.push(format!(
                "🧊 <@{u}> usó {used} protector{plural} y su racha sigue: {streak} días."
            ));
        }
        lines.push(format!("-# {} {} en total", coin.text, points(balance)));
        Some(lines.join("\n"))
    }
}
async fn on_message(ctx: &Context) -> Result {
    let (g, u) = (guild(ctx)?, ctx.user_id());
    // Fijar el día antes de esperar al pool. Incluso un índice puede esperar
    // a una copia de seguridad o al COMMIT de otro escritor.
    let now = Utc::now();
    let spin = event::eligible(ctx, now);
    let counted = blocking(ctx, move |s| tally(s, g, u, now, spin)).await?;
    if counted.token {
        tracing::info!("Token para {u} en {g} (mensaje)");
        tokens::announce(ctx, ctx.channel_id(), u).await;
    }
    let Some(a) = counted.award else {
        return Ok(());
    };
    tracing::info!(
        "Racha de {u} en {g}: {} días (+{})",
        a.streak,
        a.reward + a.bonus
    );
    if let Some(m) = ctx.message_id() {
        let _ = ctx.bot.rest().react(ctx.channel_id(), m, "🔥", None).await;
    }
    if let Some(text) = a.announcement(u, &coin(&ctx.bot, g))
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
struct Card {
    embed: Value,
    tokens: i64,
    locks: i64,
}
fn card(ctx: &Context, user: &Value, member: &Value) -> Result<Card> {
    let (g, u) = (guild(ctx)?, id(&user["id"]).ok_or(Error::Input)?);
    let state = app(ctx)?;
    let day = today();
    let iso = day.to_string();
    let p = state.store.tegc(g, u)?;
    let goal = i64::from(state.goal(g)?);
    let sent = state.store.tegc_today(g, u, &iso)?.min(goal);
    let streak = live_streak(&p, day)?;
    let done = p.last_day.as_ref() == Some(&iso);
    let now = Utc::now();
    let pot = state.store.pot(g)?;
    let mut title = format!("🔥 {}", display(user, member));
    if !p.title.is_empty() {
        title.push_str(&format!(" · «{}»", p.title))
    }
    if pot.star_id == Some(u) && pot.star_until > timestamp(now) {
        title.push_str(" · 🌟")
    }
    let plural = if streak == 1 { "" } else { "s" };
    let check = if done { " ✅" } else { "" };
    let mut lines = vec![
        format!("Racha: **{streak} día{plural}** · mejor {}", p.best),
        format!("Hoy: {} {sent}/{goal}{check}", bar(sent, goal)),
        {
            let c = coin(&ctx.bot, g);
            format!("{} {} {}", c.text, points(p.balance), c.name)
        },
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
    if p.boost_until > timestamp(now) {
        extras.push(format!(
            "⚡ doble puntos hasta <t:{}:t>",
            p.boost_until as i64
        ))
    }
    let (tokens, locks) = state.store.tokens(g, u)?;
    if tokens != 0 {
        extras.push(format!(
            "🎟️ {tokens} token{}",
            if tokens > 1 { "s" } else { "" }
        ))
    }
    if locks != 0 {
        extras.push(format!(
            "🎁 {locks} lock{} de caja",
            if locks > 1 { "s" } else { "" }
        ))
    }
    if !extras.is_empty() {
        lines.push(extras.join(" · "))
    }
    if let Some(e) = state.config.economy.event_in(g)
        && e.start <= now
        && now < e.end
    {
        let n = event::tickets(state, e, u)?;
        lines.push(format!(
            "🎟️ {} boleto{} para el sorteo del token (<t:{}:R>)",
            points(n),
            if n == 1 { "" } else { "s" },
            e.end.timestamp()
        ))
    }
    if !done && streak != 0 {
        lines.push(format!(
            "-# Faltan {} mensajes hoy para mantener la racha.",
            goal - sent
        ))
    } else if !done && p.streak != 0 {
        lines.push("-# La racha se rompió. Cumple la meta hoy para empezar otra.".into())
    }
    Ok(Card {
        embed: titled(&title, &lines.join("\n")),
        tokens,
        locks,
    })
}
fn card_out(card: Card, picking: bool) -> Out {
    let mut buttons = vec![];
    if card.tokens > 0 {
        let mut b = button("token:open", "Abrir token", 1);
        b["emoji"] = json!({"name":"🎟️"});
        buttons.push(b);
    }
    if card.locks > 0 {
        let mut b = button("token:lock", "Usar lock", 2);
        b["emoji"] = json!({"name":"🎁"});
        buttons.push(b);
    }
    let mut rows = vec![];
    if !buttons.is_empty() {
        rows.push(row(buttons));
    }
    if picking && card.locks > 0 {
        let mut picker = user_select("token:target");
        picker["placeholder"] = json!("¿A quién le pones el uwulock?");
        rows.push(row(vec![picker]));
    }
    Out::embed(card.embed).components(rows)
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
    let own = id(&user["id"]) == Some(ctx.user_id());
    let c = card(&ctx, user, member)?;
    if !own || (c.tokens == 0 && c.locks == 0) {
        return reply(&ctx, c.embed).await;
    }
    // Los botones de tokens solo salen en tu propio perfil.
    let cmd = code(&format!("{}perfil", ctx.bot.prefix()));
    let mut view = menu(
        &ctx,
        format!("Este perfil es de otra persona. Abre el tuyo con {cmd}."),
    );
    for key in ["token:open", "token:lock", "token:target"] {
        let original = ctx.clone();
        view = view.item(key, move |c| token_click(c, original.clone()));
    }
    reply_view(&ctx, card_out(c, false), view).await
}
async fn token_click(c: Context, original: Context) -> Result {
    let user = original.author();
    let member = &original.raw["member"];
    let mut picking = false;
    match c.custom_id() {
        "token:open" => {
            if tokens::open_click(&c).await?.is_none() {
                c.send_ephemeral(notice("No te quedan tokens.")).await;
                return Ok(());
            }
        }
        "token:lock" => picking = true,
        "token:target" => {
            let target = c.values().first().and_then(id).ok_or(Error::Input)?;
            let data = &c.raw["data"]["resolved"]["users"][target.to_string()];
            if id(&data["id"]) != Some(target) {
                return Err(Error::Input);
            }
            let (spent, mut embed) = shop::box_lock(&c, target, data["bot"] == true).await?;
            if !spent {
                c.send(Out::embed(embed).ephemeral()).await?;
                return Ok(());
            }
            embed["author"] = json!({"name":display(user, member)});
            if c.channel_send(c.channel_id(), Out::embed(embed))
                .await
                .is_err()
            {
                tracing::warn!("No se pudo anunciar un lock de caja en {}", c.channel_id());
            }
        }
        _ => return c.defer(false).await,
    }
    c.update(card_out(card(&original, user, member)?, picking))
        .await?;
    Ok(())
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
        let c = coin(&ctx.bot, g);
        success(
            "Pagado",
            &format!("{} {} {} para <@{to}>.", c.text, points(q), c.name),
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
    let c = coin(&ctx.bot, g);
    reply(
        &ctx,
        success(
            &format!("{verb} {} {}", points(delta.abs()), c.name),
            &format!("<@{to}> tiene ahora {} {}.", c.text, points(balance)),
        ),
    )
    .await
}

#[cfg(test)]
#[path = "points_tests.rs"]
mod tests;
