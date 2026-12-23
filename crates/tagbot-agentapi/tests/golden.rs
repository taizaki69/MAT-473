//! tagbot/agent.py, tagbot/agent_openai.py y tagbot/__main__.py frente al original.
use serde_json::{Value, json};
use tagbot_agentapi::*;
use tagbot_core::config::Env;

#[test]
fn python_golden_cases() {
    let cases: Vec<(String, Vec<Value>, Value)> =
        serde_json::from_str(include_str!("golden/agentapi.json")).unwrap();
    assert_eq!(cases.len(), 1477);
    for (i, (func, args, expected)) in cases.into_iter().enumerate() {
        let s = |i: usize| args[i].as_str().unwrap();
        let settings = || serde_json::from_value::<AgentSettings>(args[0].clone()).unwrap();
        let actual = match func.as_str() {
            "settings" => {
                let cfg = settings();
                let def = agent_definition(&cfg);
                let env = environment_config(&cfg);
                let template = template_config(&cfg);
                json!([
                    system_prompt(&cfg),
                    def,
                    env,
                    template,
                    fingerprint(&def),
                    fingerprint(&env),
                    fingerprint(&template)
                ])
            }
            "env" => {
                let env = Env::from_pairs(
                    args[0]
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| (k, v.as_str().unwrap())),
                );
                match agent_settings(&env, "Ñ", "Mi casa") {
                    Ok(cfg) => json!(cfg),
                    Err(e) => json!(e.to_string()),
                }
            }
            "fingerprint" => json!(fingerprint(&args[0])),
            "one_line" => json!(one_line(s(0), args[1].as_u64().unwrap() as usize)),
            "clean_filename" => json!(clean_filename(s(0))),
            "dollars" => json!(dollars(&args[0])),
            "describe_step" => json!(describe_step(s(0), &args[1])),
            "clean_text" => json!(clean_text(s(0))),
            "to_input" => to_input(args[0].as_array().unwrap()),
            "read_items" => {
                let mut result = AgentResult::default();
                read_items(args[0].as_array().unwrap(), s(1), &mut result);
                json!([result.text, result.tools])
            }
            "explain" => json!(explain(args[0].as_u64().map(|v| v as u16), s(1)).message),
            "error_for" => json!(
                OpenAIAgentClient::error_for(args[0].as_u64().unwrap() as u16, &args[1], "/x")
                    .message
            ),
            "cost" => json!(
                price_turns(
                    &settings(),
                    &args[1],
                    args[2].as_array().unwrap(),
                    args[3].as_u64().unwrap()
                )
                .unwrap()
            ),
            _ => panic!("{func}"),
        };
        assert_eq!(actual, expected, "caso {} {func} {args:?}", i + 1);
    }
}

#[test]
fn test_defaults_come_from_the_dataclasses() {
    let config = agent_settings(&Env::new(), "MAT-473", "Kert House").unwrap();
    assert_eq!(json!(config), json!(AgentSettings::default()));
    assert!(!config.ready());
}
#[test]
fn test_values_are_read_and_cleaned() {
    let env = Env::from_pairs([
        ("OPENAI_API_KEY", " sk-x "),
        ("AGENT_PROVIDER", " OPENAI "),
        ("AGENT_ALLOWED_DOMAINS", " Pypi.org ; a.es,b.pe "),
    ]);
    let settings = agent_settings(&env, "MAT-473", "Kert House").unwrap();
    assert_eq!(settings.key(), "sk-x");
    assert_eq!(settings.allowed_domains, ["pypi.org", "a.es", "b.pe"]);
}
#[test]
fn test_bad_values_explain_which_variable_is_wrong() {
    for name in [
        "AGENT_PROVIDER",
        "AGENT_EFFORT",
        "AGENT_NETWORK",
        "AGENT_DAILY_LIMIT",
        "AGENT_DAILY_BUDGET",
        "AGENT_SESSION_BUDGET",
        "AGENT_IDLE_HOURS",
        "AGENT_TIMEOUT",
    ] {
        let env = Env::from_pairs([(name, "bad")]);
        assert!(
            agent_settings(&env, "a", "b")
                .err()
                .unwrap()
                .0
                .contains(name)
        );
    }
}
#[test]
fn test_settings_come_from_the_environment() {
    let mut env = Env::from_pairs([
        ("ANTHROPIC_API_KEY", "sk-ant"),
        ("AGENT_EFFORT", "High"),
        ("AGENT_DAILY_LIMIT", "5"),
        ("AGENT_SESSION_BUDGET", "1,50"),
        ("AGENT_NETWORK", "limited"),
    ]);
    let a = agent_settings(&env, "a", "b").unwrap();
    assert!(a.ready() && a.api_key == "sk-ant" && a.effort == "high");
    assert!(a.daily_limit == 1 && a.session_budget == 1.5 && a.network == "limited");
    assert!(a.model == "claude-opus-5-6" && a.bot_name == "a");
    assert!(
        !agent_settings(env.set("AGENT", "off"), "a", "b")
            .unwrap()
            .ready()
    );
    assert!(agent_settings(env.set("AGENT_SESSION_BUDGET", "0"), "a", "b").is_err());
}
#[test]
fn test_settings_switch_the_agent_to_openai() {
    let mut env = Env::from_pairs([("AGENT_PROVIDER", "openai"), ("ANTHROPIC_API_KEY", "k")]);
    assert!(!agent_settings(&env, "a", "b").unwrap().ready());
    env.set("OPENAI_API_KEY", "sk")
        .set("AGENT_ALLOWED_DOMAINS", "pypi.org, github.com");
    let s = agent_settings(&env, "a", "b").unwrap();
    assert!(s.ready() && s.key_name() == "OPENAI_API_KEY" && s.model == "gpt-6.1-sol");
    assert_eq!(s.allowed_domains, ["pypi.org", "github.com"]);
}
#[test]
fn test_agent_definition_is_short_answer_opus_with_every_tool() {
    let mut s = AgentSettings::default();
    let d = agent_definition(&s);
    assert_eq!(
        d["model"],
        json!({"id":"claude-opus-5-6","effort":"medium"})
    );
    for name in ["Claude, by Anthropic", "MAT-473", "/mnt/session/outputs/"] {
        assert!(d["system"].as_str().unwrap().contains(name))
    }
    assert_eq!(
        d["tools"][0],
        json!({"type":"agent_toolset_20260401","default_config":{"enabled":true,"permission_policy":{"type":"auto"}}})
    );
    assert_eq!(
        environment_config(&s)["networking"],
        json!({"type":"unrestricted"})
    );
    s.network = "limited".into();
    assert_eq!(
        environment_config(&s)["networking"],
        json!({"type":"limited","allow_package_managers":true})
    );
    assert_eq!(dollars(&json!({"amount":"250"})), 2.5);
    assert_eq!(dollars(&Value::Null), 0.);
}
#[test]
fn test_steps_are_described_in_one_line() {
    assert_eq!(
        describe_step("bash", &json!({"command":"python -c 'print(1)'\nls"})),
        "💻 `python -c 'print(1)' ls`"
    );
    assert_eq!(
        describe_step("web_search", &json!({"query":"precio btc"})),
        "🔎 Buscando «precio btc»"
    );
    assert_eq!(
        describe_step("web_fetch", &json!({"url":"https://x.com/a"})),
        "🌐 Leyendo https://x.com/a"
    );
    assert!(
        describe_step("write", &json!({"file_path":"/mnt/session/outputs/a.png"}))
            .starts_with("✍️ Escribiendo")
    );
    assert!(describe_step("message", &json!({"text":"Voy a mirar ".repeat(20)})).ends_with('…'));
    assert_eq!(describe_step("algo_raro", &Value::Null), "🛠️ algo_raro");
    assert!(describe_step("bash", &json!({"command":"echo `x`"})).contains('´'));
}
#[test]
fn test_template_input_links_and_items() {
    let mut cfg = AgentSettings::default();
    assert_eq!(
        template_config(&cfg)["network"],
        json!({"access":"enabled"})
    );
    assert!(
        template_config(&cfg)["packages"]["python"]
            .as_array()
            .unwrap()
            .contains(&json!("matplotlib"))
    );
    cfg.network = "limited".into();
    assert_eq!(
        template_config(&cfg)["network"],
        json!({"access":"disabled"})
    );
    cfg.allowed_domains = vec!["pypi.org".into()];
    assert_eq!(
        template_config(&cfg)["network"],
        json!({"access":"restricted","allowed_domains":["pypi.org"]})
    );
    let input = to_input(&[
        json!({"type":"text","text":"Ana: hola"}),
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"QQ=="}}),
    ]);
    assert_eq!(
        input[0]["content"],
        json!([{"type":"input_text","text":"Ana: hola"},{"type":"input_image","image_url":"data:image/png;base64,QQ=="}])
    );
    assert_eq!(
        clean_text(
            "Listo: [chart.png](/workspace/outputs/chart.png), según [CMC](https://coinmarketcap.com/x)."
        ),
        "Listo: `chart.png`, según [CMC](<https://coinmarketcap.com/x>)."
    );
    let mut result = AgentResult::default();
    let answer = |turn: &str, text: &str, phase: &str| json!({"type":"message","role":"assistant","turn_id":turn,"phase":phase,"content":[{"type":"output_text","text":text}]});
    read_items(
        &[
            answer("t1", "Voy a mirar.", "commentary"),
            json!({"type":"web_search_call","turn_id":"t1"}),
            json!({"type":"command_execution","turn_id":"t1"}),
            json!({"type":"reasoning","turn_id":"t1"}),
            answer("t1", "BTC: **$65k**.", "final_answer"),
            answer("t0", "De otro turno.", "final_answer"),
        ],
        "t1",
        &mut result,
    );
    assert_eq!(result.text, "BTC: **$65k**.");
    assert_eq!(json!(result.tools), json!({"web_search":1,"shell":1}));
}
#[test]
fn test_polls_often_at_first_and_then_every_second() {
    assert_eq!(poll_delay(0.), 0.5);
    assert_eq!(poll_delay(9.9), 0.5);
    assert_eq!(poll_delay(10.), 1.);
}
