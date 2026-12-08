//! Le moteur de streaming (voir `config_moteur`) : son interface d'administration, en HTTPS sur
//! ce PC.
//!
//! Elle n'écoute que pour ce PC (`origin_web_ui_allowed = pc`). Son certificat est épinglé :
//! le compagnon ne parle qu'à son moteur, jamais à un autre programme qui prendrait ce port.
//! Requêtes sans en-tête `Origin` ni `Referer` : le moteur les traite comme venant d'un
//! programme, sans jeton anti-falsification (réservé aux navigateurs).

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use serde::Deserialize;
use serde_json::{Value, json};

#[cfg(windows)]
pub mod migration_native;
pub mod natif;

/// Demande d'appairage d'un appareil, en attente du code
#[derive(Debug, Clone, Deserialize)]
pub struct DemandeAppairage {
    /// Identifiant de la demande (32 caractères hexadécimaux)
    pub id: String,
    /// Nom envoyé par l'appareil (`devicename`)
    pub name: String,
    /// Adresse d'où vient la demande
    pub address: String,
}

/// Appareil appairé au moteur
#[derive(Debug, Clone, Deserialize)]
pub struct Appareil {
    pub name: String,
    pub uuid: String,
}

pub struct Moteur {
    port_web: u16,
    autorisation: String,
    tls: Arc<ClientConfig>,
    empreinte: [u8; 32],
}

impl Moteur {
    /// `config` : dossier de configuration du moteur, qui contient son certificat
    /// (`config_moteur::CERTIFICAT`) ; `port` : son port de base, l'interface est sur `port + 1`.
    pub fn ouvrir(
        config: &Path,
        port: u16,
        utilisateur: &str,
        mot_de_passe: &str,
    ) -> Result<Self, String> {
        let chemin = config.join(crate::config_moteur::CERTIFICAT);
        let certificat = CertificateDer::from_pem_file(&chemin).map_err(|e| {
            format!(
                "certificat du moteur illisible ({}) : {e}",
                chemin.display()
            )
        })?;
        let jeton = base64::engine::general_purpose::STANDARD
            .encode(format!("{utilisateur}:{mot_de_passe}"));
        let port_web = port.checked_add(1).ok_or("port du moteur invalide")?;
        Self::avec_certificat(certificat, port_web, format!("Basic {jeton}"))
    }

    /// Transport HTTPS local commun ; l’autorisation est préparée par chaque protocole.
    fn avec_certificat(
        certificat: CertificateDer<'static>,
        port_web: u16,
        autorisation: String,
    ) -> Result<Self, String> {
        let mut empreinte = [0u8; 32];
        empreinte.copy_from_slice(
            aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, certificat.as_ref()).as_ref(),
        );

        let fournisseur = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let verificateur = Arc::new(CertificatEpingle {
            attendu: certificat,
            algorithmes: fournisseur.signature_verification_algorithms,
        });
        let tls = ClientConfig::builder_with_provider(fournisseur)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS : {e}"))?
            .dangerous()
            .with_custom_certificate_verifier(verificateur)
            .with_no_client_auth();
        Ok(Self {
            port_web,
            autorisation,
            tls: Arc::new(tls),
            empreinte,
        })
    }

    /// SHA-256 du certificat du moteur : l'iPhone le reçoit par le QR code pour reconnaître ce PC
    pub fn empreinte(&self) -> &[u8; 32] {
        &self.empreinte
    }

    pub fn demandes_appairage(&self) -> Result<Vec<DemandeAppairage>, String> {
        #[derive(Deserialize)]
        struct Reponse {
            pairings: Vec<DemandeAppairage>,
        }
        let r: Reponse = serde_json::from_value(self.requete("GET", "/api/pin", None)?)
            .map_err(|e| format!("réponse inattendue du moteur : {e}"))?;
        Ok(r.pairings)
    }

    /// Donne le code à la demande `id` ; vrai si l'appareil est appairé
    pub fn appairer(&self, id: &str, code: &str, nom: &str) -> Result<bool, String> {
        let r = self.requete(
            "POST",
            "/api/pin",
            Some(json!({ "pairing_id": id, "pin": code, "name": nom })),
        )?;
        Ok(r["status"].as_bool() == Some(true))
    }

    pub fn appareils(&self) -> Result<Vec<Appareil>, String> {
        #[derive(Deserialize)]
        struct Reponse {
            named_certs: Vec<Appareil>,
        }
        let r: Reponse = serde_json::from_value(self.requete("GET", "/api/clients/list", None)?)
            .map_err(|e| format!("réponse inattendue du moteur : {e}"))?;
        Ok(r.named_certs)
    }

    pub fn retirer(&self, uuid: &str) -> Result<bool, String> {
        let r = self.requete("POST", "/api/clients/unpair", Some(json!({ "uuid": uuid })))?;
        Ok(r["status"].as_bool() == Some(true))
    }

    /// Ferme l'appli en cours, comme un appareil qui quitte : les commandes de fin de session
    /// s'exécutent
    pub fn fermer_appli(&self) -> Result<bool, String> {
        let r = self.requete("POST", "/api/apps/close", Some(json!({})))?;
        Ok(r["status"].as_bool() == Some(true))
    }

    /// Une requête, une connexion : l'interface sert peu, et jamais en continu
    fn requete(&self, methode: &str, chemin: &str, corps: Option<Value>) -> Result<Value, String> {
        let adresse = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port_web));
        let tcp = TcpStream::connect_timeout(&adresse, Duration::from_secs(3))
            .map_err(|e| format!("moteur injoignable sur le port {} : {e}", self.port_web))?;
        let delai = Some(Duration::from_secs(10));
        tcp.set_read_timeout(delai)
            .and_then(|()| tcp.set_write_timeout(delai))
            .map_err(|e| e.to_string())?;
        let connexion = ClientConnection::new(
            self.tls.clone(),
            ServerName::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST).into()),
        )
        .map_err(|e| format!("TLS : {e}"))?;
        let mut flux = StreamOwned::new(connexion, tcp);

        let corps = corps.map(|c| c.to_string()).unwrap_or_default();
        let mut texte = format!(
            "{methode} {chemin} HTTP/1.1\r\nHost: localhost:{}\r\nAuthorization: {}\r\nAccept: application/json\r\nConnection: close\r\n",
            self.port_web, self.autorisation
        );
        if methode != "GET" {
            texte.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                corps.len()
            ));
        }
        texte.push_str("\r\n");
        texte.push_str(&corps);
        flux.write_all(texte.as_bytes())
            .map_err(|e| format!("envoi au moteur : {e}"))?;

        let mut brut = Vec::new();
        match flux.read_to_end(&mut brut) {
            Ok(_) => {}
            // Le moteur ferme la connexion sans le signal de fin TLS : la réponse est complète
            Err(e) if e.kind() == ErrorKind::UnexpectedEof && !brut.is_empty() => {}
            Err(e) => return Err(format!("réponse du moteur : {e}")),
        }
        let (statut, contenu) = decouper_reponse(&brut)?;
        match statut {
            202 | 204 if contenu.is_empty() => Ok(Value::Null),
            200..=299 => serde_json::from_slice(&contenu)
                .map_err(|e| format!("réponse du moteur illisible : {e}")),
            401 => Err("identifiants refusés par le moteur".into()),
            _ => Err(format!(
                "le moteur répond {statut} : {}",
                String::from_utf8_lossy(&contenu).trim()
            )),
        }
    }
}

/// Statut et corps d'une réponse HTTP/1.1 (longueur annoncée, découpage par morceaux, ou fin de connexion)
fn decouper_reponse(brut: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let fin = brut
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("réponse du moteur incomplète")?;
    let entete = String::from_utf8_lossy(&brut[..fin]);
    let corps = &brut[fin + 4..];
    let mut lignes = entete.split("\r\n");
    let statut = lignes
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("ligne de statut du moteur illisible")?;
    let mut longueur = None;
    let mut morceaux = false;
    for ligne in lignes {
        if let Some((nom, valeur)) = ligne.split_once(':') {
            let valeur = valeur.trim();
            if nom.eq_ignore_ascii_case("content-length") {
                longueur = valeur.parse::<usize>().ok();
            } else if nom.eq_ignore_ascii_case("transfer-encoding")
                && valeur.eq_ignore_ascii_case("chunked")
            {
                morceaux = true;
            }
        }
    }
    if morceaux {
        return Ok((statut, recoller_morceaux(corps)?));
    }
    match longueur {
        Some(n) if n <= corps.len() => Ok((statut, corps[..n].to_vec())),
        Some(_) => Err("réponse du moteur tronquée".into()),
        None => Ok((statut, corps.to_vec())),
    }
}

fn recoller_morceaux(mut reste: &[u8]) -> Result<Vec<u8>, String> {
    let mut corps = Vec::new();
    loop {
        let fin = reste
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("morceau mal formé")?;
        let taille = std::str::from_utf8(&reste[..fin])
            .ok()
            .and_then(|t| usize::from_str_radix(t.split(';').next().unwrap_or("").trim(), 16).ok())
            .ok_or("taille de morceau illisible")?;
        reste = &reste[fin + 2..];
        if taille == 0 {
            return Ok(corps);
        }
        if reste.len() < taille + 2 {
            return Err("morceau tronqué".into());
        }
        corps.extend_from_slice(&reste[..taille]);
        reste = &reste[taille + 2..];
    }
}

/// N'accepte que le certificat du moteur, octet pour octet. Les signatures de la poignée de
/// main TLS restent vérifiées par rustls avec la clé de ce certificat.
#[derive(Debug)]
pub struct CertificatEpingle {
    pub attendu: CertificateDer<'static>,
    pub algorithmes: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for CertificatEpingle {
    fn verify_server_cert(
        &self,
        certificat: &CertificateDer<'_>,
        _intermediaires: &[CertificateDer<'_>],
        _nom: &ServerName<'_>,
        _ocsp: &[u8],
        _maintenant: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if certificat.as_ref() == self.attendu.as_ref() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificat: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, certificat, signature, &self.algorithmes)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificat: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificat, signature, &self.algorithmes)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithmes.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reponse_avec_longueur() {
        let (s, c) =
            decouper_reponse(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").expect("réponse");
        assert_eq!((s, c.as_slice()), (200, b"{}".as_slice()));
    }

    #[test]
    fn reponse_par_morceaux() {
        let brut = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        let (_, c) = decouper_reponse(brut).expect("réponse");
        assert_eq!(c, b"{\"a\":1}");
    }

    #[test]
    fn reponse_tronquee_refusee() {
        assert!(decouper_reponse(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}").is_err());
        assert!(decouper_reponse(b"HTTP/1.1 200 OK\r\n").is_err());
    }
}
