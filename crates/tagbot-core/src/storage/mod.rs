//! Port de tagbot/storage.py. Un escritor compartido y transacciones síncronas cortas.
mod activity;
mod economy;
mod points;
mod rows;
mod tags;
mod votes;

use crate::{TagError, bail, db::Db, py};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use parking_lot::RwLock;
pub use rows::*;
use rusqlite::{Connection, OptionalExtension, Params, Row, params, types::FromSql};
use std::{
    fs,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tempfile::NamedTempFile;

pub const MAX_CONTENT: usize = 100_000;
pub const HISTORY_LIMIT: i64 = 10;
pub const TRASH_LIMIT: i64 = 50;
pub const TRASH_DAYS: i64 = 30;
pub const RESERVED_NAMES: [&str; 16] = [
    "show", "create", "add", "edit", "append", "remove", "delete", "list", "search", "random",
    "rs", "info", "raw", "view", "import", "export",
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Tag(#[from] TagError),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("Conexión cerrada.")]
    Closed,
    #[error("Fecha fuera de rango.")]
    Date,
    #[error("Campos desconocidos: {0}")]
    UnknownFields(String),
}
pub type StoreResult<T> = Result<T, StoreError>;
pub type WriteGuard = Arc<dyn Fn(u64, u64) -> crate::Result<()> + Send + Sync>;
type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub fn isoformat(stamp: DateTime<Utc>) -> String {
    let format = if stamp.timestamp_subsec_micros() == 0 {
        SecondsFormat::Secs
    } else {
        SecondsFormat::Micros
    };
    stamp.to_rfc3339_opts(format, false)
}
pub fn now() -> String {
    isoformat(Utc::now())
}
pub fn validate_name(name: &str) -> crate::Result<&str> {
    let name = py::strip(name);
    if !(1..=64).contains(&name.chars().count()) {
        bail!("El nombre debe tener entre 1 y 64 caracteres.");
    }
    if name.bytes().any(|b| b < 32) {
        bail!("El nombre no puede contener saltos de línea ni caracteres de control.");
    }
    Ok(name)
}
pub fn validate_content(content: &str) -> crate::Result<&str> {
    if content.len() > MAX_CONTENT && content.chars().count() > MAX_CONTENT {
        bail!("El contenido debe ser texto de hasta 100,000 caracteres.");
    }
    Ok(content)
}

struct Hooks {
    clock: RwLock<Clock>,
    guard: RwLock<Option<WriteGuard>>,
    closed: AtomicBool,
}

/// Dentro de transaction se usa la vista prestada: no vuelve a bloquear la conexión.
#[derive(Clone)]
pub struct Store<C = Db> {
    conn: C,
    hooks: Arc<Hooks>,
}

#[doc(hidden)]
pub trait Access {
    fn acquire(&self) -> impl Deref<Target = Connection>;
    // La vista de una transacción conserva sus cambios todavía sin confirmar.
    fn acquire_scan(&self) -> impl Deref<Target = Connection> {
        self.acquire()
    }
}
impl Access for Db {
    fn acquire_scan(&self) -> impl Deref<Target = Connection> {
        self.scan()
    }
    fn acquire(&self) -> impl Deref<Target = Connection> {
        self.lock()
    }
}
impl Access for &Connection {
    fn acquire(&self) -> impl Deref<Target = Connection> {
        *self
    }
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> StoreResult<Self> {
        let path = path.as_ref();
        if path != Path::new(":memory:")
            && let Some(parent) = path.parent()
        {
            fs::create_dir_all(parent)?;
        }
        let db = Connection::open(path)?;
        // Toda la selección de consultas del bot y la web cabe sin expulsar las más frecuentes.
        db.set_prepared_statement_cache_capacity(256);
        for sql in [
            "PRAGMA foreign_keys = ON",
            "PRAGMA journal_mode = WAL",
            "PRAGMA synchronous = NORMAL",
            "PRAGMA cache_size = -65536",
        ] {
            db.prepare_cached(sql)?.query([])?.next()?;
        }
        // WAL + NORMAL evita esperar al disco en cada voto o vista. La caché de 64 MiB
        // permite mantener las páginas de la base (~22 MiB) en memoria.
        db.execute_batch(include_str!("schema.sql"))?;
        let columns = rows(&db, "PRAGMA table_info(uwu_locks)", [], |r| {
            r.get::<_, String>(1)
        })?;
        atomic(&db, || {
            if !columns.iter().any(|c| c == "mode") {
                exec(
                    &db,
                    "ALTER TABLE uwu_locks ADD COLUMN mode TEXT NOT NULL DEFAULT 'uwu'",
                    [],
                )?;
            }
            if !columns.iter().any(|c| c == "bought") {
                exec(
                    &db,
                    "ALTER TABLE uwu_locks ADD COLUMN bought INTEGER NOT NULL DEFAULT 0",
                    [],
                )?;
            }
            Ok(())
        })?;
        Ok(Self {
            conn: Db::wal(db)?,
            hooks: Arc::new(Hooks {
                clock: RwLock::new(Arc::new(Utc::now)),
                guard: RwLock::new(None),
                closed: AtomicBool::new(false),
            }),
        })
    }

    pub fn memory() -> StoreResult<Self> {
        Self::open(":memory:")
    }

    pub fn db(&self) -> Db {
        self.conn.clone()
    }

    /// Normalmente basta soltar el último clon. El cierre explícito afecta a todos.
    pub fn close(&self) -> StoreResult<()> {
        let mut db = self.conn.lock();
        let mut reader = self.conn.reader();
        if !self.hooks.closed.load(Ordering::Acquire) {
            if let Some(r) = reader.as_deref_mut() {
                let old = std::mem::replace(r, Connection::open_in_memory()?);
                old.close().map_err(|(_, e)| e)?;
            }
            let old = std::mem::replace(&mut *db, Connection::open_in_memory()?);
            self.hooks.closed.store(true, Ordering::Release);
            old.close().map_err(|(_, e)| e)?;
        }
        Ok(())
    }

    /// Publicar el resultado en memoria solo tras COMMIT, sin soltar el escritor
    /// ni permitir que el guard de otra escritura se adelante. No reentrar en Store.
    pub fn transaction_then<T, U>(
        &self,
        f: impl FnOnce(&Store<&Connection>) -> StoreResult<T>,
        publish: impl FnOnce(T) -> U,
    ) -> StoreResult<U> {
        let db = self.connection()?;
        let result = atomic(&db, || {
            f(&Store {
                conn: &*db,
                hooks: self.hooks.clone(),
            })
        })?;
        Ok(publish(result))
    }

    pub fn set_clock(&self, clock: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) {
        *self.hooks.clock.write() = Arc::new(clock);
    }

    /// Se consulta con la conexión tomada. El callback no debe volver a abrirla.
    pub fn set_write_guard(&self, guard: Option<WriteGuard>) {
        *self.hooks.guard.write() = guard;
    }

    pub fn backup(&self, directory: impl AsRef<Path>, keep: i64) -> StoreResult<Option<PathBuf>> {
        if keep <= 0 {
            return Ok(None);
        }
        let directory = directory.as_ref();
        fs::create_dir_all(directory)?;
        let target = directory.join(format!(
            "tags-{}.sqlite3",
            self.time().format("%Y%m%d-%H%M%S-%6f")
        ));
        // Nunca publicar ni contar una copia incompleta entre las del día.
        let temporary = NamedTempFile::new_in(directory)?.into_temp_path();
        self.scan()?
            .backup(rusqlite::MAIN_DB, &temporary, rusqlite::backup::NO_PROGRESS)?;
        temporary.persist(&target).map_err(|e| e.error)?;
        let mut previous = Vec::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("tags-") && name.ends_with(".sqlite3") && entry.path() != target {
                previous.push(entry.path());
            }
        }
        previous.sort();
        for path in previous
            .iter()
            .take((previous.len() + 1).saturating_sub(keep as usize))
        {
            if let Err(e) = fs::remove_file(path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
        }
        Ok(Some(target))
    }
}

impl<C: Access> Store<C> {
    pub(crate) fn connection(&self) -> StoreResult<impl Deref<Target = Connection>> {
        let db = self.conn.acquire();
        if self.hooks.closed.load(Ordering::Acquire) {
            return Err(StoreError::Closed);
        }
        Ok(db)
    }

    fn scan(&self) -> StoreResult<impl Deref<Target = Connection>> {
        let db = self.conn.acquire_scan();
        if self.hooks.closed.load(Ordering::Acquire) {
            return Err(StoreError::Closed);
        }
        Ok(db)
    }

    /// Solo el bloque exterior confirma. Usar el argumento de la función en todo el bloque.
    pub fn transaction<T>(
        &self,
        f: impl FnOnce(&Store<&Connection>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        let db = self.connection()?;
        atomic(&db, || {
            f(&Store {
                conn: &*db,
                hooks: self.hooks.clone(),
            })
        })
    }

    fn write(&self, sql: &str, args: impl Params) -> StoreResult<usize> {
        let db = self.connection()?;
        atomic(&db, || exec(&db, sql, args))
    }

    pub fn guard(&self, guild_id: u64, user_id: u64) -> crate::Result<()> {
        let guard = self.hooks.guard.read().clone();
        if let Some(check) = guard {
            check(guild_id, user_id)?;
        }
        Ok(())
    }

    fn time(&self) -> DateTime<Utc> {
        let clock = self.hooks.clock.read().clone();
        clock()
    }
    pub(crate) fn stamp(&self) -> String {
        isoformat(self.time())
    }

    fn today(&self) -> String {
        self.time().date_naive().to_string()
    }

    fn ago(&self, days: i64) -> StoreResult<DateTime<Utc>> {
        TimeDelta::try_days(days)
            .and_then(|d| self.time().checked_sub_signed(d))
            .ok_or(StoreError::Date)
    }
}

// BEGIN y COMMIT también pasan por la caché; al salir por error o pánico se revierte.
fn atomic<T>(db: &Connection, f: impl FnOnce() -> StoreResult<T>) -> StoreResult<T> {
    if !db.is_autocommit() {
        return f();
    }
    struct Rollback<'a>(&'a Connection);
    impl Drop for Rollback<'_> {
        fn drop(&mut self) {
            if !self.0.is_autocommit() {
                let _ = exec(self.0, "ROLLBACK", []);
            }
        }
    }
    exec(db, "BEGIN", [])?;
    let _rollback = Rollback(db);
    let result = f()?;
    exec(db, "COMMIT", [])?;
    Ok(result)
}

pub(crate) fn exec(db: &Connection, sql: &str, args: impl Params) -> StoreResult<usize> {
    Ok(db.prepare_cached(sql)?.execute(args)?)
}
fn rows<T>(
    db: &Connection,
    sql: &str,
    args: impl Params,
    read: fn(&Row) -> rusqlite::Result<T>,
) -> StoreResult<Vec<T>> {
    Ok(db
        .prepare_cached(sql)?
        .query_map(args, read)?
        .collect::<rusqlite::Result<_>>()?)
}
fn one<T>(
    db: &Connection,
    sql: &str,
    args: impl Params,
    read: fn(&Row) -> rusqlite::Result<T>,
) -> StoreResult<Option<T>> {
    Ok(db.prepare_cached(sql)?.query_row(args, read).optional()?)
}
fn first<T: FromSql>(row: &Row) -> rusqlite::Result<T> {
    row.get(0)
}
fn exists(db: &Connection, sql: &str, args: impl Params) -> StoreResult<bool> {
    Ok(db.prepare_cached(sql)?.exists(args)?)
}
