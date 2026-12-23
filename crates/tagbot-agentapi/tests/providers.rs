//! tagbot/agent.py y tagbot/agent_openai.py: servidores locales con respuestas programadas.
use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Method, Uri},
    response::{IntoResponse, Response},
};
use futures::{StreamExt, stream};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use tagbot_agentapi::*;
use tagbot_core::Store;

#[path = "http/claude.rs"]
mod claude;
#[path = "http/openai.rs"]
mod openai;

#[derive(Debug, Clone)]
struct Call {
    route: String,
    headers: HeaderMap,
    body: Bytes,
}
impl Call {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

#[derive(Default)]
struct Script {
    replies: HashMap<String, VecDeque<Response>>,
    calls: Vec<Call>,
    unexpected: Vec<String>,
}
type Shared = Arc<Mutex<Script>>;

async fn respond(
    State(shared): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let route = format!("{method} {uri}");
    let mut script = shared.lock();
    script.calls.push(Call {
        route: route.clone(),
        headers,
        body,
    });
    if let Some(reply) = script.replies.get_mut(&route).and_then(VecDeque::pop_front) {
        return reply;
    }
    script.unexpected.push(route);
    (
        axum::http::StatusCode::BAD_REQUEST,
        "sin respuesta programada",
    )
        .into_response()
}

struct Fake {
    store: Store,
    settings: AgentSettings,
    client: reqwest::Client,
    script: Shared,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fake {
    fn drop(&mut self) {
        self.server.abort()
    }
}
impl Fake {
    async fn new() -> Self {
        let script = Shared::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(respond).with_state(script.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let settings = AgentSettings {
            base_url: base.clone(),
            openai_base_url: format!("{base}/v1/"),
            api_key: "claude-test".into(),
            openai_api_key: "openai-test".into(),
            ..Default::default()
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_secs(5))
            .retry(reqwest::retry::never())
            .build()
            .unwrap();
        Self {
            store: Store::memory().unwrap(),
            settings,
            client,
            script,
            server,
        }
    }
    fn claude(&self) -> AgentClient {
        AgentClient::new(
            self.settings.clone(),
            self.store.clone(),
            self.client.clone(),
        )
    }
    fn openai(&self) -> OpenAIAgentClient {
        let settings = AgentSettings {
            provider: "openai".into(),
            model: "gpt-6.1-sol".into(),
            ..self.settings.clone()
        };
        OpenAIAgentClient::new(settings, self.store.clone(), self.client.clone())
    }
    fn queue(&self, route: &str, reply: Response) {
        self.script
            .lock()
            .replies
            .entry(route.into())
            .or_default()
            .push_back(reply)
    }
    fn status(&self, route: &str, status: u16, data: Value) {
        self.queue(
            route,
            Response::builder()
                .status(status)
                .header("Content-Type", "application/json")
                .body(Body::from(data.to_string()))
                .unwrap(),
        )
    }
    fn json(&self, route: &str, data: Value) {
        self.status(route, 200, data)
    }
    fn calls(&self, route: &str) -> Vec<Call> {
        self.script
            .lock()
            .calls
            .iter()
            .filter(|c| c.route == route)
            .cloned()
            .collect()
    }
    fn routes(&self) -> Vec<String> {
        self.script
            .lock()
            .calls
            .iter()
            .map(|c| c.route.clone())
            .collect()
    }
    fn done(&self) {
        let script = self.script.lock();
        assert!(script.unexpected.is_empty(), "{:?}", script.unexpected);
        for (route, queue) in &script.replies {
            assert!(queue.is_empty(), "falta {route}")
        }
        for call in &script.calls {
            let h = &call.headers;
            if call.route.contains("/v1/agents/")
                && !call.route.starts_with("POST /v1/agents/agent_")
            {
                assert_eq!(h["authorization"], "Bearer openai-test");
                assert_eq!(h["openai-beta"], "agents=v1");
                assert!(!h.contains_key("anthropic-beta"));
            } else {
                assert_eq!(h["authorization"], "Bearer claude-test");
                assert_eq!(h["anthropic-version"], "2026-10-21");
                assert_eq!(h["x-stainless-read-timeout"], "120");
                if call.route == "POST /v1/files"
                    || call.route.starts_with("POST /v1/skills")
                    || call.route.ends_with("/content")
                {
                    assert!(!h.contains_key("anthropic-beta"));
                } else {
                    assert_eq!(h["anthropic-beta"], "managed-agents-2026-04-01");
                }
            }
        }
    }
}

#[tokio::test]
async fn python_default_fingerprints_reuse_bot_state_without_network() {
    // fingerprint de cada definición con AgentSettings() de Python 1.50.2. La del agente
    // dejó de coincidir a propósito al pasar a Opus 5.6 con habilidades.
    let f = Fake::new().await;
    for (key, value) in [
        ("agent_environment_id", "env_existing"),
        ("agent_environment_hash", "cf1e6b88bdfd82d4"),
        ("openai_template_id", "template_existing"),
        ("openai_template_hash", "e19fa2dbff27bf63"),
    ] {
        f.store.set_state(key, value).unwrap();
    }
    assert_eq!(
        f.claude().ensure_environment().await.unwrap(),
        "env_existing"
    );
    assert_eq!(f.openai().ensure().await.unwrap().1, "template_existing");
    assert!(f.routes().is_empty());
    f.done();
}
