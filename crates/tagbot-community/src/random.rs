//! Azar del sistema para sorteos, ruleta y tokens. No es el random.Random de Python:
//! aquí nadie tiene que poder predecir ni repetir la tirada.

/// Un número uniforme en 0..n. None si n es 0 o el sistema no da azar.
pub(crate) fn below(n: u64) -> Option<u64> {
    if n == 0 {
        return None;
    }
    // Rechazo para que todos los valores tengan la misma probabilidad.
    let zone = u64::MAX - u64::MAX % n;
    for _ in 0..64 {
        let x = getrandom::u64().ok()?;
        if x < zone {
            return Some(x % n);
        }
    }
    None
}

/// Probabilidad de 1 entre n. Sin azar del sistema nunca sale.
pub(crate) fn one_in(n: u64) -> bool {
    below(n) == Some(0)
}

/// Cara o cruz. Sin azar del sistema, None: quien llama decide no seguir.
pub(crate) fn coin_flip() -> Option<bool> {
    below(2).map(|x| x == 1)
}
