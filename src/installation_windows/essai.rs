//! Essai élevé isolé des adaptateurs, sans pilote ni identité de réseau.
use super::{dossiers, pare_feu, service};
use crate::installation::{Composant, Progression};
use std::path::Path;
use std::time::{Duration, Instant};

struct Panne;
impl Composant for Panne {
    fn nom(&self) -> &'static str {
        "panne-synthétique"
    }
    fn present(&self) -> Result<bool, String> {
        Ok(false)
    }
    fn installer(&mut self) -> Result<(), String> {
        Err("Panne synthétique attendue.".into())
    }
    fn retirer(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }
}

pub(crate) fn moteur_pret() -> Result<(), String> {
    let fin = Instant::now() + Duration::from_secs(90);
    while Instant::now() < fin {
        if let Ok(client) = crate::canal::Client::connecter(Duration::from_secs(1)) {
            client.envoyer(&serde_json::json!({"id": 71, "demande": "etat"}))?;
            let limite = Instant::now() + Duration::from_secs(2);
            while Instant::now() < limite {
                if let Some(message) = client.recevoir(Duration::from_millis(250))?
                    && message["id"] == 71
                    && message
                        .pointer("/donnees/moteur/etat")
                        .and_then(|v| v.as_str())
                        == Some("pret")
                {
                    return Ok(());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("Moteur d'essai non prêt en 90 secondes.".into())
}

pub fn executer(moteur: &Path) -> Result<(), String> {
    let lieux = dossiers::Emplacements::systeme(true)?;
    if lieux.donnees.try_exists().map_err(|e| e.to_string())? {
        return Err("Dossier d'essai déjà présent : aucune modification.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let pont = exe
        .parent()
        .ok_or("Dossier du compagnon absent.")?
        .join("accio-pc-reseau.exe");
    for chemin in [&exe, &pont, &moteur.join(crate::config_moteur::EXECUTABLE)] {
        super::fichiers::ordinaire(chemin, false)?;
    }
    let base = crate::ports::choisir().ok_or("Aucune plage libre pour l'essai.")?;
    let reseau = crate::service::ReseauService {
        dossier: lieux.donnees.join("Reseau"),
        base,
    };
    let canal = crate::service::CanalService {
        natif: None,
        identifiants: lieux.donnees.join("Moteur/identifiants.dpapi"),
        essai: true,
    };
    let journal = lieux.donnees.join("service.log");
    let mut svc = service::Service {
        configuration: crate::service::configuration_installation(
            &crate::service::InstallationService {
                nom: lieux.nom_service,
                affichage: "Accio PC (installation d'essai)",
                executable: &exe,
                moteur,
                journal: &journal,
                reseau: Some(&reseau),
                canal: &canal,
                automatique: true,
            },
        ),
    };
    svc.configuration
        .launch_arguments
        .push("--coordination-diffusion-v1".into());
    let programmes = crate::pare_feu::Programmes {
        moteur: moteur.join(crate::config_moteur::EXECUTABLE),
        compagnon: exe,
        pont,
        base,
    };
    let mut feu = pare_feu::PareFeu {
        regles: crate::pare_feu::regles_installation(&programmes, true)?,
    };
    if svc.present()? || feu.present()? {
        return Err("Composant d'essai déjà présent.".into());
    }
    crate::dossiers::proteger(&lieux.donnees, crate::dossiers::SYSTEME)?;
    let mut donnees = dossiers::Donnees {
        racine: &lieux.donnees,
    };
    let mut recus = Vec::new();
    let mut garder = |recus: &[crate::installation::Recu]| {
        let octets = serde_json::to_vec(recus).map_err(|e| format!("Inventaire d'essai : {e}"))?;
        crate::config_moteur::ecrire_atomique(&lieux.donnees.join("installation.json"), &octets)
    };
    let mut suivre = |p: Progression| {
        println!("{} : {} ({} %)", p.etape, p.etat, p.pourcentage);
    };
    let resultat = (|| {
        let mut plan: [&mut dyn Composant; 3] = [&mut donnees, &mut feu, &mut svc];
        crate::installation::installer(&mut plan, &mut recus, &mut garder, &mut suivre)?;
        moteur_pret()?;
        let avant = recus.clone();
        crate::installation::installer(&mut plan, &mut recus, &mut garder, &mut suivre)?;
        if recus != avant {
            return Err("Inventaire changé à la relance.".into());
        }
        println!("Installation, moteur prêt et relance idempotente : réussis.");
        let manquant = lieux.donnees.join("Candidat-absent");
        if manquant.try_exists().map_err(|e| e.to_string())? {
            return Err("Dossier de panne synthétique occupé.".into());
        }
        let mut candidate = svc.configuration.clone();
        candidate.executable_path = manquant.join("accio-pc.exe");
        let cible = crate::pare_feu::Programmes {
            moteur: manquant.join(crate::config_moteur::EXECUTABLE),
            compagnon: candidate.executable_path.clone(),
            pont: manquant.join("accio-pc-reseau.exe"),
            base,
        };
        let cible = crate::pare_feu::regles_installation(&cible, true)?;
        let reservation = super::maintenance::reserver(&lieux.donnees.join("Moteur"))?
            .ok_or("Diffusion en cours pendant l'essai isolé.")?;
        let bascule = svc.basculer(&candidate, &feu.regles, &cible, &reservation, false);
        drop(reservation);
        if !bascule.is_err_and(|e| e.contains("version précédente redémarrée"))
            || !svc.present()?
            || !feu.present()?
        {
            return Err("Le service ou le pare-feu précédent n'a pas été rétabli.".into());
        }
        moteur_pret()?;
        println!("Échec de démarrage du candidat, anciennes règles et moteur rétablis.");
        let mut plan: [&mut dyn Composant; 3] = [&mut donnees, &mut feu, &mut svc];
        crate::installation::retirer(&mut plan, &mut recus, true, &mut garder, &mut suivre)?;
        for c in &plan {
            if c.present()? {
                return Err(format!("Composant restant après retrait : {}.", c.nom()));
            }
        }
        let mut panne = Panne;
        let mut plan: [&mut dyn Composant; 4] = [&mut donnees, &mut feu, &mut svc, &mut panne];
        let erreur =
            match crate::installation::installer(&mut plan, &mut recus, &mut garder, &mut suivre) {
                Err(e) => e,
                Ok(()) => return Err("La panne synthétique n'a pas été détectée.".into()),
            };
        if !erreur.contains("Panne synthétique attendue") || !recus.is_empty() {
            return Err(format!("Annulation incomplète : {erreur}"));
        }
        println!("Panne partielle et annulation des composants : réussies.");
        Ok(())
    })();
    // Même si une vérification échoue, le plan possède tous les reçus nécessaires au retrait.
    let mut panne = Panne;
    let mut plan: [&mut dyn Composant; 4] = [&mut donnees, &mut feu, &mut svc, &mut panne];
    let nettoyage =
        crate::installation::retirer(&mut plan, &mut recus, true, &mut garder, &mut suivre);
    nettoyage.map_err(|e| format!("Essai : {resultat:?} ; nettoyage : {e}"))?;
    if svc.present()? || feu.present()? || donnees.present()? {
        return Err("Trace de composant après nettoyage.".into());
    }
    super::fichiers::retirer_arbre(
        lieux.donnees.parent().ok_or("Parent absent.")?,
        &lieux.donnees,
    )?;
    println!("Service, règles, inventaire et données d'essai retirés.");
    resultat
}
