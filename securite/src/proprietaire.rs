//! Clé de propriétaire : retrouver ses PC sans le QR code, et retirer un téléphone perdu.
//!
//! Chaque téléphone garde ses propres identités, jamais copiées. Le propriétaire a en plus une
//! clé ML-DSA-87 (FIPS 204), commune à ses téléphones : le Trousseau iCloud la synchronise, et
//! une phrase de 12 mots facultative la restitue sans iCloud. Elle est tirée de 16 octets
//! d'entropie : `graine = HKDF-SHA-256(sel = "Accio PC proprietaire v1", entropie,
//! info = "ML-DSA-87 graine", 32 octets)` (RFC 5869), puis `ML-DSA-87.KeyGen_internal(graine)`.
//! La phrase est l'encodage BIP-39 de l'entropie (liste française) : 128 bits, catégorie 1 du
//! NIST face à un ordinateur quantique (recherche de Grover sur 2^128).
//!
//! Signatures du propriétaire, ML-DSA-87 pur, sans contexte FIPS 204 :
//! `"Accio PC proprietaire v1\0" ‖ acte ‖ a (32 octets) ‖ b (32 octets)`.
//!
//! | Acte | `a` | `b` |
//! |---|---|---|
//! | `P` attestation : « ce PC est à moi » | empreinte de l'identité ML-DSA-87 du PC | empreinte du certificat du moteur |
//! | `A` admission d'un nouveau téléphone | exportateur TLS | empreinte du certificat du téléphone |
//! | `X` retrait d'un appareil | exportateur TLS | identifiant de l'appareil retiré |
//! | `R` remplacement de la clé | exportateur TLS | identifiant de la nouvelle clé |
//!
//! L'attestation ne vaut que pour l'identité ML-DSA-87 que le PC prouve sur la connexion
//! (`ACCIOPQ1`) : un autre PC ne peut pas la reprendre. Les autres actes sont liés à leur
//! connexion par l'exportateur (étiquette [`ETIQUETTE`]). Le PC ne connaît que la clé publique.
//! Format sur le canal : `docs/collage.md` du compagnon, « Clé de propriétaire ».

use aws_lc_rs::digest;
use aws_lc_rs::hkdf;
use aws_lc_rs::signature::{
    KeyPair, ML_DSA_87, ML_DSA_87_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
};

use crate::publication::{MLDSA87_CLE, MLDSA87_SIGNATURE};

/// Préfixe des messages signés par le propriétaire
pub const CONTEXTE: &[u8] = b"Accio PC proprietaire v1\0";
/// Étiquette de l'exportateur TLS des actes liés à une connexion (RFC 8446, section 7.5)
pub const ETIQUETTE: &[u8] = b"EXPORTER-Accio-proprietaire-v1";
/// Taille de l'exportateur TLS
pub const EXPORTATEUR: usize = 32;
/// Entropie de la clé de propriétaire (12 mots BIP-39)
pub const ENTROPIE: usize = 16;
/// Clé publique ML-DSA-87
pub const CLE: usize = MLDSA87_CLE;
/// Signature ML-DSA-87
pub const SIGNATURE: usize = MLDSA87_SIGNATURE;

const SEL: &[u8] = b"Accio PC proprietaire v1";
const INFO_GRAINE: &[u8] = b"ML-DSA-87 graine";

/// Ce que signe le propriétaire
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acte {
    Attestation,
    Admission,
    Retrait,
    Remplacement,
}

impl Acte {
    fn octet(self) -> u8 {
        match self {
            Acte::Attestation => b'P',
            Acte::Admission => b'A',
            Acte::Retrait => b'X',
            Acte::Remplacement => b'R',
        }
    }
}

/// Message signé pour `acte`
pub fn message(acte: Acte, a: &[u8; 32], b: &[u8; 32]) -> Vec<u8> {
    let mut m = Vec::with_capacity(CONTEXTE.len() + 1 + 64);
    m.extend_from_slice(CONTEXTE);
    m.push(acte.octet());
    m.extend_from_slice(a);
    m.extend_from_slice(b);
    m
}

/// Identifiant d'une clé de propriétaire : SHA-256 de la clé publique brute
pub fn identifiant(cle: &[u8]) -> [u8; 32] {
    let mut id = [0u8; 32];
    id.copy_from_slice(digest::digest(&digest::SHA256, cle).as_ref());
    id
}

/// Vérifie la signature de `acte` par la clé publique `cle` (ML-DSA-87 brute, 2 592 octets)
pub fn verifier(
    cle: &[u8],
    acte: Acte,
    a: &[u8; 32],
    b: &[u8; 32],
    signature: &[u8],
) -> Result<(), String> {
    if cle.len() != CLE || signature.len() != SIGNATURE {
        return Err("clé ou signature de propriétaire de taille invalide".into());
    }
    UnparsedPublicKey::new(&ML_DSA_87, cle)
        .verify(&message(acte, a, b), signature)
        .map_err(|_| "signature du propriétaire invalide".into())
}

/// Nom de la demande d'accès au moteur d'un téléphone admis par la clé de propriétaire : base 32
/// (RFC 4648, sans `=`) des 10 premiers octets de
/// `SHA-256("Accio PC proprietaire v1 nom\0" ‖ empreinte du certificat du téléphone)`.
pub fn nom_demande(empreinte_appareil: &[u8; 32]) -> String {
    const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut ctx = digest::Context::new(&digest::SHA256);
    ctx.update(b"Accio PC proprietaire v1 nom\0");
    ctx.update(empreinte_appareil);
    let h = ctx.finish();
    let mut nom = String::with_capacity(16);
    let (mut tampon, mut bits) = (0u32, 0u32);
    for &o in &h.as_ref()[..10] {
        tampon = (tampon << 8) | u32::from(o);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            nom.push(char::from(BASE32[((tampon >> bits) & 31) as usize]));
        }
        tampon &= (1 << bits) - 1;
    }
    nom
}

struct Longueur(usize);

impl hkdf::KeyType for Longueur {
    fn len(&self) -> usize {
        self.0
    }
}

/// Graine ML-DSA-87 tirée de l'entropie du propriétaire
pub fn graine(entropie: &[u8; ENTROPIE]) -> Result<[u8; 32], String> {
    let mut g = [0u8; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, SEL)
        .extract(entropie)
        .expand(&[INFO_GRAINE], Longueur(32))
        .and_then(|o| o.fill(&mut g))
        .map_err(|_| "graine du propriétaire impossible")?;
    Ok(g)
}

/// La clé de propriétaire elle-même, pour les clients écrits en Rust et les essais. L'appli iOS
/// fait le même calcul avec OpenSSL.
pub struct Proprietaire {
    paire: PqdsaKeyPair,
}

impl std::fmt::Debug for Proprietaire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clé de propriétaire ML-DSA-87")
    }
}

impl Proprietaire {
    pub fn depuis_entropie(entropie: &[u8; ENTROPIE]) -> Result<Self, String> {
        let paire = PqdsaKeyPair::from_seed(&ML_DSA_87_SIGNING, &graine(entropie)?)
            .map_err(|_| "clé de propriétaire impossible")?;
        Ok(Self { paire })
    }

    /// Clé publique brute (2 592 octets)
    pub fn publique(&self) -> Vec<u8> {
        self.paire.public_key().as_ref().to_vec()
    }

    pub fn identifiant(&self) -> [u8; 32] {
        identifiant(self.paire.public_key().as_ref())
    }

    pub fn signer(&self, acte: Acte, a: &[u8; 32], b: &[u8; 32]) -> Result<Vec<u8>, String> {
        let mut signature = vec![0; SIGNATURE];
        let n = self
            .paire
            .sign(&message(acte, a, b), &mut signature)
            .map_err(|_| "signature du propriétaire impossible")?;
        signature.truncate(n);
        Ok(signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(o: &[u8]) -> String {
        o.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Vecteurs d'OpenSSL 3.5.9 (`kdf HKDF`, `genpkey -algorithm ML-DSA-87 -pkeyopt hexseed`),
    /// repris par l'appli (`libs/acciocode`).
    #[test]
    fn vecteurs_openssl() {
        let entropie: [u8; ENTROPIE] = std::array::from_fn(|i| i as u8);
        assert_eq!(
            hex(&graine(&entropie).unwrap()),
            "034b341c59a8015fdcd63c54a36f09be28b8237f2c29e6e058394a563df0e0e8"
        );
        let p = Proprietaire::depuis_entropie(&entropie).unwrap();
        assert_eq!(p.publique().len(), CLE);
        assert_eq!(hex(&p.publique()[..8]), "26ba60368bd3f7d5");
        assert_eq!(
            hex(&p.identifiant()),
            "d62a44d16d20d652fc1187aea3ef928f6ce4a0fd8d7e3a353447911cf5160a74"
        );
    }

    #[test]
    fn nom_de_demande() {
        let nom = nom_demande(&[0x11; 32]);
        assert_eq!(nom.len(), 16);
        assert!(
            nom.bytes()
                .all(|c| b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".contains(&c))
        );
        assert_ne!(nom, nom_demande(&[0x12; 32]));
        assert_eq!(nom, "B2HUCY6YMKDWNXDV");
    }

    #[test]
    fn signatures_liees_a_l_acte_et_aux_valeurs() {
        let p = Proprietaire::depuis_entropie(&[7; ENTROPIE]).unwrap();
        let cle = p.publique();
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let s = p.signer(Acte::Admission, &a, &b).unwrap();
        assert!(verifier(&cle, Acte::Admission, &a, &b, &s).is_ok());
        assert!(verifier(&cle, Acte::Retrait, &a, &b, &s).is_err());
        assert!(verifier(&cle, Acte::Admission, &b, &a, &s).is_err());
        let autre = Proprietaire::depuis_entropie(&[8; ENTROPIE]).unwrap();
        assert!(verifier(&autre.publique(), Acte::Admission, &a, &b, &s).is_err());
        assert!(verifier(&cle[1..], Acte::Admission, &a, &b, &s).is_err());
        assert!(verifier(&cle, Acte::Admission, &a, &b, &s[1..]).is_err());
    }
}
