//! Páginas, selector y lista para el chat de tagbot/help.py y chat/service.py.
use crate::{
    arg, menu,
    points::{COOLDOWN, MESSAGE_CAP},
    reply_view,
    shop::ITEMS,
    space, titled,
};
use std::sync::Arc;
use tagbot_app::{App, DEFAULT_GOAL, ports::Help};
use tagbot_discord::{
    Bot, Builder, Command, Context, Out, Result, Value, json,
    messages::code,
    ui::{row, select},
};
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

struct Topic {
    key: &'static str,
    emoji: &'static str,
    title: &'static str,
    commands: &'static [&'static str],
    words: &'static [&'static str],
}
const TOPICS: &[Topic] = &[
    Topic {
        key: "tags",
        emoji: "🏷️",
        title: "Tags",
        commands: &["t nombre", "t create", "t list", "t random", "guess"],
        words: &["tag", "t", "juegos", "juego", "guess"],
    },
    Topic {
        key: "ia",
        emoji: "💬",
        title: "IA",
        commands: &[
            "ask",
            "agent",
            "imagine",
            "edit",
            "mashup",
            "interrogate",
            "uso",
        ],
        words: &[
            "ai", "chat", "ask", "agente", "agent", "imagenes", "imagen", "images", "imagine",
        ],
    },
    Topic {
        key: "media",
        emoji: "🎬",
        title: "Vídeos y fotos",
        commands: &["dl", "convert", "caption", "meme", "speed"],
        words: &[
            "medios", "video", "videos", "dl", "convert", "efectos", "effects",
        ],
    },
    Topic {
        key: "puntos",
        emoji: "🔥",
        title: "Rachas y TEGCpoints",
        commands: &["perfil", "tienda", "pagar", "top"],
        words: &[
            "perfil",
            "racha",
            "rachas",
            "tp",
            "tegcpoints",
            "tienda",
            "shop",
            "points",
            "top",
        ],
    },
];
fn plain(text: &str) -> String {
    text.trim_matches(space)
        .to_lowercase()
        .nfkd()
        .filter(|&c| canonical_combining_class(c) == 0)
        .collect()
}
fn find_topic(text: &str) -> Option<&'static Topic> {
    let word = plain(text);
    TOPICS
        .iter()
        .find(|t| t.key == word || t.words.contains(&word.as_str()))
}
fn commands(prefix: &str, names: &[&str]) -> String {
    names
        .iter()
        .map(|name| code(&format!("{prefix}{name}")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn page_text(state: &App, t: &Topic, g: Option<u64>) -> Result<String> {
    let config = &state.config;
    let p = &config.prefix;
    let line = |cmd: &str, text: &str| format!("{} — {text}", code(&format!("{p}{cmd}")));
    let lines = match t.key {
        "tags" => {
            let mut lines = vec![
                line("t nombre", "lo muestra; ⬆️ ⬇️ lo votan"),
                line("t random", "uno al azar, y 🔀 saca otro"),
                line("t list", "todos, los nuevos, los tuyos y la papelera, para recuperar un borrado"),
                line("t search texto", "busca en los nombres y en el contenido"),
                line("t info nombre", "quién lo hizo, y un menú para cambiarle el nombre, copiarlo, cederlo, volver a una versión anterior…"),
                String::new(),
                line("t create nombre texto", "lo crea; también con un archivo o respondiendo"),
                line("t edit nombre texto", "cambia uno tuyo"),
                line("t append nombre texto", "añade al final"),
                line("t remove nombre", "lo borra"),
                line("t raw nombre", "su código"),
            ];
            if config.guess_user_id.is_some(){
                lines.push(String::new());
                lines.push(line("guess", &format!("un tag sin nombre: ¿lo hizo {} u otra persona?",config.guess_name)));
            }
            lines
        }
        "ia" => {
            if !state.ai_allowed(g){return Ok("⚠️ La IA no está disponible en este servidor.".into())}
            let limits = [
                (config.chat.daily_limit, "mensajes"),
                (config.agent.daily_limit, if config.agent.daily_limit == 1 {"tarea del agente"} else {"tareas del agente"}),
                (config.images.user_daily_limit, "imágenes"),
            ].into_iter().filter(|(n,_)| *n != 0)
             .map(|(n,s)|format!("{n} {s}")).collect::<Vec<_>>();
            vec![
                line("ask pregunta", "busca en internet y lee enlaces, imágenes y archivos"),
                format!("También vale mencionarme o empezar con «{}, …». Responde a mis mensajes para seguir.",config.chat.bot_name),
                line("memory", "lo que recuerdo de ti, y cómo borrarlo"),
                String::new(),
                line("agent tarea", "investiga, programa y crea archivos con su ordenador"),
                line("agent stop", &format!("lo para · {} empieza de cero",code(&format!("{p}agent reset")))),
                String::new(),
                line("imagine texto", "crea una imagen"),
                line("edit texto", "cambia una imagen"),
                line("mashup 🍓 🐦", "mezcla dos emojis, personas o imágenes"),
                line("interrogate", "describe una imagen"),
                "La imagen puede ir adjunta, como enlace, emoji o @persona, o en el mensaje al que respondes.".into(),
                String::new(),
                line("uso", "lo que llevas hoy"),
                if limits.is_empty(){"-# Sin límite diario.".into()}else{format!("-# Al día por persona: {}.",limits.join(", "))},
            ]
        }
        "media" => vec![
            line("dl enlace", "baja el vídeo (YouTube, TikTok, X, Instagram…)"),
            line("dl enlace audio", "solo el sonido, en MP3"),
            line("convert gif", "a otro formato: gif, mp4, mp3, png, jpg, webp…"),
            String::new(),
            format!("**Texto** {}",commands(p, &["caption texto", "meme arriba | abajo"])),
            format!("**Tiempo** {}",commands(p, &["speed 2", "reverse", "trim 5 12", "loop 3"])),
            format!("**Sonido** {}",commands(p, &["volume 2", "bassboost", "earrape", "nightcore", "slowed", "mute"])),
            format!("**Imagen** {}",commands(p, &["deepfry", "magik", "rotate 90", "resize 50%"])),
            String::new(),
            "El archivo puede ir adjunto, como enlace, @persona o emoji, o en el mensaje al que respondes.".into(),
        ],
        _ => {
            let goal=g.map(|g|state.goal(g)).transpose()?.unwrap_or(DEFAULT_GOAL);
            vec![
                line("perfil", "tu racha, lo de hoy y tus puntos · también @persona"),
                line("tienda", "gasta los puntos: elige en el menú y compra con un botón"),
                line("pagar @persona 100", "regala puntos"),
                line("top", "los rankings del servidor"),
                String::new(),
                format!("Manda {goal} mensajes al día y tu racha sube; si un día no llegas, empieza de cero. Los primeros {MESSAGE_CAP} mensajes del día dan 1 punto cada uno (uno cada {COOLDOWN} s), y cumplir la meta da más cuanto más larga sea la racha."),
            ]
        }
    };
    Ok(lines.join("\n"))
}

struct Pages;
impl Help for Pages {
    fn commands_text(&self, bot: &Bot, g: u64) -> Result<String> {
        let state = bot.state::<Arc<App>>()?;
        let mut pages = String::new();
        for t in TOPICS {
            pages.push_str(&format!(
                "{}:\n{}\n\n",
                t.title,
                page_text(state, t, Some(g))?
            ));
        }
        let shop = ITEMS
            .iter()
            .map(|i| format!("- {} ({}): {}", i.name, i.price, i.description))
            .collect::<Vec<_>>()
            .join("\n");
        let p = &state.config.prefix;
        Ok(format!(
            "{pages}Artículos de {p}tienda, con su precio en TEGCpoints:\n{shop}\n\n{p}ajustes: la IA y la meta de la racha, para quien gestiona el servidor.\n{p}help enseña todo esto en Discord.\nTú no puedes ejecutar comandos: los escribe la persona."
        ))
    }
    fn help_embed(&self, bot: &Bot, g: Option<u64>, topic: &str) -> Result<Value> {
        embed(bot, g, find_topic(topic))
    }
}

fn embed(bot: &Bot, g: Option<u64>, topic: Option<&Topic>) -> Result<Value> {
    let state = bot.state::<Arc<App>>()?;
    let p = &state.config.prefix;
    if let Some(t) = topic {
        return Ok(titled(
            &format!("{} {}", t.emoji, t.title),
            &page_text(state, t, g)?,
        ));
    }
    let mut lines = vec![];
    for t in TOPICS {
        if t.key == "ia" && !state.ai_allowed(g) {
            continue;
        }
        let names = t
            .commands
            .iter()
            .copied()
            .filter(|&n| n != "guess" || state.config.guess_user_id.is_some())
            .collect::<Vec<_>>();
        lines.push(format!(
            "{} **{}**\n{}",
            t.emoji,
            t.title,
            commands(p, &names)
        ));
    }
    let more: &[&str] = if bot.get_command("web").is_some() {
        &["web", "ajustes", "about"]
    } else {
        &["ajustes", "about"]
    };
    lines.push(format!("⚙️ **Más**\n{}", commands(p, more)));
    Ok(titled(
        &format!("{} · Ayuda", state.config.chat.bot_name),
        &lines.join("\n\n"),
    ))
}

fn render(ctx: &Context, topic: Option<&Topic>) -> Result<Out> {
    let mut options = vec![
        json!({"label":"Inicio", "value":"inicio", "emoji":{"name":"🏠"},"default":topic.is_none()}),
    ];
    options.extend(TOPICS.iter().map(|t| {
        json!({"label":t.title, "value":t.key, "emoji":{"name":t.emoji},
            "default":topic.is_some_and(|v|v.key==t.key)})
    }));
    let mut picker = select("help:topic", options);
    picker["placeholder"] = json!("Cómo se usa cada cosa…");
    Ok(Out::embed(embed(&ctx.bot, ctx.guild_id(), topic)?).components(vec![row(vec![picker])]))
}

async fn show(ctx: Context) -> Result {
    let out = render(&ctx, find_topic(arg(&ctx, "tema")))?;
    let cmd = code(&format!("{}help", ctx.bot.prefix()));
    let view =
        menu(&ctx, format!("Abre tu propia ayuda con {cmd}.")).item("help:topic", |c| async move {
            let t = c
                .values()
                .first()
                .and_then(Value::as_str)
                .and_then(find_topic);
            c.update(render(&c, t)?).await?;
            Ok(())
        });
    reply_view(&ctx, out, view).await
}
async fn complete(ctx: Context) -> Result {
    let word = plain(
        ctx.focused()
            .and_then(|x| x["value"].as_str())
            .unwrap_or_default(),
    );
    ctx.choices(
        TOPICS
            .iter()
            .filter(|t| t.key.contains(&word) || plain(t.title).contains(&word))
            .map(|t| json!({"name":format!("{} {}",t.emoji,t.title),"value":t.key}))
            .collect(),
    )
    .await
}
pub(crate) fn install(b: &mut Builder) -> Result {
    b.state::<Arc<dyn Help>>(Arc::new(Pages));
    b.command(Command::port("help", show)?.autocomplete(complete));
    Ok(())
}
