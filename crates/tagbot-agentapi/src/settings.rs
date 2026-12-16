//! tagbot/agent.py y tagbot/__main__.py: configuración de «,agent».
use serde::{Deserialize, Serialize};
use tagbot_core::config::{ConfigError, Env};

pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
pub const NETWORKS: [&str; 2] = ["unrestricted", "limited"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    pub provider: String,
    pub api_key: String,
    pub base_url: String,
    pub openai_api_key: String,
    pub openai_base_url: String,
    pub enabled: bool,
    pub model: String,
    pub effort: String,
    pub daily_limit: u64,
    pub weekly_limit: i64,
    pub daily_budget: f64,
    pub session_budget: f64,
    pub idle_hours: f64,
    pub timeout: u64,
    pub network: String,
    pub bot_name: String,
    pub server_name: String,
    pub agent_id: String,
    pub environment_id: String,
    pub allowed_domains: Vec<String>,
    pub price_input: f64,
    pub price_cached: f64,
    pub price_output: f64,
    pub price_search: f64,
    pub container_size: String,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            provider: "anthropic".into(),
            api_key: String::new(),
            base_url: String::new(),
            openai_api_key: String::new(),
            openai_base_url: "https://api.openai.com/v1".into(),
            enabled: true,
            model: "claude-opus-5-5".into(),
            effort: "medium".into(),
            daily_limit: 1,
            weekly_limit: 5,
            daily_budget: 0.,
            session_budget: 2.,
            idle_hours: 12.,
            timeout: 0,
            network: "unrestricted".into(),
            bot_name: "MAT-473".into(),
            server_name: "Kert House".into(),
            agent_id: String::new(),
            environment_id: String::new(),
            allowed_domains: vec![],
            price_input: 2.,
            price_cached: 0.1,
            price_output: 10.,
            price_search: 0.01,
            // Con «small» (1 CPU y 1 GB) no arranca el visor de vídeo.
            container_size: "large".into(),
        }
    }
}
impl AgentSettings {
    pub fn key(&self) -> &str {
        if self.provider == "openai" {
            &self.openai_api_key
        } else {
            &self.api_key
        }
    }
    pub fn key_name(&self) -> &'static str {
        if self.provider == "openai" {
            "OPENAI_API_KEY"
        } else {
            "ANTHROPIC_API_KEY"
        }
    }
    pub fn ready(&self) -> bool {
        self.enabled && !self.key().is_empty()
    }
    pub fn from_env(env: &Env, bot_name: &str, server_name: &str) -> Result<Self, ConfigError> {
        agent_settings(env, bot_name, server_name)
    }
}
pub fn agent_settings(
    env: &Env,
    bot_name: &str,
    server_name: &str,
) -> Result<AgentSettings, ConfigError> {
    let base = AgentSettings::default();
    let provider = env.text("AGENT_PROVIDER", &base.provider).to_lowercase();
    let default_model = match provider.as_str() {
        "openai" => "gpt-6.1-sol",
        "anthropic" => &base.model,
        _ => {
            return Err(ConfigError::new(
                "AGENT_PROVIDER debe ser anthropic (Claude) u openai (GPT).",
            ));
        }
    };
    let allowed_domains = env
        .text("AGENT_ALLOWED_DOMAINS", "")
        .split([',', ';'])
        .map(crate::py::strip)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    let effort = env.text("AGENT_EFFORT", &base.effort).to_lowercase();
    if !EFFORTS.contains(&effort.as_str()) {
        return Err(ConfigError::new(format!(
            "AGENT_EFFORT debe ser {}.",
            EFFORTS.join(", ")
        )));
    }
    let network = env.text("AGENT_NETWORK", &base.network).to_lowercase();
    if !NETWORKS.contains(&network.as_str()) {
        return Err(ConfigError::new(
            "AGENT_NETWORK debe ser unrestricted (internet abierto) o limited.",
        ));
    }
    // Validar los .env antiguos sin que su límite anterior anule el cupo fijo.
    env.whole_number(
        "AGENT_DAILY_LIMIT",
        base.daily_limit,
        0,
        10000,
        "AGENT_DAILY_LIMIT debe ser un número entre 0 (sin límite) y 10000.",
    )?;
    Ok(AgentSettings {
        provider,
        effort,
        network,
        allowed_domains,
        api_key: env.text("ANTHROPIC_API_KEY", ""),
        base_url: env.text("ANTHROPIC_BASE_URL", ""),
        openai_api_key: env.text("OPENAI_API_KEY", ""),
        openai_base_url: env.text("OPENAI_BASE_URL", &base.openai_base_url),
        enabled: env.switch("AGENT", base.enabled),
        model: env.text("AGENT_MODEL", default_model),
        daily_budget: env.decimal(
            "AGENT_DAILY_BUDGET",
            base.daily_budget,
            0.,
            10000.,
            "AGENT_DAILY_BUDGET debe ser un importe en dólares entre 0 (sin tope) y 10000.",
        )?,
        session_budget: env.decimal(
            "AGENT_SESSION_BUDGET",
            base.session_budget,
            0.05,
            1000.,
            "AGENT_SESSION_BUDGET debe ser un importe en dólares entre 0.05 y 1000.",
        )?,
        idle_hours: env.decimal(
            "AGENT_IDLE_HOURS",
            base.idle_hours,
            0.1,
            720.,
            "AGENT_IDLE_HOURS debe ser un número de horas entre 0.1 y 720.",
        )?,
        timeout: env.whole_number(
            "AGENT_TIMEOUT",
            base.timeout,
            0,
            86400,
            "AGENT_TIMEOUT debe ser un número de segundos entre 0 (sin límite) y 86400.",
        )?,
        bot_name: bot_name.into(),
        server_name: server_name.into(),
        agent_id: env.text("AGENT_ID", ""),
        environment_id: env.text("AGENT_ENVIRONMENT_ID", ""),
        ..base
    })
}
