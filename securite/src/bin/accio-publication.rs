//! Outil de publication d'Accio PC : clé ML-DSA-87 et signature hybride des manifestes.
//!
//! Jamais livré avec le compagnon. Les clés privées ne touchent jamais le disque en clair :
//! elles passent en hexadécimal par l'entrée et la sortie standard, à protéger aussitôt par
//! l'appelant (DPAPI sous Windows, trousseau sous macOS, etc.).
//!
//! ```text
//! accio-publication generer-mldsa87 <cle-publique.cle>
//!     Écrit la clé publique brute (2 592 octets) dans le fichier, affiche son empreinte
//!     SHA-256 sur la sortie d'erreur et la clé privée (PKCS#8, graine) en hexadécimal sur la
//!     sortie standard.
//! accio-publication signer <dossier-du-paquet>
//!     Lit deux lignes sur l'entrée standard : la clé Ed25519 puis la clé ML-DSA-87 (PKCS#8 en
//!     hexadécimal). Refuse des clés autres que celles du compagnon (`publication::ACCIO`).
//!     Signe `manifeste.json` et écrit `manifeste.sig` (4 691 octets), vérifié avant écriture.
//! accio-publication verifier <dossier-du-paquet>
//!     Vérifie `manifeste.sig` sur `manifeste.json` avec les clés du compagnon, comme lui.
//! accio-publication empreinte <cle-publique.cle>
//!     Affiche l'empreinte SHA-256 d'une clé publique, à comparer hors ligne.
//! ```

use std::io::{BufRead, Write};
use std::path::Path;
use std::process::ExitCode;

use accio_pc_securite::publication::{self, MLDSA87_CLE, Signataire};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let resultat = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["generer-mldsa87", fichier] => generer(Path::new(fichier)),
        ["signer", dossier] => signer(Path::new(dossier)),
        ["verifier", dossier] => verifier(Path::new(dossier)),
        ["empreinte", fichier] => empreinte(Path::new(fichier)),
        _ => Err("Commande attendue : generer-mldsa87 <cle-publique.cle>, signer <dossier>, verifier <dossier> ou empreinte <cle-publique.cle>.".into()),
    };
    match resultat {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Erreur : {e}");
            ExitCode::FAILURE
        }
    }
}

fn hex(octets: &[u8]) -> String {
    octets.iter().map(|o| format!("{o:02x}")).collect()
}

fn depuis_hex(texte: &str) -> Result<Vec<u8>, String> {
    let texte = texte.trim();
    if !texte.len().is_multiple_of(2) || !texte.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("clé hexadécimale invalide".into());
    }
    (0..texte.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&texte[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

fn empreinte_de(octets: &[u8]) -> String {
    hex(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, octets).as_ref())
}

fn generer(fichier: &Path) -> Result<(), String> {
    if fichier.exists() {
        let actuel = std::fs::read(fichier).map_err(|e| format!("{} : {e}", fichier.display()))?;
        if actuel.iter().any(|&o| o != 0) {
            return Err(format!(
                "{} contient déjà une clé : rien n'est remplacé.",
                fichier.display()
            ));
        }
    }
    let (pkcs8, publique) = publication::generer_mldsa87()?;
    std::fs::write(fichier, publique).map_err(|e| format!("{} : {e}", fichier.display()))?;
    eprintln!(
        "Clé publique ML-DSA-87 écrite : {} ({} octets), SHA-256 {}",
        fichier.display(),
        publique.len(),
        empreinte_de(&publique)
    );
    let mut sortie = std::io::stdout().lock();
    writeln!(sortie, "{}", hex(&pkcs8)).map_err(|e| e.to_string())
}

fn signer(dossier: &Path) -> Result<(), String> {
    let mut lignes = std::io::stdin().lock().lines();
    let mut lire = |nom: &str| -> Result<Vec<u8>, String> {
        let ligne = lignes
            .next()
            .ok_or(format!("clé {nom} absente de l'entrée"))?
            .map_err(|e| e.to_string())?;
        depuis_hex(&ligne).map_err(|e| format!("clé {nom} : {e}"))
    };
    let ed = lire("Ed25519")?;
    let ml = lire("ML-DSA-87")?;
    let signataire = Signataire::depuis_pkcs8(&ed, &ml)?;
    let ed_pub = signataire.ed25519_publique();
    let ml_pub: [u8; MLDSA87_CLE] = signataire.mldsa87_publique()?;
    // Une signature que le compagnon refuserait n'est jamais écrite.
    if ed_pub != publication::ACCIO_ED25519 {
        return Err("clé Ed25519 différente de celle du compagnon : rien n'est signé.".into());
    }
    if ml_pub != publication::ACCIO_MLDSA87 {
        return Err("clé ML-DSA-87 différente de celle du compagnon : rien n'est signé.".into());
    }
    let json = std::fs::read(dossier.join("manifeste.json"))
        .map_err(|e| format!("manifeste.json : {e}"))?;
    let signature = signataire.signer(&json)?;
    // Contrôle avant d'écrire : les deux signatures doivent passer avec les clés du compagnon.
    publication::verifier(publication::ACCIO, &json, &signature).map_err(|e| e.to_string())?;
    std::fs::write(dossier.join("manifeste.sig"), &signature)
        .map_err(|e| format!("manifeste.sig : {e}"))?;
    eprintln!(
        "manifeste.sig écrit ({} octets). Ed25519 {} ; ML-DSA-87 SHA-256 {}",
        signature.len(),
        hex(&ed_pub),
        empreinte_de(&ml_pub)
    );
    Ok(())
}

fn verifier(dossier: &Path) -> Result<(), String> {
    let json = std::fs::read(dossier.join("manifeste.json"))
        .map_err(|e| format!("manifeste.json : {e}"))?;
    let signature =
        std::fs::read(dossier.join("manifeste.sig")).map_err(|e| format!("manifeste.sig : {e}"))?;
    publication::verifier(publication::ACCIO, &json, &signature).map_err(|e| e.to_string())?;
    eprintln!("manifeste.sig valide : Ed25519 et ML-DSA-87, clés du compagnon.");
    Ok(())
}

fn empreinte(fichier: &Path) -> Result<(), String> {
    let octets = std::fs::read(fichier).map_err(|e| format!("{} : {e}", fichier.display()))?;
    if octets.len() != MLDSA87_CLE {
        return Err(format!(
            "{} octets au lieu de {MLDSA87_CLE} : ce n'est pas une clé publique ML-DSA-87.",
            octets.len()
        ));
    }
    println!("{}", empreinte_de(&octets));
    Ok(())
}
