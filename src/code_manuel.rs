//! Code manuel d'association : quand l'iPhone ne peut pas lire le QR code.
//!
//! L'interface affiche un code de 12 caractères (`ABCD-EFGH-JKLM`) à côté du QR code. Sur
//! l'iPhone, on le recopie ; l'appli Accio PC le prouve au PC par un échange de clé par mot de
//! passe (SPAKE2, bibliothèque `spake2` de RustCrypto), sur le port du canal à double certificat
//! (`collage`, en clair : l'iPhone n'a encore aucun certificat du PC). Le PC lui envoie alors,
//! chiffré par la clé de l'échange, ce que porte le QR code : jeton, empreinte du certificat du
//! moteur, code d'appairage. La suite est celle du QR code.
//!
//! - Un faux PC sur le réseau local ne connaît pas le code : l'échange échoue, l'appli ne reçoit
//!   rien et ne fait confiance à aucun certificat.
//! - Un espion ne tire rien de l'échange : SPAKE2 ne laisse essayer qu'un code par échange.
//! - Même cycle que le QR code : 5 minutes, un seul usage, annulé après [`ESSAIS_MAX`] échanges
//!   sans succès (chaque échange commencé compte).
//!
//! Format exact : `docs/collage.md`, section « Code manuel ».

use std::io::{BufRead, Write};
use std::sync::Mutex;

use aws_lc_rs::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::hmac;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use spake2::{Ed25519Group, Identity, Password, Spake2};

/// Première ligne d'un échange par code manuel
pub const ENTETE: &str = "ACCIOCODE1";

/// Caractères du code : ni 0, ni O, ni 1, ni I. 32 symboles, 5 bits chacun : 60 bits.
pub const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Longueur du code, sans les tirets
pub const LONGUEUR: usize = 12;

/// Échanges sans succès avant que le code soit annulé
pub const ESSAIS_MAX: u32 = 5;

/// Identités SPAKE2 : l'appli est le côté A, le PC le côté B
const ID_APPLI: &[u8] = b"accio-appli";
const ID_PC: &[u8] = b"accio-pc";

/// Messages dérivés de la clé de l'échange (HMAC-SHA256 avec la clé SPAKE2)
const PREUVE_APPLI: &[u8] = b"accio-code-1 preuve appli";
const CLE_BOITE: &[u8] = b"accio-code-1 boite pc";
const AAD_BOITE: &[u8] = b"accio-code-1";

/// Taille maximale d'une ligne de cet échange
const LIGNE_MAX: usize = 4096;

/// Code en cours, avec ce qu'il ouvre. Pas de `Debug` : il contient le code d'appairage.
pub struct CodeManuel {
    code: String,
    contenu: Vec<u8>,
    compte: Mutex<Compte>,
}

#[derive(Default)]
struct Compte {
    essais: u32,
    fini: bool,
}

/// Fin d'un échange, côté PC
#[derive(Debug, PartialEq, Eq)]
pub enum Issue {
    /// Code prouvé : le contenu est parti, le code ne sert plus
    Reussi,
    /// Code faux ; il reste des essais
    Faux { restants: u32 },
    /// Trop d'échanges sans succès : le code est annulé
    Annule,
    /// Aucun code en cours (ou déjà utilisé)
    Indisponible,
    /// Échange coupé avant la preuve ; il reste des essais
    Interrompu,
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
    pub fn nouveau(contenu: &Value) -> Result<Self, String> {
        let mut alea = [0u8; LONGUEUR];
        getrandom::fill(&mut alea).map_err(|e| format!("aléa du système indisponible : {e}"))?;
        // 256 est un multiple de 32 : chaque symbole est uniforme
        let code = alea
            .iter()
            .map(|o| ALPHABET[usize::from(o & 31)] as char)
            .collect();
        Ok(Self {
            code,
            contenu: contenu.to_string().into_bytes(),
            compte: Mutex::new(Compte::default()),
        })
    }

    /// Code à afficher, groupé par 4 : `ABCD-EFGH-JKLM`
    pub fn affichage(&self) -> String {
        affichage(&self.code)
    }

    /// Répond à un échange, la ligne [`ENTETE`] déjà lue
    pub fn repondre(
        &self,
        lecture: &mut impl BufRead,
        ecriture: &mut impl Write,
    ) -> Result<Issue, String> {
        let message = lire_json(lecture)?;
        let Some(theirs) = message
            .get("spake2")
            .and_then(Value::as_str)
            .and_then(|t| B64.decode(t).ok())
        else {
            ecrire_json(ecriture, &json!({"erreur": "illisible"}))?;
            return Ok(Issue::Interrompu);
        };
        // L'essai compte dès que le PC entre dans l'échange
        // Un seul échange peut consommer ce code. Un second client reçoit un refus immédiat.
        let mut c = match self.compte.try_lock() {
            Ok(c) => c,
            Err(std::sync::TryLockError::WouldBlock) => {
                ecrire_json(ecriture, &json!({"erreur": "code_occupe"}))?;
                return Ok(Issue::Indisponible);
            }
            Err(_) => return Err("verrou du code".into()),
        };
        if c.fini {
            drop(c);
            ecrire_json(ecriture, &json!({"erreur": "aucun_code"}))?;
            return Ok(Issue::Indisponible);
        }
        c.essais += 1;
        let issue = self.echanger(&theirs, lecture, ecriture);
        match issue {
            Ok(true) => {
                c.fini = true;
                Ok(Issue::Reussi)
            }
            Ok(false) | Err(_) => {
                let restants = ESSAIS_MAX.saturating_sub(c.essais);
                if restants == 0 {
                    c.fini = true;
                }
                drop(c);
                let faux = matches!(issue, Ok(false));
                let reponse = match (faux, restants) {
                    (_, 0) => json!({"erreur": "code_annule"}),
                    (true, n) => json!({"erreur": "code_faux", "restants": n}),
                    (false, _) => Value::Null,
                };
                if !reponse.is_null() {
                    // L'appli peut être déjà partie : sans importance
                    let _ = ecrire_json(ecriture, &reponse);
                }
                Ok(match (faux, restants) {
                    (_, 0) => Issue::Annule,
                    (true, n) => Issue::Faux { restants: n },
                    (false, _) => Issue::Interrompu,
                })
            }
        }
    }

    /// L'échange SPAKE2 et la preuve ; `Ok(true)` : code prouvé et contenu envoyé
    fn echanger(
        &self,
        theirs: &[u8],
        lecture: &mut impl BufRead,
        ecriture: &mut impl Write,
    ) -> Result<bool, String> {
        let (etat, ours) = Spake2::<Ed25519Group>::start_b(
            &Password::new(self.code.as_bytes()),
            &Identity::new(ID_APPLI),
            &Identity::new(ID_PC),
        );
        ecrire_json(ecriture, &json!({"spake2": B64.encode(&ours)}))?;
        let cle = etat
            .finish(theirs)
            .map_err(|e| format!("échange illisible : {e:?}"))?;
        let message = lire_json(lecture)?;
        let preuve = message
            .get("preuve")
            .and_then(Value::as_str)
            .and_then(|t| B64.decode(t).ok())
            .ok_or("preuve illisible")?;
        let cle_hmac = hmac::Key::new(hmac::HMAC_SHA256, &cle);
        if hmac::verify(&cle_hmac, PREUVE_APPLI, &preuve).is_err() {
            return Ok(false);
        }
        let boite = sceller(&cle, &self.contenu)?;
        ecrire_json(ecriture, &json!({"boite": B64.encode(boite)}))?;
        Ok(true)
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

/// Côté appli (client d'essai et tests) : prouve le code et renvoie le contenu reçu
pub fn demander(
    code: &str,
    lecture: &mut impl BufRead,
    ecriture: &mut impl Write,
) -> Result<Result<Vec<u8>, Refus>, String> {
    let (etat, ours) = Spake2::<Ed25519Group>::start_a(
        &Password::new(code.as_bytes()),
        &Identity::new(ID_APPLI),
        &Identity::new(ID_PC),
    );
    ecriture
        .write_all(format!("{ENTETE}\n").as_bytes())
        .map_err(|e| format!("envoi : {e}"))?;
    ecrire_json(ecriture, &json!({"spake2": B64.encode(&ours)}))?;
    let reponse = lire_json(lecture)?;
    if let Some(refus) = refus(&reponse) {
        return Ok(Err(refus));
    }
    let theirs = reponse
        .get("spake2")
        .and_then(Value::as_str)
        .and_then(|t| B64.decode(t).ok())
        .ok_or("réponse illisible")?;
    let cle = etat
        .finish(&theirs)
        .map_err(|e| format!("échange illisible : {e:?}"))?;
    let preuve = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &cle), PREUVE_APPLI);
    ecrire_json(ecriture, &json!({"preuve": B64.encode(preuve.as_ref())}))?;
    let reponse = lire_json(lecture)?;
    if let Some(refus) = refus(&reponse) {
        return Ok(Err(refus));
    }
    let boite = reponse
        .get("boite")
        .and_then(Value::as_str)
        .and_then(|t| B64.decode(t).ok())
        .ok_or("réponse illisible")?;
    ouvrir(&cle, boite).map(Ok)
}

fn refus(reponse: &Value) -> Option<Refus> {
    let erreur = reponse.get("erreur")?.as_str().unwrap_or_default();
    Some(match erreur {
        "aucun_code" => Refus::AucunCode,
        "code_faux" => Refus::CodeFaux {
            restants: reponse
                .get("restants")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
        },
        "code_annule" => Refus::CodeAnnule,
        autre => Refus::Autre(autre.to_owned()),
    })
}

fn cle_boite(cle: &[u8]) -> Result<LessSafeKey, String> {
    let k = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, cle), CLE_BOITE);
    UnboundKey::new(&CHACHA20_POLY1305, k.as_ref())
        .map(LessSafeKey::new)
        .map_err(|_| "clé de la boîte".to_owned())
}

/// ChaCha20-Poly1305 : nonce (12 octets) puis texte chiffré et étiquette
fn sceller(cle: &[u8], clair: &[u8]) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|e| format!("aléa du système indisponible : {e}"))?;
    let mut donnees = clair.to_vec();
    cle_boite(cle)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(AAD_BOITE),
            &mut donnees,
        )
        .map_err(|_| "chiffrement impossible")?;
    let mut boite = nonce.to_vec();
    boite.extend_from_slice(&donnees);
    Ok(boite)
}

fn ouvrir(cle: &[u8], mut boite: Vec<u8>) -> Result<Vec<u8>, String> {
    if boite.len() < 12 + 16 {
        return Err("boîte trop courte".into());
    }
    let mut donnees = boite.split_off(12);
    let nonce = Nonce::try_assume_unique_for_key(&boite).map_err(|_| "nonce illisible")?;
    let clair = cle_boite(cle)?
        .open_in_place(nonce, Aad::from(AAD_BOITE), &mut donnees)
        .map_err(|_| "boîte illisible : ce n'est pas le bon PC")?;
    Ok(clair.to_vec())
}

fn lire_json(lecture: &mut impl BufRead) -> Result<Value, String> {
    let ligne = crate::collage::lire_ligne(lecture, LIGNE_MAX)?.ok_or("échange coupé")?;
    serde_json::from_str(&ligne).map_err(|_| "message illisible".to_owned())
}

fn ecrire_json(ecriture: &mut impl Write, message: &Value) -> Result<(), String> {
    let mut ligne = message.to_string();
    ligne.push('\n');
    ecriture
        .write_all(ligne.as_bytes())
        .and_then(|()| ecriture.flush())
        .map_err(|e| format!("envoi : {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    /// Le PC répond à un échange sur un vrai socket ; renvoie l'issue côté PC et côté appli
    fn echange(
        pc: &Arc<CodeManuel>,
        saisi: &str,
    ) -> (Issue, Result<Result<Vec<u8>, Refus>, String>) {
        let ecoute = TcpListener::bind("127.0.0.1:0").expect("écoute");
        let adresse = ecoute.local_addr().expect("adresse");
        let pc = Arc::clone(pc);
        let fil = std::thread::spawn(move || {
            let (s, _) = ecoute.accept().expect("connexion");
            let mut lecture = BufReader::new(s.try_clone().expect("socket"));
            let mut ecriture = s;
            let entete = crate::collage::lire_ligne(&mut lecture, 64)
                .expect("entête")
                .expect("entête");
            assert_eq!(entete, ENTETE);
            pc.repondre(&mut lecture, &mut ecriture).expect("échange")
        });
        let s = TcpStream::connect(adresse).expect("connexion");
        let mut lecture = BufReader::new(s.try_clone().expect("socket"));
        let mut ecriture = s;
        let appli = demander(saisi, &mut lecture, &mut ecriture);
        (fil.join().expect("fil"), appli)
    }

    fn nouveau() -> Arc<CodeManuel> {
        Arc::new(
            CodeManuel::nouveau(&json!({"jeton": "ABC", "code": "1234"})).expect("code manuel"),
        )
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
        assert_ne!(c.code, nouveau().code);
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
    fn bon_code_une_seule_fois() {
        let pc = nouveau();
        let code = pc.code.clone();
        let (issue, appli) = echange(&pc, &code);
        assert_eq!(issue, Issue::Reussi);
        let contenu: Value =
            serde_json::from_slice(&appli.expect("échange").expect("accepté")).expect("JSON");
        assert_eq!(contenu, json!({"jeton": "ABC", "code": "1234"}));
        // Un seul usage
        let (issue, appli) = echange(&pc, &code);
        assert_eq!(issue, Issue::Indisponible);
        assert_eq!(appli.expect("échange"), Err(Refus::AucunCode));
    }

    #[test]
    fn annule_apres_cinq_essais() {
        let pc = nouveau();
        let faux = if pc.code == "AAAAAAAAAAAA" {
            "BBBBBBBBBBBB"
        } else {
            "AAAAAAAAAAAA"
        };
        for restants in (1..ESSAIS_MAX).rev() {
            let (issue, appli) = echange(&pc, faux);
            assert_eq!(issue, Issue::Faux { restants });
            assert_eq!(appli.expect("échange"), Err(Refus::CodeFaux { restants }));
        }
        let (issue, appli) = echange(&pc, faux);
        assert_eq!(issue, Issue::Annule);
        assert_eq!(appli.expect("échange"), Err(Refus::CodeAnnule));
        // Le bon code ne sert plus
        let code = pc.code.clone();
        let (issue, appli) = echange(&pc, &code);
        assert_eq!(issue, Issue::Indisponible);
        assert_eq!(appli.expect("échange"), Err(Refus::AucunCode));
    }

    #[test]
    fn echange_coupe_compte() {
        let pc = nouveau();
        // Message SPAKE2 envoyé, puis plus rien : l'essai est compté
        let ecoute = TcpListener::bind("127.0.0.1:0").expect("écoute");
        let adresse = ecoute.local_addr().expect("adresse");
        let pc2 = Arc::clone(&pc);
        let fil = std::thread::spawn(move || {
            let (s, _) = ecoute.accept().expect("connexion");
            let mut lecture = BufReader::new(s.try_clone().expect("socket"));
            let mut ecriture = s;
            pc2.repondre(&mut lecture, &mut ecriture).expect("échange")
        });
        let mut s = TcpStream::connect(adresse).expect("connexion");
        let (_, ours) = Spake2::<Ed25519Group>::start_a(
            &Password::new(b"AAAAAAAAAAAA"),
            &Identity::new(ID_APPLI),
            &Identity::new(ID_PC),
        );
        ecrire_json(&mut s, &json!({"spake2": B64.encode(&ours)})).expect("envoi");
        let mut ligne = [0u8; 1];
        s.read_exact(&mut ligne).expect("réponse");
        drop(s);
        assert_eq!(fil.join().expect("fil"), Issue::Interrompu);
        let restants = ESSAIS_MAX - pc.compte.lock().expect("verrou").essais;
        assert_eq!(restants, ESSAIS_MAX - 1);
    }

    #[test]
    fn boite_liee_a_la_cle() {
        let cle = [7u8; 32];
        let boite = sceller(&cle, b"contenu").expect("scellée");
        assert_eq!(ouvrir(&cle, boite.clone()).expect("ouverte"), b"contenu");
        assert!(ouvrir(&[8u8; 32], boite.clone()).is_err());
        let mut abimee = boite;
        let n = abimee.len() - 1;
        abimee[n] ^= 1;
        assert!(ouvrir(&cle, abimee).is_err());
    }
}
