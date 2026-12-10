//! Contrôle natif du moteur, uniquement par HTTPS épinglé sur la boucle locale.
//! Le certificat et le jeton viennent du stockage protégé du compagnon, jamais du réseau.

use super::{CertificateDer, Deserialize, Moteur, json};
use accio_pc_securite::preuve::IdentitePq;

/// Réglages d'encodage communs à tous les lancements du moteur.
///
/// `PUNKTFUNK_VBV_FRAMES` : une image complète peut prendre la place de 4 images. Avec une
/// seule (réglage d'origine), l'image complète du début ou du retour dans l'appli tient dans
/// 52 Ko à 25 Mb/s et 60 i/s : elle arrive floue en 2442 × 1230.
pub const ENCODAGE: [(&str, &str); 4] = [
    ("PUNKTFUNK_VBV_FRAMES", "4"),
    // Carte NVIDIA à pleine fréquence pendant une session : au repos, chaque image prenait
    // 10 ms à encoder (2442 × 1230, RTX 3070), plus que les 8,3 ms d'une image à 120 i/s ;
    // images en retard, pointeur lourd ou saccadé (2026-12-10). Sans effet sur les autres cartes.
    ("PUNKTFUNK_NVENC_CLOCK_BOOST", "1"),
    // Préréglage NVENC P4 au lieu de P1 : texte et icônes plus nets à débit égal, pour 1,4 ms de
    // plus par image (2442 × 1230 à 120 i/s, RTX 3070 : 5,8 ms contre 4,4 sur une image de
    // bureau, 2026-12-10). Le moteur repasse en P1 pour la session dès qu'un quart de seconde
    // d'images sort en retard : une carte plus lente garde la cadence.
    ("PUNKTFUNK_NVENC_PRESET", "4"),
    // Écran virtuel au double du rythme de la session (valeur par défaut du moteur, fixée ici :
    // `ecran_virtuel` en déduit le rythme de la session pour régler l'écran du PC)
    (
        "PUNKTFUNK_VDISPLAY_HZ_MULT",
        crate::ecran_virtuel::MULTIPLE_ECRAN_VIRTUEL_TEXTE,
    ),
];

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
    pub credential: String,
    pub next_credential: Option<String>,
    pub grants: Option<u32>,
    pub expires_unix: Option<i64>,
    /// `p256`, `p384` ou `mldsa87` : algorithme de la clé qui prouve l'appareil. Absent des
    /// moteurs plus anciens.
    #[serde(default)]
    pub key_algorithm: Option<String>,
}

impl Appareil {
    /// L'appareil est passé à son identité ML-DSA-87 : `credential` la nomme.
    fn passe_a_mldsa87(&self) -> bool {
        self.key_algorithm.as_deref() == Some("mldsa87")
            && !self.credential.eq_ignore_ascii_case(&self.fingerprint)
    }

    /// Ce que le moteur retient de l'identité ML-DSA-87 de l'appareil.
    fn identite_pq(&self) -> IdentitePq {
        if self.passe_a_mldsa87()
            && let Some(e) = empreinte_hex(&self.credential)
        {
            return IdentitePq::Confirmee(e);
        }
        match self.next_credential.as_deref().and_then(empreinte_hex) {
            Some(e) => IdentitePq::EnAttente(e),
            None => IdentitePq::Aucune,
        }
    }
}

/// Demande chiffrée d’un appareil non encore associé. Le nom peut porter le secret du QR.
#[derive(Deserialize)]
struct DemandeNative {
    id: u32,
    name: String,
    fingerprint: String,
    source: String,
    relayed: bool,
    unfamiliar_origin: bool,
    origin: Option<String>,
}

/// État administratif local ; aucun identifiant de session fourni par le téléphone.
#[derive(Deserialize)]
pub struct Session {
    pub id: u64,
    pub phase: String,
    pub client_name: Option<String>,
    pub mode: String,
}

impl Natif {
    /// Lit l'identité et le jeton du dossier protégé fourni par le superviseur.
    /// À appeler après le lancement du moteur ; aucun certificat issu du réseau n'est accepté.
    #[cfg(windows)]
    pub fn charger(dossier: &std::path::Path, port: u16) -> Result<Self, String> {
        use std::io::Read;
        fn lire(chemin: &std::path::Path, limite: u64) -> Result<Vec<u8>, String> {
            let mut contenu = Vec::new();
            std::fs::File::open(chemin)
                .map_err(|e| format!("identité de contrôle indisponible : {e}"))?
                .take(limite + 1)
                .read_to_end(&mut contenu)
                .map_err(|e| format!("lecture de l’identité de contrôle : {e}"))?;
            if contenu.len() as u64 > limite {
                return Err("identité de contrôle trop volumineuse".into());
            }
            Ok(contenu)
        }
        let chiffre = lire(&dossier.join(crate::identite::FICHIER_NATIF), 128 * 1024)?;
        let identite = crate::identite::dechiffrer_natif(&chiffre)?;
        let jeton = lire(&dossier.join("mgmt-token"), 128)?;
        let jeton = std::str::from_utf8(&jeton).map_err(|_| "jeton de contrôle illisible")?;
        let jeton = jeton
            .trim()
            .strip_prefix("PUNKTFUNK_MGMT_TOKEN=")
            .ok_or("format du jeton de contrôle incompatible")?;
        Self::ouvrir(identite.certificat, port, jeton)
    }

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

    pub fn sessions(&self) -> Result<Vec<Session>, String> {
        #[derive(Deserialize)]
        struct Etat {
            sessions: Vec<Session>,
        }
        serde_json::from_value::<Etat>(self.controle.requete("GET", "/api/v1/status", None)?)
            .map(|etat| etat.sessions)
            .map_err(|e| format!("sessions du moteur invalides : {e}"))
    }

    /// N’arrête que la session désignée par l’état du moteur local.
    pub fn arreter_session(&self, id: u64) -> Result<(), String> {
        if id == 0 {
            return Err("session du moteur invalide".into());
        }
        self.controle
            .requete("DELETE", &format!("/api/v1/session/{id}"), None)
            .map(|_| ())
    }

    /// La commande Accio ferme le bureau du PC, comme la fermeture d'application historique.
    pub fn fermer_bureau(&self) -> Result<(), String> {
        self.controle
            .requete("DELETE", "/api/v1/session", None)
            .map(|_| ())
    }

    pub fn demander_image_complete(&self, id: u64) -> Result<(), String> {
        if id == 0 {
            return Err("session du moteur invalide".into());
        }
        self.controle
            .requete("POST", &format!("/api/v1/session/{id}/idr"), None)
            .map(|_| ())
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

    /// Approuve la demande de l'appareil qui vient de prouver l'association sur le canal : elle
    /// porte le nom tiré de la clé d'association et l'empreinte du certificat de cette preuve,
    /// sur le réseau local. Une autre demande au même nom (quelqu'un qui l'aurait vu passer)
    /// arrête tout. L'empreinte et le nom observés sont revérifiés dans le moteur lors de la
    /// mutation. `Ok(None)` : demande pas encore arrivée.
    pub fn approuver_demande(
        &self,
        nom_demande: &str,
        empreinte: &[u8; 32],
        nom: &str,
    ) -> Result<Option<String>, String> {
        if nom_demande.len() != 16
            || !nom_demande
                .bytes()
                .all(|c| b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".contains(&c))
        {
            return Err("nom de demande d’association invalide".into());
        }
        if nom.is_empty() || nom.len() > 128 || nom.chars().any(char::is_control) {
            return Err("nom d’appareil invalide".into());
        }
        let demandes: Vec<DemandeNative> = serde_json::from_value(self.controle.requete(
            "GET",
            "/api/v1/native/pending",
            None,
        )?)
        .map_err(|e| format!("demandes d’association invalides : {e}"))?;
        let Some(d) = choisir_demande(&demandes, nom_demande, &hex(empreinte))? else {
            return Ok(None);
        };
        let appareil: Appareil = serde_json::from_value(self.controle.requete(
            "POST",
            &format!("/api/v1/native/pending/{}/approve", d.id),
            Some(json!({"name":nom, "expected_fingerprint":d.fingerprint,
                "expected_name":nom_demande, "grants":511})),
        )?)
        .map_err(|e| format!("confirmation d’association invalide : {e}"))?;
        if !appareil.fingerprint.eq_ignore_ascii_case(&d.fingerprint)
            || !appareil.credential.eq_ignore_ascii_case(&d.fingerprint)
            || appareil.name != nom
            || appareil.grants != Some(511)
            || appareil.expires_unix.is_some()
            || appareil.next_credential.is_some()
        {
            return Err("confirmation d’association différente de la demande".into());
        }
        Ok(Some(appareil.fingerprint))
    }

    pub fn appareils(&self) -> Result<Vec<Appareil>, String> {
        serde_json::from_value(
            self.controle
                .requete("GET", "/api/v1/native/clients", None)?,
        )
        .map_err(|e| format!("liste des appareils du moteur invalide : {e}"))
    }

    /// Le canal Accio donne tous les contrôles : seuls les appareils pleinement autorisés
    /// y entrent. Relire le moteur à chaque vérification respecte révocation et rotation.
    pub fn appareil(&self, certificat: &[u8]) -> Result<Option<String>, String> {
        Ok(self.appareil_canal(certificat)?.map(|(nom, _)| nom))
    }

    /// Pour le canal Accio : l'appareil de ce certificat classique et ce que le moteur retient
    /// de son identité ML-DSA-87. Un appareil passé à ML-DSA-87 garde sa clé classique pour le
    /// canal, où elle ne suffit plus : le canal exige alors la preuve hybride.
    pub fn appareil_canal(
        &self,
        certificat: &[u8],
    ) -> Result<Option<(String, IdentitePq)>, String> {
        let appareils = self.appareils()?;
        let maintenant = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "horloge du PC invalide")?
            .as_secs();
        let maintenant = i64::try_from(maintenant).map_err(|_| "horloge du PC invalide")?;
        appareil_canal_dans(&appareils, certificat, maintenant)
    }

    /// Résout l'identifiant stable transmis par le moteur pour sa commande locale de session.
    /// Punktfunk a déjà authentifié le certificat vivant et l'a rattaché à cet appareil.
    /// Ce contrôle ne remplace jamais la preuve TLS sur un canal réseau.
    pub fn appareil_de_session(&self, identifiant: &str) -> Result<Option<String>, String> {
        let appareils = self.appareils()?;
        let maintenant = crate::ecran_session::maintenant();
        appareil_par_identifiant_session(&appareils, identifiant, maintenant)
    }

    /// Le moteur révoque le certificat et ferme ses sessions actives.
    pub fn retirer(&self, empreinte: &[u8; 32]) -> Result<(), String> {
        self.retirer_identifiant(&hex(empreinte))
    }

    /// Identifiant stable de la liste native, jamais un fragment de route fourni librement.
    pub fn retirer_identifiant(&self, identifiant: &str) -> Result<(), String> {
        if identifiant.len() != 64 || !identifiant.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("identifiant d’appareil natif invalide".into());
        }
        self.controle
            .requete(
                "DELETE",
                &format!("/api/v1/native/clients/{identifiant}"),
                None,
            )
            .map(|_| ())
    }
}

/// La demande au nom attendu, si elle vient de l'appareil prouvé (`empreinte`, hexadécimal)
/// et du réseau local. Toute autre demande au même nom est refusée : le nom a pu être observé.
fn choisir_demande<'a>(
    demandes: &'a [DemandeNative],
    nom_demande: &str,
    empreinte: &str,
) -> Result<Option<&'a DemandeNative>, String> {
    let mut correspondantes = demandes.iter().filter(|d| d.name == nom_demande);
    let Some(d) = correspondantes.next() else {
        return Ok(None);
    };
    if correspondantes.next().is_some() || !d.fingerprint.eq_ignore_ascii_case(empreinte) {
        return Err("demande d’association d’un autre appareil au même nom".into());
    }
    if d.fingerprint.len() != 64
        || !d.fingerprint.bytes().all(|c| c.is_ascii_hexdigit())
        || d.source != "lan"
        || d.relayed
        || d.unfamiliar_origin
        || d.origin.is_some()
    {
        return Err("demande d’association ambiguë ou non locale".into());
    }
    Ok(Some(d))
}

#[cfg(test)]
fn appareil_autorise(
    appareils: &[Appareil],
    certificat: &[u8],
    maintenant: i64,
) -> Result<Option<String>, String> {
    Ok(appareil_canal_dans(appareils, certificat, maintenant)?.map(|(nom, _)| nom))
}

fn appareil_canal_dans(
    appareils: &[Appareil],
    certificat: &[u8],
    maintenant: i64,
) -> Result<Option<(String, IdentitePq)>, String> {
    if certificat.is_empty() {
        return Ok(None);
    }
    let empreinte = accio_pc_securite::preuve::empreinte(certificat);
    Ok(chercher(appareils, &hex(&empreinte), maintenant)?
        .map(|a| (a.name.clone(), a.identite_pq())))
}

fn appareil_par_identifiant_session(
    appareils: &[Appareil],
    identifiant: &str,
    maintenant: i64,
) -> Result<Option<String>, String> {
    if empreinte_hex(identifiant).is_none() {
        return Err("identifiant de session invalide".into());
    }
    let mut correspondances = appareils
        .iter()
        .filter(|appareil| appareil.fingerprint.eq_ignore_ascii_case(identifiant));
    let Some(appareil) = correspondances.next() else {
        return Ok(None);
    };
    if correspondances.next().is_some() {
        return Err("identifiant de session attribué à plusieurs appareils".into());
    }
    Ok((appareil.grants.unwrap_or(0x1ff) == 0x1ff
        && appareil.expires_unix.is_none_or(|fin| maintenant < fin))
    .then(|| appareil.name.clone()))
}

/// L'appareil pleinement autorisé que prouve `empreinte` : sa clé vivante ou sa clé retenue.
/// Pour le canal, aussi la clé classique d'un appareil passé à ML-DSA-87 : le canal
/// exige alors la preuve hybride ([`Appareil::identite_pq`]).
fn chercher<'a>(
    appareils: &'a [Appareil],
    empreinte: &str,
    maintenant: i64,
) -> Result<Option<&'a Appareil>, String> {
    if empreinte_hex(empreinte).is_none() {
        return Err("empreinte de session invalide".into());
    }
    let mut trouve = None;
    for appareil in appareils {
        // Ces empreintes sont publiques ; la preuve de possession reste la signature TLS.
        for valeur in std::iter::once(&appareil.credential).chain(appareil.next_credential.iter()) {
            if empreinte_hex(valeur).is_none() {
                return Err("empreinte d’un appareil natif invalide".into());
            }
        }
        let classique =
            appareil.passe_a_mldsa87() && appareil.fingerprint.eq_ignore_ascii_case(empreinte);
        let correspond = classique
            || appareil.credential.eq_ignore_ascii_case(empreinte)
            || appareil
                .next_credential
                .as_ref()
                .is_some_and(|p| p.eq_ignore_ascii_case(empreinte));
        if !correspond {
            continue;
        }
        if trouve.is_some() {
            return Err("identité native attribuée à plusieurs appareils".into());
        }
        if appareil.grants.unwrap_or(0x1ff) != 0x1ff
            || appareil.expires_unix.is_some_and(|fin| maintenant >= fin)
        {
            return Ok(None);
        }
        trouve = Some(appareil);
    }
    Ok(trouve)
}

/// 64 chiffres hexadécimaux en 32 octets
fn empreinte_hex(texte: &str) -> Option<[u8; 32]> {
    if texte.len() != 64 || !texte.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut e = [0u8; 32];
    for (i, o) in e.iter_mut().enumerate() {
        *o = u8::from_str_radix(texte.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(e)
}

fn hex(octets: &[u8; 32]) -> String {
    octets.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
