//! tagbot/agent.py: comando híbrido, continuación por respuesta y control de turnos.
mod aiadmin;
mod content;
mod delivery;
mod progress;
mod provider;

use delivery::{Turn, send};
use futures::future::{BoxFuture, join_all};
use parking_lot::Mutex;
use progress::Progress;
use provider::Provider;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tagbot_app::{App, EarlyTyping, app, ports::AgentControl};
use tagbot_core::{TagError, errors::Kind};
use tagbot_discord::{
    Builder, CancellationToken, Command, Context, Error, Out, Permissions, Result, id, json,
    messages::{code, information, notice, success},
};
use tokio::{sync::Semaphore, time::timeout};

type Key = (u64, u64);
const BANNED: &str = "No puedes usar las funciones de IA.";
fn error(msg: impl Into<String>) -> Error {
    TagError::of(Kind::Agent, msg).into()
}

pub fn install(b: &mut Builder, state: &Arc<App>) -> Result {
    let agent = Arc::new(Agent {
        app: state.clone(),
        client: Provider::new(state)?,
        busy: Mutex::default(),
        slots: Semaphore::new(6),
    });
    b.state::<Arc<dyn AgentControl>>(agent.clone());
    b.state(agent);
    b.command(Command::port("agent", |ctx| async move {
        let prompt = ctx.args["prompt"].as_str().unwrap_or_default();
        ctx.bot.state::<Arc<Agent>>()?.handle(&ctx, prompt).await
    })?);
    if state.config.agent.ready() {
        // La inmensa mayoría de mensajes no son respuestas. No crear una tarea para ellos.
        b.listen_if(
            "MESSAGE_CREATE",
            |m| {
                m["author"]["bot"] != true
                    && !m["guild_id"].is_null()
                    && !m["message_reference"]["message_id"].is_null()
            },
            on_message,
        );
    }
    aiadmin::install(b)
}

async fn on_message(ctx: Context) -> Result {
    let state = app(&ctx)?;
    let content = ctx.raw["content"].as_str().unwrap_or_default();
    let Some(mid) = id(&ctx.raw["message_reference"]["message_id"]) else {
        return Ok(());
    };
    if !state.ai_allowed(ctx.guild_id())
        || content.starts_with(ctx.bot.prefix())
        || state.name_pattern.is_match(content)
    {
        return Ok(());
    }
    if content.starts_with("<@")
        && let Some(me) = id(&ctx.bot.cache().me()["id"])
        && (content.starts_with(&format!("<@{me}>")) || content.starts_with(&format!("<@!{me}>")))
    {
        return Ok(());
    }
    if state.ai_banned(ctx.user_id())? || state.store.agent_message(mid)?.is_none() {
        return Ok(());
    }
    let problem = match ctx.bot.state::<Arc<Agent>>()?.handle(&ctx, content).await {
        Ok(()) | Err(Error::Http(403, _)) => return Ok(()),
        Err(Error::Tag(e)) => e.message,
        Err(e) => {
            tracing::error!("Error en ,agent: {e}");
            "No se pudo completar la petición al agente. Inténtalo de nuevo.".into()
        }
    };
    let mut embed = notice(&problem);
    embed["color"] = json!(0xed4245);
    if ctx.reply(Out::embed(embed)).await.is_err() {
        tracing::warn!(
            "No se pudo avisar del error del agente en {}",
            ctx.channel_id()
        )
    }
    Ok(())
}

struct Agent {
    app: Arc<App>,
    client: Provider,
    busy: Mutex<HashMap<Key, Activity>>,
    slots: Semaphore,
}
enum Activity {
    Working {
        progress: Arc<Progress>,
        session: Option<String>,
        cancel: CancellationToken,
    },
    Sending,
    Settling(CancellationToken),
}

// La reserva se devuelve incluso si se abandona un futuro en plena descarga.
struct Reservation {
    agent: Arc<Agent>,
    key: Key,
    day: chrono::NaiveDate,
    refund: bool,
}
impl Reservation {
    fn settling(&self) {
        self.agent
            .busy
            .lock()
            .insert(self.key, Activity::Settling(CancellationToken::new()));
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let (g, u) = self.key;
        if self.refund
            && let Err(e) = self.agent.app.store.agent_record_on(self.day, g, u, -1, 0.)
        {
            tracing::error!("No se pudo devolver la petición de ,agent para {g}/{u}: {e}");
        }
        if let Some(Activity::Settling(done)) = self.agent.busy.lock().remove(&self.key) {
            done.cancel()
        }
    }
}

impl AgentControl for Agent {
    fn interrupt_user(&self, user: u64) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let sessions = self
                .busy
                .lock()
                .iter()
                .filter_map(|((_, u), a)| match a {
                    Activity::Working {
                        session, cancel, ..
                    } if *u == user => {
                        // Si aún espera un hueco o una descarga no hay turno remoto que interrumpir.
                        if session.is_none() {
                            cancel.cancel();
                        }
                        session.clone()
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            join_all(sessions.iter().map(|sid| self.interrupt(sid, user))).await;
        })
    }
}

impl Agent {
    async fn interrupt(&self, sid: &str, user: u64) {
        if !matches!(
            timeout(Duration::from_secs(5), self.client.interrupt(sid)).await,
            Ok(Ok(()))
        ) {
            tracing::warn!("No se pudo parar el agente de {user}");
        }
    }

    fn check_allowed(&self, ctx: &Context) -> Result<(Key, bool)> {
        let Some(g) = ctx.guild_id() else {
            return Err(error("El agente solo funciona dentro de un servidor."));
        };
        let u = ctx.user_id();
        let app = &self.app;
        if !app.ai_allowed(g) {
            return Err(error("La IA no está disponible en este servidor."));
        }
        if app.ai_banned(u)? {
            return Err(error(BANNED));
        }
        let s = &app.config.agent;
        if !s.ready() {
            return Err(error(format!(
                "El agente no está configurado: falta `{}` (o `AGENT=off`).",
                s.key_name()
            )));
        }
        if !app.guild_enabled(g)? {
            return Err(error("La IA está desactivada en este servidor."));
        }
        let manager = ctx.guild_permissions().contains(Permissions::MANAGE_GUILD);
        if !manager {
            let c = ctx.channel_id();
            let channel = ctx.bot.cache().channel(c);
            let channel = channel.as_deref().unwrap_or(&ctx.raw["channel"]);
            let parent = match channel["type"].as_u64() {
                Some(10..=12) => id(&channel["parent_id"]),
                _ => None,
            };
            if !app.channel_allowed(g, c, parent)? {
                let places = app
                    .allowed_channels(g)?
                    .iter()
                    .map(|c| format!("<#{c}>"))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(error(format!(
                    "Aquí no me dejan usar la IA: solo en {places}."
                )));
            }
        }
        Ok(((g, u), manager))
    }

    fn reserve(self: &Arc<Self>, key @ (g, u): Key) -> Result<(Reservation, Arc<Progress>)> {
        let mut busy = self.busy.lock();
        let s = &self.app.config.agent;
        let budget = s.daily_budget;
        let limit = s.daily_limit;
        let weekly_limit = s.weekly_limit;
        let prefix = &self.app.config.prefix;
        if busy.contains_key(&key) {
            return Err(error(format!(
                "Sigo con tu petición anterior. Espera a que termine o usa {}.",
                code(&format!("{prefix}agent stop"))
            )));
        }
        let day = self.app.store.transaction(|tx| {
            let day = tx.utc_day();
            let today = tx.agent_usage_on(day, g, u)?;
            if budget != 0. && today.guild_cost >= budget {
                return Err(TagError::of(Kind::Agent, format!(
                    "El servidor ya gastó el presupuesto del agente de hoy (${budget:.2}). Se reinicia a medianoche UTC."
                )).into());
            }
            if tx.agent_week_runs(day, g, u)? >= weekly_limit {
                return Err(TagError::of(Kind::Agent, format!(
                    "Llegaste al límite de {weekly_limit} tareas del agente esta semana. Se reinicia el lunes a medianoche UTC."
                )).into());
            }
            if limit != 0 && today.runs.max(0) as u64 >= limit {
                let tasks = if limit == 1 { "tarea" } else { "tareas" };
                return Err(TagError::of(Kind::Agent, format!(
                    "Llegaste al límite de {limit} {tasks} del agente por día. Se reinicia a medianoche UTC."
                )).into());
            }
            tx.agent_record_on(day, g, u, 1, 0.)?;
            Ok(day)
        })?;
        let progress = Arc::new(Progress::new());
        busy.insert(
            key,
            Activity::Working {
                progress: progress.clone(),
                session: None,
                cancel: CancellationToken::new(),
            },
        );
        Ok((
            Reservation {
                agent: self.clone(),
                key,
                day,
                refund: true,
            },
            progress,
        ))
    }

    async fn handle(self: &Arc<Self>, ctx: &Context, prompt: &str) -> Result {
        let (key, manager) = self.check_allowed(ctx)?;
        let prefix = ctx.bot.prefix();
        if ctx.message()["attachments"]
            .as_array()
            .is_none_or(Vec::is_empty)
            && !ctx.args["attachment"].is_object()
        {
            match prompt.trim().to_lowercase().as_str() {
                "reset" | "new" | "nuevo" | "nueva" | "reiniciar" | "clear" => {
                    return self.reset(ctx, key).await;
                }
                "stop" | "para" | "parar" | "cancel" | "cancelar" => {
                    return self.stop(ctx, key).await;
                }
                "status" | "estado" | "usage" | "uso" => {
                    return self.status(ctx, key, manager).await;
                }
                "" => {
                    return Err(error(format!(
                        "Dime qué hago, por ejemplo {}. {} empieza de cero y {} para lo que esté haciendo.",
                        code(&format!(
                            "{prefix}agent haz una gráfica del bitcoin este mes"
                        )),
                        code(&format!("{prefix}agent reset")),
                        code(&format!("{prefix}agent stop"))
                    )));
                }
                _ => {}
            }
        }
        // OpenAI publica el uso tarde. No reutilizar el coste anterior en el siguiente turno.
        let pending = match self.busy.lock().get(&key) {
            Some(Activity::Settling(done)) => Some(done.clone()),
            _ => None,
        };
        if let Some(done) = pending {
            if ctx.is_interaction() {
                ctx.defer(false).await?
            }
            let stop = ctx.bot.cancellation();
            tokio::select! {
                _=stop.cancelled()=>return Ok(()),
                _=done.cancelled()=>{}
            }
            self.check_allowed(ctx)?;
        }
        let agent = self.clone();
        let (reservation, progress) =
            tokio::task::spawn_blocking(move || agent.reserve(key)).await??;
        let turn = EarlyTyping::run(
            ctx,
            progress.track(ctx, self.execute(ctx, key, prompt, &progress)),
        )
        .await?;
        if let Some(turn) = turn {
            turn.finish(ctx, reservation).await?;
        }
        Ok(())
    }

    async fn execute(
        &self,
        ctx: &Context,
        key: Key,
        prompt: &str,
        progress: &Progress,
    ) -> Result<Option<Turn>> {
        let stop = ctx.bot.cancellation();
        let cancel = match self.busy.lock().get(&key) {
            Some(Activity::Working { cancel, .. }) => cancel.clone(),
            _ => return Err(Error::Check),
        };
        let channel = ctx.channel_id();
        progress.phase(channel, "En cola");
        let prepare = async {
            let slot = self.slots.acquire().await.map_err(Error::internal)?;
            progress.phase(channel, "Preparando sesión y adjuntos");
            let budget = self.app.config.agent.daily_budget;
            if budget != 0. {
                // Otros turnos pueden haber agotado el presupuesto mientras esperaba el semáforo.
                let store = self.app.store.clone();
                if tokio::task::spawn_blocking(move || store.agent_today(key.0, key.1))
                    .await??
                    .guild_cost
                    >= budget
                {
                    return Err(error(format!(
                        "El servidor ya gastó el presupuesto del agente de hoy (${budget:.2}). Se reinicia a medianoche UTC."
                    )));
                }
            }
            if self.app.ai_banned(key.1)? {
                return Err(error(BANNED));
            }
            let (session, content) = content::build(&self.client, ctx, key, prompt).await?;
            Ok((slot, session, content))
        };
        let (_slot, (sid, previous, fresh), content) = tokio::select! {
            biased;
            _=stop.cancelled()=>return Err(Error::Timeout),
            _=cancel.cancelled()=>return Ok(None),
            ready=prepare=>ready?,
        };
        if self.app.ai_banned(key.1)? {
            return Err(error(BANNED));
        }
        // No anunciar una sesión interrumpible hasta que el proveedor esté listo
        // para enviar el mensaje. Un stop previo cancela también la preparación.
        let start = || {
            let mut busy = self.busy.lock();
            if cancel.is_cancelled() || stop.is_cancelled() {
                return false;
            }
            if let Some(Activity::Working { session, .. }) = busy.get_mut(&key) {
                *session = Some(sid.clone());
                progress.phase(channel, "Ejecutando la tarea");
                return true;
            }
            false
        };
        let run = self.client.run(&sid, &content, previous, progress, start);
        tokio::pin!(run);
        let result = tokio::select! {
            biased;
            _=cancel.cancelled()=>return Ok(None),
            result=&mut run=>match result {
                Ok(result) => result,
                Err(_) if cancel.is_cancelled() => return Ok(None),
                Err(e) => {
                    // Perder el flujo de eventos no detiene la ejecución remota.
                    if self.running(key) { self.interrupt(&sid,key.1).await; }
                    return Err(e);
                }
            },
            _=stop.cancelled()=>{
                if !self.running(key) { return Ok(None); }
                self.interrupt(&sid,key.1).await;
                // Dejar margen para recoger el uso y cerrar las cuentas antes del límite del gateway.
                timeout(Duration::from_secs(10),&mut run).await.map_err(|_|Error::Timeout)??
            }
        };
        self.busy.lock().insert(key, Activity::Sending);
        Ok(Some(Turn {
            sid: sid.clone(),
            previous,
            fresh,
            result,
        }))
    }
    fn running(&self, key: Key) -> bool {
        matches!(
            self.busy.lock().get(&key),
            Some(Activity::Working {
                session: Some(_),
                ..
            })
        )
    }

    async fn reset(&self, ctx: &Context, key @ (g, u): Key) -> Result {
        let old = {
            let busy = self.busy.lock();
            if matches!(
                busy.get(&key),
                Some(Activity::Working { .. } | Activity::Sending)
            ) {
                return Err(error(format!(
                    "Estoy con una petición tuya; páralo antes con {}.",
                    code(&format!("{}agent stop", ctx.bot.prefix()))
                )));
            }
            self.app.store.agent_session_clear(g, u)?
        };
        let text = if old.is_some() {
            "Tu próxima petición abre una conversación y un ordenador nuevos."
        } else {
            "No tenías ninguna conversación abierta con el agente."
        };
        ctx.reply(Out::embed(success("Empezamos de cero", text)))
            .await?;
        Ok(())
    }

    async fn stop(&self, ctx: &Context, key: Key) -> Result {
        let pending = match self.busy.lock().get(&key) {
            Some(Activity::Working {
                session, cancel, ..
            }) => {
                if session.is_none() {
                    cancel.cancel();
                }
                Some(session.clone())
            }
            _ => None,
        };
        let text = if let Some(session) = pending {
            if let Some(sid) = session {
                self.client.interrupt(&sid).await?;
            }
            "⏹️ Parando; te envío lo que tenga."
        } else {
            "No estoy haciendo nada tuyo ahora mismo."
        };
        ctx.reply(Out::embed(notice(text))).await?;
        Ok(())
    }

    async fn status(&self, ctx: &Context, key @ (g, u): Key, manager: bool) -> Result {
        let store = self.app.store.clone();
        let (today, weekly) = tokio::task::spawn_blocking(move || {
            store.transaction(|tx| {
                let day = tx.utc_day();
                Ok((
                    tx.agent_usage_on(day, g, u)?,
                    tx.agent_week_runs(day, g, u)?,
                ))
            })
        })
        .await??;
        let s = &self.app.config.agent;
        let mut rows = vec![];
        match self.busy.lock().get(&key) {
            Some(Activity::Working { progress, .. }) => {
                rows.push(("Ahora mismo", progress.status(ctx.channel_id())))
            }
            Some(Activity::Sending) => rows.push(("Ahora mismo", "Enviando el resultado".into())),
            Some(Activity::Settling(_)) => rows.push((
                "Ahora mismo",
                "Resultado enviado · calculando el coste".into(),
            )),
            None => {}
        }
        let weekly_limit = s.weekly_limit;
        let mut runs = grouped(today.runs);
        if s.daily_limit != 0 {
            runs.push_str(&format!(" de {}", s.daily_limit))
        }
        rows.push((
            "Tus peticiones hoy",
            format!("{runs} · reinicio a medianoche UTC"),
        ));
        rows.push((
            "Esta semana",
            format!("{weekly} de {weekly_limit} · reinicio el lunes a medianoche UTC"),
        ));
        rows.push(("Tu gasto hoy", format!("${:.4}", today.cost)));
        let session = self
            .app
            .store
            .agent_session(g, u)?
            .filter(|r| !self.client.expired(r));
        if let Provider::OpenAI(client) = &self.client {
            // Las conversaciones abiertas conservan el tamaño original aunque cambie el predeterminado.
            if let Some(row) = &session {
                let state = client.state(&row.session_id)?;
                if let Some(size) = state["container"].as_str() {
                    rows.push(("Entorno de la sesión", code(size)));
                }
            } else {
                rows.push(("Próximo entorno", code(&s.container_size)));
            }
        }
        rows.push((
            "Conversación",
            session.map_or_else(
                || "ninguna (la próxima empieza de cero)".into(),
                |r| format!("abierta, ${:.4} de ${:.2}", r.cost, s.session_budget),
            ),
        ));
        rows.push((
            "Modelo",
            format!("{} · esfuerzo {}", code(&s.model), s.effort),
        ));
        if manager {
            rows.push((
                "Servidor hoy",
                format!(
                    "{} peticiones · ${:.4}",
                    grouped(today.guild_runs),
                    today.guild_cost
                ),
            ))
        }
        let rows = rows
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect::<Vec<_>>();
        ctx.reply(
            Out::embed(aiadmin::titled(
                "Modo agente",
                &information(&rows, "Agente"),
            ))
            .ephemeral(),
        )
        .await?;
        Ok(())
    }
}

fn grouped(n: i64) -> String {
    let mut text = n.to_string();
    for i in (1..text.len()).rev().skip(2).step_by(3) {
        text.insert(i, ',')
    }
    text
}

#[cfg(test)]
mod tests;
