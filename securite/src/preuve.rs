//! Preuve hybride liée à une connexion TLS 1.3.
//!
//! Un canal d'Accio PC s'authentifie deux fois : par le certificat de la poignée de main TLS
//! (clé classique épinglée : P-256 pour le PC, RSA pour l'appareil) et par une signature
//! ML-DSA-87 (FIPS 204) sur une valeur exportée de cette même connexion (RFC 8446 §7.5). Un
//! imposteur doit donc casser les deux algorithmes. La valeur exportée dépend de toute la
//! poignée de main : une preuve ne sert que pour sa connexion.
//!
//! Message signé, [`message`] :
//!
//! ```text
//! CONTEXTE || rôle (1 octet : b'P' pour le PC, b'A' pour l'appareil) || exportateur (32 octets)
//! ```
//!
//! Le rôle empêche de renvoyer à un pair sa propre preuve. Format d'une preuve sur le canal,
//! [`Preuve::encoder`] : longueur du certificat sur 2 octets (gros-boutiste), certificat X.509
//! DER, puis la signature ML-DSA-87 (4 627 octets). L'empreinte d'un certificat est le SHA-256
//! de son DER, comme pour les épinglages existants.
//!
//! Coût : environ 12 Ko et une signature ML-DSA-87 par sens et par connexion.

use aws_lc_rs::signature::{ML_DSA_87_SIGNING, PqdsaKeyPair};
use rustls::pki_types::CertificateDer;

/// Étiquette de l'exportateur TLS, sans contexte
pub const ETIQUETTE: &[u8] = b"EXPORTER-Accio-preuve-hybride-v1";
/// Taille de la valeur exportée
pub const EXPORTATEUR: usize = 32;
/// Préfixe du message signé
pub const CONTEXTE: &[u8] = b"Accio PC - preuve hybride v1\0";
/// Taille d'une signature ML-DSA-87
pub const SIGNATURE: usize = crate::publication::MLDSA87_SIGNATURE;
/// Plus grand certificat accepté
pub const CERTIFICAT_MAX: usize = 16 * 1024;

/// Ce que le vérificateur retient de l'identité ML-DSA-87 d'un pair reconnu par sa clé classique.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentitePq {
    /// Aucune encore : authentification classique seule, le temps que le pair passe à ML-DSA-87.
    Aucune,
    /// Offerte et retenue, pas encore confirmée par une connexion du pair avec elle.
    EnAttente([u8; 32]),
    /// Confirmée : la preuve hybride est exigée à chaque connexion.
    Confirmee([u8; 32]),
}

/// État renvoyé à l'appareil après sa preuve : ce que le PC retient de sa clé ML-DSA-87.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Retenue {
    /// Le PC ne retient pas cette clé : la prochaine session l'offre.
    Non = 0,
    /// Retenue, à confirmer par une session sur ML-DSA-87.
    EnAttente = 1,
    /// Confirmée.
    Confirmee = 2,
}

/// Qui signe : le rôle entre dans le message signé.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Le PC (serveur du canal)
    Pc,
    /// L'appareil (client du canal)
    Appareil,
}

impl Role {
    pub(crate) fn octet(self) -> u8 {
        match self {
            Role::Pc => b'P',
            Role::Appareil => b'A',
        }
    }
}

/// Le message que signe `role` pour la connexion dont l'exportateur vaut `exportateur`.
pub fn message(role: Role, exportateur: &[u8; EXPORTATEUR]) -> Vec<u8> {
    let mut m = Vec::with_capacity(CONTEXTE.len() + 1 + EXPORTATEUR);
    m.extend_from_slice(CONTEXTE);
    m.push(role.octet());
    m.extend_from_slice(exportateur);
    m
}

/// SHA-256 d'un certificat DER : l'empreinte épinglée.
pub fn empreinte(certificat: &[u8]) -> [u8; 32] {
    let d = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, certificat);
    let mut e = [0u8; 32];
    e.copy_from_slice(d.as_ref());
    e
}

/// Une preuve reçue ou à envoyer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preuve {
    /// Certificat ML-DSA-87 du signataire, DER
    pub certificat: Vec<u8>,
    /// Signature ML-DSA-87 de [`message`]
    pub signature: Vec<u8>,
}

impl Preuve {
    /// Format du canal : longueur du certificat (2 octets), certificat, signature.
    pub fn encoder(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(2 + self.certificat.len() + self.signature.len());
        // La longueur est bornée à la construction (CERTIFICAT_MAX < 65 536).
        let n = u16::try_from(self.certificat.len()).unwrap_or(u16::MAX);
        o.extend_from_slice(&n.to_be_bytes());
        o.extend_from_slice(&self.certificat);
        o.extend_from_slice(&self.signature);
        o
    }

    /// Lit le format du canal. Toute autre taille est refusée.
    pub fn decoder(octets: &[u8]) -> Result<Preuve, String> {
        let (n, reste) = octets
            .split_first_chunk::<2>()
            .ok_or("preuve hybride tronquée")?;
        let n = usize::from(u16::from_be_bytes(*n));
        if n == 0 || n > CERTIFICAT_MAX || reste.len() != n + SIGNATURE {
            return Err("preuve hybride de taille invalide".into());
        }
        let (certificat, signature) = reste.split_at(n);
        Ok(Preuve {
            certificat: certificat.to_vec(),
            signature: signature.to_vec(),
        })
    }

    /// Taille encodée la plus grande acceptée
    pub const MAX: usize = 2 + CERTIFICAT_MAX + SIGNATURE;
}

/// Une identité ML-DSA-87 capable de prouver : son certificat et sa clé.
pub struct Signataire {
    certificat: Vec<u8>,
    cle: PqdsaKeyPair,
}

impl std::fmt::Debug for Signataire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Signataire ML-DSA-87")
    }
}

impl Signataire {
    /// Certificat DER et clé PKCS#8 DER. Refuse une clé qui ne correspond pas au certificat.
    pub fn nouveau(certificat: Vec<u8>, cle_pkcs8: &[u8]) -> Result<Signataire, String> {
        if certificat.is_empty() || certificat.len() > CERTIFICAT_MAX {
            return Err("certificat ML-DSA-87 de taille invalide".into());
        }
        let cle = PqdsaKeyPair::from_pkcs8(&ML_DSA_87_SIGNING, cle_pkcs8)
            .map_err(|_| "clé ML-DSA-87 illisible")?;
        let s = Signataire { certificat, cle };
        // Contrôle de cohérence : une preuve d'essai doit se vérifier avec le certificat.
        let essai = [0x5a; EXPORTATEUR];
        let preuve = s.prouver(Role::Pc, &essai)?;
        verifier(&preuve, &empreinte(&s.certificat), Role::Pc, &essai)
            .map_err(|_| "clé ML-DSA-87 différente du certificat".to_owned())?;
        Ok(s)
    }

    /// Certificat et clé en PEM (`CERTIFICATE`, `PRIVATE KEY`).
    pub fn depuis_pem(certificat: &str, cle: &str) -> Result<Signataire, String> {
        use rustls::pki_types::PrivateKeyDer;
        use rustls::pki_types::pem::PemObject;
        let c = CertificateDer::from_pem_slice(certificat.as_bytes())
            .map_err(|_| "certificat ML-DSA-87 illisible")?;
        let k =
            PrivateKeyDer::from_pem_slice(cle.as_bytes()).map_err(|_| "clé ML-DSA-87 illisible")?;
        let PrivateKeyDer::Pkcs8(k) = k else {
            return Err("clé ML-DSA-87 hors PKCS#8".into());
        };
        Signataire::nouveau(c.to_vec(), k.secret_pkcs8_der())
    }

    /// Empreinte du certificat
    pub fn empreinte(&self) -> [u8; 32] {
        empreinte(&self.certificat)
    }

    /// Preuve de `role` pour la connexion dont l'exportateur vaut `exportateur`.
    pub fn prouver(&self, role: Role, exportateur: &[u8; EXPORTATEUR]) -> Result<Preuve, String> {
        let mut signature = vec![0; SIGNATURE];
        let n = self
            .cle
            .sign(&message(role, exportateur), &mut signature)
            .map_err(|_| "signature ML-DSA-87 impossible")?;
        signature.truncate(n);
        Ok(Preuve {
            certificat: self.certificat.clone(),
            signature,
        })
    }
}

/// Vérifie la preuve de `role` : le certificat doit avoir l'empreinte `attendue` et sa clé
/// ML-DSA-87 doit avoir signé le message de cette connexion. Aucun autre algorithme n'est admis.
pub fn verifier(
    preuve: &Preuve,
    attendue: &[u8; 32],
    role: Role,
    exportateur: &[u8; EXPORTATEUR],
) -> Result<(), String> {
    // Empreintes publiques : une comparaison ordinaire suffit.
    if &empreinte(&preuve.certificat) != attendue {
        return Err("preuve hybride d'une autre identité".into());
    }
    verifier_signature(preuve, role, exportateur)
}

/// Vérifie seulement la signature, sans épinglage : pour une identité pas encore connue, dont
/// l'empreinte est ensuite retenue (premier contact sur un canal déjà authentifié).
pub fn verifier_signature(
    preuve: &Preuve,
    role: Role,
    exportateur: &[u8; EXPORTATEUR],
) -> Result<(), String> {
    let der = CertificateDer::from(preuve.certificat.as_slice());
    let certificat = webpki::EndEntityCert::try_from(&der)
        .map_err(|_| "certificat de preuve hybride illisible")?;
    certificat
        .verify_signature(
            webpki::aws_lc_rs::ML_DSA_87,
            &message(role, exportateur),
            &preuve.signature,
        )
        .map_err(|_| "signature ML-DSA-87 de la preuve hybride invalide".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identite() -> Signataire {
        let cle = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_87).unwrap();
        let certificat = rcgen::CertificateParams::new(vec!["accio".into()])
            .unwrap()
            .self_signed(&cle)
            .unwrap();
        Signataire::depuis_pem(&certificat.pem(), &cle.serialize_pem()).unwrap()
    }

    #[test]
    fn une_preuve_se_verifie_et_garde_sa_taille() {
        let s = identite();
        let ex = [7; EXPORTATEUR];
        let p = s.prouver(Role::Appareil, &ex).unwrap();
        assert_eq!(p.signature.len(), SIGNATURE);
        let encodee = p.encoder();
        assert!(encodee.len() < 13_000, "{} octets", encodee.len());
        let lue = Preuve::decoder(&encodee).unwrap();
        assert_eq!(lue, p);
        verifier(&lue, &s.empreinte(), Role::Appareil, &ex).unwrap();
    }

    #[test]
    fn une_preuve_ne_vaut_que_pour_sa_connexion_son_role_et_son_identite() {
        let s = identite();
        let autre = identite();
        let ex = [7; EXPORTATEUR];
        let p = s.prouver(Role::Appareil, &ex).unwrap();
        assert!(verifier(&p, &s.empreinte(), Role::Appareil, &[8; EXPORTATEUR]).is_err());
        assert!(verifier(&p, &s.empreinte(), Role::Pc, &ex).is_err());
        assert!(verifier(&p, &autre.empreinte(), Role::Appareil, &ex).is_err());
        // Certificat d'une autre identité accolé à la signature : refusé.
        let melange = Preuve {
            certificat: autre.prouver(Role::Appareil, &ex).unwrap().certificat,
            signature: p.signature.clone(),
        };
        assert!(verifier(&melange, &autre.empreinte(), Role::Appareil, &ex).is_err());
        let mut abimee = p.clone();
        abimee.signature[100] ^= 1;
        assert!(verifier(&abimee, &s.empreinte(), Role::Appareil, &ex).is_err());
    }

    #[test]
    fn un_certificat_classique_ne_prouve_rien() {
        let cle = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let certificat = rcgen::CertificateParams::new(vec!["accio".into()])
            .unwrap()
            .self_signed(&cle)
            .unwrap();
        let p = Preuve {
            certificat: certificat.der().to_vec(),
            signature: vec![0; SIGNATURE],
        };
        assert!(verifier_signature(&p, Role::Pc, &[1; EXPORTATEUR]).is_err());
        assert!(Signataire::depuis_pem(&certificat.pem(), &cle.serialize_pem()).is_err());
    }

    #[test]
    fn les_tailles_invalides_sont_refusees() {
        assert!(Preuve::decoder(&[]).is_err());
        assert!(Preuve::decoder(&[0, 0]).is_err());
        let p = identite()
            .prouver(Role::Pc, &[1; EXPORTATEUR])
            .unwrap()
            .encoder();
        assert!(Preuve::decoder(&p[..p.len() - 1]).is_err());
        let mut long = p.clone();
        long.push(0);
        assert!(Preuve::decoder(&long).is_err());
        let mut trop = vec![0xff, 0xff];
        trop.resize(2 + 65_535 + SIGNATURE, 0);
        assert!(Preuve::decoder(&trop).is_err());
    }

    /// Clé et certificat d'une autre identité : refusés à la construction.
    #[test]
    fn cle_et_certificat_doivent_aller_ensemble() {
        let a = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_87).unwrap();
        let b = rcgen::KeyPair::generate_for(&rcgen::PKCS_ML_DSA_87).unwrap();
        let certificat = rcgen::CertificateParams::new(vec!["accio".into()])
            .unwrap()
            .self_signed(&a)
            .unwrap();
        assert!(Signataire::depuis_pem(&certificat.pem(), &b.serialize_pem()).is_err());
    }
}
