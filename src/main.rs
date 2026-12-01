//! Accio PC, compagnon PC : point d'entrée.
//!
//! Première brique : `accio-pc materiel`, qui décrit le matériel utile au streaming (cartes
//! graphiques et leur encodeur, écrans, version de Windows). Le reste suit les étapes du document
//! de conception (voir `AGENTS.md`).

mod materiel;

use std::process::ExitCode;

const USAGE: &str = "Usage : accio-pc materiel [--json]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("materiel") => afficher_materiel(args.iter().any(|a| a == "--json")),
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
