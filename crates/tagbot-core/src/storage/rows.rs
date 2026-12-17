//! tagbot/storage.py: filas de las consultas, sin exponer tipos de SQLite.
use super::Row;
use serde::Serialize;

pub(super) fn snowflake(row: &Row, index: usize) -> rusqlite::Result<u64> {
    row.get_ref(index)?
        .as_str()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(e),
            )
        })?
        .parse()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(e),
            )
        })
}

fn maybe_snowflake(row: &Row, index: usize) -> rusqlite::Result<Option<u64>> {
    match row.get_ref(index)? {
        rusqlite::types::ValueRef::Null => Ok(None),
        _ => snowflake(row, index).map(Some),
    }
}

// Las consultas enumeran las columnas en el mismo orden que las filas.
// Se leen por índice para no buscar los nombres en cada coincidencia.
macro_rules! row {
    ($name:ident { $($field:ident: $ty:ty = $read:expr),* $(,)? })=>{
        #[derive(Debug,Clone,Default,PartialEq,Serialize)]
        pub struct $name {$(pub $field:$ty,)*}
        impl $name {
            pub(super) fn read(row:&Row)->rusqlite::Result<Self>{
                Ok(Self{$($field:($read)(row)?,)*})
            }
        }
    }
}
// NotSoBot admite autores no numéricos; owner_id se conserva tal cual.
row! { Tag {
    id: String = |r: &Row| r.get(0),
    guild_id: u64 = |r: &Row| snowflake(r, 1),
    name: String = |r: &Row| r.get(2),
    name_key: String = |r: &Row| r.get(3),
    content: String = |r: &Row| r.get(4),
    owner_id: String = |r: &Row| r.get(5),
    alias_of: Option<String> = |r: &Row| r.get(6),
    created: String = |r: &Row| r.get(7),
    edited: Option<String> = |r: &Row| r.get(8),
    last_used: Option<String> = |r: &Row| r.get(9),
    uses: i64 = |r: &Row| r.get(10),
    locked: bool = |r: &Row| r.get(11),
    nsfw: bool = |r: &Row| r.get(12),
    imported: bool = |r: &Row| r.get(13),
    source_id: Option<String> = |r: &Row| r.get(14),
    source_json: String = |r: &Row| r.get(15),
}}
row! { Listing {
    name: String = |r: &Row| r.get(0),
    name_key: String = |r: &Row| r.get(1),
    alias_of: Option<String> = |r: &Row| r.get(2),
    imported: bool = |r: &Row| r.get(3),
}}
row! { Recent {
    name: String = |r: &Row| r.get(0),
    name_key: String = |r: &Row| r.get(1),
    alias_of: Option<String> = |r: &Row| r.get(2),
    imported: bool = |r: &Row| r.get(3),
    created: String = |r: &Row| r.get(4),
}}
row! { HistoryEntry {
    content: String = |r: &Row| r.get(0),
    editor_id: u64 = |r: &Row| snowflake(r, 1),
    saved: String = |r: &Row| r.get(2),
}}
row! { TrashEntry {
    name: String = |r: &Row| r.get(0),
    name_key: String = |r: &Row| r.get(1),
    owner_id: String = |r: &Row| r.get(2),
    deleted: String = |r: &Row| r.get(3),
    deleted_by: u64 = |r: &Row| snowflake(r, 4),
}}
row! { TopTag {
    name: String = |r: &Row| r.get(0),
    uses: i64 = |r: &Row| r.get(1),
}}
row! { Stats {
    tags: i64 = |r: &Row| r.get(0),
    aliases: i64 = |r: &Row| r.get(1),
    uses: i64 = |r: &Row| r.get(2),
    authors: i64 = |r: &Row| r.get(3),
    imported: i64 = |r: &Row| r.get(4),
    locked: i64 = |r: &Row| r.get(5),
}}
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SearchHit {
    pub name: String,
    pub content: String,
}
row! { ChatToday {
    requests: i64 = |r: &Row| r.get(0),
    searches: i64 = |r: &Row| r.get(1),
    tokens: i64 = |r: &Row| r.get(2),
    cost: f64 = |r: &Row| r.get(3),
}}
row! { ChatSummary {
    requests: i64 = |r: &Row| r.get(0),
    searches: i64 = |r: &Row| r.get(1),
    tokens: i64 = |r: &Row| r.get(2),
    cost: f64 = |r: &Row| r.get(3),
    users: i64 = |r: &Row| r.get(4),
}}
row! { Exchange {
    created: String = |r: &Row| r.get(0),
    question: String = |r: &Row| r.get(1),
    answer: String = |r: &Row| r.get(2),
}}
row! { AiBan {
    user_id: u64 = |r: &Row| snowflake(r, 0),
    banned_by: u64 = |r: &Row| snowflake(r, 1),
    reason: String = |r: &Row| r.get(2),
    created: String = |r: &Row| r.get(3),
}}
row! { BotAdmin {
    user_id: u64 = |r: &Row| snowflake(r, 0),
    added_by: u64 = |r: &Row| snowflake(r, 1),
    created: String = |r: &Row| r.get(2),
}}
row! { UwuLock {
    guild_id: u64 = |r: &Row| snowflake(r, 0),
    user_id: u64 = |r: &Row| snowflake(r, 1),
    locked_by: u64 = |r: &Row| snowflake(r, 2),
    created: String = |r: &Row| r.get(3),
    expires: Option<String> = |r: &Row| r.get(4),
    mode: String = |r: &Row| r.get(5),
    bought: bool = |r: &Row| r.get(6),
}}
row! { Tegc {
    guild_id: u64 = |r: &Row| snowflake(r, 0),
    user_id: u64 = |r: &Row| snowflake(r, 1),
    balance: i64 = |r: &Row| r.get(2),
    earned: i64 = |r: &Row| r.get(3),
    streak: i64 = |r: &Row| r.get(4),
    best: i64 = |r: &Row| r.get(5),
    last_day: Option<String> = |r: &Row| r.get(6),
    freezes: i64 = |r: &Row| r.get(7),
    shields: i64 = |r: &Row| r.get(8),
    title: String = |r: &Row| r.get(9),
    boost_until: f64 = |r: &Row| r.get(10),
}}
row! { AgentSession {
    session_id: String = |r: &Row| r.get(0),
    created: String = |r: &Row| r.get(1),
    last_used: String = |r: &Row| r.get(2),
    cost: f64 = |r: &Row| r.get(3),
}}
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AgentToday {
    pub runs: i64,
    pub cost: f64,
    pub guild_runs: i64,
    pub guild_cost: f64,
}
row! { AgentMessage {
    guild_id: u64 = |r: &Row| snowflake(r, 0),
    user_id: u64 = |r: &Row| snowflake(r, 1),
}}
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImageToday {
    pub images: i64,
    pub describes: i64,
    pub cost: f64,
    pub guild_images: i64,
    pub guild_cost: f64,
}
row! { GuessCandidate {
    id: String = |r: &Row| r.get(0),
    name: String = |r: &Row| r.get(1),
    owner_id: String = |r: &Row| r.get(2),
    nsfw: bool = |r: &Row| r.get(3),
    created: String = |r: &Row| r.get(4),
}}
row! { GuessScore {
    user_id: u64 = |r: &Row| snowflake(r, 0),
    correct: i64 = |r: &Row| r.get(1),
    total: i64 = |r: &Row| r.get(2),
}}
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Ranking {
    pub name: String,
    pub name_key: String,
    pub alias_of: Option<String>,
    pub imported: bool,
    pub nsfw: bool,
    pub ups: i64,
    pub downs: i64,
    pub score: i64,
    pub note: String,
}
row! { Pot {
    balance: i64 = |r: &Row| r.get(0),
    sale_until: f64 = |r: &Row| r.get(1),
    star_id: Option<u64> = |r: &Row| maybe_snowflake(r, 2),
    star_until: f64 = |r: &Row| r.get(3),
}}
row! { Proposal {
    id: i64 = |r: &Row| r.get(0),
    guild_id: u64 = |r: &Row| snowflake(r, 1),
    item: String = |r: &Row| r.get(2),
    target_id: Option<u64> = |r: &Row| maybe_snowflake(r, 3),
    proposer: u64 = |r: &Row| snowflake(r, 4),
    price: i64 = |r: &Row| r.get(5),
    channel_id: Option<u64> = |r: &Row| maybe_snowflake(r, 6),
    message_id: Option<u64> = |r: &Row| maybe_snowflake(r, 7),
    closes: f64 = |r: &Row| r.get(8),
    status: String = |r: &Row| r.get(9),
}}
row! { Draw {
    winner_id: Option<u64> = |r: &Row| maybe_snowflake(r, 0),
    tickets: i64 = |r: &Row| r.get(1),
    total: i64 = |r: &Row| r.get(2),
    excluded: String = |r: &Row| r.get(3),
    drawn: Option<String> = |r: &Row| r.get(4),
}}
