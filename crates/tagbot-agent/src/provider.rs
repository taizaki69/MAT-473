//! tagbot/agent.py y agent_openai.py: selección del proveedor de una conversación.
use crate::{Key, progress::Progress};
use futures::future::BoxFuture;
use tagbot_agentapi::{
    AgentClient, AgentResult, MAX_IMAGE_URL, OpenAIAgentClient, Session, http_client,
};
use tagbot_app::App;
use tagbot_core::storage::AgentSession;
use tagbot_discord::{Error, Result, Value};

const MAX_INLINE_IMAGE: usize = 3_500_000;

pub enum Provider {
    Claude(AgentClient),
    OpenAI(OpenAIAgentClient),
}

impl Provider {
    pub fn new(app: &App) -> Result<Self> {
        let settings = app.config.agent.clone();
        let client = http_client().map_err(Error::internal)?;
        let store = app.store.clone();
        Ok(if settings.provider == "openai" {
            Self::OpenAI(OpenAIAgentClient::new(settings, store, client))
        } else {
            Self::Claude(AgentClient::new(settings, store, client))
        })
    }
    pub fn expired(&self, row: &AgentSession) -> bool {
        match self {
            Self::Claude(c) => c.expired(row),
            Self::OpenAI(c) => c.expired(row),
        }
    }
    pub async fn session_for(&self, (g, u): Key) -> Result<Session> {
        Ok(match self {
            Self::Claude(c) => c.session_for(g, u).await?,
            Self::OpenAI(c) => c.session_for(g, u).await?,
        })
    }
    pub async fn interrupt(&self, sid: &str) -> Result {
        match self {
            Self::Claude(c) => c.interrupt(sid).await?,
            Self::OpenAI(c) => c.interrupt(sid).await?,
        }
        Ok(())
    }
    /// Si la imagen cabe dentro del propio mensaje; si no, va como archivo del entorno.
    pub fn fits_inline(&self, kind: &str, bytes: usize) -> bool {
        match self {
            Self::Claude(_) => bytes <= MAX_INLINE_IMAGE,
            Self::OpenAI(_) => {
                "data:;base64,".len() + kind.len() + bytes.div_ceil(3) * 4 <= MAX_IMAGE_URL
            }
        }
    }
    /// Claude ve la imagen del mensaje, pero solo puede editarla o usarla si también es un archivo.
    pub fn saves_images(&self) -> bool {
        matches!(self, Self::Claude(_))
    }
    pub async fn upload(&self, sid: &str, name: &str, data: &[u8]) -> Result<Option<String>> {
        Ok(match self {
            Self::Claude(c) => Some(c.upload(sid, name, data).await?),
            Self::OpenAI(c) => c.upload(sid, name, data).await?,
        })
    }
    pub async fn run(
        &self,
        sid: &str,
        content: &[Value],
        previous: f64,
        progress: &Progress,
        start: impl FnOnce() -> bool + Send,
    ) -> Result<AgentResult> {
        let mut step = |text| -> BoxFuture<'static, ()> {
            progress.step(text);
            Box::pin(std::future::ready(()))
        };
        Ok(match self {
            Self::Claude(c) => {
                c.run_guarded(sid, content, previous, Some(&mut step), start)
                    .await?
            }
            Self::OpenAI(c) => {
                c.run_guarded(sid, content, previous, Some(&mut step), start)
                    .await?
            }
        })
    }
}
