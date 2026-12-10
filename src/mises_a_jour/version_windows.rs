//! Préparation d'une version dans une racine réservée au système et aux administrateurs.
use super::{MANIFESTE_MAX, PaquetVerifie, SIGNATURE, lire_borne, verifier_fichiers};
use crate::installation_windows::fichiers::{copier, ordinaire, retirer_arbre};
use std::collections::BTreeSet;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

impl PaquetVerifie {
    // Une reprise ne supprime que des noms déclarés, dans le répertoire de préparation réservé.
    pub(crate) fn verifier_entrees(&self, racine: &Path) -> Result<(), String> {
        ordinaire(racine, true)?;
        let mut fichiers: BTreeSet<_> = ["manifeste.json", "manifeste.sig"].into_iter().collect();
        let mut dossiers = BTreeSet::new();
        for f in &self.manifeste.fichiers {
            fichiers.insert(&f.chemin);
            for (indice, _) in f.chemin.match_indices('/') {
                dossiers.insert(&f.chemin[..indice]);
            }
        }
        let mut a_lire = vec![String::new()];
        while let Some(parent) = a_lire.pop() {
            for entree in std::fs::read_dir(racine.join(&parent))
                .map_err(|e| format!("Inventaire de la version : {e}"))?
            {
                let entree = entree.map_err(|e| format!("Entrée de version : {e}"))?;
                let nom = entree
                    .file_name()
                    .into_string()
                    .map_err(|_| "Nom étranger dans la version.")?;
                let relatif = if parent.is_empty() {
                    nom
                } else {
                    format!("{parent}/{nom}")
                };
                if dossiers.contains(relatif.as_str()) {
                    ordinaire(&entree.path(), true)?;
                    a_lire.push(relatif);
                } else if fichiers.contains(relatif.as_str()) {
                    ordinaire(&entree.path(), false)?;
                } else {
                    return Err(format!(
                        "Entrée étrangère dans la version : {relatif:?}. Contenu conservé."
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn verifier_version(&self, cible: &Path) -> Result<(), String> {
        self.verifier_entrees(cible)?;
        if lire_borne(&cible.join("manifeste.json"), MANIFESTE_MAX as u64)? != self.json
            || lire_borne(&cible.join("manifeste.sig"), SIGNATURE as u64)? != self.signature
        {
            return Err("La séquence est occupée par un autre manifeste.".into());
        }
        verifier_fichiers(&self.manifeste, cible)
    }

    /// La racine est un dossier privé du socle. Le service peut utiliser la version après le renommage.
    pub(crate) fn preparer_version(
        &self,
        source: &Path,
        versions: &Path,
    ) -> Result<PathBuf, String> {
        self.preparer_depuis(versions, false, |destination| {
            copier(&self.manifeste, source, destination)
        })
    }

    pub(super) fn preparer_depuis(
        &self,
        versions: &Path,
        reprendre: bool,
        remplir: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<PathBuf, String> {
        ordinaire(versions, true)?;
        let _verrou = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(versions.join("preparation.lock"))
            .map_err(|e| format!("Verrou de préparation de la version : {e}"))?;
        let sequence = self.manifeste.sequence;
        let cible = versions.join(sequence.to_string());
        if cible
            .try_exists()
            .map_err(|e| format!("État de la version : {e}"))?
        {
            self.verifier_version(&cible)?;
            return Ok(cible);
        }
        let provisoire = versions.join(format!("preparation-{sequence}"));
        if provisoire
            .try_exists()
            .map_err(|e| format!("État de la préparation : {e}"))?
        {
            self.verifier_entrees(&provisoire)?;
            if !reprendre {
                retirer_arbre(versions, &provisoire)?;
            }
        }
        if !provisoire
            .try_exists()
            .map_err(|e| format!("État de la préparation : {e}"))?
        {
            std::fs::create_dir(&provisoire)
                .map_err(|e| format!("Création du dossier de version : {e}"))?;
        }
        let resultat = (|| {
            remplir(&provisoire)?;
            for (nom, contenu) in [
                ("manifeste.json", &self.json),
                ("manifeste.sig", &self.signature),
            ] {
                let chemin = provisoire.join(nom);
                if reprendre
                    && chemin
                        .try_exists()
                        .map_err(|e| format!("État de {nom} : {e}"))?
                {
                    std::fs::remove_file(&chemin)
                        .map_err(|e| format!("Remplacement de {nom} : {e}"))?;
                }
                let mut fichier = std::fs::File::create_new(chemin)
                    .map_err(|e| format!("Création de {nom} : {e}"))?;
                fichier
                    .write_all(contenu)
                    .and_then(|()| fichier.sync_all())
                    .map_err(|e| format!("Écriture de {nom} : {e}"))?;
            }
            self.verifier_version(&provisoire)?;
            std::fs::rename(&provisoire, &cible)
                .map_err(|e| format!("Validation du dossier de version : {e}"))
        })();
        if let Err(erreur) = resultat {
            if !reprendre {
                retirer_arbre(versions, &provisoire)
                    .map_err(|e| format!("{erreur} Nettoyage de la préparation : {e}"))?;
            }
            return Err(erreur);
        }
        Ok(cible)
    }

    /// Prépare les fichiers sans modifier les services, pilotes ou versions actives.
    pub fn preparer_socle(source: &Path) -> Result<PathBuf, String> {
        let windows = crate::materiel::version_windows()?.build;
        let paquet = Self::ouvrir(source, 0, Default::default(), windows)?;
        let lieux = crate::installation_windows::dossiers::Emplacements::systeme(false)?;
        let _verrou = crate::installation_windows::socle::verrou(&lieux)?;
        let versions = lieux.programmes.join("Versions");
        crate::dossiers::proteger(
            &lieux.programmes,
            crate::installation_windows::dossiers::PROGRAMMES,
        )?;
        crate::dossiers::proteger(&versions, crate::dossiers::SYSTEME)?;
        paquet.preparer_version(source, &versions)
    }
}
