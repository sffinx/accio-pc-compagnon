//! Clés de propriétaire connues de ce PC (`accio_pc_securite::proprietaire`).
//!
//! Pour chaque propriétaire : sa clé publique ML-DSA-87, son attestation de ce PC (que le PC
//! présente à un nouveau téléphone pour se faire reconnaître) et les appareils qu'il a associés
//! ou admis, par l'empreinte de leur certificat (l'identifiant du moteur). Jamais de clé privée,
//! jamais les mots de la phrase. Gardé dans `<racine>\proprietaires.json`, dossier du service.
//!
//! Un appareil retiré reste noté : la clé de propriétaire ne le réadmet jamais, même si elle lui
//! parvient encore (Trousseau iCloud d'un téléphone perdu). Seule une association depuis le PC
//! (QR code ou code manuel) le fait revenir.

use std::path::PathBuf;
use std::sync::Mutex;

use accio_pc_securite::proprietaire::{self, CLE, SIGNATURE};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Entree {
    /// Clé publique brute, base 64
    cle: String,
    /// Attestation de ce PC par la clé, base 64
    attestation: String,
    /// Empreintes (hexadécimal) des appareils de ce propriétaire
    appareils: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Contenu {
    proprietaires: Vec<Entree>,
    /// Empreintes (hexadécimal) des appareils retirés de ce PC, jamais réadmis par une clé
    #[serde(default)]
    retires: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Fichier {
    version: u32,
    #[serde(flatten)]
    contenu: Contenu,
}

/// Appareils retirés gardés en mémoire du PC, les plus anciens oubliés au-delà
const RETIRES_MAX: usize = 1024;

pub struct Registre {
    chemin: Option<PathBuf>,
    entrees: Mutex<Contenu>,
}

fn hex(octets: &[u8]) -> String {
    octets.iter().map(|b| format!("{b:02x}")).collect()
}

impl Entree {
    fn cle(&self) -> Option<Vec<u8>> {
        B64.decode(&self.cle).ok().filter(|c| c.len() == CLE)
    }

    fn identifiant(&self) -> Option<[u8; 32]> {
        self.cle().map(|c| proprietaire::identifiant(&c))
    }
}

impl Registre {
    /// Registre du service. Un fichier illisible n'est jamais écrasé : le registre reste vide et
    /// refuse d'écrire, l'erreur est rendue pour le journal.
    pub fn charger(chemin: PathBuf) -> (Self, Option<String>) {
        let lu = match std::fs::read_to_string(&chemin) {
            Ok(texte) => serde_json::from_str::<Fichier>(&texte)
                .map(|f| f.contenu)
                .map_err(|e| format!("{} : {e}", chemin.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Contenu::default()),
            Err(e) => Err(format!("{} : {e}", chemin.display())),
        };
        match lu {
            Ok(entrees) => (
                Self {
                    chemin: Some(chemin),
                    entrees: Mutex::new(entrees),
                },
                None,
            ),
            Err(e) => (
                Self {
                    chemin: None,
                    entrees: Mutex::new(Contenu::default()),
                },
                Some(e),
            ),
        }
    }

    /// Registre sans fichier (essais, mode sans service)
    pub fn en_memoire() -> Self {
        Self {
            chemin: Some(PathBuf::new()),
            entrees: Mutex::new(Contenu::default()),
        }
    }

    fn modifier<T>(&self, f: impl FnOnce(&mut Contenu) -> Result<T, String>) -> Result<T, String> {
        let mut entrees = self
            .entrees
            .lock()
            .map_err(|_| "registre des propriétaires")?;
        let chemin = self
            .chemin
            .clone()
            .ok_or("registre des propriétaires illisible : rien n'est modifié")?;
        let mut copie = entrees.clone();
        let issue = f(&mut copie)?;
        if !chemin.as_os_str().is_empty() {
            crate::ecran_session::ecrire_json(
                &chemin,
                &Fichier {
                    version: 1,
                    contenu: copie.clone(),
                },
            )?;
        }
        *entrees = copie;
        Ok(issue)
    }

    fn lire<T>(&self, f: impl FnOnce(&[Entree]) -> T) -> Option<T> {
        self.entrees.lock().ok().map(|e| f(&e.proprietaires))
    }

    /// Appareil retiré de ce PC : jamais réadmis par une clé de propriétaire
    pub fn retire(&self, appareil: &[u8; 32]) -> bool {
        let appareil = hex(appareil);
        self.entrees
            .lock()
            .map(|e| e.retires.contains(&appareil))
            .unwrap_or(true)
    }

    /// Au moins une clé de propriétaire : le canal laisse alors entrer un appareil inconnu pour
    /// la seule admission par cette clé.
    pub fn actif(&self) -> bool {
        self.lire(|e| !e.is_empty()).unwrap_or(false)
    }

    pub fn cle(&self, id: &[u8; 32]) -> Option<Vec<u8>> {
        self.lire(|e| {
            e.iter()
                .find(|x| x.identifiant().as_ref() == Some(id))
                .and_then(Entree::cle)
        })
        .flatten()
    }

    pub fn attestation(&self, id: &[u8; 32]) -> Option<Vec<u8>> {
        self.lire(|e| {
            e.iter()
                .find(|x| x.identifiant().as_ref() == Some(id))
                .and_then(|x| B64.decode(&x.attestation).ok())
                .filter(|a| a.len() == SIGNATURE)
        })
        .flatten()
    }

    /// Appareils de ce propriétaire (empreintes en hexadécimal)
    pub fn appareils(&self, id: &[u8; 32]) -> Vec<String> {
        self.lire(|e| {
            e.iter()
                .find(|x| x.identifiant().as_ref() == Some(id))
                .map(|x| x.appareils.clone())
                .unwrap_or_default()
        })
        .unwrap_or_default()
    }

    /// Appareil lié à une clé de propriétaire de ce PC (empreinte en hexadécimal)
    pub fn lie(&self, appareil: &str) -> bool {
        let appareil = appareil.to_ascii_lowercase();
        self.lire(|e| e.iter().any(|x| x.appareils.contains(&appareil)))
            .unwrap_or(true)
    }

    /// Clé (déjà vérifiée par son attestation) gardée, et l'appareil qui l'a présentée lié à elle
    pub fn enregistrer(
        &self,
        cle: &[u8],
        attestation: &[u8],
        appareil: &[u8; 32],
    ) -> Result<[u8; 32], String> {
        if cle.len() != CLE || attestation.len() != SIGNATURE {
            return Err("clé de propriétaire de taille invalide".into());
        }
        let id = proprietaire::identifiant(cle);
        let appareil = hex(appareil);
        self.modifier(|c| {
            // Appareil appairé depuis le PC : il n'est plus retiré
            c.retires.retain(|a| *a != appareil);
            let e = &mut c.proprietaires;
            match e.iter_mut().find(|x| x.identifiant() == Some(id)) {
                Some(x) => {
                    x.attestation = B64.encode(attestation);
                    if !x.appareils.contains(&appareil) {
                        x.appareils.push(appareil);
                    }
                }
                None => e.push(Entree {
                    cle: B64.encode(cle),
                    attestation: B64.encode(attestation),
                    appareils: vec![appareil],
                }),
            }
            Ok(id)
        })
    }

    pub fn ajouter_appareil(&self, id: &[u8; 32], appareil: &[u8; 32]) -> Result<(), String> {
        let appareil = hex(appareil);
        self.modifier(|c| {
            if c.retires.contains(&appareil) {
                return Err("appareil retiré de ce PC".into());
            }
            let x = c
                .proprietaires
                .iter_mut()
                .find(|x| x.identifiant().as_ref() == Some(id))
                .ok_or("propriétaire inconnu")?;
            if !x.appareils.contains(&appareil) {
                x.appareils.push(appareil);
            }
            Ok(())
        })
    }

    /// L'appareil n'appartient plus à personne (retiré du moteur) et reste noté comme retiré
    pub fn oublier_appareil(&self, appareil: &str) -> Result<(), String> {
        let appareil = appareil.to_ascii_lowercase();
        let deja = self
            .entrees
            .lock()
            .map(|c| {
                c.retires.contains(&appareil)
                    && !c
                        .proprietaires
                        .iter()
                        .any(|x| x.appareils.contains(&appareil))
            })
            .unwrap_or(false);
        if deja {
            return Ok(());
        }
        self.modifier(|c| {
            for x in c.proprietaires.iter_mut() {
                x.appareils.retain(|a| *a != appareil);
            }
            if !c.retires.contains(&appareil) {
                c.retires.push(appareil);
                if c.retires.len() > RETIRES_MAX {
                    c.retires.remove(0);
                }
            }
            Ok(())
        })
    }

    /// Nouvelle clé (attestation déjà vérifiée) à la place de l'ancienne, mêmes appareils
    pub fn remplacer(
        &self,
        ancien: &[u8; 32],
        cle: &[u8],
        attestation: &[u8],
    ) -> Result<[u8; 32], String> {
        if cle.len() != CLE || attestation.len() != SIGNATURE {
            return Err("clé de propriétaire de taille invalide".into());
        }
        let id = proprietaire::identifiant(cle);
        self.modifier(|c| {
            let e = &mut c.proprietaires;
            let i = e
                .iter()
                .position(|x| x.identifiant().as_ref() == Some(ancien))
                .ok_or("propriétaire inconnu")?;
            let mut appareils = e.remove(i).appareils;
            if let Some(j) = e.iter().position(|x| x.identifiant() == Some(id)) {
                for a in e.remove(j).appareils {
                    if !appareils.contains(&a) {
                        appareils.push(a);
                    }
                }
            }
            e.push(Entree {
                cle: B64.encode(cle),
                attestation: B64.encode(attestation),
                appareils,
            });
            Ok(id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use accio_pc_securite::proprietaire::{Acte, Proprietaire};

    fn cle(n: u8) -> (Vec<u8>, Vec<u8>) {
        let p = Proprietaire::depuis_entropie(&[n; 16]).unwrap();
        let a = p.signer(Acte::Attestation, &[1; 32], &[2; 32]).unwrap();
        (p.publique(), a)
    }

    #[test]
    fn enregistrer_admettre_retirer_remplacer_et_relire() {
        let dossier =
            std::env::temp_dir().join(format!("accio-proprietaires-{}", std::process::id()));
        std::fs::create_dir_all(&dossier).unwrap();
        let chemin = dossier.join("proprietaires.json");
        let _ = std::fs::remove_file(&chemin);
        let (r, erreur) = Registre::charger(chemin.clone());
        assert!(erreur.is_none() && !r.actif());
        let (c1, a1) = cle(1);
        let id1 = r.enregistrer(&c1, &a1, &[0xaa; 32]).unwrap();
        assert!(r.actif());
        assert_eq!(r.cle(&id1).unwrap(), c1);
        assert_eq!(r.attestation(&id1).unwrap(), a1);
        r.ajouter_appareil(&id1, &[0xbb; 32]).unwrap();
        r.ajouter_appareil(&id1, &[0xbb; 32]).unwrap();
        assert_eq!(r.appareils(&id1), vec!["aa".repeat(32), "bb".repeat(32)]);
        r.oublier_appareil(&"AA".repeat(32)).unwrap();
        assert_eq!(r.appareils(&id1), vec!["bb".repeat(32)]);
        // Retiré : jamais réadmis par la clé, jusqu'à une nouvelle association depuis le PC
        assert!(r.retire(&[0xaa; 32]) && !r.retire(&[0xbb; 32]));
        assert!(!r.lie(&"aa".repeat(32)) && r.lie(&"BB".repeat(32)));
        assert!(r.ajouter_appareil(&id1, &[0xaa; 32]).is_err());
        r.oublier_appareil(&"aa".repeat(32)).unwrap();
        r.enregistrer(&c1, &a1, &[0xaa; 32]).unwrap();
        assert!(!r.retire(&[0xaa; 32]));
        r.oublier_appareil(&"aa".repeat(32)).unwrap();
        assert!(r.retire(&[0xaa; 32]));
        let (c2, a2) = cle(2);
        let id2 = r.remplacer(&id1, &c2, &a2).unwrap();
        assert!(r.cle(&id1).is_none());
        assert_eq!(r.appareils(&id2), vec!["bb".repeat(32)]);
        // Relu tel quel
        let (relu, erreur) = Registre::charger(chemin.clone());
        assert!(erreur.is_none());
        assert_eq!(relu.cle(&id2).unwrap(), c2);
        assert!(relu.ajouter_appareil(&id1, &[0xcc; 32]).is_err());
        assert!(relu.retire(&[0xaa; 32]));
        // Fichier abîmé : jamais écrasé
        std::fs::write(&chemin, "{").unwrap();
        let (abime, erreur) = Registre::charger(chemin.clone());
        assert!(erreur.is_some() && !abime.actif());
        assert!(abime.enregistrer(&c1, &a1, &[0xaa; 32]).is_err());
        assert_eq!(std::fs::read_to_string(&chemin).unwrap(), "{");
        let _ = std::fs::remove_dir_all(&dossier);
    }
}
