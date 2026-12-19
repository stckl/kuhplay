//! Robuste Sperren für den Show-Betrieb.
//!
//! `Mutex::lock()` liefert einen Fehler, wenn ein anderer Thread beim
//! Halten der Sperre abgestürzt ist („vergiftet"). Mit `.unwrap()` würde
//! dann jeder weitere Zugriff die ganze App mitreißen – mitten in der Show.
//! Die Daten hinter unseren Sperren (Frame-Puffer, Uhren, Statistiken,
//! Voice-Listen) bleiben aber auch nach so einem Absturz gültig nutzbar;
//! deshalb arbeiten wir mit ihnen weiter, statt zu panicken.

use std::sync::{Mutex, MutexGuard};

/// `lock_safe()` = `lock()`, das eine vergiftete Sperre trotzdem öffnet.
pub trait LockExt<T: ?Sized> {
    /// Sperre holen; nach dem Absturz eines anderen Threads weiterarbeiten.
    fn lock_safe(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> LockExt<T> for Mutex<T> {
    fn lock_safe(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|poisoned| {
            tracing::warn!("Sperre nach Thread-Absturz wieder geöffnet");
            poisoned.into_inner()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn poisoned_lock_keeps_working() {
        let m = Arc::new(Mutex::new(5));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _g = m2.lock().unwrap();
            panic!("Absturz mit gehaltener Sperre");
        })
        .join();
        assert!(m.is_poisoned());
        *m.lock_safe() += 1;
        assert_eq!(*m.lock_safe(), 6);
    }
}
