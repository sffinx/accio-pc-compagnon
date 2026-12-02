//! Accio PC, compagnon PC : point d'entrée.
//!
//! - `accio-pc materiel [--json]` : le matériel utile au streaming.
//! - `accio-pc essai-association [--retirer-ensuite]` : prototype de l'association par QR code,
//!   avec le moteur d'essai d'`outils/moteur-essai.ps1` (développement seulement).
//! - `accio-pc essai-service installer|retirer` : service d'essai qui lance le moteur d'essai
//!   dans la session ouverte (droits d'administrateur).
//! - `accio-pc essai-ecran installer <inf> | afficher <largeur> <hauteur> <hz> | masquer | retirer` :
//!   écran virtuel d'Accio PC (droits d'administrateur).
//! - `accio-pc essai-moteur fermer-appli` : ferme l'appli en cours du moteur d'essai (essais).
//! - `accio-pc essai-reseau [--base <port>]` : pont réseau (accès partout) vers le moteur d'essai,
//!   commandes au clavier ; `accio-pc-reseau.exe` doit être à côté (voir `reseau/pont`).
//! - `accio-pc service --nom <nom> --moteur <dossier> --journal <fichier> [--reseau <dossier>
//!   --base <port>]` : lancé par Windows ; avec `--reseau`, le service lance aussi le pont réseau.
//! - `accio-pc arreter-moteur <pid>` : lancé par le service, arrête le moteur proprement.
//! - `accio-pc session-ecran debut [<largeur> <hauteur> <hz>] | fin` : lancé par le moteur au début
//!   et à la fin de chaque session (commandes de préparation, élevées) ; écran du PC éteint pendant
//!   la session, écran virtuel au mode de l'appareil (par défaut `SUNSHINE_CLIENT_WIDTH`, `_HEIGHT`,
//!   `_FPS`, donnés par le moteur).
//!
//! Le reste suit les étapes du document de conception (voir `AGENTS.md`).

mod association;
#[cfg(windows)]
mod dossiers;
#[cfg(windows)]
mod ecran_virtuel;
mod materiel;
mod moteur;
mod reseau;
#[cfg(windows)]
mod service;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "Usage : accio-pc materiel [--json]
       accio-pc essai-association [--retirer-ensuite]
       accio-pc essai-service installer|retirer
       accio-pc essai-reseau [--base <port>]
       accio-pc essai-moteur fermer-appli
       accio-pc essai-ecran installer <inf> | afficher <largeur> <hauteur> <hz> [--journal] | masquer | lister | disposition | retirer
       accio-pc session-ecran debut [<largeur> <hauteur> <hz>] | fin";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("materiel") => afficher_materiel(args.iter().any(|a| a == "--json")),
        Some("essai-association") => {
            match essai_association(args.iter().any(|a| a == "--retirer-ensuite")) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("Association impossible : {e}");
                    ExitCode::FAILURE
                }
            }
        }
        #[cfg(windows)]
        Some("service") => {
            let valeur = |cle: &str| {
                args.iter()
                    .position(|a| a == cle)
                    .and_then(|i| args.get(i + 1))
                    .map(PathBuf::from)
            };
            let base = valeur("--base").map(|b| b.to_string_lossy().parse::<u16>());
            let reseau = match (valeur("--reseau"), base) {
                (None, None) => Ok(None),
                (Some(dossier), Some(Ok(base))) => {
                    Ok(Some(service::ReseauService { dossier, base }))
                }
                _ => Err("--reseau et --base vont ensemble (port valide)".to_owned()),
            };
            match (
                valeur("--nom"),
                valeur("--moteur"),
                valeur("--journal"),
                reseau,
            ) {
                (Some(nom), Some(moteur), Some(journal), Ok(reseau)) => resultat(
                    service::executer(&nom.to_string_lossy(), &moteur, &journal, reseau),
                ),
                (_, _, _, Err(e)) => resultat(Err(e)),
                _ => resultat(Err("paramètres du service incomplets".into())),
            }
        }
        #[cfg(windows)]
        Some("arreter-moteur") => match args.get(1).and_then(|p| p.parse::<u32>().ok()) {
            Some(pid) => resultat(service::envoyer_ctrl_c(pid)),
            None => resultat(Err("numéro de processus attendu".into())),
        },
        Some("essai-reseau") => resultat(essai_reseau(&args[1..])),
        Some("essai-moteur") => resultat(essai_moteur(&args[1..])),
        #[cfg(windows)]
        Some("essai-service") => resultat(essai_service(args.get(1).map(String::as_str))),
        #[cfg(windows)]
        Some("essai-ecran") => resultat(essai_ecran(&args[1..])),
        #[cfg(windows)]
        Some("session-ecran") => resultat(session_ecran(&args[1..])),
        Some("--version" | "-V") => {
            println!("accio-pc {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn resultat(r: Result<(), String>) -> ExitCode {
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn dossier_dev() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .map(|d| Path::new(&d).join("AccioPC-dev"))
        .ok_or_else(|| "LOCALAPPDATA absent".into())
}

/// Service d'essai : lance le moteur d'essai (`outils/moteur-essai.ps1 -Preparer`) et le pont
/// réseau vers lui. Tout son état est dans `ProgramData\AccioPC-essai`.
#[cfg(windows)]
fn essai_service(action: Option<&str>) -> Result<(), String> {
    const NOM: &str = "AccioPCEssai";
    let racine = std::env::var_os("ProgramData")
        .map(|d| Path::new(&d).join("AccioPC-essai"))
        .ok_or("ProgramData absent")?;
    let journal = racine.join("service.log");
    match action {
        Some("installer") => {
            let moteur = dossier_dev()?.join("moteur");
            let infos = moteur.join("accio-essai.json");
            if !moteur.join("sunshine.exe").exists() || !infos.exists() {
                return Err(format!(
                    "moteur d'essai absent de {} (outils/moteur-essai.ps1 -Preparer)",
                    moteur.display()
                ));
            }
            let texte = std::fs::read_to_string(&infos)
                .map_err(|e| format!("{} : {e}", infos.display()))?;
            let essai: MoteurEssai = serde_json::from_str(texte.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("{} : {e}", infos.display()))?;
            let exe = reseau::chemin_exe()?;
            if !exe.is_file() {
                return Err(format!(
                    "{} absent : dans reseau/pont, go build -tags ts_omit_logtail -o {}",
                    exe.display(),
                    exe.display()
                ));
            }
            dossiers::proteger(&racine, dossiers::SYSTEME)?;
            let reseau = service::ReseauService {
                dossier: racine.join("reseau"),
                base: essai.port,
            };
            service::installer(NOM, "Accio PC (essai)", &moteur, &journal, Some(&reseau))?;
            println!(
                "Service {NOM} installé et démarré. Journal : {}",
                journal.display()
            );
            Ok(())
        }
        Some("retirer") => {
            service::retirer(NOM)?;
            println!("Service {NOM} arrêté et supprimé.");
            Ok(())
        }
        _ => Err("essai-service installer|retirer".into()),
    }
}

/// Réglages de l'écran virtuel : `ProgramData\Accio PC\EcranVirtuel`
#[cfg(windows)]
fn dossier_ecran() -> Result<PathBuf, String> {
    std::env::var_os("ProgramData")
        .map(|d| Path::new(&d).join("Accio PC").join("EcranVirtuel"))
        .ok_or_else(|| "ProgramData absent".into())
}

/// Début et fin de session, lancés par le moteur. Chaque résultat va aussi dans
/// `<réglages de l'écran>\session.log` : le moteur ne garde pas la sortie de ses commandes.
#[cfg(windows)]
fn session_ecran(args: &[String]) -> Result<(), String> {
    let dossier = dossier_ecran()?;
    let nombre = |i: usize, variable: &str| -> Result<u32, String> {
        args.get(i)
            .cloned()
            .or_else(|| std::env::var(variable).ok())
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&v| v > 0)
            .ok_or_else(|| format!("{variable} absent ou invalide"))
    };
    let r = match args.first().map(String::as_str) {
        Some("debut") => (|| {
            let (l, h, f) = (
                nombre(1, "SUNSHINE_CLIENT_WIDTH")?,
                nombre(2, "SUNSHINE_CLIENT_HEIGHT")?,
                nombre(3, "SUNSHINE_CLIENT_FPS")?,
            );
            ecran_virtuel::debut_session(&dossier, l, h, f)
        })()
        .map(|m| format!("Début de session : {m}"))
        .map_err(|e| format!("Début de session impossible : {e}")),
        Some("fin") => ecran_virtuel::fin_session()
            .map(|m| format!("Fin de session : {m}"))
            .map_err(|e| format!("Fin de session incomplète : {e}")),
        _ => return Err("session-ecran debut [<largeur> <hauteur> <hz>] | fin".into()),
    };
    let ligne = match &r {
        Ok(m) | Err(m) => m.clone(),
    };
    // SAFETY: fonction sans paramètre d'entrée.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let horodatee = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {ligne}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dossier.join("session.log"))
    {
        use std::io::Write as _;
        let _ = f.write_all(horodatee.as_bytes());
    }
    let m = r?;
    println!("{m}");
    Ok(())
}

/// Écran virtuel : installation, affichage à une définition donnée, masquage, retrait
#[cfg(windows)]
fn essai_ecran(args: &[String]) -> Result<(), String> {
    let dossier = dossier_ecran()?;
    let nombre = |i: usize| {
        args.get(i)
            .and_then(|v| v.parse::<u32>().ok())
            .ok_or_else(|| format!("nombre attendu en position {i}"))
    };
    match args.first().map(String::as_str) {
        Some("installer") => {
            let inf = args
                .get(1)
                .map(PathBuf::from)
                .ok_or("chemin de l'INF attendu")?;
            ecran_virtuel::preparer(&dossier)?;
            ecran_virtuel::ecrire_reglages(&dossier, 0, 1920, 1080, 60, false)?;
            let redemarrer = ecran_virtuel::installer(&inf)?;
            // Hors session, aucun écran virtuel : le pilote en affiche toujours au moins un
            ecran_virtuel::activer(false)?;
            println!(
                "Pilote installé et désactivé{}",
                if redemarrer {
                    " (Windows demande un redémarrage)"
                } else {
                    ""
                }
            );
            Ok(())
        }
        Some("afficher") => {
            let journal = args.iter().any(|a| a == "--journal");
            let nom =
                ecran_virtuel::afficher(&dossier, nombre(1)?, nombre(2)?, nombre(3)?, journal)?;
            println!("Écran virtuel affiché : {nom}");
            Ok(())
        }
        Some("lister") => {
            for ligne in ecran_virtuel::lister() {
                println!("{ligne}");
            }
            Ok(())
        }
        Some("disposition") => {
            for ligne in ecran_virtuel::decrire_disposition()? {
                println!("{ligne}");
            }
            Ok(())
        }
        Some("masquer") => {
            let n = ecran_virtuel::activer(false)?;
            println!("Écran virtuel masqué ({n} périphérique désactivé)");
            Ok(())
        }
        Some("retirer") => {
            let n = ecran_virtuel::retirer()?;
            ecran_virtuel::nettoyer(&dossier)?;
            println!("Périphériques retirés : {n}");
            Ok(())
        }
        _ => Err(
            "essai-ecran installer <inf> | afficher <largeur> <hauteur> <hz> | masquer | retirer"
                .into(),
        ),
    }
}

/// Pont réseau d'essai : le nœud du compagnon, dans le compte de l'utilisateur, relaie vers le
/// moteur d'essai (`outils/moteur-essai.ps1`, port 51989 par défaut). Sans droits
/// d'administrateur : son état est dans le dossier de développement.
fn essai_reseau(args: &[String]) -> Result<(), String> {
    use std::io::BufRead;
    let base = match args.iter().position(|a| a == "--base") {
        Some(i) => args
            .get(i + 1)
            .and_then(|v| v.parse::<u16>().ok())
            .ok_or("port de base attendu après --base")?,
        None => 51989,
    };
    let exe = reseau::chemin_exe()?;
    if !exe.is_file() {
        return Err(format!(
            "{} absent : dans reseau/pont, go build -tags ts_omit_logtail -o {}",
            exe.display(),
            exe.display()
        ));
    }
    let dossier = dossier_dev()?.join("reseau");
    let nom = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "pc".into());
    let mut pont = reseau::Pont::lancer(
        &reseau::Reglages {
            exe: &exe,
            dossier: &dossier,
            nom: &nom,
            base,
        },
        afficher_etat_reseau,
        |ligne| eprintln!("{ligne}"),
    )?;
    println!("Commandes : connexion, prolonger, pause, reprise, deconnexion, quitter");
    for ligne in std::io::stdin().lock().lines() {
        let ligne = ligne.map_err(|e| e.to_string())?;
        match ligne.trim() {
            "" => {}
            "quitter" => break,
            _ if !pont.en_marche() => return Err("le pont réseau s'est arrêté".into()),
            texte => match reseau::Commande::depuis(texte) {
                Some(c) => pont.commande(c)?,
                None => eprintln!("Commande inconnue"),
            },
        }
    }
    println!("Dernier état : {}", pont.etat().resume());
    pont.arreter(Duration::from_secs(10))
}

fn afficher_etat_reseau(e: &reseau::EtatReseau) {
    println!("Accès partout : {}", e.resume());
    if !e.compte.is_empty() {
        println!("  compte : {}", e.compte);
    }
    if !e.nom.is_empty() {
        println!("  nom du PC : {}", e.nom);
    }
    if e.expiration > 0 {
        let maintenant = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        println!(
            "  fin de la connexion dans {} jours",
            (e.expiration - maintenant) / 86_400
        );
    }
    if !e.lien.is_empty() {
        // Console de l'utilisateur seulement : jamais dans un journal
        println!("  lien à ouvrir pour se connecter : {}", e.lien);
    }
}

fn afficher_materiel(json: bool) -> ExitCode {
    let materiel = match materiel::detecter() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("Détection du matériel impossible : {e}");
            return ExitCode::FAILURE;
        }
    };
    if json {
        match serde_json::to_string_pretty(&materiel) {
            Ok(texte) => println!("{texte}"),
            Err(e) => {
                eprintln!("Écriture JSON impossible : {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!("{materiel}");
    }
    ExitCode::SUCCESS
}

/// Moteur d'essai décrit par `outils/moteur-essai.ps1`
#[derive(serde::Deserialize)]
struct MoteurEssai {
    port: u16,
    utilisateur: String,
    mot_de_passe: String,
    config: PathBuf,
}

/// Le moteur d'essai, décrit par `outils/moteur-essai.ps1`, et son interface
fn ouvrir_moteur_essai() -> Result<(MoteurEssai, moteur::Moteur), String> {
    let infos = dossier_dev()?.join("moteur").join("accio-essai.json");
    let texte = std::fs::read_to_string(&infos).map_err(|e| {
        format!(
            "{} : {e} (lancer d'abord outils/moteur-essai.ps1)",
            infos.display()
        )
    })?;
    let essai: MoteurEssai =
        serde_json::from_str(texte.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let moteur = moteur::Moteur::ouvrir(
        &essai.config,
        essai.port,
        &essai.utilisateur,
        &essai.mot_de_passe,
    )?;
    Ok((essai, moteur))
}

/// `essai-moteur fermer-appli` : ferme l'appli en cours du moteur d'essai, comme un appareil qui
/// quitte (les commandes de fin de session s'exécutent)
fn essai_moteur(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("fermer-appli") => {
            let (_, moteur) = ouvrir_moteur_essai()?;
            let fermee = moteur.fermer_appli()?;
            println!(
                "Appli du moteur d'essai {}",
                if fermee { "fermée" } else { "non fermée" }
            );
            Ok(())
        }
        _ => Err("essai-moteur fermer-appli".into()),
    }
}

fn essai_association(retirer_ensuite: bool) -> Result<(), String> {
    let dossier = dossier_dev()?;
    let (essai, moteur) = ouvrir_moteur_essai()?;
    let avant: Vec<String> = moteur.appareils()?.into_iter().map(|a| a.uuid).collect();
    let adresse = association::adresse_locale().unwrap_or(std::net::Ipv4Addr::LOCALHOST);
    let assoc = association::Association::nouvelle(moteur.empreinte(), adresse, essai.port)?;
    let chemin_qr = dossier.join("association.svg");
    std::fs::write(&chemin_qr, assoc.qr_svg()?)
        .map_err(|e| format!("{} : {e}", chemin_qr.display()))?;
    println!("QR code : {}", chemin_qr.display());
    println!("Contenu : {}", assoc.contenu());
    println!("Code d'appairage : {}", assoc.code());
    println!("Appareils déjà appairés : {}", avant.len());
    println!("En attente d'une demande d'appairage (5 minutes)…");

    let fin = Instant::now() + Duration::from_secs(5 * 60);
    while Instant::now() < fin {
        let demandes = moteur.demandes_appairage()?;
        // Moonlight n'envoie pas le jeton (son nom d'appareil est toujours « roth ») : l'essai
        // accepte aussi une demande venue de ce PC. Le produit n'accepte que le jeton.
        let demande = association::choisir_demande(&demandes, assoc.jeton()).or_else(|| {
            demandes.iter().find(|d| {
                d.address
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|a| a.is_loopback())
            })
        });
        if let Some(d) = demande {
            println!("Demande reçue de {} (nom « {} »)", d.address, d.name);
            if !moteur.appairer(&d.id, assoc.code(), "Essai d'association")? {
                return Err("le moteur a refusé le code".into());
            }
            let apres = moteur.appareils()?;
            println!("Appairé. Appareils appairés : {}", apres.len());
            for a in &apres {
                println!("  {} ({})", a.name, a.uuid);
            }
            if retirer_ensuite {
                for a in apres.iter().filter(|a| !avant.contains(&a.uuid)) {
                    let ok = moteur.retirer(&a.uuid)?;
                    println!(
                        "Retrait de « {} » : {}",
                        a.name,
                        if ok { "fait" } else { "refusé" }
                    );
                }
                println!("Appareils appairés : {}", moteur.appareils()?.len());
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err("aucune demande d'appairage en 5 minutes".into())
}
