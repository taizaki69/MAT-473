//! Bote común, rachas perdidas, starboard, tokens y el evento del token.
//! Las fechas de día son las de Lima que pasa quien llama, como en tegc_days.
use super::*;

/// Estado de una propuesta que todavía se puede votar.
const OPEN: &str = "open";

fn pot_log(
    db: &Connection,
    g: &str,
    u: &str,
    delta: i64,
    reason: &str,
    stamp: String,
) -> StoreResult<()> {
    exec(
        db,
        "INSERT INTO pot_log (guild_id, user_id, delta, reason, created) VALUES (?,?,?,?,?)",
        params![
            g,
            u,
            delta,
            reason.chars().take(200).collect::<String>(),
            stamp
        ],
    )?;
    Ok(())
}

impl<C: Access> Store<C> {
    pub fn pot(&self, guild_id: u64) -> StoreResult<Pot> {
        Ok(one(
            &*self.connection()?,
            "SELECT balance, sale_until, star_id, star_until FROM pot WHERE guild_id=?",
            [guild_id.to_string()],
            Pot::read,
        )?
        .unwrap_or_default())
    }

    /// Suma (o resta, sin bajar de cero) al bote y lo anota. Devuelve el saldo nuevo.
    pub fn pot_add(
        &self,
        guild_id: u64,
        user_id: u64,
        delta: i64,
        reason: &str,
    ) -> StoreResult<i64> {
        let g = guild_id.to_string();
        self.transaction(|tx| {
            exec(
                tx.conn,
                "INSERT OR IGNORE INTO pot (guild_id) VALUES (?)",
                [&g],
            )?;
            let balance = tx.pot(guild_id)?.balance;
            let delta = delta.max(balance.saturating_neg());
            let new = balance
                .checked_add(delta)
                .ok_or(rusqlite::Error::IntegralValueOutOfRange(0, balance))?;
            exec(
                tx.conn,
                "UPDATE pot SET balance=? WHERE guild_id=?",
                params![new, g],
            )?;
            pot_log(
                tx.conn,
                &g,
                &user_id.to_string(),
                delta,
                reason,
                self.stamp(),
            )?;
            Ok(new)
        })
    }

    /// Cobra del bote solo si llega. Devuelve false sin tocar nada si no.
    pub fn pot_spend(&self, guild_id: u64, amount: i64, reason: &str) -> StoreResult<bool> {
        self.transaction(|tx| {
            if amount <= 0 || tx.pot(guild_id)?.balance < amount {
                return Ok(false);
            }
            tx.pot_add(guild_id, 0, -amount, reason)?;
            Ok(true)
        })
    }

    /// Pasa puntos de una persona al bote. None si no le llega.
    pub fn pot_donate(&self, guild_id: u64, user_id: u64, amount: i64) -> StoreResult<Option<i64>> {
        self.transaction(|tx| {
            if !tx.tegc_spend(guild_id, user_id, amount, "donación al bote")? {
                return Ok(None);
            }
            Ok(Some(tx.pot_add(guild_id, user_id, amount, "donación")?))
        })
    }

    pub fn pot_sale(&self, guild_id: u64, until: f64) -> StoreResult<()> {
        let g = guild_id.to_string();
        self.transaction(|tx| {
            exec(
                tx.conn,
                "INSERT OR IGNORE INTO pot (guild_id) VALUES (?)",
                [&g],
            )?;
            exec(
                tx.conn,
                "UPDATE pot SET sale_until=? WHERE guild_id=?",
                params![until, g],
            )?;
            Ok(())
        })
    }

    pub fn pot_star(&self, guild_id: u64, user_id: u64, until: f64) -> StoreResult<()> {
        let g = guild_id.to_string();
        self.transaction(|tx| {
            exec(
                tx.conn,
                "INSERT OR IGNORE INTO pot (guild_id) VALUES (?)",
                [&g],
            )?;
            exec(
                tx.conn,
                "UPDATE pot SET star_id=?, star_until=? WHERE guild_id=?",
                params![user_id.to_string(), until, g],
            )?;
            Ok(())
        })
    }

    /// Abre una propuesta. None si ya hay otra abierta para lo mismo.
    #[allow(clippy::too_many_arguments)]
    pub fn pot_propose(
        &self,
        guild_id: u64,
        item: &str,
        target: Option<u64>,
        proposer: u64,
        price: i64,
        closes: f64,
    ) -> StoreResult<Option<i64>> {
        let g = guild_id.to_string();
        self.transaction(|tx| {
            if exists(
                tx.conn,
                "SELECT 1 FROM pot_proposals WHERE guild_id=? AND item=? AND status=?",
                params![g, item, OPEN],
            )? {
                return Ok(None);
            }
            exec(
                tx.conn,
                "INSERT INTO pot_proposals (guild_id, item, target_id, proposer, price, created, closes)
                 VALUES (?,?,?,?,?,?,?)",
                params![
                    g,
                    item,
                    target.map(|t| t.to_string()),
                    proposer.to_string(),
                    price,
                    self.stamp(),
                    closes
                ],
            )?;
            Ok(Some(tx.conn.last_insert_rowid()))
        })
    }

    pub fn pot_attach(&self, id: i64, channel: u64, message: u64) -> StoreResult<()> {
        self.write(
            "UPDATE pot_proposals SET channel_id=?, message_id=? WHERE id=?",
            params![channel.to_string(), message.to_string(), id],
        )?;
        Ok(())
    }

    /// Una propuesta que no se pudo publicar no puede quedar abierta.
    pub fn pot_discard(&self, id: i64) -> StoreResult<()> {
        self.write("DELETE FROM pot_proposals WHERE id=?", [id])?;
        Ok(())
    }

    pub fn pot_proposal(&self, id: i64) -> StoreResult<Option<Proposal>> {
        one(
            &*self.connection()?,
            "SELECT id, guild_id, item, target_id, proposer, price, channel_id, message_id,
             closes, status FROM pot_proposals WHERE id=?",
            [id],
            Proposal::read,
        )
    }

    pub fn pot_open(&self, guild_id: u64) -> StoreResult<Vec<Proposal>> {
        rows(
            &*self.connection()?,
            "SELECT id, guild_id, item, target_id, proposer, price, channel_id, message_id,
             closes, status FROM pot_proposals WHERE guild_id=? AND status=? ORDER BY id",
            params![guild_id.to_string(), OPEN],
            Proposal::read,
        )
    }

    /// Las abiertas cuyo plazo ya pasó, de todos los servidores.
    pub fn pot_due(&self, now: f64) -> StoreResult<Vec<Proposal>> {
        rows(
            &*self.connection()?,
            "SELECT id, guild_id, item, target_id, proposer, price, channel_id, message_id,
             closes, status FROM pot_proposals WHERE status=? AND closes<=? ORDER BY id",
            params![OPEN, now],
            Proposal::read,
        )
    }

    /// Guarda o cambia el voto. None si la propuesta ya no está abierta.
    pub fn pot_vote(
        &self,
        id: i64,
        user_id: u64,
        yes: bool,
        now: f64,
    ) -> StoreResult<Option<(i64, i64)>> {
        self.transaction(|tx| {
            let Some(p) = tx.pot_proposal(id)? else {
                return Ok(None);
            };
            if p.status != OPEN || p.closes <= now {
                return Ok(None);
            }
            exec(
                tx.conn,
                "INSERT INTO pot_votes (proposal_id, user_id, value) VALUES (?,?,?)
                 ON CONFLICT(proposal_id, user_id) DO UPDATE SET value=excluded.value",
                params![id, user_id.to_string(), i64::from(yes)],
            )?;
            Ok(Some(tx.pot_tally(id)?))
        })
    }

    /// (a favor, en contra)
    pub fn pot_tally(&self, id: i64) -> StoreResult<(i64, i64)> {
        Ok(one(
            &*self.connection()?,
            "SELECT COALESCE(SUM(value),0), COUNT(*)-COALESCE(SUM(value),0)
             FROM pot_votes WHERE proposal_id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .unwrap_or_default())
    }

    /// Cierra una propuesta abierta. false si otro trabajador ya la cerró.
    pub fn pot_finish(&self, id: i64, status: &str) -> StoreResult<bool> {
        Ok(self.write(
            "UPDATE pot_proposals SET status=? WHERE id=? AND status=?",
            params![status, id, OPEN],
        )? > 0)
    }

    /// Días en los que la persona llegó a la meta (cuántos mensajes hacían falta).
    pub fn goal_days(&self, guild_id: u64, user_id: u64, goal: i64) -> StoreResult<i64> {
        Ok(one(
            &*self.connection()?,
            "SELECT COUNT(*) FROM tegc_days WHERE guild_id=? AND user_id=? AND messages>=?",
            params![guild_id.to_string(), user_id.to_string(), goal],
            first,
        )?
        .unwrap_or(0))
    }

    /// Quien llegó a la meta algún día desde `since` (incluido).
    pub fn active_since(&self, guild_id: u64, since: &str, goal: i64) -> StoreResult<Vec<u64>> {
        rows(
            &*self.connection()?,
            "SELECT DISTINCT user_id FROM tegc_days WHERE guild_id=? AND day>=? AND messages>=?
             ORDER BY user_id",
            params![guild_id.to_string(), since, goal],
            |r| snowflake(r, 0),
        )
    }

    pub fn tegc_lost(&self, guild_id: u64, user_id: u64) -> StoreResult<Option<(i64, String)>> {
        one(
            &*self.connection()?,
            "SELECT streak, day FROM tegc_lost WHERE guild_id=? AND user_id=?",
            [guild_id.to_string(), user_id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    pub fn tegc_lost_set(
        &self,
        guild_id: u64,
        user_id: u64,
        streak: i64,
        day: &str,
    ) -> StoreResult<()> {
        self.write(
            "INSERT INTO tegc_lost (guild_id, user_id, streak, day) VALUES (?,?,?,?)
             ON CONFLICT(guild_id, user_id) DO UPDATE SET streak=excluded.streak, day=excluded.day",
            params![guild_id.to_string(), user_id.to_string(), streak, day],
        )?;
        Ok(())
    }

    pub fn tegc_lost_clear(&self, guild_id: u64, user_id: u64) -> StoreResult<()> {
        self.write(
            "DELETE FROM tegc_lost WHERE guild_id=? AND user_id=?",
            [guild_id.to_string(), user_id.to_string()],
        )?;
        Ok(())
    }

    /// Reserva el pago de un mensaje del starboard: una vez por mensaje y,
    /// por persona, una vez cada `cooldown` segundos. Sin reserva no se anota nada.
    pub fn starboard_claim(
        &self,
        guild_id: u64,
        message_id: u64,
        user_id: u64,
        cooldown: i64,
    ) -> StoreResult<bool> {
        let (g, m, u) = (
            guild_id.to_string(),
            message_id.to_string(),
            user_id.to_string(),
        );
        let since = TimeDelta::try_seconds(cooldown)
            .and_then(|d| self.time().checked_sub_signed(d))
            .map(isoformat)
            .ok_or(StoreError::Date)?;
        self.transaction(|tx| {
            if exists(
                tx.conn,
                "SELECT 1 FROM starboard_rewards WHERE guild_id=? AND message_id=?",
                [&g, &m],
            )? || exists(
                tx.conn,
                "SELECT 1 FROM starboard_rewards WHERE guild_id=? AND user_id=? AND created>?",
                [&g, &u, &since],
            )? {
                return Ok(false);
            }
            exec(
                tx.conn,
                "INSERT INTO starboard_rewards (guild_id, message_id, user_id, created) VALUES (?,?,?,?)",
                params![g, m, u, self.stamp()],
            )?;
            Ok(true)
        })
    }

    /// (tokens sin abrir, locks de caja sin usar)
    pub fn tokens(&self, guild_id: u64, user_id: u64) -> StoreResult<(i64, i64)> {
        Ok(one(
            &*self.connection()?,
            "SELECT count, locks FROM tokens WHERE guild_id=? AND user_id=?",
            [guild_id.to_string(), user_id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .unwrap_or_default())
    }

    pub fn token_add(
        &self,
        guild_id: u64,
        user_id: u64,
        tokens: i64,
        locks: i64,
    ) -> StoreResult<()> {
        let (g, u) = (guild_id.to_string(), user_id.to_string());
        self.transaction(|tx| {
            exec(tx.conn, "INSERT OR IGNORE INTO tokens (guild_id, user_id) VALUES (?,?)", [&g, &u])?;
            exec(
                tx.conn,
                "UPDATE tokens SET count=MAX(0,count+?), locks=MAX(0,locks+?) WHERE guild_id=? AND user_id=?",
                params![tokens, locks, g, u],
            )?;
            Ok(())
        })
    }

    /// Gasta un token para abrirlo. false si no tenía.
    pub fn token_open(&self, guild_id: u64, user_id: u64) -> StoreResult<bool> {
        Ok(self.write(
            "UPDATE tokens SET count=count-1, opened=opened+1
             WHERE guild_id=? AND user_id=? AND count>0",
            [guild_id.to_string(), user_id.to_string()],
        )? > 0)
    }

    /// Gasta un lock ganado en una caja. false si no tenía.
    pub fn token_lock_take(&self, guild_id: u64, user_id: u64) -> StoreResult<bool> {
        Ok(self.write(
            "UPDATE tokens SET locks=locks-1 WHERE guild_id=? AND user_id=? AND locks>0",
            [guild_id.to_string(), user_id.to_string()],
        )? > 0)
    }

    /// Un boleto más por un mensaje, hasta `cap` al día. false si ya llegó al tope.
    pub fn event_spin(
        &self,
        guild_id: u64,
        user_id: u64,
        day: &str,
        cap: i64,
    ) -> StoreResult<bool> {
        let (g, u) = (guild_id.to_string(), user_id.to_string());
        self.transaction(|tx| {
            exec(
                tx.conn,
                "INSERT OR IGNORE INTO event_tickets (guild_id, user_id, day) VALUES (?,?,?)",
                params![g, u, day],
            )?;
            Ok(exec(
                tx.conn,
                "UPDATE event_tickets SET messages=messages+1
                 WHERE guild_id=? AND user_id=? AND day=? AND messages<?",
                params![g, u, day, cap],
            )? > 0)
        })
    }

    /// Cuenta como boletos los mensajes de racha ya guardados entre dos días,
    /// sin tocar los días que ya tienen boletos. Devuelve las filas creadas.
    pub fn event_backfill(
        &self,
        guild_id: u64,
        from: &str,
        to: &str,
        cap: i64,
    ) -> StoreResult<usize> {
        self.write(
            "INSERT OR IGNORE INTO event_tickets (guild_id, user_id, day, messages)
             SELECT guild_id, user_id, day, MIN(messages, ?) FROM tegc_days
             WHERE guild_id=? AND day>=? AND day<=? AND messages>0",
            params![cap, guild_id.to_string(), from, to],
        )
    }

    /// Apunta quién invitó a quién. false si esa persona ya había entrado antes.
    pub fn event_join(&self, guild_id: u64, user_id: u64, inviter: u64) -> StoreResult<bool> {
        Ok(self.write(
            "INSERT OR IGNORE INTO event_invites (guild_id, user_id, inviter_id, joined) VALUES (?,?,?,?)",
            params![guild_id.to_string(), user_id.to_string(), inviter.to_string(), self.stamp()],
        )? > 0)
    }

    /// Invitaciones sin decidir: (invitado, quien invitó, entrada ISO).
    pub fn event_pending(&self, guild_id: u64) -> StoreResult<Vec<(u64, u64, String)>> {
        rows(
            &*self.connection()?,
            "SELECT user_id, inviter_id, joined FROM event_invites
             WHERE guild_id=? AND credited IS NULL ORDER BY joined",
            [guild_id.to_string()],
            |r| Ok((snowflake(r, 0)?, snowflake(r, 1)?, r.get(2)?)),
        )
    }

    /// Cuántas invitaciones de esta persona se acreditaron desde `since` (ISO).
    pub fn event_credited_since(
        &self,
        guild_id: u64,
        inviter: u64,
        since: &str,
    ) -> StoreResult<i64> {
        Ok(one(
            &*self.connection()?,
            "SELECT COUNT(*) FROM event_invites WHERE guild_id=? AND inviter_id=?
             AND credited IS NOT NULL AND credited<>'no' AND credited>=?",
            params![guild_id.to_string(), inviter.to_string(), since],
            first,
        )?
        .unwrap_or(0))
    }

    /// Decide una invitación: con `day` suma una invitación a quien invitó ese día;
    /// sin él la descarta para siempre.
    pub fn event_settle(
        &self,
        guild_id: u64,
        user_id: u64,
        inviter: u64,
        day: Option<&str>,
    ) -> StoreResult<()> {
        let g = guild_id.to_string();
        self.transaction(|tx| {
            let changed = exec(
                tx.conn,
                "UPDATE event_invites SET credited=? WHERE guild_id=? AND user_id=? AND credited IS NULL",
                params![day.map_or_else(|| "no".to_owned(), |_| self.stamp()), g, user_id.to_string()],
            )?;
            if let (1, Some(day)) = (changed, day) {
                let i = inviter.to_string();
                exec(
                    tx.conn,
                    "INSERT OR IGNORE INTO event_tickets (guild_id, user_id, day) VALUES (?,?,?)",
                    params![g, i, day],
                )?;
                exec(
                    tx.conn,
                    "UPDATE event_tickets SET invites=invites+1 WHERE guild_id=? AND user_id=? AND day=?",
                    params![g, i, day],
                )?;
            }
            Ok(())
        })
    }

    /// Boletos de cada persona entre dos días: mensajes + invitaciones × `weight`.
    pub fn event_totals(
        &self,
        guild_id: u64,
        from: &str,
        to: &str,
        weight: i64,
    ) -> StoreResult<Vec<(u64, i64)>> {
        rows(
            &*self.scan()?,
            "SELECT user_id, SUM(messages + invites * ?) FROM event_tickets
             WHERE guild_id=? AND day>=? AND day<=? GROUP BY user_id ORDER BY user_id",
            params![weight, guild_id.to_string(), from, to],
            |r| Ok((snowflake(r, 0)?, r.get(1)?)),
        )
    }

    pub fn event_user(
        &self,
        guild_id: u64,
        user_id: u64,
        from: &str,
        to: &str,
        weight: i64,
    ) -> StoreResult<i64> {
        Ok(one(
            &*self.connection()?,
            "SELECT COALESCE(SUM(messages + invites * ?),0) FROM event_tickets
             WHERE guild_id=? AND user_id=? AND day>=? AND day<=?",
            params![weight, guild_id.to_string(), user_id.to_string(), from, to],
            first,
        )?
        .unwrap_or(0))
    }

    pub fn event_draw(&self, guild_id: u64) -> StoreResult<Option<Draw>> {
        one(
            &*self.connection()?,
            "SELECT winner_id, tickets, total, excluded, drawn FROM event_draws WHERE guild_id=?",
            [guild_id.to_string()],
            Draw::read,
        )
    }

    pub fn event_set_draw(&self, guild_id: u64, draw: &Draw) -> StoreResult<()> {
        self.write(
            "INSERT INTO event_draws (guild_id, winner_id, tickets, total, excluded, drawn)
             VALUES (?,?,?,?,?,?)
             ON CONFLICT(guild_id) DO UPDATE SET winner_id=excluded.winner_id,
             tickets=excluded.tickets, total=excluded.total, excluded=excluded.excluded,
             drawn=excluded.drawn",
            params![
                guild_id.to_string(),
                draw.winner_id.map(|w| w.to_string()),
                draw.tickets,
                draw.total,
                draw.excluded,
                draw.drawn
            ],
        )?;
        Ok(())
    }
}
