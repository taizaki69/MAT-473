//! test_uwulock.py y test_site.py.
use super::*;

fn as_target(mut i: Value) -> Value {
    i["member"] = member(user(TARGET, "Luz"));
    i
}
fn submit(modal: &Call, mid: u64, text: &str) -> Value {
    assert_eq!(modal.body["type"], 9);
    let mut i = interaction(
        5,
        json!({"custom_id":modal.data()["custom_id"],"components":[{"type":1,"components":[{"type":4,"custom_id":"text","value":text}]}]}),
    );
    i["message"] = json!({"id":mid.to_string()});
    i
}
fn no_leaks(calls: &[Call]) {
    for c in calls {
        let body = c.body.to_string();
        for raw in [SECRET, ANSWER, tagbot_app::LOCKED] {
            assert!(!body.contains(raw), "{c:?}");
            for f in &c.files {
                assert!(
                    !f.filename.contains(raw)
                        && !f.description.as_deref().unwrap_or_default().contains(raw)
                );
                assert!(!f.data.windows(raw.len()).any(|s| s == raw.as_bytes()));
            }
        }
    }
}

/// ,tienda deja un botón (mensaje 699); pulsarlo abre la tienda privada (mensaje 700).
async fn open_shop(r: &Rig) -> Vec<Call> {
    r.rest.reply(SEND, Ok(json!({"id":"699"})));
    let button = r.cmd(",tienda").await;
    assert_eq!(
        sent(&button).data()["components"][0]["components"][0]["custom_id"],
        "shop:open"
    );
    r.rest.reply(
        "interactions/101/test/callback?with_response=true",
        Ok(json!({"resource":{"message":{"id":"700"}}})),
    );
    r.interact(click(699, "shop:open")).await
}

pub(super) async fn buy_lock(r: &Rig) -> Result<()> {
    r.app.store.tegc_add(200, 42, 2000, "inicio")?;
    let balance = r.app.store.tegc(200, 42)?.balance;
    let shop = open_shop(r).await;
    assert!(shop.iter().any(|c| c.ephemeral()), "{shop:?}");
    r.interact(choose(700, "shop:item", "uwu")).await;
    let mut person = choose(700, "shop:person", &TARGET.to_string());
    person["data"]["component_type"] = json!(5);
    person["data"]["resolved"] = json!({"users":{TARGET.to_string():user(TARGET,"Luz")}});
    let ready = r.interact(person).await;
    assert_eq!(
        ready[0].data()["components"][1]["components"][0]["disabled"],
        false,
        "{ready:?}"
    );
    for _ in 0..2 {
        r.bot.submit(CLICK, click(700, "shop:buy:uwu"))
    }
    timeout(WAIT, r.bot.idle()).await?;
    let calls = r.rest.take();
    assert_eq!(
        sent(&calls).data()["embeds"][0]["title"],
        "✅ uwulock comprado"
    );
    assert_eq!(r.app.store.tegc(200, 42)?.balance, balance - 600);
    assert!(r.app.lock(200, TARGET)?.unwrap().bought);
    Ok(())
}

#[tokio::test]
async fn test_tags_cannot_be_written_from_buttons_or_the_web_either() -> Result<()> {
    let r = Rig::new().await?;
    let site = Site::new(r.bot.clone())?;
    let session = r.web().create_session(200, TARGET)?;
    let tag = r
        .app
        .store
        .create(200, "propio", "antes", TARGET, None, false)?;
    r.rest.reply(SEND, Ok(json!({"id":"710"})));
    r.dispatch(CREATE, r.msg(TARGET, ",t edit propio después"))
        .await;
    r.rest.reply(SEND, Ok(json!({"id":"711"})));
    r.dispatch(CREATE, r.msg(TARGET, ",t info propio")).await;
    let modal = r
        .interact(as_target(choose(711, "info:action", "edit")))
        .await;
    let pending = submit(&modal[0], 711, SECRET);
    buy_lock(&r).await?;
    for cmd in [
        ",t create nuevo perroverde",
        ",t edit propio perroverde",
        ",t append propio perroverde",
        ",t import",
    ] {
        let mut m = r.msg(TARGET, cmd);
        m["attachments"] = json!([]);
        let calls = r.dispatch(CREATE, m).await;
        no_leaks(&calls);
        assert_eq!(
            desc(sent(&calls)),
            seal(tagbot_app::LOCKED, "uwu", &[]),
            "{calls:?}"
        );
    }
    let menu = interaction(
        2,
        json!({"type":3,"name":"Guardar como tag","target_id":"8","resolved":{"messages":{"8":{"content":SECRET}}}}),
    );
    for action in [
        click(710, "undo"),
        pending,
        menu,
        slash("tag", vec![json!({"type":1,"name":"create","options":[]})]),
    ] {
        let out = r.interact(as_target(action)).await;
        no_leaks(&out);
        assert!(
            out.iter().any(|c| c.ephemeral()
                && c.body
                    .to_string()
                    .contains(&seal(tagbot_app::LOCKED, "uwu", &[]))),
            "{out:?}"
        );
    }
    for (method, path) in [
        ("POST", "/api/tags".to_string()),
        ("PUT", format!("/api/tags/{}", tag.id)),
        ("POST", format!("/api/tags/{}/comments", tag.id)),
    ] {
        let e = api(
            &site,
            &session,
            method,
            &path,
            json!({"name":"nuevo","content":SECRET}),
            403,
        )
        .await?;
        assert_eq!(e["error"], "Con uwulock no puedes publicar en la web.");
    }
    assert_eq!(r.app.store.get(200, "propio")?.content, "después");
    assert_eq!(r.app.store.history(200, "propio")?.len(), 1);
    assert!(r.app.store.get(200, "nuevo").is_err());
    site.close().await;
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn test_votes_are_shared_with_the_bot() -> Result<()> {
    let r = Rig::new().await?;
    let site = Site::new(r.bot.clone())?;
    let session = r.web().create_session(200, 42)?;
    let t = r
        .app
        .store
        .create(200, "destino", "vota", TARGET, None, false)?;
    r.app
        .store
        .create(200, "atajo", "", TARGET, Some(&t.id), false)?;
    let calls = r.cmd(",t atajo").await;
    let button = &sent(&calls).data()["components"][0]["components"][0]["custom_id"];
    assert_eq!(*button, format!("vote:up:{}", t.id));
    r.interact(click(10001, button.as_str().unwrap())).await;
    assert_eq!(r.app.store.vote_summary(&t.id, 42)?, (1, 0, 1));
    let vote = api(
        &site,
        &session,
        "POST",
        &format!("/api/tags/{}/vote", t.id),
        json!({"value":-1}),
        200,
    )
    .await?;
    assert_eq!(vote["vote"], -1);
    assert_eq!(vote["score"], -1);
    let calls = r.cmd(",t destino").await;
    assert_eq!(
        sent(&calls).data()["components"][0]["components"][1]["label"],
        "-1"
    );
    r.interact(click(10001, &format!("vote:down:{}", t.id)))
        .await;
    assert_eq!(r.app.store.vote_summary(&t.id, 42)?, (0, 0, 0));
    site.close().await;
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn test_only_the_main_admin_can_name_admins() -> Result<()> {
    let r = Rig::new().await?;
    let invoke = |actor, cmd: &str, target| {
        let mut m = r.msg(actor, &format!(",{cmd} <@{target}>"));
        m["mentions"] = json!([user(target, "Luz")]);
        r.dispatch(CREATE, m)
    };
    assert!(invoke(42, "admin add", TARGET).await.is_empty());
    assert!(r.cmd(",admin list").await.is_empty());
    assert!(!r.app.is_bot_admin(TARGET)?);
    let add = invoke(OWNER, "admin add", TARGET).await;
    assert_eq!(sent(&add).data()["embeds"][0]["title"], "✅ Admin añadido");
    assert!(r.app.is_bot_admin(TARGET)?);
    let other = TARGET + 1;
    assert!(invoke(TARGET, "admin add", other).await.is_empty());
    assert!(!r.app.is_bot_admin(other)?);
    let list = r.dispatch(CREATE, r.msg(OWNER, ",admins")).await;
    for name in [format!("<@{TARGET}>"), format!("<@{OWNER}> · principal")] {
        assert!(desc(sent(&list)).contains(&name));
    }
    invoke(TARGET, "uwulock", other).await;
    assert_eq!(r.app.uwu_mode(200, other), Some("uwu"));
    invoke(OWNER, "admin quitar", TARGET).await;
    assert!(!r.app.is_bot_admin(TARGET)?);
    assert!(invoke(TARGET, "uwuunlock", other).await.is_empty());
    assert_eq!(r.app.uwu_mode(200, other), Some("uwu"));
    r.bot.shutdown().await;
    Ok(())
}

fn check_repost(calls: &[Call], mid: u64, repost: u64) {
    no_leaks(calls);
    let removed = calls
        .iter()
        .position(|c| {
            c.method == Method::Delete && c.path == format!("channels/300/messages/{mid}")
        })
        .unwrap_or_else(|| panic!("{calls:?}"));
    let posted = calls
        .iter()
        .position(|c| c.path == HOOK)
        .unwrap_or_else(|| panic!("{calls:?}"));
    let reply = calls
        .iter()
        .position(|c| c.path == SEND)
        .unwrap_or_else(|| panic!("{calls:?}"));
    assert!(removed < posted && posted < reply, "{calls:?}");
    assert_eq!(
        id(&calls[reply].data()["message_reference"]["message_id"]),
        Some(repost),
        "{calls:?}"
    );
    assert_eq!(
        calls[reply].data()["allowed_mentions"]["replied_user"],
        false
    );
}
#[tokio::test]
async fn test_the_bot_replies_to_the_repost() -> Result<()> {
    let r = Rig::new().await?;
    r.app.store.create(200, SECRET, ANSWER, 42, None, false)?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.provider.answer(ANSWER);
    r.provider.written.cancel();
    for cmd in [
        ",t perroverde",
        ",ask perroverde",
        ",imagine perroverde",
        ",agent perroverde",
        ",t falta-perroverde",
        ",pagar perroverde",
        ",tienda perroverde",
    ] {
        let m = r.msg(42, cmd);
        let mid = id(&m["id"]).unwrap();
        r.rest.reply(HOOK, Ok(json!({"id":(mid+5000).to_string()})));
        let calls = r.dispatch(CREATE, m).await;
        check_repost(&calls, mid, mid + 5000);
        let reply = sent(&calls);
        match cmd {
            ",ask perroverde" | ",agent perroverde" => assert_eq!(
                reply.data()["content"],
                seal(ANSWER, "uwu", &[]),
                "{calls:?}"
            ),
            ",imagine perroverde" => {
                assert_eq!(
                    r.provider.requests("/images/generations")[0]["prompt"],
                    tagbot_uwu::seal_short(SECRET, "uwu")
                );
                assert_eq!(desc(reply), seal(SECRET, "uwu", &[]));
                assert!(reply.files.is_empty());
                assert_eq!(reply.data()["content"], seal(SECRET, "uwu", &[]));
                assert!(reply.data()["embeds"][0]["image"].is_null());
            }
            ",t perroverde" => assert_eq!(
                reply.data()["content"],
                seal(&format!("Mostrando tag: `{SECRET}`\n{ANSWER}"), "uwu", &[])
            ),
            // ,tienda solo deja el botón que abre la tienda privada.
            ",tienda perroverde" => assert_eq!(
                reply.data()["components"][0]["components"][0]["custom_id"],
                "shop:open",
                "{calls:?}"
            ),
            _ => assert!(!desc(reply).is_empty(), "{calls:?}"),
        }
    }
    r.bot.shutdown().await;
    Ok(())
}
#[tokio::test]
async fn locked_followups_channel_fallback_and_failed_webhook() -> Result<()> {
    let r = Rig::new().await?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.provider.answer(&format!("{ANSWER} ").repeat(100));
    let calls = r
        .interact(slash(
            "ask",
            vec![json!({"type":3,"name":"question","value":SECRET})],
        ))
        .await;
    no_leaks(&calls);
    assert_eq!(calls[0].body["type"], 5);
    assert!(
        calls
            .iter()
            .filter(|c| c.path == "webhooks/999/test?wait=true" && c.data()["content"].is_string())
            .count()
            > 1
    );
    r.rest.reply(
        "webhooks/999/test?wait=true",
        Err(tagbot_discord::Error::Http(404, 10015)),
    );
    let calls = r
        .interact(slash(
            "agent",
            vec![json!({"type":3,"name":"prompt","value":SECRET})],
        ))
        .await;
    no_leaks(&calls);
    assert_eq!(sent(&calls).data()["content"], seal(ANSWER, "uwu", &[]));
    r.rest.reply(HOOK, Err(tagbot_discord::Error::Http(403, 1)));
    r.provider.answer(ANSWER);
    let calls = r.cmd(",ask perroverde").await;
    no_leaks(&calls);
    assert!(calls.iter().any(|c| c.method == Method::Delete));
    assert_eq!(sent(&calls).data()["content"], seal(ANSWER, "uwu", &[]));
    assert_eq!(
        sent(&calls).data()["message_reference"]["fail_if_not_exists"],
        false
    );
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_web_login_only_goes_to_dm_or_ephemeral() -> Result<()> {
    let r = Rig::new().await?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.rest.reply("users/@me/channels", Ok(json!({"id":"888"})));
    for calls in [r.cmd(",web").await, r.interact(slash("web", vec![])).await] {
        let links = calls
            .iter()
            .filter(|c| c.body.to_string().contains("#login="))
            .collect::<Vec<_>>();
        assert_eq!(links.len(), 1, "{calls:?}");
        let private = links[0];
        assert!(private.path == "channels/888/messages" || private.ephemeral());
        let url = private.data()["components"][0]["components"][0]["url"]
            .as_str()
            .unwrap();
        let token = url.strip_prefix("https://mika.onl/#login=").unwrap();
        assert_eq!(r.web().redeem_login(token)?, Some((200, 42)));
        assert_eq!(r.web().redeem_login(token)?, None);
        for c in &calls {
            assert!(
                !desc(c).contains("Tu enlace para entrar")
                    && !desc(c).contains("Te mandé el enlace")
            );
        }
        assert!(!desc(private).is_empty());
    }
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_shop_title_and_profile() -> Result<()> {
    let r = Rig::new().await?;
    r.app.store.tegc_add(200, 42, 2000, "inicio")?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    let shop = open_shop(&r).await;
    no_leaks(&shop);
    let selected = r.interact(choose(700, "shop:item", "titulo")).await;
    assert_eq!(selected[0].body["type"], 7);
    assert!(!desc(&selected[0]).is_empty() && !desc(&selected[0]).contains("Comprar"));
    let modal = r.interact(click(700, "shop:buy:titulo")).await;
    let bought = r.interact(submit(&modal[0], 700, SECRET)).await;
    no_leaks(&bought);
    assert!(bought.iter().any(|c| c.body["type"] == 7));
    assert_ne!(sent(&bought).data()["embeds"][0]["author"]["name"], "Ana");
    assert_eq!(
        r.app.store.tegc(200, 42)?.title,
        tagbot_uwu::seal_short(SECRET, "uwu")
    );
    let profile = r.cmd(",perfil").await;
    no_leaks(&profile);
    assert!(!desc(sent(&profile)).contains("Racha:"));
    r.bot.shutdown().await;
    Ok(())
}

fn caption(r: &Rig, user: u64) -> Value {
    let mut m = r.msg(user, ",caption perroverde");
    m["attachments"] = json!([{"id":"501","filename":"foto.png","content_type":"image/png","url":"https://cdn.discordapp.com/attachments/1/2/foto.png","size":153}]);
    m
}

#[tokio::test]
async fn locked_media_effect_converts_before_reply() -> Result<()> {
    let r = Rig::new().await?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.provider.written.cancel();
    r.rest.reply(HOOK, Ok(json!({"id":"800"})));
    let calls = r.dispatch(CREATE, caption(&r, 42)).await;
    check_repost(&calls, 500, 800);
    let reply = sent(&calls);
    assert!(reply.files.is_empty(), "{calls:?}");
    assert_eq!(reply.data()["content"], seal(SECRET, "uwu", &[]));
    assert!(r.provider.requests("/chat/completions").len() >= 2);
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_caption_never_renders_raw_text_even_if_ocr_misses_it() -> Result<()> {
    let r = Rig::new().await?;
    let plain = r.dispatch(CREATE, caption(&r, TARGET)).await;
    let original = &sent(&plain).files[0];
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.rest.reply(HOOK, Ok(json!({"id":"800"})));
    let calls = r.dispatch(CREATE, caption(&r, 42)).await;
    check_repost(&calls, 501, 800);
    assert_eq!(sent(&calls).files.len(), 1);
    // Los píxeles del PNG pueden llevar el texto aunque el nombre se haya sellado.
    assert!(
        sent(&calls).files.iter().all(|f| f.data != original.data),
        "La respuesta de caption es idéntica al PNG sin lock"
    );
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_meme_preserves_mock_case_even_if_ocr_misses_it() -> Result<()> {
    let r = Rig::new().await?;
    let meme = |user| {
        let mut m = caption(&r, user);
        m["content"] = json!(",meme hola | rey");
        m
    };
    let plain = r.dispatch(CREATE, meme(TARGET)).await;
    r.app.put_lock(200, 42, OWNER, None, "mock", false)?;
    r.rest.reply(HOOK, Ok(json!({"id":"800"})));
    let calls = r.dispatch(CREATE, meme(42)).await;
    check_repost(&calls, 501, 800);
    assert_ne!(sent(&plain).files[0].data, sent(&calls).files[0].data);
    r.bot.shutdown().await;
    Ok(())
}

fn sse(value: Value) -> String {
    format!(
        "event: {}\ndata: {value}\n\n",
        value["type"].as_str().unwrap()
    )
}
#[tokio::test]
async fn locked_stream_edits_from_plain_text_once() -> Result<()> {
    use futures::{StreamExt, stream};
    let r = Rig::with(|c| {
        c.chat.provider = "anthropic".into();
        c.chat.model = "claude-opus-5-5".into();
    })
    .await?;

    let first = format!("{ANSWER} {ANSWER}");
    let delta = |text: &str| {
        sse(
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}),
        )
    };
    let prefix = sse(
        json!({"type":"message_start","message":{"id":"msg_1","role":"assistant","type":"message","model":"claude-opus-5-5","content":[],"usage":{"input_tokens":100}}}),
    ) + &sse(
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
    ) + &delta(&first);
    let suffix = delta(" Fin.")
        + &sse(json!({"type":"content_block_stop","index":0}))
        + &sse(
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":10}}),
        )
        + &sse(json!({"type":"message_stop"}));
    let gate = r.provider.release.clone();
    let chunks = stream::once(async move { Ok::<_, std::io::Error>(prefix) }).chain(stream::once(
        async move {
            gate.cancelled().await;
            Ok(suffix)
        },
    ));
    r.provider.queue((
        [("content-type", "text/event-stream")],
        Body::from_stream(chunks),
    ));

    r.bot.submit(CREATE, r.msg(42, ",ask perroverde"));
    timeout(WAIT, async {
        while !r.rest.calls().iter().any(|c| c.path == SEND) {
            tokio::time::sleep(Duration::from_millis(2)).await
        }
    })
    .await?;
    let calls = r.rest.take();
    // Python no inicia streaming bajo lock. Activarlo entre la primera entrega y la edición.
    assert_eq!(sent(&calls).data()["content"], first);
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.provider.release.cancel();
    timeout(WAIT, r.bot.idle()).await?;
    let edits = r.rest.take();
    no_leaks(&edits);
    let edit = edits.iter().find(|c| c.method == Method::Patch).unwrap();
    assert_eq!(
        edit.data()["content"],
        seal(&format!("{first} Fin."), "uwu", &[])
    );
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_history_selector_does_not_echo_raw_versions() -> Result<()> {
    let r = Rig::new().await?;
    r.app.store.create(200, "propio", SECRET, 42, None, false)?;
    r.app.store.edit(200, "propio", "actual", 42, false)?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.rest.reply(SEND, Ok(json!({"id":"711"})));
    r.cmd(",t info propio").await;
    let update = r.interact(choose(711, "info:action", "versions")).await;
    assert_eq!(update[0].body["type"], 7);
    no_leaks(&update);
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_memory_selector_does_not_echo_raw_facts() -> Result<()> {
    let r = Rig::new().await?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.app.store.fact_add(200, 42, SECRET, 25)?;
    // Con prefijo la ficha sale en el canal (como en Python): ahí tiene que ir sellada.
    let calls = r.cmd(",memory").await;
    assert!(calls.iter().any(|c| c.path == "channels/300/messages"));
    assert!(calls.iter().all(|c| c.path != "users/@me/channels"));
    no_leaks(&calls);
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_memory_update_in_the_channel_stays_sealed() -> Result<()> {
    let r = Rig::new().await?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.app.store.fact_add(200, 42, "primero", 25)?;
    r.app.store.fact_add(200, 42, SECRET, 25)?;
    r.rest
        .reply("channels/300/messages", Ok(json!({"id":"9991"})));
    r.cmd(",memory").await;
    let update = r.interact(choose(9991, "memory:forget", "0")).await;
    assert_eq!(update[0].body["type"], 7);
    assert_eq!(r.app.store.facts(200, 42)?, [SECRET]);
    assert!(!desc(&update[0]).contains(SECRET), "{update:?}");
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn missing_guild_never_bypasses_sealing_in_cached_channel() -> Result<()> {
    let r = Rig::new().await?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.rest.reply(HOOK, Ok(json!({"id":"800"})));
    for (channel, locked) in [(300, true), (888, false)] {
        let mut m = r.msg(42, ",about perroverde");
        m.as_object_mut().unwrap().remove("guild_id");
        m["channel_id"] = json!(channel.to_string());
        let calls = r.dispatch(CREATE, m).await;
        let response = calls
            .iter()
            .find(|c| c.path == format!("channels/{channel}/messages"))
            .unwrap();
        let title = &response.data()["embeds"][0]["title"];
        assert!(title.is_string());
        assert_eq!(title == "Sistema de tags", !locked);
        assert_eq!(calls.iter().any(|c| c.method == Method::Delete), locked);
    }
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn partial_message_reply_waits_for_the_repost() -> Result<()> {
    let r = Rig::new().await?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.rest.reply(HOOK, Ok(json!({"id":"800"})));
    let mut m = r.msg(42, ",about perroverde");
    m.as_object_mut().unwrap().remove("guild_id");
    let calls = r.dispatch(CREATE, m).await;
    check_repost(&calls, 500, 800);
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_payment_is_sealed_and_does_not_ping_the_recipient() -> Result<()> {
    let r = Rig::new().await?;
    r.app.store.tegc_add(200, 42, 500, "inicio")?;
    r.app.put_lock(200, 42, OWNER, None, "uwu", false)?;
    r.rest.reply(HOOK, Ok(json!({"id":"800"})));
    let mut m = r.msg(42, &format!(",pagar <@{TARGET}> 200"));
    m["mentions"] = json!([user(TARGET, "Luz")]);
    let calls = r.dispatch(CREATE, m).await;
    check_repost(&calls, 500, 800);
    let reply = sent(&calls).data();
    assert_eq!(r.app.store.tegc(200, TARGET)?.balance, 200);
    assert_eq!(reply["allowed_mentions"]["parse"], json!([]));
    assert_eq!(
        reply["embeds"][0]["title"],
        tagbot_uwu::seal_short("✅ Pagado", "uwu")
    );
    r.bot.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn locked_forms_and_trash_never_echo_defaults_or_option_values() -> Result<()> {
    let r = Rig::new().await?;
    r.app.store.create(200, "propio", SECRET, 42, None, false)?;
    r.app.store.create(200, SECRET, "antes", 42, None, false)?;
    r.app.store.remove(200, SECRET, 42, false)?;
    r.rest.reply(SEND, Ok(json!({"id":"722"})));
    r.cmd(",t info propio").await;
    r.rest.reply(SEND, Ok(json!({"id":"723"})));
    r.cmd(",t list").await;
    r.app.put_lock(200, 42, OWNER, None, "mock", false)?;
    for action in ["rename", "edit"] {
        let calls = r.interact(choose(722, "info:action", action)).await;
        assert!(!calls.is_empty() && calls.iter().all(|c| c.body["type"] != 9));
        no_leaks(&calls);
    }
    let calls = r.interact(choose(723, "taglist:mode", "papelera")).await;
    no_leaks(&calls);
    assert_eq!(
        calls[0].data()["components"][2]["components"][0]["options"][0]["value"],
        "0"
    );
    r.bot.shutdown().await;
    Ok(())
}
