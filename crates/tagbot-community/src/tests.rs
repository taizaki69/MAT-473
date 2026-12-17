//! Integración sin red de test_points.py, test_menus.py, test_help.py, test_chat.py y test_bot.py.
use crate::{install, points::today, shop::ITEMS};
use futures::future::BoxFuture;
use std::{
    collections::HashSet,
    sync::{Arc, LazyLock},
};
use tagbot_app::{
    App, Config,
    ports::{Help, Sealer},
};
use tagbot_discord::{
    Bot, COMMANDS, Command, Context, Delivery, Out, Permissions, Result, Value, json,
    messages::embed_len, testkit::*,
};

pub(crate) const G: u64 = 200;
pub(crate) const U: u64 = 42;
pub(crate) const V: u64 = 555000111222333444;
pub(crate) const OWNER: u64 = 100000000000000002;
pub(crate) const CLICK: &str = "INTERACTION_CREATE";
pub(crate) fn golden() -> &'static Value {
    static DATA: LazyLock<Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../tests/golden/python.json")).unwrap()
    });
    &DATA
}

struct FakeSealer;
impl Sealer for FakeSealer {
    fn seal<'a>(
        &'a self,
        _: &'a Context,
        _: Delivery,
        out: Out,
        _: &'static str,
        _: bool,
    ) -> BoxFuture<'a, Result<Vec<Out>>> {
        Box::pin(async move { Ok(vec![out]) })
    }
}
pub(crate) struct Fixture {
    pub s: Arc<App>,
    pub bot: Bot,
    pub rest: Recorder,
}
impl Fixture {
    pub async fn new() -> anyhow::Result<Self> {
        let mut config = Config::default();
        config.ai_admins.insert(OWNER);
        config.ai_guilds.insert(G);
        config.chat.daily_limit = 200;
        config.agent.daily_limit = 6;
        config.images.user_daily_limit = 20;
        Self::with(config, false).await
    }
    pub(crate) async fn with(config: Config, catalog: bool) -> anyhow::Result<Self> {
        let s = App::memory(config)?;
        let mut b = s.builder();
        install(&mut b, &s)?;
        b.state::<Arc<dyn Sealer>>(Arc::new(FakeSealer));
        if catalog {
            for m in COMMANDS
                .iter()
                .filter(|m| !matches!(m.cog.as_str(), "Help" | "Points" | "Rankings" | "Settings"))
            {
                b.command(Command::port(&m.name, |_| async { Ok(()) })?.dynamic_cooldown(|_| None));
            }
        }
        let (bot, rest) = b.test()?;
        bot.dispatch("READY", json!({"user":user(999,"TagBot")}))
            .await;
        let f = Self { s, bot, rest };
        f.permissions(false).await;
        Ok(f)
    }
    async fn permissions(&self, manager: bool) {
        let mut g = guild(G);
        let mut bits = Permissions::VIEW_CHANNEL
            | Permissions::SEND_MESSAGES
            | Permissions::MANAGE_MESSAGES
            | Permissions::MANAGE_WEBHOOKS;
        if manager {
            bits |= Permissions::MANAGE_GUILD
        }
        g["roles"][0]["permissions"] = json!(bits.bits().to_string());
        g["channels"] = json!([channel(300, "general"), channel(555, "texto")]);
        self.bot.dispatch("GUILD_CREATE", g).await;
    }
    pub async fn send(&self, m: Value) {
        self.bot.dispatch("MESSAGE_CREATE", m).await
    }
    pub async fn say(&self, text: &str) {
        self.send(message(text)).await
    }
    pub fn one(&self) -> Value {
        let calls = self.rest.take();
        assert_eq!(calls.len(), 1, "{calls:?}");
        calls[0].data().clone()
    }
    /// /tienda: la tienda privada, en el mensaje 10001 si es lo primero que se envía.
    pub async fn shop(&self) -> Value {
        self.bot.dispatch(CLICK, slash("tienda", vec![])).await;
        let out = self.one();
        assert_eq!(out["flags"], 64, "{out}");
        out
    }
    pub async fn command(&self, text: &str) -> Value {
        self.say(text).await;
        self.one()["embeds"][0].clone()
    }
    pub(crate) async fn interact(&self, m: Value) -> Call {
        self.bot.dispatch(CLICK, m).await;
        let mut calls = self.rest.take();
        assert_eq!(calls.len(), 1, "{calls:?}");
        calls.remove(0)
    }
    pub(crate) async fn update(&self, m: Value) -> Value {
        let call = self.interact(m).await;
        assert_eq!(call.body["type"], 7, "{call:?}");
        call.data().clone()
    }
    fn help(&self, topic: &str, g: u64) -> Value {
        self.bot
            .state::<Arc<dyn Help>>()
            .unwrap()
            .help_embed(&self.bot, Some(g), topic)
            .unwrap()
    }
    fn commands(&self, g: u64) -> String {
        self.bot
            .state::<Arc<dyn Help>>()
            .unwrap()
            .commands_text(&self.bot, g)
            .unwrap()
    }
}

pub(crate) fn choose(key: &str, value: &str) -> Value {
    let mut c = click(10001, key);
    c["data"]["values"] = json!([value]);
    c["data"]["component_type"] = json!(3);
    c
}
pub(crate) fn person(uid: u64) -> Value {
    let mut c = choose("shop:person", &uid.to_string());
    c["data"]["component_type"] = json!(5);
    c["data"]["resolved"] = json!({"users":{uid.to_string():user(uid,"Pepe")}});
    c
}
fn submit(modal: &Call, text: &str) -> Value {
    assert_eq!(modal.body["type"], 9);
    let mut c = interaction(
        5,
        json!({"custom_id":modal.data()["custom_id"],"components":[{"type":1,"components":[{"type":4,"custom_id":"text","value":text}]}]}),
    );
    c["message"] = json!({"id":"10001"});
    c
}
fn stranger(key: &str) -> Value {
    let mut c = click(10001, key);
    c["member"]["user"] = user(17, "Luz");
    c
}
pub(crate) fn desc(v: &Value) -> &str {
    v["embeds"][0]["description"].as_str().unwrap()
}
#[tokio::test]
async fn test_removed_commands_are_gone() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for name in ["racha", "rachas", "canjear", "puntos", "tp top", "tp pagar"] {
        assert!(f.bot.get_command(name).is_none_or(|c| c.meta.name == "tp"));
    }
    Ok(())
}
#[tokio::test]
async fn test_wrong_usage_points_to_the_help_of_that_command() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let e = f.command(",pagar «sin cerrar").await;
    assert!(
        e["description"]
            .as_str()
            .unwrap()
            .contains("Más ayuda: ,help puntos"),
        "{e}"
    );
    Ok(())
}
#[tokio::test]
async fn test_points_use_the_server_emoji() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    assert!(
        f.command(",perfil").await["description"]
            .as_str()
            .unwrap()
            .contains("🪙")
    );
    let mut g = guild(G);
    g["emojis"] = json!([{"id":"5","name":"tegcoin","available":true}]);
    f.bot.dispatch("GUILD_CREATE", g).await;
    assert!(
        f.command(",perfil").await["description"]
            .as_str()
            .unwrap()
            .contains("<:tegcoin:5>")
    );
    assert!(
        f.shop().await["embeds"][0]["description"]
            .as_str()
            .unwrap()
            .contains("<:tegcoin:5>")
    );
    f.say(",top puntos").await;
    let out = f.one();
    assert_eq!(out["embeds"][0]["title"], "<:tegcoin:5> TEGCpoints");
    assert_eq!(
        out["components"][0]["components"][0]["options"][1]["emoji"]["id"],
        "5"
    );
    f.bot
        .dispatch(
            "GUILD_EMOJIS_UPDATE",
            json!({"guild_id":"200","emojis":[{"id":"5","name":"tegcoin","available":false}]}),
        )
        .await;
    assert!(
        f.command(",perfil").await["description"]
            .as_str()
            .unwrap()
            .contains("🪙")
    );
    let mut other = guild(201);
    other["emojis"] = json!([{"id":"6","name":"TegCoin","available":true,"animated":true}]);
    f.bot.dispatch("GUILD_CREATE", other).await;
    assert!(
        f.command(",perfil").await["description"]
            .as_str()
            .unwrap()
            .contains("<a:TegCoin:6>")
    );
    Ok(())
}
#[tokio::test]
async fn test_shop_lists_everything() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 700, "inicio")?;
    let out = f.shop().await;
    assert_eq!(
        out["components"][0]["components"][0]["options"]
            .as_array()
            .unwrap()
            .len(),
        ITEMS.len()
    );
    for case in golden()["shop"].as_array().unwrap() {
        let key = case[0].as_str().unwrap();
        if key.is_empty() {
            assert_eq!(out["embeds"][0], case[1])
        } else {
            let detail = f.update(choose("shop:item", key)).await;
            assert_eq!(detail["embeds"][0], case[1]);
            f.update(click(10001, "shop:back")).await;
        }
    }
    Ok(())
}
#[tokio::test]
async fn test_the_shop_menu_buys_a_lock_once_even_with_a_double_click() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 2000, "inicio")?;
    f.shop().await;
    let out = f.update(choose("shop:item", "uwu")).await;
    assert_eq!(out["components"][1]["components"][0]["disabled"], true);
    let out = f.update(person(V)).await;
    assert_eq!(out["components"][1]["components"][0]["disabled"], false);
    assert!(desc(&out).contains(&format!("<@{V}>")));
    for _ in 0..2 {
        f.bot.submit(CLICK, click(10001, "shop:buy:uwu"))
    }
    f.bot.idle().await;
    let calls = f.rest.take();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(calls.iter().filter(|c| c.body["type"] == 6).count(), 1);
    let update = calls.iter().find(|c| c.body["type"] == 7).unwrap();
    assert!(desc(update.data()).contains("1.400"));
    let sent = calls
        .iter()
        .find(|c| c.path == "channels/300/messages")
        .unwrap();
    assert_eq!(sent.data()["embeds"][0]["author"]["name"], "Ana");
    assert_eq!(sent.data()["embeds"][0]["title"], "✅ uwulock comprado");
    assert_eq!(f.s.store.tegc(G, U)?.balance, 1400);
    assert_eq!(f.s.uwu_mode(G, V), Some("uwu"));
    Ok(())
}
#[tokio::test]
async fn test_the_shop_refuses_quietly_and_belongs_to_whoever_opened_it() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 700, "inicio")?;
    f.shop().await;
    let out = f.update(choose("shop:item", "titulo")).await;
    assert!(desc(&out).contains("te faltan 800"));
    assert_eq!(out["components"][0]["components"][0]["disabled"], true);
    f.update(click(10001, "shop:back")).await;
    f.update(choose("shop:item", "uwu")).await;
    f.update(person(OWNER)).await;
    assert!(f.interact(click(10001, "shop:buy:uwu")).await.ephemeral());
    assert!(f.interact(stranger("shop:back")).await.ephemeral());
    assert_eq!(f.s.store.tegc(G, U)?.balance, 700);
    Ok(())
}
#[tokio::test]
async fn test_the_title_is_written_in_a_modal() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 2000, "inicio")?;
    f.shop().await;
    f.update(choose("shop:item", "titulo")).await;
    let modal = f.interact(click(10001, "shop:buy:titulo")).await;
    assert_eq!(modal.data()["title"], "Tu título");
    assert_eq!(f.s.store.tegc(G, U)?.balance, 2000);
    let m = submit(&modal, "El Rey Gato");
    f.bot.dispatch(CLICK, m.clone()).await;
    f.bot.dispatch(CLICK, m).await;
    assert_eq!(f.rest.take().len(), 2);
    let p = f.s.store.tegc(G, U)?;
    assert_eq!(p.title, "El Rey Gato");
    assert_eq!(p.balance, 500);
    Ok(())
}
#[tokio::test]
async fn old_modal_cannot_buy_new_selection() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 2000, "inicio")?;
    f.shop().await;
    f.update(choose("shop:item", "titulo")).await;
    let modal = f.interact(click(10001, "shop:buy:titulo")).await;
    f.update(click(10001, "shop:back")).await;
    f.update(choose("shop:item", "escudo")).await;
    assert_eq!(f.interact(submit(&modal, "Rey")).await.body["type"], 6);
    assert_eq!(f.s.store.tegc(G, U)?.balance, 2000);
    Ok(())
}
#[tokio::test]
async fn test_top_switches_between_rankings_and_pages() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let store = &f.s.store;
    store.tegc_set(
        G,
        U,
        &[
            ("streak", &5),
            ("best", &9),
            ("last_day", &today().to_string()),
            ("title", &"Gato"),
        ],
    )?;
    for n in 0..12 {
        store.tegc_add(G, 1000 + n, 10 + n as i64, "x")?;
    }
    for (name, vote, adult) in [
        ("tag0", 1, false),
        ("tag1", -1, false),
        ("picante", 1, true),
    ] {
        let t = store.create(G, name, "x", U, None, adult)?;
        store.vote(G, &t.id, 1, vote)?;
    }
    store.guess_record(G, U, true)?;
    f.say(",top").await;
    let out = f.one();
    assert_eq!(desc(&out), "1. <@42> · 5 días · «Gato»");
    assert_eq!(out["components"].as_array().unwrap().len(), 1);
    let out = f.update(choose("top:board", "puntos")).await;
    assert!(desc(&out).starts_with("1. <@1011> · 21\n"));
    assert_eq!(out["components"][1]["components"][0]["disabled"], true);
    let out = f.update(click(10001, "top:next")).await;
    assert_eq!(desc(&out), "11. <@1001> · 11\n12. <@1000> · 10");
    assert_eq!(out["components"][1]["components"][1]["disabled"], true);
    for (key, expected) in [
        ("votados", "1. tag0 · +1 (1⬆️ 0⬇️)\n2. tag1 · -1 (0⬆️ 1⬇️)"),
        ("peores", "1. tag1"),
        ("tags", "Todavía no se ha usado ningún tag."),
        ("guess", "1. <@42> · 1/1 (100 %)"),
    ] {
        let out = f.update(choose("top:board", key)).await;
        assert!(desc(&out).starts_with(expected), "{out}");
        assert!(!desc(&out).contains("picante"));
    }
    assert!(f.interact(stranger("top:next")).await.ephemeral());
    let call = f
        .interact(slash(
            "top",
            vec![json!({"name":"ranking","type":3,"value":"puntos"})],
        ))
        .await;
    assert_eq!(call.data()["embeds"][0]["title"], "🪙 TEGCpoints");
    Ok(())
}
#[tokio::test]
async fn test_settings_panel_changes_everything_and_checks_permissions() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    assert!(
        f.command(",ajustes").await["description"]
            .as_str()
            .unwrap()
            .contains("Gestionar servidor")
    );
    f.permissions(true).await;
    f.s.store.set_setting(G, "chat_channels", "555,666")?;
    f.say(",ajustes").await;
    let initial = f.one();
    assert_eq!(
        initial["components"][1]["components"][0]["default_values"],
        json!([{"type":"channel","id":"555"}])
    );
    let button = |key| click(10002, key);
    f.update(button("chat")).await;
    let out = f.update(button("images")).await;
    assert!(
        desc(&out).contains("Chat con IA: **apagado**")
            && desc(&out).contains("Imágenes con IA: **apagadas**")
    );
    for key in ["chat", "images"] {
        assert_eq!(f.s.store.setting(G, key, "")?, "off")
    }
    f.update(button("chat")).await;
    assert_eq!(f.s.store.setting(G, "chat", "")?, "on");
    let mut channels = button("channels");
    channels["data"]["values"] = json!(["555", "300"]);
    f.update(channels.clone()).await;
    assert_eq!(f.s.store.setting(G, "chat_channels", "")?, "300,555");
    channels["data"]["values"] = json!([]);
    assert!(desc(&f.update(channels).await).contains("todos los canales"));
    let modal = f.interact(button("goal")).await;
    f.update(submit(&modal, "٢٠")).await;
    assert_eq!(f.s.goal(G)?, 20);
    let modal = f.interact(button("goal")).await;
    let refused = f.interact(submit(&modal, "0")).await;
    assert!(refused.ephemeral() && desc(refused.data()).contains("entre 1 y 500"));
    let modal = f.interact(button("goal")).await;
    f.permissions(false).await;
    for c in [submit(&modal, "30"), button("chat")] {
        let denied = f.interact(c).await;
        assert!(denied.ephemeral() && desc(denied.data()).contains("Ya no tienes permiso"));
    }
    assert_eq!(f.s.goal(G)?, 20);
    Ok(())
}

#[tokio::test]
async fn test_bot_admins_only_get_the_goal() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.bot_admin_add(U, 1)?;
    f.say(",config").await;
    let panel = f.one();
    assert_eq!(panel["components"].as_array().unwrap().len(), 1);
    let items = panel["components"][0]["components"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["label"], "Meta de la racha");
    assert_eq!(f.interact(click(10001, "goal")).await.body["type"], 9);
    Ok(())
}

#[tokio::test]
async fn test_usage_is_in_one_place() -> anyhow::Result<()> {
    let mut config = Config::default();
    config.chat.daily_limit = 200;
    config.agent.daily_limit = 10;
    config.images.user_daily_limit = 100;
    let f = Fixture::with(config, false).await?;
    let store = &f.s.store;
    store.chat_record(G, U, 2, 500, 0.0042, 1)?;
    store.chat_record(G, V, 0, 0, 0.5, 1)?;
    store.image_record(G, U, 3, 0, 0.126)?;
    store.agent_record(G, U, 2, 0.3)?;
    let call = f.interact(slash("uso", vec![])).await;
    let text = desc(call.data());
    assert!(
        call.ephemeral()
            && text.contains("1 de 200 mensajes")
            && text.contains("**Imágenes**: 3 de 100")
    );
    assert!(text.contains("2 de 10 tareas · esta semana 2 de 5") && !text.contains('$'));
    f.permissions(true).await;
    let e = f.command(",uso").await;
    let text = e["description"].as_str().unwrap();
    assert!(
        text.contains("2 mensajes · 2 personas · $0.50") && text.contains("$0.13"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn test_topics_are_found_by_name_alias_or_accent() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for (key, aliases) in [
        (
            "ia",
            &["Imágenes", "images", "AGENT", "ai", "ima\u{301}genes"][..],
        ),
        ("tags", &["t"][..]),
        ("puntos", &["rachas"][..]),
        ("", &["nada"][..]),
    ] {
        for alias in aliases {
            assert_eq!(f.help(alias, G), f.help(key, G))
        }
    }
    let auto = interaction(
        4,
        json!({"name":"help","type":1,"options":[{"name":"tema","type":3,"focused":true,"value":"VIdeO"}]}),
    );
    assert_eq!(
        f.interact(auto).await.data()["choices"],
        json!([{"name":"🎬 Vídeos y fotos","value":"media"}])
    );
    Ok(())
}

#[tokio::test]
async fn test_home_page_is_one_short_screen_with_real_commands() -> anyhow::Result<()> {
    let mut config = Config::default();
    config.ai_guilds.insert(G);
    let f = Fixture::with(config, true).await?;
    let home = f.help("", G);
    let description = home["description"].as_str().unwrap();
    assert!(description.chars().count() < 700 && description.contains(",web"));
    let mut shown = HashSet::new();
    for topic in ["", "tags", "ia", "media", "puntos"] {
        let page = f.help(topic, G);
        if !topic.is_empty() {
            assert!(
                description.contains(page["title"].as_str().unwrap().split_once(' ').unwrap().1)
            )
        }
        for span in page["description"]
            .as_str()
            .unwrap()
            .split('`')
            .skip(1)
            .step_by(2)
        {
            let cmd = span.strip_prefix(',').unwrap();
            let mut words = cmd.split_whitespace();
            let name = words.next().unwrap();
            let command = f.bot.get_command(name).unwrap_or_else(|| panic!("{cmd}"));
            assert!(!command.meta.hidden);
            if command.meta.name == "tag" && cmd != "t nombre" {
                let child = format!("{name} {}", words.next().unwrap());
                assert!(
                    f.bot
                        .get_command(&child)
                        .is_some_and(|c| c.meta.name.starts_with("tag ")),
                    "{cmd}"
                );
            }
            shown.insert(command.meta.name.as_str());
        }
    }
    for command in f
        .bot
        .commands()
        .map(|c| &c.meta)
        .filter(|m| !m.hidden && !m.name.contains(' ') && m.name != "help")
    {
        assert!(shown.contains(command.name.as_str()), "{}", command.name);
    }
    assert!(
        !f.help("", 201)["description"]
            .as_str()
            .unwrap()
            .contains(",ask")
    );
    Ok(())
}

#[tokio::test]
async fn test_topic_pages_are_short_and_show_current_limits() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    for topic in ["tags", "ia", "media", "puntos"] {
        let page = f.help(topic, G);
        assert!(page["description"].as_str().unwrap().chars().count() < 1500);
        assert!(embed_len(&page) <= 6000);
    }
    assert!(
        f.help("ia", G)["description"]
            .as_str()
            .unwrap()
            .contains("200 mensajes, 6 tareas del agente, 20 imágenes")
    );
    assert_eq!(
        f.help("ia", 201)["description"],
        "⚠️ La IA no está disponible en este servidor."
    );
    f.s.store.set_setting(G, "streak_goal", "33")?;
    assert!(
        f.help("puntos", G)["description"]
            .as_str()
            .unwrap()
            .contains("Manda 33 mensajes")
    );
    Ok(())
}

#[tokio::test]
async fn test_help_command_replaces_the_default_and_tag_help_is_gone() -> anyhow::Result<()> {
    let f = Fixture::with(Config::default(), true).await?;
    for name in ["help", "ayuda", "comandos"] {
        assert_eq!(f.bot.get_command(name).unwrap().meta.cog, "Help")
    }
    assert!(f.bot.get_command("tag help").is_none());
    assert!(f.bot.slash_json().iter().any(|cmd| cmd["name"] == "help"));
    f.say(",ayuda imágenes").await;
    let out = f.one();
    assert_eq!(out["embeds"][0]["title"], "💬 IA");
    let choices = out["components"][0]["components"][0]["options"]
        .as_array()
        .unwrap();
    assert_eq!(choices[0]["value"], "inicio");
    assert_eq!(choices.iter().filter(|x| x["default"] == true).count(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn test_menu_switches_pages_only_for_whoever_asked() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.command(",help").await;
    assert!(f.interact(stranger("help:topic")).await.ephemeral());
    let out = f.update(choose("help:topic", "media")).await;
    assert_eq!(out["embeds"][0]["title"], "🎬 Vídeos y fotos");
    tokio::time::advance(std::time::Duration::from_secs(301)).await;
    tokio::task::yield_now().await;
    assert_eq!(f.one()["components"], json!([]));
    Ok(())
}

#[tokio::test]
async fn python_help_and_commands_text() -> anyhow::Result<()> {
    for case in golden()["help"].as_array().unwrap() {
        let mut config = Config {
            prefix: case[0].as_str().unwrap().to_owned(),
            guess_user_id: case[1].as_bool().unwrap().then_some(1),
            ..Default::default()
        };
        config.ai_guilds.insert(G);
        let limit = u64::from(case[2].as_bool().unwrap());
        config.chat.daily_limit = 200 * limit;
        config.agent.daily_limit = 6 * limit;
        config.images.user_daily_limit = 20 * limit;
        let f = Fixture::with(config, false).await?;
        f.s.store.set_setting(G, "streak_goal", "37")?;
        let g = case[3].as_u64().unwrap();
        for (topic, page) in case[4].as_object().unwrap() {
            assert_eq!(&f.help(topic, g), page);
        }
        assert_eq!(f.commands(g), case[5]);
    }
    Ok(())
}

#[tokio::test]
async fn test_default_prefix_is_comma_and_bot_does_not_use_markdown_bold() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    assert_eq!(f.bot.prefix(), ",");
    let e = f.help("tags", G);
    let text = e["description"].as_str().unwrap();
    assert!(
        text.contains(",t create nombre texto") && !text.contains(".tag") && !text.contains("**")
    );
    Ok(())
}
#[tokio::test]
async fn test_help_mentions_replying_to_a_message() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    assert!(
        f.help("tags", G)["description"]
            .as_str()
            .unwrap()
            .contains("respondiendo")
    );
    Ok(())
}
#[tokio::test]
async fn test_guess_is_registered_and_documented() -> anyhow::Result<()> {
    let f = Fixture::with(Config::default(), true).await?;
    assert!(f.bot.get_command("guess").is_some());
    let e = f.help("tags", G);
    let text = e["description"].as_str().unwrap();
    assert!(text.contains(",guess") && text.contains("Kert"));
    Ok(())
}
#[tokio::test]
async fn test_the_guess_game_keeps_its_own_buttons_and_rate_is_gone() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let e = f.help("tags", G);
    let text = e["description"].as_str().unwrap();
    assert!(text.contains("⬆️ ⬇️") && !text.contains(",rate"));
    Ok(())
}
#[tokio::test]
async fn test_help_mentions_memory_and_the_name_trigger() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let e = f.help("ia", G);
    let text = e["description"].as_str().unwrap();
    assert!(text.contains("MAT-473") && text.contains(",memory"));
    Ok(())
}
#[tokio::test]
async fn test_bot_help_lists_only_real_commands() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let text = f.commands(G);
    for keyword in [",t info nombre", ",ajustes", ",dl enlace"] {
        assert!(text.contains(keyword))
    }
    for i in ITEMS {
        assert!(text.contains(i.name) && text.contains(i.description))
    }
    Ok(())
}

#[tokio::test]
async fn usage_changes_at_utc_midnight() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let before = "2026-12-10T23:59:59Z".parse()?;
    f.s.store.set_clock(move || before);
    f.s.store.chat_record(G, U, 0, 0, 0.1, 1)?;
    f.s.store.agent_record(G, U, 1, 0.1)?;
    f.s.store.image_record(G, U, 1, 0, 0.1)?;
    let after = "2026-12-11T00:00:00Z".parse()?;
    f.s.store.set_clock(move || after);
    let e = f.command(",uso").await;
    let text = e["description"].as_str().unwrap();
    assert!(
        text.contains("0 de 200 mensajes")
            && text.contains("0 de 6 tareas")
            && text.contains("0 de 20")
    );
    Ok(())
}

#[tokio::test]
async fn failed_shop_refresh_never_repeats_a_committed_purchase() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 2000, "inicio")?;
    f.shop().await;
    f.update(choose("shop:item", "escudo")).await;
    f.rest.reply(
        "interactions/101/test/callback?with_response=true",
        Err(tagbot_discord::Error::Http(404, 10008)),
    );
    f.bot.dispatch(CLICK, click(10001, "shop:buy:escudo")).await;
    let calls = f.rest.take();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].path, "channels/300/messages");
    assert_eq!(
        f.interact(click(10001, "shop:buy:escudo")).await.body["type"],
        6
    );
    let p = f.s.store.tegc(G, U)?;
    assert_eq!((p.balance, p.shields), (1250, 1));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn expired_shop_rejects_pending_title_modal() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 2000, "inicio")?;
    f.shop().await;
    f.update(choose("shop:item", "titulo")).await;
    let modal = f.interact(click(10001, "shop:buy:titulo")).await;
    tokio::time::advance(std::time::Duration::from_secs(301)).await;
    tokio::task::yield_now().await;
    assert_eq!(f.one()["components"], json!([]));
    let refused = f.interact(submit(&modal, "Rey")).await;
    assert!(refused.ephemeral());
    assert_eq!(desc(refused.data()), "Esta tienda ha caducado. Abre otra.");
    assert_eq!(f.s.store.tegc(G, U)?.balance, 2000);
    Ok(())
}

#[tokio::test]
async fn two_independent_shops_cannot_spend_one_balance_twice() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    f.s.store.tegc_add(G, U, 750, "inicio")?;
    f.shop().await;
    f.shop().await;
    for mid in [10001, 10002] {
        let mut c = choose("shop:item", "escudo");
        c["message"]["id"] = json!(mid.to_string());
        f.update(c).await;
    }
    for mid in [10001, 10002] {
        f.bot.submit(CLICK, click(mid, "shop:buy:escudo"))
    }
    f.bot.idle().await;
    let calls = f.rest.take();
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(calls.iter().filter(|c| c.ephemeral()).count(), 1);
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.path == "channels/300/messages")
            .count(),
        1
    );
    let p = f.s.store.tegc(G, U)?;
    assert_eq!((p.shields, p.balance), (1, 0));
    Ok(())
}

#[tokio::test]
async fn test_help_and_confirmations_are_embeds_without_bold() -> anyhow::Result<()> {
    let f = Fixture::new().await?;
    let page = f.help("tags", G);
    assert_eq!(page["title"], "🏷️ Tags");
    assert!(!page["description"].as_str().unwrap().contains("**"));
    Ok(())
}
