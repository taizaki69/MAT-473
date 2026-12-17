//! Premio por llegar al starboard de otro bot (STARBOARD_*): cuando ese bot publica
//! un mensaje en su canal, quien lo escribió recibe puntos, en silencio. Una vez por
//! mensaje y como mucho una vez por hora y persona.
use crate::{guild, random, tokens};
use parking_lot::Mutex;
use std::{collections::HashSet, sync::Arc};
use tagbot_app::{App, app};
use tagbot_discord::{Builder, Context, Result, Value, id};

pub(crate) const REWARD: i64 = 100;
const COOLDOWN_SECONDS: i64 = 3600;

/// Autores desconocidos ya avisados en el registro, para no repetir.
#[derive(Default)]
struct Strangers(Mutex<HashSet<u64>>);

/// El primer enlace a un mensaje del mismo servidor: (canal, mensaje).
pub(crate) fn jump_link(post: &Value, g: u64) -> Option<(u64, u64)> {
    let mut texts = vec![];
    fn walk<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(o) => o.values().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    walk(&post["components"], &mut texts);
    walk(&post["embeds"], &mut texts);
    walk(&post["content"], &mut texts);
    texts.into_iter().find_map(|t| {
        t.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'))
            .find_map(|word| {
                let rest = word
                    .split_once("discord.com/channels/")
                    .or_else(|| word.split_once("discordapp.com/channels/"))?
                    .1;
                let mut parts = rest.split('/');
                let (lg, c, m) = (parts.next()?, parts.next()?, parts.next()?);
                let m = m.split(['?', '#']).next()?;
                (lg.parse::<u64>().ok()? == g).then_some((c.parse().ok()?, m.parse().ok()?))
            })
    })
}

fn from_starboard(state: &App, post: &Value) -> bool {
    let bots = &state.config.economy.starboard_bots;
    id(&post["author"]["id"]).is_some_and(|a| bots.contains(&a))
        || id(&post["application_id"]).is_some_and(|a| bots.contains(&a))
}

async fn on_post(ctx: Context) -> Result {
    let g = guild(&ctx)?;
    let state = app(&ctx)?.clone();
    let post = ctx.raw.clone();
    let Some((channel, message)) = jump_link(&post, g) else {
        return Ok(());
    };
    if !from_starboard(&state, &post) {
        let author = id(&post["author"]["id"]).unwrap_or_default();
        if (post["author"]["bot"] == true || !post["webhook_id"].is_null())
            && ctx.bot.state::<Arc<Strangers>>()?.0.lock().insert(author)
        {
            tracing::info!(
                "Starboard: un bot no configurado ({author}) publicó un enlace en {}; si es el starboard, añádelo a STARBOARD_BOT_IDS",
                ctx.channel_id()
            );
        }
        return Ok(());
    }
    // El autor de verdad está en el mensaje original, no en el resumen del starboard
    // (que muestra también a quien respondió). Si no se puede leer, no se paga.
    let original = match ctx.bot.rest().message(channel, message).await {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(%e, "Starboard: no se pudo leer el mensaje {message} de {channel}");
            return Ok(());
        }
    };
    let Some(author) = id(&original["author"]["id"]) else {
        return Ok(());
    };
    if original["author"]["bot"] == true || !original["webhook_id"].is_null() {
        return Ok(());
    }
    let tokens_here = state.config.economy.tokens_in(g);
    let worker = state.clone();
    let (paid, token) = tokio::task::spawn_blocking(move || {
        worker.store.transaction(|tx| {
            if !tx.starboard_claim(g, message, author, COOLDOWN_SECONDS)? {
                return Ok((false, false));
            }
            tx.tegc_add(g, author, REWARD, &format!("starboard {message}"))?;
            let token = tokens_here && random::one_in(tokens::STARBOARD_ODDS);
            if token {
                tx.token_add(g, author, 1, 0)?;
            }
            Ok((true, token))
        })
    })
    .await??;
    if paid {
        tracing::info!("Starboard: {REWARD} para {author} por {message} en {g}");
    }
    if token {
        tracing::info!("Token para {author} en {g} (starboard)");
        tokens::announce(&ctx, channel, author).await;
    }
    Ok(())
}

pub(crate) fn install(b: &mut Builder, state: &Arc<App>) -> Result {
    let channels = state.config.economy.starboard_channels.clone();
    if channels.is_empty() {
        return Ok(());
    }
    b.state(Arc::new(Strangers::default()));
    b.listen_if(
        "MESSAGE_CREATE",
        move |m| {
            id(&m["channel_id"]).is_some_and(|c| channels.contains(&c)) && m["guild_id"].is_string()
        },
        on_post,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tagbot_discord::json;

    #[test]
    fn finds_the_jump_button() {
        let post = json!({"components":[{"type":1,"components":[{"type":2,"style":5,"label":"Jump to message",
            "url":"https://discord.com/channels/200/300/400"}]}],"embeds":[{"author":{"name":"br3k0n and r.4.n"}}]});
        assert_eq!(jump_link(&post, 200), Some((300, 400)));
        assert_eq!(jump_link(&post, 201), None);
        let text = json!({"content":"mira (https://discordapp.com/channels/200/301/401?x=1)"});
        assert_eq!(jump_link(&text, 200), Some((301, 401)));
        assert_eq!(jump_link(&json!({"content":"nada"}), 200), None);
    }
}
