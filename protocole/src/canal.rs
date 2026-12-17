//! Messages du tube local. Les données métier restent des objets extensibles.
use crate::{Accord, Offre, Refus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Commande {
    #[serde(rename = "etat")]
    Etat,
    #[serde(rename = "abonner")]
    Abonner,
    #[serde(rename = "acces.connexion")]
    Connexion,
    #[serde(rename = "acces.prolonger")]
    Prolonger,
    #[serde(rename = "acces.pause")]
    Pause,
    #[serde(rename = "acces.reprise")]
    Reprise,
    #[serde(rename = "acces.deconnexion")]
    Deconnexion,
    #[serde(rename = "acces.rappel_vu")]
    RappelVu,
    #[serde(rename = "association.demarrer")]
    Associer,
    #[serde(rename = "association.annuler")]
    AnnulerAssociation,
    #[serde(rename = "appareils.retirer")]
    RetirerAppareil,
    #[serde(rename = "reglages.reinitialiser")]
    Reinitialiser,
    #[serde(rename = "reglages.ecrire")]
    Reglage,
    #[serde(rename = "reglages.politique")]
    EtatPolitique,
    #[serde(rename = "diagnostic.creer")]
    Diagnostic,
    #[serde(rename = "session.terminer")]
    Terminer,
    #[serde(rename = "mise_a_jour.rechercher")]
    RechercherMaj,
    #[serde(rename = "mise_a_jour.installer")]
    InstallerMaj,
    #[serde(rename = "licence.activer")]
    ActiverLicence,
    #[serde(rename = "reparer")]
    Reparer,
}

impl Commande {
    pub fn lire(message: &Value) -> Option<Self> {
        serde_json::from_value(message.get("demande")?.clone()).ok()
    }
    pub fn capacite(self) -> &'static str {
        match self {
            Self::Etat | Self::Abonner => "etat",
            Self::Connexion
            | Self::Prolonger
            | Self::Pause
            | Self::Reprise
            | Self::Deconnexion
            | Self::RappelVu => "pont_reseau",
            Self::Associer | Self::AnnulerAssociation => "association",
            Self::RetirerAppareil => "appareils",
            Self::Reglage | Self::Reinitialiser | Self::EtatPolitique => "reglages",
            Self::Diagnostic => "diagnostic",
            Self::Terminer => "fin_session",
            Self::RechercherMaj | Self::InstallerMaj => "maj_signee",
            Self::ActiverLicence => "licence",
            Self::Reparer => "reparation",
        }
    }
}

pub fn bonjour(version: &str, offre: &Offre) -> Value {
    json!({"evenement": "bonjour", "version": version,
        "protocole": offre.protocole, "protocole_min": offre.protocole_min,
        "capacites": offre.capacites, "negociation": true})
}

pub fn ok(id: &Value, donnees: Value) -> Value {
    json!({"id": id, "ok": true, "donnees": donnees})
}

pub fn erreur(id: &Value, texte: &str) -> Value {
    json!({"id": id, "ok": false, "erreur": texte})
}

pub fn refus(id: &Value, code: &str) -> Value {
    json!({"id": id, "ok": false, "code": code})
}

/// État propre à une connexion. La première demande fixe le contrat ; pas de renégociation
/// concurrente avec une commande qui modifie le système.
pub struct Session {
    offre: Offre,
    accord: Option<Accord>,
    commencee: bool,
    refusee: bool,
}

impl Session {
    pub fn nouvelle(offre: Offre) -> Self {
        Self {
            offre,
            accord: None,
            commencee: false,
            refusee: false,
        }
    }

    /// `Some` est une réponse immédiate ; `None` autorise le gestionnaire métier.
    pub fn recevoir(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        if message.get("demande").and_then(Value::as_str) == Some("bonjour") {
            if self.commencee {
                return Some(refus(&id, "negociation_terminee"));
            }
            self.commencee = true;
            let resultat =
                Offre::lire(&message["parametres"]).and_then(|o| self.offre.negocier(&o));
            return Some(match resultat {
                Ok(accord) => {
                    let reponse = ok(&id, json!(accord));
                    self.accord = Some(accord);
                    reponse
                }
                Err(e) => {
                    self.refusee = true;
                    refus(
                        &id,
                        match e {
                            Refus::Illisible => "negociation_illisible",
                            Refus::AppliAncienne => "appli_ancienne",
                            Refus::SocleAncien => "socle_ancien",
                        },
                    )
                }
            });
        }
        if !self.commencee {
            self.commencee = true;
            let historique = Offre {
                protocole: 1,
                protocole_min: 1,
                capacites: None,
            };
            match self.offre.negocier(&historique) {
                Ok(accord) => self.accord = Some(accord),
                Err(_) => self.refusee = true,
            }
        }
        if self.refusee {
            return Some(refus(&id, "negociation_refusee"));
        }
        if let Some(commande) = Commande::lire(message)
            && !self
                .accord
                .as_ref()
                .is_some_and(|a| a.permet(commande.capacite()))
        {
            return Some(refus(&id, "capacite_absente"));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn le_code_ne_part_jamais_sur_un_canal_historique() {
        let mut session = Session::nouvelle(Offre::socle());
        let refus = session.recevoir(&json!({"demande":"licence.activer","id":1}));
        assert_eq!(refus.expect("refus")["ok"], false);
    }

    #[test]
    fn inconnu_reste_inconnu_et_capacite_absente_refusee() {
        assert_eq!(Commande::lire(&json!({"demande": "future"})), None);
        let mut session = Session::nouvelle(Offre::socle());
        assert_eq!(
            session
                .recevoir(&json!({"id": 1, "demande": "bonjour", "parametres": {
                    "protocole": 7, "capacites": ["etat", "future"]
                }}))
                .unwrap()["donnees"]["capacites"],
            json!(["etat"])
        );
        assert_eq!(
            session
                .recevoir(&json!({"id": 2, "demande": "acces.connexion"}))
                .unwrap()["code"],
            "capacite_absente"
        );
        assert!(session.recevoir(&json!({"demande": "etat"})).is_none());
        assert_eq!(
            session.recevoir(&json!({"demande": "bonjour"})).unwrap()["code"],
            "negociation_terminee"
        );
    }
    #[test]
    fn historique_et_refus_persistant() {
        let mut ancien = Session::nouvelle(Offre::socle());
        assert!(ancien.recevoir(&json!({"demande": "etat"})).is_none());
        let mut incompatible = Session::nouvelle(Offre::socle());
        assert_eq!(
            incompatible
                .recevoir(&json!({"demande": "bonjour", "parametres": {
                    "protocole": 2, "protocole_min": 2
                }}))
                .unwrap()["code"],
            "socle_ancien"
        );
        assert_eq!(
            incompatible.recevoir(&json!({"demande": "etat"})).unwrap()["code"],
            "negociation_refusee"
        );
    }
}
