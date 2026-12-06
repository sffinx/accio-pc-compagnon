//! Exclusion entre une bascule de version et les sessions de diffusion.
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;
use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

const FICHIER: &str = "diffusion.lock";

/// Seule la réservation exclusive peut créer cette preuve.
pub struct Reservation {
    _fichier: File,
}

pub fn reserver(donnees_moteur: &Path) -> Result<Option<Reservation>, String> {
    super::fichiers::ordinaire(donnees_moteur, true)?;
    let chemin = donnees_moteur.join(FICHIER);
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&chemin)
    {
        Ok(f) => {
            use std::os::windows::fs::MetadataExt;
            let meta = f
                .metadata()
                .map_err(|e| format!("État du verrou de diffusion : {e}"))?;
            if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() != 0 {
                return Err("Verrou de diffusion non reconnu.".into());
            }
            Ok(Some(Reservation { _fichier: f }))
        }
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) => Ok(None),
        Err(e) => Err(format!("Réservation de la diffusion : {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
    #[test]
    fn attendre_toutes_les_sessions_et_refuser_une_reprise_pendant_la_bascule() {
        let racine = std::env::temp_dir().join(format!("accio-verrou-flux-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier");
        let essai = || reserver(&racine).expect("réservation");
        let actif = essai().expect("réservé");
        let flux = || {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0)
                .open(racine.join(FICHIER))
        };
        assert!(flux().is_err());
        assert!(essai().is_none());
        drop(actif);
        let premier = flux().expect("lancement");
        let second = flux().expect("reprise");
        assert!(essai().is_none());
        drop(premier);
        assert!(essai().is_none());
        drop(second);
        assert!(essai().is_some());
        std::fs::remove_file(racine.join(FICHIER)).expect("retrait du verrou");
        std::fs::remove_dir(racine).expect("nettoyage");
    }
}
