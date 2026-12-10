//! Association v3 : le secret du QR code (ou le code manuel) ne circule jamais en clair.
//!
//! Le QR code porte un secret de 80 bits. Les deux côtés en tirent une clé `K` par Argon2id
//! (RFC 9106, deuxième jeu de paramètres recommandé : 64 Mio, 3 passes, 4 voies), salée par le
//! contexte et l'empreinte du PC que porte le QR code. De `K` viennent, par HMAC-SHA-256 :
//!
//! - le nom de la demande d'appairage au moteur, 80 bits : le PC n'approuve que la demande qui
//!   le porte, sans que le secret passe dans la demande ;
//! - les preuves de l'appareil puis du PC, sur l'exportateur TLS d'une connexion du canal
//!   (TLS 1.3 à échange hybride) : chacun prouve à l'autre qu'il a vu le QR code, sur cette
//!   connexion-là. Un intermédiaire qui relaierait la demande ne sait produire ni l'une ni
//!   l'autre, même avec un ordinateur quantique : tout est symétrique.
//!
//! Format exact : `docs/post-quantique.md`, section « Association v3 ».

use aws_lc_rs::hmac;

use crate::preuve::Role;

/// Étiquette de l'exportateur TLS des preuves d'association (RFC 8446, section 7.5)
pub const ETIQUETTE: &[u8] = b"EXPORTER-Accio-association-v3";
/// Octets d'exportateur signés par les preuves
pub const EXPORTATEUR: usize = 32;
/// Octets du secret du QR code (80 bits, 16 caractères en base 32)
pub const SECRET: usize = 10;
/// Octets du nom de la demande d'appairage (80 bits, 16 caractères en base 32)
pub const NOM: usize = 10;
/// Octets d'une preuve (HMAC-SHA-256)
pub const PREUVE: usize = 32;

const SEL: &[u8] = b"Accio PC association 3\0";
const CONTEXTE_NOM: &[u8] = b"Accio PC association 3 nom";
const CONTEXTE_PREUVE: &[u8] = b"Accio PC association 3 preuve\0";
/// RFC 9106, section 4, deuxième option : 64 Mio, 3 passes, 4 voies.
const MEMOIRE_KIO: u32 = 64 * 1024;
const PASSES: u32 = 3;
const VOIES: u32 = 4;

/// Clé d'association `K`, effacée à la fin de sa vie
pub struct Cle {
    cle: hmac::Key,
    brute: [u8; 32],
}

impl Cle {
    /// `K = Argon2id(secret, sel = contexte ‖ empreinte du PC)`. `empreinte_pc` : les octets
    /// d'empreinte que porte le QR code (16).
    pub fn deriver(secret: &[u8], empreinte_pc: &[u8]) -> Result<Self, String> {
        if secret.is_empty() || empreinte_pc.len() != 16 {
            return Err("secret ou empreinte d'association invalide".into());
        }
        let params = argon2::Params::new(MEMOIRE_KIO, PASSES, VOIES, Some(32))
            .map_err(|e| format!("paramètres Argon2id : {e}"))?;
        let argon =
            argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let mut sel = Vec::with_capacity(SEL.len() + empreinte_pc.len());
        sel.extend_from_slice(SEL);
        sel.extend_from_slice(empreinte_pc);
        let mut brute = [0u8; 32];
        argon
            .hash_password_into(secret, &sel, &mut brute)
            .map_err(|e| format!("Argon2id : {e}"))?;
        Ok(Self {
            cle: hmac::Key::new(hmac::HMAC_SHA256, &brute),
            brute,
        })
    }

    /// Nom de la demande d'appairage : 80 bits de `HMAC(K, contexte)`
    pub fn nom(&self) -> [u8; NOM] {
        let tag = hmac::sign(&self.cle, CONTEXTE_NOM);
        let mut nom = [0u8; NOM];
        nom.copy_from_slice(&tag.as_ref()[..NOM]);
        nom
    }

    /// Preuve de `role` sur la connexion dont `exportateur` est l'exportateur TLS
    pub fn preuve(&self, role: Role, exportateur: &[u8; EXPORTATEUR]) -> [u8; PREUVE] {
        let tag = hmac::sign(&self.cle, &message(role, exportateur));
        let mut preuve = [0u8; PREUVE];
        preuve.copy_from_slice(tag.as_ref());
        preuve
    }

    /// Vrai si `preuve` est celle de `role` sur cette connexion (comparaison à temps constant)
    pub fn verifier(&self, role: Role, exportateur: &[u8; EXPORTATEUR], preuve: &[u8]) -> bool {
        hmac::verify(&self.cle, &message(role, exportateur), preuve).is_ok()
    }

    #[cfg(test)]
    fn brute(&self) -> &[u8; 32] {
        &self.brute
    }
}

impl Drop for Cle {
    fn drop(&mut self) {
        self.brute.fill(0);
        std::hint::black_box(&self.brute);
    }
}

fn message(role: Role, exportateur: &[u8; EXPORTATEUR]) -> Vec<u8> {
    let mut m = Vec::with_capacity(CONTEXTE_PREUVE.len() + 1 + EXPORTATEUR);
    m.extend_from_slice(CONTEXTE_PREUVE);
    m.push(role.octet());
    m.extend_from_slice(exportateur);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(o: &[u8]) -> String {
        o.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Valeurs recoupées avec OpenSSL 3.5.9 (`openssl kdf … ARGON2ID`, `openssl dgst -mac HMAC`),
    /// celui de l'appli : les deux côtés doivent s'accorder.
    #[test]
    fn vecteurs_communs() {
        let k = Cle::deriver(b"0123456789", &[0x11; 16]).unwrap();
        let ex = [0x22; EXPORTATEUR];
        assert_eq!(hex(k.brute()), VECTEUR_K);
        assert_eq!(hex(&k.nom()), VECTEUR_NOM);
        assert_eq!(hex(&k.preuve(Role::Appareil, &ex)), VECTEUR_A);
        assert_eq!(hex(&k.preuve(Role::Pc, &ex)), VECTEUR_P);
    }

    const VECTEUR_K: &str = "9079ed0c4cede2b123aa244127fc6f545e01c959085a4bc836b1bbbeef24b3c6";
    const VECTEUR_NOM: &str = "07d51a17cf7b428d4fb1";
    const VECTEUR_A: &str = "d22607984acaa9a0f796f494b15e99f8900db40c572667bc4c20af4e84b0ea2b";
    const VECTEUR_P: &str = "42fe0bb1dd20866ea2f5af16d7540b3eadf32864ab5cd4a0822a76d0891d55b1";

    #[test]
    fn preuves_liees_au_role_a_la_connexion_et_au_secret() {
        let k = Cle::deriver(b"ABCDEFGHIJ", &[7; 16]).unwrap();
        let ex = [1; EXPORTATEUR];
        let a = k.preuve(Role::Appareil, &ex);
        assert!(k.verifier(Role::Appareil, &ex, &a));
        assert!(!k.verifier(Role::Pc, &ex, &a));
        assert!(!k.verifier(Role::Appareil, &[2; EXPORTATEUR], &a));
        assert!(!k.verifier(Role::Appareil, &ex, &a[..31]));
        let autre = Cle::deriver(b"ABCDEFGHIK", &[7; 16]).unwrap();
        assert!(!autre.verifier(Role::Appareil, &ex, &a));
        assert_ne!(autre.nom(), k.nom());
        // Autre PC (empreinte du QR code) : autre clé
        let ailleurs = Cle::deriver(b"ABCDEFGHIJ", &[8; 16]).unwrap();
        assert!(!ailleurs.verifier(Role::Appareil, &ex, &a));
        assert!(Cle::deriver(b"", &[7; 16]).is_err());
        assert!(Cle::deriver(b"ABCDEFGHIJ", &[7; 15]).is_err());
    }
}
