//! Estado compartido y políticas de tagbot/bot.py y sus cogs.
mod config;
mod locks;
mod policy;
pub mod ports;
pub mod presentation;
pub mod services;
pub mod util;
pub mod views;
use chrono::{DateTime, Utc};
pub use config::{Config, Currency, Economy, TokenEvent, load_config};
pub use locks::{LOCKED, Lock, LockChange, LockIndex};
pub use policy::{DEFAULT_GOAL, ImageReservation, parse_goal};
pub use presentation::{display_name, message_options};
use regex::Regex;
pub use services::{Refresh, TagServices, message_json, message_media, render_async};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tagbot_core::{Store, StoreResult, TagError, errors::Kind};
use tagbot_discord::{Bot, Builder, Context, Result};
use tagbot_imaging::OpenAIImages;
use tagbot_net::{HTTPClient, MediaCache};
pub use util::{EarlyTyping, avatar_url, find_person, message_image_urls};

pub struct App {
    pub config: Config,
    pub store: Store,
    pub tag_http: HTTPClient,
    pub media_cache: MediaCache,
    pub started_at: DateTime<Utc>,
    pub locks: Arc<LockIndex>,
    // El importador escribe SQL directamente. Serializarlo con cambios de lock
    // evita que aparezca uno entre la comprobación y la escritura del lote.
    lock_changes: parking_lot::Mutex<()>,
    pub name_pattern: Regex,
    pub image_client: OpenAIImages,
}
pub fn app(ctx: &Context) -> Result<&Arc<App>> {
    ctx.bot.state::<Arc<App>>()
}
impl App {
    /// Abrir antes del bucle o desde spawn_blocking.
    pub fn open(config: Config) -> anyhow::Result<Arc<Self>> {
        let store = Store::open(&config.database_path)?;
        Self::with_store(config, store)
    }
    pub fn memory(mut config: Config) -> anyhow::Result<Arc<Self>> {
        config.database_path = ":memory:".into();
        Self::open(config)
    }
    pub fn with_store(config: Config, store: Store) -> anyhow::Result<Arc<Self>> {
        let base = config
            .chat
            .bot_name
            .split(['-', ' '])
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(r"[-\s]?");
        let name_pattern = Regex::new(&format!(r"(?i)^\s*{base}\b[\s,:;!]*"))?;
        // También se puede construir Config sin pasar por el lector del entorno.
        // Rechazar la calidad sin precio antes de enviar una petición facturable.
        anyhow::ensure!(
            tagbot_imaging::images::estimate_cost(&config.images.quality).is_some(),
            "IMAGE_QUALITY debe ser low, medium, high."
        );
        let image_client = OpenAIImages::new(config.images.clone())?;
        let tag_http = HTTPClient::new()?;
        let locks = LockIndex::load(&store)?;
        Ok(Arc::new(Self {
            config,
            store,
            tag_http,
            media_cache: MediaCache::default(),
            started_at: Utc::now(),
            locks,
            lock_changes: parking_lot::Mutex::new(()),
            name_pattern,
            image_client,
        }))
    }

    pub fn builder(self: &Arc<Self>) -> Builder {
        let mut b = Builder::new(&self.config.prefix);
        install(&mut b, self.clone());
        b
    }

    /// Llamar desde spawn_blocking después de descargar el archivo.
    pub fn import_tags(
        &self,
        payload: &[u8],
        guild: u64,
        author: u64,
        replace: bool,
    ) -> StoreResult<tagbot_core::ImportReport> {
        let _guard = self.lock_changes.lock();
        self.tag_guard(guild, author)?;
        tagbot_core::import_tags(&self.store, payload, guild, author, replace)
    }

    pub fn backup_if_due(&self) -> StoreResult<Option<PathBuf>> {
        if self.config.database_path == ":memory:" || self.config.backup_keep <= 0 {
            return Ok(None);
        }
        let directory = Path::new(&self.config.database_path).with_file_name("backups");
        let mut newest = None;
        match std::fs::read_dir(&directory) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    if name.starts_with("tags-") && name.ends_with(".sqlite3") {
                        newest = newest.max(Some(entry.path()));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if let Some(path) = newest
            && SystemTime::now()
                .duration_since(path.metadata()?.modified()?)
                .unwrap_or_default()
                < Duration::from_secs(23 * 3600)
        {
            return Ok(None);
        }
        self.store.backup(directory, self.config.backup_keep)
    }

    /// El binario arranca una sola copia y espera a que termine antes de cerrar SQLite.
    pub async fn backup_loop(self: Arc<Self>, stop: tagbot_discord::CancellationToken) {
        if self.config.database_path == ":memory:" || self.config.backup_keep <= 0 {
            return;
        }
        let mut timer = tokio::time::interval(Duration::from_secs(3600));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {biased; _=stop.cancelled()=>break,_=timer.tick()=>{}}
            let this = self.clone();
            match tokio::task::spawn_blocking(move || this.backup_if_due()).await {
                Ok(Ok(Some(path))) => {
                    tracing::info!("Copia de seguridad creada: {}", path.display())
                }
                Ok(Ok(None)) => {}
                Ok(Err(e)) => tracing::error!("No se pudo crear la copia de seguridad: {e}"),
                Err(e) => tracing::error!("No se pudo crear la copia de seguridad: {e}"),
            }
        }
    }
}
pub fn install(b: &mut Builder, state: Arc<App>) {
    b.state(state);
    b.dynamic_item(
        r"taglist:(first|previous|next|last)",
        tagbot_discord::ui::View::persistent(|c| async move {
            c.send_ephemeral(tagbot_discord::messages::notice(views::EXPIRED))
                .await;
            Ok(())
        }),
    )
    .expect("patrón fijo de paginación");
    b.global_check(|ctx| {
        if ctx.command.as_ref().is_some_and(|c| {
            matches!(
                c.meta.name.as_str(),
                "tag create" | "tag edit" | "tag append" | "tag import"
            )
        }) && app(ctx)?.uwu_mode(ctx.guild_id(), ctx.user_id()).is_some()
        {
            return Err(TagError::of(Kind::LockedOut, LOCKED).into());
        }
        Ok(())
    });
    b.send_hook(|mut ctx, delivery, out| async move {
        let state = app(&ctx)?;
        let mut guild = ctx.guild_id();
        // Igual que el listener de uwulock ante eventos parciales. Nunca inferir
        // el servidor solo por el autor: también puede estar hablando por MD.
        if guild.is_none() && !state.locks.is_empty() && ctx.channel_id() != 0 {
            guild = ctx
                .bot
                .cache()
                .guilds()
                .into_iter()
                .find(|g| g.channel(ctx.channel_id()).is_some())
                .map(|g| g.id);
        }
        let Some(mode) = state.uwu_mode(guild, ctx.user_id()) else {
            return Ok(vec![out]);
        };
        if ctx.guild_id().is_none()
            && let Some(g) = guild
        {
            Arc::make_mut(&mut ctx.raw)["guild_id"] = tagbot_discord::json!(g.to_string());
        }
        let files = ctx.command.as_ref().is_none_or(|c| {
            matches!(
                c.meta.cog.as_str(),
                "Tags" | "Chat" | "Images" | "Media" | "Agent"
            )
        });
        // Si falta el conversor, nunca publicar el contenido original.
        ctx.bot
            .state::<Arc<dyn ports::Sealer>>()?
            .seal(&ctx, delivery, out, mode, files)
            .await
    });
}
/// Comprobación del montaje completo en el ensayo sin conexión.
pub fn check_features(bot: &Bot) -> Result {
    bot.state::<Arc<App>>()?;
    bot.state::<Arc<dyn ports::Sealer>>()?;
    bot.state::<Arc<dyn ports::Images>>()?;
    bot.state::<Arc<dyn ports::AgentControl>>()?;
    bot.state::<Arc<dyn ports::Help>>()?;
    Ok(())
}
