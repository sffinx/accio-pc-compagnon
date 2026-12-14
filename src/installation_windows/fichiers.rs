//! Copie bornée d'un paquet vérifié dans un dossier de version neuf.
use crate::mises_a_jour::Manifeste;
use std::io::{Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// `destination` doit être créée et protégée par l'appelant, sans droit d'écriture ordinaire.
/// Rien n'est exécuté avant la dernière vérification de cette copie.
pub fn copier(m: &Manifeste, source: &Path, destination: &Path) -> Result<(), String> {
    crate::mises_a_jour::verifier_fichiers(m, source)?;
    ordinaire(destination, true)?;
    if std::fs::read_dir(destination)
        .map_err(|e| format!("Lecture du dossier de version : {e}"))?
        .next()
        .transpose()
        .map_err(|e| format!("Inventaire du dossier de version : {e}"))?
        .is_some()
    {
        return Err("Le dossier de version doit être vide avant la copie.".into());
    }
    for f in &m.fichiers {
        crate::mises_a_jour::chemin_relatif(&f.chemin)?;
        let cible = destination.join(&f.chemin);
        let parent = cible.parent().ok_or("Parent du fichier absent.")?;
        let relatif = parent
            .strip_prefix(destination)
            .map_err(|_| "Chemin hors du paquet.")?;
        let mut dossier = destination.to_path_buf();
        for partie in relatif.components() {
            dossier.push(partie);
            if !dossier
                .try_exists()
                .map_err(|e| format!("Dossier du paquet : {e}"))?
            {
                std::fs::create_dir(&dossier).map_err(|e| format!("Création du dossier : {e}"))?;
            }
            ordinaire(&dossier, true)?;
        }
        let entree = std::fs::File::open(source.join(&f.chemin))
            .map_err(|e| format!("Ouverture du paquet : {e}"))?;
        let mut sortie = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&cible)
            .map_err(|e| format!("Création du fichier de version : {e}"))?;
        let n = std::io::copy(&mut entree.take(f.taille + 1), &mut sortie)
            .map_err(|e| format!("Copie du paquet : {e}"))?;
        if n != f.taille {
            return Err("Taille du fichier modifiée pendant la copie.".into());
        }
        sortie
            .flush()
            .and_then(|()| sortie.sync_all())
            .map_err(|e| format!("Enregistrement du paquet : {e}"))?;
    }
    crate::mises_a_jour::verifier_fichiers(m, destination)
}

pub fn ordinaire(chemin: &Path, dossier: bool) -> Result<(), String> {
    let m = std::fs::symlink_metadata(chemin).map_err(|e| {
        let nom = chemin.file_name().unwrap_or_default().to_string_lossy();
        format!("État du fichier « {nom} » : {e}")
    })?;
    if m.file_attributes() & 0x400 != 0 || (dossier && !m.is_dir()) || (!dossier && !m.is_file()) {
        return Err("Fichier ou dossier ordinaire attendu, lien refusé.".into());
    }
    Ok(())
}

/// Retire seulement un arbre possédé par l'installation, après validation de chaque entrée.
/// L'appelant tient le verrou d'installation et protège la racine contre les écritures tierces.
pub fn retirer_arbre(racine: &Path, cible: &Path) -> Result<(), String> {
    if cible == racine || !cible.starts_with(racine) {
        return Err("Retrait en dehors de la racine d'installation refusé.".into());
    }
    ordinaire(racine, true)?;
    let mut parent = racine.to_path_buf();
    for partie in cible
        .strip_prefix(racine)
        .map_err(|_| "Racine invalide.")?
        .components()
    {
        if !matches!(partie, std::path::Component::Normal(_)) {
            return Err("Chemin de retrait non normalisé.".into());
        }
        parent.push(partie);
        if !parent
            .try_exists()
            .map_err(|e| format!("État du retrait : {e}"))?
        {
            return Ok(());
        }
        ordinaire(&parent, true)?;
    }
    let mut dossiers: Vec<PathBuf> = vec![cible.to_path_buf()];
    let mut fichiers = Vec::new();
    let mut index = 0;
    while index < dossiers.len() {
        for entree in std::fs::read_dir(&dossiers[index])
            .map_err(|e| format!("Inventaire du retrait : {e}"))?
        {
            let chemin = entree
                .map_err(|e| format!("Entrée du retrait : {e}"))?
                .path();
            let m =
                std::fs::symlink_metadata(&chemin).map_err(|e| format!("État du retrait : {e}"))?;
            ordinaire(&chemin, m.is_dir())?;
            if m.is_dir() {
                dossiers.push(chemin);
            } else {
                fichiers.push(chemin);
            }
            if dossiers.len() + fichiers.len() > 100_000 {
                return Err("Arbre de retrait trop volumineux.".into());
            }
        }
        index += 1;
    }
    for chemin in fichiers {
        std::fs::remove_file(chemin).map_err(|e| format!("Retrait du fichier : {e}"))?;
    }
    for chemin in dossiers.iter().rev() {
        std::fs::remove_dir(chemin).map_err(|e| format!("Retrait du dossier : {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mises_a_jour::{Fichier, Version};

    #[test]
    fn copie_verifiee_sans_ecraser_et_sans_fichier_non_declare() {
        let racine =
            std::env::temp_dir().join(format!("accio-copie-paquet-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("racine");
        let source = racine.join("source");
        let cible = racine.join("cible");
        std::fs::create_dir(&source).expect("source");
        std::fs::create_dir(&cible).expect("cible");
        std::fs::write(source.join("accio-pc.exe"), b"contenu").expect("source");
        std::fs::write(source.join("indesirable.exe"), b"autre").expect("autre");
        let empreinte = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, b"contenu")
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let m = Manifeste {
            schema: 1,
            sequence: 1,
            version: Version(0, 1, 0),
            plateforme: "x86_64-pc-windows-msvc".into(),
            windows_minimum: 22000,
            editeurs: None,
            profil_nvidia: false,
            coordination_diffusion: false,
            moteur_natif: false,
            version_minimale: None,
            source_mise_a_jour: None,
            fichiers: vec![Fichier {
                chemin: "accio-pc.exe".into(),
                taille: 7,
                sha256: empreinte,
            }],
        };
        let inconnue = cible.join("inconnue.dll");
        std::fs::write(&inconnue, b"externe").expect("DLL étrangère");
        let refus = copier(&m, &source, &cible);
        let intact = !cible.join("accio-pc.exe").exists();
        std::fs::remove_file(inconnue).expect("retrait de la DLL de test");
        assert!(refus.is_err() && intact, "copie dans un dossier non vide");
        let resultat = copier(&m, &source, &cible);
        let present = cible.join("accio-pc.exe").exists();
        let etranger = cible.join("indesirable.exe").exists();
        let second = copier(&m, &source, &cible);
        // Nettoyage avant les assertions : même un essai volontairement échoué ne laisse rien.
        std::fs::remove_dir_all(&racine).expect("nettoyage");
        assert!(resultat.is_ok(), "{resultat:?}");
        assert!(present && !etranger);
        assert!(
            second.is_err(),
            "une copie existante ne doit pas être écrasée"
        );
    }
}
