//! Port de tagbot/imagecmds.py. Un único camino de cobro para comandos, chat y tags.
use crate::input::{history, list, reference_id, text, token_url};
use futures::future::{BoxFuture, try_join_all};
use std::{collections::HashSet, sync::Arc};
use tagbot_app::{App, EarlyTyping, TagServices, avatar_url, message_image_urls, ports::Images};
use tagbot_core::{Result, StoreError, TagError};
use tagbot_discord::{
    Builder, Command, Context, Error, File, Out, Value, json,
    messages::{self, code},
};
use tagbot_engine::{Engine, GENERATED_PREFIX};
use tagbot_imaging::images::{
    DESCRIBE_COST, EDIT_PROMPT, GeneratedImage, MASHUP_PROMPT, MAX_INPUT_BYTES, OCR_PROMPT,
    SourceImage, is_gif, sniff_image,
};

const MAX_TAG_IMAGE_OPS: usize = 3;
const DISCORD_FILE_LIMIT: usize = 9 * 1024 * 1024;
struct Provider(Arc<App>);

#[derive(Clone, Copy)]
enum Caller {
    Command(&'static str),
    Tag,
    Chat,
}

pub fn install(b: &mut Builder, state: &Arc<App>) -> tagbot_discord::Result {
    let provider = Arc::new(Provider(state.clone()));
    for name in ["imagine", "edit", "mashup", "interrogate"] {
        let images = provider.clone();
        let state = state.clone();
        b.command(
            Command::port(name, move |ctx| {
                let images = images.clone();
                async move {
                    let stop = ctx.bot.cancellation();
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => Ok(()),
                        r = images.command(&ctx, name) => r,
                    }
                }
            })?
            .dynamic_cooldown(move |_| {
                let seconds = state.config.images.cooldown;
                (seconds > 0.).then_some((1, seconds))
            }),
        );
    }
    b.state::<Arc<dyn Images>>(provider);
    Ok(())
}

fn internal(e: Error) -> TagError {
    TagError::new(messages::error_text(&e, "", "", ""))
}
fn database(e: StoreError) -> TagError {
    match e {
        StoreError::Tag(t) => t,
        other => internal(other.into()),
    }
}

async fn reply_urls(ctx: &Context) -> Vec<String> {
    let Some(mid) = reference_id(ctx) else {
        return vec![];
    };
    let urls = message_image_urls(&ctx.raw["referenced_message"]);
    // Discord a veces incluye el mensaje sin sus adjuntos.
    if urls.is_empty()
        && let Ok(target) = ctx.bot.rest().message(ctx.channel_id(), mid).await
    {
        return message_image_urls(&target);
    }
    urls
}

enum Source {
    Url(String),
    Generated(Vec<u8>),
}

async fn download(ctx: &Context, sources: Vec<Source>) -> Result<Vec<SourceImage>> {
    let services = TagServices::new(ctx).map_err(internal)?;
    // Descargar en paralelo sin cambiar el orden de las referencias de la edición.
    try_join_all(sources.into_iter().enumerate().map(|(i, source)| {
        let services = &services;
        async move {
            let number = i + 1;
            let url = match source {
                Source::Generated(data) => {
                    return Ok(SourceImage {
                        data: data.into(),
                        mime: "image/png".into(),
                        name: format!("imagen{number}.png"),
                    });
                }
                Source::Url(url) => url,
            };
            let response = services
                .download(&url, &mut Engine::default(), MAX_INPUT_BYTES)
                .await
                .map_err(|_| TagError::image("No pude descargar una de las imágenes."))?;
            let data = response.data.clone();
            if is_gif(&data) {
                return Err(TagError::image(
                    "Los GIF no sirven: usa una imagen PNG, JPG o WebP.",
                ));
            }
            let (mime, ext) = match sniff_image(&data) {
                Some("image/png") => ("image/png", "png"),
                Some("image/jpeg") => ("image/jpeg", "jpg"),
                Some("image/webp") => ("image/webp", "webp"),
                _ => {
                    return Err(TagError::image(
                        "Uno de los archivos no es una imagen PNG, JPG o WebP.",
                    ));
                }
            };
            Ok(SourceImage {
                data,
                mime: mime.into(),
                name: format!("imagen{number}.{ext}"),
            })
        }
    }))
    .await
}

fn is_image_attachment(a: &Value, edit: bool) -> bool {
    let kind = text(&a["content_type"]);
    // Discord puede omitir el tipo incluso en el adjunto del propio comando.
    // download comprueba el formato real antes de enviarlo al proveedor.
    kind.starts_with("image/")
        || (edit
            && (kind.is_empty() || kind == "application/octet-stream")
            && text(&a["filename"])
                .rsplit_once('.')
                .is_some_and(|(_, ext)| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp"
                    )
                }))
}

async fn collect<'a>(
    ctx: &Context,
    command: &str,
    input: &'a str,
) -> Result<(Vec<SourceImage>, &'a str)> {
    let edit = command == "edit";
    let (min, max) = match command {
        "edit" => (1, 3),
        "mashup" => (2, 2),
        _ => (1, 1),
    };
    let mut urls: Vec<_> = list(&ctx.raw["attachments"])
        .iter()
        .filter(|a| is_image_attachment(a, edit))
        .filter_map(|a| a["url"].as_str().map(str::to_owned))
        .collect();
    let mut rest = input.trim();
    while urls.len() < max && !rest.is_empty() {
        let (token, remaining) = rest.split_once(' ').unwrap_or((rest, ""));
        let Some(found) = token_url(ctx, token.trim(), false) else {
            break;
        };
        urls.push(found);
        rest = remaining.trim();
    }
    if edit || urls.len() < min {
        let mut replied = reply_urls(ctx).await;
        if edit && !replied.is_empty() {
            urls.insert(0, replied.remove(0));
            urls.extend(replied);
            let mut seen = HashSet::new();
            urls.retain(|s| seen.insert(s.clone()));
        } else if !replied.is_empty() {
            urls.extend(replied);
        } else if urls.len() < min
            && !(edit && (!ctx.raw["message_reference"].is_null() || ctx.raw["type"] == 19))
        {
            // No editar por accidente otra foto del canal al faltar la respuesta.
            if let Some(found) = history(ctx)
                .await
                .iter()
                .map(message_image_urls)
                .find(|v| !v.is_empty())
            {
                urls.extend(found);
            }
        }
    }
    if urls.len() < min && command == "interrogate" {
        urls.push(avatar_url(ctx.author(), &ctx.raw["member"], ctx.guild_id()));
    }
    if urls.len() < min {
        return Err(TagError::image(if min == 1 {
            "No encontré ninguna imagen: adjunta una, pon un enlace, un emoji o un @usuario, o responde a un mensaje que la tenga."
        } else {
            "Necesito 2 imágenes, emojis o @usuarios."
        }));
    }
    let inputs = urls.into_iter().take(max).map(Source::Url).collect();
    Ok((download(ctx, inputs).await?, rest))
}

fn embed(ctx: &Context, description: &str) -> Value {
    let user = messages::user_data(ctx.author(), &ctx.raw["member"], ctx.guild_id());
    json!({"description": description, "color":0x5865F2, "author":{"name":user["nick"], "icon_url":user["avatar"]}})
}

impl Provider {
    fn check_ready(&self, ctx: &Context) -> Result<u64> {
        let guild = ctx.guild_id().ok_or_else(|| internal(Error::GuildOnly))?;
        self.0
            .check_images_ready(guild, ctx.user_id())
            .map_err(database)?;
        Ok(guild)
    }

    async fn paid<T>(
        &self,
        ctx: &Context,
        caller: Caller,
        describe: bool,
        request: impl Future<Output = Result<T>>,
        cost: impl FnOnce(&T) -> f64,
    ) -> Result<T> {
        // Repetir la política después de las descargas. La reserva se devuelve por Drop
        // ante error o cancelación. Si falla Discord el proveedor ya cobró la imagen.
        let guild = self.check_ready(ctx)?;
        let slot = self
            .0
            .reserve_images(guild, ctx.user_id(), (!describe).into(), describe.into())
            .map_err(database)?;
        // El chat ya escribe. Un tag de prefijo solo escribe después de reservar,
        // para no anunciar una operación sin cupo ni confirmar un slash ajeno.
        let _typing = if matches!(caller, Caller::Tag) && !ctx.is_interaction() {
            Some(ctx.typing().await.map_err(internal)?)
        } else {
            None
        };
        let stop = ctx.bot.cancellation();
        let result = tokio::select! {
            biased;
            _ = stop.cancelled() => return Err(internal(Error::Timeout)),
            r = request => r?,
        };
        slot.charge(cost(&result)).map_err(database)?;
        Ok(result)
    }

    async fn generate(
        &self,
        ctx: &Context,
        prompt: &str,
        images: Vec<SourceImage>,
        caller: Caller,
    ) -> Result<GeneratedImage> {
        // También el proveedor puede dibujar texto literal (comando, tag o
        // herramienta del chat). La descripción de Discord se sella por su lado.
        let sealed =
            crate::drawing_mode(&self.0, ctx).map(|mode| tagbot_uwu::seal_short(prompt, mode));
        let prompt = sealed.as_deref().unwrap_or(prompt);
        let client = &self.0.image_client;
        let settings = &self.0.config.images;
        let image = self
            .paid(
                ctx,
                caller,
                false,
                async {
                    if images.is_empty() {
                        client
                            .generate(prompt, &settings.model, &settings.quality)
                            .await
                    } else {
                        let prompt = if matches!(caller, Caller::Command("mashup")) {
                            format!("{MASHUP_PROMPT} {prompt}").trim_end().to_owned()
                        } else if matches!(caller, Caller::Command("edit"))
                            && images.len() > 1 && reference_id(ctx).is_some()
                        {
                            format!("Si la petición indica que un personaje u objeto de la segunda imagen o de otra referencia debe aparecer en la escena, intégralo de forma visible en la primera imagen. Aplica los cambios colectivos también a los sujetos añadidos. {EDIT_PROMPT} {prompt}")
                        } else {
                            format!("{EDIT_PROMPT} {prompt}")
                        };
                        client
                            .edit(images, &prompt, &settings.model, &settings.quality)
                            .await
                    }
                },
                |image| image.cost,
            )
            .await?;
        // La llamada ya se cobró. Si el lock empezó durante ella, descartar
        // el resultado: puede llevar el prompt original en los píxeles.
        if sealed.is_none() && crate::drawing_mode(&self.0, ctx).is_some() {
            return Err(TagError::new(tagbot_app::LOCKED));
        }
        Ok(image)
    }

    async fn describe(
        &self,
        ctx: &Context,
        image: SourceImage,
        ocr: bool,
        caller: Caller,
    ) -> Result<String> {
        let client = &self.0.image_client;
        self.paid(
            ctx,
            caller,
            true,
            async {
                if ocr {
                    client.describe_with(image, OCR_PROMPT, 3000).await
                } else {
                    client.describe(image).await
                }
            },
            |_| DESCRIBE_COST,
        )
        .await
    }

    async fn command(&self, ctx: &Context, name: &'static str) -> tagbot_discord::Result {
        let prompt = text(&ctx.args["text"]).trim();
        let prefix = ctx.bot.prefix();
        if name == "imagine" && prompt.is_empty() {
            let example = code(&format!("{prefix}imagine un gato astronauta"));
            return Err(TagError::image(format!(
                "Escribe lo que quieres ver, por ejemplo {example}."
            ))
            .into());
        }
        if name != "imagine" {
            self.check_ready(ctx)?;
        }
        let caller = Caller::Command(name);
        if name == "interrogate" {
            let description = EarlyTyping::run(ctx, async {
                let (images, _) = collect(ctx, name, prompt).await?;
                let image = images.into_iter().next().ok_or(Error::Input)?;
                Ok(self.describe(ctx, image, false, caller).await?)
            })
            .await?;
            let mut body = embed(ctx, &description.chars().take(3500).collect::<String>());
            body["footer"] = json!({"text":format!("Un prompt para {prefix}imagine")});
            ctx.reply(Out::embed(body)).await?;
            return Ok(());
        }
        EarlyTyping::run(ctx, async {
            let (images, prompt) = if name == "imagine" {
                (vec![], prompt)
            } else {
                collect(ctx, name, prompt).await?
            };
            if name == "edit" && prompt.is_empty() {
                let example = code(&format!("{prefix}edit ponle un sombrero"));
                let error =
                    format!("Dime qué cambiar, por ejemplo {example} (con la imagen adjunta).");
                return Err(TagError::image(error).into());
            }
            let image = self.generate(ctx, prompt, images, caller).await?;
            let prompt = if prompt.is_empty() { "mashup" } else { prompt };
            deliver(ctx, name, image, prompt).await
        })
        .await
    }
}

async fn deliver(
    ctx: &Context,
    name: &'static str,
    image: GeneratedImage,
    prompt: &str,
) -> tagbot_discord::Result {
    if image.data.len() > DISCORD_FILE_LIMIT {
        return Err(TagError::image(
            "La imagen generada es demasiado grande para enviarla por Discord.",
        )
        .into());
    }
    let mut body = embed(ctx, &prompt.chars().take(1500).collect::<String>());
    body["image"] = json!({"url":format!("attachment://{name}.png")});
    if let Some(revised) = image
        .revised_prompt
        .filter(|s| !s.is_empty() && s != prompt)
    {
        body["fields"] = json!([{
            "name":"Prompt usado",
            "value":revised.chars().take(1000).collect::<String>(),
            "inline":false
        }]);
    }
    let file =
        tokio::task::spawn_blocking(move || File::new(format!("{name}.png"), image.data.as_ref()))
            .await
            .map_err(Error::internal)?;
    ctx.reply(Out::embed(body).file(file)).await?;
    tracing::info!(
        "imagen servidor={} persona={} comando={name} modelo={} coste≈${:.3}",
        ctx.guild_id().unwrap_or_default(),
        ctx.user_id(),
        image.model,
        image.cost
    );
    Ok(())
}

impl Images for Provider {
    fn chat_image<'a>(
        &'a self,
        ctx: &'a Context,
        prompt: &'a str,
        sources: Vec<SourceImage>,
    ) -> BoxFuture<'a, Result<GeneratedImage>> {
        Box::pin(async move {
            self.check_ready(ctx)?;
            let prompt = prompt.trim();
            if prompt.is_empty() {
                return Err(TagError::image("Falta la descripción de la imagen."));
            }
            self.generate(ctx, prompt, sources, Caller::Chat).await
        })
    }

    fn tag_function<'a>(
        &'a self,
        ctx: &'a Context,
        engine: &'a mut Engine<'_>,
        name: &'a str,
        prompt: &'a str,
        urls: Vec<String>,
    ) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            self.check_ready(ctx)?;
            if engine.image_ops >= MAX_TAG_IMAGE_OPS {
                return Err(TagError::image(format!(
                    "Un tag puede usar como máximo {MAX_TAG_IMAGE_OPS} funciones de imágenes con IA."
                )));
            }
            engine.image_ops += 1;
            let describe = matches!(name, "interrogate" | "identify" | "ocr");
            let imagine = name.starts_with("imagine");
            if !describe && prompt.is_empty() {
                return Err(TagError::image(if imagine {
                    "Usa {imagine:descripción}."
                } else {
                    "Usa {edit:qué cambiar|imagen}."
                }));
            }
            let mut sources = Vec::new();
            if !imagine {
                for value in urls.into_iter().take(if describe { 1 } else { 3 }) {
                    let source = if value.starts_with(GENERATED_PREFIX) {
                        Source::Generated(
                            engine
                                .generated
                                .get(&value)
                                .ok_or_else(|| {
                                    TagError::image("Esa imagen generada no existe en este tag.")
                                })?
                                .clone(),
                        )
                    } else {
                        Source::Url(token_url(ctx, &value, false).ok_or_else(|| TagError::image("Una de las imágenes no es válida: usa un enlace, un emoji o un @usuario."))?)
                    };
                    sources.push(source);
                }
                if sources.is_empty() {
                    return Err(TagError::image(format!("{{{name}}} necesita una imagen.")));
                }
            }
            let images = if imagine {
                vec![]
            } else {
                download(ctx, sources).await?
            };
            if describe {
                let image = images
                    .into_iter()
                    .next()
                    .ok_or_else(|| TagError::image(format!("{{{name}}} necesita una imagen.")))?;
                return self.describe(ctx, image, name == "ocr", Caller::Tag).await;
            }
            let image = self.generate(ctx, prompt, images, Caller::Tag).await?;
            let data = Vec::from(image.data);
            if name.ends_with("url") {
                let key = format!("{GENERATED_PREFIX}{}", engine.generated.len() + 1);
                engine.generated.insert(key.clone(), data);
                Ok(key)
            } else {
                engine.add_file(data, &format!("{name}.png"), false, None)?;
                Ok(String::new())
            }
        })
    }
}
