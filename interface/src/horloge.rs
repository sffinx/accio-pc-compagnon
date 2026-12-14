//! Heure du système et conversion en heure locale (fuseau et heure d'été de Windows).

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::textes::DateLocale;

thread_local! {
    // Heure figée pour les images de contrôle et les essais
    static FIGEE: Cell<Option<u64>> = const { Cell::new(None) };
}

pub fn figer(secondes: Option<u64>) {
    FIGEE.with(|f| f.set(secondes));
}

pub fn maintenant() -> u64 {
    FIGEE.with(|f| f.get()).unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    })
}

#[cfg(windows)]
pub fn locale(secondes: u64) -> DateLocale {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let t = (secondes + 11_644_473_600) * 10_000_000;
    let ft = FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut loc = SYSTEMTIME::default();
    // SAFETY : pointeurs vers des structures locales valides
    let ok = unsafe {
        FileTimeToSystemTime(&ft, &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_ok()
    };
    if !ok {
        return DateLocale::universelle(secondes);
    }
    DateLocale {
        annee: loc.wYear as i32,
        mois: loc.wMonth as u32,
        jour: loc.wDay as u32,
        heure: loc.wHour as u32,
        minute: loc.wMinute as u32,
    }
}

// macOS et Linux : à brancher sur le fuseau du système avec ces hôtes
#[cfg(not(windows))]
pub fn locale(secondes: u64) -> DateLocale {
    DateLocale::universelle(secondes)
}
