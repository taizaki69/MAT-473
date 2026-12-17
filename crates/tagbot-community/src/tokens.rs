//! Tokens de TOKEN_GUILD_IDS: salen muy de vez en cuando con un mensaje o con el
//! starboard y se abren desde el perfil. Cada uno es una caja con un premio al azar.
use crate::{
    blocking, guild,
    points::{Coin, coin, points},
    random, shop, titled,
};
use tagbot_app::App;
use tagbot_core::{Store, StoreResult, storage::Access};
use tagbot_discord::{Context, Out, messages::notice};

/// 1 entre MESSAGE_ODDS por mensaje que cuenta para la racha.
pub(crate) const MESSAGE_ODDS: u64 = 1000;
/// 1 entre STARBOARD_ODDS por mensaje que llega al starboard.
pub(crate) const STARBOARD_ODDS: u64 = 50;
const MAX_SHIELDS: i64 = 3;
const MAX_FREEZES: i64 = 3;

/// El reparto de la caja, sobre 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prize {
    /// 45 %: entre 100 y 300, de 10 en 10.
    Coins(i64),
    /// 20 %
    Shield,
    /// 15 %
    Freeze,
    /// 12 %
    Big,
    /// 5 %: un uwulock de 10 minutos para usar desde el perfil.
    Lock,
    /// 3 %: el 10 % del bote común.
    Jackpot,
}
pub(crate) fn roll() -> Option<Prize> {
    Some(match random::below(100)? {
        0..45 => Prize::Coins(100 + 10 * random::below(21)? as i64),
        45..65 => Prize::Shield,
        65..80 => Prize::Freeze,
        80..92 => Prize::Big,
        92..97 => Prize::Lock,
        _ => Prize::Jackpot,
    })
}

/// Gasta un token y entrega el premio. None si no le quedaban tokens.
pub(crate) fn open(
    tx: &Store<impl Access>,
    state: &App,
    g: u64,
    u: u64,
    prize: Prize,
    c: &Coin,
) -> StoreResult<Option<String>> {
    if !tx.token_open(g, u)? {
        return Ok(None);
    }
    let money = |n: i64| format!("{} {} {}", c.text, points(n), c.name);
    let give = |n: i64, why: &str| tx.tegc_add(g, u, n, &format!("token: {why}"));
    let p = tx.tegc(g, u)?;
    Ok(Some(match prize {
        Prize::Coins(n) => {
            give(n, "puntos")?;
            format!("🪙 {}", money(n))
        }
        Prize::Shield if p.shields < MAX_SHIELDS => {
            tx.tegc_set(g, u, &[("shields", &(p.shields + 1))])?;
            "🛡️ Un escudo".into()
        }
        Prize::Shield => {
            let n = shop::price_of("escudo");
            give(n, "escudo")?;
            format!(
                "🛡️ Un escudo, pero ya tenías {MAX_SHIELDS}: te doy {}",
                money(n)
            )
        }
        Prize::Freeze if p.freezes < MAX_FREEZES => {
            tx.tegc_set(g, u, &[("freezes", &(p.freezes + 1))])?;
            "🧊 Un protector de racha".into()
        }
        Prize::Freeze => {
            let n = shop::price_of("protector");
            give(n, "protector")?;
            format!(
                "🧊 Un protector, pero ya tenías {MAX_FREEZES}: te doy {}",
                money(n)
            )
        }
        Prize::Big => {
            give(1000, "premio")?;
            format!("💰 {}", money(1000))
        }
        Prize::Lock => {
            tx.token_add(g, u, 0, 1)?;
            "🎁 Un uwulock de 10 minutos para quien elijas: úsalo desde tu perfil.".into()
        }
        Prize::Jackpot => {
            let share = if state.config.economy.pot_guild(g) {
                tx.pot(g)?.balance / 10
            } else {
                0
            };
            if share > 0 {
                tx.pot_add(g, u, -share, "premio gordo de un token")?;
                give(share, "premio gordo")?;
                format!("💎 ¡El premio gordo! El 10 % del bote: {}", money(share))
            } else {
                give(1000, "premio gordo")?;
                format!("💰 {}", money(1000))
            }
        }
    }))
}

/// Avisa en el canal de que alguien encontró un token.
pub(crate) async fn announce(ctx: &Context, channel: u64, u: u64) {
    let text = format!(
        "🎟️ <@{u}> encontró un token. Ábrelo desde {}perfil.",
        ctx.bot.prefix()
    );
    if ctx
        .channel_send(channel, Out::embed(notice(&text)))
        .await
        .is_err()
    {
        tracing::warn!("No se pudo anunciar un token en {channel}");
    }
}

/// El botón «Abrir token» del perfil.
pub(crate) async fn open_click(c: &Context) -> tagbot_discord::Result<Option<String>> {
    let (g, u) = (guild(c)?, c.user_id());
    let Some(prize) = roll() else {
        return Ok(None);
    };
    let money = coin(&c.bot, g);
    let text = blocking(c, move |s| {
        s.store.transaction(|tx| open(tx, s, g, u, prize, &money))
    })
    .await?;
    if let Some(t) = &text {
        tracing::info!("{u} abrió un token en {g}: {prize:?}");
        let embed = titled("🎟️ Token abierto", &format!("<@{u}> sacó: {t}"));
        if c.channel_send(c.channel_id(), Out::embed(embed))
            .await
            .is_err()
        {
            tracing::warn!("No se pudo anunciar un token abierto en {}", c.channel_id());
        }
    }
    Ok(text)
}
