//! Installation de l'exécutable pour le compte connecté, indépendante du service.
mod raccourci;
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

pub(super) fn empreinte(fichier: &Path) -> Result<String, String> {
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
        paquet.verifier_executable_compte(&empreinte(exe)?)?;
        return Ok((inclus, paquet.manifeste().moteur_natif));
    }
    // Dossier du compagnon en cours d'exécution : sa propre version installée.
    let paquet = PaquetVerifie::ouvrir_installe(parent, crate::materiel::version_windows()?.build)?;
    paquet.verifier_version(parent)?;
    Ok((parent.to_path_buf(), paquet.manifeste().moteur_natif))
}

// Le nom fixe permet de reprendre une coupure entre les deux renommages.
// Aucun fichier de réglages ou d'identité ne se trouve dans ce répertoire.
fn reprendre_copie(racine: &Path) -> Result<(), String> {
    let ancienne = racine.join("Accio PC - Application.precedente");
    if !super::socle::existe(&ancienne)? {
        return Ok(());
    }
    let cible = racine.join(DOSSIER);
    if super::socle::existe(&cible)? {
        verifier_copie(&cible)?;
        verifier_entrees(&cible)?;
        let composants = cible.join(COMPOSANTS);
        PaquetVerifie::composants_compte(&composants)?.verifier_version(&composants)?;
        return terminer_retrait(&ancienne);
    }
    verifier_copie(&ancienne)?;
    verifier_entrees(&ancienne)?;
    let composants = ancienne.join(COMPOSANTS);
    PaquetVerifie::composants_compte(&composants)?.verifier_version(&composants)?;
    std::fs::rename(ancienne, cible).map_err(|e| format!("Restauration de l’application : {e}"))
}

fn installer_dans(
    racine: &Path,
    source: &Path,
    paquet: Option<&PaquetVerifie>,
) -> Result<(), String> {
    let _verrou = verrou(racine)?;
    reprendre_copie(racine)?;
    terminer_retrait(&racine.join("Accio PC - Application.retrait"))?;
    let dossier = racine.join(DOSSIER);
    let attendu = empreinte(source)?;
    let remplacement = super::socle::existe(&dossier)?;
    if let Some(p) = paquet {
        if p.ancien_format() {
            return Err("La mise à niveau du profil exige une signature hybride.".into());
        }
        p.verifier_executable_compte(&attendu)?;
    }
    if remplacement {
        let ancien = verifier_copie(&dossier)?;
        verifier_entrees(&dossier)?;
        let Some(p) = paquet else {
            return if ancien == attendu {
                Ok(())
            } else {
                Err("Paquet signé requis.".into())
            };
        };
        let composants = dossier.join(COMPOSANTS);
        let precedent = PaquetVerifie::composants_compte(&composants)?;
        precedent.verifier_version(&composants)?;
        precedent.verifier_executable_compte(&ancien)?;
        if p.manifeste().sequence == precedent.manifeste().sequence {
            return p.verifier_version(&composants);
        }
        if p.manifeste().sequence < precedent.manifeste().sequence
            || p.manifeste().version < precedent.manifeste().version
        {
            return Err("Une version plus récente est déjà installée.".into());
        }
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
        let precedente = racine.join("Accio PC - Application.precedente");
        if remplacement {
            std::fs::rename(&dossier, &precedente)
                .map_err(|e| format!("Préservation de la version précédente : {e}"))?;
        }
        if let Err(e) = std::fs::rename(&neuf, &dossier) {
            if remplacement {
                std::fs::rename(&precedente, &dossier)
                    .map_err(|r| format!("Installation : {e}. Restauration à reprendre : {r}"))?;
            }
            return Err(format!("Installation de l’application : {e}"));
        }
        Ok(())
    })();
    if let Err(erreur) = resultat {
        super::fichiers::retirer_arbre(racine, &neuf)
            .map_err(|e| format!("{erreur}. Nettoyage : {e}"))?;
        return Err(erreur);
    }
    if remplacement {
        reprendre_copie(racine)?;
    }
    Ok(())
}

fn retirer_de(racine: &Path) -> Result<(), String> {
    let _verrou = verrou(racine)?;
    reprendre_copie(racine)?;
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
        for nom in [crate::reseau::EXECUTABLE, "accio-pc-bureau.exe"] {
            let fichier = dossier.join(nom);
            if fichier.try_exists().map_err(|e| e.to_string())? {
                std::fs::remove_file(fichier).map_err(|e| e.to_string())?;
            }
        }
        std::fs::remove_file(manifeste).map_err(|e| e.to_string())?;
    }
    if signature.try_exists().map_err(|e| e.to_string())? {
        super::fichiers::ordinaire(&signature, false)?;
        std::fs::remove_file(signature).map_err(|e| e.to_string())?;
    }
    std::fs::remove_dir(dossier).map_err(|e| format!("Retrait des composants du compte : {e}"))
}

/// N’exécuter que la copie de maintenance du compte. Ni ligne de commande
/// provenant du registre, ni chemin arbitraire, ni élévation dans le bureau.
fn ouvrir_maintenance(recu: &str, option: Option<&str>) -> Result<std::process::Child, String> {
    use std::os::windows::process::CommandExt;
    // SÛRETÉ : examine le jeton du processus appelant.
    if unsafe { IsUserAnAdmin() }.as_bool()
        || recu.len() != 64
        || !recu.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Reçu de maintenance invalide.".into());
    }
    let dossier = super::dossiers::connu(&FOLDERID_LocalAppData)?.join("Accio PC - Maintenance");
    super::fichiers::ordinaire(&dossier, true)?;
    let exe = dossier.join(format!("{recu}.exe"));
    // Bloquer le remplacement de ce fichier entre la vérification et le lancement.
    let _lecture = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&exe)
        .map_err(|e| format!("Programme de maintenance inaccessible : {e}"))?;
    if !empreinte(&exe)?.eq_ignore_ascii_case(recu) {
        return Err("Programme de maintenance modifié.".into());
    }
    let mut lancer = std::process::Command::new(&exe);
    lancer.current_dir(dossier).creation_flags(0x0800_0000);
    if let Some(option) = option {
        lancer.arg(option);
    }
    lancer
        .spawn()
        .map_err(|e| format!("Ouverture de la maintenance : {e}"))
}

pub fn politique_depuis_bureau(recu: &str, choix: bool) -> Result<(), String> {
    let option = if choix {
        "--ajouter-politique"
    } else {
        "--retirer-politique"
    };
    let statut = ouvrir_maintenance(recu, Some(option))?
        .wait()
        .map_err(|e| e.to_string())?;
    if !statut.success() {
        return Err("Modification de la politique interrompue.".into());
    }
    Ok(())
}

pub fn maintenance_depuis_bureau(recu: &str, retrait: bool) -> Result<(), String> {
    if retrait {
        // La confirmation de retrait reste indépendante du bureau.
        ouvrir_maintenance(recu, Some("--desinstaller"))?;
        return Ok(());
    }
    // Appelé sur le fil de connexion uniquement lorsque le service ne répond plus.
    let statut = ouvrir_maintenance(recu, Some("--retablir"))?
        .wait()
        .map_err(|e| format!("Attente du service : {e}"))?;
    if !statut.success() {
        return Err("Service non rétabli.".into());
    }
    Ok(())
}

const BUREAU: &str = "accio-pc-bureau.exe";

// Une mise à jour par le service peut avoir dépassé l’EXE de maintenance conservé.
// La version du registre n’est pas une preuve de la version installée.
fn comparer_bureau(source: &Path, compte: &Path) -> Result<Option<String>, String> {
    let assistant = PaquetVerifie::composants_compte(source)?;
    let dossier = compte.join(COMPOSANTS);
    let local = PaquetVerifie::composants_compte(&dossier)?;
    let avant = assistant.manifeste();
    let apres = local.manifeste();
    if assistant.ancien_format() || local.ancien_format() {
        return Err("La vérification du bureau exige les deux signatures.".into());
    }
    if avant.sequence == apres.sequence && assistant.recu() != local.recu() {
        return Err("Deux manifestes différents portent le même numéro.".into());
    }
    if avant.sequence >= apres.sequence && avant.version >= apres.version {
        return Ok(None);
    }
    let bureau = apres
        .fichiers
        .iter()
        .find(|f| f.chemin == BUREAU)
        .ok_or("Bureau absent de la version installée.")?;
    verifier_entrees(compte)?;
    local.verifier_executable_compte(&verifier_copie(compte)?)?;
    local.verifier_version(&dossier)?;
    Ok(Some(bureau.sha256.to_ascii_uppercase()))
}

pub fn bureau_plus_recent() -> Result<Option<String>, String> {
    let compte = profil_du_bureau()?.join(DOSSIER);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    comparer_bureau(
        exe.parent().ok_or("Dossier de maintenance inconnu.")?,
        &compte,
    )
}

fn profil_du_bureau() -> Result<PathBuf, String> {
    // SÛRETÉ : seul le jeton du processus courant est consulté.
    if unsafe { IsUserAnAdmin() }.as_bool() {
        return Err("La mise à jour du compte exige un bureau sans élévation.".into());
    }
    super::dossiers::connu(&FOLDERID_LocalAppData)
}

fn source_du_bureau(sequence: u64) -> Result<PathBuf, String> {
    let source = super::dossiers::Emplacements::systeme(false)?
        .programmes
        .join("Versions")
        .join(sequence.to_string());
    super::fichiers::ordinaire(&source, true)?;
    Ok(source)
}

fn candidat(source: &Path, compte: &Path, sequence: u64) -> Result<PaquetVerifie, String> {
    let precedent = PaquetVerifie::composants_compte(&compte.join(COMPOSANTS))?;
    let m = precedent.manifeste();
    let paquet = PaquetVerifie::ouvrir(
        source,
        m.sequence,
        m.version,
        crate::materiel::version_windows()?.build,
    )?;
    if paquet.manifeste().sequence != sequence
        || !paquet
            .manifeste()
            .fichiers
            .iter()
            .any(|f| f.chemin == BUREAU)
    {
        return Err("Le bureau ne correspond pas à la version active.".into());
    }
    Ok(paquet)
}

pub enum EtatBureau {
    SansAction,
    Ajour(crate::mises_a_jour::Version),
    Synchroniser(PathBuf),
}

/// Le service annonce uniquement un numéro. Aucun chemin exécutable reçu sur le canal.
pub fn preparer_bureau(sequence: u64) -> Result<EtatBureau, String> {
    let compte = profil_du_bureau()?.join(DOSSIER);
    let dossier = compte.join(COMPOSANTS);
    if std::env::current_exe().map_err(|e| e.to_string())? != dossier.join(BUREAU) {
        return Ok(EtatBureau::SansAction);
    }
    let local = PaquetVerifie::composants_compte(&dossier)?;
    if local.manifeste().sequence == sequence {
        return Ok(EtatBureau::Ajour(local.manifeste().version));
    }
    if local.manifeste().sequence > sequence {
        return Ok(EtatBureau::SansAction);
    }
    let source = source_du_bureau(sequence)?;
    candidat(&source, &compte, sequence)?;
    Ok(EtatBureau::Synchroniser(source.join(BUREAU)))
}

/// Le nouveau bureau s’exécute temporairement depuis la version protégée.
pub fn synchroniser_bureau(sequence: u64) -> Result<PathBuf, String> {
    let racine = profil_du_bureau()?;
    let source = source_du_bureau(sequence)?;
    if std::env::current_exe().map_err(|e| e.to_string())? != source.join(BUREAU) {
        return Err("Seul le bureau de la version active peut terminer la mise à jour.".into());
    }
    let bureau = synchroniser_compte(&racine, &source, sequence)?;
    raccourci::menu(&bureau, true)?;
    Ok(bureau)
}

fn synchroniser_compte(racine: &Path, source: &Path, sequence: u64) -> Result<PathBuf, String> {
    let compte = racine.join(DOSSIER);
    let paquet = candidat(source, &compte, sequence)?;
    let inclus = PaquetVerifie::composants_compte(source)?;
    if inclus.recu() != paquet.recu() {
        return Err("Le manifeste a changé pendant la mise à jour.".into());
    }
    installer_dans(racine, &source.join(EXE), Some(&inclus))?;
    let composants = compte.join(COMPOSANTS);
    inclus.verifier_version(&composants)?;
    Ok(composants.join(BUREAU))
}

pub fn executer(installer: bool) -> Result<(), String> {
    // SÛRETÉ : cette fonction sans paramètre examine uniquement le jeton du processus.
    if unsafe { IsUserAnAdmin() }.as_bool() {
        return Err("Lancez cette commande depuis la session utilisateur sans élévation.".into());
    }
    let racine = super::dossiers::connu(&FOLDERID_LocalAppData)?;
    let bureau = racine.join(DOSSIER).join(COMPOSANTS).join(BUREAU);
    if installer {
        let source =
            std::env::current_exe().map_err(|e| format!("Emplacement du compagnon : {e}"))?;
        let dossier = source.parent().ok_or("Emplacement du compagnon inconnu.")?;
        let paquet = PaquetVerifie::composants_compte(dossier)?;
        installer_dans(&racine, &source, Some(&paquet))?;
        if paquet
            .manifeste()
            .fichiers
            .iter()
            .any(|f| f.chemin == BUREAU)
        {
            raccourci::menu(&bureau, true)?;
        }
        Ok(())
    } else {
        retirer_de(&racine)?;
        raccourci::menu(&bureau, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "deux paquets locaux signés successifs, aucune modification du profil réel"]
    fn mise_a_niveau_signee_du_compte() -> Result<(), String> {
        let racine =
            std::env::temp_dir().join(format!("accio-profil-signe-{}", std::process::id()));
        std::fs::create_dir(&racine).map_err(|e| e.to_string())?;
        let source = |nom| {
            std::env::var_os(nom)
                .map(PathBuf::from)
                .ok_or("Paquet absent")
        };
        let precedent = source("ACCIO_PAQUET_PRECEDENT")?;
        let suivant = source("ACCIO_PAQUET_SUIVANT")?;
        let installer = |p: &Path| {
            installer_dans(
                &racine,
                &p.join(EXE),
                Some(&PaquetVerifie::composants_compte(p)?),
            )
        };
        installer(&precedent)?;
        let futur = PaquetVerifie::composants_compte(&suivant)?;
        if futur
            .manifeste()
            .fichiers
            .iter()
            .any(|f| f.chemin == BUREAU)
        {
            let n = futur.manifeste().sequence;
            assert!(candidat(&suivant, &racine.join(DOSSIER), n + 1).is_err());
            assert_eq!(
                candidat(&suivant, &racine.join(DOSSIER), n)?.recu(),
                futur.recu()
            );
            assert!(synchroniser_compte(&racine, &suivant, n + 1).is_err());
            let cible = racine.join(DOSSIER).join(COMPOSANTS);
            let ancien = PaquetVerifie::composants_compte(&cible)?;
            assert!(ancien.manifeste().sequence < n);
            let bureau = synchroniser_compte(&racine, &suivant, n)?;
            assert_eq!(bureau, cible.join(BUREAU));
            assert_eq!(empreinte(&bureau)?, empreinte(&suivant.join(BUREAU))?);
            assert_eq!(
                PaquetVerifie::composants_compte(&cible)?.recu(),
                futur.recu()
            );
            assert!(synchroniser_compte(&racine, &precedent, ancien.manifeste().sequence).is_err());
        }
        std::fs::rename(
            racine.join(DOSSIER),
            racine.join("Accio PC - Application.precedente"),
        )
        .map_err(|e| e.to_string())?;
        installer(&suivant)?;
        installer(&suivant)?;
        assert!(installer(&precedent).is_err());
        let compte = racine.join(DOSSIER);
        assert_eq!(comparer_bureau(&suivant, &compte)?, None);
        if futur
            .manifeste()
            .fichiers
            .iter()
            .any(|f| f.chemin == BUREAU)
        {
            let bureau = compte.join(COMPOSANTS).join(BUREAU);
            assert_eq!(
                comparer_bureau(&precedent, &compte)?,
                Some(empreinte(&bureau)?.to_ascii_uppercase())
            );
            std::fs::write(&bureau, b"incomplet").map_err(|e| e.to_string())?;
            assert!(comparer_bureau(&precedent, &compte).is_err());
            std::fs::copy(suivant.join(BUREAU), bureau).map_err(|e| e.to_string())?;
        } else {
            assert!(comparer_bureau(&precedent, &compte).is_err());
        }
        assert_eq!(
            verifier_copie(&racine.join(DOSSIER))?,
            empreinte(&suivant.join(EXE))?
        );
        retirer_de(&racine)?;
        std::fs::remove_dir(&racine).map_err(|e| e.to_string())
    }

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
