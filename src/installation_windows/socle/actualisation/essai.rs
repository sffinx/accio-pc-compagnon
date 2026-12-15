//! Exercice élevé de deux dossiers de version et de la reprise du reçu précédent.
use super::*;
use crate::installation::{Composant, Recu};
use crate::mises_a_jour::tests::{CleEssai, cle as cle_essai};
use crate::moteur::natif::Natif;
use std::os::windows::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

// Le canal du bureau refuse la session 0 de PowerShell Direct. Vérifier le moteur
// du profil isolé comme le service, avec son certificat et son jeton locaux.
fn attendre_moteur(espace: &Path, base: u16) -> Result<(), String> {
    let profil = espace.join("Moteur/Punktfunk");
    let port = crate::ports::port(base, crate::ports::ECART_ADMINISTRATION)
        .ok_or("Port du moteur de test invalide.")?;
    let fin = Instant::now() + Duration::from_secs(90);
    loop {
        let etat = Natif::charger(&profil, port).and_then(|moteur| {
            moteur.appareils()?;
            moteur.sessions()
        });
        match etat {
            Ok(sessions) if sessions.is_empty() => return Ok(()),
            Ok(_) => return Err("Diffusion inattendue sur le moteur de test.".into()),
            Err(e) if Instant::now() >= fin => {
                return Err(format!(
                    "Moteur de test indisponible après 90 secondes : {e}"
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

fn poser(source: &Path, dossier: &Path, m: &Manifeste, cle: &CleEssai) -> Result<(), String> {
    std::fs::create_dir(dossier).map_err(|e| e.to_string())?;
    fichiers::copier(m, source, dossier)?;
    let json = serde_json::to_vec(m).map_err(|e| e.to_string())?;
    std::fs::write(dossier.join("manifeste.sig"), cle.sign(&json)).map_err(|e| e.to_string())?;
    std::fs::write(dossier.join("manifeste.json"), json).map_err(|e| e.to_string())
}

#[test]
#[ignore = "essai administrateur sur un paquet de développement copié dans Program Files"]
fn activation_et_reprise_windows() -> Result<(), String> {
    let lieux = dossiers::Emplacements::systeme(true)?;
    let programmes = lieux.programmes.parent().ok_or("Program Files absent.")?;
    let source = programmes.join("AccioPC-Validation-Bascule-T2/Paquet");
    fichiers::ordinaire(&source, true)?;
    let mut m: Manifeste = serde_json::from_slice(&crate::mises_a_jour::lire_borne(
        &source.join("manifeste.json"),
        crate::mises_a_jour::MANIFESTE_MAX as u64,
    )?)
    .map_err(|e| e.to_string())?;
    crate::mises_a_jour::verifier_fichiers(&m, &source)?;
    if existe(&lieux.programmes)?
        || existe(&lieux.donnees)?
        || crate::ecran_virtuel::nombre_peripheriques()? != 0
    {
        return Err("Environnement d'essai occupé.".into());
    }
    let base = crate::ports::choisir().ok_or("Aucune plage disponible.")?;
    let cle = cle_essai();
    let publique = cle.cles();
    let windows = crate::materiel::version_windows()?.build;
    crate::dossiers::proteger(&lieux.programmes, dossiers::PROGRAMMES)?;
    let versions = lieux.programmes.join("Versions");
    crate::dossiers::proteger(&versions, crate::dossiers::SYSTEME)?;
    let inventaire = versions.join("installation.json");
    m.sequence = 4;
    m.source_mise_a_jour = Some("https://publication.invalid/essai".into());
    poser(&source, &versions.join("4"), &m, &cle)?;
    crate::dossiers::appliquer(&versions.join("4"), dossiers::PROGRAMMES)?;
    let ancien = version(&versions, 4, windows, publique)?;
    let mut etat = Etat::nouveau(4, base, true, true, true);
    etat.espace_cree = true;
    etat.version_creee = true;
    let espace = espace_donnees(&lieux, &etat, true)?;
    let (mut service, mut feu) = execution(&lieux, &versions.join("4"), &espace, base, &ancien)?;
    let mut donnees = dossiers::Donnees { racine: &espace };
    let mut tache =
        crate::installation_windows::tache::Tache::nouvelle(&versions.join("4"), true, true);
    let suivante =
        crate::installation_windows::tache::Tache::nouvelle(&versions.join("5"), true, true);
    if service.present()? || feu.present()? || tache.present()? {
        return Err("Service, tâche ou pare-feu d'essai préexistant.".into());
    }
    let mut recus: Vec<Recu> = Vec::new();
    let resultat = (|| {
        crate::installation::installer(
            &mut [&mut donnees, &mut feu, &mut service, &mut tache],
            &mut recus,
            &mut |_| Ok(()),
            &mut |_| {},
        )?;
        etat.composants = recus.clone();
        etat.garder(&inventaire)?;
        let cache = crate::installation_windows::socle::cache_telechargement(&versions)?;
        m.sequence = 5;
        let suivant = cache.join("5");
        poser(&source, &suivant, &m, &cle)?;
        let recu = crate::mises_a_jour::verifier_paquet_avec_cle(
            &suivant,
            publique,
            crate::mises_a_jour::Origine::Paquet,
            0,
            Version::default(),
            windows,
        )?
        .recu();
        std::fs::write(cache.join("dernier-manifeste"), recu).map_err(|e| e.to_string())?;
        attendre_moteur(&espace, base)?;
        let flux = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(1)
            .open(espace.join("Moteur/diffusion.lock"))
            .map_err(|e| e.to_string())?;
        assert!(activer_dans(&lieux, publique)?.contains("Diffusion en cours"));
        assert!(service.present()? && feu.present()?);
        drop(flux);
        // Le même état que juste avant l'arrêt est durable si la machine s'arrête après le redémarrage du candidat.
        let mut interrompu = Etat::lire(&inventaire)?;
        interrompu
            .transition
            .as_mut()
            .ok_or("Reçu de préparation absent.")?
            .bascule_commencee = true;
        assert_eq!(activer_dans(&lieux, publique)?, "Version activée.");
        let nouvelle = version(&versions, 5, windows, publique)?;
        let (candidate, futur) = execution(&lieux, &versions.join("5"), &espace, base, &nouvelle)?;
        if !candidate.present()? || !futur.present()? || !suivante.present()? {
            return Err("Service, règles ou tâche du candidat absents.".into());
        }
        attendre_moteur(&espace, base)?;
        assert_eq!(Etat::lire(&inventaire)?.sequence, 5);
        interrompu.garder(&inventaire)?;
        assert!(activer_dans(&lieux, publique)?.contains("Version précédente rétablie"));
        attendre_moteur(&espace, base)?;
        let relu = Etat::lire(&inventaire)?;
        assert!(service.present()? && feu.present()?);
        assert!(relu.sequence == 4 && relu.refusee == 5 && relu.transition.is_none());
        if !tache.present()? {
            return Err("Tâche du service précédent absente.".into());
        }
        assert!(activer_dans(&lieux, publique).is_err());
        assert!(!existe(&versions.join("5"))?);
        println!(
            "Flux respecté. Candidat actif et moteur prêt. Reprise et refus du rejeu vérifiés."
        );
        Ok(())
    })();
    crate::installation::retirer(
        &mut [&mut donnees, &mut feu, &mut service, &mut tache],
        &mut recus,
        true,
        &mut |_| Ok(()),
        &mut |_| {},
    )?;
    if service.present()? || feu.present()? || tache.present()? {
        return Err("Service, règle ou tâche d'essai encore présent.".into());
    }
    fichiers::retirer_arbre(programmes, &lieux.programmes)?;
    fichiers::retirer_arbre(
        lieux.donnees.parent().ok_or("ProgramData absent.")?,
        &lieux.donnees,
    )?;
    resultat
}
