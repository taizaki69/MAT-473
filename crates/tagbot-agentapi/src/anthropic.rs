//! tagbot/agent.py: Claude Managed Agents por HTTP y eventos SSE.
use crate::{
    AgentError, AgentResult, AgentSettings, ENVIRONMENT_NAME, MAX_OUTPUT_BYTES, MAX_OUTPUT_FILES,
    ProgressCallback, Session, agent_definition, array, describe_step, dollars, environment_config,
    error, expired, field, fingerprint, generic, http::Http, id, py, storage_error, video_skill,
};
use chrono::{DateTime, TimeDelta, Utc};
use futures::future::join_all;
use indexmap::IndexMap;
use parking_lot::Mutex;
use reqwest::{Client, Response};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    time::Duration,
};
use tagbot_core::{Store, storage::AgentSession};
use tokio::{
    sync::OnceCell,
    time::{Instant, sleep, timeout},
};
use tracing::{info, warn};

pub const MANAGED_BETA: &str = "managed-agents-2026-04-01";
pub const FILE_RETRIES: [f64; 2] = [0.5, 1.];
/// Esperas antes de cada reconexión seguida sin noticias del agente.
const RECONNECTS: [u64; 5] = [0, 1, 3, 10, 30];
/// Un flujo que duró esto y se cerró callado no cuenta como fallo: un comando largo no emite nada.
const QUIET_STREAM: Duration = Duration::from_secs(30);

/// None representa APIConnectionError; un error dentro de un SSE tiene estado 200.
pub fn explain(status: Option<u16>, message: &str) -> AgentError {
    match status {
        Some(401) => error("La clave de Anthropic (`ANTHROPIC_API_KEY`) no es válida."),
        Some(403) => error(
            "La clave de Anthropic no tiene acceso a Claude Managed Agents (o al modelo del agente).",
        ),
        Some(429) => error("Claude está recibiendo demasiadas peticiones. Prueba en un minuto."),
        None => error("No pude conectar con Anthropic. Prueba de nuevo en un momento."),
        Some(code) => {
            let text = message.to_lowercase();
            if code == 402 || text.contains("credit") || text.contains("billing") {
                error("La cuenta de Anthropic se quedó sin crédito.")
            } else if code >= 500 {
                error("Anthropic tiene problemas ahora mismo. Prueba en un rato.")
            } else {
                warn!("Error de Managed Agents: {code}");
                generic()
            }
        }
    }
}

pub struct AgentClient {
    pub settings: AgentSettings,
    store: Store,
    session_locks: crate::SessionLocks,
    client: Client,
    ids: OnceCell<(String, String)>,
    delivered: Mutex<IndexMap<String, HashSet<String>>>,
}
impl AgentClient {
    pub fn new(settings: AgentSettings, store: Store, client: Client) -> Self {
        Self {
            settings,
            store,
            session_locks: Default::default(),
            client,
            ids: OnceCell::new(),
            delivered: Default::default(),
        }
    }
    fn http(&self) -> Http<'_> {
        Http::anthropic(&self.client, &self.settings)
    }
    pub async fn ensure(&self) -> Result<(String, String), AgentError> {
        self.ids
            .get_or_try_init(|| async {
                // El agente y el entorno no se necesitan entre sí.
                tokio::try_join!(
                    async {
                        if self.settings.agent_id.is_empty() {
                            self.ensure_agent().await
                        } else {
                            Ok(self.settings.agent_id.clone())
                        }
                    },
                    async {
                        if self.settings.environment_id.is_empty() {
                            self.ensure_environment().await
                        } else {
                            Ok(self.settings.environment_id.clone())
                        }
                    }
                )
            })
            .await
            .cloned()
    }
    /// La habilidad de video. Sin ella el agente trabaja igual, así que un fallo no lo para.
    async fn ensure_skill(&self) -> Result<Option<String>, AgentError> {
        let files = video_skill();
        let wanted = fingerprint(&json!(files));
        let mut skill = self
            .store
            .state("agent_skill_id", "")
            .map_err(storage_error)?;
        if !skill.is_empty()
            && self
                .store
                .state("agent_skill_hash", "")
                .map_err(storage_error)?
                == wanted
        {
            return Ok(Some(skill));
        }
        if !skill.is_empty() {
            let path = format!("/v1/skills/{}/versions", segment(&skill)?);
            match self.http().upload_all(&path, &files).await {
                Ok(_) => {}
                Err(e) if e.status == Some(404) => skill.clear(),
                Err(e) => {
                    warn!("No se pudo actualizar la habilidad de video de ,agent: {e}");
                    return Ok(Some(skill));
                }
            }
        }
        if skill.is_empty() {
            let created = self.http().upload_all("/v1/skills", &files).await;
            skill = match created.as_ref().map_err(Clone::clone).and_then(id) {
                Ok(id) => id.into(),
                Err(e) => {
                    warn!("No se pudo subir la habilidad de video de ,agent: {e}");
                    return Ok(None);
                }
            };
        }
        self.store
            .set_state("agent_skill_id", &skill)
            .map_err(storage_error)?;
        self.store
            .set_state("agent_skill_hash", &wanted)
            .map_err(storage_error)?;
        Ok(Some(skill))
    }
    pub async fn ensure_agent(&self) -> Result<String, AgentError> {
        let mut definition = agent_definition(&self.settings);
        if let Some(skill) = self.ensure_skill().await?
            && let Some(skills) = definition["skills"].as_array_mut()
        {
            skills.push(json!({"type":"custom","skill_id":skill,"version":"latest"}));
        }
        let wanted = fingerprint(&definition);
        let mut agent = self.store.state("agent_id", "").map_err(storage_error)?;
        if !agent.is_empty() {
            if self.store.state("agent_hash", "").map_err(storage_error)? == wanted {
                return Ok(agent);
            }
            // El SDK 2.18 ordena los argumentos de forma distinta en create y update.
            let body = json!({
                "description": definition["description"],
                "model": definition["model"],
                "name": definition["name"],
                "system": definition["system"],
                "skills": definition["skills"],
                "tools": definition["tools"]
            });
            match self
                .http()
                .post(&format!("/v1/agents/{}", segment(&agent)?), body)
                .await
            {
                Ok(_) => info!("Agente de ,agent actualizado: {agent}"),
                Err(e) if e.status == Some(404) => agent.clear(),
                Err(e) => return Err(e),
            }
        }
        if agent.is_empty() {
            let body = json!({
                "model": definition["model"],
                "name": definition["name"],
                "description": definition["description"],
                "system": definition["system"],
                "skills": definition["skills"],
                "tools": definition["tools"]
            });
            agent = id(&self.http().post("/v1/agents", body).await?)?.into();
            info!("Agente de ,agent creado: {agent}");
        }
        self.store
            .set_state("agent_id", &agent)
            .map_err(storage_error)?;
        self.store
            .set_state("agent_hash", &wanted)
            .map_err(storage_error)?;
        Ok(agent)
    }
    pub async fn ensure_environment(&self) -> Result<String, AgentError> {
        let config = environment_config(&self.settings);
        let wanted = fingerprint(&config);
        let mut env = self
            .store
            .state("agent_environment_id", "")
            .map_err(storage_error)?;
        if !env.is_empty() {
            if self
                .store
                .state("agent_environment_hash", "")
                .map_err(storage_error)?
                == wanted
            {
                return Ok(env);
            }
            match self
                .http()
                .post(
                    &format!("/v1/environments/{}", segment(&env)?),
                    json!({"config":config}),
                )
                .await
            {
                Ok(_) => {}
                Err(e) if e.status == Some(404) => env.clear(),
                Err(e) => return Err(e),
            }
        }
        if env.is_empty() {
            let body = json!({"name":ENVIRONMENT_NAME,"config":config});
            env = id(&self.http().post("/v1/environments", body).await?)?.into();
            info!("Entorno de ,agent creado: {env}");
        }
        self.store
            .set_state("agent_environment_id", &env)
            .map_err(storage_error)?;
        self.store
            .set_state("agent_environment_hash", &wanted)
            .map_err(storage_error)?;
        Ok(env)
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
            && row.cost < self.settings.session_budget
            && !self.expired(&row)
        {
            match self
                .http()
                .get(&format!("/v1/sessions/{}", segment(&row.session_id)?))
                .await
            {
                Ok(s) if s["status"] != "terminated" && !py::truthy(&s["archived_at"]) => {
                    return Ok((row.session_id, row.cost, false));
                }
                // Con un 400, el identificador es de otro proveedor (se cambió AGENT_PROVIDER).
                Err(e) if !matches!(e.status, Some(400 | 404)) => return Err(e),
                _ => {}
            }
        }
        let (agent, environment) = self.ensure().await?;
        let cents = ((self.settings.session_budget * 100.).round_ties_even() as u64).max(1);
        let body = json!({"agent":agent,"environment_id":environment,
            "budget":{"type":"limit","max_list_cost":{"amount":cents.to_string(),"currency":"USD"}},
            "metadata":{"guild_id":guild_id.to_string(),"user_id":user_id.to_string()},
            "title":format!("Discord {guild_id} · {user_id}")});
        let session = self.http().post("/v1/sessions", body).await?;
        let sid = id(&session)?;
        self.store
            .agent_session_set(guild_id, user_id, sid)
            .map_err(storage_error)?;
        info!("Sesión de ,agent nueva para {guild_id}/{user_id}: {sid}");
        Ok((sid.into(), 0., true))
    }
    pub async fn upload(&self, sid: &str, name: &str, data: &[u8]) -> Result<String, AgentError> {
        let uploaded = self
            .http()
            .upload(name, bytes::Bytes::copy_from_slice(data))
            .await?;
        let path = format!("/v1/sessions/{}/resources", segment(sid)?);
        let body =
            json!({"file_id":id(&uploaded)?,"type":"file","mount_path":format!("/discord/{name}")});
        self.http().post(&path, body).await?;
        Ok(format!("/mnt/session/uploads/discord/{name}"))
    }
    /// Devuelve el identificador que el servidor le dio al evento, o vacío si no lo dice.
    async fn send(&self, sid: &str, event: Value) -> Result<String, AgentError> {
        let sent = self
            .http()
            .post(
                &format!("/v1/sessions/{}/events", segment(sid)?),
                crate::events_body(event),
            )
            .await?;
        Ok(field(&sent["data"][0], "id").into())
    }
    /// Lo que pasó desde el mensaje `sent`. El flujo no repite lo emitido durante un corte.
    async fn history(&self, sid: &str, sent: &str) -> Result<VecDeque<Value>, AgentError> {
        let mut events = VecDeque::new();
        let mut query = "order=desc&limit=100".to_owned();
        let mut pages = HashSet::new();
        loop {
            let path = format!("/v1/sessions/{}/events?{query}", segment(sid)?);
            let mut listing = self.http().get(&path).await?;
            if let Some(items) = listing["data"].as_array_mut() {
                for item in items {
                    if item["type"] == "user.message" && (sent.is_empty() || item["id"] == sent) {
                        return Ok(events);
                    }
                    // Sin fecha sigue en cola: el flujo lo enviará cuando se procese.
                    if !item["processed_at"].is_null() {
                        events.push_front(item.take())
                    }
                }
            }
            let page = field(&listing, "next_page").to_owned();
            if page.is_empty() || !pages.insert(page.clone()) {
                // Sin nuestro mensaje no se sabe qué eventos son de este turno.
                return Ok(VecDeque::new());
            }
            query = url::form_urlencoded::Serializer::new("order=desc&limit=100".to_owned())
                .append_pair("page", &page)
                .finish();
        }
    }
    async fn resume(
        &self,
        sid: &str,
        path: &str,
        sent: &str,
    ) -> Result<(Feed, VecDeque<Value>), AgentError> {
        // Abrir antes de leer el historial para que no quede hueco entre los dos.
        let feed = Feed::new(self.http().stream(path).await?);
        let missed = self.history(sid, sent).await?;
        Ok((feed, missed))
    }
    pub async fn interrupt(&self, sid: &str) -> Result<(), AgentError> {
        self.send(sid, json!({"type":"user.interrupt"})).await?;
        Ok(())
    }
    pub async fn deny(&self, sid: &str, event_id: &str) -> Result<(), AgentError> {
        self.send(
            sid,
            json!({"type":"user.tool_confirmation","tool_use_id":event_id,"result":"deny",
            "deny_message":"Not allowed in this Discord bot. Do it another way or explain."}),
        )
        .await?;
        Ok(())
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
        let since = Utc::now() - TimeDelta::seconds(5);
        let mut last = String::new();
        let mut messages = Vec::<String>::new();
        let turn = async {
            // El flujo debe estar abierto antes de enviar para no perder el primer evento.
            let path = format!("/v1/sessions/{}/events/stream", segment(sid)?);
            let mut feed = Feed::new(self.http().stream(&path).await?);
            if !start() {
                return Err(generic());
            }
            let sent = self
                .send(sid, json!({"type":"user.message","content":content}))
                .await?;
            let mut missed = VecDeque::new();
            let mut seen = HashSet::new();
            let mut failures = 0;
            loop {
                let event = match missed.pop_front() {
                    Some(event) => event,
                    None => match feed.next().await? {
                        Some(event) => event,
                        None => {
                            // El servidor cierra sin error los flujos callados y la red se corta;
                            // el agente sigue trabajando en los dos casos.
                            if feed.opened.elapsed() >= QUIET_STREAM {
                                failures = 0;
                            }
                            loop {
                                let Some(wait) = RECONNECTS.get(failures) else {
                                    return Ok(());
                                };
                                failures += 1;
                                sleep(Duration::from_secs(*wait)).await;
                                match self.resume(sid, &path, &sent).await {
                                    Ok(resumed) => {
                                        (feed, missed) = resumed;
                                        break;
                                    }
                                    Err(e) if matches!(e.status, Some(400..=404)) => {
                                        return Ok(());
                                    }
                                    Err(e) => {
                                        warn!("No se pudo retomar el flujo de {sid}: {e}")
                                    }
                                }
                            }
                            continue;
                        }
                    },
                };
                if let Some(id) = event["id"].as_str()
                    && !seen.insert(id.to_owned())
                {
                    continue;
                }
                failures = 0;
                match field(&event, "type") {
                    "agent.message" => {
                        let text: String = array(&event["content"])
                            .iter()
                            .filter(|v| v["type"] == "text")
                            .map(|v| field(v, "text"))
                            .collect();
                        let text = py::strip(&text);
                        if !text.is_empty() {
                            messages.push(text.into())
                        }
                    }
                    "agent.tool_use" | "agent.mcp_tool_use" => {
                        let name = event["name"].as_str().unwrap_or("?");
                        *result.tools.entry(name.into()).or_default() += 1;
                        if let Some(text) = messages.pop() {
                            last = text;
                            messages.clear();
                            if let Some(cb) = progress.as_deref_mut() {
                                cb(describe_step("message", &json!({"text":last}))).await
                            }
                        }
                        if let Some(cb) = progress.as_deref_mut() {
                            cb(describe_step(name, &event["input"])).await
                        }
                        if event["evaluated_permission"] == "ask" {
                            self.deny(sid, id(&event)?).await?
                        }
                    }
                    "agent.custom_tool_use" => {
                        self.send(sid,json!({"type":"user.custom_tool_result","custom_tool_use_id":id(&event)?,
                                "content":[{"type":"text","text":"Not available."}],"is_error":true})).await?;
                    }
                    "session.error" => {
                        result
                            .errors
                            .push(event["error"]["type"].as_str().unwrap_or("unknown").into());
                        warn!("Error en la sesión {sid}")
                    }
                    "session.status_idle" => {
                        let reason = field(&event["stop_reason"], "type");
                        if reason == "requires_action" {
                            continue;
                        }
                        result.stop = if reason.is_empty() {
                            "end_turn"
                        } else {
                            reason
                        }
                        .into();
                        return Ok::<(), AgentError>(());
                    }
                    "session.status_terminated" => {
                        result.stop = "terminated".into();
                        return Ok(());
                    }
                    _ => {}
                }
            }
        };
        if self.settings.timeout == 0 {
            turn.await?
        } else {
            match timeout(Duration::from_secs(self.settings.timeout), turn).await {
                Ok(out) => out?,
                Err(_) => {
                    result.stop = "timeout".into();
                    if let Err(e) = self.interrupt(sid).await {
                        warn!("No se pudo interrumpir la sesión {sid}: {e}")
                    }
                }
            }
        }
        if result.stop.is_empty() {
            // EOF sin evento terminal tampoco garantiza que se haya parado el agente.
            result.stop = "retries_exhausted".into();
            if let Err(e) = self.interrupt(sid).await {
                warn!("No se pudo interrumpir la sesión {sid}: {e}");
            }
        }
        result.text = if messages.is_empty() {
            last
        } else {
            messages.join("\n\n")
        };
        result.seconds = started.elapsed().as_secs_f64();
        self.collect(sid, &mut result, since, previous_cost).await;
        Ok(result)
    }

    async fn list_files(
        &self,
        sid: &str,
        since: DateTime<Utc>,
        tools: bool,
    ) -> Result<Vec<Value>, AgentError> {
        for wait in FILE_RETRIES.map(Some).into_iter().chain([None]) {
            let mut files = Vec::new();
            let mut page = String::new();
            let mut pages = HashSet::new();
            loop {
                let query = {
                    let mut query = url::form_urlencoded::Serializer::new(String::new());
                    query.append_pair("scope_id", sid);
                    if !page.is_empty() {
                        query.append_pair("page", &page);
                    }
                    query.finish()
                };
                let mut listing = self.http().get(&format!("/v1/files?{query}")).await?;
                if let Some(items) = listing["data"].as_array_mut() {
                    for item in items {
                        // La lista trae también los adjuntos que montamos nosotros.
                        if item["downloadable"] == false {
                            continue;
                        }
                        if let Ok(created) = DateTime::parse_from_rfc3339(field(item, "created_at"))
                            && created >= since
                        {
                            files.push((created, item.take()))
                        }
                    }
                }
                page = field(&listing, "next_page").into();
                if page.is_empty() || !pages.insert(page.clone()) {
                    break;
                }
            }
            files.sort_by_key(|(created, _)| *created);
            // Cada vez que el agente reescribe un archivo aparece otra copia: vale la última.
            let mut names = HashSet::new();
            files.reverse();
            files.retain(|(_, file)| names.insert(field(file, "filename").to_owned()));
            files.reverse();
            {
                let mut delivered = self.delivered.lock();
                if delivered.len() >= 500 && !delivered.contains_key(sid) {
                    delivered.shift_remove_index(0);
                }
                let seen = delivered.entry(sid.into()).or_default();
                files.retain(|(_, file)| !seen.contains(field(file, "id")));
                if !files.is_empty() || !tools {
                    seen.extend(files.iter().map(|(_, file)| field(file, "id").to_owned()));
                    return Ok(files.into_iter().map(|(_, file)| file).collect());
                }
            }
            // Los archivos pueden tardar un poco en aparecer.
            if let Some(wait) = wait {
                sleep(Duration::from_secs_f64(wait)).await
            }
        }
        Ok(vec![])
    }
    pub async fn collect(
        &self,
        sid: &str,
        result: &mut AgentResult,
        since: DateTime<Utc>,
        previous: f64,
    ) {
        let read_cost = async {
            let Ok(session) = segment(sid) else { return 0. };
            match self.http().get(&format!("/v1/sessions/{session}")).await {
                Ok(session) => dollars(&session["usage"]["list_cost"]),
                Err(e) => {
                    warn!("No se pudo leer el coste de la sesión {sid}: {e}");
                    0.
                }
            }
        };
        let (total, files) = tokio::join!(
            read_cost,
            self.list_files(sid, since, !result.tools.is_empty())
        );
        result.total_cost = total.max(previous);
        result.cost = (result.total_cost - previous).max(0.);
        let files = match files {
            Ok(files) => files,
            Err(e) => {
                warn!("No se pudieron listar los archivos de {sid}: {e}");
                return;
            }
        };
        let downloads = join_all(files.iter().take(MAX_OUTPUT_FILES).map(|item| async {
            if item["size_bytes"].as_u64().unwrap_or_default() > MAX_OUTPUT_BYTES
                || !py::truthy(&item["downloadable"])
            {
                return None;
            }
            let file = segment(id(item).ok()?).ok()?;
            match self
                .http()
                .download(&format!("/v1/files/{file}/content"))
                .await
            {
                Ok(bytes) => Some(bytes),
                Err(e) => {
                    warn!("No se pudo descargar un archivo del agente: {e}");
                    None
                }
            }
        }))
        .await;
        for (item, data) in files
            .iter()
            .zip(downloads.into_iter().chain(std::iter::repeat(None)))
        {
            result.attach(field(item, "filename").into(), data)
        }
    }
}

struct Feed {
    stream: Response,
    decoder: Sse,
    chunk: bytes::Bytes,
    at: usize,
    opened: Instant,
}
impl Feed {
    fn new(stream: Response) -> Self {
        Self {
            stream,
            decoder: Sse::default(),
            chunk: Default::default(),
            at: 0,
            opened: Instant::now(),
        }
    }
    /// None cuando la conexión se acaba, con o sin error de red.
    async fn next(&mut self) -> Result<Option<Value>, AgentError> {
        loop {
            while let Some(byte) = self.chunk.get(self.at) {
                self.at += 1;
                if let Some(event) = self.decoder.push(*byte)? {
                    return Ok(Some(event));
                }
            }
            match self.stream.chunk().await {
                Ok(Some(chunk)) => (self.chunk, self.at) = (chunk, 0),
                _ => return Ok(None),
            }
        }
    }
}

// Se decodifica por líneas completas: un corte HTTP puede partir un carácter UTF-8,
// un CRLF o el JSON de un evento. No se espera al cierre de la conexión.
#[derive(Default)]
struct Sse {
    line: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
    cr: bool,
}
impl Sse {
    fn push(&mut self, byte: u8) -> Result<Option<Value>, AgentError> {
        let cr = std::mem::replace(&mut self.cr, byte == b'\r');
        if byte == b'\n' && cr {
            return Ok(None);
        }
        if !matches!(byte, b'\r' | b'\n') {
            self.line.push(byte);
            return Ok(None);
        }
        if !self.line.is_empty() {
            let line = std::str::from_utf8(&self.line).map_err(|_| generic())?;
            let (key, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match key {
                "event" => self.event = Some(value.into()),
                "data" => self.data.push(value.into()),
                _ => {}
            }
            self.line.clear();
            return Ok(None);
        }
        let event = self.event.take();
        let data = self.data.join("\n");
        self.data.clear();
        match event.as_deref() {
            None | Some("ping") => Ok(None),
            Some("error") => Err(explain(Some(200), &data)),
            _ if data.is_empty() => Ok(None),
            _ => serde_json::from_str(&data).map(Some).map_err(|_| generic()),
        }
    }
}

// path_template del SDK: un identificador siempre ocupa un segmento de la URL.
fn segment(id: &str) -> Result<std::borrow::Cow<'_, str>, AgentError> {
    use std::{borrow::Cow, fmt::Write};
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b);
    if matches!(id.split(';').next(), Some("" | "." | "..")) {
        return Err(generic());
    }
    if id.bytes().all(safe) {
        return Ok(Cow::Borrowed(id));
    }
    let mut out = String::with_capacity(id.len());
    for b in id.bytes() {
        if safe(b) {
            out.push(b as char)
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    Ok(Cow::Owned(out))
}
