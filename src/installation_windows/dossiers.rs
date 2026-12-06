//! Emplacements système indépendants de l'environnement du lanceur.
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramData, FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

pub const PROGRAMMES: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;GRGX;;;BU)";

pub(crate) fn connu(id: &GUID) -> Result<PathBuf, String> {
    // SÛRETÉ : identifiant documenté ; chaîne allouée par Windows, libérée après copie.
    let nom = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
        .map_err(|e| format!("Dossier système introuvable : {e}"))?;
    // SÛRETÉ : chaîne terminée rendue par SHGetKnownFolderPath.
    let chemin = PathBuf::from(std::ffi::OsString::from_wide(unsafe { nom.as_wide() }));
    // SÛRETÉ : allocation rendue par SHGetKnownFolderPath.
    unsafe { CoTaskMemFree(Some(nom.0.cast())) };
    super::fichiers::ordinaire(&chemin, true)?;
    Ok(chemin)
}

pub fn windows() -> Result<PathBuf, String> {
    connu(&windows::Win32::UI::Shell::FOLDERID_Windows)
}

pub struct Emplacements {
    pub programmes: PathBuf,
    pub donnees: PathBuf,
    pub nom_service: &'static str,
    pub essai: bool,
}

impl Emplacements {
    pub fn systeme(essai: bool) -> Result<Self, String> {
        let nom = if essai {
            "AccioPC-installation-essai"
        } else {
            "Accio PC"
        };
        Ok(Self {
            programmes: connu(&FOLDERID_ProgramFiles)?.join(nom),
            donnees: connu(&FOLDERID_ProgramData)?.join(nom),
            nom_service: if essai {
                "AccioPCInstallationEssai"
            } else {
                "AccioPC"
            },
            essai,
        })
    }
}

pub struct Donnees<'a> {
    pub racine: &'a Path,
}
impl crate::installation::Composant for Donnees<'_> {
    fn nom(&self) -> &'static str {
        "données"
    }
    fn present(&self) -> Result<bool, String> {
        let mut nombre = 0;
        for nom in ["Moteur", "Reseau"] {
            let chemin = self.racine.join(nom);
            if chemin
                .try_exists()
                .map_err(|e| format!("Dossier de données : {e}"))?
            {
                super::fichiers::ordinaire(&chemin, true)?;
                nombre += 1;
            }
        }
        match nombre {
            0 => Ok(false),
            2 => Ok(true),
            _ => Err("Dossiers de données incomplets : reprise du retrait requise.".into()),
        }
    }
    fn installer(&mut self) -> Result<(), String> {
        for nom in ["Moteur", "Reseau"] {
            crate::dossiers::proteger(&self.racine.join(nom), crate::dossiers::SYSTEME)?;
        }
        Ok(())
    }
    fn retirer(&mut self, supprimer: bool) -> Result<(), String> {
        if supprimer {
            match std::fs::symlink_metadata(self.racine) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(format!("État de la racine des données : {e}")),
                Ok(_) => {}
            }
            for nom in ["Moteur", "Reseau"] {
                super::fichiers::retirer_arbre(self.racine, &self.racine.join(nom))?;
            }
        }
        Ok(())
    }
}
