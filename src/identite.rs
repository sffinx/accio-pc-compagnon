//! Identité du PC : le certificat et la clé du moteur, et les appareils appairés au moteur.
//!
//! L'appli Accio PC reconnaît le PC à ce certificat (reçu à l'appairage du moteur, ou par son
//! empreinte dans le QR code) : le canal à double certificat (`collage`) présente donc le même.
//!
//! - Le moteur crée l'identité à son premier lancement, à l'installation : clé RSA 2048 et
//!   certificat auto-signé, dans son dossier de config (réservé au système et aux
//!   administrateurs).
//! - La clé est chiffrée par DPAPI avec la clé de la machine (`cle.dpapi`, correctif
//!   `moteur/correctifs/04-cle-dpapi.patch`). Elle n'est jamais écrite en clair. Même entropie
//!   ici et dans le moteur.
//! - Appareils appairés : ceux de l'état du moteur (`etat.json`, `root.named_devices`), activés.
//!   L'état est relu à chaque connexion : un appareil retiré est refusé aussitôt.

use std::path::Path;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::Value;

/// Entropie DPAPI de la clé du moteur (la même dans `04-cle-dpapi.patch`)
pub const ENTROPIE_CLE: &[u8] = b"Accio PC - cle du moteur";

/// Certificat et clé du moteur. Pas de `Debug` : la clé ne doit aller dans aucun journal.
pub struct Identite {
    pub certificat: CertificateDer<'static>,
    pub cle: PrivateKeyDer<'static>,
}

/// Lit l'identité du moteur dans son dossier de config
#[cfg(windows)]
pub fn charger(dossier: &Path) -> Result<Identite, String> {
    use crate::config_moteur::{CERTIFICAT, CLE, dechiffrer_machine};
    let chemin = dossier.join(CERTIFICAT);
    let certificat = CertificateDer::from_pem_file(&chemin)
        .map_err(|e| format!("certificat du PC illisible ({}) : {e}", chemin.display()))?;
    let chemin = dossier.join(CLE);
    let chiffre = std::fs::read(&chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
    let mut pem = dechiffrer_machine(&chiffre, ENTROPIE_CLE)
        .map_err(|e| format!("clé du PC illisible : {e}"))?;
    let cle = PrivateKeyDer::from_pem_slice(&pem).map_err(|e| format!("clé du PC illisible : {e}"));
    effacer(&mut pem);
    Ok(Identite {
        certificat,
        cle: cle?,
    })
}

/// Efface un tampon qui a contenu une clé (écritures que le compilateur ne retire pas)
fn effacer(octets: &mut [u8]) {
    for o in octets.iter_mut() {
        // SAFETY: pointeur valide vers un octet du tampon emprunté.
        unsafe { std::ptr::write_volatile(o, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Nom, dans le moteur, de l'appareil appairé et activé qui présente ce certificat (DER).
/// `etat` : l'état du moteur (`etat.json`).
pub fn appareil(etat: &Path, certificat: &[u8]) -> Result<Option<String>, String> {
    let texte = std::fs::read_to_string(etat).map_err(|e| format!("{} : {e}", etat.display()))?;
    appareil_dans(&texte, certificat)
}

/// Comme [`appareil`], sur le texte de l'état
pub fn appareil_dans(texte: &str, certificat: &[u8]) -> Result<Option<String>, String> {
    let etat: Value = serde_json::from_str(texte.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("état du moteur illisible : {e}"))?;
    let Some(appareils) = etat
        .pointer("/root/named_devices")
        .and_then(Value::as_array)
    else {
        return Ok(None);
    };
    for a in appareils {
        // Le moteur écrit « true » ou « false » en texte ; absent : activé
        let active = match a.get("enabled") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
            Some(_) => false,
        };
        if !active {
            continue;
        }
        let Some(pem) = a.get("cert").and_then(Value::as_str) else {
            continue;
        };
        let Ok(connu) = CertificateDer::from_pem_slice(pem.as_bytes()) else {
            continue;
        };
        if connu.as_ref() == certificat {
            let nom = a.get("name").and_then(Value::as_str).unwrap_or_default();
            return Ok(Some(nom.to_owned()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pem(der: &[u8]) -> String {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(der);
        let lignes: Vec<&str> = b64
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).expect("ASCII"))
            .collect();
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            lignes.join("\n")
        )
    }

    #[test]
    fn appareil_active_seulement() {
        let a = rcgen::generate_simple_self_signed(vec!["a".into()]).expect("certificat");
        let b = rcgen::generate_simple_self_signed(vec!["b".into()]).expect("certificat");
        let c = rcgen::generate_simple_self_signed(vec!["c".into()]).expect("certificat");
        let (da, db, dc) = (a.cert.der(), b.cert.der(), c.cert.der());
        let etat = serde_json::json!({"root": {"named_devices": [
            {"name": "iPhone", "cert": pem(da), "uuid": "1", "enabled": "true"},
            {"name": "iPhone 2", "cert": pem(db), "uuid": "2", "enabled": "false"},
            {"name": "iPad", "cert": pem(dc), "uuid": "3"},
        ]}})
        .to_string();
        assert_eq!(
            appareil_dans(&etat, da).expect("état"),
            Some("iPhone".into())
        );
        // Désactivé dans le moteur : refusé
        assert_eq!(appareil_dans(&etat, db).expect("état"), None);
        // Sans « enabled » : activé (valeur par défaut du moteur)
        assert_eq!(appareil_dans(&etat, dc).expect("état"), Some("iPad".into()));
        // Inconnu
        let d = rcgen::generate_simple_self_signed(vec!["d".into()]).expect("certificat");
        assert_eq!(appareil_dans(&etat, d.cert.der()).expect("état"), None);
        // Aucun appareil, état illisible
        assert_eq!(appareil_dans(r#"{"root":{}}"#, da).expect("état"), None);
        assert!(appareil_dans("pas du JSON", da).is_err());
    }

    #[test]
    fn effacement() {
        let mut t = *b"-----BEGIN PRIVATE KEY-----";
        effacer(&mut t);
        assert!(t.iter().all(|&o| o == 0));
    }
}
