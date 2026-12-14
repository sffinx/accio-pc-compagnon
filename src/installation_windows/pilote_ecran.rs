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

fn empreinte(inf: &Path) -> Result<Vec<u8>, String> {
    let octets = crate::mises_a_jour::lire_borne(inf, 2 * 1024 * 1024)?;
    Ok(
        aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, &octets)
            .as_ref()
            .to_vec(),
    )
}

/// Les INF publiés sont des copies du fichier d'origine ; aucune sortie localisée n'est analysée.
fn paquet_publie(inf: &Path) -> Result<Option<String>, String> {
    let attendu = empreinte(inf)?;
    let dossier = super::dossiers::windows()?.join("INF");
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
        if empreinte(&entree.path())? == attendu {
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
}

pub struct PiloteEcran {
    /// INF et catalogue dans la copie protégée et vérifiée du paquet.
    pub inf: PathBuf,
    pub verificateur: PathBuf,
    pub catalogue: PathBuf,
    pub editeurs: Vec<String>,
    /// Fichier dans le dossier d'inventaire protégé de l'installation.
    pub recu: PathBuf,
}

impl PiloteEcran {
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
        Ok(crate::ecran_virtuel::nombre_peripheriques()? > 0)
    }
    fn installer(&mut self) -> Result<(), String> {
        if self.present()? {
            return Err("Un pilote d'écran est apparu pendant l'installation.".into());
        }
        super::signature::verifier(&self.verificateur, &self.catalogue, &self.editeurs)?;
        let mut recu = RecuPilote {
            empreinte_inf: empreinte(&self.inf)?,
            paquet_avant: paquet_publie(&self.inf)?,
            creation_peripherique: false,
        };
        self.garder(&recu)?;
        if recu.paquet_avant.is_none() {
            self.pnputil(&[OsStr::new("/add-driver"), self.inf.as_os_str()])?;
        }
        if paquet_publie(&self.inf)?.is_none() {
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
        if let Some(nom) = paquet_publie(&self.inf)? {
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
