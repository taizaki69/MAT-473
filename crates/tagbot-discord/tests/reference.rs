//! Contratos de tagbot/bot.py, messages.py y tests/test_bot.py con discord.py 2.7.1.
use tagbot_discord::{messages::*, testkit::*, *};

#[test]
fn string_view_golden() {
    let rows: Vec<(String, Option<String>, Option<String>)> =
        serde_json::from_str(include_str!("golden/words.json")).unwrap();
    assert_eq!(rows.len(), 935);
    for (input, word, rest) in rows {
        let mut tail = input.as_str();
        let result = quoted_word(&mut tail);
        if rest.is_none() {
            assert!(result.is_err(), "{input:?}");
            continue;
        }
        assert_eq!(result.unwrap(), word, "{input:?}");
        assert_eq!(
            tail.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')),
            rest.unwrap(),
            "{input:?}"
        );
    }
}
#[test]
fn messages_golden() {
    let rows: Vec<(String, String, String, Value)> =
        serde_json::from_str(include_str!("golden/messages.json")).unwrap();
    for (s, literal, example, embed) in rows {
        assert_eq!(code(&s), literal);
        assert_eq!(usage(",", &s), example);
        assert_eq!(failure("mal", Some(&s)), embed, "{s:?}");
    }
}
async fn echo(ctx: Context) -> Result {
    ctx.reply(Out::new(
        json!({"content":ctx.invoked_with,"args":ctx.args}),
    ))
    .await?;
    Ok(())
}
fn all() -> Result<(Bot, Recorder)> {
    let mut b = Builder::default();
    for spec in COMMANDS.iter() {
        let mut cmd = Command::port(&spec.name, echo)?;
        if spec.dynamic {
            cmd = cmd.dynamic_cooldown(|_| Some((1, 1.0)))
        }
        b.command(cmd)
    }
    b.test()
}
#[test]
fn test_slash_show_and_import_attachment_registered() -> Result {
    let (bot, _) = all()?;
    assert_eq!(bot.get_command("t").unwrap().meta.name, "tag");
    let options = bot.slash_json()[0]["options"].as_array().unwrap();
    let opt = |key: &str| options.iter().find(|o| o["name"] == key).unwrap();
    assert_eq!(opt("import")["options"][0]["type"], 11);
    assert_eq!(opt("show")["options"][1]["name"], "arguments");
    assert_eq!(opt("show")["options"][0]["autocomplete"], true);
    Ok(())
}
#[tokio::test]
async fn test_slash_commands_register_with_valid_parameters() -> Result {
    let (bot, r) = all()?;
    assert_eq!(bot.commands().count(), 65);
    assert_eq!(bot.slash_json(), SLASH.as_slice());
    // 13 con /tienda, la tienda privada.
    assert_eq!(bot.slash_json().len(), 13);
    assert_eq!(bot.slash_json()[0]["options"].as_array().unwrap().len(), 12);
    bot.sync(999, Some(200)).await?;
    let v = r.take();
    assert_eq!(v[0].path, "applications/999/guilds/200/commands");
    assert_eq!(v[0].body, json!(*SLASH));
    Ok(())
}
#[tokio::test]
async fn test_prefix_import_parses_attachment_and_replace_flag() -> Result {
    let (bot, r) = all()?;
    let mut g = guild(200);
    g["owner_id"] = json!("42");
    bot.dispatch("GUILD_CREATE", g).await;
    let mut m = message(",tags import true");
    m["attachments"] = json!([{"id":"100","filename":"tags.json"}]);
    bot.dispatch("MESSAGE_CREATE", m).await;
    let v = r.take();
    assert_eq!(
        v[0].data()["args"],
        json!({"file":{"id":"100","filename":"tags.json"},"replace":true})
    );
    bot.dispatch("MESSAGE_CREATE", message(",t import")).await;
    assert_eq!(
        r.take()[0].data()["embeds"][0]["description"],
        "Adjunta el archivo JSON exportado de NotSoBot al comando ,tag import."
    );
    Ok(())
}
#[tokio::test]
async fn test_import_denied_without_manage_guild_before_reading_file() -> Result {
    let (bot, r) = all()?;
    bot.dispatch("GUILD_CREATE", guild(200)).await;
    bot.dispatch("MESSAGE_CREATE", message(",tag import")).await;
    assert_eq!(
        r.take()[0].data()["embeds"][0]["description"],
        "Necesitas el permiso «Gestionar servidor»."
    );
    Ok(())
}
#[tokio::test]
async fn test_prefix_quoted_names_are_parsed_without_literal_quotes() -> Result {
    let (bot, r) = all()?;
    for cmd in ["remove", "raw", "info"] {
        bot.dispatch("MESSAGE_CREATE", message(&format!(",t {cmd} \"mi tag\"")))
            .await;
        assert_eq!(r.take()[0].data()["args"]["name"], "mi tag");
    }
    bot.dispatch("MESSAGE_CREATE", message(",t «delete»  a  b  "))
        .await;
    assert_eq!(
        r.take()[0].data()["args"],
        json!({"name":"delete","arguments":"a  b"})
    );
    Ok(())
}
#[tokio::test]
async fn test_errors_outside_show_have_no_tag_and_missing_arguments_show_usage() -> Result {
    let (bot, r) = all()?;
    bot.dispatch("MESSAGE_CREATE", message(",t add")).await;
    let calls = r.take();
    let e = &calls[0].data()["embeds"][0];
    assert_eq!(e["title"], "⚠️ No se pudo completar el comando");
    assert_eq!(
        e["description"],
        "Faltan argumentos o tienen un formato inválido.\nUso: `,tag create nombre texto`\nMás ayuda: ,help tags"
    );
    Ok(())
}
#[tokio::test]
async fn test_wrong_usage_points_to_the_help_of_that_command() -> Result {
    let (bot, r) = all()?;
    bot.dispatch("MESSAGE_CREATE", message(",pay \"sin cerrar"))
        .await;
    assert!(
        r.take()[0].data()["embeds"][0]["description"]
            .as_str()
            .unwrap()
            .contains("Más ayuda: ,help puntos")
    );
    Ok(())
}
#[tokio::test]
async fn test_replies_reference_the_command_message_but_slash_does_not() -> Result {
    let (bot, r) = all()?;
    bot.remember_repost(100, 321);
    bot.dispatch("MESSAGE_CREATE", message(",ping")).await;
    let calls = r.take();
    let d = calls[0].data();
    assert_eq!(
        d["message_reference"],
        json!({"message_id":"321","channel_id":"300","guild_id":"200","fail_if_not_exists":false})
    );
    assert_eq!(d["allowed_mentions"]["parse"], json!([]));
    bot.dispatch("INTERACTION_CREATE", slash("about", vec![]))
        .await;
    let v = r.take();
    assert_eq!(v.len(), 1);
    assert!(v[0].data().get("message_reference").is_none());
    assert_eq!(v[0].body["type"], 4);
    Ok(())
}
#[test]
fn test_default_prefix_is_comma_and_bot_does_not_use_markdown_bold() -> Result {
    let (bot, _) = all()?;
    assert_eq!(bot.prefix(), ",");
    for e in [
        success("Hecho", "texto"),
        failure("mal", Some("tag")),
        notice("hola"),
    ] {
        assert!(!e.to_string().contains("**"))
    }
    Ok(())
}
#[tokio::test]
async fn test_slash_error_names_the_tag_and_unknown_tag_uses_typed_name() -> Result {
    let mut b = Builder::default();
    b.command(Command::port("tag show", |ctx| async move {
        ctx.remember_tag(ctx.args["name"].as_str().ok_or(Error::Input)?);
        Err(TagError::new("No existe.").into())
    })?);
    let (bot, r) = b.test()?;
    bot.dispatch("INTERACTION_CREATE",slash("tag",vec![json!({"name":"show","type":1,"options":[{"name":"name","value":"fantasma","type":3}]})])).await;
    let v = r.take();
    assert!(v[0].ephemeral());
    assert_eq!(
        v[0].data()["embeds"][0]["title"],
        "⚠️ No se pudo mostrar «fantasma»"
    );
    Ok(())
}
#[tokio::test]
async fn test_error_while_showing_a_tag_names_the_tag() -> Result {
    let mut b = Builder::default();
    b.command(Command::port("tag", |ctx| async move {
        ctx.remember_tag("Mi imagen");
        Err(TagError::new("El archivo ya no está accesible.").into())
    })?);
    let (bot, r) = b.test()?;
    bot.dispatch("MESSAGE_CREATE", message(",t \"mi IMAGEN\""))
        .await;
    assert_eq!(
        r.take()[0].data()["embeds"][0],
        failure("El archivo ya no está accesible.", Some("Mi imagen"))
    );
    Ok(())
}
#[tokio::test]
async fn test_prefix_create_keeps_text_and_attachment() -> Result {
    let (bot, r) = all()?;
    let mut m = message(",t add hola   \"esto es texto\" ");
    m["attachments"] = json!([{"id":"7"}]);
    bot.dispatch("MESSAGE_CREATE", m).await;
    assert_eq!(
        r.take()[0].data()["args"],
        json!({"name":"hola","attachment":{"id":"7"},"content":"\"esto es texto\""})
    );
    Ok(())
}
#[tokio::test]
async fn optional_member_backtracks_and_slash_resolves() -> Result {
    let (bot, r) = all()?;
    let m = member(user(456789123456789123, "Rosa"));
    r.members(200, vec![m.clone()]);
    bot.dispatch("GUILD_CREATE", guild(200)).await;
    bot.dispatch("MESSAGE_CREATE", message(",tag list Rosa"))
        .await;
    assert_eq!(r.take()[0].data()["args"], json!({"page":null,"user":m}));
    let mut i = slash(
        "tag",
        vec![json!({"name":"list","type":1,"options":[{"name":"user","type":6,"value":"7"}]})],
    );
    i["data"]["resolved"] = json!({"members":{"7":{"nick":"Anita"}},"users":{"7":user(7,"Ana")}});
    bot.dispatch("INTERACTION_CREATE", i).await;
    assert_eq!(
        r.take()[0].data()["args"]["user"]["user"]["username"],
        "Ana"
    );
    Ok(())
}

#[tokio::test]
async fn converted_arguments_golden() -> Result {
    let rows: Vec<(String, String, Value)> =
        serde_json::from_str(include_str!("golden/args.json")).unwrap();
    assert_eq!(rows.len(), 732);
    let (bot, r) = all()?;
    let mut g = guild(200);
    g["owner_id"] = json!("42");
    bot.submit("GUILD_CREATE", g);
    for (name, text, expected) in rows {
        let mut m = message(&format!(",{name} {text}"));
        bot.get_command(&name).unwrap().buckets.reset(42);
        m["attachments"] = json!([{"id":"1"}]);
        bot.dispatch("MESSAGE_CREATE", m).await;
        let calls = r.take();
        assert_eq!(calls.len(), 1, "{name} {text:?}");
        assert_eq!(
            calls[0].data()["args"],
            expected,
            "{name} {text:?} {:?}",
            calls[0].data()
        );
    }
    Ok(())
}
