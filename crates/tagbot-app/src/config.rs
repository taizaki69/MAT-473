//! Config de tagbot/bot.py y load_config de tagbot/__main__.py.
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, BTreeSet};
use tagbot_agentapi::AgentSettings;
use tagbot_ai::ChatSettings;
use tagbot_core::config::{ConfigError, Env, discord_id};
use tagbot_imaging::ImageSettings;
use tagbot_web::WebSettings;

const GUESS: u64 = 100000000000000001;

// Sin Debug: contiene las claves de los proveedores.
#[derive(Clone)]
pub struct Config {
    pub prefix: String,
    pub database_path: String,
    pub guild_id: Option<u64>,
    pub ai_guilds: BTreeSet<u64>,
    pub ai_admins: BTreeSet<u64>,
    pub backup_keep: i64,
    pub chat: ChatSettings,
    pub images: ImageSettings,
    pub agent: AgentSettings,
    pub guess_user_id: Option<u64>,
    pub guess_name: String,
    pub web: WebSettings,
    pub economy: Economy,
}

/// Nombre y emoji de la moneda de un servidor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Currency {
    pub name: String,
    pub emoji: String,
}
impl Default for Currency {
    fn default() -> Self {
        Self {
            name: "TEGCpoints".into(),
            emoji: "tegcoin".into(),
        }
    }
}

/// El evento del token: boletos entre `start` y `end`, sorteo al terminar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenEvent {
    pub guild: u64,
    pub channel: u64,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// Lo que cambia de un servidor a otro en la economía. Todo apagado por defecto.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Economy {
    pub currencies: BTreeMap<u64, Currency>,
    pub starboard_bots: BTreeSet<u64>,
    pub starboard_channels: BTreeSet<u64>,
    /// Servidor y canal de votación del bote común.
    pub pot: Option<(u64, u64)>,
    pub token_guilds: BTreeSet<u64>,
    pub event: Option<TokenEvent>,
}
impl Economy {
    pub fn currency(&self, guild: u64) -> Currency {
        self.currencies.get(&guild).cloned().unwrap_or_default()
    }
    pub fn pot_guild(&self, guild: u64) -> bool {
        self.pot.is_some_and(|(g, _)| g == guild)
    }
    pub fn tokens_in(&self, guild: u64) -> bool {
        self.token_guilds.contains(&guild)
    }
    pub fn event_in(&self, guild: u64) -> Option<&TokenEvent> {
        self.event.as_ref().filter(|e| e.guild == guild)
    }
    pub fn from_env(env: &Env) -> Result<Self, ConfigError> {
        let mut currencies = BTreeMap::new();
        for item in env
            .text("POINTS_CURRENCIES", "")
            .split([';', ','])
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let bad = || {
                ConfigError::new(
                    "POINTS_CURRENCIES: usa servidor:Nombre:emoji, separados por punto y coma.",
                )
            };
            let mut parts = item.split(':').map(str::trim);
            let (Some(g), Some(name), Some(emoji), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                return Err(bad());
            };
            let ok = |s: &str| {
                (1..=32).contains(&s.chars().count())
                    && s.chars().all(|c| c.is_alphanumeric() || c == '_')
            };
            if !ok(name) || !ok(emoji) {
                return Err(bad());
            }
            currencies.insert(
                discord_id(g, "POINTS_CURRENCIES")?,
                Currency {
                    name: name.into(),
                    emoji: emoji.into(),
                },
            );
        }
        let optional = |name: &str| {
            let raw = env.text(name, "");
            (!raw.is_empty())
                .then(|| discord_id(&raw, name))
                .transpose()
        };
        let pot = match (optional("POT_GUILD_ID")?, optional("POT_CHANNEL_ID")?) {
            (Some(g), Some(c)) => Some((g, c)),
            (None, None) => None,
            _ => {
                return Err(ConfigError::new(
                    "POT_GUILD_ID y POT_CHANNEL_ID van juntos.",
                ));
            }
        };
        let event = match optional("TOKEN_EVENT_GUILD_ID")? {
            None => None,
            Some(guild) => {
                let date = |name: &str| {
                    DateTime::parse_from_rfc3339(&env.text(name, ""))
                        .map(|t| t.to_utc())
                        .map_err(|_| {
                            ConfigError::new(format!(
                                "{name} tiene que ser una fecha RFC 3339, como 2026-12-31T23:59:59-05:00."
                            ))
                        })
                };
                let channel = optional("TOKEN_EVENT_CHANNEL_ID")?.ok_or_else(|| {
                    ConfigError::new("Falta TOKEN_EVENT_CHANNEL_ID para anunciar el sorteo.")
                })?;
                let (start, end) = (date("TOKEN_EVENT_START")?, date("TOKEN_EVENT_END")?);
                if start >= end {
                    return Err(ConfigError::new(
                        "TOKEN_EVENT_START tiene que ser antes de TOKEN_EVENT_END.",
                    ));
                }
                Some(TokenEvent {
                    guild,
                    channel,
                    start,
                    end,
                })
            }
        };
        Ok(Self {
            currencies,
            starboard_bots: env.id_list("STARBOARD_BOT_IDS")?,
            starboard_channels: env.id_list("STARBOARD_CHANNEL_IDS")?,
            pot,
            token_guilds: env.id_list("TOKEN_GUILD_IDS")?,
            event,
        })
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            prefix: ",".into(),
            database_path: "data/tags.sqlite3".into(),
            guild_id: None,
            ai_guilds: Default::default(),
            ai_admins: Default::default(),
            backup_keep: 7,
            chat: ChatSettings::default(),
            images: ImageSettings::default(),
            agent: AgentSettings::default(),
            guess_user_id: Some(GUESS),
            guess_name: "Kert".into(),
            web: WebSettings::default(),
            economy: Economy::default(),
        }
    }
}

pub fn load_config(env: &Env) -> Result<Config, ConfigError> {
    let base = Config::default();
    let prefix = env.get("COMMAND_PREFIX").unwrap_or(&base.prefix);
    if !(1..=10).contains(&prefix.chars().count()) {
        return Err(ConfigError::new(
            "COMMAND_PREFIX debe tener entre 1 y 10 caracteres.",
        ));
    }
    let guild = env.text("DISCORD_GUILD_ID", "");
    let guild_id = (!guild.is_empty())
        .then(|| discord_id(&guild, "DISCORD_GUILD_ID"))
        .transpose()?;
    let guess = env.text("GUESS_USER_ID", &GUESS.to_string());
    let guess_user_id = match guess.to_ascii_lowercase().as_str() {
        "0" | "off" | "no" | "none" => None,
        _ => Some(discord_id(&guess, "GUESS_USER_ID")?),
    };
    let ai_guilds = env.id_list("AI_GUILD_IDS")?;
    let ai_admins = env.id_list("AI_ADMIN_IDS")?;
    let chat = ChatSettings::from_env(env)?;
    let fallback = guild_id.or_else(|| {
        if ai_guilds.len() == 1 {
            ai_guilds.first().copied()
        } else {
            None
        }
    });
    Ok(Config {
        prefix: prefix.into(),
        database_path: env.text("DATABASE_PATH", &base.database_path),
        guild_id,
        ai_guilds,
        ai_admins,
        backup_keep: env.whole_number(
            "BACKUP_KEEP",
            7,
            0,
            365,
            "BACKUP_KEEP debe ser un número entre 0 (desactivado) y 365.",
        )? as i64,
        images: ImageSettings::from_env(env)?,
        agent: AgentSettings::from_env(env, &chat.bot_name, &chat.server_name)?,
        chat,
        guess_user_id,
        guess_name: env
            .text("GUESS_NAME", &base.guess_name)
            .chars()
            .take(32)
            .collect(),
        web: WebSettings::from_env(env, fallback)?,
        economy: Economy::from_env(env)?,
    })
}
