//! tagbot/agent.py (anthropic 2.18) y tagbot/agent_openai.py: transporte y reintentos.
use crate::{
    AgentError, AgentSettings, BETA, MANAGED_BETA, OpenAIAgentClient, error, explain, generic, py,
};
use bytes::Bytes;
use reqwest::{Client, Method, Response, header::HeaderMap, multipart};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime};
use tokio::time::sleep;
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(120);
pub const ANTHROPIC_VERSION: &str = "2026-10-21";

/// Un solo grupo de conexiones para ambos proveedores. El SSE puede durar horas:
/// en Claude el límite se aplica a cada lectura, en OpenAI a toda la petición.
pub fn http_client() -> reqwest::Result<Client> {
    Client::builder()
        .connect_timeout(TIMEOUT)
        .read_timeout(TIMEOUT)
        .retry(reqwest::retry::never())
        .build()
}

pub(crate) struct Http<'a> {
    client: &'a Client,
    base: &'a str,
    key: &'a str,
    openai: bool,
}
enum Payload<'a> {
    Get,
    Json(Bytes, Option<String>),
    File(&'a str, Bytes),
    Files(&'a [(&'a str, String)]),
    Stream,
    Download,
}
enum Reply {
    Body(Bytes),
    Stream(Response),
}

impl<'a> Http<'a> {
    pub fn anthropic(client: &'a Client, s: &'a AgentSettings) -> Self {
        Self {
            client,
            key: &s.api_key,
            base: if s.base_url.is_empty() {
                "https://api.anthropic.com"
            } else {
                &s.base_url
            },
            openai: false,
        }
    }
    pub fn openai(client: &'a Client, s: &'a AgentSettings) -> Self {
        Self {
            client,
            key: &s.openai_api_key,
            base: &s.openai_base_url,
            openai: true,
        }
    }
    pub async fn get(&self, path: &str) -> Result<Value, AgentError> {
        self.json(path, Payload::Get).await
    }
    pub async fn post(&self, path: &str, body: Value) -> Result<Value, AgentError> {
        self.post_json(path, body, None).await
    }
    pub async fn event(&self, path: &str, body: Value) -> Result<Value, AgentError> {
        // La clave de idempotencia se conserva en todos los intentos.
        self.post_json(path, body, Some(Uuid::new_v4().simple().to_string()))
            .await
    }
    async fn post_json(
        &self,
        path: &str,
        body: Value,
        key: Option<String>,
    ) -> Result<Value, AgentError> {
        // Serializar solo una vez, incluso si se repite una subida en base64.
        let openai = self.openai;
        let encode = move || {
            if openai {
                Ok(Bytes::from(py::dumps(&body, false)))
            } else {
                serde_json::to_vec(&body)
                    .map(Bytes::from)
                    .map_err(|_| generic())
            }
        };
        let bytes = if path.ends_with("/events") || path.ends_with("/files") {
            tokio::task::spawn_blocking(encode)
                .await
                .map_err(|_| generic())??
        } else {
            encode()?
        };
        self.json(path, Payload::Json(bytes, key)).await
    }
    pub async fn upload(&self, name: &str, data: Bytes) -> Result<Value, AgentError> {
        self.json("/v1/files", Payload::File(name, data)).await
    }
    /// Una habilidad es una carpeta: el nombre de cada parte lleva su ruta relativa.
    pub async fn upload_all(
        &self,
        path: &str,
        files: &[(&str, String)],
    ) -> Result<Value, AgentError> {
        self.json(path, Payload::Files(files)).await
    }
    async fn json(&self, path: &str, payload: Payload<'_>) -> Result<Value, AgentError> {
        let Reply::Body(body) = self.request(path, payload).await? else {
            return Err(generic());
        };
        if body.is_empty() {
            return Ok(json!({}));
        }
        let parsed = if body.len() > 65536 {
            tokio::task::spawn_blocking(move || serde_json::from_slice::<Value>(&body))
                .await
                .map_err(|_| generic())?
        } else {
            serde_json::from_slice(&body)
        };
        match parsed {
            Ok(data) if data.is_object() => Ok(data),
            _ if self.openai => Ok(json!({})),
            _ => Err(generic()),
        }
    }
    pub async fn download(&self, path: &str) -> Result<Bytes, AgentError> {
        let Reply::Body(body) = self.request(path, Payload::Download).await? else {
            return Err(generic());
        };
        Ok(body)
    }
    pub async fn stream(&self, path: &str) -> Result<Response, AgentError> {
        let Reply::Stream(stream) = self.request(path, Payload::Stream).await? else {
            return Err(generic());
        };
        Ok(stream)
    }
    async fn request(&self, path: &str, payload: Payload<'_>) -> Result<Reply, AgentError> {
        let url = format!("{}{path}", self.base.trim_end_matches('/'));
        let method = match payload {
            Payload::Json(..) | Payload::File(..) | Payload::Files(..) => Method::POST,
            _ => Method::GET,
        };
        let safe = method == Method::GET || matches!(payload, Payload::Json(_, Some(_)));
        for attempt in 0..=2 {
            let mut req = self
                .client
                .request(method.clone(), &url)
                .bearer_auth(self.key);
            if self.openai {
                req = req.header("OpenAI-Beta", BETA).timeout(TIMEOUT);
            } else {
                req = req
                    .header("anthropic-version", ANTHROPIC_VERSION)
                    .header("x-stainless-retry-count", attempt)
                    .header("x-stainless-read-timeout", "120")
                    .header(
                        "accept",
                        if matches!(payload, Payload::Download) {
                            "application/binary"
                        } else {
                            "application/json"
                        },
                    );
                if !matches!(
                    payload,
                    Payload::Download | Payload::File(..) | Payload::Files(..)
                ) {
                    req = req.header("anthropic-beta", MANAGED_BETA)
                }
            }
            match &payload {
                Payload::Json(bytes, key) => {
                    req = req
                        .header("content-type", "application/json")
                        .body(bytes.clone());
                    if let Some(key) = key {
                        req = req.header("Idempotency-Key", key)
                    }
                }
                Payload::File(name, bytes) => {
                    let mime = py::mime(name);
                    let part =
                        multipart::Part::stream_with_length(bytes.clone(), bytes.len() as u64)
                            .file_name(name.to_string())
                            .mime_str(mime)
                            .map_err(|_| generic())?;
                    req = req.multipart(multipart::Form::new().part("file", part));
                }
                Payload::Files(files) => {
                    let form = files
                        .iter()
                        .fold(multipart::Form::new(), |form, (name, text)| {
                            let part =
                                multipart::Part::text(text.clone()).file_name(name.to_string());
                            form.part("files[]", part)
                        });
                    req = req.multipart(form);
                }
                _ => {}
            }
            let mut headers = HeaderMap::new();
            let mut status = 0;
            let response = match req.send().await {
                Ok(mut response) => {
                    if response.status().is_success() && matches!(payload, Payload::Stream) {
                        return Ok(Reply::Stream(response));
                    }
                    status = response.status().as_u16();
                    std::mem::swap(&mut headers, response.headers_mut());
                    if matches!(payload, Payload::Download) {
                        // El tamaño del índice de artefactos es orientativo. Acotar también
                        // las transferencias sin Content-Length antes de reservar el cuerpo.
                        if response
                            .content_length()
                            .is_some_and(|n| n > crate::MAX_OUTPUT_BYTES)
                        {
                            return Err(generic());
                        }
                        let mut data = Vec::new();
                        loop {
                            match response.chunk().await {
                                Ok(Some(chunk)) => {
                                    if data.len().saturating_add(chunk.len())
                                        > crate::MAX_OUTPUT_BYTES as usize
                                    {
                                        return Err(generic());
                                    }
                                    data.extend_from_slice(&chunk);
                                }
                                Ok(None) => break Ok(Bytes::from(data)),
                                Err(e) => break Err(e),
                            }
                        }
                    } else {
                        response.bytes().await
                    }
                }
                Err(e) => Err(e),
            };
            let retry = if self.openai {
                response.is_err() || (safe && matches!(status, 429 | 500 | 502 | 503 | 504))
            } else {
                match header(&headers, "x-should-retry") {
                    Some("false") => false,
                    Some("true") => response.is_err() || status >= 400,
                    _ => response.is_err() || matches!(status, 408 | 409 | 429 | 500..),
                }
            };
            if retry && attempt < 2 {
                sleep(if self.openai {
                    Duration::from_secs(1 + attempt)
                } else {
                    retry_delay(&headers, attempt)
                })
                .await;
                continue;
            }
            let body = response.map_err(|_| {
                if self.openai {
                    tracing::warn!("OpenAI no respondió ({method} {path})");
                    error("No pude conectar con OpenAI. Prueba de nuevo en un momento.")
                } else {
                    explain(None, "")
                }
            })?;
            if status >= 400 {
                let mut err = if self.openai {
                    OpenAIAgentClient::error_for(
                        status,
                        &serde_json::from_slice(&body).unwrap_or_default(),
                        path,
                    )
                } else {
                    explain(Some(status), &String::from_utf8_lossy(&body))
                };
                err.status = Some(status);
                return Err(err);
            }
            return Ok(Reply::Body(body));
        }
        Err(generic())
    }
}

fn header<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    headers.get(key)?.to_str().ok()
}
fn retry_delay(headers: &HeaderMap, attempt: u64) -> Duration {
    let retry = header(headers, "retry-after-ms")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .map(|ms| ms / 1000.)
        .or_else(|| {
            let value = header(headers, "retry-after")?;
            value.trim().parse().ok().or_else(|| {
                Some(
                    httpdate::parse_http_date(value)
                        .ok()?
                        .duration_since(SystemTime::now())
                        .ok()?
                        .as_secs_f64(),
                )
            })
        });
    if let Some(secs) = retry.filter(|s| *s > 0.) {
        return Duration::from_secs_f64(secs.min(4_294_967.));
    }
    Duration::from_secs_f64(
        (0.5 * 2f64.powi(attempt as i32)).min(8.) * (1. - 0.25 * rand::random::<f64>()),
    )
}
