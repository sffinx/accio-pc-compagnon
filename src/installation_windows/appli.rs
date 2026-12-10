//! Installation de l'exécutable pour le compte connecté, indépendante du service.
use crate::mises_a_jour::PaquetVerifie;
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
const COMPOSANTS: &str = "Composants";
use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, IsUserAnAdmin};

const DOSSIER: &str = "Accio PC - Application";
const EXE: &str = "accio-pc.exe";
const RECU: &str = "installation.sha256";

// Le verrou disparaît même si le processus est interrompu. Un fichier tiers existant est conservé.
fn verrou(racine: &Path) -> Result<std::fs::File, String> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(racine.join("accio-pc-application.lock"))
        .map_err(|e| format!("Verrou de l'installation de l'application : {e}"))
}

fn empreinte(fichier: &Path) -> Result<String, String> {
    super::fichiers::ordinaire(fichier, false)?;
    let mut entree =
        std::fs::File::open(fichier).map_err(|e| format!("Lecture de l'application : {e}"))?;
    let mut h = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut total = 0u64;
    let mut tampon = [0; 16384];
    loop {
        let n = entree
            .read(&mut tampon)
            .map_err(|e| format!("Lecture de l'application : {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > crate::mises_a_jour::FICHIER_MAX {
            return Err("Application trop volumineuse.".into());
        }
        h.update(&tampon[..n]);
    }
    Ok(h.finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn verifier_copie(dossier: &Path) -> Result<String, String> {
    super::fichiers::ordinaire(dossier, true)?;
    let recu = dossier.join(RECU);
    super::fichiers::ordinaire(&recu, false)?;
    let attendu = crate::mises_a_jour::lire_borne(&recu, 64)?;
    let obtenu = empreinte(&dossier.join(EXE))?;
    if attendu != obtenu.as_bytes() {
        return Err("Application modifiée depuis son installation : fichiers conservés.".into());
    }
    Ok(obtenu)
}

pub(crate) fn composants(exe: &Path) -> Result<(PathBuf, bool), String> {
    let parent = exe.parent().ok_or("Emplacement du compagnon inconnu.")?;
    let inclus = parent.join(COMPOSANTS);
    if inclus.try_exists().map_err(|e| e.to_string())? {
        let paquet = PaquetVerifie::composants_compte(&inclus)?;
        paquet.verifier_version(&inclus)?;
        return Ok((inclus, paquet.manifeste().moteur_natif));
    }
    // Dossier du compagnon en cours d'exécution : sa propre version installée.
    let paquet = PaquetVerifie::ouvrir_installe(parent, crate::materiel::version_windows()?.build)?;
    paquet.verifier_version(parent)?;
    Ok((parent.to_path_buf(), paquet.manifeste().moteur_natif))
}

fn installer_dans(
    racine: &Path,
    source: &Path,
    paquet: Option<&PaquetVerifie>,
) -> Result<(), String> {
    let _verrou = verrou(racine)?;
    terminer_retrait(&racine.join("Accio PC - Application.retrait"))?;
    let dossier = racine.join(DOSSIER);
    let attendu = empreinte(source)?;
    if dossier
        .try_exists()
        .map_err(|e| format!("Dossier de l'application : {e}"))?
    {
        return if verifier_copie(&dossier)? == attendu {
            if let Some(p) = paquet {
                p.verifier_version(&dossier.join(COMPOSANTS))?;
            }
            Ok(())
        } else {
            Err(
                "Une autre version de l'application est installée. Retirez-la avant de continuer."
                    .into(),
            )
        };
    }
    let mut alea = [0; 16];
    getrandom::fill(&mut alea).map_err(|e| format!("Création du dossier de préparation : {e}"))?;
    let nom = u128::from_le_bytes(alea);
    let neuf = racine.join(format!("accio-appli-{nom:032x}.tmp"));
    std::fs::create_dir(&neuf).map_err(|e| format!("Préparation de l'application : {e}"))?;
    let resultat = (|| {
        std::fs::copy(source, neuf.join(EXE))
            .map_err(|e| format!("Copie de l'application : {e}"))?;
        std::fs::write(neuf.join(RECU), &attendu).map_err(|e| format!("Écriture du reçu : {e}"))?;
        if let Some(p) = paquet {
            let version =
                p.preparer_version(source.parent().ok_or("Dossier du paquet absent.")?, &neuf)?;
            std::fs::rename(version, neuf.join(COMPOSANTS))
                .map_err(|e| format!("Validation des composants du compte : {e}"))?;
        }
        verifier_copie(&neuf)?;
        std::fs::rename(&neuf, dossier).map_err(|e| format!("Installation de l'application : {e}"))
    })();
    if let Err(erreur) = resultat {
        super::fichiers::retirer_arbre(racine, &neuf)
            .map_err(|e| format!("{erreur}. Nettoyage : {e}"))?;
        return Err(erreur);
    }
    Ok(())
}

fn retirer_de(racine: &Path) -> Result<(), String> {
    let _verrou = verrou(racine)?;
    terminer_retrait(&racine.join("Accio PC - Application.retrait"))?;
    let dossier = racine.join(DOSSIER);
    if !dossier
        .try_exists()
        .map_err(|e| format!("Dossier de l'application : {e}"))?
    {
        return Ok(());
    }
    verifier_copie(&dossier)?;
    verifier_entrees(&dossier)?;
    let composants = dossier.join(COMPOSANTS);
    if composants.try_exists().map_err(|e| e.to_string())? {
        PaquetVerifie::composants_compte(&composants)?.verifier_version(&composants)?;
    }
    let retrait = racine.join("Accio PC - Application.retrait");
    std::fs::rename(&dossier, &retrait).map_err(|e| format!("Préparation du retrait : {e}"))?;
    terminer_retrait(&retrait)
}

fn verifier_entrees(dossier: &Path) -> Result<(), String> {
    super::fichiers::ordinaire(dossier, true)?;
    for entree in
        std::fs::read_dir(dossier).map_err(|e| format!("Inventaire de l'application : {e}"))?
    {
        let nom = entree
            .map_err(|e| format!("Fichier de l'application : {e}"))?
            .file_name();
        if nom != EXE && nom != RECU && nom != COMPOSANTS {
            return Err(
                "Un fichier tiers se trouve dans le dossier de l'application : retrait refusé."
                    .into(),
            );
        }
    }
    Ok(())
}

fn terminer_retrait(dossier: &Path) -> Result<(), String> {
    if !dossier
        .try_exists()
        .map_err(|e| format!("État du retrait : {e}"))?
    {
        return Ok(());
    }
    verifier_entrees(dossier)?;
    let inclus = dossier.join(COMPOSANTS);
    if inclus.try_exists().map_err(|e| e.to_string())? {
        retirer_composants(&inclus)?;
    }
    let exe = dossier.join(EXE);
    let recu = dossier.join(RECU);
    if exe
        .try_exists()
        .map_err(|e| format!("État de l'exécutable : {e}"))?
    {
        verifier_copie(dossier)?;
        std::fs::remove_file(exe).map_err(|e| format!("Retrait de l'exécutable : {e}"))?;
    }
    if recu
        .try_exists()
        .map_err(|e| format!("État du reçu : {e}"))?
    {
        super::fichiers::ordinaire(&recu, false)?;
        let octets = crate::mises_a_jour::lire_borne(&recu, 64)?;
        if octets.len() != 64 || !octets.iter().all(u8::is_ascii_hexdigit) {
            return Err("Reçu d'application non reconnu : retrait refusé.".into());
        }
        std::fs::remove_file(recu).map_err(|e| format!("Retrait du reçu : {e}"))?;
    }
    std::fs::remove_dir(dossier).map_err(|e| format!("Retrait du dossier de l'application : {e}"))
}

fn retirer_composants(dossier: &Path) -> Result<(), String> {
    super::fichiers::ordinaire(dossier, true)?;
    let manifeste = dossier.join("manifeste.json");
    let signature = dossier.join("manifeste.sig");
    if manifeste.try_exists().map_err(|e| e.to_string())? {
        let p = PaquetVerifie::composants_compte(dossier)?;
        p.verifier_entrees(dossier)?;
        for nom in ["engine", "licences"] {
            let arbre = dossier.join(nom);
            if arbre.try_exists().map_err(|e| e.to_string())? {
                super::fichiers::retirer_arbre(dossier, &arbre)?;
            }
        }
        let pont = dossier.join(crate::reseau::EXECUTABLE);
        if pont.try_exists().map_err(|e| e.to_string())? {
            std::fs::remove_file(pont).map_err(|e| e.to_string())?;
        }
        std::fs::remove_file(manifeste).map_err(|e| e.to_string())?;
    }
    if signature.try_exists().map_err(|e| e.to_string())? {
        super::fichiers::ordinaire(&signature, false)?;
        std::fs::remove_file(signature).map_err(|e| e.to_string())?;
    }
    std::fs::remove_dir(dossier).map_err(|e| format!("Retrait des composants du compte : {e}"))
}

pub fn executer(installer: bool) -> Result<(), String> {
    // SÛRETÉ : cette fonction sans paramètre examine uniquement le jeton du processus.
    if unsafe { IsUserAnAdmin() }.as_bool() {
        return Err("Lancez cette commande depuis la session utilisateur sans élévation.".into());
    }
    let racine = super::dossiers::connu(&FOLDERID_LocalAppData)?;
    if installer {
        let source =
            std::env::current_exe().map_err(|e| format!("Emplacement du compagnon : {e}"))?;
        let dossier = source.parent().ok_or("Emplacement du compagnon inconnu.")?;
        let paquet = PaquetVerifie::composants_compte(dossier)?;
        installer_dans(&racine, &source, Some(&paquet))
    } else {
        retirer_de(&racine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pose_relance_refus_de_modification_et_retrait() {
        let racine = std::env::temp_dir().join(format!("accio-appli-{}", std::process::id()));
        std::fs::create_dir(&racine).expect("dossier");
        let source = racine.join("source");
        std::fs::write(&source, b"version A").expect("source");
        installer_dans(&racine, &source, None).expect("pose");
        installer_dans(&racine, &source, None).expect("relance");
        let copie = racine.join(DOSSIER).join(EXE);
        std::fs::write(&copie, b"version B").expect("modification");
        let refus = retirer_de(&racine);
        let conserve = std::fs::read(&copie).expect("copie conservée");
        std::fs::write(&copie, b"version A").expect("restauration");
        retirer_de(&racine).expect("retrait");
        retirer_de(&racine).expect("second retrait");
        installer_dans(&racine, &source, None).expect("nouvelle pose");
        let retrait = racine.join("Accio PC - Application.retrait");
        std::fs::rename(racine.join(DOSSIER), &retrait).expect("retrait engagé");
        std::fs::remove_file(retrait.join(EXE)).expect("retrait partiel");
        retirer_de(&racine).expect("reprise du retrait");
        std::fs::remove_file(source).expect("retrait de la source");
        std::fs::remove_dir(racine).expect("aucune trace");
        assert!(refus.is_err());
        assert_eq!(conserve, b"version B");
    }
}
