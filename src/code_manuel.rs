//! Code manuel d'association (`ACCIOCODE2`) : quand l'appareil ne peut pas lire le QR code.
//!
//! L'interface affiche un code de 12 caractères (`ABCD-EFGH-JKLM`, 60 bits) à côté du QR code.
//! L'appli le recopie et le prouve au PC sur le canal, en TLS 1.3 à échange hybride, avec son
//! certificat d'appareil encore inconnu (admis pendant l'association, `collage`). Elle ne connaît
//! pas encore le certificat du PC : rien ne lui est dit avant que le PC ait prouvé le code.
//!
//! Les deux côtés tirent du code une clé par Argon2id ([`accio_pc_securite::association`],
//! 64 Mio, 3 passes), salée par 16 octets aléatoires de l'association que le PC envoie. Puis
//! chacun prouve le code par HMAC-SHA-256 sur l'exportateur TLS de la connexion (étiquette
//! [`ETIQUETTE`]) : l'appli d'abord, le PC ensuite avec ce que porte le QR code (secret,
//! empreinte du moteur, port, nom). La suite est celle du QR code (association v3).
//!
//! - Un faux PC, ou un intermédiaire, ne sait rien prouver. La preuve de l'appli qu'il voit ne
//!   se vérifie hors ligne qu'en essayant les 2^60 codes, chacun par Argon2id à 64 Mio : hors de
//!   portée avant la fin de l'association (5 minutes), ordinateur quantique compris.
//! - Remplace SPAKE2 (logarithme discret : cassé par un ordinateur quantique), sans autre primitive
//!   que celles de l'association v3. Plus d'échange en clair.
//! - Même cycle que le QR code : 5 minutes, un seul usage, annulé après [`ESSAIS_MAX`] preuves
//!   fausses.
//!
//! Format exact : `docs/collage.md`, section « Code manuel ».

use std::sync::Mutex;

use accio_pc_securite::association::{Cle, EXPORTATEUR, PREUVE};
use accio_pc_securite::preuve::Role;
use serde_json::Value;

/// Ligne qui ouvre l'échange, après le préambule hybride ; préfixe des réponses du PC
pub const ENTETE: &str = "ACCIOCODE2";

/// Étiquette de l'exportateur TLS des preuves du code (RFC 8446, section 7.5)
pub const ETIQUETTE: &[u8] = b"EXPORTER-Accio-code-v2";

/// Caractères du code : ni 0, ni O, ni 1, ni I. 32 symboles, 5 bits chacun : 60 bits.
pub const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Longueur du code, sans les tirets
pub const LONGUEUR: usize = 12;

/// Preuves fausses avant que le code soit annulé
pub const ESSAIS_MAX: u32 = 5;

/// Octets du sel de l'association
pub const SEL: usize = 16;

/// Code en cours, avec ce qu'il ouvre. Pas de `Debug` : il contient le code d'appairage.
pub struct CodeManuel {
    code: String,
    sel: [u8; SEL],
    cle: Cle,
    contenu: Vec<u8>,
    compte: Mutex<Compte>,
}

#[derive(Default)]
struct Compte {
    essais: u32,
    fini: bool,
}

/// Issue d'une preuve de l'appli, côté PC
#[derive(Debug, PartialEq, Eq)]
pub enum Issue {
    /// Code prouvé : le contenu part, le code ne sert plus
    Reussi,
    /// Code faux ; il reste des essais
    Faux { restants: u32 },
    /// Trop de preuves fausses : le code est annulé
    Annule,
    /// Code déjà utilisé ou annulé
    Indisponible,
}

/// Refus reçu par l'appli
#[derive(Debug, PartialEq, Eq)]
pub enum Refus {
    AucunCode,
    CodeFaux { restants: u32 },
    CodeAnnule,
    Autre(String),
}

impl CodeManuel {
    /// Nouveau code aléatoire. `contenu` : ce que l'appli reçoit si elle prouve le code.
    /// Argon2id : une fraction de seconde, une fois par association.
    pub fn nouveau(contenu: &Value) -> Result<Self, String> {
        let mut alea = [0u8; LONGUEUR + SEL];
        getrandom::fill(&mut alea).map_err(|e| format!("aléa du système indisponible : {e}"))?;
        // 256 est un multiple de 32 : chaque symbole est uniforme
        let code: String = alea[..LONGUEUR]
            .iter()
            .map(|o| ALPHABET[usize::from(o & 31)] as char)
            .collect();
        let mut sel = [0u8; SEL];
        sel.copy_from_slice(&alea[LONGUEUR..]);
        let cle = Cle::deriver(code.as_bytes(), &sel)?;
        Ok(Self {
            code,
            sel,
            cle,
            contenu: contenu.to_string().into_bytes(),
            compte: Mutex::new(Compte::default()),
        })
    }

    /// Code à afficher, groupé par 4 : `ABCD-EFGH-JKLM`
    pub fn affichage(&self) -> String {
        affichage(&self.code)
    }

    /// Sel de la clé du code, envoyé à l'appli
    pub fn sel(&self) -> &[u8; SEL] {
        &self.sel
    }

    /// Vérifie la preuve de l'appli pour la connexion de cet exportateur. Chaque preuve fausse
    /// compte ; un code prouvé ne sert plus.
    pub fn verifier(&self, exportateur: &[u8; EXPORTATEUR], preuve: &[u8]) -> Issue {
        let Ok(mut c) = self.compte.lock() else {
            return Issue::Indisponible;
        };
        if c.fini {
            return Issue::Indisponible;
        }
        if self.cle.verifier(Role::Appareil, exportateur, preuve) {
            c.fini = true;
            return Issue::Reussi;
        }
        c.essais += 1;
        let restants = ESSAIS_MAX.saturating_sub(c.essais);
        if restants == 0 {
            c.fini = true;
            return Issue::Annule;
        }
        Issue::Faux { restants }
    }

    /// Après [`Issue::Reussi`] : la preuve du PC pour cette connexion, et ce que porte le QR code
    pub fn reponse(&self, exportateur: &[u8; EXPORTATEUR]) -> ([u8; PREUVE], &[u8]) {
        (self.cle.preuve(Role::Pc, exportateur), &self.contenu)
    }
}

/// `ABCDEFGHJKLM` → `ABCD-EFGH-JKLM`
fn affichage(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

/// Code saisi → code à prouver : majuscules, sans espaces ni tirets. `None` si un caractère
/// n'est pas de l'alphabet ou si la longueur ne va pas.
pub fn normaliser(saisie: &str) -> Option<String> {
    let code: String = saisie
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == LONGUEUR && code.bytes().all(|o| ALPHABET.contains(&o))).then_some(code)
}

/// Côté appli (client d'essai et tests) : la clé du code saisi, avec le sel reçu du PC
pub fn cle_appli(code: &str, sel: &[u8]) -> Result<Cle, String> {
    if sel.len() != SEL {
        return Err("sel du code invalide".into());
    }
    Cle::deriver(code.as_bytes(), sel)
}

/// Côté appli : la réponse du PC à une preuve (`ACCIOCODE2 …` sans l'entête), refus compris
pub fn refus(reponse: &str) -> Option<Refus> {
    let mut mots = reponse.split(' ');
    Some(match (mots.next()?, mots.next()) {
        ("aucun", None) => Refus::AucunCode,
        ("faux", Some(n)) => Refus::CodeFaux {
            restants: n.parse().ok()?,
        },
        ("annule", None) => Refus::CodeAnnule,
        ("refus", None) => Refus::Autre("refus".into()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nouveau() -> CodeManuel {
        CodeManuel::nouveau(&json!({"secret": "ABC"})).expect("code manuel")
    }

    /// Vecteurs d'OpenSSL 3.5.9 (Argon2id, HMAC-SHA-256), repris par l'appli
    /// (`libs/acciocode/src/association.rs`).
    #[test]
    fn vecteurs_communs_avec_l_appli() {
        let hex = |o: &[u8]| o.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let k = cle_appli("ABCDEFGHJKLM", &[0x33; SEL]).expect("clé");
        let ex = [0x44; EXPORTATEUR];
        assert_eq!(
            hex(&k.preuve(Role::Appareil, &ex)),
            "9e40f9dde04fba47d2851151e1f0a5bc6fac727088f6f3f7ca95dd16fa53232f"
        );
        assert_eq!(
            hex(&k.preuve(Role::Pc, &ex)),
            "760e044533e61ed92a20a89eb81034a981acd12d6c4397d5ee4c1893fb1ff77c"
        );
    }

    #[test]
    fn code_tire_dans_l_alphabet() {
        let c = nouveau();
        assert_eq!(c.code.len(), LONGUEUR);
        assert!(c.code.bytes().all(|o| ALPHABET.contains(&o)));
        let a = c.affichage();
        assert_eq!(a.len(), 14);
        assert_eq!(&a[4..5], "-");
        assert_eq!(&a[9..10], "-");
        let autre = nouveau();
        assert_ne!(c.code, autre.code);
        assert_ne!(c.sel, autre.sel);
    }

    #[test]
    fn normalisation() {
        assert_eq!(
            normaliser(" abcd-efgh jkLM "),
            Some("ABCDEFGHJKLM".to_owned())
        );
        // 0, O, 1, I absents de l'alphabet ; longueur
        assert_eq!(normaliser("ABCD-EFGH-JKL0"), None);
        assert_eq!(normaliser("ABCD-EFGH-JKLO"), None);
        assert_eq!(normaliser("ABCD-EFGH-JKL1"), None);
        assert_eq!(normaliser("ABCD-EFGH-JKLI"), None);
        assert_eq!(normaliser("ABCD-EFGH-JKL"), None);
        assert_eq!(normaliser("ABCD-EFGH-JKLMN"), None);
    }

    #[test]
    fn bon_code_une_seule_fois_et_preuves_liees_a_la_connexion() {
        let pc = nouveau();
        let ex = [5u8; EXPORTATEUR];
        let appli = cle_appli(&pc.code, pc.sel()).expect("clé");
        let preuve = appli.preuve(Role::Appareil, &ex);
        // Preuve d'une autre connexion, ou du rôle du PC : fausses
        assert_eq!(
            pc.verifier(&[6u8; EXPORTATEUR], &preuve),
            Issue::Faux { restants: 4 }
        );
        assert_eq!(
            pc.verifier(&ex, &appli.preuve(Role::Pc, &ex)),
            Issue::Faux { restants: 3 }
        );
        assert_eq!(pc.verifier(&ex, &preuve), Issue::Reussi);
        let (preuve_pc, contenu) = pc.reponse(&ex);
        assert!(appli.verifier(Role::Pc, &ex, &preuve_pc));
        assert_eq!(contenu, br#"{"secret":"ABC"}"#);
        assert_eq!(pc.verifier(&ex, &preuve), Issue::Indisponible);
    }

    #[test]
    fn annule_apres_cinq_preuves_fausses() {
        let pc = nouveau();
        let ex = [5u8; EXPORTATEUR];
        let faux = cle_appli("AAAAAAAAAAAA", pc.sel()).expect("clé");
        for restants in (1..ESSAIS_MAX).rev() {
            assert_eq!(
                pc.verifier(&ex, &faux.preuve(Role::Appareil, &ex)),
                Issue::Faux { restants }
            );
        }
        assert_eq!(
            pc.verifier(&ex, &faux.preuve(Role::Appareil, &ex)),
            Issue::Annule
        );
        // Annulé : même le bon code ne passe plus
        let bon = cle_appli(&pc.code, pc.sel()).expect("clé");
        assert_eq!(
            pc.verifier(&ex, &bon.preuve(Role::Appareil, &ex)),
            Issue::Indisponible
        );
    }

    #[test]
    fn refus_lus_par_l_appli() {
        assert_eq!(refus("aucun"), Some(Refus::AucunCode));
        assert_eq!(refus("faux 3"), Some(Refus::CodeFaux { restants: 3 }));
        assert_eq!(refus("annule"), Some(Refus::CodeAnnule));
        assert_eq!(refus("faux"), None);
        assert_eq!(refus("0123"), None);
        assert!(cle_appli("ABCDEFGHJKLM", &[0; 15]).is_err());
    }
}
