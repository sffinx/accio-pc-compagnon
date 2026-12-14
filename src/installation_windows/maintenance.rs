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
    // La réservation native couvre aussi le temps entre l'ouverture du flux et le signal du service.
    natif: Option<(std::path::PathBuf, File)>,
}

impl Reservation {
    pub(super) fn couvre(&self, arguments: &[std::ffi::OsString]) -> bool {
        let natifs: Vec<_> = arguments.windows(2).filter(|a| a[0] == "--natif").collect();
        let historique = arguments.iter().any(|a| a == "--coordination-diffusion-v1");
        match natifs.as_slice() {
            [] => historique && !arguments.iter().any(|a| a == "--natif"),
            [n] => {
                !historique
                    && self
                        .natif
                        .as_ref()
                        .is_some_and(|(p, _)| p == Path::new(&n[1]))
            }
            _ => false,
        }
    }
}

pub fn reserver(donnees_moteur: &Path) -> Result<Option<Reservation>, String> {
    super::fichiers::ordinaire(donnees_moteur, true)?;
    let Some(fichier) = ouvrir(&donnees_moteur.join(FICHIER))? else {
        return Ok(None);
    };
    Ok(Some(Reservation {
        _fichier: fichier,
        natif: None,
    }))
}

/// Le moteur conserve ce fichier de Display::open jusqu'au retour de Display::drop.
/// Le mode de partage exclusif interdit une entrée concurrente, y compris avant le
/// premier événement de session ou si le service a raté cet événement.
pub fn reserver_natif(donnees_moteur: &Path) -> Result<Option<Reservation>, String> {
    let Some(mut reservation) = reserver(donnees_moteur)? else {
        return Ok(None);
    };
    let profil = donnees_moteur.join("Punktfunk");
    // Sans session Windows, le service peut ne jamais avoir initialisé le profil.
    // Ne jamais créer un répertoire vide, il masquerait les associations à reprendre.
    if !super::socle::existe(&profil)? {
        crate::service::preparer_natif(&donnees_moteur.join("identifiants.dpapi"), &profil)
            .map_err(|e| format!("Préparation du profil avant maintenance : {e}"))?;
    }
    super::fichiers::ordinaire(&profil, true).map_err(|e| format!("Profil natif : {e}"))?;
    let Some(lease) = ouvrir(&profil.join("accio-session.lock"))? else {
        return Ok(None);
    };
    reservation.natif = Some((profil, lease));
    Ok(Some(reservation))
}

fn ouvrir(chemin: &Path) -> Result<Option<File>, String> {
    match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(chemin)
    {
        Ok(f) => {
            use std::os::windows::fs::MetadataExt;
            let meta = f
                .metadata()
                .map_err(|e| format!("État du verrou de diffusion : {e}"))?;
            if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() != 0 {
                return Err("Verrou de diffusion non reconnu.".into());
            }
            Ok(Some(f))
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
    fn exclure_le_debut_natif_avant_le_signal_et_cibler_le_bon_profil() {
        let racine =
            std::env::temp_dir().join(format!("accio-natif-verrou-{}", std::process::id()));
        let profil = racine.join("Punktfunk");
        std::fs::create_dir_all(&profil).expect("profil");
        let flux = || {
            OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(profil.join("accio-session.lock"))
        };
        let session = flux().expect("session");
        session.try_lock().expect("verrou moteur");
        assert!(reserver_natif(&racine).expect("contrôle").is_none());
        drop(session);
        let reservation = reserver_natif(&racine).expect("contrôle").expect("libre");
        assert!(reservation.couvre(&["--natif".into(), profil.clone().into()]));
        assert!(!reservation.couvre(&["--natif".into(), racine.clone().into()]));
        assert!(!reservation.couvre(&["--natif".into()]));
        assert!(flux().is_err());
        drop(reservation);
        drop(flux().expect("reprise"));
        std::fs::remove_dir_all(racine).expect("nettoyage");
    }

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
