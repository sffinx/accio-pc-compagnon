//! Accio PC, compagnon PC : point d'entrée.
//!
//! - `accio-pc materiel [--json]` : le matériel utile au streaming.
//! - `accio-pc essai-association [--retirer-ensuite]` : prototype de l'association par QR code,
//!   avec le moteur d'essai d'`outils/moteur-essai.ps1` (développement seulement).
//!
//! Le reste suit les étapes du document de conception (voir `AGENTS.md`).

mod association;
mod materiel;
mod moteur;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str =
    "Usage : accio-pc materiel [--json] | accio-pc essai-association [--retirer-ensuite]";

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

fn essai_association(retirer_ensuite: bool) -> Result<(), String> {
    let dossier = std::env::var_os("LOCALAPPDATA")
        .map(|d| Path::new(&d).join("AccioPC-dev"))
        .ok_or("LOCALAPPDATA absent")?;
    let infos = dossier.join("moteur").join("accio-essai.json");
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
        if let Some(d) = association::choisir_demande(&demandes, assoc.jeton(), true) {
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
