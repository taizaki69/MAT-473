//! Catálogo y compras de tagbot/points.py y controles de tagbot/shop.py.
use crate::{
    acquire, blocking, guild,
    points::{Coin, coin, display, points, timestamp},
    pot, random, space, titled,
};
use chrono::{TimeDelta, Utc};
use std::{sync::Arc, time::Duration};
use tagbot_app::{App, LockChange, app, ports::Sealer};
use tagbot_core::{Store, StoreError, StoreResult, storage::Access};
use tagbot_discord::{
    Context, Error, Out, Permissions, Result, Value, id, json,
    messages::{display_name, failure, notice, success},
    ui::{View, button, row, select, text_input, user_select},
};
use tagbot_uwu::seal_short;
use tokio::sync::Mutex;

const MAX_FREEZES: i64 = 3;
const MAX_SHIELDS: i64 = 3;
const TITLE_LENGTH: usize = 40;

#[derive(Clone, Copy)]
enum Effect {
    Lock(&'static str, i64),
    Shield,
    Freedom,
    Freeze,
    Boost,
    Title,
}
pub(crate) struct Item {
    pub key: &'static str,
    pub emoji: &'static str,
    pub name: &'static str,
    pub price: i64,
    pub description: &'static str,
    effect: Effect,
}
impl Item {
    fn target(&self) -> bool {
        matches!(self.effect, Effect::Lock(..))
    }
}
pub(crate) const ITEMS: &[Item] = &[
    Item {
        key: "uwu",
        emoji: "🐱",
        name: "uwulock 10 min",
        price: 600,
        description: "todo lo que escriba la persona sale en uwu durante 10 minutos",
        effect: Effect::Lock("uwu", 600),
    },
    Item {
        key: "uwu1h",
        emoji: "😼",
        name: "uwulock 1 hora",
        price: 2500,
        description: "todo lo que escriba la persona sale en uwu durante una hora",
        effect: Effect::Lock("uwu", 3600),
    },
    Item {
        key: "mock",
        emoji: "🤪",
        name: "mocklock 10 min",
        price: 500,
        description: "sus mensajes salen aSí, cOmO bUrLa, durante 10 minutos",
        effect: Effect::Lock("mock", 600),
    },
    Item {
        key: "escudo",
        emoji: "🛡️",
        name: "Escudo",
        price: 750,
        description: "para el próximo lock que alguien te compre (hasta 3)",
        effect: Effect::Shield,
    },
    Item {
        key: "libre",
        emoji: "🔓",
        name: "Libertad",
        price: 1000,
        description: "te quita un lock que te compraron (los de admins no)",
        effect: Effect::Freedom,
    },
    Item {
        key: "protector",
        emoji: "🧊",
        name: "Protector de racha",
        price: 400,
        description: "si un día no llegas a la meta, tu racha sigue (hasta 3)",
        effect: Effect::Freeze,
    },
    Item {
        key: "doble",
        emoji: "⚡",
        name: "Doble puntos 24 h",
        price: 600,
        description: "los mensajes y el premio de la meta dan el doble durante un día",
        effect: Effect::Boost,
    },
    Item {
        key: "titulo",
        emoji: "🏷️",
        name: "Título",
        price: 1500,
        description: "un título en tu perfil y en los rankings",
        effect: Effect::Title,
    },
];
fn item(key: &str) -> Option<&'static Item> {
    ITEMS.iter().find(|i| i.key == key)
}
/// El precio de catálogo, para devolver su valor cuando un premio no cabe.
pub(crate) fn price_of(key: &str) -> i64 {
    item(key).map_or(0, |i| i.price)
}

/// Con qué se paga: puntos o un lock ganado en la caja de un token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Payment {
    Coins,
    BoxLock,
}

struct Purchase {
    charged: bool,
    embed: Value,
}
impl Purchase {
    fn refused(text: &str) -> Self {
        Self {
            charged: false,
            embed: notice(text),
        }
    }
    fn paid(title: &str, text: &str) -> Self {
        Self {
            charged: true,
            embed: success(title, text),
        }
    }
}
#[derive(Clone, Copy)]
struct Person {
    id: u64,
    bot: bool,
}
struct Order {
    guild: u64,
    buyer: u64,
    item: &'static Item,
    person: Person,
    title: String,
    available: bool,
    allowed: bool,
    coin: Coin,
    /// 🎲 Ruleta: mitad de precio y la mitad de las veces le toca a quien compra.
    roulette: bool,
    payment: Payment,
}

/// El precio de hoy: mitad en rebajas del bote, y otra mitad en la ruleta.
pub(crate) fn price(base: i64, sale: bool, roulette: bool) -> i64 {
    let mut p = base;
    if sale {
        p /= 2
    }
    if roulette {
        p /= 2
    }
    p
}
pub(crate) fn on_sale(store: &Store<impl Access>, g: u64) -> StoreResult<bool> {
    Ok(store.pot(g)?.sale_until > timestamp(Utc::now()))
}

impl Order {
    fn buy(&self, state: &App) -> StoreResult<Purchase> {
        let (g, u, i) = (self.guild, self.buyer, self.item);
        if self.roulette {
            if !i.target() {
                return Ok(Purchase::refused("La ruleta solo es para locks."));
            }
            // Sin estas dos comprobaciones, quien no puede recibir el lock
            // jugaría gratis: si le toca a él, la compra se rechaza sin cobrar.
            if state.config.ai_admins.contains(&u) {
                return Ok(Purchase::refused(
                    "Un admin principal no puede jugar a la ruleta.",
                ));
            }
            if state.lock(g, u)?.is_some() {
                return Ok(Purchase::refused(
                    "Con un lock puesto no se juega a la ruleta.",
                ));
            }
        }
        let chosen = if i.target() {
            if !self.available {
                return Ok(Purchase::refused("Los locks no están disponibles ahora."));
            }
            let person = self.person;
            if person.bot {
                return Ok(Purchase::refused("Los bots no escriben aquí."));
            }
            if state.config.ai_admins.contains(&person.id) {
                return Ok(Purchase::refused(
                    "A un admin principal no se le compran locks.",
                ));
            }
            if !self.allowed {
                return Ok(Purchase::refused(
                    "Aquí no tengo **Gestionar mensajes** y **Gestionar webhooks**: el lock no funcionaría. No te cobro nada.",
                ));
            }
            person.id
        } else {
            u
        };
        let target = if self.roulette && chosen != u {
            let Some(backfire) = random::coin_flip() else {
                return Ok(Purchase::refused(
                    "No se pudo tirar la ruleta. No te cobro nada.",
                ));
            };
            if backfire { u } else { chosen }
        } else {
            chosen
        };
        let (purchase, _) =
            state.lock_transaction(g, target, |tx, lock| self.apply(tx, target, chosen, lock))?;
        if i.target() && purchase.charged {
            if purchase.embed["title"] == "¡Bloqueado!" {
                tracing::info!("Escudo de {target} paró un {} de {u}", i.key)
            } else if self.roulette {
                tracing::info!(
                    "Ruleta de {u}: {} para {target} (eligió a {chosen}) en {g}",
                    i.key
                )
            } else {
                tracing::info!("{u} compró {} para {target} en {g}", i.key)
            }
        }
        Ok(purchase)
    }

    // El saldo, el inventario y el lock se leen en la misma transacción
    // que el cobro. Nunca consultar el Store de App desde este método.
    fn apply(
        &self,
        tx: &Store<impl Access>,
        target: u64,
        chosen: u64,
        lock: Option<tagbot_app::Lock>,
    ) -> StoreResult<(Purchase, LockChange)> {
        let (g, u, i) = (self.guild, self.buyer, self.item);
        let refuse = |text: &str| Ok((Purchase::refused(text), LockChange::Keep));
        let cost = price(i.price, on_sale(tx, g)?, self.roulette);
        let reason = if self.roulette {
            format!("tienda {} ruleta", i.key)
        } else {
            format!("tienda {}", i.key)
        };
        let boxed = self.payment == Payment::BoxLock;
        let charge = || {
            if boxed {
                tx.token_lock_take(g, u)
            } else {
                tx.tegc_spend(g, u, cost, &reason)
            }
        };
        let broke = || {
            if boxed {
                return refuse("Ya no te quedan locks de caja.");
            }
            refuse(&format!(
                "{} {} cuesta {} {} y tienes {}.",
                i.emoji,
                i.name,
                self.coin.text,
                points(cost),
                points(tx.tegc(g, u)?.balance)
            ))
        };
        match i.effect {
            Effect::Lock(mode, seconds) => {
                if let Some(current) = lock {
                    if !current.bought || current.expires.is_none() {
                        return refuse(&format!(
                            "<@{target}> ya tiene un lock puesto por un admin."
                        ));
                    }
                    if current.mode != mode {
                        return refuse(&format!(
                            "<@{target}> ya tiene otro tipo de lock; espera a que acabe."
                        ));
                    }
                }
                let shields = tx.tegc(g, target)?.shields;
                if !charge()? {
                    return broke();
                }
                if target != u && shields > 0 {
                    tx.tegc_set(g, target, &[("shields", &(shields - 1))])?;
                    let text = if boxed {
                        format!(
                            "🛡️ <@{target}> tenía un escudo y paró tu {} de caja.",
                            i.name
                        )
                    } else {
                        format!(
                            "🛡️ <@{target}> tenía un escudo y paró tu {}. Los {} {} se perdieron.",
                            i.name,
                            points(cost),
                            self.coin.name
                        )
                    };
                    let embed = titled("¡Bloqueado!", &text);
                    return Ok((
                        Purchase {
                            charged: true,
                            embed,
                        },
                        LockChange::Keep,
                    ));
                }
                let now = Utc::now();
                let until = lock
                    .and_then(|l| l.expires)
                    .unwrap_or(now)
                    .max(now)
                    .checked_add_signed(TimeDelta::seconds(seconds))
                    .ok_or(StoreError::Date)?;
                let t = until.timestamp();
                let style = if mode == "mock" { "mOdO bUrLa" } else { "uwu" };
                let result = if self.roulette && target != chosen {
                    Purchase {
                        charged: true,
                        embed: titled(
                            "¡Te salió el tiro por la culata!",
                            &format!(
                                "🎲 <@{u}> jugó a la ruleta un {} para <@{chosen}> y le tocó a sí mismo: escribe en {style} hasta <t:{t}:t> (<t:{t}:R>).",
                                i.name
                            ),
                        ),
                    }
                } else if self.roulette {
                    Purchase::paid(
                        "¡Ruleta!",
                        &format!(
                            "🎲 {} <@{target}> escribe en {style} hasta <t:{t}:t> (<t:{t}:R>).",
                            i.emoji
                        ),
                    )
                } else if boxed {
                    Purchase::paid(
                        &format!("{mode}lock de caja"),
                        &format!("🎁 <@{target}> escribe en {style} hasta <t:{t}:t> (<t:{t}:R>).",),
                    )
                } else {
                    Purchase::paid(
                        &format!("{mode}lock comprado"),
                        &format!(
                            "{} <@{target}> escribe en {style} hasta <t:{t}:t> (<t:{t}:R>).",
                            i.emoji
                        ),
                    )
                };
                Ok((
                    result,
                    LockChange::Put {
                        locked_by: u,
                        expires: Some(until),
                        mode,
                        bought: true,
                    },
                ))
            }
            Effect::Freedom => {
                let Some(lock) = lock else {
                    return refuse("No tienes ningún lock.");
                };
                if !lock.bought {
                    return refuse("Ese lock lo puso un admin: no se compra la libertad.");
                }
                if !charge()? {
                    return broke();
                }
                Ok((
                    Purchase::paid("Libre", "Vuelves a escribir normal."),
                    LockChange::Remove,
                ))
            }
            Effect::Freeze | Effect::Shield => {
                let p = tx.tegc(g, u)?;
                let (field, n, max) = if matches!(i.effect, Effect::Freeze) {
                    ("freezes", p.freezes, MAX_FREEZES)
                } else {
                    ("shields", p.shields, MAX_SHIELDS)
                };
                if n >= max {
                    return refuse(&format!("Ya tienes {max}, el máximo."));
                }
                if !charge()? {
                    return broke();
                }
                tx.tegc_set(g, u, &[(field, &(n + 1))])?;
                Ok((
                    Purchase::paid(i.name, &format!("{} Tienes {} de {max}.", i.emoji, n + 1)),
                    LockChange::Keep,
                ))
            }
            Effect::Boost => {
                let until = timestamp(Utc::now()).max(tx.tegc(g, u)?.boost_until) + 86400.;
                if !charge()? {
                    return broke();
                }
                tx.tegc_set(g, u, &[("boost_until", &until)])?;
                let t = until as i64;
                Ok((
                    Purchase::paid(
                        i.name,
                        &format!("⚡ Doble puntos hasta <t:{t}:f> (<t:{t}:R>)."),
                    ),
                    LockChange::Keep,
                ))
            }
            Effect::Title => {
                let mut raw = self
                    .title
                    .split(space)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if let Some(l) = lock {
                    raw = seal_short(&raw, l.mode)
                }
                let title = display_name(&raw);
                if title.is_empty() {
                    return refuse("Escribe el título que quieres.");
                }
                if raw.chars().count() > TITLE_LENGTH
                    || title.contains('<')
                    || title.to_lowercase().contains("http")
                {
                    return refuse("El título tiene que ser texto de hasta 40 caracteres.");
                }
                if !charge()? {
                    return broke();
                }
                tx.tegc_set(g, u, &[("title", &title)])?;
                Ok((
                    Purchase::paid("Título nuevo", &format!("🏷️ «{title}»")),
                    LockChange::Keep,
                ))
            }
        }
    }
}

#[derive(Clone, Default)]
struct Shop {
    item: Option<&'static Item>,
    person: Option<Person>,
    revision: u64,
}
impl Shop {
    fn render(&self, ctx: &Context) -> Result<Out> {
        let g = guild(ctx)?;
        let state = app(ctx)?;
        let balance = state.store.tegc(g, ctx.user_id())?.balance;
        let sale_until = state.store.pot(g)?.sale_until;
        let sale = sale_until > timestamp(Utc::now());
        let coin = coin(&ctx.bot, g);
        let money = &coin.text;
        let have = format!("Tienes {money} {}", points(balance));
        let Some(i) = self.item else {
            let mut lines = ITEMS
                .iter()
                .map(|i| {
                    format!(
                        "{} **{}** · {money} {}\n-# {}",
                        i.emoji,
                        i.name,
                        points(price(i.price, sale, false)),
                        i.description
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            if sale {
                let t = sale_until as i64;
                lines = format!("🏷️ Rebajas: todo a mitad de precio hasta <t:{t}:R>.\n\n{lines}");
            }
            let options = ITEMS
                .iter()
                .map(|i| {
                    json!({
                        "label":format!("{} · {}",i.name,points(price(i.price, sale, false))),
                        "value":i.key, "emoji":{"name":i.emoji}, "description":i.description
                    })
                })
                .collect();
            let mut menu = select("shop:item", options);
            menu["placeholder"] = json!("¿Qué quieres comprar?");
            let mut rows = vec![row(vec![menu])];
            if state.config.economy.pot_guild(g) {
                rows.push(row(vec![pot::open_button()]));
            }
            return Ok(Out::embed(titled(
                &format!("🛒 Tienda de {}", coin.name),
                &format!("{lines}\n\n{have}"),
            ))
            .components(rows));
        };
        let cost = price(i.price, sale, false);
        let mut chars = i.description.chars();
        let mut text = format!(
            "{}{}.",
            chars.next().unwrap_or_default().to_uppercase(),
            chars.as_str()
        );
        let mut rows = vec![];
        if i.target() {
            let mut picker = user_select("shop:person");
            picker["placeholder"] = json!("¿A quién?");
            if let Some(p) = self.person {
                text.push_str(&format!("\nPara <@{}>.", p.id));
                picker["default_values"] = json!([{"id":p.id.to_string(),"type":"user"}]);
            }
            rows.push(row(vec![picker]));
        }
        text.push_str(&format!("\n\n{have}"));
        if balance < cost {
            text.push_str(&format!(
                " · te faltan {}",
                points(cost.saturating_sub(balance))
            ))
        }
        let mut buy = button(
            &format!("shop:buy:{}", i.key),
            &format!("Comprar · {}", points(cost)),
            3,
        );
        buy["disabled"] = json!(balance < cost || i.target() && self.person.is_none());
        let mut buttons = vec![buy];
        if i.target() {
            let half = price(i.price, sale, true);
            let mut roll = button(
                &format!("shop:roll:{}", i.key),
                &format!("Ruleta · {}", points(half)),
                1,
            );
            roll["emoji"] = json!({"name":"🎲"});
            roll["disabled"] = json!(balance < half || self.person.is_none());
            buttons.push(roll);
        }
        buttons.push(button("shop:back", "Volver", 2));
        rows.push(row(buttons));
        Ok(Out::embed(titled(&format!("{} {}", i.emoji, i.name), &text)).components(rows))
    }

    async fn purchase(
        &mut self,
        c: &Context,
        original: &Context,
        title: String,
        roulette: bool,
    ) -> Result {
        let Some(i) = self.item else {
            return c.defer(false).await;
        };
        if i.target() && self.person.is_none() {
            return c.defer(false).await;
        }
        let (g, u) = (guild(original)?, original.user_id());
        let order = Order {
            guild: g,
            buyer: u,
            item: i,
            person: self.person.unwrap_or(Person { id: u, bot: false }),
            title,
            available: original.bot.try_state::<Arc<dyn Sealer>>().is_some(),
            allowed: !i.target()
                || original
                    .bot
                    .bot_permissions(g, original.channel_id())
                    .contains(Permissions::MANAGE_MESSAGES | Permissions::MANAGE_WEBHOOKS),
            coin: coin(&original.bot, g),
            roulette,
            payment: Payment::Coins,
        };
        let mut result = blocking(original, move |s| order.buy(s)).await?;
        if !result.charged {
            c.send(Out::embed(result.embed).ephemeral()).await?;
            return Ok(());
        }
        // El cobro ya es definitivo aunque falle la edición. Un segundo clic
        // nunca debe volver a comprar ni si el mensaje sigue mostrando el botón.
        self.clear();
        let name = display(original.author(), &original.raw["member"]);
        // El gancho de App ya aplica seal_short a author.name al enviar.
        // El título guardado sí se sella en la transacción de compra.
        result.embed["author"] = json!({"name":name});
        if let Ok(out) = self.render(original) {
            if c.update(out).await.is_err() {
                tracing::warn!("No se pudo actualizar una tienda después de comprar")
            }
        } else {
            let _ = c.defer(false).await;
        }
        // La tienda es privada; la compra se anuncia en el canal.
        if original
            .channel_send(original.channel_id(), Out::embed(result.embed))
            .await
            .is_err()
        {
            tracing::warn!(
                "No se pudo anunciar una compra en {}",
                original.channel_id()
            );
        }
        Ok(())
    }
    fn clear(&mut self) {
        self.item = None;
        self.person = None;
        self.revision = self.revision.wrapping_add(1);
    }
}
async fn shop_error(c: Context, e: Error) -> Result {
    tracing::error!(%e,"Error en la tienda");
    c.send_ephemeral(failure(
        "No se pudo completar. Abre la tienda otra vez.",
        None,
    ))
    .await;
    Ok(())
}
async fn click(c: Context, original: Context, model: Arc<Mutex<Shop>>) -> Result {
    let mut guard = acquire(&c, &model).await?;
    let mut next = guard.clone();
    match c.custom_id() {
        "shop:item" => {
            next.clear();
            next.item = Some(
                c.values()
                    .first()
                    .and_then(Value::as_str)
                    .and_then(item)
                    .ok_or(Error::Input)?,
            );
        }
        "shop:person" => {
            if !next.item.is_some_and(Item::target) {
                return c.defer(false).await;
            }
            let user = c.values().first().and_then(id).ok_or(Error::Input)?;
            let data = &c.raw["data"]["resolved"]["users"][user.to_string()];
            if id(&data["id"]) != Some(user) {
                return Err(Error::Input);
            }
            next.person = Some(Person {
                id: user,
                bot: data["bot"] == true,
            });
        }
        "shop:back" => next.clear(),
        key => {
            let (roulette, key) = match (
                key.strip_prefix("shop:buy:"),
                key.strip_prefix("shop:roll:"),
            ) {
                (Some(k), _) => (false, k),
                (_, Some(k)) => (true, k),
                _ => return c.defer(false).await,
            };
            let Some(i) = next
                .item
                .filter(|i| i.key == key && (!roulette || i.target()))
            else {
                return c.defer(false).await;
            };
            if matches!(i.effect, Effect::Title) {
                if c.responded().await {
                    return Ok(());
                }
                let weak = Arc::downgrade(&model);
                let mut input = text_input("text", "Título", false);
                input["max_length"] = json!(TITLE_LENGTH);
                input["placeholder"] = json!("El Rey Gato");
                return c
                    .open_modal(
                        "Tu título",
                        vec![input],
                        Duration::from_secs(900),
                        move |submit| {
                            let original = original.clone();
                            let model = weak.upgrade();
                            async move {
                                let Some(model) = model else {
                                    submit
                                        .send_ephemeral(notice(
                                            "Esta tienda ha caducado. Abre otra.",
                                        ))
                                        .await;
                                    return Ok(());
                                };
                                let mut shop = acquire(&submit, &model).await?;
                                if shop.revision != next.revision {
                                    return submit.defer(false).await;
                                }
                                let text = submit.input("text").unwrap_or_default().to_owned();
                                if let Err(e) = shop.purchase(&submit, &original, text, false).await
                                {
                                    return shop_error(submit, e).await;
                                }
                                Ok(())
                            }
                        },
                    )
                    .await;
            }
            // Un clic retrasado puede corresponder al destinatario anterior.
            if let Some(selected) =
                id(&c.raw["message"]["components"][0]["components"][0]["default_values"][0]["id"])
                && next.person.is_none_or(|p| p.id != selected)
            {
                return c.defer(false).await;
            }
            return guard.purchase(&c, &original, String::new(), roulette).await;
        }
    }
    c.update(next.render(&original)?).await?;
    *guard = next;
    Ok(())
}

/// Usa un lock ganado en una caja: un uwulock de 10 minutos con las mismas
/// reglas que comprarlo (escudos, admins, permisos). Devuelve (gastado, embed).
pub(crate) async fn box_lock(c: &Context, person: u64, bot_account: bool) -> Result<(bool, Value)> {
    let g = guild(c)?;
    let order = Order {
        guild: g,
        buyer: c.user_id(),
        item: item("uwu").ok_or(Error::Input)?,
        person: Person {
            id: person,
            bot: bot_account,
        },
        title: String::new(),
        available: c.bot.try_state::<Arc<dyn Sealer>>().is_some(),
        allowed: c
            .bot
            .bot_permissions(g, c.channel_id())
            .contains(Permissions::MANAGE_MESSAGES | Permissions::MANAGE_WEBHOOKS),
        coin: coin(&c.bot, g),
        roulette: false,
        payment: Payment::BoxLock,
    };
    let r = blocking(c, move |s| order.buy(s)).await?;
    Ok((r.charged, r.embed))
}

/// El botón que deja ,tienda en el canal. Cada clic abre una tienda privada.
fn open_button() -> Value {
    let mut b = button("shop:open", "Abrir tienda", 1);
    b["emoji"] = json!({"name":"🛒"});
    b
}

/// Abre la tienda solo para quien pulsa o usa /tienda.
async fn open_private(ctx: Context) -> Result {
    guild(&ctx)?;
    let model = Arc::new(Mutex::new(Shop::default()));
    let out = model.lock().await.render(&ctx)?;
    let message = ctx.send(out.ephemeral()).await?;
    let mid = id(&message["id"]).ok_or(Error::Http(0, 0))?;
    // Un mensaje efímero solo se edita con la interacción que lo creó.
    let expiring = ctx.clone();
    let mut view = crate::private_view(&ctx)
        .on_timeout(move |_, _| {
            let c = expiring.clone();
            async move {
                c.edit_original(Out::default().components(vec![])).await?;
                Ok(())
            }
        })
        .on_error(shop_error);
    for key in ["shop:item", "shop:person", "shop:back"]
        .map(str::to_owned)
        .into_iter()
        .chain(ITEMS.iter().map(|i| format!("shop:buy:{}", i.key)))
        .chain(
            ITEMS
                .iter()
                .filter(|i| i.target())
                .map(|i| format!("shop:roll:{}", i.key)),
        )
    {
        let original = ctx.clone();
        let model = model.clone();
        view = view.item(&key, move |c| click(c, original.clone(), model.clone()));
    }
    if app(&ctx)?.config.economy.pot_guild(guild(&ctx)?) {
        view = view.item("pot:open", pot::open);
    }
    ctx.bot.attach(mid, view);
    Ok(())
}

pub(crate) fn install(b: &mut tagbot_discord::Builder) -> Result {
    b.dynamic_item("shop:open", View::persistent(open_private))
}

pub(crate) async fn shop(ctx: Context) -> Result {
    if ctx.is_interaction() {
        return open_private(ctx).await;
    }
    ctx.reply(Out::default().components(vec![row(vec![open_button()])]))
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "shop_tests.rs"]
mod tests;
