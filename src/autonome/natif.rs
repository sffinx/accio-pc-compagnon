//! Raccordement natif du profil autonome. Écran du compte tel quel, sans opération système.
use crate::{coeur, collage, config_moteur, dossiers, moteur};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) fn preparer(racine: &Path, ancien: &Path) -> Result<(), String> {
    let destination = racine.join("Natif");
    if destination.try_exists().map_err(|e| e.to_string())? {
        return dossiers::proteger_compte(&destination);
    }
    let etat = ancien.join(config_moteur::FICHIER_ETAT);
    let source = if etat.try_exists().map_err(|e| e.to_string())? {
        dossiers::proteger_compte(ancien)?;
        crate::installation_windows::fichiers::ordinaire(&etat, false)?;
        crate::mises_a_jour::lire_borne(&etat, 8 * 1024 * 1024)?
    } else {
        for nom in [config_moteur::CERTIFICAT, config_moteur::CLE] {
            if ancien.join(nom).try_exists().map_err(|e| e.to_string())? {
                return Err("Identité du compte présente sans registre des appareils.".into());
            }
        }
        br#"{"root":{"named_devices":[]}}"#.to_vec()
    };
    moteur::migration_native::initialiser_compte(&destination, &source).map(|_| ())
}

pub(super) fn commande(moteur: &Path, dossier: &Path, base: u16) -> Result<Command, String> {
    let materiel = crate::materiel::detecter()?;
    let moniteur = materiel
        .ecrans
        .iter()
        .find(|e| e.principal)
        .ok_or("Écran principal du compte indisponible.")?;
    Ok(commande_pour(moteur, dossier, base, &moniteur.nom_systeme))
}

fn commande_pour(moteur: &Path, dossier: &Path, base: u16, moniteur: &str) -> Command {
    let mut commande = Command::new(moteur.join("punktfunk-host.exe"));
    commande.args([
        "serve",
        "--mgmt-bind",
        &format!("127.0.0.1:{}", base + 1),
        "--native-port",
        &(base + 9).to_string(),
    ]);
    // Aucun paramètre natif hérité, surtout aucun assistant d'écran lancé avec élévation.
    for (cle, _) in std::env::vars_os() {
        let nom = cle.to_string_lossy().to_ascii_uppercase();
        if nom.starts_with("PUNKTFUNK_") || nom.starts_with("ACCIO_") {
            commande.env_remove(cle);
        }
    }
    commande
        .envs([
            ("ACCIO_EMBEDDED", "1"),
            ("PUNKTFUNK_CAPTURE_CONTEXT", "current-user"),
            ("PUNKTFUNK_CAPTURE_MONITOR", moniteur),
            ("PUNKTFUNK_NO_VIRTUAL_MOUSE", "1"),
            ("PUNKTFUNK_NO_AUDIO_MINT", "1"),
            ("PUNKTFUNK_NO_MIC_INSTALL", "1"),
            ("PUNKTFUNK_PAD_AUDIO", "0"),
            ("PUNKTFUNK_AUDIO_OUTPUT_MODE", "follow_default"),
            ("PUNKTFUNK_SOURCE", "virtual"),
        ])
        .envs(crate::moteur::natif::ENCODAGE)
        .env("PUNKTFUNK_CONFIG_DIR", dossier);
    commande
}

pub(super) fn canal(
    coeur: &Arc<coeur::Coeur>,
    enfant: &mut Child,
    racine: &Path,
    ancien: &Path,
    base: u16,
) -> Result<collage::HoteService, String> {
    let fin = Instant::now() + Duration::from_secs(90);
    let moteur = loop {
        if let Some(moteur) = coeur.moteur_natif() {
            break moteur;
        }
        if let Some(etat) = enfant.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("Le moteur autonome s’est arrêté ({etat})."));
        }
        if Instant::now() >= fin {
            return Err(
                "Le moteur autonome n’est pas devenu disponible. Consultez autonome.log.".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let hote = collage::HoteService::nouveau_natif(
        coeur.clone(),
        crate::presse_papiers::Agent::local(),
        racine.join("Natif"),
        moteur,
        base + 9,
    )?;
    let certificat = ancien.join(config_moteur::CERTIFICAT);
    if !certificat.try_exists().map_err(|e| e.to_string())? {
        return Ok(hote);
    }
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let certificat = CertificateDer::from_pem_file(&certificat)
        .map_err(|e| format!("Certificat du compte illisible : {e}"))?;
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &certificat);
    let mut epingle = [0; 32];
    epingle.copy_from_slice(digest.as_ref());
    hote.conserver_identite_historique(ancien.to_path_buf(), epingle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "moteur natif de laboratoire et session Windows sans élévation requis"]
    fn moteur_reel_du_compte_redemarre_avec_la_meme_identite() {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        crate::autonome::sans_elevation().unwrap();
        let exe = std::path::PathBuf::from(
            std::env::var_os("ACCIO_TEST_NATIVE_EXE").expect("moteur de laboratoire"),
        );
        assert!(exe.is_absolute() && exe.is_file());
        assert_eq!(exe.file_name().unwrap(), "punktfunk-host.exe");
        let moteur = exe.parent().unwrap();
        let racine =
            std::env::temp_dir().join(format!("accio-autonome-reel-{}", std::process::id()));
        assert!(!racine.exists());
        dossiers::proteger_compte(&racine).unwrap();
        let journal = racine.join("autonome.log");
        let base = crate::ports::base(&racine).unwrap().0;
        let resultat = (|| -> Result<(), String> {
            let ancien = racine.join("Moteur");
            preparer(&racine, &ancien)?;
            let coeur = coeur::Coeur::nouveau(
                coeur::Config {
                    racine: racine.clone(),
                    journal: journal.clone(),
                    moteur: moteur.to_path_buf(),
                    moteur_natif: true,
                    identifiants: None,
                    base,
                    reseau: false,
                    essai: true,
                    autonome: true,
                },
                Box::new(crate::autonome::Local(journal.clone())),
            );
            let mut identite = None;
            for _ in 0..2 {
                let mut enfant = crate::autonome::MoteurCompte(
                    commande(moteur, &racine.join("Natif"), base)?
                        .creation_flags(0x0800_0000)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(crate::autonome::ouvrir_journal(&journal)?)
                        .spawn()
                        .map_err(|e| e.to_string())?,
                );
                coeur.attendre_moteur_natif(racine.join("Natif"), base + 1);
                let _canal = canal(&coeur, &mut enfant.0, &racine, &ancien, base)?;
                let natif = coeur.moteur_natif().ok_or("Contrôle natif absent.")?;
                assert!(natif.appareils()?.is_empty());
                let octets = std::fs::read(racine.join("Natif/accio-native.dpapi"))
                    .map_err(|e| e.to_string())?;
                if let Some(ref precedent) = identite {
                    assert_eq!(precedent, &octets);
                }
                identite = Some(octets);
                coeur.moteur_arrete(false);
                drop(enfant);
            }
            Ok(())
        })();
        if resultat.is_err() {
            eprintln!("{}", std::fs::read_to_string(&journal).unwrap_or_default());
        }
        std::fs::remove_dir_all(&racine).unwrap();
        resultat.unwrap();
    }

    #[test]
    fn lancement_natif_sans_assistant_systeme_ni_configuration_historique() {
        let moteur = Path::new(r"C:\Accio test\engine");
        let dossier = Path::new(r"C:\Accio test\Profil\Natif");
        let commande = commande_pour(moteur, dossier, 52989, r"\\.\DISPLAY2");
        assert_eq!(commande.get_program(), moteur.join("punktfunk-host.exe"));
        let args: Vec<_> = commande.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(
            args,
            [
                "serve",
                "--mgmt-bind",
                "127.0.0.1:52990",
                "--native-port",
                "52998"
            ]
        );
        let env: std::collections::BTreeMap<_, _> = commande.get_envs().collect();
        assert_eq!(
            env.get(std::ffi::OsStr::new("PUNKTFUNK_CAPTURE_CONTEXT")),
            Some(&Some(std::ffi::OsStr::new("current-user")))
        );
        assert_eq!(
            env.get(std::ffi::OsStr::new("PUNKTFUNK_CONFIG_DIR")),
            Some(&Some(dossier.as_os_str()))
        );
        assert!(
            env.get(std::ffi::OsStr::new("ACCIO_SESSION_HELPER"))
                .is_none_or(|v| v.is_none())
        );
        assert!(
            env.get(std::ffi::OsStr::new("ACCIO_NATIVE_ADMIN_PORT"))
                .is_none_or(|v| v.is_none())
        );
    }

    #[test]
    fn preparation_du_compte_ne_reimporte_jamais_un_registre_natif() {
        let parent =
            std::env::temp_dir().join(format!("accio-autonome-natif-{}", std::process::id()));
        std::fs::create_dir(&parent).unwrap();
        let racine = parent.join("Profil");
        dossiers::proteger_compte(&racine).unwrap();
        let ancien = racine.join("Moteur");
        preparer(&racine, &ancien).unwrap();
        let registre = racine.join("Natif/punktfunk1-paired.json");
        let attendu = std::fs::read(&registre).unwrap();
        dossiers::proteger_compte(&ancien).unwrap();
        std::fs::write(ancien.join(config_moteur::FICHIER_ETAT), b"corrompu").unwrap();
        preparer(&racine, &ancien).unwrap();
        assert_eq!(std::fs::read(registre).unwrap(), attendu);
        assert!(!racine.join("Natif/accio-native.dpapi").exists());
        std::fs::remove_dir_all(parent).unwrap();
    }
}
