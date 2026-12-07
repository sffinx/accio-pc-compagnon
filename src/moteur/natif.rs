//! Contrôle natif du moteur, uniquement par HTTPS épinglé sur la boucle locale.
//! Le certificat et le jeton viennent du stockage protégé du compagnon, jamais du réseau.

use super::{CertificateDer, Deserialize, Moteur, json};

pub struct Natif {
    controle: Moteur,
}

/// Ne pas journaliser cette structure : le code est un secret d’association temporaire.
#[derive(Deserialize)]
pub struct Appairage {
    pub enabled: bool,
    pub armed: bool,
    pub pin: Option<String>,
    pub expires_in_secs: Option<u64>,
    pub paired_clients: u32,
}

#[derive(Deserialize)]
pub struct Appareil {
    pub name: String,
    pub fingerprint: String,
    pub grants: Option<u32>,
    pub expires_unix: Option<i64>,
}

impl Natif {
    /// Le port est celui de l’administration, sans décalage implicite.
    pub fn ouvrir(
        certificat: CertificateDer<'static>,
        port: u16,
        jeton: &str,
    ) -> Result<Self, String> {
        if port == 0
            || certificat.is_empty()
            || jeton.len() != 64
            || !jeton.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("identité de contrôle du moteur invalide".into());
        }
        Ok(Self {
            controle: Moteur::avec_certificat(certificat, port, format!("Bearer {jeton}"))?,
        })
    }

    pub fn empreinte(&self) -> &[u8; 32] {
        self.controle.empreinte()
    }

    pub fn appairage(&self) -> Result<Appairage, String> {
        serde_json::from_value(self.controle.requete("GET", "/api/v1/native/pair", None)?)
            .map_err(|e| format!("état d’association du moteur invalide : {e}"))
    }

    /// Seule l’identité validée par le canal Accio peut consommer ces cinq minutes.
    pub fn ouvrir_appairage(&self, empreinte: &[u8; 32]) -> Result<Appairage, String> {
        let reponse = self.controle.requete(
            "POST",
            "/api/v1/native/pair/arm",
            Some(json!({"fingerprint": hex(empreinte), "ttl_secs": 300})),
        )?;
        serde_json::from_value(reponse)
            .map_err(|e| format!("fenêtre d’association du moteur invalide : {e}"))
    }

    pub fn fermer_appairage(&self) -> Result<(), String> {
        self.controle
            .requete("DELETE", "/api/v1/native/pair", None)
            .map(|_| ())
    }

    pub fn appareils(&self) -> Result<Vec<Appareil>, String> {
        serde_json::from_value(
            self.controle
                .requete("GET", "/api/v1/native/clients", None)?,
        )
        .map_err(|e| format!("liste des appareils du moteur invalide : {e}"))
    }

    /// Le moteur révoque le certificat et ferme ses sessions actives.
    pub fn retirer(&self, empreinte: &[u8; 32]) -> Result<(), String> {
        self.controle
            .requete(
                "DELETE",
                &format!("/api/v1/native/clients/{}", hex(empreinte)),
                None,
            )
            .map(|_| ())
    }
}

fn hex(octets: &[u8; 32]) -> String {
    octets.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
