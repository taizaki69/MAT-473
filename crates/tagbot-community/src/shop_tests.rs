//! Compras atómicas de test_points.py, incluidas carreras y fallos de SQLite.
use super::*;
use crate::tests::{G, OWNER, U, V, golden};
use std::{sync::Barrier, thread};
use tagbot_app::Config;

fn state(balance: i64) -> anyhow::Result<Arc<App>> {
    let mut config = Config::default();
    config.ai_admins.insert(OWNER);
    let s = App::memory(config)?;
    s.store.tegc_add(G, U, balance, "inicio")?;
    Ok(s)
}
fn order(key: &str) -> Order {
    Order {
        guild: G,
        buyer: U,
        item: item(key).unwrap(),
        person: Person { id: V, bot: false },
        title: String::new(),
        available: true,
        allowed: true,
        coin: Coin {
            text: "🪙".into(),
            emoji: json!({"name":"🪙"}),
            name: "TEGCpoints".into(),
        },
        roulette: false,
        payment: Payment::Coins,
    }
}
#[test]
fn test_buying_locks_shields_and_freedom() -> anyhow::Result<()> {
    let s = state(2000)?;
    let r = order("uwu").buy(&s)?;
    assert!(r.charged);
    assert_eq!(r.embed["title"], "✅ uwulock comprado");
    let lock = s.lock(G, V)?.unwrap();
    assert!(lock.bought && lock.mode == "uwu");
    let expires = lock.expires.unwrap();
    assert!((590..=600).contains(&(expires - Utc::now()).num_seconds()));
    order("uwu").buy(&s)?;
    assert_eq!(
        s.lock(G, V)?.unwrap().expires,
        Some(expires + TimeDelta::seconds(600))
    );
    let r = order("mock").buy(&s)?;
    assert!(
        !r.charged
            && r.embed["description"]
                .as_str()
                .unwrap()
                .contains("otro tipo de lock")
    );
    assert_eq!(s.store.tegc(G, U)?.balance, 800);
    s.store.tegc_add(G, V, 1750, "inicio")?;
    assert!(
        Order {
            buyer: V,
            ..order("libre")
        }
        .buy(&s)?
        .charged
    );
    assert!(s.lock(G, V)?.is_none());
    assert!(
        Order {
            buyer: V,
            ..order("escudo")
        }
        .buy(&s)?
        .charged
    );
    let r = order("mock").buy(&s)?;
    assert!(r.charged && r.embed["description"].as_str().unwrap().contains("escudo"));
    assert!(s.lock(G, V)?.is_none());
    assert_eq!(s.store.tegc(G, V)?.shields, 0);
    assert_eq!(s.store.tegc(G, U)?.balance, 300);
    Ok(())
}
#[test]
fn test_locks_that_cannot_be_bought() -> anyhow::Result<()> {
    let s = state(5000)?;
    let refused = |o: Order, why: &str| -> anyhow::Result<()> {
        let r = o.buy(&s)?;
        assert!(
            !r.charged && r.embed["description"].as_str().unwrap().contains(why),
            "{:?}",
            r.embed
        );
        Ok(())
    };
    refused(
        Order {
            person: Person {
                id: OWNER,
                bot: false,
            },
            ..order("uwu")
        },
        "admin principal",
    )?;
    refused(
        Order {
            person: Person { id: V, bot: true },
            ..order("uwu")
        },
        "bots",
    )?;
    s.put_lock(G, V, OWNER, None, "uwu", false)?;
    refused(order("uwu"), "admin")?;
    s.store.tegc_add(G, V, 1000, "inicio")?;
    refused(
        Order {
            buyer: V,
            ..order("libre")
        },
        "admin",
    )?;
    s.remove_lock(G, V)?;
    refused(
        Order {
            allowed: false,
            ..order("uwu")
        },
        "No te cobro",
    )?;
    refused(
        Order {
            available: false,
            ..order("uwu")
        },
        "no están disponibles",
    )?;
    refused(
        Order {
            buyer: 4242,
            ..order("uwu1h")
        },
        "cuesta",
    )?;
    assert_eq!(s.store.tegc(G, U)?.balance, 5000);
    Ok(())
}
#[test]
fn test_buying_protectors_boost_and_titles() -> anyhow::Result<()> {
    let s = state(5000)?;
    for _ in 0..3 {
        assert!(order("protector").buy(&s)?.charged)
    }
    assert!(
        order("protector").buy(&s)?.embed["description"]
            .as_str()
            .unwrap()
            .contains("máximo")
    );
    assert_eq!(s.store.tegc(G, U)?.freezes, 3);
    order("doble").buy(&s)?;
    assert!(s.store.tegc(G, U)?.boost_until > timestamp(Utc::now()) + 86000.);
    let title = Order {
        title: "El Rey Gato".into(),
        ..order("titulo")
    };
    assert!(title.buy(&s)?.charged);
    assert_eq!(s.store.tegc(G, U)?.title, "El Rey Gato");
    assert!(
        !Order {
            title: "x".repeat(60),
            ..title
        }
        .buy(&s)?
        .charged
    );
    assert_eq!(s.store.tegc(G, U)?.balance, 1700);
    Ok(())
}
#[test]
fn titles_match_discord_py() -> anyhow::Result<()> {
    let s = state(3000)?;
    for case in golden()["title"].as_array().unwrap() {
        s.store
            .tegc_set(G, U, &[("balance", &3000), ("title", &"")])?;
        let result = Order {
            title: case[0].as_str().unwrap().into(),
            ..order("titulo")
        }
        .buy(&s)?;
        assert_eq!(result.charged, case[1]);
        assert_eq!(result.embed, case[2]);
        assert_eq!(s.store.tegc(G, U)?.title, case[3]);
    }
    s.put_lock(G, U, OWNER, None, "mock", false)?;
    Order {
        title: "hola mundo".into(),
        ..order("titulo")
    }
    .buy(&s)?;
    assert_eq!(s.store.tegc(G, U)?.title, seal_short("hola mundo", "mock"));
    Ok(())
}
#[test]
fn test_failed_purchase_rolls_back_debit() -> anyhow::Result<()> {
    for (key, operation) in [
        ("escudo", "UPDATE OF shields ON tegc_points"),
        ("uwu", "INSERT ON uwu_locks"),
    ] {
        let s = state(2000)?;
        s.store.db().lock().execute_batch(&format!(
            "CREATE TRIGGER fail BEFORE {operation} BEGIN SELECT RAISE(ABORT,'fallo'); END;"
        ))?;
        assert!(order(key).buy(&s).is_err());
        assert_eq!(s.store.tegc(G, U)?.balance, 2000);
        assert_eq!(
            s.store
                .db()
                .lock()
                .query_row("SELECT COUNT(*) FROM tegc_log", [], |r| r.get::<_, i64>(0))?,
            1
        );
        assert!(s.lock(G, V)?.is_none() && s.store.uwu_locks(None)?.is_empty());
    }
    Ok(())
}
fn race(s: &Arc<App>, key: &'static str) -> usize {
    let barrier = Arc::new(Barrier::new(2));
    let jobs = [0, 1].map(|_| {
        let s = s.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            barrier.wait();
            order(key).buy(&s).unwrap().charged
        })
    });
    jobs.into_iter()
        .map(|j| usize::from(j.join().unwrap()))
        .sum()
}
#[test]
fn racing_purchases_observe_balance_limit_and_last_shield() -> anyhow::Result<()> {
    let s = state(600)?;
    assert_eq!(race(&s, "uwu"), 1);
    assert_eq!(s.store.tegc(G, U)?.balance, 0);
    assert!(s.lock(G, V)?.is_some());
    s.remove_lock(G, V)?;
    s.store.tegc_add(G, U, 3000, "inicio")?;
    s.store.tegc_set(G, U, &[("shields", &2)])?;
    assert_eq!(race(&s, "escudo"), 1);
    assert_eq!(s.store.tegc(G, U)?.shields, 3);
    s.store.tegc_set(G, V, &[("shields", &1)])?;
    assert_eq!(race(&s, "mock"), 2);
    assert_eq!(s.store.tegc(G, V)?.shields, 0);
    assert_eq!(s.uwu_mode(G, V), Some("mock"));
    assert_eq!(s.store.tegc(G, U)?.balance, 1250);
    Ok(())
}

#[test]
fn the_roulette_costs_half_and_sometimes_backfires() -> anyhow::Result<()> {
    let s = state(100_000)?;
    let (mut hit, mut back) = (0, 0);
    for _ in 0..40 {
        let r = Order {
            roulette: true,
            ..order("uwu")
        }
        .buy(&s)?;
        assert!(r.charged, "{:?}", r.embed);
        if s.lock(G, V)?.is_some() {
            hit += 1;
            assert_eq!(r.embed["title"], "✅ ¡Ruleta!");
            s.remove_lock(G, V)?;
        } else {
            back += 1;
            assert_eq!(r.embed["title"], "¡Te salió el tiro por la culata!");
            assert!(s.lock(G, U)?.is_some_and(|l| l.bought));
            s.remove_lock(G, U)?;
        }
    }
    // La probabilidad de que salga siempre lo mismo en 40 tiradas es 2⁻³⁹.
    assert!(hit > 0 && back > 0, "{hit} {back}");
    assert_eq!(s.store.tegc(G, U)?.balance, 100_000 - 40 * 300);
    Ok(())
}
#[test]
fn nobody_plays_the_roulette_for_free() -> anyhow::Result<()> {
    let s = state(10_000)?;
    let refused = |o: Order, why: &str| -> anyhow::Result<()> {
        let r = o.buy(&s)?;
        assert!(
            !r.charged && r.embed["description"].as_str().unwrap().contains(why),
            "{:?}",
            r.embed
        );
        Ok(())
    };
    // Con un lock puesto, que le tocara a quien compra se rechazaría sin cobrar.
    s.put_lock(G, U, OWNER, None, "mock", true)?;
    refused(
        Order {
            roulette: true,
            ..order("uwu")
        },
        "Con un lock puesto",
    )?;
    s.remove_lock(G, U)?;
    s.store.tegc_add(G, OWNER, 10_000, "inicio")?;
    refused(
        Order {
            roulette: true,
            buyer: OWNER,
            ..order("uwu")
        },
        "admin principal",
    )?;
    refused(
        Order {
            roulette: true,
            ..order("escudo")
        },
        "solo es para locks",
    )?;
    assert_eq!(s.store.tegc(G, U)?.balance, 10_000);
    Ok(())
}
#[test]
fn a_backfire_does_not_use_your_own_shield() -> anyhow::Result<()> {
    let s = state(100_000)?;
    s.store.tegc_set(G, U, &[("shields", &1)])?;
    for _ in 0..60 {
        Order {
            roulette: true,
            ..order("uwu")
        }
        .buy(&s)?;
        if s.lock(G, U)?.is_some() {
            assert_eq!(s.store.tegc(G, U)?.shields, 1);
            return Ok(());
        }
        s.remove_lock(G, V)?;
    }
    panic!("la ruleta nunca le tocó a quien compra");
}
#[test]
fn sales_halve_every_price() -> anyhow::Result<()> {
    let s = state(5000)?;
    s.store.pot_sale(G, timestamp(Utc::now()) + 3600.)?;
    assert!(order("escudo").buy(&s)?.charged);
    assert_eq!(s.store.tegc(G, U)?.balance, 5000 - 375);
    assert!(
        Order {
            roulette: true,
            ..order("uwu1h")
        }
        .buy(&s)?
        .charged
    );
    assert_eq!(s.store.tegc(G, U)?.balance, 5000 - 375 - 625);
    Ok(())
}
#[test]
fn box_locks_are_spent_instead_of_points() -> anyhow::Result<()> {
    let s = state(0)?;
    s.store.token_add(G, U, 0, 1)?;
    let boxed = || Order {
        payment: Payment::BoxLock,
        ..order("uwu")
    };
    let r = boxed().buy(&s)?;
    assert!(r.charged, "{:?}", r.embed);
    assert_eq!(r.embed["title"], "✅ uwulock de caja");
    assert!(s.lock(G, V)?.is_some());
    assert_eq!(s.store.tokens(G, U)?, (0, 0));
    s.remove_lock(G, V)?;
    let r = boxed().buy(&s)?;
    assert!(!r.charged && r.embed["description"] == "Ya no te quedan locks de caja.");
    Ok(())
}
