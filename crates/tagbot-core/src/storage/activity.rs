//! tagbot/storage.py: memoria, uso de IA, sesiones, permisos y bloqueos.
use super::*;

impl<C: Access> Store<C> {
    pub fn setting(&self, guild_id: u64, key: &str, default: &str) -> StoreResult<String> {
        Ok(one(
            &*self.connection()?,
            "SELECT value FROM guild_settings WHERE guild_id=? AND key=?",
            params![guild_id.to_string(), key],
            first,
        )?
        .unwrap_or_else(|| default.into()))
    }

    /// El mismo ajuste en todos los servidores que lo tienen.
    pub fn setting_everywhere(&self, key: &str) -> StoreResult<Vec<(u64, String)>> {
        let found: Vec<(String, String)> = rows(
            &*self.connection()?,
            "SELECT guild_id, value FROM guild_settings WHERE key=?",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(found
            .into_iter()
            .filter_map(|(guild, value)| Some((guild.parse().ok()?, value)))
            .collect())
    }

    pub fn set_setting(&self, guild_id: u64, key: &str, value: &str) -> StoreResult<()> {
        self.write(
            "INSERT INTO guild_settings (guild_id, key, value) VALUES (?,?,?)
             ON CONFLICT(guild_id, key) DO UPDATE SET value=excluded.value",
            params![guild_id.to_string(), key, value],
        )?;
        Ok(())
    }

    pub fn state(&self, key: &str, default: &str) -> StoreResult<String> {
        Ok(one(
            &*self.connection()?,
            "SELECT value FROM bot_state WHERE key=?",
            [key],
            first,
        )?
        .unwrap_or_else(|| default.into()))
    }

    pub fn set_state(&self, key: &str, value: &str) -> StoreResult<()> {
        self.write(
            "INSERT INTO bot_state (key, value) VALUES (?,?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn chat_record(
        &self,
        guild_id: u64,
        user_id: u64,
        searches: i64,
        tokens: i64,
        cost: f64,
        requests: i64,
    ) -> StoreResult<()> {
        self.write(
            "INSERT INTO chat_usage (guild_id, user_id, day, requests, searches, tokens,
             cost) VALUES (?,?,?,?,?,?,?)
             ON CONFLICT(guild_id, user_id, day) DO UPDATE
             SET requests=requests+excluded.requests,
             searches=searches+excluded.searches, tokens=tokens+excluded.tokens,
             cost=cost+excluded.cost",
            params![
                guild_id.to_string(),
                user_id.to_string(),
                self.today(),
                requests,
                searches,
                tokens,
                cost
            ],
        )?;
        Ok(())
    }

    pub fn chat_today(&self, guild_id: u64, user_id: u64) -> StoreResult<ChatToday> {
        Ok(one(
            &*self.connection()?,
            "SELECT requests, searches, tokens, cost FROM chat_usage
             WHERE guild_id=? AND user_id=? AND day=?",
            [guild_id.to_string(), user_id.to_string(), self.today()],
            ChatToday::read,
        )?
        .unwrap_or_default())
    }

    pub fn chat_summary(&self, guild_id: u64, days: i64) -> StoreResult<ChatSummary> {
        let since = self
            .ago(days.checked_sub(1).ok_or(StoreError::Date)?)?
            .date_naive();
        Ok(self
            .connection()?
            .prepare_cached(
                "SELECT COALESCE(SUM(requests),0) AS requests, COALESCE(SUM(searches),0) AS
                 searches, COALESCE(SUM(tokens),0) AS tokens, COALESCE(SUM(cost),0) AS cost,
                 COUNT(DISTINCT user_id) AS users FROM chat_usage
                 WHERE guild_id=? AND day>=?",
            )?
            .query_row([guild_id.to_string(), since.to_string()], ChatSummary::read)?)
    }

    pub fn chat_cost_today(&self, guild_id: u64) -> StoreResult<f64> {
        Ok(self
            .connection()?
            .prepare_cached(
                "SELECT COALESCE(SUM(cost),0) FROM chat_usage WHERE guild_id=? AND day=?",
            )?
            .query_row([guild_id.to_string(), self.today()], first)?)
    }

    pub fn memory_add(
        &self,
        guild_id: u64,
        user_id: u64,
        question: &str,
        answer: &str,
        keep: i64,
    ) -> StoreResult<()> {
        let (g, u) = (guild_id.to_string(), user_id.to_string());
        let cutoff = isoformat(self.ago(60)?);
        self.transaction(|tx| {
            exec(
                tx.conn,
                "INSERT INTO chat_memory (guild_id, user_id, created, question, answer)
                 VALUES (?,?,?,?,?)",
                params![g, u, self.stamp(), question, answer],
            )?;
            exec(
                tx.conn,
                "DELETE FROM chat_memory
                 WHERE guild_id=? AND user_id=? AND (created<? OR id NOT IN (SELECT id
                 FROM chat_memory WHERE guild_id=? AND user_id=?
                 ORDER BY id DESC LIMIT ?))",
                params![g, u, cutoff, g, u, keep],
            )?;
            Ok(())
        })
    }

    pub fn memory_recent(
        &self,
        guild_id: u64,
        user_id: u64,
        limit: i64,
    ) -> StoreResult<Vec<Exchange>> {
        let mut items = rows(
            &*self.connection()?,
            "SELECT created, question, answer FROM chat_memory
             WHERE guild_id=? AND user_id=? ORDER BY id DESC LIMIT ?",
            params![guild_id.to_string(), user_id.to_string(), limit],
            Exchange::read,
        )?;
        items.reverse();
        Ok(items)
    }

    pub fn fact_add(
        &self,
        guild_id: u64,
        user_id: u64,
        fact: &str,
        limit: i64,
    ) -> StoreResult<bool> {
        let (g, u) = (guild_id.to_string(), user_id.to_string());
        let folded = py::casefold(fact);
        self.transaction(|tx| {
            if tx
                .facts(guild_id, user_id)?
                .iter()
                .any(|s| py::casefold(s) == folded)
            {
                return Ok(false);
            }
            exec(
                tx.conn,
                "INSERT INTO chat_facts (guild_id, user_id, fact, created)
                 VALUES (?,?,?,?)",
                params![g, u, fact, self.stamp()],
            )?;
            exec(
                tx.conn,
                "DELETE FROM chat_facts
                 WHERE guild_id=? AND user_id=? AND rowid NOT IN (SELECT rowid
                 FROM chat_facts WHERE guild_id=? AND user_id=?
                 ORDER BY created DESC, rowid DESC LIMIT ?)",
                params![g, u, g, u, limit],
            )?;
            Ok(true)
        })
    }

    pub fn fact_remove(&self, guild_id: u64, user_id: u64, fact: &str) -> StoreResult<bool> {
        Ok(self.write(
            "DELETE FROM chat_facts WHERE guild_id=? AND user_id=? AND fact=?",
            params![guild_id.to_string(), user_id.to_string(), fact],
        )? > 0)
    }

    pub fn facts(&self, guild_id: u64, user_id: u64) -> StoreResult<Vec<String>> {
        rows(
            &*self.connection()?,
            "SELECT fact FROM chat_facts WHERE guild_id=? AND user_id=?
             ORDER BY created, rowid",
            [guild_id.to_string(), user_id.to_string()],
            first,
        )
    }

    pub fn exchanges_clear(&self, guild_id: u64, user_id: u64) -> StoreResult<()> {
        self.write(
            "DELETE FROM chat_memory WHERE guild_id=? AND user_id=?",
            [guild_id.to_string(), user_id.to_string()],
        )?;
        Ok(())
    }

    pub fn memory_clear(&self, guild_id: u64, user_id: u64) -> StoreResult<(usize, usize)> {
        let key = [guild_id.to_string(), user_id.to_string()];
        self.transaction(|tx| {
            Ok((
                exec(
                    tx.conn,
                    "DELETE FROM chat_memory WHERE guild_id=? AND user_id=?",
                    key.each_ref(),
                )?,
                exec(
                    tx.conn,
                    "DELETE FROM chat_facts WHERE guild_id=? AND user_id=?",
                    key,
                )?,
            ))
        })
    }

    pub fn chat_message_add(&self, message_id: u64, text: &str, days: i64) -> StoreResult<()> {
        let cutoff = isoformat(self.ago(days)?);
        self.transaction(|tx| {
            exec(
                tx.conn,
                "INSERT INTO chat_messages (message_id, text, created) VALUES (?,?,?)
                 ON CONFLICT(message_id) DO UPDATE
                 SET text=excluded.text, created=excluded.created",
                params![message_id.to_string(), text, self.stamp()],
            )?;
            exec(
                tx.conn,
                "DELETE FROM chat_messages WHERE created<?",
                [cutoff],
            )?;
            Ok(())
        })
    }

    pub fn chat_message(&self, message_id: u64) -> StoreResult<Option<String>> {
        one(
            &*self.connection()?,
            "SELECT text FROM chat_messages WHERE message_id=?",
            [message_id.to_string()],
            first,
        )
    }

    pub fn ai_ban(&self, user_id: u64, banned_by: u64, reason: &str) -> StoreResult<bool> {
        self.transaction(|tx| {
            let new = !tx.ai_banned(user_id)?;
            exec(
                tx.conn,
                "INSERT INTO ai_bans (user_id, banned_by, reason, created)
                 VALUES (?,?,?,?) ON CONFLICT(user_id) DO UPDATE
                 SET reason=excluded.reason",
                [
                    user_id.to_string(),
                    banned_by.to_string(),
                    reason.chars().take(300).collect(),
                    self.stamp(),
                ],
            )?;
            Ok(new)
        })
    }

    pub fn ai_unban(&self, user_id: u64) -> StoreResult<bool> {
        Ok(self.write("DELETE FROM ai_bans WHERE user_id=?", [user_id.to_string()])? > 0)
    }

    pub fn ai_banned(&self, user_id: u64) -> StoreResult<bool> {
        exists(
            &*self.connection()?,
            "SELECT 1 FROM ai_bans WHERE user_id=?",
            [user_id.to_string()],
        )
    }

    pub fn ai_bans(&self) -> StoreResult<Vec<AiBan>> {
        rows(
            &*self.connection()?,
            "SELECT user_id, banned_by, reason, created FROM ai_bans
             ORDER BY created DESC",
            [],
            AiBan::read,
        )
    }

    pub fn bot_admin_add(&self, user_id: u64, added_by: u64) -> StoreResult<bool> {
        Ok(self.write(
            "INSERT OR IGNORE INTO bot_admins (user_id, added_by, created)
             VALUES (?,?,?)",
            [user_id.to_string(), added_by.to_string(), self.stamp()],
        )? > 0)
    }

    pub fn bot_admin_remove(&self, user_id: u64) -> StoreResult<bool> {
        Ok(self.write(
            "DELETE FROM bot_admins WHERE user_id=?",
            [user_id.to_string()],
        )? > 0)
    }

    pub fn bot_admin(&self, user_id: u64) -> StoreResult<bool> {
        exists(
            &*self.connection()?,
            "SELECT 1 FROM bot_admins WHERE user_id=?",
            [user_id.to_string()],
        )
    }

    pub fn bot_admins(&self) -> StoreResult<Vec<BotAdmin>> {
        rows(
            &*self.connection()?,
            "SELECT user_id,added_by,created FROM bot_admins ORDER BY created",
            [],
            BotAdmin::read,
        )
    }

    pub fn uwu_lock(
        &self,
        guild_id: u64,
        user_id: u64,
        locked_by: u64,
        expires: Option<&str>,
        mode: &str,
        bought: bool,
    ) -> StoreResult<bool> {
        let (g, u) = (guild_id.to_string(), user_id.to_string());
        self.transaction(|tx| {
            let new = !exists(
                tx.conn,
                "SELECT 1 FROM uwu_locks WHERE guild_id=? AND user_id=?",
                [&g, &u],
            )?;
            exec(
                tx.conn,
                "INSERT INTO uwu_locks (guild_id, user_id, locked_by, created, expires, mode,
                 bought) VALUES (?,?,?,?,?,?,?) ON CONFLICT(guild_id, user_id) DO UPDATE
                 SET locked_by=excluded.locked_by, created=excluded.created,
                 expires=excluded.expires, mode=excluded.mode, bought=excluded.bought",
                params![
                    g,
                    u,
                    locked_by.to_string(),
                    self.stamp(),
                    expires,
                    mode,
                    bought
                ],
            )?;
            Ok(new)
        })
    }

    pub fn uwu_unlock(&self, guild_id: u64, user_id: u64) -> StoreResult<bool> {
        Ok(self.write(
            "DELETE FROM uwu_locks WHERE guild_id=? AND user_id=?",
            [guild_id.to_string(), user_id.to_string()],
        )? > 0)
    }

    pub fn uwu_locks(&self, guild_id: Option<u64>) -> StoreResult<Vec<UwuLock>> {
        let db = self.connection()?;
        match guild_id {
            Some(id) => rows(
                &db,
                "SELECT guild_id, user_id, locked_by, created, expires, mode, bought
                 FROM uwu_locks WHERE guild_id=? ORDER BY created DESC",
                [id.to_string()],
                UwuLock::read,
            ),
            None => rows(
                &db,
                "SELECT guild_id, user_id, locked_by, created, expires, mode, bought
                 FROM uwu_locks ORDER BY created DESC",
                [],
                UwuLock::read,
            ),
        }
    }

    pub fn agent_session(&self, guild_id: u64, user_id: u64) -> StoreResult<Option<AgentSession>> {
        one(
            &*self.connection()?,
            "SELECT session_id, created, last_used, cost FROM agent_sessions
             WHERE guild_id=? AND user_id=?",
            [guild_id.to_string(), user_id.to_string()],
            AgentSession::read,
        )
    }

    pub fn agent_session_set(
        &self,
        guild_id: u64,
        user_id: u64,
        session_id: &str,
    ) -> StoreResult<()> {
        let stamp = self.stamp();
        self.write(
            "INSERT INTO agent_sessions (guild_id, user_id, session_id, created,
             last_used, cost) VALUES (?,?,?,?,?,0)
             ON CONFLICT(guild_id, user_id) DO UPDATE
             SET session_id=excluded.session_id, created=excluded.created,
             last_used=excluded.last_used, cost=0",
            params![
                guild_id.to_string(),
                user_id.to_string(),
                session_id,
                stamp,
                stamp
            ],
        )?;
        Ok(())
    }

    pub fn agent_session_touch(&self, guild_id: u64, user_id: u64, cost: f64) -> StoreResult<()> {
        self.write(
            "UPDATE agent_sessions SET last_used=?, cost=MAX(cost,?)
             WHERE guild_id=? AND user_id=?",
            params![
                self.stamp(),
                cost,
                guild_id.to_string(),
                user_id.to_string()
            ],
        )?;
        Ok(())
    }

    pub fn agent_session_clear(&self, guild_id: u64, user_id: u64) -> StoreResult<Option<String>> {
        self.transaction(|tx| {
            let old = tx.agent_session(guild_id, user_id)?;
            exec(
                tx.conn,
                "DELETE FROM agent_sessions WHERE guild_id=? AND user_id=?",
                [guild_id.to_string(), user_id.to_string()],
            )?;
            Ok(old.map(|s| s.session_id))
        })
    }

    pub fn agent_record(
        &self,
        guild_id: u64,
        user_id: u64,
        runs: i64,
        cost: f64,
    ) -> StoreResult<()> {
        self.agent_record_on(self.utc_day(), guild_id, user_id, runs, cost)
    }

    /// Reservar y devolver un turno con la misma fecha aunque cambie el día.
    pub fn agent_record_on(
        &self,
        day: chrono::NaiveDate,
        guild_id: u64,
        user_id: u64,
        runs: i64,
        cost: f64,
    ) -> StoreResult<()> {
        self.write(
            "INSERT INTO agent_usage (guild_id, user_id, day, runs, cost)
             VALUES (?,?,?,?,?) ON CONFLICT(guild_id, user_id, day) DO UPDATE
             SET runs=MAX(0, runs+excluded.runs), cost=MAX(0, cost+excluded.cost)",
            params![
                guild_id.to_string(),
                user_id.to_string(),
                day.to_string(),
                runs,
                cost
            ],
        )?;
        Ok(())
    }

    pub fn agent_week_runs(
        &self,
        day: chrono::NaiveDate,
        guild_id: u64,
        user_id: u64,
    ) -> StoreResult<i64> {
        use chrono::Datelike;
        let monday = day
            .checked_sub_days(chrono::Days::new(
                day.weekday().num_days_from_monday().into(),
            ))
            .ok_or(StoreError::Date)?;
        Ok(self
            .connection()?
            .prepare_cached(
                "SELECT COALESCE(SUM(runs),0) FROM agent_usage
             WHERE guild_id=? AND user_id=? AND day BETWEEN ? AND ?",
            )?
            .query_row(
                params![
                    guild_id.to_string(),
                    user_id.to_string(),
                    monday.to_string(),
                    day.to_string()
                ],
                first,
            )?)
    }

    pub fn agent_today(&self, guild_id: u64, user_id: u64) -> StoreResult<AgentToday> {
        self.agent_usage_on(self.utc_day(), guild_id, user_id)
    }

    pub fn agent_usage_on(
        &self,
        day: chrono::NaiveDate,
        guild_id: u64,
        user_id: u64,
    ) -> StoreResult<AgentToday> {
        let db = self.connection()?;
        let g = guild_id.to_string();
        let day = day.to_string();
        let (runs, cost) = one(
            &db,
            "SELECT runs, cost FROM agent_usage
             WHERE guild_id=? AND user_id=? AND day=?",
            params![g, user_id.to_string(), day],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .unwrap_or_default();
        let (guild_runs, guild_cost) = db
            .prepare_cached(
                "SELECT COALESCE(SUM(runs),0) AS runs, COALESCE(SUM(cost),0) AS cost
                 FROM agent_usage WHERE guild_id=? AND day=?",
            )?
            .query_row([g, day], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(AgentToday {
            runs,
            cost,
            guild_runs,
            guild_cost,
        })
    }

    pub fn agent_message_add(
        &self,
        message_id: u64,
        guild_id: u64,
        user_id: u64,
        days: i64,
    ) -> StoreResult<()> {
        let cutoff = isoformat(self.ago(days)?);
        self.transaction(|tx| {
            exec(
                tx.conn,
                "DELETE FROM agent_messages WHERE created < ?",
                [cutoff],
            )?;
            exec(
                tx.conn,
                "INSERT OR REPLACE INTO agent_messages (message_id, guild_id, user_id,
                 created) VALUES (?,?,?,?)",
                [
                    message_id.to_string(),
                    guild_id.to_string(),
                    user_id.to_string(),
                    self.stamp(),
                ],
            )?;
            Ok(())
        })
    }

    pub fn agent_message(&self, message_id: u64) -> StoreResult<Option<AgentMessage>> {
        one(
            &*self.connection()?,
            "SELECT guild_id,user_id FROM agent_messages WHERE message_id=?",
            [message_id.to_string()],
            AgentMessage::read,
        )
    }

    /// Leer una sola vez para comprobar y reservar sobre el mismo día UTC.
    pub fn utc_day(&self) -> chrono::NaiveDate {
        self.time().date_naive()
    }

    pub fn image_record(
        &self,
        guild_id: u64,
        user_id: u64,
        images: i64,
        describes: i64,
        cost: f64,
    ) -> StoreResult<()> {
        self.image_record_on(self.utc_day(), guild_id, user_id, images, describes, cost)
    }

    pub fn image_record_on(
        &self,
        day: chrono::NaiveDate,
        guild_id: u64,
        user_id: u64,
        images: i64,
        describes: i64,
        cost: f64,
    ) -> StoreResult<()> {
        self.write(
            "INSERT INTO image_usage (guild_id, user_id, day, images, describes, cost)
             VALUES (?,?,?,?,?,?) ON CONFLICT(guild_id, user_id, day) DO UPDATE
             SET images=MAX(0, images+excluded.images), describes=MAX(0,
             describes+excluded.describes), cost=MAX(0, cost+excluded.cost)",
            params![
                guild_id.to_string(),
                user_id.to_string(),
                day.to_string(),
                images,
                describes,
                cost
            ],
        )?;
        Ok(())
    }

    pub fn image_today(&self, guild_id: u64, user_id: u64) -> StoreResult<ImageToday> {
        self.image_usage_on(self.utc_day(), guild_id, user_id)
    }

    pub fn image_usage_on(
        &self,
        day: chrono::NaiveDate,
        guild_id: u64,
        user_id: u64,
    ) -> StoreResult<ImageToday> {
        let db = self.connection()?;
        let g = guild_id.to_string();
        let day = day.to_string();
        let (images, describes, cost) = one(
            &db,
            "SELECT images, describes, cost FROM image_usage
             WHERE guild_id=? AND user_id=? AND day=?",
            params![g, user_id.to_string(), day],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?
        .unwrap_or_default();
        let (guild_images, guild_cost) = db
            .prepare_cached(
                "SELECT COALESCE(SUM(images),0) AS images, COALESCE(SUM(cost),0) AS cost
                 FROM image_usage WHERE guild_id=? AND day=?",
            )?
            .query_row([g, day], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(ImageToday {
            images,
            describes,
            cost,
            guild_images,
            guild_cost,
        })
    }
}
