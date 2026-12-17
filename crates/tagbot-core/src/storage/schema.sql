
            CREATE TABLE IF NOT EXISTS tags (
                id TEXT PRIMARY KEY,
                guild_id TEXT NOT NULL,
                name TEXT NOT NULL,
                name_key TEXT NOT NULL,
                content TEXT NOT NULL DEFAULT '',
                owner_id TEXT NOT NULL,
                alias_of TEXT REFERENCES tags(id) ON DELETE RESTRICT,
                created TEXT NOT NULL,
                edited TEXT,
                last_used TEXT,
                uses INTEGER NOT NULL DEFAULT 0,
                locked INTEGER NOT NULL DEFAULT 0,
                nsfw INTEGER NOT NULL DEFAULT 0,
                imported INTEGER NOT NULL DEFAULT 0,
                source_id TEXT,
                source_json TEXT NOT NULL DEFAULT '{}',
                UNIQUE(guild_id, name_key)
            );
            CREATE INDEX IF NOT EXISTS tags_guild_source ON tags(guild_id, source_id);
            -- Contar alias y comprobar la clave foránea al borrar recorrían toda la tabla.
            CREATE INDEX IF NOT EXISTS tags_alias ON tags(alias_of);
            CREATE TABLE IF NOT EXISTS tag_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
                content TEXT NOT NULL,
                editor_id TEXT NOT NULL,
                saved TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS tag_history_tag ON tag_history(tag_id, id);
            CREATE TABLE IF NOT EXISTS tag_trash (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                guild_id TEXT NOT NULL,
                tag_id TEXT NOT NULL,
                name TEXT NOT NULL,
                name_key TEXT NOT NULL,
                content TEXT NOT NULL,
                owner_id TEXT NOT NULL,
                alias_of TEXT,
                created TEXT NOT NULL,
                edited TEXT,
                last_used TEXT,
                uses INTEGER NOT NULL,
                locked INTEGER NOT NULL,
                nsfw INTEGER NOT NULL,
                imported INTEGER NOT NULL,
                source_id TEXT,
                source_json TEXT NOT NULL,
                deleted TEXT NOT NULL,
                deleted_by TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS tag_trash_guild ON tag_trash(guild_id, name_key, id);
            CREATE TABLE IF NOT EXISTS chat_usage (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                day TEXT NOT NULL,
                requests INTEGER NOT NULL DEFAULT 0,
                searches INTEGER NOT NULL DEFAULT 0,
                tokens INTEGER NOT NULL DEFAULT 0,
                cost REAL NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id, day)
            );
            CREATE TABLE IF NOT EXISTS chat_memory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                created TEXT NOT NULL,
                question TEXT NOT NULL,
                answer TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS chat_memory_user ON chat_memory(guild_id, user_id, id);
            CREATE TABLE IF NOT EXISTS chat_messages (
                message_id TEXT PRIMARY KEY,
                text TEXT NOT NULL,
                created TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS chat_facts (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                fact TEXT NOT NULL,
                created TEXT NOT NULL,
                PRIMARY KEY (guild_id, user_id, fact)
            );
            CREATE TABLE IF NOT EXISTS guild_settings (
                guild_id TEXT NOT NULL,
                key TEXT NOT NULL,
                value TEXT NOT NULL,
                PRIMARY KEY (guild_id, key)
            );
            -- Sin clave foránea a propósito: al borrar un tag sus votos esperan en la papelera
            -- (se recuperan con undelete) y el ranking ignora los de tags que ya no existen.
            CREATE TABLE IF NOT EXISTS tag_votes (
                tag_id TEXT NOT NULL,
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                value INTEGER NOT NULL CHECK (value IN (-1, 1)),
                created TEXT NOT NULL,
                PRIMARY KEY (tag_id, user_id)
            );
            CREATE INDEX IF NOT EXISTS tag_votes_guild ON tag_votes(guild_id, tag_id);
            CREATE TABLE IF NOT EXISTS image_usage (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                day TEXT NOT NULL,
                images INTEGER NOT NULL DEFAULT 0,
                describes INTEGER NOT NULL DEFAULT 0,
                cost REAL NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id, day)
            );
            CREATE TABLE IF NOT EXISTS guess_scores (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                correct INTEGER NOT NULL DEFAULT 0,
                total INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id)
            );
            CREATE TABLE IF NOT EXISTS tag_variables (
                tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
                scope TEXT NOT NULL,
                scope_id TEXT NOT NULL,
                name TEXT NOT NULL,
                value TEXT NOT NULL,
                PRIMARY KEY (tag_id, scope, scope_id, name)
            );
            -- Datos del propio bot que no son de ningún servidor (IDs del agente de ,agent).
            CREATE TABLE IF NOT EXISTS bot_state (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            -- ,agent: la sesión (contenedor y conversación) de cada persona en cada servidor.
            CREATE TABLE IF NOT EXISTS agent_sessions (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                created TEXT NOT NULL,
                last_used TEXT NOT NULL,
                cost REAL NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id)
            );
            CREATE TABLE IF NOT EXISTS agent_usage (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                day TEXT NOT NULL,
                runs INTEGER NOT NULL DEFAULT 0,
                cost REAL NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id, day)
            );
            -- Personas sin acceso a la IA en ningún servidor (,aiban).
            CREATE TABLE IF NOT EXISTS ai_bans (
                user_id TEXT PRIMARY KEY,
                banned_by TEXT NOT NULL,
                reason TEXT NOT NULL DEFAULT '',
                created TEXT NOT NULL
            );
            -- Admins del bot que nombra un admin de AI_ADMIN_IDS (,admin add); pueden ,uwulock.
            CREATE TABLE IF NOT EXISTS bot_admins (
                user_id TEXT PRIMARY KEY,
                added_by TEXT NOT NULL,
                created TEXT NOT NULL
            );
            -- ,uwulock: todo lo que escribe la persona en el servidor sale en uwu.
            -- expires vacío = hasta ,uwuunlock.
            CREATE TABLE IF NOT EXISTS uwu_locks (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                locked_by TEXT NOT NULL,
                created TEXT NOT NULL,
                expires TEXT,
                PRIMARY KEY (guild_id, user_id)
            );
            -- TEGCpoints y rachas, por servidor (points.py).
            CREATE TABLE IF NOT EXISTS tegc_points (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                balance INTEGER NOT NULL DEFAULT 0,
                earned INTEGER NOT NULL DEFAULT 0,
                streak INTEGER NOT NULL DEFAULT 0,
                best INTEGER NOT NULL DEFAULT 0,
                last_day TEXT,
                freezes INTEGER NOT NULL DEFAULT 0,
                shields INTEGER NOT NULL DEFAULT 0,
                title TEXT NOT NULL DEFAULT '',
                boost_until REAL NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id)
            );
            -- Mensajes que cuentan para la meta del día (y los puntos que dieron).
            CREATE TABLE IF NOT EXISTS tegc_days (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                day TEXT NOT NULL,
                messages INTEGER NOT NULL DEFAULT 0,
                points INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id, day)
            );
            -- Cada movimiento de puntos, por si hay que revisar algo.
            CREATE TABLE IF NOT EXISTS tegc_log (
                id INTEGER PRIMARY KEY,
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                delta INTEGER NOT NULL,
                reason TEXT NOT NULL,
                created TEXT NOT NULL
            );
            -- Bote común (KHCOIN) de cada servidor y lo que se compró con él.
            -- sale_until y star_until son segundos Unix, como boost_until.
            CREATE TABLE IF NOT EXISTS pot (
                guild_id TEXT PRIMARY KEY,
                balance INTEGER NOT NULL DEFAULT 0,
                sale_until REAL NOT NULL DEFAULT 0,
                star_id TEXT,
                star_until REAL NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS pot_log (
                id INTEGER PRIMARY KEY,
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                delta INTEGER NOT NULL,
                reason TEXT NOT NULL,
                created TEXT NOT NULL
            );
            -- Propuestas de compra del bote y sus votos (status: open, passed, failed, poor).
            CREATE TABLE IF NOT EXISTS pot_proposals (
                id INTEGER PRIMARY KEY,
                guild_id TEXT NOT NULL,
                item TEXT NOT NULL,
                target_id TEXT,
                proposer TEXT NOT NULL,
                price INTEGER NOT NULL,
                channel_id TEXT,
                message_id TEXT,
                created TEXT NOT NULL,
                closes REAL NOT NULL,
                status TEXT NOT NULL DEFAULT 'open'
            );
            CREATE INDEX IF NOT EXISTS pot_proposals_open ON pot_proposals(status, closes);
            CREATE TABLE IF NOT EXISTS pot_votes (
                proposal_id INTEGER NOT NULL REFERENCES pot_proposals(id) ON DELETE CASCADE,
                user_id TEXT NOT NULL,
                value INTEGER NOT NULL,
                PRIMARY KEY (proposal_id, user_id)
            );
            -- La última racha rota de cada persona, para «racha salvada».
            CREATE TABLE IF NOT EXISTS tegc_lost (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                streak INTEGER NOT NULL,
                day TEXT NOT NULL,
                PRIMARY KEY (guild_id, user_id)
            );
            -- Mensajes que llegaron al starboard y ya se pagaron.
            CREATE TABLE IF NOT EXISTS starboard_rewards (
                guild_id TEXT NOT NULL,
                message_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                created TEXT NOT NULL,
                PRIMARY KEY (guild_id, message_id)
            );
            CREATE INDEX IF NOT EXISTS starboard_rewards_user
                ON starboard_rewards(guild_id, user_id, created);
            -- Tokens sin abrir y locks ganados en una caja que aún no se han usado.
            CREATE TABLE IF NOT EXISTS tokens (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                count INTEGER NOT NULL DEFAULT 0,
                opened INTEGER NOT NULL DEFAULT 0,
                locks INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id)
            );
            -- Evento del token: boletos por día (mensajes) y por invitación acreditada.
            CREATE TABLE IF NOT EXISTS event_tickets (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                day TEXT NOT NULL,
                messages INTEGER NOT NULL DEFAULT 0,
                invites INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (guild_id, user_id, day)
            );
            -- Quién invitó a quién. Una persona solo cuenta una vez aunque vuelva a entrar.
            CREATE TABLE IF NOT EXISTS event_invites (
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                inviter_id TEXT NOT NULL,
                joined TEXT NOT NULL,
                credited TEXT,
                PRIMARY KEY (guild_id, user_id)
            );
            -- El sorteo: ganador vigente y quienes quedaron fuera al verificar.
            CREATE TABLE IF NOT EXISTS event_draws (
                guild_id TEXT PRIMARY KEY,
                winner_id TEXT,
                tickets INTEGER NOT NULL DEFAULT 0,
                total INTEGER NOT NULL DEFAULT 0,
                excluded TEXT NOT NULL DEFAULT '',
                drawn TEXT
            );
            -- Respuestas de ,agent (responder a una sigue la conversación con el agente).
            CREATE TABLE IF NOT EXISTS agent_messages (
                message_id TEXT PRIMARY KEY,
                guild_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                created TEXT NOT NULL
            );
