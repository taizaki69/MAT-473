//! test_images.py: el doble local de tagbot-imaging detrás del despacho real.
use super::*;
use axum::body::Bytes;
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State},
    http::StatusCode,
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::GenericImageView;
use serde_json::{Value, json};
use std::{collections::VecDeque, sync::Arc};
use tagbot_app::{TagServices, ports::Images, render_async};
use tagbot_engine::RenderResult;
use tagbot_imaging::images::*;
use tokio::{net::TcpListener, sync::mpsc};

const GENERATED: &[u8] = b"\x89PNG\r\n\x1a\ngenerated";

struct Recorded {
    path: String,
    body: Value,
    files: Vec<(String, String, String, Bytes)>,
}
#[derive(Clone)]
struct Fake {
    tx: mpsc::UnboundedSender<Recorded>,
    responses: Arc<Mutex<VecDeque<(u16, Value)>>>,
}

async fn record(State(fake): State<Fake>, request: Request) -> (StatusCode, Json<Value>) {
    assert_eq!(request.headers()["authorization"], "Bearer sk-test");
    let path = request.uri().path().to_owned();
    let mut files = vec![];
    let body = if request.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("multipart/")
    {
        let mut form = Multipart::from_request(request, &()).await.unwrap();
        let mut fields = json!({});
        while let Some(field) = form.next_field().await.unwrap() {
            let name = field.name().unwrap().to_owned();
            if let Some(file) = field.file_name() {
                files.push((
                    name,
                    file.into(),
                    field.content_type().unwrap().into(),
                    field.bytes().await.unwrap(),
                ));
            } else {
                fields[name] = Value::String(field.text().await.unwrap());
            }
        }
        fields
    } else {
        let raw = to_bytes(request.into_body(), 64 * 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&raw).unwrap()
    };
    fake.tx.send(Recorded { path, body, files }).unwrap();
    let (status, body) = fake
        .responses
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| (200, picture()));
    if status == 0 {
        std::future::pending::<()>().await;
    }
    (StatusCode::from_u16(status).unwrap(), Json(body))
}

fn picture() -> Value {
    json!({"data":[{"b64_json":STANDARD.encode(GENERATED)}]})
}
fn source() -> SourceImage {
    SourceImage {
        data: Bytes::from_static(PNG),
        name: "imagen1.png".into(),
        mime: "image/png".into(),
    }
}

#[tokio::test]
async fn test_openai_errors_are_explained_and_the_reserved_image_is_returned() {
    let cases = [
        (
            400,
            json!({"error":{"code":"moderation_blocked","message":"x"}}),
            "normas de seguridad",
        ),
        (
            400,
            json!({"error":{"message":"Your request was rejected by the safety system."}}),
            "normas de seguridad",
        ),
        (
            400,
            json!({"error":{"type":"content_policy_violation"}}),
            "normas de seguridad",
        ),
        (
            401,
            json!({"error":{"message":"bad key"}}),
            "clave de OpenAI no es válida",
        ),
        (
            429,
            json!({"error":{"code":"insufficient_quota","message":"x"}}),
            "se le acabó el crédito",
        ),
        (
            429,
            json!({"error":{"message":"Billing limit"}}),
            "se le acabó el crédito",
        ),
        (
            429,
            json!({"error":{"code":"rate_limit_exceeded","message":"x"}}),
            "demasiadas peticiones",
        ),
        (
            403,
            json!({"error":{"message":"Your organization must be verified"}}),
            "no tiene acceso al modelo",
        ),
        (
            404,
            json!({"error":{"code":"model_not_found"}}),
            "no existe o tu clave no puede usarlo",
        ),
        (
            503,
            json!({"error":{"message":"overloaded"}}),
            "OpenAI está fallando",
        ),
        (
            400,
            json!({"error":{"message":"Invalid size"}}),
            "OpenAI rechazó la petición: Invalid size",
        ),
        (422, json!([]), "OpenAI rechazó la petición: 422"),
        (200, json!({"data":[]}), "no devolvió ninguna imagen"),
        (200, json!({"data":[{"b64_json":"%%%"}]}), "imagen ilegible"),
        (
            200,
            json!({"data":[{"b64_json":"YWJj"}]}),
            "imagen ilegible",
        ),
    ];

    let bot = Fixture::new().await;
    for (status, body, expected) in cases {
        bot.answer(status, body);
        contains(&bot.run(",imagine algo").await, expected);
        assert_eq!(bot.usage().images, 0);
        assert_eq!(bot.usage().cost, 0.);
    }
}

struct Fixture {
    state: Arc<App>,
    bot: Bot,
    rest: Recorder,
    http: Arc<Http>,
    fake: Fake,
    rx: mpsc::UnboundedReceiver<Recorded>,
}
impl Fixture {
    async fn new() -> Self {
        Self::with(|_| {}).await
    }
    async fn with(set: impl FnOnce(&mut Config)) -> Self {
        Self::with_delay(set, Duration::ZERO).await
    }
    async fn with_delay(set: impl FnOnce(&mut Config), delay: Duration) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let fake = Fake {
            tx,
            responses: Default::default(),
        };
        let router = Router::new()
            .route("/v1/{*tail}", post(record))
            .layer(DefaultBodyLimit::max(64 << 20))
            .with_state(fake.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = Config::default();
        config.images.api_key = "sk-test".into();
        config.images.cooldown = 0.;
        config.images.base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        set(&mut config);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let state = App::memory(config).unwrap();
        let http = Arc::new(Http {
            delay,
            ..Default::default()
        });
        let (bot, rest) = setup(&state, Some(http.clone())).await.unwrap();
        Self {
            state,
            bot,
            rest,
            http,
            fake,
            rx,
        }
    }
    fn answer(&self, status: u16, body: Value) {
        self.fake
            .responses
            .lock()
            .unwrap()
            .push_back((status, body));
    }
    fn describe(&self, description: &str) {
        self.answer(
            200,
            json!({"choices":[{"message":{"content":description}}]}),
        );
    }
    fn usage(&self) -> tagbot_core::storage::ImageToday {
        self.state.store.image_today(200, 42).unwrap()
    }
    fn ctx(&self) -> Context {
        self.bot.context(EVENT, message(""))
    }
    fn images(&self) -> &Arc<dyn Images> {
        self.bot.state().unwrap()
    }
    async fn run(&self, s: &str) -> Call {
        self.send(message(s)).await
    }
    async fn send(&self, msg: Value) -> Call {
        dispatch(&self.bot, &self.rest, msg).await
    }
    async fn tag(&self, content: &str) -> tagbot_core::Result<RenderResult> {
        self.render(self.ctx(), content, json!({})).await
    }
    async fn render(
        &self,
        ctx: Context,
        content: &str,
        context: Value,
    ) -> tagbot_core::Result<RenderResult> {
        Ok(render_async(
            TagServices::new(&ctx).unwrap(),
            context,
            String::new(),
            content.into(),
        )
        .await?
        .result)
    }
    fn next(&mut self) -> Recorded {
        self.rx.try_recv().unwrap()
    }
}

#[tokio::test]
async fn test_imagine_generates_and_replies_with_an_embed_and_the_file() {
    let mut b = Fixture::new().await;
    let mut msg = message(",imagine un gato astronauta");
    msg["member"]["nick"] = json!("Anita");
    let call = b.send(msg).await;
    let req = b.next();
    assert_eq!(req.path, "/v1/images/generations");
    assert_eq!(
        req.body,
        json!({"model":"gpt-image-2.6-flare","prompt":"un gato astronauta","n":1,"size":"auto","quality":"medium","moderation":"low"})
    );
    assert_eq!(call.files[0].filename, "imagine.png");
    assert_eq!(&*call.files[0].data, GENERATED);
    assert_eq!(embed(&call)["image"]["url"], "attachment://imagine.png");
    assert_eq!(embed(&call)["author"]["name"], "Anita");
    assert_eq!(embed(&call)["description"], "un gato astronauta");
    assert_eq!(call.data()["message_reference"]["message_id"], "100");
    assert_eq!((b.usage().images, b.usage().cost), (1, 0.063));
}

#[tokio::test]
async fn test_imagine_shows_the_revised_prompt_and_has_no_options() {
    let mut b = Fixture::new().await;
    let mut response = picture();
    response["data"][0]["revised_prompt"] = json!("Un barco pirata al atardecer");
    b.answer(200, response);
    let call = b.run(",imagine un barco -size wide -use dall-e-3").await;
    assert_eq!(b.next().body["prompt"], "un barco -size wide -use dall-e-3");
    assert_eq!(
        embed(&call)["fields"][0],
        json!({"name":"Prompt usado","value":"Un barco pirata al atardecer","inline":false})
    );
}

#[tokio::test]
async fn test_imagine_without_a_prompt_explains_how_to_use_it() {
    let b = Fixture::new().await;
    contains(&b.run(",imagine   ").await, "imagine un gato astronauta");
    assert!(b.rx.is_empty());
}

#[tokio::test]
async fn test_daily_limits_stop_the_requests_before_spending() {
    let b = Fixture::with(|c| {
        c.images.user_daily_limit = 2;
        c.images.guild_daily_limit = 2;
    })
    .await;
    for _ in 0..2 {
        assert_eq!(b.run(",imagine a").await.files.len(), 1);
    }
    contains(&b.run(",imagine a").await, "límite de 2 imágenes");
    let mut other = message(",imagine algo");
    other["author"] = user(9, "Eva");
    contains(&b.send(other).await, "Este servidor llegó al límite de 2");
    assert_eq!(b.rx.len(), 2);
    let b = Fixture::with(|c| {
        c.images.user_daily_limit = 0;
        c.images.guild_daily_limit = 0;
    })
    .await;
    b.state
        .store
        .image_record(200, 42, 10000, 10000, 0.)
        .unwrap();
    assert_eq!(b.run(",imagine otra").await.files.len(), 1);
}

#[tokio::test]
async fn test_commands_need_a_key_and_an_enabled_server() {
    let b = Fixture::with(|c| c.images.api_key.clear()).await;
    contains(&b.run(",imagine algo").await, "falta la clave de OpenAI");
    assert!(
        b.tag("{imagine:algo}")
            .await
            .unwrap_err()
            .message
            .contains("no están configuradas")
    );
    let b = Fixture::new().await;
    b.state.store.set_setting(200, "images", "off").unwrap();
    b.blocked("desactivadas en este servidor").await;
}
impl Fixture {
    async fn blocked(&self, reason: &str) {
        for name in ["edit", "imagine", "interrogate", "mashup"] {
            contains(&self.run(&format!(",{name} algo")).await, reason);
        }
        assert!(
            self.tag("{imagine:algo}")
                .await
                .unwrap_err()
                .message
                .contains(reason)
        );
        assert!(
            self.images()
                .chat_image(&self.ctx(), "algo", vec![])
                .await
                .unwrap_err()
                .message
                .contains(reason)
        );
        assert!(self.rx.is_empty() && self.http.urls().is_empty());
        assert_eq!(self.usage().images, 0);
    }
}

#[tokio::test]
async fn test_ai_only_works_in_the_allowed_server() {
    let b = Fixture::with(|c| {
        c.ai_guilds.insert(300);
    })
    .await;
    b.blocked("no está disponible en este servidor").await;
    assert!(b.state.images_enabled_in(300).unwrap());
    assert!(!b.state.images_enabled_in(200).unwrap());
}

#[tokio::test]
async fn test_banned_people_cannot_use_any_ai_feature() {
    let b = Fixture::new().await;
    b.state.store.ai_ban(42, 9, "").unwrap();
    b.blocked("No puedes usar las funciones de IA").await;
    assert!(b.state.check_images_ready(200, 8).is_ok());
}

#[tokio::test]
async fn test_the_dynamic_cooldown() {
    let b = Fixture::with(|c| c.images.cooldown = 5.).await;
    b.run(",imagine algo").await;
    contains(&b.run(",imagine más").await, "Espera");
    b.describe("hola");
    b.run(",identify").await;
    contains(&b.run(",interrogate").await, "Espera");
    assert_eq!(b.rx.len(), 2);
}

#[tokio::test]
async fn test_edit_sends_up_to_three_images_with_the_prompt() {
    let mut b = Fixture::new().await;
    let result = b
        .send(attached(
            &format!(",edit {URL} ponle un sombrero"),
            URL,
            "image/png",
        ))
        .await;
    let req = b.next();
    assert_eq!(req.path, "/v1/images/edits");
    assert_eq!(
        req.body["prompt"],
        format!("{EDIT_PROMPT} ponle un sombrero")
    );
    assert_eq!(req.files.len(), 2);
    for (part, _, mime, data) in req.files {
        assert_eq!(
            (part.as_str(), mime.as_str(), data.as_ref()),
            ("image[]", "image/png", PNG)
        );
    }
    assert_eq!(embed(&result)["description"], "ponle un sombrero");
    assert_eq!(b.usage().cost, 0.063);
}
#[tokio::test]
async fn test_edit_needs_an_image_and_a_prompt() {
    let b = Fixture::new().await;
    contains(
        &b.run(",edit ponle un sombrero").await,
        "No encontré ninguna imagen",
    );
    contains(&b.run(&format!(",edit {URL}")).await, "Dime qué cambiar");
    assert!(b.rx.is_empty());
}
#[tokio::test]
async fn test_downloaded_files_must_be_real_png_jpg_or_webp_images() {
    let b = Fixture::new().await;
    for (result, error) in [
        (
            Ok(Download::new("GIF89a-animado", URL, 200, "image/png")),
            "Los GIF no sirven",
        ),
        (
            Ok(Download::new("<html>", URL, 200, "image/png")),
            "no es una imagen PNG, JPG o WebP",
        ),
        (Err(TagError::new("falló")), "No pude descargar"),
    ] {
        b.http.enqueue(result);
        contains(&b.run(&format!(",edit {URL} algo")).await, error);
    }
    assert!(b.rx.is_empty());
}
#[tokio::test]
async fn test_mashup_merges_two_images() {
    let mut b = Fixture::new().await;
    b.run(&format!(",mashup {URL} {URL}?b con gafas")).await;
    let req = b.next();
    assert_eq!(req.files.len(), 2);
    assert_eq!(req.body["prompt"], format!("{MASHUP_PROMPT} con gafas"));
    contains(
        &b.run(&format!(",mashup {URL}")).await,
        "Necesito 2 imágenes",
    );
}
#[tokio::test]
async fn test_interrogate_describes_an_image_and_alias_identify_exists() {
    let b = Fixture::with(|c| c.images.user_daily_limit = 1).await;
    b.describe("Un gato naranja");
    let call = b.run(",identify").await;
    assert_eq!(embed(&call)["description"], "Un gato naranja");
    assert_eq!(embed(&call)["footer"]["text"], "Un prompt para ,imagine");
    b.describe("  ");
    contains(&b.run(",interrogate").await, "no pudo describir");
    assert_eq!(
        (b.usage().images, b.usage().describes, b.usage().cost),
        (0, 1, DESCRIBE_COST)
    );
    for _ in 0..4 {
        b.describe("algo");
        b.run(",interrogate").await;
    }
    assert_eq!(b.run(",imagine un perro").await.files.len(), 1);
    assert!(
        b.tag(&format!("{{ocr:{URL}}}"))
            .await
            .unwrap_err()
            .message
            .contains("límite diario de descripciones")
    );
    assert_eq!(b.usage().describes, 5);
    assert_eq!(b.rx.len(), 7);
}

#[tokio::test]
async fn test_plain_edit_reply_fetches_original_before_newer_image() {
    for partial in [false, true] {
        let b = Fixture::new().await;
        let original = attached("", URL, "image/png");
        let parent = if partial {
            message("")
        } else {
            original.clone()
        };
        b.rest.reply("channels/300/messages/5", Ok(original));
        b.bot
            .dispatch(EVENT, reply(",edit ponle un sombrero", parent))
            .await;
        assert_eq!(b.http.urls(), [URL]);
        assert_eq!(
            b.rest.calls().iter().any(|c| c.path.ends_with("/5")),
            partial
        );
        assert!(!b.rest.calls().iter().any(|c| c.path.contains("limit=")));
    }
}
#[tokio::test]
async fn test_plain_edit_missing_reply_reference_never_uses_history() {
    let b = Fixture::new().await;
    let mut msg = message(",edit algo");
    msg["type"] = json!(19);
    b.rest.reply(
        "channels/300/messages?limit=15&before=100",
        Ok(json!([attached("", URL, "image/png")])),
    );
    contains(&b.send(msg).await, "No encontré");
    assert!(b.http.urls().is_empty());
}
#[tokio::test]
async fn test_edit_empty_reply_does_not_pick_an_unrelated_photo() {
    let b = Fixture::new().await;
    b.rest.reply(
        "channels/300/messages?limit=15&before=100",
        Ok(json!([attached("", URL, "image/png")])),
    );
    contains(
        &b.send(reply(",edit algo", message(""))).await,
        "No encontré",
    );
    assert!(b.http.urls().is_empty());
}
#[tokio::test]
async fn test_edit_reply_includes_attached_character_without_content_type() {
    let mut b = Fixture::new().await;
    let mut msg = reply(
        ",edit que esté este personaje con todos",
        attached("", URL, "image/png"),
    );
    let extra = "https://x.org/personaje.webp";
    msg["attachments"] = json!([{"url":extra,"filename":"personaje.WEBP"}]);
    b.send(msg).await;
    let req = b.next();
    assert_eq!(b.http.urls(), [URL, extra]);
    assert_eq!(req.files.len(), 2);
    let prompt = req.body["prompt"].as_str().unwrap();
    assert!(prompt.contains("segunda imagen"));
    assert!(prompt.ends_with("que esté este personaje con todos"));
}
#[tokio::test]
async fn test_edit_reply_is_primary_with_extra_sources() {
    let b = Fixture::new().await;
    let mut msg = reply(",edit 🍓 cambia el fondo", attached("", URL, ""));
    msg["attachments"] = json!([attachment("https://x.org/extra.png", "image/png")]);
    let call = b.send(msg).await;
    assert_eq!(embed(&call)["description"], "cambia el fondo");
    assert_eq!(
        b.http.urls(),
        [
            URL,
            "https://x.org/extra.png",
            &tagbot_app::util::twemoji_url("🍓")
        ]
    );
}
#[tokio::test]
async fn test_images_are_found_in_emojis_mentions_replies_history_and_avatars() {
    let b = Fixture::new().await;
    let mut msg = message(",edit 🍓 <:fresa:123456> <@77> texto");
    msg["mentions"] = json!([{"id":"77","avatar":"a_luis"}]);
    b.send(msg).await;
    let mut parent = message("");
    parent["embeds"] = json!([{"image":{"url":URL}}]);
    b.send(reply(",edit cambia", parent)).await;
    b.rest.reply(
        "channels/300/messages?limit=15&before=100",
        Ok(json!([
            message("solo texto"),
            message("mira https://x.org/viejo.jpg?x=1 jaja")
        ])),
    );
    b.run(",edit cambia").await;
    b.describe("avatar");
    b.run(",identify").await;
    assert_eq!(
        b.http.urls(),
        [
            &tagbot_app::util::twemoji_url("🍓") as &str,
            "https://cdn.discordapp.com/emojis/123456.png?size=256",
            "https://cdn.discordapp.com/avatars/77/a_luis.png?size=1024",
            URL,
            "https://x.org/viejo.jpg?x=1",
            "https://cdn.discordapp.com/embed/avatars/0.png?size=1024"
        ]
    );
}

#[tokio::test]
async fn test_cogs_and_commands_are_registered_for_prefix_only() {
    let b = Fixture::new().await;
    for name in ["imagine", "edit", "mashup", "interrogate", "identify"] {
        assert_eq!(b.bot.get_command(name).unwrap().meta.cog, "Images");
    }
    assert!(b.bot.slash_json().is_empty());
}
#[test]
fn test_the_image_functions_are_no_longer_pending() {
    assert!(
        tagbot_engine::unsupported_functions(
            "{edit:a|b}{editurl:a}{imagine:a}{imagineurl:a}{ocr:x}{interrogate}{identify}"
        )
        .is_empty()
    );
}
#[tokio::test]
async fn test_edit_attaches_the_edited_image_from_a_url() {
    let mut b = Fixture::new().await;
    let result = b
        .tag(&format!("{{edit:ponle un sombrero|{URL}}}"))
        .await
        .unwrap();
    assert!(result.text.is_empty());
    assert_eq!(result.files[0].filename, "edit.png");
    assert_eq!(result.files[0].data, GENERATED);
    let request = b.next();
    assert_eq!(
        request.body["prompt"],
        format!("{EDIT_PROMPT} ponle un sombrero")
    );
    assert_eq!(request.files[0].3, PNG);
    assert_eq!(b.usage().images, 1);
}
#[tokio::test]
async fn test_edit_takes_the_image_from_the_message_when_none_is_given() {
    let b = Fixture::new().await;
    for script in [
        "{edit:hazlo realista|{image:{arg:0}}}",
        "{edit:hazlo realista}",
    ] {
        let result = b
            .render(
                b.ctx(),
                script,
                json!({"media":[{"url":URL,"type":"image/png"}]}),
            )
            .await
            .unwrap();
        assert_eq!(result.files.len(), 1);
    }
    assert_eq!(b.http.urls(), [URL, URL]);
}
#[tokio::test]
async fn test_imagine_and_the_url_variants_chain_inside_one_tag() {
    let mut b = Fixture::new().await;
    for script in [
        "{imagine:un gato astronauta}",
        "{attach:{imagineurl:un perro}}",
        "{edit:ponle gafas|{imagineurl:un gato}}",
    ] {
        let result = b.tag(script).await.unwrap();
        assert_eq!(result.files[0].data, GENERATED);
        assert_eq!(result.text, "");
    }
    let result = b
        .tag("{editurl:ponle gafas|{imagineurl:un gato}}")
        .await
        .unwrap();
    assert_eq!(result.text, "tagbot-image://2");
    assert!(result.files.is_empty());
    assert!(b.http.urls().is_empty());
    let mut edits = 0;
    while let Ok(req) = b.rx.try_recv() {
        if req.path.ends_with("/edits") {
            assert_eq!(req.files[0].3, GENERATED);
            edits += 1;
        }
    }
    assert_eq!(edits, 2);
}

#[tokio::test]
async fn test_interrogate_identify_and_ocr_return_text() {
    let mut b = Fixture::new().await;
    for name in ["interrogate", "identify", "ocr"] {
        b.describe("HOLA MUNDO");
        let result = b.tag(&format!("{{{name}:{URL}}}")).await.unwrap();
        assert_eq!(result.text, "HOLA MUNDO");
        let req = b.next();
        assert_eq!(
            req.body["max_completion_tokens"],
            if name == "ocr" { 3000 } else { 1500 }
        );
        assert_eq!(
            req.body["messages"][0]["content"][0]["text"],
            if name == "ocr" {
                OCR_PROMPT
            } else {
                DESCRIBE_PROMPT
            }
        );
    }
    assert_eq!(b.usage().describes, 3);
    b.describe("Un perro verde");
    let result = b
        .render(
            b.ctx(),
            "{imagine:{interrogate}}",
            json!({"media":[{"url":URL,"type":"image/png"}]}),
        )
        .await
        .unwrap();
    b.next();
    assert_eq!(b.next().body["prompt"], "Un perro verde");
    assert_eq!(result.files.len(), 1);
}

#[tokio::test]
async fn test_tag_image_functions_share_the_limits_and_refund_failures() {
    let b = Fixture::with(|c| c.images.user_daily_limit = 3).await;
    b.answer(500, json!({"error":{"message":"caído"}}));
    assert!(
        b.tag("{imagine:algo}")
            .await
            .unwrap_err()
            .message
            .contains("OpenAI está fallando")
    );
    assert_eq!(b.usage().images, 0);
    for _ in 0..3 {
        b.tag(&format!("{{edit:x|{URL}}}")).await.unwrap();
    }
    contains(&b.run(",imagine otra").await, "límite de 3 imágenes");
    assert_eq!(b.rx.len(), 4);
}
#[tokio::test]
async fn test_a_tag_can_only_run_three_image_functions_and_needs_what_it_uses() {
    let b = Fixture::new().await;
    for (script, s) in [
        (
            "{imagineurl:a}{imagineurl:b}{imagineurl:c}{imagineurl:d}",
            "como máximo 3 funciones",
        ),
        ("{imagine:}", "Usa {imagine"),
        ("{edit:|https://x/y.png}", "Usa {edit"),
        ("{edit:algo}", "necesita una imagen"),
        ("{ocr}", "necesita una imagen"),
        ("{edit:algo|tagbot-image://9}", "no existe"),
        ("{edit:algo|no-es-una-url}", "no es válida"),
    ] {
        let err = b.tag(script).await.unwrap_err();
        assert!(err.message.contains(s), "{script} {err}");
    }
    assert_eq!(b.rx.len(), 3);
}
#[tokio::test]
async fn test_image_looks_at_the_replied_message_before_the_history() {
    let b = Fixture::new().await;
    b.rest.reply(
        "channels/300/messages?limit=25",
        Ok(json!([attached(
            "",
            "https://x.org/recent.png",
            "image/png"
        )])),
    );
    let ctx = b
        .bot
        .context(EVENT, reply("", attached("", URL, "image/png")));
    assert_eq!(b.render(ctx, "{image}", json!({})).await.unwrap().text, URL);
    assert_eq!(
        b.tag("{image}").await.unwrap().text,
        "https://x.org/recent.png"
    );
}
#[tokio::test]
async fn test_chat_image_generates_or_edits_with_the_same_quota() {
    let mut b = Fixture::with(|c| c.images.user_daily_limit = 2).await;
    let ctx = b.ctx();
    let image = b
        .images()
        .chat_image(&ctx, " un gato ", vec![])
        .await
        .unwrap();
    assert_eq!(image.data, GENERATED);
    assert_eq!(b.next().body["prompt"], "un gato");
    b.images()
        .chat_image(&ctx, "ponle gafas", vec![source()])
        .await
        .unwrap();
    assert_eq!(
        b.next().body["prompt"],
        format!("{EDIT_PROMPT} ponle gafas")
    );
    assert_eq!(b.usage().images, 2);
    for (prompt, expected) in [("  ", "Falta la descripción"), ("otro", "límite de 2")] {
        assert!(
            b.images()
                .chat_image(&ctx, prompt, vec![])
                .await
                .unwrap_err()
                .message
                .contains(expected)
        );
    }
    assert!(b.rx.is_empty());
}

#[tokio::test]
async fn cancellation_and_last_slot() {
    let mut b = Fixture::with(|c| c.images.user_daily_limit = 1).await;
    b.answer(0, json!({}));
    let ctx = b.ctx();
    let provider = b.images().clone();
    let mut first = provider.chat_image(&ctx, "reserva", vec![]);
    tokio::select! {
        _ = &mut first => panic!("la respuesta está pendiente"),
        request = tokio::time::timeout(Duration::from_secs(4),b.rx.recv()) => { request.unwrap().unwrap(); assert_eq!(b.usage().images,1); },
    }
    contains(&b.run(",imagine algo").await, "límite de 1");
    assert!(b.rx.is_empty());
    drop(first);
    assert_eq!(b.usage().images, 0);
    b.rest
        .reply("channels/300/messages", Err(Error::Http(413, 0)));
    b.run(",imagine otra").await;
    assert_eq!((b.usage().images, b.usage().cost), (1, 0.063));
}

#[tokio::test]
async fn shutdown_refunds_pending_description() {
    let mut b = Fixture::new().await;
    b.answer(0, json!({}));
    b.bot.submit(EVENT, message(",interrogate"));
    tokio::time::timeout(Duration::from_secs(5), b.rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b.usage().describes, 1);
    b.bot.shutdown().await;
    assert_eq!((b.usage().describes, b.usage().cost), (0, 0.));
}
#[tokio::test]
async fn test_edit_uploads_big_images_reduced() {
    let mut b = Fixture::new().await;
    let photo = image::RgbImage::from_fn(4000, 3000, |x, y| {
        image::Rgb([(x * y) as u8, ((x + y) * 7) as u8, (y * x / 5) as u8])
    });
    let mut jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 95)
        .encode_image(&photo)
        .unwrap();
    b.http
        .enqueue(Ok(Download::new(jpg, URL, 200, "image/jpeg")));
    b.run(&format!(",edit {URL} ponle un sombrero")).await;
    let req = b.next();
    let (_, filename, mime, data) = &req.files[0];
    assert_eq!(filename, "imagen1.jpg");
    assert_eq!(mime, "image/jpeg");
    assert_eq!(
        image::load_from_memory(data).unwrap().dimensions(),
        (2048, 1536)
    );
}

#[tokio::test]
async fn test_early_typing_does_not_hold_up_the_work() {
    let b = Fixture::with_delay(|_| {}, Duration::from_millis(100)).await;
    let start = std::time::Instant::now();
    b.bot.submit(
        EVENT,
        message(",edit https://x.org/1.png https://x.org/2.png https://x.org/3.png pinta"),
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while b.http.urls().len() < 3 || b.rest.calls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(b.rest.calls()[0].path, "channels/300/typing");
    assert!(b.rx.is_empty());
    b.bot.idle().await;
    assert_eq!(b.usage().images, 1);
    eprintln!(
        "Edición local con tres descargas de 100 ms: {:?}",
        start.elapsed()
    );
}

#[tokio::test]
async fn ban_while_fetching_blocks_the_paid_call() {
    let b = Fixture::with_delay(|_| {}, Duration::from_millis(100)).await;
    b.bot.submit(EVENT, message(&format!(",edit {URL} pinta")));
    tokio::time::timeout(Duration::from_secs(3), async {
        while b.http.urls().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    b.state.store.ai_ban(42, 9, "").unwrap();
    b.bot.idle().await;
    assert_eq!(b.usage().images, 0);
    assert!(b.rx.is_empty());
    contains(
        b.rest.take().last().unwrap(),
        "No puedes usar las funciones de IA.",
    );
}

#[tokio::test]
async fn oversized_generation_is_paid_even_in_boosted_guilds() {
    let b = Fixture::new().await;
    let mut image = GENERATED.to_vec();
    image.resize((9 << 20) + 1, 0);
    b.answer(200, json!({"data":[{"b64_json":STANDARD.encode(image)}]}));
    contains(
        &b.run(",imagine oso").await,
        "La imagen generada es demasiado grande para enviarla por Discord.",
    );
    assert_eq!((b.usage().images, b.usage().cost), (1, 0.063));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_image_requests_share_guild_quota_and_refund_on_original_utc_day() {
    let mut b = Fixture::with(|c| c.images.guild_daily_limit = 1).await;
    b.state
        .store
        .set_clock(|| "2026-10-01T23:59:59Z".parse().unwrap());
    b.answer(0, json!({}));
    let ctx = b.ctx();
    let provider = b.images().clone();
    let mut first = provider.chat_image(&ctx, "una", vec![]);
    tokio::select! {
        _ = &mut first => panic!("la imagen sigue pendiente"),
        req = tokio::time::timeout(Duration::from_secs(4),b.rx.recv()) => {req.unwrap().unwrap();}
    }
    let mut other = message(",imagine otra");
    other["author"] = user(77, "Luis");
    b.bot.dispatch(EVENT, other).await;
    contains(
        b.rest.take().last().unwrap(),
        "Este servidor llegó al límite",
    );
    assert!(b.rx.is_empty());
    b.state
        .store
        .set_clock(|| "2026-10-02T00:00:01Z".parse().unwrap());
    drop(first);
    assert_eq!(b.usage().images, 0);
    b.state
        .store
        .set_clock(|| "2026-10-01T23:59:59Z".parse().unwrap());
    assert_eq!(b.usage().images, 0);
}
