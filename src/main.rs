//! Accio PC, compagnon PC : point d'entrée.
//!
//! - `accio-pc materiel [--json]` : le matériel utile au streaming.
//! - `accio-pc essai-association [--retirer-ensuite]` : prototype de l'association par QR code,
//!   avec le moteur d'essai d'`outils/moteur-essai.ps1` (développement seulement).
//! - `accio-pc essai-service installer|retirer` : service d'essai qui lance le moteur construit
//!   par `outils/construire-moteur.ps1` (`target\engine`), avec la config qu'il lui écrit, dans la
//!   session ouverte (droits d'administrateur).
//! - `accio-pc essai-ecran installer <inf> | afficher <largeur> <hauteur> <hz> | masquer | retirer` :
//!   écran virtuel d'Accio PC (droits d'administrateur).
//! - `accio-pc essai-moteur fermer-appli [--service]` : ferme l'appli en cours du moteur d'essai,
//!   ou avec `--service` de celui du service d'essai (droits d'administrateur).
//! - `accio-pc essai-reseau [--base <port>] [--natif]` : pont réseau vers le moteur d'essai,
//!   commandes au clavier ; `accio-pc-reseau.exe` doit être à côté (voir `reseau/pont`).
//! - `accio-pc service --nom <nom> --moteur <dossier> --journal <fichier> --identifiants <fichier>
//!   [--reseau <dossier> --base <port>] [--essai]` : lancé par Windows ; `--moteur` : dossier de
//!   `accio-pc-moteur.exe` ; `--identifiants` : identifiants chiffrés de l'interface du moteur,
//!   créés au besoin, sa config étant écrite dans le même dossier (`config_moteur`) ; avec
//!   `--reseau`, le service lance aussi le pont réseau.
//! - `accio-pc arreter-moteur <pid>` : lancé par le service, arrête le moteur proprement.
//! - `accio-pc session-ecran debut [<largeur> <hauteur> <hz>] | fin` : lancé par le moteur au début
//!   et à la fin de chaque session (commandes de préparation, élevées) ; écran du PC selon le mode
//!   choisi par l'appareil (`ACCIO_CLIENT_NAME`), Éteint sans choix ; écran virtuel au mode de
//!   l'appareil (par défaut `ACCIO_CLIENT_WIDTH`, `_HEIGHT`, `_FPS`, donnés par le moteur).
//! - `accio-pc ecran-etat` : lancé par le service dans la session de la console, relève ce que
//!   l'écran sait faire (`ecran_session`).
//! - `accio-pc essai-canal [<demande> [<paramètres JSON>] | ecouter <secondes>]` : client du canal
//!   de l'interface, pour essayer le service sans interface.
//! - `accio-pc essai-pare-feu installer [--base <port>] | retirer | lister` : règles du pare-feu pour
//!   le moteur du service d'essai (droits d'administrateur pour installer et retirer).
//! - `accio-pc presse-papiers` : lancé par le service dans la session de la console, presse-papiers
//!   de Windows pour le canal à double certificat (`presse_papiers`).
//! - `accio-pc essai-collage serveur <dossier du moteur> <port> [<secondes>] | <ip:port> code <code>
//!   | <ip:port> <certificat du PC> <certificat> <clé> <commande>` : serveur et client d'essai du
//!   canal à double certificat (`collage::essai`), sans service ni droits d'administrateur.
//!
//! Le reste suit les étapes du document de conception (voir `AGENTS.md`).

use accio_pc::{
    association, collage, config_moteur, ecran_session, materiel, moteur, ports, reseau,
};
#[cfg(windows)]
use accio_pc::{canal, dossiers, ecran_virtuel, pare_feu, presse_papiers, service};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "Usage : accio-pc materiel [--json]
       accio-pc verifier-paquet <dossier>
       accio-pc socle preparer|installer <dossier>
       accio-pc socle telecharger <adresse-https>
       accio-pc socle activer
       accio-pc socle retirer [--donnees]
       accio-pc application demarrer|etat|installer|retirer
       accio-pc essai-association [--retirer-ensuite]
       accio-pc essai-service installer|retirer
       accio-pc essai-reseau [--base <port>] [--natif]
       accio-pc essai-moteur fermer-appli [--service]
       accio-pc essai-ecran installer <inf> | afficher <largeur> <hauteur> <hz> [--journal] | masquer | lister | disposition | retirer
       accio-pc essai-ecran miroir <largeur> <hauteur> <hz> | choix <appareil> <mode>
       accio-pc essai-canal [<demande> [<paramètres JSON>] | ecouter <secondes>]
       accio-pc essai-pare-feu installer [--base <port>] | retirer | lister
       accio-pc essai-ports [<base>]
       accio-pc essai-collage serveur <dossier> <port> [<secondes>] | <ip:port> code <code> | <ip:port> <certificat du PC> <certificat> <clé> copier | coller <texte> | seq | diag <fichier> | sync [<secondes> [<mode>]]
       accio-pc session-ecran debut [<largeur> <hauteur> <hz>] | fin
       accio-pc session-ecran cible <eteint|cote|meme|telquel>
       accio-pc ecran-etat";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("materiel") => afficher_materiel(args.iter().any(|a| a == "--json")),
        #[cfg(windows)]
        Some("socle") => resultat(match &args[1..] {
            [action, dossier] if action == "preparer" => {
                accio_pc::mises_a_jour::PaquetVerifie::preparer_socle(Path::new(dossier)).map(
                    |dossier| {
                        println!("Version préparée : {}", dossier.display());
                    },
                )
            }
            [action] if action == "synchroniser" || action == "synchroniser-essai" => {
                accio_pc::installation_windows::socle::actualisation::synchroniser(action == "synchroniser-essai").map(|message| println!("{message}"))
            }
            [action] if action == "activer" => {
                accio_pc::installation_windows::socle::actualisation::activer().map(|message| println!("{message}"))
            }
            [action, adresse] if action == "telecharger" => {
                accio_pc::mises_a_jour::telechargement::preparer(adresse).map(|dossier| {
                    println!("Version téléchargée et vérifiée : {}", dossier.display());
                })
            }
            [action, dossier] if action == "installer" => {
                accio_pc::installation_windows::socle::installer(Path::new(dossier), &mut progression_installation)
            }
            [action, dossier, option, empreinte] if action == "installer" && option == "--approuver-certificat-ecran" => {
                accio_pc::installation_windows::socle::installer_avec_consentement(Path::new(dossier), Some(empreinte), &mut progression_installation)
            }
            [action] if action == "retirer" => {
                accio_pc::installation_windows::socle::retirer(false, &mut progression_installation)
            }
            [action, choix] if action == "retirer" && choix == "--donnees" => {
                accio_pc::installation_windows::socle::retirer(true, &mut progression_installation)
            }
            _ => Err("Commande attendue : socle preparer|installer <dossier>, telecharger <adresse-https>, activer, synchroniser ou retirer [--donnees].".into()),
        }),
        #[cfg(windows)]
        None => resultat(accio_pc::autonome::demarrer()),
        #[cfg(windows)]
        Some("application") => resultat(match &args[1..] {
            [action] if action == "etat" => etat_application(&args[1..]),
            [action] if action == "demarrer" => accio_pc::autonome::demarrer(),
            [action] if action == "heberger" => accio_pc::autonome::heberger(),
            [action] if action == "installer" || action == "retirer" => {
                accio_pc::installation_windows::appli::executer(action == "installer")
            }
            _ => Err("Commande attendue : application demarrer, etat, installer ou retirer.".into()),
        }),
        #[cfg(windows)]
        Some("verifier-paquet") => resultat(match &args[1..] {
            [dossier] => materiel::version_windows().and_then(|windows| {
                let m = accio_pc::mises_a_jour::verifier_paquet(
                    Path::new(dossier),
                    0,
                    Default::default(),
                    windows.build,
                )?;
                println!(
                    "Manifeste et contenu vérifiés : {} fichiers.",
                    m.fichiers.len()
                );
                Ok(())
            }),
            _ => Err("Un dossier de paquet est attendu.".into()),
        }),
        #[cfg(windows)]
        Some("verifier-signature") => resultat(match args.get(1) {
            Some(fichier) => accio_pc::installation_windows::signature::verifier_native(
                Path::new(fichier),
                &args[2..],
            ).map(|()| println!("OK")),
            None => Err("Fichier et certificats d'éditeur attendus.".into()),
        }),
        #[cfg(windows)]
        Some("essai-installation-composants") => resultat(match args.get(1) {
            Some(moteur) => accio_pc::installation_windows::essai::executer(Path::new(moteur)),
            None => Err("Dossier du moteur d'essai attendu.".into()),
        }),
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
                // Sans --base : la plage gardée, choisie au premier démarrage (`ports`)
                (Some(dossier), None) => service::dossier_accio()
                    .and_then(|d| ports::base(&d))
                    .map(|(base, _)| Some(service::ReseauService { dossier, base })),
                _ => Err("--base : port invalide, ou sans --reseau".to_owned()),
            };
            match (
                valeur("--nom"),
                valeur("--moteur"),
                valeur("--journal"),
                valeur("--identifiants"),
                reseau,
            ) {
                (Some(nom), Some(moteur), Some(journal), Some(identifiants), Ok(reseau)) => {
                    let canal = service::CanalService {
                        identifiants,
                        essai: args.iter().any(|a| a == "--essai"),
                        natif: valeur("--natif"),
                    };
                    resultat(service::executer(
                        &nom.to_string_lossy(),
                        &moteur,
                        &journal,
                        reseau,
                        canal,
                        args.iter().any(|a| a == "--coordination-diffusion-v1"),
                    ))
                }
                (_, _, _, _, Err(e)) => resultat(Err(e)),
                _ => resultat(Err("paramètres du service incomplets".into())),
            }
        }
        #[cfg(windows)]
        Some("arreter-moteur") => match args.get(1).and_then(|p| p.parse::<u32>().ok()) {
            Some(pid) => resultat(service::envoyer_ctrl_c(pid)),
            None => resultat(Err("numéro de processus attendu".into())),
        },
        Some("essai-reseau") => resultat(essai_reseau(&args[1..])),
        Some("essai-ports") => {
            // Ports pris d'une base (par défaut celle d'Accio PC), et première base libre
            let base = args
                .get(1)
                .and_then(|b| b.parse::<u16>().ok())
                .unwrap_or(ports::PORT_DEFAUT);
            let pris = ports::pris(base);
            println!(
                "Base {base} : {}",
                if pris.is_empty() {
                    "tous les ports libres".to_owned()
                } else {
                    format!("pris : {}", pris.join(", "))
                }
            );
            match ports::choisir() {
                Some(b) => println!("Première base libre : {b}"),
                None => println!("Aucune base libre"),
            }
            ExitCode::SUCCESS
        }
        Some("essai-moteur") => resultat(essai_moteur(&args[1..])),
        #[cfg(windows)]
        Some("essai-service") => resultat(essai_service(args.get(1).map(String::as_str))),
        #[cfg(windows)]
        Some("essai-ecran") => resultat(essai_ecran(&args[1..])),
        #[cfg(windows)]
        Some("session-ecran") => resultat(session_ecran(&args[1..])),
        #[cfg(windows)]
        Some("ecran-etat") => resultat(ecran_etat()),
        #[cfg(windows)]
        Some("essai-canal") => resultat(essai_canal(&args[1..])),
        #[cfg(windows)]
        Some("essai-pare-feu") => resultat(essai_pare_feu(&args[1..])),
        #[cfg(windows)]
        Some("presse-papiers") => resultat(presse_papiers::servir()),
        Some("essai-collage") => resultat(collage::essai(&args[1..])),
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

#[cfg(windows)]
fn progression_installation(p: accio_pc::installation::Progression) {
    println!("{} : {} ({} %)", p.etape, p.etat, p.pourcentage);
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

/// État du service d'essai : `ProgramData\AccioPC-essai`
#[cfg(windows)]
fn racine_essai() -> Result<PathBuf, String> {
    std::env::var_os("ProgramData")
        .map(|d| Path::new(&d).join("AccioPC-essai"))
        .ok_or_else(|| "ProgramData absent".into())
}

/// Identifiants chiffrés du moteur du service d'essai ; sa config est dans le même dossier
#[cfg(windows)]
fn identifiants_essai() -> Result<PathBuf, String> {
    Ok(racine_essai()?
        .join("Moteur")
        .join(config_moteur::FICHIER_IDENTIFIANTS))
}

/// Moteur construit par `outils/construire-moteur.ps1` : `target\engine`, à côté du dossier de
/// `accio-pc.exe` (`target\debug`)
#[cfg(windows)]
fn moteur_construit() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .and_then(Path::parent)
        .map(|cible| cible.join("engine"))
        .ok_or_else(|| "dossier de compilation introuvable".into())
}

/// Service d'essai : lance le moteur construit par `outils/construire-moteur.ps1`
/// (`target\engine`, à côté de `target\debug`), avec la config que le service lui écrit, et le
/// pont réseau vers lui. Tout son état est dans `ProgramData\AccioPC-essai` ; sa plage de ports
/// y est choisie et gardée (`ports.json`), comme en production.
#[cfg(windows)]
fn essai_service(action: Option<&str>) -> Result<(), String> {
    const NOM: &str = "AccioPCEssai";
    let racine = racine_essai()?;
    let journal = racine.join("service.log");
    match action {
        Some("installer") => {
            let moteur = moteur_construit()?;
            if !moteur.join(config_moteur::EXECUTABLE).is_file() {
                return Err(format!(
                    "moteur absent de {} (outils/construire-moteur.ps1)",
                    moteur.display()
                ));
            }
            let pont = reseau::chemin_exe()?;
            if !pont.is_file() {
                return Err(format!(
                    "{} absent : dans reseau/pont, go build -tags ts_omit_logtail -o {}",
                    pont.display(),
                    pont.display()
                ));
            }
            dossiers::proteger(&racine, dossiers::SYSTEME)?;
            let (base, _) = ports::base(&racine)?;
            let reseau = service::ReseauService {
                dossier: racine.join("reseau"),
                base,
            };
            let canal = service::CanalService {
                natif: None,
                identifiants: identifiants_essai()?,
                essai: true,
            };
            service::installer(
                NOM,
                "Accio PC (essai)",
                &moteur,
                &journal,
                Some(&reseau),
                &canal,
            )?;
            println!(
                "Service {NOM} installé et démarré (ports : base {base}). Journal : {}",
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
    ecran_session::dossier()
}

/// Début et fin de session, lancés par le moteur. Chaque résultat va aussi dans
/// `<réglages de l'écran>\session.log` : le moteur ne garde pas la sortie de ses commandes. La
/// session est écrite dans `session.json`, et le service prévenu.
#[cfg(windows)]
fn session_ecran(args: &[String]) -> Result<(), String> {
    if let [action, dossier] = args
        && action == "natif-fin"
    {
        let dossier = PathBuf::from(dossier);
        if !dossier.is_absolute() {
            return Err("dossier natif absolu requis".into());
        }
        let garde = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dossier.join("accio-session.lock"))
            .map_err(|e| e.to_string())?;
        garde.lock().map_err(|e| e.to_string())?;
        ecran_virtuel::preparer_fin_native()?;
        return session_ecran_pour(&["fin".into()], None);
    }
    if args == ["natif-restaurer"] {
        ecran_virtuel::preparer_fin_native()?;
        return session_ecran_pour(&["fin".into()], None);
    }
    if args.first().is_some_and(|a| a == "natif-debut") {
        return session_ecran_natif(args);
    }
    session_ecran_pour(args, None)
}

/// Même préparation que le moteur historique, avec le nom du registre natif authentifié.
#[cfg(windows)]
fn session_ecran_natif(args: &[String]) -> Result<(), String> {
    let [_, empreinte, largeur, hauteur, hz, sortie] = args else {
        return Err("paramètres de session native incomplets".into());
    };
    let dossier = std::env::var_os("PUNKTFUNK_CONFIG_DIR")
        .map(PathBuf::from)
        .ok_or("dossier natif absent")?;
    let sortie = PathBuf::from(sortie);
    if !dossier.is_absolute() || sortie.parent() != Some(dossier.as_path()) {
        return Err("sortie de session hors du dossier natif".into());
    }
    let port = std::env::var("ACCIO_NATIVE_ADMIN_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .ok_or("port de contrôle natif absent")?;
    let moteur = accio_pc::moteur::natif::Natif::charger(&dossier, port)?;
    let nom = moteur
        .appareil_de_session(empreinte)?
        .ok_or("appareil de session non autorisé")?;
    let ecran = dossier_ecran()?;
    let session = ecran_session::lire_session(&ecran);
    let definition = format!("{largeur} × {hauteur} à {hz} Hz");
    let reprise = session.active
        && session.appareil.as_deref() == Some(&nom)
        && session.definition.as_deref() == Some(&definition)
        && session.mode == Some(ecran_session::choix_de(&ecran, Some(&nom)));
    if reprise {
        let moniteur = ecran_virtuel::cible_capture(session.mode.ok_or("mode absent")?)?;
        return ecran_session::ecrire_json(&sortie, &serde_json::json!({"moniteur": moniteur}));
    }
    session_ecran_pour(
        &["debut".into(), largeur.clone(), hauteur.clone(), hz.clone()],
        Some(&nom),
    )?;
    let session = ecran_session::lire_session(&dossier_ecran()?);
    let mode = session.mode.ok_or("mode de session absent")?;
    let moniteur = ecran_virtuel::cible_capture(mode)?;
    ecran_session::ecrire_json(&sortie, &serde_json::json!({"moniteur": moniteur}))
}

#[cfg(windows)]
fn session_ecran_pour(args: &[String], appareil_natif: Option<&str>) -> Result<(), String> {
    use ecran_session::Mode;
    // Lecture seule pour le lancement natif, sans journal ni changement de session/écran.
    if args.first().map(String::as_str) == Some("cible") {
        let (mode, sortie) = match args {
            [_, mode] => (mode, None),
            [_, mode, option, fichier] if option == "--sortie" => (mode, Some(Path::new(fichier))),
            _ => return Err("session-ecran cible <mode> [--sortie <fichier>]".into()),
        };
        let mode = Mode::depuis(mode).ok_or("mode d’écran inconnu")?;
        let nom = ecran_virtuel::cible_capture(mode)?;
        let valeur = serde_json::json!({"moniteur": nom});
        if let Some(fichier) = sortie {
            if !fichier.is_absolute() {
                return Err("fichier de cible absolu requis".into());
            }
            ecran_session::ecrire_json(fichier, &valeur)?;
        } else {
            println!("{valeur}");
        }
        return Ok(());
    }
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
                nombre(1, "ACCIO_CLIENT_WIDTH")?,
                nombre(2, "ACCIO_CLIENT_HEIGHT")?,
                nombre(3, "ACCIO_CLIENT_FPS")?,
            );
            let appareil = appareil_natif
                .map(str::to_owned)
                .or_else(|| std::env::var("ACCIO_CLIENT_NAME").ok())
                .filter(|n| !n.trim().is_empty());
            let precedent = ecran_session::lire_etat_ecran(&dossier);
            let mut etat = ecran_virtuel::relever(&precedent, false);
            etat.materiel = precedent.materiel;
            etat.carte = precedent.carte;
            let choix = ecran_session::choix_de(&dossier, appareil.as_deref());
            let (mode, raison) = etat.appliquer(choix);
            let (mode, message) = match ecran_virtuel::debut_session(&dossier, l, h, f, mode) {
                Ok(m) => (mode, m),
                // Côte à côte ou même image refusés par Windows : écran du PC éteint plutôt
                // qu'aucune session
                Err(e) if matches!(mode, Mode::Cote | Mode::Meme) => {
                    let m = ecran_virtuel::debut_session(&dossier, l, h, f, Mode::Eteint)?;
                    (
                        Mode::Eteint,
                        format!("{m} ({} impossible : {e})", mode.texte()),
                    )
                }
                Err(e) => return Err(e),
            };
            let mut session = ecran_session::lire_session(&dossier);
            session.active = true;
            session.definition = Some(format!("{l} × {h} à {f} Hz"));
            session.mode = Some(mode);
            if let Some(a) = &appareil {
                session
                    .connexions
                    .insert(a.clone(), ecran_session::maintenant());
            }
            session.appareil = appareil.clone();
            ecran_session::ecrire_session(&dossier, &session)?;
            ecran_session::ecrire_etat_ecran(&dossier, &etat)?;
            ecran_session::signaler();
            Ok(format!(
                "{} : mode {}{} ; {message}",
                appareil.as_deref().unwrap_or("appareil inconnu"),
                mode.texte(),
                match (choix != mode, raison) {
                    (true, Some(r)) => format!(" (choix {} impossible : {r})", choix.texte()),
                    _ => String::new(),
                }
            ))
        })()
        .map(|m| format!("Début de session : {m}"))
        .map_err(|e| format!("Début de session impossible : {e}")),
        Some("fin") => {
            let r = ecran_virtuel::fin_session();
            let mut session = ecran_session::lire_session(&dossier);
            session.active = false;
            session.appareil = None;
            session.definition = None;
            session.mode = None;
            let ecrite = ecran_session::ecrire_session(&dossier, &session);
            ecran_session::signaler();
            r.and_then(|m| ecrite.map(|()| m))
                .map(|m| format!("Fin de session : {m}"))
                .map_err(|e| format!("Fin de session incomplète : {e}"))
        }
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
    let _ = accio_pc::journal::ecrire(&dossier.join("session.log"), horodatee.as_bytes());
    let m = r?;
    println!("{m}");
    Ok(())
}

/// Relève ce que l'écran sait faire (lancé par le service dans la session de la console)
#[cfg(windows)]
fn ecran_etat() -> Result<(), String> {
    let dossier = dossier_ecran()?;
    ecran_virtuel::preparer_dossier(&dossier)?;
    let e = ecran_virtuel::relever(&ecran_session::lire_etat_ecran(&dossier), true);
    ecran_session::ecrire_etat_ecran(&dossier, &e)?;
    println!(
        "Pilote : {} ; écrans du PC : {} ; définition : {} ; modes : {}{}",
        if e.pilote { "installé" } else { "absent" },
        e.ecrans_pc,
        e.definition().as_deref().unwrap_or("inconnue"),
        e.modes()
            .iter()
            .map(|(m, p)| format!("{} {p:?}", m.texte()))
            .collect::<Vec<_>>()
            .join(", "),
        e.erreur
            .as_deref()
            .map(|x| format!(" ; relevé incomplet : {x}"))
            .unwrap_or_default()
    );
    Ok(())
}

/// Client d'essai du canal de l'interface
#[cfg(windows)]
fn essai_canal(args: &[String]) -> Result<(), String> {
    interroger_canal(args, canal::Client::connecter(Duration::from_secs(5))?)
}

#[cfg(windows)]
fn etat_application(args: &[String]) -> Result<(), String> {
    let delai = Duration::from_secs(5);
    let client = if accio_pc::autonome::service_actif()? {
        canal::Client::connecter(delai)
    } else {
        canal::Client::connecter_compte(delai)
    }?;
    interroger_canal(args, client)
}

#[cfg(windows)]
fn interroger_canal(args: &[String], client: canal::Client) -> Result<(), String> {
    use serde_json::{Value, json};
    let afficher = |m: &Value| {
        let mut m = m.clone();
        // Le QR code est long : sa taille seulement
        if let Some(qr) = m.pointer_mut("/donnees/qr_svg")
            && let Some(t) = qr.as_str()
        {
            *qr = json!(format!("<svg… {} octets>", t.len()));
        }
        println!("{m}");
    };
    let bonjour = client
        .recevoir(Duration::from_secs(5))?
        .ok_or("aucun bonjour du service en 5 s")?;
    afficher(&bonjour);
    if args.first().map(String::as_str) != Some("bonjour") {
        client.negocier(
            &bonjour,
            &accio_pc_protocole::Offre::socle(),
            Duration::from_secs(5),
        )?;
    }
    let attendre_reponse = |id: u64| -> Result<Value, String> {
        let fin = Instant::now() + Duration::from_secs(60);
        while Instant::now() < fin {
            if let Some(m) = client.recevoir(Duration::from_millis(500))? {
                if m["id"] == json!(id) {
                    return Ok(m);
                }
                afficher(&m);
            }
        }
        Err(format!("aucune réponse à la demande {id} en 60 s"))
    };
    match args.first().map(String::as_str) {
        Some("versions") => verifier_versions_canal(),
        Some("ecouter") => {
            let secondes = args
                .get(1)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(30);
            client.envoyer(&json!({"id": 1, "demande": "abonner"}))?;
            afficher(&attendre_reponse(1)?);
            let fin = Instant::now() + Duration::from_secs(secondes);
            while Instant::now() < fin {
                if let Some(m) = client.recevoir(Duration::from_millis(500))? {
                    afficher(&m);
                }
            }
            Ok(())
        }
        Some(demande) => {
            let mut d = json!({"id": 1, "demande": demande});
            if let Some(p) = args.get(1) {
                d["parametres"] =
                    serde_json::from_str(p).map_err(|e| format!("paramètres JSON : {e}"))?;
            }
            client.envoyer(&d)?;
            let r = attendre_reponse(1)?;
            afficher(&r);
            if r["ok"] == json!(true) {
                Ok(())
            } else {
                Err(format!("refusé : {}", r["erreur"]))
            }
        }
        None => {
            use std::io::BufRead as _;
            println!("Demandes : <demande> [<paramètres JSON>], une par ligne ; « quitter »");
            let mut id = 0u64;
            for ligne in std::io::stdin().lock().lines() {
                let ligne = ligne.map_err(|e| e.to_string())?;
                let ligne = ligne.trim();
                if ligne == "quitter" {
                    break;
                }
                if ligne.is_empty() {
                    while let Some(m) = client.recevoir(Duration::from_millis(100))? {
                        afficher(&m);
                    }
                    continue;
                }
                id += 1;
                let (demande, parametres) = ligne.split_once(' ').unwrap_or((ligne, ""));
                let mut d = json!({"id": id, "demande": demande});
                if !parametres.trim().is_empty() {
                    match serde_json::from_str::<Value>(parametres) {
                        Ok(p) => d["parametres"] = p,
                        Err(e) => {
                            eprintln!("Paramètres JSON : {e}");
                            continue;
                        }
                    }
                }
                client.envoyer(&d)?;
                afficher(&attendre_reponse(id)?);
            }
            Ok(())
        }
    }
}

/// Règles du pare-feu pour le moteur du service d'essai (`target\engine`)
#[cfg(windows)]
fn essai_pare_feu(args: &[String]) -> Result<(), String> {
    let moteur = moteur_construit()?.join(config_moteur::EXECUTABLE);
    let compagnon = std::env::current_exe().map_err(|e| e.to_string())?;
    let pont = reseau::chemin_exe()?;
    match args.first().map(String::as_str) {
        Some("installer") => {
            let base = match args.iter().position(|a| a == "--base") {
                Some(i) => args
                    .get(i + 1)
                    .and_then(|v| v.parse::<u16>().ok())
                    .ok_or("port de base attendu après --base")?,
                // Celle du service d'essai, choisie et gardée comme le ferait le service
                None => ports::base(&racine_essai()?)?.0,
            };
            let p = pare_feu::Programmes {
                moteur,
                compagnon,
                pont,
                base,
            };
            let (posees, retirees) = pare_feu::installer(&p)?;
            println!("Règles posées : {posees} (retirées avant : {retirees})");
        }
        Some("retirer") => println!("Règles retirées : {}", pare_feu::retirer()?),
        Some("lister") => {
            for l in pare_feu::decrire(&[&moteur, &compagnon, &pont])? {
                println!("{l}");
            }
        }
        _ => return Err("essai-pare-feu installer [--base <port>] | retirer | lister".into()),
    }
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
        Some("miroir") => {
            let nom =
                ecran_virtuel::afficher(&dossier, nombre(1)?, nombre(2)?, nombre(3)?, false)?;
            println!("Écran virtuel affiché : {nom}");
            let systeme = nom.split(',').next().unwrap_or_default();
            for ligne in ecran_virtuel::essayer_miroir(systeme) {
                println!("{ligne}");
            }
            Ok(())
        }
        Some("choix") => {
            let appareil = args.get(1).ok_or("nom de l'appareil attendu")?;
            let mode = args
                .get(2)
                .and_then(|m| ecran_session::Mode::depuis(m))
                .ok_or("mode attendu : eteint, cote, meme ou telquel")?;
            let (applique, raison) = ecran_session::choisir(&dossier, appareil, mode)?;
            println!(
                "Choix de « {appareil} » : {} ; mode appliqué : {}{}",
                mode.texte(),
                applique.texte(),
                raison.map(|r| format!(" ({r})")).unwrap_or_default()
            );
            Ok(())
        }
        Some("retirer") => {
            let n = ecran_virtuel::retirer()?;
            ecran_virtuel::nettoyer(&dossier)?;
            println!("Périphériques retirés : {n}");
            Ok(())
        }
        _ => Err(
            "essai-ecran installer <inf> | afficher <largeur> <hauteur> <hz> | masquer | miroir <largeur> <hauteur> <hz> | choix <appareil> <mode> | retirer"
                .into(),
        ),
    }
}

/// Pont réseau d'essai : le nœud du compagnon, dans le compte de l'utilisateur, relaie vers le
/// moteur d'essai (`outils/moteur-essai.ps1`, port 51989 par défaut). Sans droits
/// d'administrateur : son état est dans le dossier de développement.
/// `--natif` limite le relais au canal Accio et au transport natif, sans repli historique.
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
            natif: args.iter().any(|a| a == "--natif"),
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

/// Le moteur du service d'essai et son interface (identifiants chiffrés : droits
/// d'administrateur)
#[cfg(windows)]
fn ouvrir_moteur_service() -> Result<moteur::Moteur, String> {
    let i = config_moteur::lire_identifiants(&identifiants_essai()?)?;
    moteur::Moteur::ouvrir(&i.config, i.port, &i.utilisateur, &i.mot_de_passe)
}

/// `essai-moteur fermer-appli [--service]` : ferme l'appli en cours du moteur d'essai (ou de celui
/// du service d'essai), comme un appareil qui quitte (les commandes de fin de session
/// s'exécutent)
fn essai_moteur(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("fermer-appli") => {
            let moteur = if args.iter().any(|a| a == "--service") {
                #[cfg(windows)]
                {
                    ouvrir_moteur_service()?
                }
                #[cfg(not(windows))]
                return Err("service d'essai : Windows seulement".into());
            } else {
                ouvrir_moteur_essai()?.1
            };
            let fermee = moteur.fermer_appli()?;
            println!(
                "Appli du moteur {}",
                if fermee { "fermée" } else { "non fermée" }
            );
            Ok(())
        }
        _ => Err("essai-moteur fermer-appli [--service]".into()),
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

/// Vérification réelle du contrat, sans publier l'état ou le lien du compte.
#[cfg(windows)]
fn verifier_versions_canal() -> Result<(), String> {
    use accio_pc_protocole::Offre;
    use serde_json::json;
    let delai = Duration::from_secs(5);
    let client = canal::Client::connecter(delai)?;
    let bonjour = client.recevoir(delai)?.ok_or("Bonjour absent.")?;
    let offre = Offre {
        protocole: 7,
        capacites: Some(vec!["etat".into(), "future".into()]),
        ..Offre::socle()
    };
    let accord = client.negocier(&bonjour, &offre, delai)?;
    if accord.protocole != 1 || accord.capacites != ["etat"] {
        return Err("Tube : accord inattendu.".into());
    }
    for (demande, cle, attendu) in [
        ("acces.connexion", "code", "capacite_absente"),
        ("future", "erreur", "Demande inconnue."),
    ] {
        client.envoyer(&json!({"id": 1, "demande": demande}))?;
        let reponse = client.recevoir(delai)?.ok_or("Réponse absente.")?;
        if reponse[cle] != attendu {
            return Err("Tube : refus attendu absent.".into());
        }
    }
    let ancien = canal::Client::connecter(delai)?;
    ancien.recevoir(delai)?.ok_or("Bonjour absent.")?;
    ancien.envoyer(&json!({"id": 2, "demande": "etat"}))?;
    if ancien.recevoir(delai)?.ok_or("Réponse absente.")?["ok"] != true {
        return Err("Tube : ancien client refusé.".into());
    }
    let incompatible = canal::Client::connecter(delai)?;
    incompatible.recevoir(delai)?.ok_or("Bonjour absent.")?;
    incompatible.envoyer(&json!({"id": 3, "demande": "bonjour", "parametres": {
        "protocole": 2, "protocole_min": 2, "capacites": []
    }}))?;
    if incompatible.recevoir(delai)?.ok_or("Réponse absente.")?["code"] != "socle_ancien" {
        return Err("Tube : version incompatible acceptée.".into());
    }
    println!(
        "Tube : ancien client, version commune, capacité absente, message inconnu et version incompatible vérifiés."
    );
    Ok(())
}
