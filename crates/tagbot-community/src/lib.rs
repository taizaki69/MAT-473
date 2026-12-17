//! Puntos, tienda, rankings, ajustes y ayuda de points.py, shop.py, ranking.py, settings.py y help.py.
mod event;
mod help;
mod points;
mod pot;
mod random;
mod ranking;
mod settings;
mod shop;
mod starboard;
mod tokens;

use points::space;
use std::sync::Arc;
use tagbot_app::{App, app, views};
use tagbot_core::StoreResult;
use tagbot_discord::{
    Builder, Command, Context, Error, Out, Result, Value, id, json, messages, ui::View,
};

pub fn install(b: &mut Builder, state: &Arc<App>) -> Result {
    points::install(b, state)?;
    b.command(Command::port("tienda", shop::shop)?);
    shop::install(b)?;
    pot::install(b, state)?;
    starboard::install(b, state)?;
    event::install(b, state)?;
    b.command(Command::port("top", ranking::top)?);
    b.command(Command::port("ajustes", settings::settings)?);
    b.command(Command::port("uso", settings::usage)?);
    help::install(b)
}

fn guild(ctx: &Context) -> Result<u64> {
    ctx.guild_id().ok_or(Error::GuildOnly)
}

fn arg<'a>(ctx: &'a Context, name: &str) -> &'a str {
    ctx.args[name].as_str().unwrap_or_default()
}

fn titled(title: &str, text: &str) -> Value {
    let mut embed = messages::notice(text);
    embed["title"] = json!(title);
    embed
}

async fn blocking<T: Send + 'static>(
    ctx: &Context,
    f: impl FnOnce(&App) -> StoreResult<T> + Send + 'static,
) -> Result<T> {
    let state = app(ctx)?.clone();
    Ok(tokio::task::spawn_blocking(move || f(&state)).await??)
}

async fn reply_view(ctx: &Context, out: Out, view: View) -> Result {
    let message = ctx.reply(out).await?;
    ctx.bot
        .attach(id(&message["id"]).ok_or(Error::Http(0, 0))?, view);
    Ok(())
}

fn menu(ctx: &Context, refusal: String) -> View {
    let owner = ctx.user_id();
    let original = ctx.clone();
    View::new(views::OWNED_TIMEOUT)
        .interaction_check(move |c| {
            let refusal = refusal.clone();
            async move {
                if c.user_id() == owner {
                    return Ok(true);
                }
                c.send_ephemeral(messages::notice(&refusal)).await;
                Ok(false)
            }
        })
        .on_timeout(move |_, m| {
            let c = original.clone();
            async move {
                c.edit(c.channel_id(), m, Out::default().components(vec![]))
                    .await?;
                Ok(())
            }
        })
}

/// Vista de un mensaje efímero. Discord ya solo se lo enseña a quien lo abrió;
/// la comprobación es por si llega un clic de otra persona de todos modos.
fn private_view(ctx: &Context) -> View {
    let owner = ctx.user_id();
    View::new(views::OWNED_TIMEOUT).interaction_check(move |c| async move {
        if c.user_id() == owner {
            return Ok(true);
        }
        c.send_ephemeral(messages::notice("Esto es de otra persona."))
            .await;
        Ok(false)
    })
}

// Los envíos de formularios no pasan por el cerrojo del mensaje. Compartir uno
// entre ambos y confirmar solo los clics que tendrían que esperar.
async fn acquire<'a, T>(
    ctx: &Context,
    lock: &'a tokio::sync::Mutex<T>,
) -> Result<tokio::sync::MutexGuard<'a, T>> {
    match lock.try_lock() {
        Ok(guard) => Ok(guard),
        Err(_) => {
            ctx.defer(false).await?;
            Ok(lock.lock().await)
        }
    }
}

#[cfg(test)]
mod economy_tests;
#[cfg(test)]
mod tests;
