//! Rankings y paginación de tagbot/ranking.py.
use crate::{
    arg, blocking, guild, menu,
    points::{coin, live_streak, points, today},
    reply_view, space, titled,
};
use parking_lot::Mutex;
use std::{cmp::Reverse, sync::Arc};
use tagbot_app::{App, app, display_name};
use tagbot_core::StoreResult;
use tagbot_discord::{
    Context, Out, Result, json,
    messages::{code, failure},
    ui::{row, select},
};

const PAGE_SIZE: usize = 10;
const LIMIT: i64 = 200;

struct Board {
    key: &'static str,
    emoji: &'static str,
    title: &'static str,
    empty: &'static str,
    words: &'static [&'static str],
}
const BOARDS: &[Board] = &[
    Board {
        key: "rachas",
        emoji: "🔥",
        title: "Rachas",
        empty: "Nadie tiene racha todavía.",
        words: &["racha"],
    },
    Board {
        key: "puntos",
        emoji: "",
        title: "TEGCpoints",
        empty: "Nadie tiene TEGCpoints todavía.",
        words: &["tp", "points"],
    },
    Board {
        key: "tags",
        emoji: "🏷️",
        title: "Tags más usados",
        empty: "Todavía no se ha usado ningún tag.",
        words: &["tag", "usados"],
    },
    Board {
        key: "votados",
        emoji: "⬆️",
        title: "Tags mejor votados",
        empty: "Todavía no hay tags votados.",
        words: &["mejores"],
    },
    Board {
        key: "peores",
        emoji: "⬇️",
        title: "Tags peor votados",
        empty: "Todavía no hay tags votados.",
        words: &["worst"],
    },
    Board {
        key: "guess",
        emoji: "🎲",
        title: "Aciertos en ,guess",
        empty: "Todavía nadie ha jugado.",
        words: &["juego", "aciertos"],
    },
];
fn boards(state: &App) -> impl Iterator<Item = &'static Board> {
    BOARDS
        .iter()
        .filter(|b| b.key != "guess" || state.config.guess_user_id.is_some())
}

fn rows(state: &App, g: u64, key: &str, nsfw: bool) -> StoreResult<Vec<String>> {
    let store = &state.store;
    Ok(match key {
        "rachas" | "puntos" => {
            let day = today();
            // La persona de la semana del bote lleva una estrella en los dos rankings.
            let pot = store.pot(g)?;
            let star = pot
                .star_id
                .filter(|_| pot.star_until > crate::points::timestamp(chrono::Utc::now()));
            let mark = |u: u64| if star == Some(u) { " 🌟" } else { "" };
            let mut found = vec![];
            for p in store.tegc_all(g)? {
                let score = if key == "rachas" {
                    live_streak(&p, day)?
                } else {
                    p.balance
                };
                if score > 0 {
                    found.push((score, p))
                }
            }
            found.sort_by_key(|x| Reverse(x.0));
            found
                .into_iter()
                .map(|(score, p)| {
                    if key == "puntos" {
                        return format!("<@{}>{} · {}", p.user_id, mark(p.user_id), points(score));
                    }
                    let mut line = format!(
                        "<@{}>{} · {score} día{}",
                        p.user_id,
                        mark(p.user_id),
                        if score == 1 { "" } else { "s" }
                    );
                    if !p.title.is_empty() {
                        line.push_str(&format!(" · «{}»", p.title))
                    }
                    line
                })
                .collect()
        }
        "tags" => store
            .top(g, LIMIT)?
            .into_iter()
            .map(|t| {
                format!(
                    "{} · {} uso{}",
                    display_name(&t.name),
                    points(t.uses),
                    if t.uses == 1 { "" } else { "s" }
                )
            })
            .collect(),
        "guess" => store
            .guess_top(g, LIMIT)?
            .into_iter()
            .map(|r| {
                let percent = (100. * r.correct as f64 / r.total as f64).round_ties_even() as i64;
                format!("<@{}> · {}/{} ({percent} %)", r.user_id, r.correct, r.total)
            })
            .collect(),
        _ => store
            .vote_ranking(g, key == "peores", nsfw)?
            .into_iter()
            .map(|r| format!("{} · {}", display_name(&r.name), r.note))
            .collect(),
    })
}

#[derive(Clone)]
struct Top {
    board: &'static Board,
    page: usize,
    rows: Arc<[String]>,
}
impl Top {
    async fn open(ctx: &Context, text: &str) -> Result<Self> {
        let g = guild(ctx)?;
        let word = text.trim_matches(space).to_lowercase();
        let board = boards(app(ctx)?)
            .find(|b| b.key == word || b.words.contains(&word.as_str()))
            .unwrap_or(&BOARDS[0]);
        let nsfw = ctx
            .bot
            .cache()
            .guild(g)
            .is_some_and(|x| x.is_nsfw(ctx.channel_id()));
        let rows = blocking(ctx, move |s| rows(s, g, board.key, nsfw)).await?;
        Ok(Self {
            board,
            page: 0,
            rows: rows.into(),
        })
    }
    fn pages(&self) -> usize {
        self.rows.len().div_ceil(PAGE_SIZE).max(1)
    }
    fn render(&self, ctx: &Context) -> Result<Out> {
        let money = coin(&ctx.bot, guild(ctx)?);
        let mut menu=select("top:board",boards(app(ctx)?).map(|b|{
            let icon=if b.key=="puntos"{money.emoji.clone()}else{json!({"name":b.emoji})};
            let label=if b.key=="puntos"{money.name.as_str()}else{b.title};
            json!({"label":label,"value":b.key,"emoji":icon,"default":b.key==self.board.key})
        }).collect());
        menu["placeholder"] = json!("Elige un ranking…");
        let mut controls = vec![row(vec![menu])];
        let text = self
            .rows
            .iter()
            .enumerate()
            .skip(self.page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|(n, s)| format!("{}. {s}", n + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let icon = if self.board.key == "puntos" {
            &money.text
        } else {
            self.board.emoji
        };
        // El ranking de puntos lleva el nombre de la moneda de este servidor.
        let (title, empty) = if self.board.key == "puntos" {
            (
                money.name.clone(),
                format!("Nadie tiene {} todavía.", money.name),
            )
        } else {
            (self.board.title.to_owned(), self.board.empty.to_owned())
        };
        let mut embed = titled(
            &format!("{icon} {title}"),
            if text.is_empty() { &empty } else { &text },
        );
        if self.pages() > 1 {
            embed["footer"] = json!({"text":format!("Página {}/{}",self.page+1,self.pages())});
            controls.push(row(vec![
                json!({"type":2,"style":2,"custom_id":"top:previous","emoji":{"name":"◀️"},"disabled":self.page==0}),
                json!({"type":2,"style":2,"custom_id":"top:next","emoji":{"name":"▶️"},"disabled":self.page+1>=self.pages()})
            ]));
        }
        Ok(Out::embed(embed).components(controls))
    }
}
pub(crate) async fn top(ctx: Context) -> Result {
    let page = Top::open(&ctx, arg(&ctx, "ranking")).await?;
    let out = page.render(&ctx)?;
    let model = Arc::new(Mutex::new(page));
    let cmd = code(&format!("{}top", ctx.bot.prefix()));
    let mut view = menu(
        &ctx,
        format!("Este ranking lo abrió otra persona. Abre el tuyo con {cmd}."),
    )
    .on_error(|c, e| async move {
        tracing::error!(%e,"Error en ,top");
        c.send_ephemeral(failure("No se pudo abrir ese ranking.", None))
            .await;
        Ok(())
    });
    for key in ["top:board", "top:previous", "top:next"] {
        let model = model.clone();
        view = view.item(key, move |c| {
            let model = model.clone();
            async move {
                let mut next = model.lock().clone();
                match key {
                    "top:previous" => next.page = next.page.saturating_sub(1),
                    "top:next" => next.page = (next.page + 1).min(next.pages() - 1),
                    _ => {
                        next = Top::open(
                            &c,
                            c.values()
                                .first()
                                .and_then(|x| x.as_str())
                                .unwrap_or_default(),
                        )
                        .await?
                    }
                }
                c.update(next.render(&c)?).await?;
                *model.lock() = next;
                Ok(())
            }
        });
    }
    reply_view(&ctx, out, view).await
}
