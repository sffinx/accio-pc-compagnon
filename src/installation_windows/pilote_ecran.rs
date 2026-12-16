//! Paquet du pilote d'écran : PnPUtil, reçu de propriété et retrait précis.
use crate::installation::Composant;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn nom_publie_valide(nom: &str) -> bool {
    nom.strip_prefix("oem")
        .and_then(|n| n.strip_suffix(".inf"))
        .is_some_and(|n| !n.is_empty() && n.len() <= 10 && n.bytes().all(|b| b.is_ascii_digit()))
}

const INF_MAX: u64 = 2 * 1024 * 1024;

fn empreinte(inf: &Path) -> Result<Vec<u8>, String> {
    let octets = crate::mises_a_jour::lire_borne(inf, INF_MAX)?;
    Ok(
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &octets)
            .as_ref()
            .to_vec(),
    )
}

/// Les INF publiés sont des copies du fichier d'origine ; aucune sortie localisée n'est analysée.
fn paquet_publie(inf: &Path) -> Result<Option<String>, String> {
    let dossier = super::dossiers::windows()?.join("INF");
    chercher_inf(inf, &dossier)
}

fn chercher_inf(inf: &Path, dossier: &Path) -> Result<Option<String>, String> {
    let attendu = crate::mises_a_jour::lire_borne(inf, INF_MAX)?;
    let mut trouve = None;
    let mut nombre = 0;
    for entree in std::fs::read_dir(dossier).map_err(|e| format!("Magasin des pilotes : {e}"))? {
        let entree = entree.map_err(|e| format!("Entrée du magasin : {e}"))?;
        let nom = entree.file_name().to_string_lossy().to_ascii_lowercase();
        if !nom_publie_valide(&nom) {
            continue;
        }
        nombre += 1;
        if nombre > 10_000 {
            return Err("Inventaire des pilotes trop volumineux.".into());
        }
        // Un autre pilote peut avoir un INF bien plus grand que le nôtre.
        // Seule une copie de même taille peut correspondre, à l’octet près.
        let meta = entree
            .metadata()
            .map_err(|e| format!("Lecture de {nom} : {e}"))?;
        if !meta.is_file() || meta.is_symlink() {
            return Err(format!("Entrée du magasin de pilotes inattendue : {nom}."));
        }
        if meta.len() != attendu.len() as u64 {
            continue;
        }
        if crate::mises_a_jour::lire_borne(&entree.path(), INF_MAX)? == attendu {
            if trouve.is_some() {
                return Err(
                    "Plusieurs paquets portent le même INF : retrait automatique refusé.".into(),
                );
            }
            trouve = Some(nom);
        }
    }
    Ok(trouve)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecuPilote {
    empreinte_inf: Vec<u8>,
    paquet_avant: Option<String>,
    creation_peripherique: bool,
    /// Ce périphérique reste au propriétaire du service d’essai, même après un renouvellement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restaurer: Option<String>,
}

pub struct PiloteEcran {
    /// INF et catalogue dans la copie protégée et vérifiée du paquet.
    pub inf: PathBuf,
    pub verificateur: PathBuf,
    pub catalogue: PathBuf,
    pub editeurs: Vec<String>,
    /// Fichier dans le dossier d'inventaire protégé de l'installation.
    pub recu: PathBuf,
    pub(super) reprendre_essai: bool,
}

impl PiloteEcran {
    /// Le code de sortie de PnPUtil ne prouve ni le changement de version, ni celui d’éditeur.
    /// Vérifier les octets du catalogue réellement publié par Windows avant tout remplacement.
    fn magasin(nom: &str) -> Result<PathBuf, String> {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows::Win32::Devices::DeviceAndDriverInstallation::SetupGetInfDriverStoreLocationW;
        use windows::core::PCWSTR;
        if !nom_publie_valide(nom) {
            return Err("Nom de pilote Windows invalide.".into());
        }
        let chemin = super::dossiers::windows()?.join("INF").join(nom);
        let source: Vec<u16> = chemin.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut tampon = vec![0u16; 32768];
        // Sûreté : chemin terminé par zéro et tampon détenu pendant tout l’appel.
        unsafe {
            SetupGetInfDriverStoreLocationW(
                PCWSTR(source.as_ptr()),
                None,
                PCWSTR::null(),
                &mut tampon,
                None,
            )
        }
        .map_err(|e| format!("Recherche du paquet d’écran publié : {e}"))?;
        let fin = tampon
            .iter()
            .position(|&x| x == 0)
            .ok_or("Chemin de pilote tronqué.")?;
        let inf = PathBuf::from(std::ffi::OsString::from_wide(&tampon[..fin]));
        if !inf.is_absolute() || empreinte(&inf)? != empreinte(&chemin)? {
            return Err("Le pilote publié ne correspond pas au magasin Windows.".into());
        }
        Ok(inf)
    }

    pub(super) fn publie_verifie(&self) -> Result<Option<String>, String> {
        let Some(nom) = paquet_publie(&self.inf)? else {
            return Ok(None);
        };
        let inf = Self::magasin(&nom)?;
        if empreinte(&inf)? != empreinte(&self.inf)?
            || empreinte(&inf.with_extension("cat"))? != empreinte(&self.catalogue)?
        {
            return Err("Le catalogue du magasin Windows diffère du paquet signé.".into());
        }
        Ok(Some(nom))
    }

    fn lire_propriete(&self) -> Result<RecuPilote, String> {
        let recu: RecuPilote =
            serde_json::from_slice(&crate::mises_a_jour::lire_borne(&self.recu, 8192)?)
                .map_err(|e| format!("Reçu du pilote illisible : {e}"))?;
        if recu.creation_peripherique == recu.restaurer.is_some() || recu.paquet_avant.is_some() {
            return Err("Ce pilote n’appartient pas entièrement à cette installation.".into());
        }
        if let Some(nom) = &recu.restaurer {
            Self::verifier_essai(nom)?;
        }
        Ok(recu)
    }

    /// Empreintes du paquet signé 0.2.5. Le nom OEM et la version seuls ne suffisent pas.
    fn verifier_essai(nom: &str) -> Result<PathBuf, String> {
        let inf = Self::magasin(nom)?;
        for (extension, attendu) in [
            (
                "inf",
                "88e90cba4ce7139dc9a9c5aa968bf5c499e3838f26f873a744e9179899786e9f",
            ),
            (
                "cat",
                "660e0391b14eaf38036764300c18213b8280a5922a7c9b26ac15cde254f81247",
            ),
            (
                "dll",
                "681ec69580846851d1b433b7432941319d01e37ce19ddc29f15d07c6a53b758e",
            ),
        ] {
            if super::appli::empreinte(&inf.with_extension(extension))? != attendu {
                return Err("Pilote d’écran d’essai non reconnu. Il a été conservé.".into());
            }
        }
        Ok(inf)
    }

    fn reprendre(&self) -> Result<(), String> {
        let ancien = crate::ecran_virtuel::inf_ecran_au_repos()?.to_ascii_lowercase();
        Self::verifier_essai(&ancien)?;
        if self.publie_verifie()?.is_some() {
            return Err("Le paquet de remplacement est déjà présent.".into());
        }
        self.garder(&RecuPilote {
            empreinte_inf: empreinte(&self.inf)?,
            paquet_avant: None,
            creation_peripherique: false,
            restaurer: Some(ancien.clone()),
        })?;
        self.preparer_renouvellement()?;
        crate::ecran_virtuel::remplacer_au_repos(&ancien, &self.inf)?;
        self.verifier_liaison()
    }

    pub(super) fn verifier_propriete(&self) -> Result<(), String> {
        if self.lire_propriete()?.empreinte_inf != empreinte(&self.inf)? {
            return Err("Ce reçu désigne un autre pilote d’écran.".into());
        }
        self.verifier_liaison()
    }

    fn verifier_liaison(&self) -> Result<(), String> {
        let nom = self
            .publie_verifie()?
            .ok_or("Le pilote attendu est absent du magasin Windows.")?;
        if !crate::ecran_virtuel::inf_ecran_au_repos()?.eq_ignore_ascii_case(&nom) {
            return Err("Windows utilise un autre pilote d’écran.".into());
        }
        Ok(())
    }

    pub(super) fn preparer_renouvellement(&self) -> Result<(), String> {
        for fichier in [&self.catalogue, &self.inf.with_extension("dll")] {
            super::signature::verifier(&self.verificateur, fichier, &self.editeurs)?;
        }
        if paquet_publie(&self.inf)?.is_some() {
            return Err("Le paquet du nouveau pilote est déjà présent.".into());
        }
        self.pnputil(&[OsStr::new("/add-driver"), self.inf.as_os_str()])?;
        self.publie_verifie()?
            .ok_or("Pilote absent après ajout au magasin.")?;
        Ok(())
    }

    pub(super) fn selectionner(&self, precedent: &Self) -> Result<(), String> {
        let mut recu = self.lire_propriete()?;
        let cible = empreinte(&self.inf)?;
        if recu.empreinte_inf != cible && recu.empreinte_inf != empreinte(&precedent.inf)? {
            return Err("Le reçu du pilote a été remplacé en cours d’opération.".into());
        }
        let courant = crate::ecran_virtuel::inf_ecran_au_repos()?;
        let attendu = self.publie_verifie()?.ok_or("Paquet d’écran absent.")?;
        if !courant.eq_ignore_ascii_case(&attendu) {
            precedent.verifier_liaison()?;
            crate::ecran_virtuel::remplacer_au_repos(&courant, &self.inf)?;
        }
        self.verifier_liaison()?;
        // Un échec de remplacement du reçu doit laisser l’ancien intact et réutilisable.
        if recu.empreinte_inf != cible {
            recu.empreinte_inf = cible;
            self.garder(&recu)?;
        }
        Ok(())
    }

    pub(super) fn retirer_inutilise(&self) -> Result<(), String> {
        if let Some(nom) = self.publie_verifie()? {
            if crate::ecran_virtuel::inf_ecran_au_repos()?.eq_ignore_ascii_case(&nom) {
                return Err("Ce paquet est toujours utilisé par l’écran.".into());
            }
            self.pnputil(&[OsStr::new("/delete-driver"), OsStr::new(&nom)])?;
            if paquet_publie(&self.inf)?.is_some() {
                return Err("Pilote encore présent après retrait du magasin.".into());
            }
        }
        Ok(())
    }

    fn garder(&self, recu: &RecuPilote) -> Result<(), String> {
        let json = serde_json::to_vec(recu).map_err(|e| format!("Reçu du pilote : {e}"))?;
        crate::config_moteur::ecrire_atomique(&self.recu, &json)
    }
    fn pnputil(&self, arguments: &[&OsStr]) -> Result<(), String> {
        let exe = super::dossiers::windows()?.join("System32/pnputil.exe");
        let r = crate::processus::executer(&exe, arguments, Duration::from_secs(120))?;
        if r.code == 3010 {
            return Err(
                "Windows demande un redémarrage pour terminer le changement de pilote.".into(),
            );
        }
        if r.code != 0 {
            return Err(format!("Gestion du paquet du pilote : code {}.", r.code));
        }
        Ok(())
    }
}

impl Composant for PiloteEcran {
    fn nom(&self) -> &'static str {
        "pilote-écran"
    }
    fn present(&self) -> Result<bool, String> {
        Ok(!self.reprendre_essai && crate::ecran_virtuel::nombre_peripheriques()? > 0)
    }
    fn installer(&mut self) -> Result<(), String> {
        if self.reprendre_essai {
            return self.reprendre();
        }
        if self.present()? {
            return Err("Un pilote d'écran est apparu pendant l'installation.".into());
        }
        super::signature::verifier(&self.verificateur, &self.catalogue, &self.editeurs)?;
        let mut recu = RecuPilote {
            empreinte_inf: empreinte(&self.inf)?,
            paquet_avant: paquet_publie(&self.inf)?,
            creation_peripherique: false,
            restaurer: None,
        };
        self.garder(&recu)?;
        if recu.paquet_avant.is_none() {
            self.pnputil(&[OsStr::new("/add-driver"), self.inf.as_os_str()])?;
        }
        if self.publie_verifie()?.is_none() {
            return Err("Paquet du pilote absent après installation.".into());
        }
        recu.creation_peripherique = true;
        self.garder(&recu)?;
        let redemarrer = crate::ecran_virtuel::installer_desactive(&self.inf)?;
        if crate::ecran_virtuel::virtuel_actif()? {
            return Err("Le pilote a activé un écran sans demande : installation annulée.".into());
        }
        if redemarrer {
            return Err("Windows demande un redémarrage pour le pilote d'écran.".into());
        }
        Ok(())
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        if !self
            .recu
            .try_exists()
            .map_err(|e| format!("Reçu du pilote : {e}"))?
        {
            return Ok(());
        }
        let recu: RecuPilote =
            serde_json::from_slice(&crate::mises_a_jour::lire_borne(&self.recu, 8192)?)
                .map_err(|e| format!("Reçu du pilote illisible : {e}"))?;
        if recu.empreinte_inf != empreinte(&self.inf)? {
            return Err("INF différent de celui du reçu : retrait refusé.".into());
        }
        if let Some(ancien) = &recu.restaurer {
            if recu.creation_peripherique || recu.paquet_avant.is_some() {
                return Err("Reçu de reprise du pilote incohérent.".into());
            }
            let inf = Self::verifier_essai(ancien)?;
            let courant = crate::ecran_virtuel::inf_ecran_au_repos()?;
            if !courant.eq_ignore_ascii_case(ancien) {
                self.verifier_liaison()?;
                crate::ecran_virtuel::remplacer_au_repos(&courant, &inf)?;
                if !crate::ecran_virtuel::inf_ecran_au_repos()?.eq_ignore_ascii_case(ancien) {
                    return Err("Le pilote initial n’a pas été rétabli.".into());
                }
            }
            self.retirer_inutilise()?;
        } else if let Some(nom) = paquet_publie(&self.inf)? {
            if recu.creation_peripherique {
                crate::ecran_virtuel::retirer_peripheriques_du_paquet(&nom)?;
            }
            // Windows peut avoir retiré l’INF avec le dernier périphérique.
            // Reprendre l’inventaire par empreinte avant de viser un nom OEM.
            if recu.paquet_avant.is_none()
                && let Some(encore) = paquet_publie(&self.inf)?
            {
                if encore != nom {
                    return Err("Le paquet du pilote a changé pendant le retrait.".into());
                }
                self.pnputil(&[OsStr::new("/delete-driver"), OsStr::new(&encore)])?;
                if paquet_publie(&self.inf)?.is_some() {
                    return Err("Paquet du pilote encore présent après retrait.".into());
                }
            }
        } else if crate::ecran_virtuel::nombre_peripheriques()? != 0 {
            return Err(
                "Périphérique présent sans le paquet attendu : retrait manuel requis.".into(),
            );
        }
        std::fs::remove_file(&self.recu).map_err(|e| format!("Retrait du reçu du pilote : {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_autre_pilote_volumineux_ne_bloque_pas_la_recherche() -> Result<(), String> {
        let dossier =
            std::env::temp_dir().join(format!("accio-inventaire-inf-{}", std::process::id()));
        std::fs::create_dir(&dossier).unwrap();
        let inf = dossier.join("AccioVDD.inf");
        let autre = dossier.join("oem1.inf");
        std::fs::File::create_new(&autre)
            .unwrap()
            .set_len(INF_MAX + 1)
            .unwrap();
        std::fs::write(&inf, b"cible").unwrap();
        std::fs::write(dossier.join("oem2.inf"), b"autre").unwrap();
        assert!(chercher_inf(&autre, &dossier).is_err());
        assert_eq!(chercher_inf(&inf, &dossier)?, None);
        std::fs::copy(&inf, dossier.join("oem3.inf")).unwrap();
        assert_eq!(chercher_inf(&inf, &dossier)?.as_deref(), Some("oem3.inf"));
        std::fs::copy(&inf, dossier.join("oem4.inf")).unwrap();
        assert!(chercher_inf(&inf, &dossier).is_err());
        std::fs::remove_dir_all(dossier).unwrap();
        Ok(())
    }

    #[test]
    fn un_recu_historique_ne_transfere_pas_la_propriete() {
        let json = r#"{"empreinte_inf":[1],"paquet_avant":null,"creation_peripherique":true}"#;
        let recu: RecuPilote = serde_json::from_str(json).unwrap();
        assert!(recu.restaurer.is_none());
        assert_eq!(serde_json::to_string(&recu).unwrap(), json);
        assert!(PiloteEcran::magasin("../oem0.inf").is_err());
    }

    #[test]
    #[ignore = "VM isolée, pilote d’essai déjà présent et paquet signé de remplacement"]
    fn remplacer_et_retablir_le_pilote_d_essai() -> Result<(), String> {
        let racine =
            PathBuf::from(std::env::var_os("ACCIO_VM_REPRISE_PILOTE").ok_or("VM requise")?);
        let paquet = racine.join("Paquet");
        let m = crate::mises_a_jour::verifier_paquet(
            &paquet,
            0,
            Default::default(),
            crate::materiel::version_windows()?.build,
        )?;
        let mut pilote = PiloteEcran {
            inf: paquet.join("pilotes/ecran/AccioVDD.inf"),
            verificateur: paquet.join("accio-pc.exe"),
            catalogue: paquet.join("pilotes/ecran/AccioVDD.cat"),
            editeurs: m.editeurs.ok_or("Éditeurs absents")?.ecran,
            recu: racine.join("recu-essai.json"),
            reprendre_essai: false,
        };
        assert!(!pilote.recu.exists());
        let initial = crate::ecran_virtuel::inf_ecran_au_repos()?.to_ascii_lowercase();
        PiloteEcran::verifier_essai(&initial)?;
        assert!(pilote.present()?);
        assert!(pilote.publie_verifie()?.is_none());
        pilote.reprendre_essai = true;
        assert!(!pilote.present()?);
        let resultat = pilote
            .installer()
            .and_then(|()| pilote.verifier_propriete())
            .and_then(|()| crate::ecran_virtuel::verifier_activation_differee());
        pilote.retirer(false)?;
        resultat?;
        crate::ecran_virtuel::verifier_activation_differee()?;
        assert!(!pilote.recu.exists());
        assert!(pilote.publie_verifie()?.is_none());
        assert!(crate::ecran_virtuel::inf_ecran_au_repos()?.eq_ignore_ascii_case(&initial));
        PiloteEcran::verifier_essai(&initial)?;
        Ok(())
    }

    #[test]
    fn seul_un_nom_inf_publie_est_admis() {
        assert!(nom_publie_valide("oem12.inf"));
        for nom in [
            "../oem12.inf",
            "oem.inf",
            "autre.inf",
            "oem2.inf /force",
            "C:\\Windows\\Inf\\oem1.inf",
        ] {
            assert!(!nom_publie_valide(nom), "{nom}");
        }
    }
}
