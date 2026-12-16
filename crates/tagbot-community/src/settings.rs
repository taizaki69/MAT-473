//! Panel de ajustes y uso de IA de tagbot/settings.py.
use crate::{acquire, blocking, guild, points::points, reply_view, space, titled};
use std::sync::Arc;
use tagbot_app::{
    App, app, parse_goal,
    views::{is_manager, owned_view, text_modal},
};
use tagbot_core::TagError;
use tagbot_discord::{
    Context, Error, Out, Result, id, json,
    messages::{code, information, notice},
    ui::{button, channel_select, row},
};
use tokio::sync::Mutex;

// isdecimal() acepta además de ASCII todos los bloques Nd de Unicode.
// Discord entrega texto, pero el ajuste persistido siempre usa dígitos ASCII.
fn modal_goal(text: &str) -> Option<u16> {
    use unicode_general_category::{GeneralCategory::DecimalNumber, get_general_category};
    let text = text.trim_matches(space);
    if text.is_ascii() {
        return parse_goal(text);
    }
    if text.chars().count() > 3 {
        return None;
    }
    let mut digits = String::with_capacity(3);
    for c in text.chars() {
        if get_general_category(c) != DecimalNumber {
            return None;
        }
        // Cada serie Nd contiene uno o varios juegos contiguos del 0 al 9.
        let mut first = c as u32;
        while char::from_u32(first - 1)
            .is_some_and(|prev| get_general_category(prev) == DecimalNumber)
        {
            first -= 1;
        }
        digits.push(char::from_digit((c as u32 - first) % 10, 10)?);
    }
    parse_goal(&digits)
}

struct Panel {
    guild: u64,
    ai: bool,
    lock: Mutex<()>,
}
impl Panel {
    async fn allowed(&self, c: &Context) -> Result<bool> {
        if c.guild_id() == Some(self.guild)
            && (is_manager(c) || (!self.ai && app(c)?.is_bot_admin(c.user_id())?))
        {
            return Ok(true);
        }
        c.send_ephemeral(notice("Ya no tienes permiso para cambiar esto."))
            .await;
        Ok(false)
    }
    fn render(&self, c: &Context) -> Result<Out> {
        let state = app(c)?;
        let g = self.guild;
        let mut lines = vec![];
        let mut buttons = vec![];
        let mut picker = None;
        if self.ai {
            let chat = state.guild_enabled(g)?;
            let images = state.images_enabled_in(g)?;
            for (key, name, on) in [("chat", "chat", chat), ("images", "imágenes", images)] {
                let action = if on { "Apagar" } else { "Encender" };
                buttons.push(button(
                    key,
                    &format!("{action} {name}"),
                    if on { 4 } else { 3 },
                ));
            }
            let channels = state.allowed_channels(g)?;
            let places = if channels.is_empty() {
                "todos los canales".into()
            } else {
                channels
                    .iter()
                    .map(|id| format!("<#{id}>"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            lines.push(format!(
                "💬 Chat con IA: **{}** · {places}",
                if chat { "encendido" } else { "apagado" }
            ));
            lines.push(format!(
                "🎨 Imágenes con IA: **{}**",
                if images { "encendidas" } else { "apagadas" }
            ));
            // Discord rechaza el menú entero si algún canal ya se borró.
            let guild = c.bot.cache().guild(g);
            let defaults = channels
                .into_iter()
                .filter(|&id| guild.as_ref().is_some_and(|x| x.channel(id).is_some()))
                .take(25)
                .map(|id| json!({"id":id.to_string(),"type":"channel"}))
                .collect::<Vec<_>>();
            let mut select = channel_select("channels");
            select["placeholder"] = json!("Canales donde responde la IA (ninguno = todos)");
            select["min_values"] = json!(0);
            select["max_values"] = json!(25);
            select["default_values"] = json!(defaults);
            picker = Some(row(vec![select]));
        }
        buttons.push(button("goal", "Meta de la racha", 2));
        lines.push(format!(
            "🔥 Meta de la racha: **{}** mensajes al día",
            state.goal(g)?
        ));
        let mut rows = vec![row(buttons)];
        rows.extend(picker);
        Ok(Out::embed(titled("⚙️ Ajustes", &lines.join("\n"))).components(rows))
    }
    async fn click(self: Arc<Self>, c: Context, key: &'static str) -> Result {
        let _guard = acquire(&c, &self.lock).await?;
        if !self.allowed(&c).await? {
            return Ok(());
        }
        let g = self.guild;
        if key == "goal" {
            if c.responded().await {
                return Ok(());
            }
            let default = app(&c)?.goal(g)?.to_string();
            let panel = self.clone();
            return text_modal(
                &c,
                "Meta de la racha",
                "Mensajes al día (1 a 500)",
                &default,
                false,
                move |submit, text| {
                    let panel = panel.clone();
                    async move {
                        let _guard = acquire(&submit, &panel.lock).await?;
                        if !panel.allowed(&submit).await? {
                            return Ok(());
                        }
                        let goal = modal_goal(&text).ok_or_else(|| {
                            TagError::new("La meta es un número de mensajes entre 1 y 500.")
                        })?;
                        blocking(&submit, move |s| {
                            s.store.set_setting(g, "streak_goal", &goal.to_string())
                        })
                        .await?;
                        submit.update(panel.render(&submit)?).await?;
                        Ok(())
                    }
                },
            )
            .await;
        }
        if key == "channels" {
            let mut chosen = c
                .values()
                .iter()
                .map(|x| id(x).ok_or(Error::Input))
                .collect::<Result<Vec<_>>>()?;
            chosen.sort_unstable();
            let raw = chosen
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            blocking(&c, move |s| s.store.set_setting(g, "chat_channels", &raw)).await?;
        } else {
            blocking(&c, move |s| {
                s.store.transaction(|tx| {
                    let on = tx.setting(g, key, "on")? != "off";
                    tx.set_setting(g, key, if on { "off" } else { "on" })
                })
            })
            .await?;
        }
        c.update(self.render(&c)?).await?;
        Ok(())
    }
}
pub(crate) async fn settings(ctx: Context) -> Result {
    let g = guild(&ctx)?;
    let state = app(&ctx)?;
    let manager = is_manager(&ctx);
    if !manager && !state.is_bot_admin(ctx.user_id())? {
        return Err(TagError::new("Necesitas el permiso «Gestionar servidor».").into());
    }
    let panel = Arc::new(Panel {
        guild: g,
        ai: manager && state.ai_allowed(g),
        lock: Mutex::new(()),
    });
    let mut view = owned_view(&ctx);
    let keys: &[&str] = if panel.ai {
        &["goal", "chat", "images", "channels"]
    } else {
        &["goal"]
    };
    for &key in keys {
        let panel = panel.clone();
        view = view.item(key, move |c| panel.clone().click(c, key));
    }
    reply_view(&ctx, panel.render(&ctx)?, view).await
}

fn count(used: i64, limit: u64) -> String {
    let mut text = points(used).replace('.', ",");
    if limit != 0 {
        text.push_str(&format!(" de {limit}"))
    }
    text
}
fn usage_text(s: &App, g: u64, u: u64, manager: bool) -> tagbot_core::StoreResult<String> {
    // La fecha del Store para gastos es UTC. Lima solo se usa en las rachas.
    let config = &s.config;
    let p = &config.prefix;
    let chat = s.store.chat_today(g, u)?;
    let images = s.store.image_today(g, u)?;
    let day = s.store.utc_day();
    let agent = s.store.agent_usage_on(day, g, u)?;
    let weekly = s.store.agent_week_runs(day, g, u)?;
    let tasks = if config.agent.daily_limit == 1 {
        "tarea"
    } else {
        "tareas"
    };
    let mut text = information(
        &[
            (
                &code(&format!("{p}ask")),
                &format!("{} mensajes", count(chat.requests, config.chat.daily_limit)),
            ),
            (
                "Imágenes",
                &count(images.images, config.images.user_daily_limit),
            ),
            (
                &code(&format!("{p}agent")),
                &format!(
                    "{} {tasks} · esta semana {weekly} de {}",
                    count(agent.runs, config.agent.daily_limit),
                    config.agent.weekly_limit
                ),
            ),
        ],
        "Hoy",
    );
    if manager {
        let week = s.store.chat_summary(g, 7)?;
        text.push('\n');
        text.push_str(&information(
            &[
                (
                    "Chat, 7 días",
                    &format!(
                        "{} mensajes · {} personas · ${:.2}",
                        count(week.requests, 0),
                        count(week.users, 0),
                        week.cost
                    ),
                ),
                (
                    "Imágenes, hoy",
                    &format!(
                        "{} · ${:.2}",
                        count(images.guild_images, config.images.guild_daily_limit),
                        images.guild_cost
                    ),
                ),
                (
                    "Agente, hoy",
                    &format!(
                        "{} tareas · ${:.2}",
                        count(agent.guild_runs, 0),
                        agent.guild_cost
                    ),
                ),
            ],
            "Servidor",
        ));
    }
    Ok(text)
}
pub(crate) async fn usage(ctx: Context) -> Result {
    let g = guild(&ctx)?;
    if !app(&ctx)?.ai_allowed(g) {
        return Err(TagError::new("La IA no está disponible en este servidor.").into());
    }
    let (u, manager) = (ctx.user_id(), is_manager(&ctx));
    let text = blocking(&ctx, move |s| usage_text(s, g, u, manager)).await?;
    ctx.reply(Out::embed(titled("Uso de la IA", &text)).ephemeral())
        .await?;
    Ok(())
}
