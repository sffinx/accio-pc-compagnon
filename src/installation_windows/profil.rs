//! Propriété du profil graphique du moteur, confirmée par le reçu de création.
use crate::installation::Composant;
use std::ffi::OsStr;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::time::Duration;

const SUIVI: &str = "profil-nvidia.suivi";
const CREE: &str = "profil-nvidia.cree";
const MARQUE: &[u8] = b"Accio PC - profil NVIDIA v1\n";

pub struct Profil {
    pub actif: bool,
    pub moteur: PathBuf,
    pub donnees: PathBuf,
}

impl Profil {
    fn commande(&self, commande: &str) -> Result<i32, String> {
        let sortie = crate::processus::executer(
            &self.moteur,
            &[OsStr::new(commande)],
            Duration::from_secs(30),
        )?;
        Ok(sortie.code)
    }

    fn existe(&self) -> Result<bool, String> {
        match self.commande("--query-nvprefs-profile")? {
            10 => Ok(false),
            11 => Ok(true),
            code => Err(format!(
                "Lecture du profil NVIDIA impossible (code {code})."
            )),
        }
    }

    pub(super) fn recu(&self) -> Result<Option<&'static str>, String> {
        let mut trouve = None;
        for nom in [SUIVI, CREE] {
            let fichier = self.donnees.join(nom);
            match std::fs::symlink_metadata(&fichier) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("État du reçu NVIDIA : {e}")),
                Ok(_) => {}
            }
            super::fichiers::ordinaire(&fichier, false)?;
            if trouve.is_some() || crate::mises_a_jour::lire_borne(&fichier, 128)? != MARQUE {
                return Err("Reçu du profil NVIDIA non reconnu : contenu conservé.".into());
            }
            trouve = Some(nom);
        }
        Ok(trouve)
    }

    fn commencer_suivi(&self) -> Result<(), String> {
        std::fs::File::create_new(self.donnees.join(SUIVI))
            .and_then(|mut f| {
                f.write_all(MARQUE)?;
                f.sync_all()
            })
            .map_err(|e| format!("Réservation du reçu du profil NVIDIA : {e}"))
    }

    fn retirer_suivi(&self, effacer: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if let Some(nom) = self.recu()? {
            if nom == CREE {
                effacer()?;
            }
            std::fs::remove_file(self.donnees.join(nom))
                .map_err(|e| format!("Retrait du reçu NVIDIA : {e}"))?;
        }
        Ok(())
    }
}

impl Composant for Profil {
    fn nom(&self) -> &'static str {
        "profil-graphique"
    }

    fn present(&self) -> Result<bool, String> {
        if !self.actif || self.recu()?.is_some() {
            return Ok(true);
        }
        if crate::materiel::detecter()?
            .cartes
            .iter()
            .any(|c| c.fabricant == crate::materiel::Fabricant::Nvidia)
        {
            self.existe()
        } else {
            Ok(false)
        }
    }

    fn installer(&mut self) -> Result<(), String> {
        if !self.present()? {
            self.commencer_suivi()?;
        }
        Ok(())
    }

    fn retirer(&mut self, _: bool) -> Result<(), String> {
        self.retirer_suivi(|| {
            if self.existe()? {
                let code = self.commande("--remove-nvprefs-profile")?;
                if code != 0 || self.existe()? {
                    return Err(format!(
                        "Retrait du profil NVIDIA non confirmé (code {code})."
                    ));
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn le_retrait_exige_le_recu_du_moteur_et_conserve_la_preuve_sur_erreur() {
        let racine = std::env::temp_dir().join(format!("accio-recu-gpu-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier");
        let p = Profil {
            actif: true,
            moteur: racine.join("absent.exe"),
            donnees: racine.clone(),
        };
        p.retirer_suivi(|| panic!("aucun reçu")).expect("absent");
        p.commencer_suivi().expect("réservation");
        p.retirer_suivi(|| panic!("aucune preuve de création"))
            .expect("préexistant conservé");
        p.commencer_suivi().expect("réservation");
        std::fs::rename(racine.join(SUIVI), racine.join(CREE)).expect("confirmation du moteur");
        assert!(
            p.retirer_suivi(|| Err("pilote indisponible".into()))
                .is_err()
        );
        assert!(racine.join(CREE).exists());
        let mut appele = false;
        p.retirer_suivi(|| {
            appele = true;
            Ok(())
        })
        .expect("retrait confirmé");
        assert!(appele);
        assert!(!racine.join(CREE).exists());
        std::fs::write(racine.join(CREE), b"autre").expect("reçu étranger");
        assert!(p.retirer_suivi(|| panic!("reçu étranger")).is_err());
        std::fs::remove_dir_all(racine).expect("nettoyage");
    }
}
