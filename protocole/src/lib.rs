//! Contrats de messages indépendants du système et du compagnon.
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod accio;
pub mod canal;
pub mod ecran;
pub mod licence;

pub const PROTOCOLE: u64 = 1;
pub const MESSAGE_MAX: usize = 64 * 1024;
pub const CAPACITES_V1: &[&str] = &[
    "etat",
    "association",
    "appareils",
    "reglages",
    "diagnostic",
    "reparation",
    "pont_reseau",
    "collage",
    "ecran_modes",
    "ecran_virtuel",
    "ecran_verrouillage",
    "uac",
    "manettes",
    "evenements_session",
];

fn minimum() -> u64 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Offre {
    pub protocole: u64,
    #[serde(default = "minimum")]
    pub protocole_min: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacites: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accord {
    pub protocole: u64,
    pub capacites: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refus {
    Illisible,
    AppliAncienne,
    SocleAncien,
}

impl Offre {
    pub fn socle() -> Self {
        Self {
            protocole: PROTOCOLE,
            protocole_min: 1,
            // Les nouvelles commandes exigent un accord explicite. Une liste absente
            // désigne toujours le jeu historique CAPACITES_V1.
            capacites: Some(
                CAPACITES_V1
                    .iter()
                    .copied()
                    .chain(["maj_signee", "fin_session", "licence"])
                    .map(str::to_owned)
                    .collect(),
            ),
        }
    }

    pub fn autonome() -> Self {
        Self {
            capacites: Some(
                [
                    "etat",
                    "association",
                    "appareils",
                    "reglages",
                    "licence",
                    "pont_reseau",
                    "collage",
                ]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            ),
            ..Self::socle()
        }
    }

    pub fn lire(message: &Value) -> Result<Self, Refus> {
        serde_json::from_value(message.clone()).map_err(|_| Refus::Illisible)
    }

    fn verifier(&self) -> Result<(), Refus> {
        if self.protocole_min == 0
            || (self.protocole != 0 && self.protocole_min > self.protocole)
            || self.capacites.as_ref().is_some_and(|c| {
                c.len() > 64
                    || c.iter().any(|s| {
                        s.is_empty()
                            || s.len() > 64
                            || !s.bytes().all(|b| {
                                b.is_ascii_lowercase()
                                    || b.is_ascii_digit()
                                    || b == b'_'
                                    || b == b'.'
                            })
                    })
            })
        {
            return Err(Refus::Illisible);
        }
        Ok(())
    }

    fn liste(&self) -> Vec<String> {
        self.capacites
            .clone()
            .unwrap_or_else(|| CAPACITES_V1.iter().map(|s| (*s).into()).collect())
    }

    /// La plus haute version commune ; seules les capacités connues des deux côtés restent.
    /// Une ancienne offre sans liste désigne exclusivement le contrat historique v1.
    pub fn negocier(&self, autre: &Self) -> Result<Accord, Refus> {
        self.verifier()?;
        autre.verifier()?;
        if autre.protocole < self.protocole_min {
            return Err(Refus::AppliAncienne);
        }
        if self.protocole < autre.protocole_min {
            return Err(Refus::SocleAncien);
        }
        let autre_liste = autre.liste();
        let mut capacites: Vec<String> = self
            .liste()
            .into_iter()
            .filter(|s| autre_liste.contains(s))
            .collect();
        capacites.sort();
        capacites.dedup();
        Ok(Accord {
            protocole: self.protocole.min(autre.protocole),
            capacites,
        })
    }
}

impl Accord {
    pub fn permet(&self, capacite: &str) -> bool {
        self.capacites.iter().any(|c| c == capacite)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ancien_client_et_socle_recent() {
        let client: Offre = serde_json::from_value(json!({"protocole": 1})).unwrap();
        let socle = Offre {
            protocole: 3,
            ..Offre::socle()
        };
        let accord = socle.negocier(&client).unwrap();
        assert_eq!(accord.protocole, 1);
        assert!(accord.permet("collage"));
        assert!(!accord.permet("maj_signee"));
        assert!(!accord.permet("fin_session"));
    }

    #[test]
    fn client_recent_et_ancien_socle() {
        let client = Offre {
            protocole: 7,
            capacites: Some(vec!["collage".into(), "future".into()]),
            ..Offre::socle()
        };
        let socle: Offre = serde_json::from_value(json!({"protocole": 1})).unwrap();
        assert_eq!(
            socle.negocier(&client).unwrap(),
            Accord {
                protocole: 1,
                capacites: vec!["collage".into()]
            }
        );
    }

    #[test]
    fn capacite_absente_et_liste_vide() {
        let client = Offre {
            capacites: Some(vec![]),
            ..Offre::socle()
        };
        assert!(
            Offre::socle()
                .negocier(&client)
                .unwrap()
                .capacites
                .is_empty()
        );
    }

    #[test]
    fn versions_sans_intersection_refusees() {
        let ancien = Offre {
            protocole: 0,
            ..Offre::socle()
        };
        assert_eq!(Offre::socle().negocier(&ancien), Err(Refus::AppliAncienne));
        let recent = Offre {
            protocole: 7,
            protocole_min: 2,
            ..Offre::socle()
        };
        assert_eq!(Offre::socle().negocier(&recent), Err(Refus::SocleAncien));
    }

    #[test]
    fn limites_et_offres_malformees() {
        for offre in [
            Offre {
                protocole_min: 0,
                ..Offre::socle()
            },
            Offre {
                protocole: 3,
                protocole_min: 4,
                ..Offre::socle()
            },
            Offre {
                capacites: Some(vec!["collage".into(); 65]),
                ..Offre::socle()
            },
            Offre {
                capacites: Some(vec!["a\nb".into()]),
                ..Offre::socle()
            },
        ] {
            assert_eq!(Offre::socle().negocier(&offre), Err(Refus::Illisible));
        }
    }
}
