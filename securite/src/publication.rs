//! Signature hybride des manifestes de mise à jour.
//!
//! Un manifeste n'est accepté que si **deux** signatures sont valides : Ed25519 (RFC 8032) et
//! ML-DSA-87 (FIPS 204, niveau 5 du NIST). Une seule ne suffit jamais. Un faussaire doit casser
//! les deux algorithmes, l'un classique et éprouvé depuis 2011, l'autre résistant à un
//! ordinateur quantique.
//!
//! Format du fichier de signature, taille fixe ([`SIGNATURE`] = 4 691 octets) :
//!
//! ```text
//! signature Ed25519 (64 octets) || signature ML-DSA-87 (4 627 octets)
//! ```
//!
//! Les deux signent le même message, [`CONTEXTE`] suivi du manifeste. Le contexte sépare ce
//! format de l'ancien, où Ed25519 signait le manifeste nu : une ancienne signature ne vaut pas
//! pour le nouveau format, et une signature d'un autre usage de ces clés non plus.
//!
//! Coût mesuré par les essais : vérification des deux en moins d'une milliseconde, 4,6 Ko de
//! plus par paquet.

use aws_lc_rs::signature::{
    ED25519, Ed25519KeyPair, KeyPair, ML_DSA_87, ML_DSA_87_SIGNING, PqdsaKeyPair, UnparsedPublicKey,
};

/// Préfixe du message signé par les deux algorithmes
pub const CONTEXTE: &[u8] = b"Accio PC - manifeste - signature hybride v2\0";

/// Taille d'une signature Ed25519
pub const ED25519_SIGNATURE: usize = 64;
/// Taille d'une clé publique Ed25519
pub const ED25519_CLE: usize = 32;
/// Taille d'une signature ML-DSA-87 (FIPS 204, tableau 2)
pub const MLDSA87_SIGNATURE: usize = 4627;
/// Taille d'une clé publique ML-DSA-87 (FIPS 204, tableau 2)
pub const MLDSA87_CLE: usize = 2592;
/// Taille du fichier de signature hybride
pub const SIGNATURE: usize = ED25519_SIGNATURE + MLDSA87_SIGNATURE;

/// Les deux clés publiques de publication. Elles sont compilées dans le programme.
#[derive(Clone, Copy)]
pub struct ClesPublication<'a> {
    pub ed25519: &'a [u8; ED25519_CLE],
    pub mldsa87: &'a [u8; MLDSA87_CLE],
}

/// Clé Ed25519 de publication d'Accio PC. Sa partie privée reste hors du dépôt et des journaux.
pub const ACCIO_ED25519: [u8; ED25519_CLE] = [
    0xb8, 0xc3, 0x62, 0x7c, 0xfd, 0x50, 0x67, 0xdf, 0x22, 0x43, 0xac, 0x74, 0x7a, 0xa9, 0x61, 0xab,
    0x61, 0xaf, 0x60, 0x95, 0x64, 0xed, 0xef, 0x27, 0x10, 0x27, 0xeb, 0x38, 0x7f, 0x4c, 0x40, 0xc8,
];

/// Clé ML-DSA-87 de publication d'Accio PC (FIPS 204), brute, générée sur le PC de publication.
/// Sa partie privée reste hors du dépôt. Un fichier qui ne contient que des zéros ne valide rien.
pub const ACCIO_MLDSA87: [u8; MLDSA87_CLE] =
    *include_bytes!("../../ressources/publication-mldsa87.cle");

/// Les deux clés de publication d'Accio PC : compilées dans le compagnon, et dans l'outil de
/// publication, qui refuse de signer avec d'autres clés.
pub const ACCIO: ClesPublication<'static> = ClesPublication {
    ed25519: &ACCIO_ED25519,
    mldsa87: &ACCIO_MLDSA87,
};

/// Raison d'un refus. Aucune ne laisse passer le manifeste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refus {
    /// Le fichier n'a pas la taille d'une signature hybride (ancien format compris)
    Taille,
    /// La signature Ed25519 est fausse
    Ed25519,
    /// La signature ML-DSA-87 est fausse
    MlDsa87,
    /// Les deux sont fausses
    Les2,
}

impl std::fmt::Display for Refus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refus::Taille => "signature hybride absente ou incomplète",
            Refus::Ed25519 => "signature Ed25519 refusée",
            Refus::MlDsa87 => "signature ML-DSA-87 refusée",
            Refus::Les2 => "signatures Ed25519 et ML-DSA-87 refusées",
        })
    }
}

/// Message signé : [`CONTEXTE`] puis le contenu
fn message(contenu: &[u8]) -> Vec<u8> {
    [CONTEXTE, contenu].concat()
}

/// Vérifie la signature hybride de `contenu`. Les deux signatures sont toujours contrôlées.
pub fn verifier(cles: ClesPublication<'_>, contenu: &[u8], signature: &[u8]) -> Result<(), Refus> {
    if signature.len() != SIGNATURE {
        return Err(Refus::Taille);
    }
    let (ed, ml) = signature.split_at(ED25519_SIGNATURE);
    let m = message(contenu);
    let ed = UnparsedPublicKey::new(&ED25519, cles.ed25519)
        .verify(&m, ed)
        .is_ok();
    let ml = UnparsedPublicKey::new(&ML_DSA_87, cles.mldsa87)
        .verify(&m, ml)
        .is_ok();
    match (ed, ml) {
        (true, true) => Ok(()),
        (false, true) => Err(Refus::Ed25519),
        (true, false) => Err(Refus::MlDsa87),
        (false, false) => Err(Refus::Les2),
    }
}

/// Ancien format : Ed25519 seule, sur le contenu nu. À n'utiliser que pour relire un reçu ou
/// une version **déjà installés** dans un dossier réservé au système, jamais pour accepter un
/// nouveau paquet.
pub fn verifier_ancien_format(
    ed25519: &[u8; ED25519_CLE],
    contenu: &[u8],
    signature: &[u8],
) -> Result<(), Refus> {
    if signature.len() != ED25519_SIGNATURE {
        return Err(Refus::Taille);
    }
    UnparsedPublicKey::new(&ED25519, ed25519)
        .verify(contenu, signature)
        .map_err(|_| Refus::Ed25519)
}

/// Les deux clés privées de publication, pour l'outil de signature et les essais.
pub struct Signataire {
    ed25519: Ed25519KeyPair,
    mldsa87: PqdsaKeyPair,
}

impl Signataire {
    /// Clés au format PKCS#8 (DER) : Ed25519 (RFC 8410) et ML-DSA-87 (graine, RFC 9881)
    pub fn depuis_pkcs8(ed25519: &[u8], mldsa87: &[u8]) -> Result<Self, String> {
        Ok(Self {
            ed25519: Ed25519KeyPair::from_pkcs8_maybe_unchecked(ed25519)
                .map_err(|e| format!("clé Ed25519 illisible : {e}"))?,
            mldsa87: PqdsaKeyPair::from_pkcs8(&ML_DSA_87_SIGNING, mldsa87)
                .map_err(|e| format!("clé ML-DSA-87 illisible : {e}"))?,
        })
    }

    /// Signature hybride de `contenu`, au format du fichier ([`SIGNATURE`] octets)
    pub fn signer(&self, contenu: &[u8]) -> Result<Vec<u8>, String> {
        let m = message(contenu);
        let mut signature = vec![0u8; SIGNATURE];
        let (ed, ml) = signature.split_at_mut(ED25519_SIGNATURE);
        ed.copy_from_slice(self.ed25519.sign(&m).as_ref());
        let n = self
            .mldsa87
            .sign(&m, ml)
            .map_err(|_| "signature ML-DSA-87 impossible".to_owned())?;
        if n != MLDSA87_SIGNATURE {
            return Err("taille de signature ML-DSA-87 inattendue".into());
        }
        Ok(signature)
    }

    /// Clé publique Ed25519
    pub fn ed25519_publique(&self) -> [u8; ED25519_CLE] {
        let mut cle = [0u8; ED25519_CLE];
        cle.copy_from_slice(self.ed25519.public_key().as_ref());
        cle
    }

    /// Clé publique ML-DSA-87, brute
    pub fn mldsa87_publique(&self) -> Result<[u8; MLDSA87_CLE], String> {
        self.mldsa87
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| "taille de clé publique ML-DSA-87 inattendue".to_owned())
    }
}

/// Nouvelle clé ML-DSA-87 : PKCS#8 (graine de 32 octets, 54 octets en tout) et clé publique.
/// La graine vient de l'aléa du système (aws-lc-rs).
pub fn generer_mldsa87() -> Result<(Vec<u8>, [u8; MLDSA87_CLE]), String> {
    let paire = PqdsaKeyPair::generate(&ML_DSA_87_SIGNING)
        .map_err(|_| "génération ML-DSA-87 impossible".to_owned())?;
    let pkcs8 = paire
        .to_pkcs8v1()
        .map_err(|_| "export PKCS#8 ML-DSA-87 impossible".to_owned())?;
    let publique = paire
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| "taille de clé publique ML-DSA-87 inattendue".to_owned())?;
    Ok((pkcs8.as_ref().to_vec(), publique))
}

/// Nouvelle clé Ed25519, PKCS#8 v2 (pour les essais et une rotation future)
pub fn generer_ed25519() -> Result<Vec<u8>, String> {
    let rng = aws_lc_rs::rand::SystemRandom::new();
    Ed25519KeyPair::generate_pkcs8(&rng)
        .map(|d| d.as_ref().to_vec())
        .map_err(|_| "génération Ed25519 impossible".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signataire() -> Signataire {
        let (ml, _) = generer_mldsa87().unwrap();
        Signataire::depuis_pkcs8(&generer_ed25519().unwrap(), &ml).unwrap()
    }

    fn cles(s: &Signataire) -> ([u8; 32], [u8; MLDSA87_CLE]) {
        (s.ed25519_publique(), s.mldsa87_publique().unwrap())
    }

    #[test]
    fn tailles_de_la_norme() {
        let s = signataire();
        assert_eq!(s.signer(b"{}").unwrap().len(), 4691);
        assert_eq!(s.mldsa87_publique().unwrap().len(), 2592);
        // Graine seule : 54 octets, au lieu de 4 896 pour la clé étendue
        let (pkcs8, _) = generer_mldsa87().unwrap();
        assert!(pkcs8.len() < 100, "{}", pkcs8.len());
    }

    #[test]
    fn les_deux_signatures_sont_exigees() {
        let s = signataire();
        let (ed, ml) = cles(&s);
        let c = ClesPublication {
            ed25519: &ed,
            mldsa87: &ml,
        };
        let contenu = br#"{"schema":1}"#;
        let sig = s.signer(contenu).unwrap();
        assert_eq!(verifier(c, contenu, &sig), Ok(()));

        let mut fausse_ed = sig.clone();
        fausse_ed[3] ^= 1;
        assert_eq!(verifier(c, contenu, &fausse_ed), Err(Refus::Ed25519));

        let mut fausse_ml = sig.clone();
        fausse_ml[ED25519_SIGNATURE + 100] ^= 1;
        assert_eq!(verifier(c, contenu, &fausse_ml), Err(Refus::MlDsa87));

        let mut deux = fausse_ed.clone();
        deux[ED25519_SIGNATURE + 100] ^= 1;
        assert_eq!(verifier(c, contenu, &deux), Err(Refus::Les2));

        // Contenu modifié d'un octet
        assert_eq!(verifier(c, br#"{"schema":2}"#, &sig), Err(Refus::Les2));
    }

    #[test]
    fn une_signature_seule_ou_tronquee_est_refusee() {
        let s = signataire();
        let (ed, ml) = cles(&s);
        let c = ClesPublication {
            ed25519: &ed,
            mldsa87: &ml,
        };
        let contenu = b"manifeste";
        let sig = s.signer(contenu).unwrap();
        for taille in [0, 64, 4627, SIGNATURE - 1] {
            assert_eq!(verifier(c, contenu, &sig[..taille]), Err(Refus::Taille));
        }
        let longue = [sig.as_slice(), &[0]].concat();
        assert_eq!(verifier(c, contenu, &longue), Err(Refus::Taille));
        // ML-DSA seule, complétée par des zéros à la place d'Ed25519
        let mut sans_ed = sig.clone();
        sans_ed[..ED25519_SIGNATURE].fill(0);
        assert_eq!(verifier(c, contenu, &sans_ed), Err(Refus::Ed25519));
    }

    #[test]
    fn l_ancien_format_ne_passe_pas_pour_le_nouveau() {
        let ed_pkcs8 = generer_ed25519().unwrap();
        let (ml_pkcs8, _) = generer_mldsa87().unwrap();
        let s = Signataire::depuis_pkcs8(&ed_pkcs8, &ml_pkcs8).unwrap();
        let (ed, ml) = cles(&s);
        let contenu = b"manifeste";
        // Ancienne signature : Ed25519 sur le contenu nu
        let ancienne = Ed25519KeyPair::from_pkcs8(&ed_pkcs8).unwrap().sign(contenu);
        assert_eq!(
            verifier_ancien_format(&ed, contenu, ancienne.as_ref()),
            Ok(())
        );
        // Placée dans un fichier hybride avec une vraie signature ML-DSA : refusée
        let mut melange = s.signer(contenu).unwrap();
        melange[..ED25519_SIGNATURE].copy_from_slice(ancienne.as_ref());
        let c = ClesPublication {
            ed25519: &ed,
            mldsa87: &ml,
        };
        assert_eq!(verifier(c, contenu, &melange), Err(Refus::Ed25519));
        // Et la partie Ed25519 du nouveau format ne vaut pas comme ancienne signature
        let nouvelle = s.signer(contenu).unwrap();
        assert_eq!(
            verifier_ancien_format(&ed, contenu, &nouvelle[..ED25519_SIGNATURE]),
            Err(Refus::Ed25519)
        );
    }

    #[test]
    fn une_autre_cle_ml_dsa_est_refusee() {
        let s = signataire();
        let autre = signataire();
        let (ed, _) = cles(&s);
        let (_, ml_autre) = cles(&autre);
        let c = ClesPublication {
            ed25519: &ed,
            mldsa87: &ml_autre,
        };
        let sig = s.signer(b"x").unwrap();
        assert_eq!(verifier(c, b"x", &sig), Err(Refus::MlDsa87));
    }

    #[test]
    fn la_cle_privee_relue_signe_pareil() {
        let (pkcs8, publique) = generer_mldsa87().unwrap();
        let s = Signataire::depuis_pkcs8(&generer_ed25519().unwrap(), &pkcs8).unwrap();
        assert_eq!(s.mldsa87_publique().unwrap(), publique);
    }
}
