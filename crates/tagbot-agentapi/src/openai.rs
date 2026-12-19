//! tagbot/agent_openai.py: sesiones, turnos y artefactos de la Agents API.
use crate::{
    AgentError, AgentResult, AgentSettings, MAX_OUTPUT_BYTES, MAX_OUTPUT_FILES, ProgressCallback,
    Session, array, describe_step, error, expired, field, fingerprint, generic, http::Http, id, py,
    read_items, storage_error, system_prompt, template_config, to_input,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures::future::join_all;
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    time::Duration,
};
use tagbot_core::{Store, storage::AgentSession};
use tokio::{
    sync::{Mutex, OnceCell},
    time::{Instant, sleep},
};
use tracing::{info, warn};

pub const BETA: &str = "agents=v1";
pub const POLL_FAST: f64 = 0.5;
pub const FAST_FOR: f64 = 10.;
pub const POLL_SECONDS: f64 = 1.;
pub const USAGE_WAIT: f64 = 2.;
pub const MAX_INLINE_UPLOAD: usize = 5 * 1024 * 1024;
/// Caracteres que OpenAI acepta en image_url. Si se pasa, rechaza el mensaje entero con un 400.
pub const MAX_IMAGE_URL: usize = 1_048_576;
pub const INBOX: &str = "/workspace/inbox";
pub const FINISHED: [&str; 4] = ["completed", "failed", "cancelled", "incomplete"];
pub const OPENAI_PRICES: [(&str, (f64, f64, f64)); 1] = [("gpt-6.3-astra", (8., 0.4, 40.))];
pub const CONTAINER_PRICES: [(&str, f64); 3] = [("small", 0.03), ("medium", 0.12), ("large", 0.48)];

// Codex descubre las habilidades en el entorno antes del primer turno.
// Separarlas de inbox evita que un adjunto con el mismo nombre las sustituya.
fn hosted_environment(template: &str, size: &str) -> Value {
    const ROOT: &str = "/workspace/skills";
    let files = [
        (
            "SKILL.md",
            include_str!("../skills/video-production/SKILL.md"),
        ),
        (
            "scripts/review.py",
            include_str!("../skills/video-production/scripts/review.py"),
        ),
    ]
    .map(|(name, content)| {
        json!({
            "type":"inline",
            "path":format!("{ROOT}/video-production/{name}"),
            "data":STANDARD.encode(content),
        })
    });
    json!({
        "type":"openai_hosted","environment_template_id":template,"container_size":size,
        "capability_directories":[ROOT],"files":files,
    })
}

pub fn poll_delay(elapsed: f64) -> f64 {
    if elapsed < FAST_FOR {
        POLL_FAST
    } else {
        POLL_SECONDS
    }
}
fn integer(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_f64().map(|n| n as i64))
        .or_else(|| py::integer(v.as_str()?).and_then(|n| n.try_into().ok()))
        .unwrap_or_default()
}

/// Cada sesión conserva el modelo y el tamaño con los que se creó, aunque cambie el .env.
pub fn price_turns(
    settings: &AgentSettings,
    state: &Value,
    turns: &[Value],
    searches: u64,
) -> Result<(f64, Vec<String>), AgentError> {
    let mut billed: BTreeSet<&str> = array(&state["billed"])
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let (input, cached_input, output) = OPENAI_PRICES
        .iter()
        .find(|(model, _)| state["model"] == *model)
        .map(|(_, prices)| *prices)
        .unwrap_or((
            settings.price_input,
            settings.price_cached,
            settings.price_output,
        ));
    let size = state["container"].as_str().unwrap_or("small");
    let (_, container) = CONTAINER_PRICES
        .iter()
        .find(|(name, _)| *name == size)
        .ok_or_else(generic)?;
    let mut total = 0.;
    for turn in turns {
        let usage = &turn["usage"];
        if !py::truthy(usage) || !billed.insert(id(turn)?) {
            continue;
        }
        let cached = integer(&usage["input_tokens_details"]["cached_tokens"]);
        let fresh = integer(&usage["input_tokens"])
            .saturating_sub(cached)
            .max(0);
        let generated = integer(&usage["output_tokens"]);
        total += (fresh as f64 * input + cached as f64 * cached_input + generated as f64 * output)
            / 1_000_000.;
        if let (Some(start), Some(end)) =
            (turn["started_at"].as_i64(), turn["completed_at"].as_i64())
        {
            let minutes = (end.saturating_sub(start) as f64 / 60.).max(5.);
            total += container * minutes / 20.;
        }
    }
    // Los identificadores son opacos. Un orden lexicográfico puede descartar
    // precisamente el turno que volverá a aparecer mañana en la primera página.
    if billed.len() > 50 {
        let recent: HashSet<_> = turns.iter().take(20).map(|t| field(t, "id")).collect();
        let mut excess = billed.len() - 50;
        billed.retain(|id| {
            if excess > 0 && !recent.contains(id) {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }
    Ok((
        total + searches as f64 * settings.price_search,
        billed.into_iter().map(str::to_owned).collect(),
    ))
}

pub struct OpenAIAgentClient {
    pub settings: AgentSettings,
    store: Store,
    session_locks: crate::SessionLocks,
    client: Client,
    template_id: OnceCell<String>,
    cost_lock: Mutex<()>,
    fresh: parking_lot::Mutex<HashSet<String>>,
}
impl OpenAIAgentClient {
    pub fn new(settings: AgentSettings, store: Store, client: Client) -> Self {
        Self {
            settings,
            store,
            session_locks: Default::default(),
            client,
            template_id: OnceCell::new(),
            cost_lock: Mutex::new(()),
            fresh: Default::default(),
        }
    }
    fn http(&self) -> Http<'_> {
        Http::openai(&self.client, &self.settings)
    }
    pub fn error_for(status: u16, data: &Value, _path: &str) -> AgentError {
        let details = &data["error"];
        let code = if py::truthy(&details["code"]) {
            field(details, "code")
        } else {
            field(details, "type")
        };
        let message = field(details, "message");
        match status {
            401 => error("La clave de OpenAI (`OPENAI_API_KEY`) no es válida."),
            _ if code == "insufficient_quota" || message.to_lowercase().contains("quota") => {
                error("La cuenta de OpenAI se quedó sin crédito.")
            }
            429 => error("OpenAI está recibiendo demasiadas peticiones. Prueba en un minuto."),
            _ if status == 403 || code == "model_not_found" => {
                error("La clave de OpenAI no tiene acceso a la Agents API o al modelo.")
            }
            500.. => error("OpenAI tiene problemas ahora mismo. Prueba en un rato."),
            _ => {
                // Solo el código y el campo: el mensaje puede citar lo que escribió alguien.
                warn!(
                    "Error de OpenAI ({status}) código={} campo={}",
                    crate::one_line(code, 60),
                    crate::one_line(field(details, "param"), 100)
                );
                generic()
            }
        }
    }
    pub async fn ensure(&self) -> Result<(String, String), AgentError> {
        let template = self
            .template_id
            .get_or_try_init(|| self.ensure_template())
            .await?;
        Ok((String::new(), template.clone()))
    }
    pub async fn ensure_template(&self) -> Result<String, AgentError> {
        if !self.settings.environment_id.is_empty() {
            return Ok(self.settings.environment_id.clone());
        }
        let config = template_config(&self.settings);
        let wanted = fingerprint(&config);
        let template = self
            .store
            .state("openai_template_id", "")
            .map_err(storage_error)?;
        if !template.is_empty()
            && self
                .store
                .state("openai_template_hash", "")
                .map_err(storage_error)?
                == wanted
        {
            return Ok(template);
        }
        let created = self
            .http()
            .post("/agents/environments/templates", config)
            .await?;
        let template = id(&created)?;
        self.store
            .set_state("openai_template_id", template)
            .map_err(storage_error)?;
        self.store
            .set_state("openai_template_hash", &wanted)
            .map_err(storage_error)?;
        info!("Plantilla de entorno de ,agent (OpenAI) creada: {template}");
        Ok(template.into())
    }
    pub fn state_key(session_id: &str) -> String {
        format!("openai_session:{session_id}")
    }
    pub fn state(&self, session_id: &str) -> Result<Value, AgentError> {
        let raw = self
            .store
            .state(&Self::state_key(session_id), "{}")
            .map_err(storage_error)?;
        Ok(serde_json::from_str::<Value>(&raw)
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({})))
    }
    pub fn save(&self, session_id: &str, changes: Value) -> Result<(), AgentError> {
        let mut state = self.state(session_id)?;
        let Value::Object(changes) = changes else {
            return Err(generic());
        };
        state.as_object_mut().ok_or_else(generic)?.extend(changes);
        self.store
            .set_state(&Self::state_key(session_id), &py::dumps(&state, false))
            .map_err(storage_error)
    }
    pub fn expired(&self, row: &AgentSession) -> bool {
        expired(row, self.settings.idle_hours)
    }
    pub async fn session_for(&self, guild_id: u64, user_id: u64) -> Result<Session, AgentError> {
        let _guard = self.session_locks.acquire(guild_id, user_id).await;
        if let Some(row) = self
            .store
            .agent_session(guild_id, user_id)
            .map_err(storage_error)?
            && row.session_id.starts_with("sess_")
            && !self.expired(&row)
            && row.cost < self.settings.session_budget
            && let Ok(info) = self
                .http()
                .get(&format!("/agents/sessions/{}", row.session_id))
                .await
            && matches!(field(&info, "status"), "idle" | "in_progress")
        {
            return Ok((row.session_id, row.cost, false));
        }
        let (_, template) = self.ensure().await?;
        let s = &self.settings;
        let body = json!({"agent":{"model":s.model,"instructions":format!("{}\n\n{}", system_prompt(s), include_str!("codex.txt").trim()),
            "reasoning":{"effort":s.effort},"tools":[{"type":"web_search"}]},
            "environment":hosted_environment(&template, &s.container_size),
            "metadata":{"app":"tagbot","guild_id":guild_id.to_string(),"user_id":user_id.to_string()}});
        let info = self.http().post("/agents/sessions", body).await?;
        let sid = id(&info)?;
        self.save(
            sid,
            json!({
                "environment":field(&info["environment"],"id"),
                "billed":[],
                "model":s.model,
                "container":s.container_size
            }),
        )?;
        self.store
            .agent_session_set(guild_id, user_id, sid)
            .map_err(storage_error)?;
        self.fresh.lock().insert(sid.into());
        info!(
            "Sesión de ,agent (OpenAI) nueva con modelo={} esfuerzo={}",
            s.model, s.effort
        );
        Ok((sid.into(), 0., true))
    }
    pub async fn upload(
        &self,
        sid: &str,
        name: &str,
        data: &[u8],
    ) -> Result<Option<String>, AgentError> {
        if data.len() > MAX_INLINE_UPLOAD {
            return Ok(None);
        }
        let mut environment = field(&self.state(sid)?, "environment").to_owned();
        if environment.is_empty() {
            let info = self.http().get(&format!("/agents/sessions/{sid}")).await?;
            environment = field(&info["environment"], "id").to_owned();
            self.save(sid, json!({"environment":environment}))?;
        }
        self.wait_ready(&environment, 90.).await?;
        let path = format!("{INBOX}/{name}");
        let data = data.to_vec();
        let encoded = tokio::task::spawn_blocking(move || STANDARD.encode(data))
            .await
            .map_err(|_| generic())?;
        let mut body = json!({"path":path,"type":"inline"});
        body["data"] = Value::String(encoded);
        self.http()
            .post(&format!("/agents/environments/{environment}/files"), body)
            .await?;
        Ok(Some(path))
    }
    pub async fn wait_ready(&self, environment: &str, limit: f64) -> Result<(), AgentError> {
        let started = Instant::now();
        let path = format!("/agents/environments/{environment}");
        loop {
            let info = self.http().get(&path).await?;
            if info["status"] == "connected" || info["status"].is_null() {
                return Ok(());
            }
            if info["status"] == "failed" {
                return Err(error(
                    "El ordenador del agente no pudo arrancar. Inténtalo de nuevo.",
                ));
            }
            let elapsed = started.elapsed().as_secs_f64();
            if elapsed > limit {
                return Err(error(
                    "El ordenador del agente tarda demasiado en arrancar. Prueba en un rato.",
                ));
            }
            sleep(Duration::from_secs_f64(poll_delay(elapsed))).await;
        }
    }
    pub async fn send(&self, sid: &str, event: Value) -> Result<(), AgentError> {
        self.http()
            .event(
                &format!("/agents/sessions/{sid}/events"),
                crate::events_body(event),
            )
            .await?;
        Ok(())
    }
    pub async fn interrupt(&self, sid: &str) -> Result<(), AgentError> {
        self.send(sid, json!({"type":"agent.session.input.cancel"}))
            .await
    }
    pub async fn latest_turn(&self, sid: &str) -> Result<Value, AgentError> {
        let mut data = self
            .http()
            .get(&format!("/agents/sessions/{sid}/turns?order=desc&limit=1"))
            .await?;
        Ok(data["data"]
            .get_mut(0)
            .map(Value::take)
            .unwrap_or_else(|| json!({})))
    }
    async fn items(&self, sid: &str, limit: u32) -> Result<Vec<Value>, AgentError> {
        let mut data = self
            .http()
            .get(&format!(
                "/agents/sessions/{sid}/items?order=desc&limit={limit}"
            ))
            .await?;
        Ok(data["data"]
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default())
    }
    pub async fn recent_items(&self, sid: &str) -> Vec<Value> {
        self.items(sid, 10).await.unwrap_or_default()
    }
    pub async fn report(
        &self,
        sid: &str,
        turn_id: &str,
        seen: &mut HashSet<String>,
        progress: ProgressCallback<'_>,
    ) {
        Self::announce(&self.recent_items(sid).await, turn_id, seen, progress).await
    }
    pub async fn announce(
        items: &[Value],
        turn_id: &str,
        seen: &mut HashSet<String>,
        progress: ProgressCallback<'_>,
    ) {
        for item in items.iter().rev() {
            if item["turn_id"] != turn_id || !seen.insert(field(item, "id").to_owned()) {
                continue;
            }
            match field(item, "type") {
                kind @ ("command_execution" | "web_search_call") => {
                    progress(describe_step(kind, item)).await
                }
                "mcp_call" => {
                    // No publicar argumentos ni resultados de herramientas en el canal.
                    progress("🛠️ Usando una herramienta externa".into()).await
                }
                "message" if item["role"] == "assistant" && item["phase"] != "final_answer" => {
                    let text = array(&item["content"])
                        .iter()
                        .filter(|p| p["type"] == "output_text")
                        .map(|p| py::text(&p["text"]))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !text.is_empty() {
                        progress(describe_step("message", &json!({"text":text}))).await
                    }
                }
                _ => {}
            }
        }
    }

    pub async fn run(
        &self,
        sid: &str,
        content: &[Value],
        previous_cost: f64,
        progress: Option<ProgressCallback<'_>>,
    ) -> Result<AgentResult, AgentError> {
        self.run_guarded(sid, content, previous_cost, progress, || true)
            .await
    }

    /// Revalidar el permiso después de abrir el flujo o consultar el último turno.
    pub async fn run_guarded(
        &self,
        sid: &str,
        content: &[Value],
        previous_cost: f64,
        mut progress: Option<ProgressCallback<'_>>,
        start: impl FnOnce() -> bool + Send,
    ) -> Result<AgentResult, AgentError> {
        let mut result = AgentResult::default();
        let started = Instant::now();
        // Una sesión nueva nunca tiene turnos: ahorramos una consulta.
        let fresh = self.fresh.lock().remove(sid);
        let before = if fresh {
            String::new()
        } else {
            field(&self.latest_turn(sid).await?, "id").to_owned()
        };
        let mut event = json!({"type":"agent.session.input.message"});
        event["input"] = to_input(content);
        if !start() {
            return Err(generic());
        }
        self.send(sid, event).await?;
        let mut cancelled_at = None;
        let mut seen = HashSet::new();
        let turn = loop {
            sleep(Duration::from_secs_f64(poll_delay(
                started.elapsed().as_secs_f64(),
            )))
            .await;
            let (turn, recent) = if progress.is_some() {
                let (turn, recent) = tokio::join!(self.latest_turn(sid), self.recent_items(sid));
                (turn?, recent)
            } else {
                (self.latest_turn(sid).await?, vec![])
            };
            let turn_id = field(&turn, "id");
            let new = !turn_id.is_empty() && turn_id != before;
            if new && FINISHED.contains(&field(&turn, "status")) {
                break turn;
            }
            if new && let Some(callback) = progress.as_deref_mut() {
                Self::announce(&recent, turn_id, &mut seen, callback).await
            }
            let elapsed = started.elapsed();
            if cancelled_at.is_none()
                && self.settings.timeout > 0
                && elapsed > Duration::from_secs(self.settings.timeout)
            {
                result.stop = "timeout".into();
                cancelled_at = Some(elapsed);
                if let Err(e) = self.interrupt(sid).await {
                    warn!("No se pudo cancelar el turno de {sid}: {e}")
                }
            }
            if cancelled_at.is_some_and(|at| elapsed - at > Duration::from_secs(30)) {
                break turn;
            }
            if !new && elapsed > Duration::from_secs(120) {
                let info = self.http().get(&format!("/agents/sessions/{sid}")).await?;
                if info["status"] == "failed" {
                    result.stop = "terminated".into();
                    result.errors.push(failure(&info));
                    break turn;
                }
            }
        };
        let status = field(&turn, "status");
        if result.stop.is_empty() {
            result.stop = if matches!(status, "completed" | "cancelled") {
                "end_turn"
            } else {
                "retries_exhausted"
            }
            .into();
        }
        let turn_id = field(&turn, "id");
        if status == "failed" {
            result.errors.push(failure(&turn));
            warn!("Turno {turn_id} falló")
        }
        if !turn_id.is_empty() && turn_id != before {
            result.turn_id = turn_id.into();
            let (items, ()) = tokio::join!(
                self.items(sid, 100),
                self.collect(sid, turn_id, &mut result)
            );
            let mut items = items?;
            items.reverse();
            read_items(&items, turn_id, &mut result);
        }
        result.seconds = started.elapsed().as_secs_f64();
        result.total_cost = previous_cost;
        Ok(result)
    }
    /// Se llama después de responder: el uso puede tardar unos segundos en publicarse.
    pub async fn settle(
        &self,
        sid: &str,
        result: &mut AgentResult,
        previous_cost: f64,
    ) -> Result<(), AgentError> {
        self.settle_inner(sid, result, previous_cost, None).await
    }

    /// Publicar el uso, la sesión y los identificadores facturados en un solo COMMIT.
    pub async fn settle_and_record(
        &self,
        sid: &str,
        result: &mut AgentResult,
        previous_cost: f64,
        owner: (u64, u64),
    ) -> Result<(), AgentError> {
        self.settle_inner(sid, result, previous_cost, Some(owner))
            .await
    }

    pub async fn cost(&self, sid: &str, result: &AgentResult) -> Result<f64, AgentError> {
        let mut usage = AgentResult {
            turn_id: result.turn_id.clone(),
            tools: result.tools.clone(),
            ..Default::default()
        };
        self.settle_inner(sid, &mut usage, 0., None).await?;
        Ok(usage.cost)
    }
    async fn settle_inner(
        &self,
        sid: &str,
        result: &mut AgentResult,
        previous_cost: f64,
        owner: Option<(u64, u64)>,
    ) -> Result<(), AgentError> {
        let _guard = self.cost_lock.lock().await;
        let path = format!("/agents/sessions/{sid}/turns?order=desc&limit=20");
        let mut data = self.http().get(&path).await?;
        if !result.turn_id.is_empty()
            && !array(&data["data"])
                .iter()
                .any(|t| t["id"] == result.turn_id && py::truthy(&t["usage"]))
        {
            sleep(Duration::from_secs_f64(USAGE_WAIT)).await;
            data = self.http().get(&path).await?;
        }
        let key = Self::state_key(sid);
        let turns = array(&data["data"]);
        let (cost, total, reached) = self
            .store
            .transaction(|tx| {
                let mut state: Value = serde_json::from_str(&tx.state(&key, "{}")?)?;
                if !state.is_object() {
                    return Err(generic().into());
                }
                let mut searches = result.tools.get("web_search").copied().unwrap_or_default();
                let tid = &result.turn_id;
                // Las búsquedas se conocen antes que los tokens. Recordarlas por separado
                // hasta que llegue usage para no perder los tokens ni repetir el recargo.
                let mut pending = array(&state["searches_billed"]).to_vec();
                if searches > 0 && !tid.is_empty() {
                    if pending
                        .iter()
                        .chain(array(&state["billed"]))
                        .any(|v| v == tid)
                    {
                        searches = 0;
                    } else {
                        pending.push(json!(tid));
                    }
                }
                let (cost, billed) = price_turns(&self.settings, &state, turns, searches)?;
                pending.retain(|v| !billed.iter().any(|id| v == id));
                if !pending.is_empty() || state.get("searches_billed").is_some() {
                    state["searches_billed"] =
                        Value::Array(pending.split_off(pending.len().saturating_sub(50)));
                }
                state["billed"] = json!(billed);
                tx.set_state(&key, &py::dumps(&state, false))?;
                let total = previous_cost + cost;
                let reached = total >= self.settings.session_budget && result.stop == "end_turn";
                if let Some((g, u)) = owner {
                    tx.agent_record(g, u, 0, cost)?;
                    if tx.agent_session(g, u)?.is_some_and(|r| r.session_id == sid) {
                        if reached
                            || matches!(result.stop.as_str(), "budget_reached" | "terminated")
                        {
                            tx.agent_session_clear(g, u)?;
                        } else {
                            tx.agent_session_touch(g, u, total)?;
                        }
                    }
                }
                Ok((cost, total, reached))
            })
            .map_err(storage_error)?;
        result.cost = cost;
        result.total_cost = total;
        if reached {
            result.stop = "budget_reached".into();
        }
        Ok(())
    }
    pub async fn collect(&self, sid: &str, turn_id: &str, result: &mut AgentResult) {
        let path = format!("/agents/sessions/{sid}/artifacts");
        let listing = match self.http().get(&format!("{path}?limit=100")).await {
            Ok(v) => v,
            Err(e) => {
                warn!("No se pudieron listar los artefactos de {sid}: {e}");
                return;
            }
        };
        let mut artifacts: Vec<_> = array(&listing["data"])
            .iter()
            .filter(|a| a["turn_id"] == turn_id)
            .collect();
        artifacts.sort_by_key(|a| integer(&a["created_at"]));
        let downloads = join_all(artifacts.iter().take(MAX_OUTPUT_FILES).map(|item| async {
            if integer(&item["size_bytes"]) > MAX_OUTPUT_BYTES as i64 {
                return None;
            }
            let aid = id(item).ok()?;
            match self.http().download(&format!("{path}/{aid}/content")).await {
                Ok(bytes) => Some(bytes),
                Err(e) => {
                    warn!("No se pudo descargar un archivo del agente: {e}");
                    None
                }
            }
        }))
        .await;
        for (i, (item, data)) in artifacts
            .iter()
            .zip(downloads.into_iter().chain(std::iter::repeat(None)))
            .enumerate()
        {
            let name = field(item, "path").rsplit('/').next().unwrap_or_default();
            result.attach(
                if name.is_empty() && i < MAX_OUTPUT_FILES {
                    "archivo"
                } else {
                    name
                }
                .into(),
                data,
            )
        }
    }
}
fn failure(turn: &Value) -> String {
    let code = py::text(&turn["error"]["code"]);
    if code.is_empty() {
        "failed".into()
    } else {
        code.into_owned()
    }
}
