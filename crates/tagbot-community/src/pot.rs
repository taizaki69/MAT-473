//! KHCOIN, el bote común: crece con cada meta cumplida y con donaciones, y lo que
//! compra se decide votando en un canal. Solo existe en el servidor de POT_GUILD_ID.
use crate::{
    acquire, blocking, guild,
    points::{coin, points, rescue, timestamp, today},
    titled,
};
use chrono::{TimeDelta, Utc};
use std::{sync::Arc, time::Duration};
use tagbot_app::{App, app};
use tagbot_core::{Store, StoreResult, storage::Access, storage::Proposal};
use tagbot_discord::{
    Bot, Builder, Context, Error, Out, Result, Value, id, json,
    messages::{failure, notice, success},
    ui::{View, button, row, select, text_input, user_select},
};
use tokio::sync::Mutex;

/// Lo que suma al bote cada meta diaria cumplida.
pub(crate) const PER_GOAL: i64 = 10;
const VOTE_SECONDS: f64 = 86400.;
const MIN_VOTES: i64 = 5;
/// Días con la meta cumplida que hacen falta para proponer o votar (frena las cuentas nuevas).
const VOTER_DAYS: i64 = 3;
const MAX_SHIELDS: i64 = 3;

pub(crate) struct Buy {
    pub key: &'static str,
    pub emoji: &'static str,
    pub name: &'static str,
    pub price: i64,
    pub description: &'static str,
    /// Necesita elegir a una persona.
    pub person: bool,
}
pub(crate) const BUYS: &[Buy] = &[
    Buy {
        key: "escudos",
        emoji: "🛡️",
        name: "Escudo para todos",
        price: 4000,
        description: "un escudo más para quien cumplió la meta esta semana (hasta 3)",
        person: false,
    },
    Buy {
        key: "persona",
        emoji: "🌟",
        name: "Persona de la semana",
        price: 2000,
        description: "una estrella junto a su nombre en el perfil y en ,top durante 7 días",
        person: true,
    },
    Buy {
        key: "rebajas",
        emoji: "🏷️",
        name: "Rebajas",
        price: 3000,
        description: "toda la tienda a mitad de precio durante 24 horas",
        person: false,
    },
    Buy {
        key: "racha",
        emoji: "🔥",
        name: "Racha salvada",
        price: 1500,
        description: "devuelve una racha que se rompió en los últimos 7 días",
        person: true,
    },
];
fn buy(key: &str) -> Option<&'static Buy> {
    BUYS.iter().find(|b| b.key == key)
}

pub(crate) fn open_button() -> Value {
    let mut b = button("pot:open", "Bote KHCOIN", 2);
    b["emoji"] = json!({"name":"🏦"});
    b
}

fn voter(s: &App, g: u64, u: u64) -> StoreResult<bool> {
    Ok(s.store.goal_days(g, u, i64::from(s.goal(g)?))? >= VOTER_DAYS)
}

fn jump(g: u64, p: &Proposal) -> String {
    match (p.channel_id, p.message_id) {
        (Some(c), Some(m)) => format!(" · https://discord.com/channels/{g}/{c}/{m}"),
        _ => String::new(),
    }
}

fn describe(b: &Buy, target: Option<u64>) -> String {
    match target {
        Some(t) => format!("{} {} para <@{t}>", b.emoji, b.name),
        None => format!("{} {}", b.emoji, b.name),
    }
}

#[derive(Clone, Default)]
struct Panel {
    item: Option<&'static Buy>,
    person: Option<u64>,
}
impl Panel {
    fn render(&self, ctx: &Context) -> Result<Out> {
        let g = guild(ctx)?;
        let state = app(ctx)?;
        let channel = state.config.economy.pot.map(|(_, c)| c).unwrap_or_default();
        let pot = state.store.pot(g)?;
        let now = timestamp(Utc::now());
        let c = coin(&ctx.bot, g);
        let mut lines = vec![format!(
            "En el bote: {} {} {}",
            c.text,
            points(pot.balance),
            c.name
        )];
        if pot.sale_until > now {
            lines.push(format!("🏷️ Rebajas hasta <t:{}:R>", pot.sale_until as i64))
        }
        if let Some(star) = pot.star_id.filter(|_| pot.star_until > now) {
            lines.push(format!(
                "🌟 Persona de la semana: <@{star}> hasta <t:{}:R>",
                pot.star_until as i64
            ))
        }
        let open = state.store.pot_open(g)?;
        if !open.is_empty() {
            lines.push(String::new());
            lines.push("Votaciones abiertas:".into());
            for p in &open {
                if let Some(b) = buy(&p.item) {
                    lines.push(format!(
                        "{} · cierra <t:{}:R>{}",
                        describe(b, p.target_id),
                        p.closes as i64,
                        jump(g, p)
                    ))
                }
            }
        }
        lines.push(String::new());
        for b in BUYS {
            lines.push(format!(
                "{} **{}** · {} {}\n-# {}",
                b.emoji,
                b.name,
                c.text,
                points(b.price),
                b.description
            ))
        }
        lines.push(format!(
            "\n-# Cada meta diaria cumplida suma {PER_GOAL}. Se vota 24 h en <#{channel}>: hacen falta {MIN_VOTES} votos y un 60 % a favor."
        ));
        let options = BUYS
            .iter()
            .map(|b| {
                json!({"label":format!("{} · {}",b.name,points(b.price)),"value":b.key,
                "emoji":{"name":b.emoji},"default":self.item.is_some_and(|i|i.key==b.key)})
            })
            .collect();
        let mut menu = select("pot:item", options);
        menu["placeholder"] = json!("¿Qué propones comprar?");
        let mut rows = vec![row(vec![menu])];
        if self.item.is_some_and(|b| b.person) {
            let mut picker = user_select("pot:person");
            picker["placeholder"] = json!("¿Para quién?");
            if let Some(p) = self.person {
                picker["default_values"] = json!([{"id":p.to_string(),"type":"user"}]);
            }
            rows.push(row(vec![picker]));
        }
        let mut propose = button("pot:propose", "Proponer", 3);
        propose["disabled"] = json!(match self.item {
            None => true,
            Some(b) => (b.person && self.person.is_none()) || pot.balance < b.price,
        });
        let mut donate = button("pot:donate", "Donar", 1);
        donate["emoji"] = json!({"name":"💝"});
        rows.push(row(vec![propose, donate]));
        Ok(Out::embed(titled("🏦 KHCOIN · bote común", &lines.join("\n"))).components(rows))
    }
}

/// Lo que hay que comprobar al proponer y otra vez al cerrar la votación.
fn check_target(
    tx: &Store<impl Access>,
    g: u64,
    b: &Buy,
    target: Option<u64>,
) -> StoreResult<Option<&'static str>> {
    if b.key == "racha" {
        let Some(t) = target else {
            return Ok(Some("Elige a quién."));
        };
        if rescue(&tx.tegc(g, t)?, tx.tegc_lost(g, t)?, today())?.is_none() {
            return Ok(Some(
                "Esa persona no tiene una racha rota en los últimos 7 días.",
            ));
        }
    }
    Ok(None)
}

async fn propose(c: &Context, panel: &Panel) -> Result<Option<Value>> {
    let Some(b) = panel.item else {
        return Ok(None);
    };
    let (g, u) = (guild(c)?, c.user_id());
    let state = app(c)?;
    let Some((_, channel)) = state.config.economy.pot else {
        return Ok(None);
    };
    let target = if b.person { panel.person } else { None };
    if b.person && target.is_none() {
        return Ok(None);
    }
    let closes = timestamp(Utc::now()) + VOTE_SECONDS;
    let created = blocking(c, move |s| {
        if !voter(s, g, u)? {
            return Ok(Err(format!(
                "Para proponer hace falta haber cumplido la meta {VOTER_DAYS} días."
            )));
        }
        s.store.transaction(|tx| {
            if tx.pot(g)?.balance < b.price {
                return Ok(Err("El bote no llega para eso.".to_owned()));
            }
            if let Some(why) = check_target(tx, g, b, target)? {
                return Ok(Err(why.to_owned()));
            }
            Ok(
                match tx.pot_propose(g, b.key, target, u, b.price, closes)? {
                    Some(id) => Ok(id),
                    None => Err("Ya hay una votación abierta para eso.".to_owned()),
                },
            )
        })
    })
    .await?;
    let pid = match created {
        Ok(pid) => pid,
        Err(why) => return Ok(Some(notice(&why))),
    };
    let coin = coin(&c.bot, g);
    let out = ballot(b, target, u, b.price, closes, &coin.text, (0, 0), None, pid);
    let sent = match c.channel_send(channel, out).await {
        Ok(m) => m,
        Err(e) => {
            blocking(c, move |s| s.store.pot_discard(pid)).await?;
            tracing::warn!(%e, "No se pudo publicar una propuesta del bote en {channel}");
            return Ok(Some(failure("No pude publicar la votación.", None)));
        }
    };
    if let Some(m) = id(&sent["id"]) {
        blocking(c, move |s| s.store.pot_attach(pid, channel, m)).await?;
    }
    tracing::info!("Propuesta {pid} del bote en {g}: {} por {u}", b.key);
    Ok(None)
}

/// El mensaje de una votación. `result` lo cierra y le quita los botones.
#[allow(clippy::too_many_arguments)]
fn ballot(
    b: &Buy,
    target: Option<u64>,
    proposer: u64,
    price: i64,
    closes: f64,
    money: &str,
    (yes, no): (i64, i64),
    result: Option<&str>,
    pid: i64,
) -> Out {
    let mut text = format!(
        "<@{proposer}> propone {} por {money} {} del bote.\n-# {}",
        describe(b, target),
        points(price),
        b.description
    );
    match result {
        Some(r) => text.push_str(&format!("\n\n{r}")),
        None => text.push_str(&format!("\n\nCierra <t:{}:R>.", closes as i64)),
    }
    let mut embed = titled(&format!("🗳️ {}", b.name), &text);
    embed["footer"] = json!({"text":format!("✅ {yes} · ❌ {no}")});
    let rows = if result.is_some() {
        vec![]
    } else {
        let mut si = button(&format!("pot:vote:{pid}:si"), "A favor", 3);
        si["emoji"] = json!({"name":"✅"});
        let mut nope = button(&format!("pot:vote:{pid}:no"), "En contra", 4);
        nope["emoji"] = json!({"name":"❌"});
        vec![row(vec![si, nope])]
    };
    Out::embed(embed).components(rows)
}

async fn vote(c: Context) -> Result {
    let pid: i64 = c.args["id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or(Error::Input)?;
    let yes = c.args["v"] == "si";
    let (g, u) = (guild(&c)?, c.user_id());
    let now = timestamp(Utc::now());
    let result = blocking(&c, move |s| {
        let Some(p) = s.store.pot_proposal(pid)? else {
            return Ok(Err("Esta votación ya no existe."));
        };
        if p.guild_id != g {
            return Ok(Err("Esta votación ya no existe."));
        }
        if !voter(s, g, u)? {
            return Ok(Err("Para votar hace falta haber cumplido la meta 3 días."));
        }
        Ok(match s.store.pot_vote(pid, u, yes, now)? {
            Some(tally) => Ok((p, tally)),
            None => Err("Esta votación ya cerró."),
        })
    })
    .await?;
    let (p, tally) = match result {
        Ok(x) => x,
        Err(why) => {
            c.send_ephemeral(notice(why)).await;
            return Ok(());
        }
    };
    let Some(b) = buy(&p.item) else {
        return c.defer(false).await;
    };
    let money = coin(&c.bot, g).text;
    c.update(ballot(
        b,
        p.target_id,
        p.proposer,
        p.price,
        p.closes,
        &money,
        tally,
        None,
        pid,
    ))
    .await?;
    Ok(())
}

async fn click(c: Context, model: Arc<Mutex<Panel>>) -> Result {
    let mut guard = acquire(&c, &model).await?;
    let mut next = guard.clone();
    match c.custom_id() {
        "pot:item" => {
            next.item = Some(
                c.values()
                    .first()
                    .and_then(Value::as_str)
                    .and_then(buy)
                    .ok_or(Error::Input)?,
            );
            next.person = None;
        }
        "pot:person" => {
            let user = c.values().first().and_then(id).ok_or(Error::Input)?;
            let data = &c.raw["data"]["resolved"]["users"][user.to_string()];
            if id(&data["id"]) != Some(user) {
                return Err(Error::Input);
            }
            if data["bot"] == true {
                c.send_ephemeral(notice("Los bots no tienen racha ni perfil."))
                    .await;
                return Ok(());
            }
            next.person = Some(user);
        }
        "pot:propose" => {
            if let Some(why) = propose(&c, &next).await? {
                c.send_ephemeral(why).await;
                return Ok(());
            }
            next = Panel::default();
        }
        "pot:donate" => {
            if c.responded().await {
                return Ok(());
            }
            drop(guard);
            let weak = Arc::downgrade(&model);
            let mut input = text_input("amount", "Cantidad", false);
            input["max_length"] = json!(9);
            input["placeholder"] = json!("100");
            return c
                .open_modal(
                    "Donar al bote",
                    vec![input],
                    Duration::from_secs(900),
                    move |submit| {
                        let model = weak.upgrade();
                        async move { donate(submit, model).await }
                    },
                )
                .await;
        }
        _ => return c.defer(false).await,
    }
    c.update(next.render(&c)?).await?;
    *guard = next;
    Ok(())
}

async fn donate(submit: Context, model: Option<Arc<Mutex<Panel>>>) -> Result {
    let raw = submit
        .input("amount")
        .unwrap_or_default()
        .trim()
        .replace(['.', ',', '_'], "");
    let Some(amount) = raw
        .parse::<i64>()
        .ok()
        .filter(|n| (1..=10_000_000).contains(n))
    else {
        submit
            .send_ephemeral(notice("Escribe una cantidad entera, como 100."))
            .await;
        return Ok(());
    };
    let (g, u) = (guild(&submit)?, submit.user_id());
    let Some(total) = blocking(&submit, move |s| s.store.pot_donate(g, u, amount)).await? else {
        submit.send_ephemeral(notice("No te llega.")).await;
        return Ok(());
    };
    tracing::info!("{u} donó {amount} al bote de {g}");
    let c = coin(&submit.bot, g);
    match model {
        Some(model) => {
            let panel = model.lock().await.clone();
            submit.update(panel.render(&submit)?).await?;
        }
        None => submit.defer(false).await?,
    }
    let text = format!(
        "💝 <@{u}> donó {} {} al bote. Ahora hay {} {}.",
        c.text,
        points(amount),
        c.text,
        points(total)
    );
    if submit
        .channel_send(submit.channel_id(), Out::embed(notice(&text)))
        .await
        .is_err()
    {
        tracing::warn!(
            "No se pudo anunciar una donación en {}",
            submit.channel_id()
        );
    }
    Ok(())
}

/// Abre el panel del bote, privado, desde la tienda.
pub(crate) async fn open(ctx: Context) -> Result {
    let g = guild(&ctx)?;
    if !app(&ctx)?.config.economy.pot_guild(g) {
        return ctx.defer(false).await;
    }
    let model = Arc::new(Mutex::new(Panel::default()));
    let out = model.lock().await.render(&ctx)?;
    let message = ctx.send(out.ephemeral()).await?;
    let mid = id(&message["id"]).ok_or(Error::Http(0, 0))?;
    let expiring = ctx.clone();
    let mut view = crate::private_view(&ctx)
        .on_timeout(move |_, _| {
            let c = expiring.clone();
            async move {
                c.edit_original(Out::default().components(vec![])).await?;
                Ok(())
            }
        })
        .on_error(|c, e| async move {
            tracing::error!(%e, "Error en el bote");
            c.send_ephemeral(failure(
                "No se pudo completar. Abre el bote otra vez.",
                None,
            ))
            .await;
            Ok(())
        });
    for key in ["pot:item", "pot:person", "pot:propose", "pot:donate"] {
        let model = model.clone();
        view = view.item(key, move |c| click(c, model.clone()));
    }
    ctx.bot.attach(mid, view);
    Ok(())
}

/// Lo que hizo una compra aprobada, para anunciarlo.
fn apply(
    tx: &Store<impl Access>,
    g: u64,
    b: &Buy,
    target: Option<u64>,
    goal: i64,
) -> StoreResult<Option<String>> {
    let now = timestamp(Utc::now());
    Ok(Some(match b.key {
        "escudos" => {
            let since = (today() - TimeDelta::days(6)).to_string();
            let mut given = 0;
            for u in tx.active_since(g, &since, goal)? {
                let shields = tx.tegc(g, u)?.shields;
                if shields < MAX_SHIELDS {
                    tx.tegc_set(g, u, &[("shields", &(shields + 1))])?;
                    given += 1;
                }
            }
            format!("🛡️ {given} personas tienen un escudo más.")
        }
        "persona" => {
            let Some(t) = target else { return Ok(None) };
            let until = now + 7. * 86400.;
            tx.pot_star(g, t, until)?;
            format!(
                "🌟 <@{t}> es la persona de la semana hasta <t:{}:f>.",
                until as i64
            )
        }
        "rebajas" => {
            let until = tx.pot(g)?.sale_until.max(now) + 86400.;
            tx.pot_sale(g, until)?;
            format!(
                "🏷️ Toda la tienda a mitad de precio hasta <t:{}:f>.",
                until as i64
            )
        }
        "racha" => {
            let Some(t) = target else { return Ok(None) };
            let p = tx.tegc(g, t)?;
            let Some(r) = rescue(&p, tx.tegc_lost(g, t)?, today())? else {
                return Ok(None);
            };
            let streak = r.apply(tx, g, t, &p, today())?;
            format!("🔥 <@{t}> recupera su racha: {streak} días.")
        }
        _ => return Ok(None),
    }))
}

/// Cierra las votaciones vencidas: cobra del bote y aplica lo aprobado.
async fn close_due(bot: &Bot) -> Result {
    let Ok(state) = bot.state::<Arc<App>>().map(Arc::clone) else {
        return Ok(());
    };
    let Some((pot_guild, _)) = state.config.economy.pot else {
        return Ok(());
    };
    let now = timestamp(Utc::now());
    let worker = state.clone();
    let due = tokio::task::spawn_blocking(move || worker.store.pot_due(now)).await??;
    for p in due.into_iter().filter(|p| p.guild_id == pot_guild) {
        let Some(b) = buy(&p.item) else {
            continue;
        };
        let worker = state.clone();
        let goal = i64::from(state.goal(p.guild_id)?);
        let (pid, g, target, price) = (p.id, p.guild_id, p.target_id, p.price);
        let decided = tokio::task::spawn_blocking(move || {
            worker.store.transaction(|tx| {
                let (yes, no) = tx.pot_tally(pid)?;
                let votes = yes + no;
                if votes < MIN_VOTES || yes * 5 < votes * 3 {
                    return Ok(tx.pot_finish(pid, "failed")?.then(|| {
                        (
                            (yes, no),
                            format!("❌ No salió: {votes} votos, hacían falta {MIN_VOTES} y un 60 % a favor."),
                        )
                    }));
                }
                if tx.pot(g)?.balance < price {
                    return Ok(tx.pot_finish(pid, "poor")?.then(|| {
                        ((yes, no), "❌ Aprobado, pero el bote ya no llegaba.".to_owned())
                    }));
                }
                let Some(done) = apply(tx, g, b, target, goal)? else {
                    return Ok(tx.pot_finish(pid, "failed")?.then(|| {
                        ((yes, no), "❌ Aprobado, pero ya no se puede hacer.".to_owned())
                    }));
                };
                if !tx.pot_spend(g, price, &format!("compra {} ({pid})", b.key))?
                    || !tx.pot_finish(pid, "passed")?
                {
                    // Otro trabajador la cerró: la transacción se deshace al salir con error.
                    return Err(tagbot_core::StoreError::Date);
                }
                Ok(Some(((yes, no), format!("✅ Aprobado.\n{done}"))))
            })
        })
        .await?;
        let (tally, result) = match decided {
            Ok(Some(x)) => x,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(%e, "No se pudo cerrar la propuesta {pid} del bote");
                continue;
            }
        };
        tracing::info!("Propuesta {pid} del bote cerrada: {result}");
        let (Some(channel), Some(message)) = (p.channel_id, p.message_id) else {
            continue;
        };
        let ctx = bot.context(
            "POT",
            json!({"guild_id":g.to_string(),"channel_id":channel.to_string()}),
        );
        let money = coin(bot, g).text;
        let out = ballot(
            b,
            target,
            p.proposer,
            price,
            p.closes,
            &money,
            tally,
            Some(&result),
            pid,
        );
        if ctx.edit(channel, message, out).await.is_err() {
            tracing::warn!("No se pudo cerrar el mensaje de la propuesta {pid}");
        }
        let embed = if result.starts_with('✅') {
            success(b.name, result.trim_start_matches("✅ Aprobado.\n"))
        } else {
            notice(&format!("{}: {result}", describe(b, target)))
        };
        if ctx.channel_send(channel, Out::embed(embed)).await.is_err() {
            tracing::warn!("No se pudo anunciar el cierre de la propuesta {pid}");
        }
    }
    Ok(())
}

pub(crate) fn install(b: &mut Builder, state: &Arc<App>) -> Result {
    b.dynamic_item(
        r"pot:vote:(?P<id>\d{1,18}):(?P<v>si|no)",
        View::persistent(vote),
    )?;
    if state.config.economy.pot.is_none() {
        return Ok(());
    }
    let started = std::sync::atomic::AtomicBool::new(false);
    b.listen_if(
        "READY",
        move |_| !started.swap(true, std::sync::atomic::Ordering::Relaxed),
        |ctx| async move {
            // La tarea de fondo se cancela al apagar el bot y suelta este clon.
            let bot = ctx.bot.clone();
            ctx.bot.background(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(60));
                loop {
                    tick.tick().await;
                    if let Err(e) = close_due(&bot).await {
                        tracing::warn!(%e, "No se pudieron cerrar las votaciones del bote");
                    }
                }
            });
            Ok(())
        },
    );
    Ok(())
}

#[cfg(test)]
pub(crate) async fn close_now(bot: &Bot) -> Result {
    close_due(bot).await
}
