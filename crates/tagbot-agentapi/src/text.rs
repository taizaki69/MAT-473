//! tagbot/agent.py y tagbot/agent_openai.py: instrucciones, eventos y mensajes.
use crate::{AgentResult, AgentSettings, MAX_OUTPUT_BYTES, MAX_OUTPUT_FILES, array, field, py};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, sync::LazyLock};

pub const AGENT_NAME: &str = "TagBot ,agent";
pub const ENVIRONMENT_NAME: &str = "tagbot-agent";
pub const TEMPLATE_NAME: &str = "tagbot-agent";
pub const PACKAGES: [&str; 6] = [
    "matplotlib",
    "pandas",
    "numpy",
    "requests",
    "pillow",
    "openpyxl",
];
/// Habilidades de Anthropic para documentos; el agente solo lee la que necesita.
const DOCUMENT_SKILLS: [&str; 4] = ["docx", "pdf", "pptx", "xlsx"];
pub const SYSTEM_PROMPT: &str = include_str!("prompt.txt");

pub fn system_prompt(settings: &AgentSettings) -> String {
    let openai = settings.provider == "openai";
    format!(
        include_str!("prompt.txt"),
        bot_name = settings.bot_name,
        server_name = settings.server_name,
        engine = if openai {
            "an OpenAI model"
        } else {
            "Claude, by Anthropic"
        },
        inbox = if openai {
            "/workspace/inbox/"
        } else {
            "/mnt/session/uploads/"
        },
        outbox = if openai {
            "/workspace/outputs/"
        } else {
            "/mnt/session/outputs/"
        },
        extra = if openai {
            " Install whatever you need with pip."
        } else {
            ""
        },
        max_files = MAX_OUTPUT_FILES,
        max_mb = MAX_OUTPUT_BYTES / 1_000_000
    )
}

pub fn agent_definition(settings: &AgentSettings) -> Value {
    // «auto»: el servidor revisa las llamadas dudosas; nadie las aprueba en Discord.
    json!({
        "name": AGENT_NAME,
        "description": format!("Modo agente de {} en Discord (comando ,agent).",settings.bot_name),
        "model": {"id":settings.model,"effort":settings.effort},
        "system": format!("{}\n\n{}", system_prompt(settings), include_str!("claude.txt").trim()),
        "skills": DOCUMENT_SKILLS
            .map(|name| json!({"type":"anthropic","skill_id":name,"version":"latest"})),
        "tools": [{
            "type": "agent_toolset_20260401",
            "default_config": {"enabled":true,"permission_policy":{"type":"auto"}}
        }]
    })
}
/// La habilidad de video compartida con Codex, con las rutas del entorno de Claude.
pub fn video_skill() -> [(&'static str, String); 2] {
    [
        (
            "video-production/SKILL.md",
            include_str!("../skills/video-production/SKILL.md")
                .replace("/workspace/outputs/", "/mnt/session/outputs/")
                .replace(
                    "/workspace/skills/video-production/",
                    "/ruta/de/esta/habilidad/",
                ),
        ),
        (
            "video-production/scripts/review.py",
            include_str!("../skills/video-production/scripts/review.py").to_owned(),
        ),
    ]
}
pub fn environment_config(settings: &AgentSettings) -> Value {
    let networking = if settings.network == "limited" {
        json!({"type":"limited","allow_package_managers":true})
    } else {
        json!({"type":"unrestricted"})
    };
    json!({"type":"cloud","networking":networking})
}
pub fn template_config(settings: &AgentSettings) -> Value {
    let network = if !settings.allowed_domains.is_empty() {
        json!({"access":"restricted","allowed_domains":settings.allowed_domains})
    } else if settings.network == "limited" {
        json!({"access":"disabled"})
    } else {
        json!({"access":"enabled"})
    };
    json!({"name":TEMPLATE_NAME,"network":network,"packages":{"python":PACKAGES}})
}
pub fn fingerprint(value: &Value) -> String {
    let hash = Sha256::digest(py::dumps(value, true).as_bytes());
    hex::encode(&hash[..8])
}
pub fn dollars(amount: &Value) -> f64 {
    py::integer(&py::string(&amount["amount"])).unwrap_or_default() as f64 / 100.
}
pub fn clean_filename(name: &str) -> String {
    let keep: String = name
        .chars()
        .map(|c| {
            if py::alnum(c) || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let result = keep.trim_matches(['.', '_']);
    if result.is_empty() {
        "archivo".into()
    } else {
        result.chars().take(80).collect()
    }
}
pub fn one_line(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut space = false;
    let mut count = 0;
    for c in text.chars() {
        if py::whitespace(c) {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            count += 1;
            space = false
        }
        out.push(c);
        count += 1;
        if count > limit && limit > 0 {
            for _ in limit..=count {
                out.pop();
            }
            out.push('…');
            return out;
        }
    }
    if limit == 0 && count > 0 {
        out.pop();
        out.push('…');
    }
    out
}
pub fn describe_step(name: &str, data: &Value) -> String {
    let path = if py::truthy(&data["file_path"]) {
        &data["file_path"]
    } else {
        &data["path"]
    };
    match name {
        "web_search" | "web_search_call" => {
            let q = if py::truthy(&data["query"]) {
                &data["query"]
            } else {
                &data["action"]["query"]
            };
            if py::truthy(q) {
                format!("🔎 Buscando «{}»", one_line(&py::text(q), 60))
            } else {
                "🔎 Buscando en la web".into()
            }
        }
        "web_fetch" if py::truthy(&data["url"]) => {
            format!("🌐 Leyendo {}", one_line(&py::text(&data["url"]), 60))
        }
        "web_fetch" => "🌐 Leyendo una página".into(),
        "bash" | "command_execution" | "shell" => {
            let raw = py::text(&data["command"]);
            let mut command = raw.as_ref();
            for wrapper in ["/bin/bash -lc ", "bash -lc "] {
                if let Some(rest) = command.strip_prefix(wrapper) {
                    command = rest.trim_matches(['\'', '"'])
                }
            }
            if command.is_empty() {
                "💻 Ejecutando código".into()
            } else {
                format!("💻 `{}`", one_line(&command.replace('`', "´"), 60))
            }
        }
        "read" if py::truthy(path) => format!("📄 Leyendo `{}`", one_line(&py::text(path), 50)),
        "read" => "📄 Leyendo un archivo".into(),
        "write" | "edit" if py::truthy(path) => {
            format!("✍️ Escribiendo `{}`", one_line(&py::text(path), 50))
        }
        "write" | "edit" => "✍️ Escribiendo un archivo".into(),
        "glob" | "grep" => "🗂️ Buscando en los archivos".into(),
        "message" => format!("💬 {}", one_line(&py::text(&data["text"]), 80)),
        _ => format!("🛠️ {}", one_line(name, 40)),
    }
}

pub fn to_input(content: &[Value]) -> Value {
    let parts = content
        .iter()
        .map(|block| {
            if block["type"] == "image" {
                let source = &block["source"];
                let url = format!(
                    "data:{};base64,{}",
                    field(source, "media_type"),
                    field(source, "data")
                );
                let mut image = json!({"type":"input_image"});
                image["image_url"] = Value::String(url);
                image
            } else {
                let text = block.get("text").map(py::string).unwrap_or_default();
                json!({"type":"input_text","text":text})
            }
        })
        .collect();
    let mut user = json!({"role":"user"});
    user["content"] = Value::Array(parts);
    Value::Array(vec![user])
}

static WORKSPACE_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[([^\]]+)\]\((?:sandbox:)?/workspace/[^)]*\)").expect("patrón constante")
});
static WEB_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[([^\]]+)\]\((https?://[^)\s\x1c-\x1f]+)\)").expect("patrón constante")
});
pub fn clean_text(text: &str) -> Cow<'_, str> {
    if !text.contains('[') {
        return Cow::Borrowed(py::strip(text));
    }
    let workspace = WORKSPACE_LINK.replace_all(text, "`$1`");
    let cleaned = WEB_LINK.replace_all(&workspace, "[$1](<$2>)");
    if matches!(workspace, Cow::Borrowed(_)) && matches!(cleaned, Cow::Borrowed(_)) {
        Cow::Borrowed(py::strip(text))
    } else {
        Cow::Owned(py::strip(&cleaned).to_owned())
    }
}

pub fn read_items(items: &[Value], turn_id: &str, result: &mut AgentResult) {
    let mut messages = Vec::new();
    let mut finals = Vec::new();
    let mut after_tool = 0;
    for item in items.iter().filter(|v| v["turn_id"] == turn_id) {
        let name = match field(item, "type") {
            "message" if item["role"] == "assistant" => {
                let text = array(&item["content"])
                    .iter()
                    .filter(|part| part["type"] == "output_text" && py::truthy(&part["text"]))
                    .map(|part| clean_text(&py::string(&part["text"])).into_owned())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let text = py::strip(&text);
                if !text.is_empty() {
                    if item["phase"] == "final_answer" {
                        finals.push(messages.len())
                    }
                    messages.push(text.to_owned());
                }
                continue;
            }
            "command_execution" => "shell",
            kind => match kind.strip_suffix("_call") {
                Some(name) => name,
                None => continue,
            },
        };
        *result.tools.entry(name.into()).or_default() += 1;
        after_tool = messages.len();
    }
    result.text = if !finals.is_empty() {
        finals
            .into_iter()
            .map(|i| messages[i].as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    } else if after_tool < messages.len() {
        messages[after_tool..].join("\n\n")
    } else {
        messages.pop().unwrap_or_default()
    };
}
