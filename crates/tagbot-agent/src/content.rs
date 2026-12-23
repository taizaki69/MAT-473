//! tagbot/agent.py: contexto citado, imágenes en línea y archivos del contenedor.
use super::{Key, Provider};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::future::try_join_all;
use regex::{Captures, Regex};
use std::sync::{Arc, LazyLock};
use tagbot_agentapi::{Session, clean_filename};
use tagbot_ai::{
    calc::local_now,
    text::{as_list, bot_embeds, clean_name, scrub, trim},
};
use tagbot_app::{app, services::TagHttp};
use tagbot_discord::{Context, Error, Result, Value, id, json};
use tagbot_net::{Download, FetchOptions};

const MAX_UPLOAD: usize = 25_000_000;
const MAX_ATTACHMENTS: usize = 5;
const QUOTE_CHARS: usize = 6000;

fn name<'a>(user: &'a Value, member: &'a Value) -> &'a str {
    member["nick"]
        .as_str()
        .or_else(|| user["global_name"].as_str())
        .or_else(|| user["username"].as_str())
        .unwrap_or_default()
}

fn clean_content(ctx: &Context, m: &Value) -> String {
    static MENTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<(@[!&]?|#)([0-9]{15,20})>").expect("patrón fijo"));
    static ESCAPE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"@(everyone|here|[!&]?[0-9]{17,20})").expect("patrón fijo"));
    let text = m["content"].as_str().unwrap_or_default();
    let guild = ctx.guild_id().and_then(|g| ctx.bot.cache().guild(g));
    let clean = MENTION.replace_all(text, |c: &Captures| {
        let g = guild.as_ref();
        let key = c[2].parse::<u64>().unwrap_or_default();
        match &c[1] {
            "#" => format!(
                "#{}",
                g.and_then(|g| g.channel(key))
                    .as_ref()
                    .and_then(|ch| ch["name"].as_str())
                    .unwrap_or("deleted-channel")
            ),
            "@&" => format!(
                "@{}",
                g.and_then(|g| g.role(key))
                    .as_ref()
                    .and_then(|r| r["name"].as_str())
                    .unwrap_or("deleted-role")
            ),
            _ => {
                if let Some(member) = g.and_then(|g| g.member(key)) {
                    return format!("@{}", name(&member["user"], &member));
                }
                let mentioned = as_list(&m["mentions"])
                    .iter()
                    .find(|u| id(&u["id"]) == Some(key));
                format!(
                    "@{}",
                    mentioned
                        .map(|u| name(u, &u["member"]))
                        .unwrap_or("deleted-user")
                )
            }
        }
    });
    ESCAPE.replace_all(&clean, "@\u{200b}$1").into_owned()
}

pub(crate) fn quote(ctx: &Context, m: &Value) -> String {
    let mut parts = vec![clean_content(ctx, m).trim().to_owned(), bot_embeds(m)];
    parts.extend(
        as_list(&m["attachments"])
            .iter()
            .map(|a| format!("[{}]", a["filename"].as_str().unwrap_or_default())),
    );
    parts.retain(|s| !s.is_empty());
    if parts.is_empty() {
        return String::new();
    }
    let author = clean_name(name(&m["author"], &m["member"]));
    format!(
        "<quoted_message from=\"{author}\">\n{}\n</quoted_message>\n",
        trim(&scrub(&parts.join(" ")), QUOTE_CHARS)
    )
}

async fn replied(ctx: &Context) -> Result<Option<Value>> {
    if ctx.is_interaction() {
        return Ok(None);
    }
    let Some(mid) = id(&ctx.raw["message_reference"]["message_id"]) else {
        return Ok(None);
    };
    // Evitar recuperar por REST una respuesta que ya figura en la conversación.
    if app(ctx)?
        .store
        .agent_message(mid)?
        .is_some_and(|row| row.user_id == ctx.user_id())
    {
        return Ok(None);
    }
    let parent = &ctx.raw["referenced_message"];
    if parent["author"].is_object() {
        return Ok(Some(parent.clone()));
    }
    match ctx.bot.rest().message(ctx.channel_id(), mid).await {
        Ok(m) => Ok(Some(m)),
        Err(Error::Http(..)) => Ok(None),
        Err(e) => Err(e),
    }
}

async fn read(ctx: &Context, a: &Value) -> Result<Option<Download>> {
    if a["size"].as_u64().unwrap_or_default() > MAX_UPLOAD as u64 {
        return Ok(None);
    }
    let url = a["url"].as_str().ok_or(Error::Input)?;
    let opts = FetchOptions {
        limit: MAX_UPLOAD,
        ..Default::default()
    };
    let response = if let Some(http) = ctx.bot.try_state::<Arc<dyn TagHttp>>() {
        http.fetch(url, opts).await?
    } else {
        app(ctx)?.tag_http.fetch(url, opts).await?
    };
    Ok((response.data.len() <= MAX_UPLOAD).then_some(response))
}

fn attached(path: String) -> String {
    format!("[Attached file: {path}]")
}

enum Part {
    Note(String),
    Image(Value, Option<String>),
}
async fn prepare(
    client: &Provider,
    sid: &str,
    unique: String,
    a: &Value,
    data: Option<Download>,
) -> Result<Part> {
    let filename = a["filename"].as_str().unwrap_or_default();
    let kind = a["content_type"]
        .as_str()
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if let Some(file) = data {
        let image = matches!(
            kind.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        );
        // Discord llama image.png a todo lo que se pega; con el mismo nombre se pisarían.
        let name = if image {
            clean_filename(&format!("{unique}_{filename}"))
        } else {
            clean_filename(filename)
        };
        if image && client.fits_inline(&kind, file.data.len()) {
            let saved = if client.saves_images() {
                // La imagen ya va en el mensaje: sin la copia el agente todavía puede verla.
                client
                    .upload(sid, &name, &file.data)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!("No se pudo guardar una imagen para ,agent: {e}");
                        None
                    })
            } else {
                None
            };
            let encoded = tokio::task::spawn_blocking(move || STANDARD.encode(file.data)).await?;
            let mut image = json!({"type":"image","source":{"type":"base64","media_type":kind}});
            image["source"]["data"] = Value::String(encoded);
            return Ok(Part::Image(image, saved.map(attached)));
        }
        if let Some(path) = client.upload(sid, &name, &file.data).await? {
            return Ok(Part::Note(attached(path)));
        }
    }
    Ok(Part::Note(format!("[{filename}: too large to upload]")))
}

pub async fn build(
    client: &Provider,
    ctx: &Context,
    key: Key,
    prompt: &str,
) -> Result<(Session, Vec<Value>)> {
    let parent = replied(ctx).await?;
    let quoted = parent.as_ref().map(|m| quote(ctx, m)).unwrap_or_default();
    let message = ctx.message();
    let mut files: Vec<_> = as_list(&message["attachments"]).iter().collect();
    let arg = &ctx.args["attachment"];
    if arg.is_object() && !files.iter().any(|f| f["id"] == arg["id"]) {
        files.insert(0, arg)
    }
    if let Some(m) = &parent {
        files.extend(as_list(&m["attachments"]))
    }
    files.truncate(MAX_ATTACHMENTS);
    // La sesión y las descargas son independientes. Mantener el orden original de los adjuntos.
    let (session, downloaded) = tokio::try_join!(
        client.session_for(key),
        try_join_all(files.iter().map(|a| read(ctx, a)))
    )?;
    let request = ctx.raw["id"].as_str().unwrap_or_default();
    let parts = try_join_all(files.into_iter().zip(downloaded).enumerate().map(
        |(i, (a, data))| prepare(client, &session.0, format!("{request}_{}", i + 1), a, data),
    ))
    .await?;
    let mut content = vec![Value::Null];
    let mut text = format!(
        "[{}]\n{quoted}{}: {prompt}",
        local_now(),
        name(ctx.author(), &ctx.raw["member"])
    );
    text.truncate(text.trim_end().len());
    for part in parts {
        match part {
            Part::Note(note) => {
                text.push('\n');
                text.push_str(&note)
            }
            Part::Image(image, saved) => {
                content.push(image);
                if let Some(note) = saved {
                    text.push('\n');
                    text.push_str(&note)
                }
            }
        }
    }
    content[0] = json!({"type":"text","text":text});
    Ok((session, content))
}
