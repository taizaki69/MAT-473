//! tagbot/bot.py: montaje de producción, Discord grabado y proveedores en loopback.
use anyhow::Result;
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::State,
    http::{Request, Uri},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures::future::BoxFuture;
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tagbot_app::{App, Config, ports::Help, services::TagHttp};
use tagbot_bot::{assemble, verify};
use tagbot_discord::{Bot, CancellationToken, Method, Value, id, json, testkit::*};
use tagbot_net::{Download, FetchOptions};
use tagbot_site::Site;
use tagbot_uwu::seal;
use tagbot_web::WebStore;
use tokio::time::timeout;
use tower::ServiceExt;
#[path = "cases/catalog.rs"]
mod catalog;
#[path = "cases/locks.rs"]
mod locks;
#[path = "cases/providers.rs"]
mod providers;
#[path = "cases/rollback.rs"]
mod rollback;

const CREATE: &str = "MESSAGE_CREATE";
const CLICK: &str = "INTERACTION_CREATE";
const SEND: &str = "channels/300/messages";
const HOOK: &str = "webhooks/900/t?wait=true";
const OWNER: u64 = 555555555555555555;
const TARGET: u64 = 555555555555555556;
const WAIT: Duration = Duration::from_secs(10);
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAYElEQVR4nO3PQQ0AIBDAsAP/nkEEj4ZkVbCtmTM/2zrgVQNaA1oDWgNaA1oDWgNaA1oDWgNaA1oDWgNaA1oDWgNaA1oDWgNaA1oDWgNaA1oDWgNaA1oDWgNaA1oDWgPaBVCHAX/y3CvgAAAAAElFTkSuQmCC";
const ANSWER: &str = "Carretera secreta del ferrocarril.";
const SECRET: &str = "perroverde";

#[derive(Default)]
struct Provider {
    calls: Mutex<Vec<(String, Value)>>,
    chat: Mutex<VecDeque<Response>>,
    sessions: AtomicU64,
    reject_session: CancellationToken,
    written: CancellationToken,
    hold: CancellationToken,
    release: CancellationToken,
    started: tokio::sync::Notify,
}
impl Provider {
    fn requests(&self, path: &str) -> Vec<Value> {
        self.calls
            .lock()
            .iter()
            .filter(|(p, _)| p.ends_with(path))
            .map(|(_, v)| v.clone())
            .collect()
    }
    fn queue(&self, r: impl IntoResponse) {
        self.chat.lock().push_back(r.into_response())
    }
    fn answer(&self, text: &str) {
        self.queue(Json(json!({"model":"local","output":[{"type":"message","content":[{"type":"output_text","text":text}]}],"usage":{"input_tokens":100,"output_tokens":10}})))
    }
}
impl TagHttp for Provider {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        _: FetchOptions,
    ) -> BoxFuture<'a, tagbot_core::Result<Download>> {
        Box::pin(async move {
            Ok(Download::new(
                STANDARD.decode(PNG).unwrap(),
                url,
                200,
                "image/png",
            ))
        })
    }
}
async fn respond(State(p): State<Arc<Provider>>, uri: Uri, bytes: Bytes) -> Response {
    let data: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let path = uri.path();
    p.calls.lock().push((path.to_owned(), data.clone()));
    let result = match path {
        "/responses" | "/v1/messages" => {
            return p
                .chat
                .lock()
                .pop_front()
                .unwrap_or_else(|| axum::http::StatusCode::BAD_REQUEST.into_response());
        }
        "/v1/images/generations" => {
            if p.hold.is_cancelled() {
                p.started.notify_one();
                p.release.cancelled().await;
            }
            json!({"data":[{"b64_json":PNG}]})
        }
        "/v1/chat/completions" => {
            let reading = if p.written.is_cancelled() {
                json!({"mensaje":true,"lineas":[{"t":SECRET,"c":[100,400,900,600]}]})
            } else {
                json!({"mensaje":false,"lineas":[]})
            };
            json!({"choices":[{"message":{"content":reading.to_string()}}]})
        }
        "/v1/agents" => json!({"id":"agent_1"}),
        "/v1/skills" => json!({"id":"skill_1"}),
        "/v1/environments" => json!({"id":"env_1"}),
        "/v1/sessions" if p.reject_session.is_cancelled() => {
            p.started.notify_one();
            p.release.cancelled().await;
            return axum::http::StatusCode::FORBIDDEN.into_response();
        }
        "/v1/sessions" => {
            json!({"id":format!("sesn_{}",1+p.sessions.fetch_add(1,Ordering::Relaxed)),"environment":{"id":"env_1"},"status":"idle"})
        }
        "/v1/files" => json!({"data":[]}),
        _ if path.ends_with("/events/stream") => {
            let text = json!({"type":"agent.message","content":[{"type":"text","text":ANSWER}]});
            let end = json!({"type":"session.status_idle","stop_reason":{"type":"end_turn"}});
            let stream = futures::stream::once(async move {
                if p.hold.is_cancelled() {
                    p.release.cancelled().await
                }
                Ok::<_, std::io::Error>(format!(
                    "event: agent.message\ndata: {text}\n\nevent: session.status_idle\ndata: {end}\n\n"
                ))
            });
            return (
                [("content-type", "text/event-stream")],
                Body::from_stream(stream),
            )
                .into_response();
        }
        _ if path.ends_with("/events") => {
            if data["events"][0]["type"] == "user.message" {
                p.started.notify_one()
            }
            json!({"data":[]})
        }
        _ if path.contains("/sessions/") => {
            json!({"status":"idle","usage":{"list_cost":{"amount":"12","currency":"USD"}}})
        }
        _ => return axum::http::StatusCode::BAD_REQUEST.into_response(),
    };
    Json(result).into_response()
}
struct Rig {
    bot: Bot,
    rest: Recorder,
    app: Arc<App>,
    provider: Arc<Provider>,
    server: tokio::task::JoinHandle<()>,
    next: AtomicU64,
}
impl Drop for Rig {
    fn drop(&mut self) {
        self.bot.cancellation().cancel();
        self.provider.release.cancel();
        self.server.abort()
    }
}
impl Rig {
    async fn new() -> Result<Self> {
        Self::with(|_| {}).await
    }
    async fn with(configure: impl FnOnce(&mut Config)) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let provider = Arc::new(Provider::default());
        let router = Router::new().fallback(respond).with_state(provider.clone());
        let mut cfg = Config {
            database_path: ":memory:".into(),
            ai_admins: [OWNER].into(),
            ..Default::default()
        };
        cfg.chat.api_key = "local".into();
        cfg.chat.base_url = base.clone();
        cfg.chat.memory = false;
        cfg.images.api_key = "local".into();
        cfg.images.base_url = format!("{base}/v1");
        cfg.images.cooldown = 0.;
        cfg.agent.api_key = "local".into();
        cfg.agent.base_url = base;
        cfg.agent.daily_limit = 3;
        cfg.web.enabled = true;
        cfg.web.guild_id = Some(200);
        configure(&mut cfg);
        let app = App::open(cfg)?;
        let mut builder = assemble(&app)?;
        builder.state::<Arc<dyn TagHttp>>(provider.clone());
        let (bot, rest) = builder.test()?;
        verify(&bot, true)?;
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        bot.dispatch("READY", json!({"user":user(999,"Bot"),"guilds":[]}))
            .await;
        let mut g = guild(200);
        g["roles"][0]["permissions"] = json!("68608");
        g["channels"][0]["permission_overwrites"] =
            json!([{"id":"999","type":1,"allow":"536879104","deny":"0"}]);
        for (uid, name) in [(42, "Ana"), (OWNER, "Bea"), (TARGET, "Luz")] {
            g["members"]
                .as_array_mut()
                .unwrap()
                .push(member(user(uid, name)));
        }
        bot.dispatch("GUILD_CREATE", g).await;
        rest.take();
        // La autenticación web comprueba la afiliación por REST aunque haya caché.
        for (uid, name) in [(42, "Ana"), (TARGET, "Luz")] {
            rest.reply(
                &format!("guilds/200/members/{uid}"),
                Ok(member(user(uid, name))),
            );
        }
        rest.reply(
            "channels/300/webhooks",
            Ok(json!([{"id":"900","token":"t","user":{"id":"999"}}])),
        );
        Ok(Self {
            bot,
            rest,
            app,
            provider,
            server,
            next: AtomicU64::new(500),
        })
    }
    fn msg(&self, uid: u64, command: &str) -> Value {
        let mut m = message(command);
        m["id"] = json!(self.next.fetch_add(1, Ordering::Relaxed).to_string());
        m["author"] = user(uid, if uid == 42 { "Ana" } else { "Luz" });
        m["components"] = json!([]);
        m["embeds"] = json!([]);
        m
    }
    async fn dispatch(&self, event: &str, value: Value) -> Vec<Call> {
        timeout(WAIT, self.bot.dispatch(event, value))
            .await
            .expect("despacho bloqueado");
        self.rest.take()
    }
    async fn cmd(&self, command: &str) -> Vec<Call> {
        self.dispatch(CREATE, self.msg(42, command)).await
    }
    async fn interact(&self, value: Value) -> Vec<Call> {
        self.dispatch(CLICK, value).await
    }
    fn web(&self) -> &WebStore {
        self.bot.state::<WebStore>().unwrap()
    }
}
fn sent(calls: &[Call]) -> &Call {
    calls
        .iter()
        .find(|c| c.path == SEND)
        .unwrap_or_else(|| panic!("{calls:?}"))
}
fn desc(call: &Call) -> &str {
    call.data()["embeds"][0]["description"]
        .as_str()
        .unwrap_or_default()
}
fn choose(mid: u64, key: &str, value: &str) -> Value {
    let mut c = click(mid, key);
    c["data"]["values"] = json!([value]);
    c["data"]["component_type"] = json!(3);
    c
}
async fn api(
    site: &Arc<Site>,
    token: &str,
    method: &str,
    path: &str,
    body: Value,
    status: u16,
) -> Result<Value> {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "mika.onl")
        .header("origin", "https://mika.onl")
        .header("cookie", format!("mika_session={token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))?;
    let r = site.router().oneshot(request).await?;
    let code = r.status();
    let value: Value =
        serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 20).await?)?;
    assert_eq!(code, status, "{path}: {value}");
    Ok(value)
}
