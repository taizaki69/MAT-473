//! tagbot/storage.py e importer.py: reproducir el guion de Python y comprobar cada tabla.
use rusqlite::{ToSql, types::Value as Sql};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tagbot_core::{Store, StoreResult, TagError, import_tags};
use tempfile::tempdir;

fn run(store: &Store, op: &str, mut args: Value, tmp: &Path) -> StoreResult<Value> {
    for arg in args.as_array_mut().unwrap() {
        if let Some(name) = arg.as_str().and_then(|s| s.strip_prefix("$id:")) {
            *arg = json!(store.get(1, name)?.id);
        }
    }
    let s = |n: usize| args[n].as_str().unwrap();
    let u = |n: usize| args[n].as_u64().unwrap();
    let i = |n: usize| args[n].as_i64().unwrap();
    let b = |n: usize| args[n].as_bool().unwrap();
    let f = |n: usize| args[n].as_f64().unwrap();
    Ok(match op {
        "clock" => {
            let stamp = s(0).parse().unwrap();
            store.set_clock(move || stamp);
            Value::Null
        }
        "backup" => json!(
            store
                .backup(tmp, i(0))?
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        ),
        "export" => json!(String::from_utf8(store.export(u(0))?).unwrap()),
        "import" => {
            let report = import_tags(store, s(0).as_bytes(), u(1), u(2), b(3))?;
            let mut result = json!(report);
            result["summary"] = json!(report.summary());
            result
        }
        "transaction" => {
            store.transaction(|tx| {
                tx.tegc_add(1, 10, 3, "transacción")?;
                tx.transaction(|nested| nested.tegc_spend(1, 10, 1, "pago"))?;
                if b(0) {
                    return Err(TagError::new("cancelado").into());
                }
                Ok(())
            })?;
            Value::Null
        }
        "tegc_set" => {
            let data = args[2].as_object().unwrap();
            let values: Vec<Sql> = data
                .values()
                .map(|v| {
                    if let Some(n) = v.as_i64() {
                        Sql::Integer(n)
                    } else if let Some(f) = v.as_f64() {
                        Sql::Real(f)
                    } else {
                        Sql::Text(v.as_str().unwrap().into())
                    }
                })
                .collect();
            let pairs: Vec<_> = data
                .keys()
                .zip(&values)
                .map(|(k, v)| (k.as_str(), v as &dyn ToSql))
                .collect();
            store.tegc_set(u(0), u(1), &pairs)?;
            Value::Null
        }
        "used" => {
            let tags = args
                .as_array()
                .unwrap()
                .iter()
                .map(|a| store.get(1, a.as_str().unwrap()))
                .collect::<StoreResult<Vec<_>>>()?;
            store.used(&tags.iter().collect::<Vec<_>>())?;
            Value::Null
        }
        "agent_message" => json!(store.agent_message(u(0))?),
        "agent_message_add" => json!(store.agent_message_add(u(0), u(1), u(2), i(3))?),
        "agent_record" => json!(store.agent_record(u(0), u(1), i(2), f(3))?),
        "agent_session" => json!(store.agent_session(u(0), u(1))?),
        "agent_session_clear" => json!(store.agent_session_clear(u(0), u(1))?),
        "agent_session_set" => json!(store.agent_session_set(u(0), u(1), s(2))?),
        "agent_session_touch" => json!(store.agent_session_touch(u(0), u(1), f(2))?),
        "agent_today" => json!(store.agent_today(u(0), u(1))?),
        "ai_ban" => json!(store.ai_ban(u(0), u(1), s(2))?),
        "ai_banned" => json!(store.ai_banned(u(0))?),
        "ai_bans" => json!(store.ai_bans()?),
        "ai_unban" => json!(store.ai_unban(u(0))?),
        "alias_count" => json!(store.alias_count(s(0))?),
        "all" => json!(store.all(u(0))?),
        "append" => json!(store.append(u(0), s(1), s(2), u(3), b(4))?),
        "bot_admin" => json!(store.bot_admin(u(0))?),
        "bot_admin_add" => json!(store.bot_admin_add(u(0), u(1))?),
        "bot_admin_remove" => json!(store.bot_admin_remove(u(0))?),
        "bot_admins" => json!(store.bot_admins()?),
        "chain" => json!(store.chain(&store.get(1, s(0))?)?),
        "chat_cost_today" => json!(store.chat_cost_today(u(0))?),
        "chat_message" => json!(store.chat_message(u(0))?),
        "chat_message_add" => json!(store.chat_message_add(u(0), s(1), i(2))?),
        "chat_record" => json!(store.chat_record(u(0), u(1), i(2), i(3), f(4), i(5))?),
        "chat_summary" => json!(store.chat_summary(u(0), i(1))?),
        "chat_today" => json!(store.chat_today(u(0), u(1))?),
        "close" => json!(store.close()?),
        "copy" => json!(store.copy(u(0), s(1), s(2), u(3))?),
        "create" => json!(store.create(u(0), s(1), s(2), u(3), args[4].as_str(), b(5))?),
        "edit" => json!(store.edit(u(0), s(1), s(2), u(3), b(4))?),
        "exchanges_clear" => json!(store.exchanges_clear(u(0), u(1))?),
        "fact_add" => json!(store.fact_add(u(0), u(1), s(2), i(3))?),
        "fact_remove" => json!(store.fact_remove(u(0), u(1), s(2))?),
        "facts" => json!(store.facts(u(0), u(1))?),
        "find" => json!(store.find(u(0), s(1), i(2))?),
        "get" => json!(store.get(u(0), s(1))?),
        "get_id" => json!(store.get_id(u(0), s(1))?),
        "guard" => json!(store.guard(u(0), u(1))?),
        "guess_candidates" => json!(store.guess_candidates(u(0))?),
        "guess_record" => json!(store.guess_record(u(0), u(1), b(2))?),
        "guess_stats" => json!(store.guess_stats(u(0), u(1))?),
        "guess_top" => json!(store.guess_top(u(0), i(1))?),
        "history" => json!(store.history(u(0), s(1))?),
        "image_record" => json!(store.image_record(u(0), u(1), i(2), i(3), f(4))?),
        "image_today" => json!(store.image_today(u(0), u(1))?),
        "listing" => json!(store.listing(u(0), s(1), args[2].as_i64(), args[3].as_u64(), b(4))?),
        "memory_add" => json!(store.memory_add(u(0), u(1), s(2), s(3), i(4))?),
        "memory_clear" => json!(store.memory_clear(u(0), u(1))?),
        "memory_recent" => json!(store.memory_recent(u(0), u(1), i(2))?),
        "recent" => json!(store.recent(u(0), i(1))?),
        "remove" => json!(store.remove(u(0), s(1), u(2), b(3))?),
        "rename" => json!(store.rename(u(0), s(1), s(2), u(3), b(4))?),
        "require_edit" => json!(store.require_edit(&store.get(1, s(0))?, u(1), b(2))?),
        "resolve" => json!(store.resolve(&store.get(1, s(0))?)?),
        "restore" => json!(store.restore(u(0), s(1), i(2), u(3), b(4))?),
        "search_tags" => json!(store.search_tags(u(0), s(1), b(2), i(3))?),
        "set_locked" => json!(store.set_locked(u(0), s(1), b(2))?),
        "set_nsfw" => json!(store.set_nsfw(u(0), s(1), b(2), u(3), b(4))?),
        "set_setting" => json!(store.set_setting(u(0), s(1), s(2))?),
        "set_state" => json!(store.set_state(s(0), s(1))?),
        "setting" => json!(store.setting(u(0), s(1), s(2))?),
        "shuffle_names" => json!(store.shuffle_names(u(0), b(1))?),
        "state" => json!(store.state(s(0), s(1))?),
        "stats" => json!(store.stats(u(0))?),
        "tegc" => json!(store.tegc(u(0), u(1))?),
        "tegc_add" => json!(store.tegc_add(u(0), u(1), i(2), s(3))?),
        "tegc_adjust" => json!(store.tegc_adjust(u(0), u(1), i(2), s(3))?),
        "tegc_all" => json!(store.tegc_all(u(0))?),
        "tegc_message" => json!(store.tegc_message(u(0), u(1), s(2), i(3), i(4))?),
        "tegc_spend" => json!(store.tegc_spend(u(0), u(1), i(2), s(3))?),
        "tegc_today" => json!(store.tegc_today(u(0), u(1), s(2))?),
        "tegc_transfer" => json!(store.tegc_transfer(u(0), u(1), u(2), i(3))?),
        "top" => json!(store.top(u(0), i(1))?),
        "transfer" => json!(store.transfer(u(0), s(1), u(2), u(3), b(4))?),
        "trash" => json!(store.trash(u(0), i(1))?),
        "undelete" => json!(store.undelete(u(0), s(1), u(2), b(3))?),
        "uwu_lock" => json!(store.uwu_lock(u(0), u(1), u(2), args[3].as_str(), s(4), b(5))?),
        "uwu_locks" => json!(store.uwu_locks(args[0].as_u64())?),
        "uwu_unlock" => json!(store.uwu_unlock(u(0), u(1))?),
        "variable" => json!(store.variable(s(0), s(1), u(2), s(3), s(4), args[5].as_str())?),
        "vote" => json!(store.vote(u(0), s(1), u(2), i(3))?),
        "vote_ranking" => json!(store.vote_ranking(u(0), b(1), b(2))?),
        "vote_summary" => json!(store.vote_summary(s(0), u(1))?),
        _ => panic!("operación desconocida {op}"),
    })
}

const RUST_ONLY: [&str; 10] = [
    "pot",
    "pot_log",
    "pot_proposals",
    "pot_votes",
    "tegc_lost",
    "starboard_rewards",
    "tokens",
    "event_tickets",
    "event_invites",
    "event_draws",
];

fn snapshot(store: &Store) -> Value {
    let db = store.db();
    let db = db.lock();
    let query = |sql: &str| {
        let mut stmt = db.prepare_cached(sql).unwrap();
        let count = stmt.column_count();
        let mut data = Vec::new();
        let mut cursor = stmt.query([]).unwrap();
        while let Some(row) = cursor.next().unwrap() {
            data.push(Value::Array(
                (0..count)
                    .map(|index| match row.get::<_, Sql>(index).unwrap() {
                        Sql::Text(v) => json!(v),
                        Sql::Real(v) => json!(v),
                        Sql::Integer(v) => json!(v),
                        Sql::Null => Value::Null,
                        Sql::Blob(_) => panic!("blob inesperado"),
                    })
                    .collect(),
            ));
        }
        Value::Array(data)
    };
    // Las tablas de la economía nueva (bote, starboard, tokens, evento) no existen en
    // Python. Se dejan fuera de la comparación; todas las de Python siguen exactas.
    let own = RUST_ONLY
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(",");
    let mut out = json!({"schema":query(&format!(
        "SELECT type,name,sql FROM sqlite_master WHERE tbl_name NOT IN ({own}) ORDER BY type,name"
    ))});
    let tables = query(&format!(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT IN ({own}) ORDER BY name"
    ));
    for row in tables.as_array().unwrap() {
        let table = row[0].as_str().unwrap();
        out[table] = query(&format!("SELECT * FROM \"{table}\" ORDER BY rowid"));
    }
    out
}

fn check_database(expected: &Value, actual: &Value) {
    assert_eq!(
        expected.as_object().unwrap().len(),
        actual.as_object().unwrap().len()
    );
    for (table, data) in expected.as_object().unwrap() {
        assert_eq!(&actual[table], data, "{table}");
    }
}

fn normalize(value: &Value, ids: &[String]) -> Value {
    let mut text = value.to_string();
    for (i, id) in ids.iter().enumerate() {
        text = text.replace(id, &format!("$uuid{i}"));
    }
    serde_json::from_str(&text).unwrap()
}
#[test]
fn python_fixture_is_readable() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("copy.sqlite3");
    std::fs::write(&path, include_bytes!("golden/python.sqlite3")).unwrap();
    let store = Store::open(path).unwrap();
    let golden: Value = serde_json::from_str(include_str!("golden/core.json")).unwrap();
    check_database(&golden["database"], &snapshot(&store));
    assert_eq!(
        store.resolve(&store.get(1, "alias").unwrap()).unwrap().name,
        "Saludo"
    );
    assert_eq!(store.get(99, "a").unwrap().owner_id, "autor antiguo");
    for guild in [1, 2, 50, 51, 99] {
        store.export(guild).unwrap();
    }
    store.edit(1, "Saludo", "desde Rust", 20, false).unwrap();
    assert!(!store.history(1, "Saludo").unwrap().is_empty());
}

#[test]
fn replay_python() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("rust.sqlite3");
    let store = Store::open(&path).unwrap();
    store.set_write_guard(Some(Arc::new(|_, u| {
        if u == 66 {
            Err(TagError::new(
                "Con uwulock no puedes crear ni cambiar tags.",
            ))
        } else {
            Ok(())
        }
    })));
    let golden: Value = serde_json::from_str(include_str!("golden/core.json")).unwrap();
    let mut ids = Vec::new();
    for (n, case) in golden["cases"].as_array().unwrap().iter().enumerate() {
        let op = case[0].as_str().unwrap();
        let value = run(&store, op, case[1].clone(), &tmp.path().join("backups"))
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
        if matches!(op, "create" | "copy" | "import") && value.get("error").is_none() {
            let db = store.db();
            let db = db.lock();
            let mut stmt = db
                .prepare_cached("SELECT id FROM tags ORDER BY rowid")
                .unwrap();
            for id in stmt.query_map([], |r| r.get::<_, String>(0)).unwrap() {
                let id = id.unwrap();
                assert_eq!(uuid::Uuid::parse_str(&id).unwrap().get_version_num(), 4);
                assert_eq!(id.len(), 32);
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        assert_eq!(
            normalize(&value, &ids),
            case[2],
            "caso {n}: {op} {}",
            case[1]
        );
    }
    let reopened = Store::open(&path).unwrap();
    let actual = snapshot(&reopened);
    let expected = &golden["database"];
    let python_ids = expected["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[0].as_str().unwrap().to_owned())
        .chain(
            expected["tag_trash"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r[2].as_str().unwrap().to_owned()),
        )
        .collect::<Vec<_>>();
    let rust_ids = actual["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[0].as_str().unwrap().to_owned())
        .chain(
            actual["tag_trash"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r[2].as_str().unwrap().to_owned()),
        )
        .collect::<Vec<_>>();
    check_database(
        &normalize(expected, &python_ids),
        &normalize(&actual, &rust_ids),
    );
    reopened.close().unwrap();
    if let Some(out) = std::env::var_os("TAGBOT_CORE_TEST_OUTPUT") {
        std::fs::copy(&path, out).unwrap();
    }
}
