//! Reprise ponctuelle des appareils connus dans un NOUVEAU dossier natif protégé.
//! L'appelant arrête les moteurs et lit l'état depuis son stockage local de confiance.
//! Aucun état natif existant n'est fusionné ou remplacé : une révocation reste définitive.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_ETAT: usize = 8 * 1024 * 1024;
const FICHIER: &str = "punktfunk1-paired.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ancien {
    name: String,
    uuid: String,
    cert: String,
    #[serde(default = "active_par_defaut")]
    enabled: Value,
}

fn active_par_defaut() -> Value {
    Value::Bool(true)
}

#[derive(Serialize)]
struct Appareil {
    name: String,
    fingerprint: String,
    grants: u32,
    grants_rev: u8,
}

struct Migration {
    appareils: Vec<Appareil>,
    recu: Value,
}

fn empreinte(octets: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, octets)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Même contrôle que l’import, avant toute modification du système.
pub(crate) fn verifier_source(source: &[u8]) -> Result<(), String> {
    preparer(source).map(|_| ())
}

fn preparer(source: &[u8]) -> Result<Migration, String> {
    if source.is_empty() || source.len() > MAX_ETAT {
        return Err("taille du registre des appareils invalide".into());
    }
    let sans_bom = source.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(source);
    let etat: Value =
        serde_json::from_slice(sans_bom).map_err(|_| "registre des appareils illisible")?;
    if etat.pointer("/root/devices").is_some() {
        return Err("ancien format des appareils à convertir avant la migration".into());
    }
    let liste = etat
        .pointer("/root/named_devices")
        .ok_or("registre des appareils absent")?;
    // Le sérialiseur historique représente une liste vide par une chaîne vide.
    let anciens: Vec<Ancien> = if liste == "" {
        Vec::new()
    } else {
        serde_json::from_value(liste.clone())
            .map_err(|_| "format des appareils incompatible avec la migration")?
    };
    if anciens.len() > 1024 {
        return Err("trop d’appareils dans le registre".into());
    }
    let mut appareils = Vec::new();
    let mut correspondances = Vec::new();
    let mut ids = HashSet::new();
    let mut certificats = HashSet::new();
    for ancien in anciens {
        let actif = match ancien.enabled {
            Value::Bool(b) => b,
            Value::String(ref s) if s.eq_ignore_ascii_case("true") => true,
            Value::String(ref s) if s.eq_ignore_ascii_case("false") => false,
            _ => return Err("état d’activation d’un appareil invalide".into()),
        };
        if ancien.uuid.is_empty() || ancien.uuid.len() > 128 || !ids.insert(ancien.uuid.clone()) {
            return Err("identifiant d’appareil absent, trop long ou dupliqué".into());
        }
        let mut certs = CertificateDer::pem_slice_iter(ancien.cert.as_bytes());
        let cert = certs
            .next()
            .ok_or("certificat d’appareil absent")?
            .map_err(|_| "certificat d’appareil invalide")?;
        if certs.next().is_some() {
            return Err("plusieurs certificats pour un appareil".into());
        }
        // Analyse X.509 seulement, aucun ajout aux magasins de confiance Windows.
        rustls::RootCertStore::empty()
            .add(cert.clone())
            .map_err(|_| "certificat d’appareil X.509 invalide")?;
        let fingerprint = empreinte(&cert);
        // Refuser aussi le doublon actif/inactif, sans choisir arbitrairement un droit.
        if !certificats.insert(fingerprint.clone()) {
            return Err("certificat partagé entre plusieurs appareils".into());
        }
        correspondances
            .push(json!({"uuid": ancien.uuid, "fingerprint": fingerprint, "active": actif}));
        if !actif {
            continue;
        }
        let nom = &ancien.name;
        if nom.is_empty() || nom.len() > 64 || nom.split_whitespace().collect::<Vec<_>>().join(" ") != *nom
            || nom.chars().any(|c| c.is_control() || matches!(c,
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{feff}'))
        {
            return Err("nom d’appareil incompatible : aucune modification automatique".into());
        }
        // Le contrat historique accorde tous les contrôles aux appareils activés.
        // Un champ inconnu (par exemple de nouveaux droits) a déjà provoqué un refus.
        appareils.push(Appareil {
            name: ancien.name,
            fingerprint,
            grants: 0x1ff,
            grants_rev: 1,
        });
    }
    Ok(Migration {
        appareils,
        recu: json!({"version": 1, "source_sha256": empreinte(source), "appareils": correspondances}),
    })
}

/// Initialise une destination absente, sous un parent de confiance du compagnon.
/// Publication atomique du dossier complet, sans remplacement, même s'il est vide.
/// L'appelant conserve le dossier historique pour le retour arrière et ne relance jamais
/// cette opération sur un registre natif utilisé. Ne démarre aucun moteur.
pub fn initialiser(destination: &Path, source: &[u8]) -> Result<usize, String> {
    initialiser_avec(destination, source, |p| {
        crate::dossiers::proteger(p, crate::dossiers::SYSTEME)
    })
}

pub(crate) fn initialiser_compte(destination: &Path, source: &[u8]) -> Result<usize, String> {
    initialiser_avec(destination, source, crate::dossiers::proteger_compte)
}

fn initialiser_avec(
    destination: &Path,
    source: &[u8],
    proteger: impl Fn(&Path) -> Result<(), String>,
) -> Result<usize, String> {
    let migration = preparer(source)?;
    if !destination.is_absolute() || destination.file_name().is_none() {
        return Err("destination native absolue requise".into());
    }
    let parent = destination
        .parent()
        .ok_or("parent de la destination absent")?;
    proteger(parent)?;
    if destination
        .try_exists()
        .map_err(|e| format!("destination native : {e}"))?
    {
        return Err("dossier natif déjà présent : migration refusée".into());
    }
    let mut alea = [0u8; 16];
    getrandom::fill(&mut alea).map_err(|e| format!("aléa de migration : {e}"))?;
    let travail = parent.join(format!(".migration-{}", empreinte(&alea)));
    if travail
        .try_exists()
        .map_err(|e| format!("dossier de préparation : {e}"))?
    {
        return Err("dossier de préparation déjà présent".into());
    }
    proteger(&travail)?;
    let resultat = (|| {
        ecrire(
            &travail.join(FICHIER),
            &json!({"clients": migration.appareils}),
        )?;
        ecrire(&travail.join("accio-migration.json"), &migration.recu)?;
        deplacer_sans_remplacer(&travail, destination)?;
        Ok(migration.appareils.len())
    })();
    if resultat.is_err() {
        std::fs::remove_dir_all(&travail).map_err(|e| {
            format!(
                "{} ; nettoyage de la préparation impossible : {e}",
                resultat
                    .as_ref()
                    .err()
                    .map(String::as_str)
                    .unwrap_or("migration refusée")
            )
        })?;
    }
    resultat
}

fn ecrire(chemin: &Path, valeur: &Value) -> Result<(), String> {
    let mut fichier = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(chemin)
        .map_err(|e| format!("création du registre natif : {e}"))?;
    serde_json::to_writer(&mut fichier, valeur)
        .map_err(|e| format!("écriture du registre natif : {e}"))?;
    fichier
        .flush()
        .and_then(|_| fichier.sync_all())
        .map_err(|e| format!("synchronisation du registre natif : {e}"))
}

fn deplacer_sans_remplacer(source: &Path, destination: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::PCWSTR;
    let a: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let b: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: chemins terminés par zéro, même parent ; aucun remplacement ni copie autorisé.
    unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVE_FILE_FLAGS(0)) }
        .map_err(|e| format!("publication du dossier natif : {e}"))
}

#[cfg(test)]
mod tests;
