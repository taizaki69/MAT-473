//! tagbot/agent.py y agent_openai.py: servidor local para los dos proveedores.
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, State},
    http::{Method as HttpMethod, Uri},
    response::{IntoResponse, Response},
};
use futures::{StreamExt, future::BoxFuture, stream};
use parking_lot::Mutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tagbot_agentapi::AgentSettings;
use tagbot_app::{
    App, Config,
    ports::{AgentControl, Sealer},
    services::TagHttp,
};
use tagbot_discord::{testkit::*, *};
use tagbot_net::{Download, FetchOptions};
use tokio::{sync::Notify, time::timeout};

#[path = "cases/admin.rs"]
mod admin;
#[path = "cases/turns.rs"]
mod turns;

const CREATE: &str = "MESSAGE_CREATE";
const OWNER: u64 = 100000000000000002;
const VICTIM: u64 = 555555555555555555;

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<(String, Value)>>,
    sessions: AtomicUsize,
    turns: AtomicUsize,
    stop: Mutex<String>,
    hold: bool,
    fail: bool,
    stream_error: bool,
    file: bool,
    started: Notify,
    resume: CancellationToken,
    usage: Notify,
    release_usage: CancellationToken,
}
impl Fake {
    fn requests(&self, suffix: &str) -> Vec<Value> {
        self.calls
            .lock()
            .iter()
            .filter(|(p, _)| p.ends_with(suffix))
            .map(|(_, v)| v.clone())
            .collect()
    }
    fn content(&self) -> Value {
        self.requests("/events")[0]["events"][0]["content"].clone()
    }
    async fn wait(&self, notify: &Notify) {
        timeout(Duration::from_secs(5), notify.notified())
            .await
            .unwrap()
    }
}

async fn respond(
    State(f): State<Arc<Fake>>,
    method: HttpMethod,
    uri: Uri,
    bytes: Bytes,
) -> Response {
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    f.calls.lock().push((uri.to_string(), body.clone()));
    let path = uri.path();
    let data = match path {
        "/v1/agents" => json!({"id":"agent_1"}),
        "/v1/skills" => json!({"id":"skill_1"}),
        "/v1/environments" => json!({"id":"env_1"}),
        "/v1/agents/environments/templates" => json!({"id":"envtmpl_1"}),
        "/v1/agents/environments/env_1" => json!({"status":"connected"}),
        "/v1/agents/environments/env_1/files" => json!({"path":"x"}),
        "/v1/sessions" if f.fail => {
            return (
                axum::http::StatusCode::FORBIDDEN,
                Json(json!({"error":{"message":"no"}})),
            )
                .into_response();
        }
        "/v1/sessions" | "/v1/agents/sessions" => {
            let n = f.sessions.fetch_add(1, Ordering::SeqCst) + 1;
            let prefix = if path == "/v1/sessions" {
                "sesn"
            } else {
                "sess"
            };
            json!({"id":format!("{prefix}_{n}"),"environment":{"id":"env_1"},"status":"idle"})
        }
        "/v1/files" if method == HttpMethod::POST => json!({"id":"file_1"}),
        "/v1/files" if f.file => {
            json!({"data":[{"id":"file_test","filename":"../gráfica 1.png","size_bytes":3,"downloadable":true,"created_at":"2099-01-01T00:00:00+00:00"}]})
        }
        "/v1/files/file_test/content" => return "PNG".into_response(),
        "/v1/files" => json!({"data":[]}),
        _ if path.ends_with("/events/stream") => {
            let stop = f.stop.lock().clone();
            let reason = if stop.is_empty() { "end_turn" } else { &stop };
            let step =
                json!({"type":"agent.tool_use","name":"bash","input":{"command":"python a.py"}});
            let end = json!({"type":"session.status_idle","stop_reason":{"type":reason}});
            let answer = json!({"type":"agent.message","content":[{"type":"text","text":"42."}]});
            let first = if f.stream_error {
                "event: error\ndata: {}\n\n".into()
            } else if f.hold {
                format!("event: agent.tool_use\ndata: {step}\n\n")
            } else {
                ": inicio\n\n".into()
            };
            let stream=stream::once(async move{Ok::<_,std::io::Error>(first)}).chain(stream::once(async move{
                if f.hold{f.resume.cancelled().await}
                Ok(format!("event: agent.message\ndata: {answer}\n\nevent: session.status_idle\ndata: {end}\n\n"))
            }));
            return Response::builder()
                .header("content-type", "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap();
        }
        // OpenAI rechaza el mensaje entero si una imagen pasa de su máximo.
        _ if path.ends_with("/events")
            && body["events"][0]["input"][0]["content"]
                .as_array()
                .is_some_and(|parts| {
                    parts.iter().any(|p| {
                        p["image_url"]
                            .as_str()
                            .is_some_and(|url| url.len() > 1_048_576)
                    })
                }) =>
        {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"error":{"code":"string_above_max_length"}})),
            )
                .into_response();
        }
        _ if path.ends_with("/events") => {
            if body["events"][0]["type"] == "agent.session.input.message" {
                f.turns.fetch_add(1, Ordering::SeqCst);
            }
            if body["events"][0]["type"] == "user.message" {
                f.started.notify_one();
            }
            json!({"data":[]})
        }
        _ if path.ends_with("/resources") => json!({"id":"res_1"}),
        _ if path.ends_with("/items") => {
            json!({"data":[{"type":"message","role":"assistant","turn_id":format!("t{}",f.turns.load(Ordering::SeqCst)),"phase":"final_answer","content":[{"type":"output_text","text":"Hecho."}]}]})
        }
        _ if path.ends_with("/artifacts") => json!({"data":[]}),
        _ if path.ends_with("/turns") => {
            if uri.query().unwrap_or_default().ends_with("limit=20") {
                f.usage.notify_one();
                f.release_usage.cancelled().await;
            }
            let data=(1..=f.turns.load(Ordering::SeqCst)).rev().map(|n|json!({"id":format!("t{n}"),"status":"completed","started_at":100,"completed_at":160,"usage":{"input_tokens":11000,"input_tokens_details":{"cached_tokens":10000},"output_tokens":100}})).collect::<Vec<_>>();
            json!({"data":data})
        }
        _ if path.contains("/sessions/") => {
            json!({"status":"idle","usage":{"list_cost":{"amount":"12","currency":"USD"}}})
        }
        _ => return axum::http::StatusCode::BAD_REQUEST.into_response(),
    };
    Json(data).into_response()
}

struct Cdn;
impl TagHttp for Cdn {
    fn fetch<'a>(
        &'a self,
        url: &'a str,
        _: FetchOptions,
    ) -> BoxFuture<'a, tagbot_core::Result<Download>> {
        Box::pin(async move {
            Ok(Download::new(
                match url {
                    "image" => "P".to_owned(),
                    "fits" => "P".repeat(786_414),
                    "large" => "P".repeat(786_415),
                    _ => "a,b".to_owned(),
                },
                url,
                200,
                "",
            ))
        })
    }
}
struct Harness {
    bot: Bot,
    rest: Recorder,
    state: Arc<App>,
    fake: Arc<Fake>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort()
    }
}
impl Harness {
    async fn new(
        fake: Fake,
        setup: impl FnOnce(&mut Config),
        configure: impl FnOnce(&mut Builder),
    ) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let fake = Arc::new(fake);
        let router = Router::new()
            .fallback(respond)
            .layer(DefaultBodyLimit::disable())
            .with_state(fake.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut config = Config {
            ai_admins: [OWNER].into(),
            agent: AgentSettings {
                api_key: "fake".into(),
                openai_api_key: "fake".into(),
                base_url: base.clone(),
                openai_base_url: format!("{base}/v1"),
                daily_limit: 3,
                ..Default::default()
            },
            ..Default::default()
        };
        setup(&mut config);
        let state = App::memory(config).unwrap();
        let mut b = state.builder();
        tagbot_agent::install(&mut b, &state).unwrap();
        b.state::<Arc<dyn TagHttp>>(Arc::new(Cdn));
        configure(&mut b);
        let (bot, rest) = b.test().unwrap();
        bot.dispatch("READY", json!({"user":user(999,"TagBot")}))
            .await;
        bot.dispatch("GUILD_CREATE", guild(200)).await;
        rest.take();
        Self {
            bot,
            rest,
            state,
            fake,
            server,
        }
    }
    async fn default() -> Self {
        Self::new(Fake::default(), |_| {}, |_| {}).await
    }
    async fn held() -> Self {
        Self::new(
            Fake {
                hold: true,
                ..Default::default()
            },
            |_| {},
            |_| {},
        )
        .await
    }
    async fn command(&self, s: &str) -> Vec<Call> {
        self.bot.dispatch(CREATE, message(s)).await;
        self.rest.take()
    }
    async fn owner(&self, s: &str) -> Value {
        self.bot.dispatch(CREATE, admin::owner(s)).await;
        self.rest.take().last().unwrap().data()["embeds"][0].clone()
    }
    async fn wait_for(&self, part: &str) {
        timeout(Duration::from_secs(5), async {
            while !self
                .rest
                .calls()
                .iter()
                .any(|c| c.body.to_string().contains(part))
            {
                tokio::time::sleep(Duration::from_millis(5)).await
            }
        })
        .await
        .unwrap()
    }
    fn today(&self) -> tagbot_core::storage::AgentToday {
        self.state.store.agent_today(200, 42).unwrap()
    }
}
fn reply(mid: u64, text: &str) -> Value {
    let mut m = message(text);
    m["message_reference"] = json!({"message_id":mid.to_string()});
    m
}
