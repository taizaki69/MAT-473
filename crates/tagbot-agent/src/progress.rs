//! tagbot/agent.py: estado efímero de las tareas largas.
use super::send;
use parking_lot::Mutex;
use std::{collections::VecDeque, time::Duration};
use tagbot_discord::{Context, Error, Result, id, messages::code};
use tokio::time::{Instant, sleep};

pub struct Progress {
    started: Instant,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    channel: Option<u64>,
    phase: &'static str,
    steps: VecDeque<String>,
    updates: usize,
    last: Option<Instant>,
}
impl State {
    fn current(&self) -> &str {
        self.steps.back().map(String::as_str).unwrap_or("Pensando…")
    }
}

impl Progress {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            state: Mutex::default(),
        }
    }
    pub fn phase(&self, channel: u64, phase: &'static str) {
        let mut state = self.state.lock();
        state.channel = Some(channel);
        state.phase = phase;
    }

    #[cfg(test)]
    pub fn current(&self) -> String {
        self.state.lock().current().to_owned()
    }

    pub fn step(&self, text: String) {
        if text.is_empty() {
            return;
        }
        let mut state = self.state.lock();
        state.updates += 1;
        state.last = Some(Instant::now());
        if state.steps.back() != Some(&text) {
            if state.steps.len() == 4 {
                state.steps.pop_front();
            }
            state.steps.push_back(text)
        }
    }

    fn duration(s: u64) -> String {
        if s >= 60 {
            format!("{} min {} s", s / 60, s % 60)
        } else {
            format!("{s} s")
        }
    }

    fn summary(&self, state: &State) -> String {
        let mut summary = format!(
            "{} · {}",
            state.phase,
            Self::duration(self.started.elapsed().as_secs())
        );
        if let Some(last) = state.last {
            summary.push_str(&format!(
                " · avisos: {} · último hace {}",
                state.updates,
                Self::duration(last.elapsed().as_secs())
            ));
        }
        summary
    }

    pub fn status(&self, channel: u64) -> String {
        let state = self.state.lock();
        let mut text = self.summary(&state);
        // El comando de estado puede llegar desde otro canal con otro público.
        if state.channel == Some(channel) {
            for step in &state.steps {
                text.push_str("\n- ");
                text.push_str(step);
            }
        }
        text
    }

    pub(crate) fn render(&self, prefix: &str) -> String {
        let state = self.state.lock();
        let mut text = if state.channel.is_some() {
            format!("⏳ **{}**", self.summary(&state))
        } else {
            format!(
                "⏳ **Trabajando…** · {}",
                Self::duration(self.started.elapsed().as_secs())
            )
        };
        if state.steps.is_empty() && state.channel.is_none() {
            text.push_str("\n-# 🧠 ");
            text.push_str(state.current());
        }
        for step in &state.steps {
            text.push_str("\n-# ");
            text.push_str(step)
        }
        text.push_str(&format!(
            "\n-# {} lo para.",
            code(&format!("{prefix}agent stop"))
        ));
        text.chars().take(1900).collect()
    }

    // En Python EVERY es 6 s, pero el bucle duerme EVERY / 3, incluso entre ediciones.
    pub async fn track<T>(
        &self,
        ctx: &Context,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let mut message = None;
        let mut shown = String::new();
        let result = {
            let refresh = async {
                sleep(Duration::from_secs(8)).await;
                loop {
                    let text = self.render(ctx.bot.prefix());
                    if text != shown {
                        let response = match message {
                            Some(mid) => ctx.edit(ctx.channel_id(), mid, text.clone()).await,
                            None => send(ctx, text.clone().into(), true).await,
                        };
                        match response {
                            Ok(m) => {
                                message = message.or_else(|| id(&m["id"]));
                                shown = text
                            }
                            // Un mensaje borrado o sin permiso no se recupera reintentando cada 2 s.
                            Err(Error::Http(403 | 404, _)) => {
                                message = None;
                                return;
                            }
                            Err(e) => {
                                tracing::debug!("No se pudo actualizar el estado del agente: {e}")
                            }
                        }
                    }
                    sleep(Duration::from_secs(2)).await;
                }
            };
            tokio::pin!(work);
            tokio::select! {biased; result=&mut work=>result, _=refresh=>work.await}
        };
        if let Some(mid) = message {
            let _ = ctx
                .bot
                .rest()
                .delete(format!("channels/{}/messages/{mid}", ctx.channel_id()))
                .await;
        }
        result
    }
}
