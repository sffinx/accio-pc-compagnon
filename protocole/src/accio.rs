//! Messages ACCIO1, après authentification TLS mutuelle.
use crate::{Accord, Offre, Refus, ecran::Mode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub enum Commande {
    #[serde(rename = "ping")]
    Ping {
        #[serde(default)]
        id: Value,
    },
    #[serde(rename = "ecran.choix")]
    Choix {
        #[serde(default)]
        id: Value,
        mode: Mode,
        version: u64,
        #[serde(default)]
        taille: Option<[u32; 2]>,
    },
    #[serde(other)]
    Inconnue,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvenementSession {
    Veille,
    Verrouillage,
    Deverrouillage,
    Arret,
}

pub fn bonjour(
    offre: &Offre,
    message: &Value,
    version_pc: &str,
    appareil: &str,
) -> Result<(Value, Accord), Value> {
    if message.get("type").and_then(Value::as_str) != Some("bonjour") {
        return Err(json!({"type": "erreur", "erreur": "bonjour_attendu"}));
    }
    let autre = Offre::lire(message).map_err(|_| erreur(&Value::Null, "illisible"))?;
    let accord = offre.negocier(&autre).map_err(|e| match e {
        Refus::Illisible => erreur(&Value::Null, "illisible"),
        Refus::AppliAncienne => json!({"type": "mise_a_jour", "qui": "appli"}),
        Refus::SocleAncien => json!({"type": "mise_a_jour", "qui": "pc"}),
    })?;
    let mut reponse = json!({"type": "bonjour", "protocole": accord.protocole,
        "pc": version_pc, "appareil": appareil});
    // L'ancien client reçoit exactement son enveloppe historique.
    if autre.capacites.is_some() || message.get("protocole_min").is_some() {
        reponse["protocole_min"] = json!(offre.protocole_min);
        reponse["capacites"] = json!(accord.capacites);
    }
    Ok((reponse, accord))
}

pub fn erreur(id: &Value, code: &str) -> Value {
    json!({"type": "erreur", "id": id, "erreur": code})
}

pub fn pong(id: &Value) -> Value {
    json!({"type": "pong", "id": id})
}

pub fn evenement(evenement: &str) -> Value {
    json!({"type": "pc.evenement", "evenement": evenement})
}

/// Ajoute l'enveloppe après les données : elles ne peuvent pas remplacer le type ou la version.
pub fn avec_version(type_: &str, version: u64, donnees: &Value) -> Value {
    let mut message = donnees.as_object().cloned().unwrap_or_default();
    message.insert("type".into(), json!(type_));
    message.insert("version".into(), json!(version));
    Value::Object(message)
}
