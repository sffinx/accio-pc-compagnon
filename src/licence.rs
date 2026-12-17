//! Décision prise par le service Windows ou l’hébergeur autonome, jamais par la vue.
//! Le secret aléatoire du profil ne sert pas à signer. Seul son condensat figure dans le bail.
use crate::config_moteur::{chiffrer_compte, dechiffrer_machine, ecrire_atomique};
use aws_lc_rs::{digest, signature};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Weak, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(test)]
mod tests;

const USAGE: &str = "accio-pc/licence/v1";
const JOUR: u64 = 86400;
const BAIL: u64 = 7 * JOUR;
const ECART: u64 = 300;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Etat {
    Libre,
    Initiale,
    Verification,
    Active,
    HorsLigne,
    Invalide,
    Utilisee,
    Transferee,
    Expiree,
    Revoquee,
    DejaActive,
    Connexion,
    Horloge,
    Signature,
    Profil,
    Configuration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Vue {
    pub etat: Etat,
    pub autorise: bool,
    pub fin: Option<u64>,
    pub limite_hors_ligne: Option<u64>,
    pub poste: Option<u64>,
    pub code: Option<i64>,
}

impl Vue {
    pub fn de(etat: Etat) -> Self {
        use Etat::*;
        let code = match etat {
            Invalide => Some(7101),
            Utilisee => Some(7102),
            Transferee => Some(7103),
            Expiree => Some(7104),
            Revoquee => Some(7105),
            DejaActive => Some(7106),
            Connexion => Some(7107),
            Horloge => Some(7108),
            Signature => Some(7109),
            Profil => Some(7110),
            Configuration => Some(7111),
            HorsLigne => Some(7112),
            _ => None,
        };
        Self {
            etat,
            autorise: matches!(etat, Libre | Active | HorsLigne),
            fin: None,
            limite_hors_ligne: None,
            poste: None,
            code,
        }
    }
}

struct Autorite {
    url: &'static str,
    publique: [u8; 32],
}

pub(crate) fn initiale() -> Vue {
    Vue::de(match autorite() {
        Ok(None) => Etat::Libre,
        Ok(Some(_)) => Etat::Verification,
        Err(e) => e,
    })
}

fn autorite() -> Result<Option<Autorite>, Etat> {
    // Ces deux valeurs appartiennent au binaire signé. Aucun réglage d’exécution
    // ne peut retirer le contrôle, ni remplacer la clé par celle d’un autre serveur.
    match (
        option_env!("ACCIO_LICENCE_URL"),
        option_env!("ACCIO_LICENCE_ED25519"),
    ) {
        (None, None) => Ok(None), // canal alpha existant
        (Some(url), Some(cle))
            if url.starts_with("https://")
                && url.ends_with("/accio/v1/licences")
                && !url.contains(['@', '?', '#', '\\'])
                && url.bytes().all(|c| c.is_ascii_graphic()) =>
        {
            let publique = STANDARD
                .decode(cle)
                .ok()
                .and_then(|b| b.try_into().ok())
                .ok_or(Etat::Configuration)?;
            Ok(Some(Autorite { url, publique }))
        }
        _ => Err(Etat::Configuration),
    }
}

fn hex(octets: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut texte = String::with_capacity(octets.len() * 2);
    for o in octets {
        let _ = write!(texte, "{o:02x}");
    }
    texte
}

fn alea<const N: usize>() -> Result<[u8; N], Etat> {
    let mut octets = [0; N];
    getrandom::fill(&mut octets).map_err(|_| Etat::Profil)?;
    Ok(octets)
}

fn maintenant() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Enveloppe {
    ticket: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    usage: String,
    pc: String,
    poste: Option<u64>,
    defi: String,
    etat: Etat,
    emis: u64,
    limite: u64,
    fin: Option<u64>,
}

impl Enveloppe {
    fn verifier(&self, autorite: &Autorite, pc: &str, defi: Option<&str>) -> Result<Ticket, Etat> {
        let sig = STANDARD
            .decode(&self.signature)
            .map_err(|_| Etat::Signature)?;
        signature::UnparsedPublicKey::new(&signature::ED25519, autorite.publique)
            .verify(self.ticket.as_bytes(), &sig)
            .map_err(|_| Etat::Signature)?;
        let t: Ticket = serde_json::from_str(&self.ticket).map_err(|_| Etat::Signature)?;
        if t.usage != USAGE || t.pc != pc || defi.is_some_and(|d| t.defi != d) {
            return Err(Etat::Signature);
        }
        use Etat::*;
        match t.etat {
            Active
                if t.poste.is_some_and(|p| p > 0)
                    && t.emis < t.limite
                    && t.limite <= t.emis.saturating_add(BAIL)
                    && t.fin.is_none_or(|f| f >= t.limite) =>
            {
                Ok(t)
            }
            Initiale | Invalide | Utilisee | Transferee | Expiree | Revoquee | DejaActive
                if t.limite == 0 && t.poste.is_none() =>
            {
                Ok(t)
            }
            _ => Err(Signature),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profil {
    secret: [u8; 32],
    reponse: Option<Enveloppe>,
    dernier: u64,
    demande: bool,
}

impl Profil {
    fn ouvrir(path: &Path) -> Result<Self, Etat> {
        match std::fs::read(path) {
            Ok(b) if b.len() <= 8192 => {
                let clair = dechiffrer_machine(&b, USAGE.as_bytes()).map_err(|_| Etat::Profil)?;
                serde_json::from_slice(&clair).map_err(|_| Etat::Profil)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let p = Self {
                    secret: alea()?,
                    reponse: None,
                    dernier: 0,
                    demande: false,
                };
                p.sauver(path)?;
                Ok(p)
            }
            _ => Err(Etat::Profil),
        }
    }

    fn sauver(&self, path: &Path) -> Result<(), Etat> {
        let clair = serde_json::to_vec(self).map_err(|_| Etat::Profil)?;
        let chiffre = chiffrer_compte(&clair, USAGE.as_bytes()).map_err(|_| Etat::Profil)?;
        ecrire_atomique(path, &chiffre).map_err(|_| Etat::Profil)
    }

    fn pc(&self) -> String {
        hex(digest::digest(&digest::SHA256, &self.secret).as_ref())
    }

    fn lire(&self, a: &Autorite) -> Result<Option<Ticket>, Etat> {
        self.reponse
            .as_ref()
            .map(|e| e.verifier(a, &self.pc(), None))
            .transpose()
    }

    fn consulter(&mut self, a: &Autorite, code: &str, path: &Path) -> Result<Ticket, Etat> {
        let defi = hex(&alea::<16>()?);
        let corps = serde_json::to_vec(&serde_json::json!({
            "usage":USAGE,"secret":hex(&self.secret),"defi":defi,"code":code
        }))
        .map_err(|_| Etat::Profil)?;
        // Si Windows s’arrête après la consommation d’une place, ce même secret
        // permet de reprendre la demande sans jamais conserver le code.
        if !self.demande {
            self.demande = true;
            self.sauver(path)?;
        }
        let sortie =
            crate::telemetrie::poster(a.url, &corps, "2048").map_err(|_| Etat::Connexion)?;
        let donnees = sortie.strip_suffix(b"\n200").ok_or(Etat::Connexion)?;
        let enveloppe: Enveloppe = serde_json::from_slice(donnees).map_err(|_| Etat::Signature)?;
        let t = enveloppe.verifier(a, &self.pc(), Some(&defi))?;
        self.demande = matches!(t.etat, Etat::Active | Etat::Expiree | Etat::DejaActive);
        self.dernier = t.emis;
        self.reponse = Some(enveloppe);
        self.sauver(path)?;
        if t.emis.abs_diff(maintenant()) > ECART {
            return Err(Etat::Horloge);
        }
        Ok(t)
    }
}

fn nettoyer(s: &str) -> Option<String> {
    if s.is_empty() {
        return Some(String::new());
    }
    let code: String = s
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == 26
        && code
            .bytes()
            .all(|c| c.is_ascii_uppercase() || (b'2'..=b'7').contains(&c)))
    .then_some(code)
}

fn statut(t: Option<&Ticket>, date: u64, dernier: u64, erreur: Option<Etat>) -> Vue {
    use Etat::*;
    if erreur == Some(Profil) {
        return Vue::de(Profil);
    }
    if date.saturating_add(ECART) < dernier || erreur == Some(Horloge) {
        return Vue::de(Horloge);
    }
    let Some(t) = t else {
        return Vue::de(erreur.unwrap_or(Initiale));
    };
    if t.etat != Active {
        return Vue::de(erreur.unwrap_or(t.etat));
    }
    if date.saturating_add(ECART) < t.emis {
        return Vue::de(Horloge);
    }
    if t.fin.is_some_and(|fin| date >= fin) {
        return Vue::de(Expiree);
    }
    if date >= t.limite {
        return Vue::de(erreur.unwrap_or(Connexion));
    }
    let mut v = Vue::de(if erreur.is_some() { HorsLigne } else { Active });
    v.fin = t.fin;
    v.poste = t.poste;
    if let Some(e) = erreur {
        // Si la licence elle-même expire avant la fin du délai, se reconnecter
        // ne suffit pas. L’interface indique alors la vraie date d’expiration.
        if t.fin != Some(t.limite) {
            v.limite_hors_ligne = Some(t.limite);
        }
        v.code = Vue::de(e).code
    }
    v
}

type Canal = mpsc::SyncSender<String>;

pub(crate) fn lancer(coeur: Weak<crate::coeur::Coeur>, racine: &Path) -> (Vue, Option<Canal>) {
    let a = match autorite() {
        Ok(None) => return (Vue::de(Etat::Libre), None),
        Err(e) => return (Vue::de(e), None),
        Ok(Some(a)) => a,
    };
    let path = racine.join("licence.dat");
    let (tx, rx) = mpsc::sync_channel(1);
    let fil = std::thread::Builder::new()
        .name("licence".into())
        .spawn(move || {
            let publier = |vue| {
                if let Some(c) = coeur.upgrade() {
                    c.publier_licence(vue)
                }
            };
            if let Err(e) = suivre(&a, &path, rx, &publier) {
                publier(Vue::de(e));
            }
        });
    if fil.is_err() {
        return (Vue::de(Etat::Profil), None);
    }
    (Vue::de(Etat::Verification), Some(tx))
}

fn suivre(
    a: &Autorite,
    path: &Path,
    rx: mpsc::Receiver<String>,
    publier: &impl Fn(Vue),
) -> Result<(), Etat> {
    let mut profil = Profil::ouvrir(path)?;
    let mut erreur = None;
    let mut ticket = profil.lire(a).unwrap_or_else(|e| {
        erreur = Some(e);
        None
    });
    let mut prochain = ticket.as_ref().map_or(0, |t| {
        if t.etat == Etat::Active {
            (t.emis + JOUR).min(t.limite)
        } else {
            0
        }
    });
    let mut tentative = 0usize;
    let mut origine = (maintenant(), Instant::now());
    let mut saisie = None;
    loop {
        // L’heure civile inclut les veilles. Le temps monotone interdit de prolonger
        // une autorisation en reculant l’horloge pendant le processus.
        let date = maintenant();
        let reference = profil
            .dernier
            .max(origine.0.saturating_add(origine.1.elapsed().as_secs()));
        let vue = statut(ticket.as_ref(), date, reference, erreur);
        if vue.autorise && date.saturating_sub(profil.dernier) >= 3600 {
            profil.dernier = date;
            profil.sauver(path)?;
        }
        if saisie.is_none() {
            publier(vue);
        }
        let force = vue.etat == Etat::Horloge && erreur.is_none();
        if let Some(code) = saisie
            .take()
            .or_else(|| (profil.demande && (date >= prochain || force)).then(String::new))
        {
            if !vue.autorise {
                publier(Vue::de(Etat::Verification))
            }
            match profil.consulter(a, &code, path) {
                Ok(t) => {
                    origine = (maintenant(), Instant::now());
                    prochain = if t.etat == Etat::Active {
                        (t.emis + JOUR).min(t.limite)
                    } else if t.etat == Etat::DejaActive {
                        t.emis
                    } else {
                        t.emis + JOUR
                    };
                    ticket = Some(t);
                    tentative = 0;
                    erreur = None;
                }
                Err(Etat::Profil) => return Err(Etat::Profil),
                Err(e) => {
                    // Un refus signé, même reçu avec une horloge fausse, annule l’ancien droit.
                    if e == Etat::Horloge {
                        ticket = profil.lire(a)?
                    }
                    erreur = Some(e);
                    let delais = [60, 300, 900, 3600];
                    prochain = maintenant() + delais[tentative];
                    tentative = (tentative + 1).min(delais.len() - 1);
                    if e == Etat::Horloge {
                        origine = (maintenant(), Instant::now())
                    }
                }
            }
            continue;
        }
        // Un seul travailleur, aucune requête par image ni par reconnexion.
        let mut attente = 60;
        if profil.demande {
            attente = attente.min(prochain.saturating_sub(date).max(1))
        }
        if let Some(t) = &ticket
            && vue.autorise
        {
            attente = attente.min(t.limite - date)
        }
        match rx.recv_timeout(Duration::from_secs(attente)) {
            Ok(texte) if !vue.autorise || texte.is_empty() => {
                if let Some(code) = nettoyer(&texte) {
                    saisie = Some(code);
                } else {
                    erreur = Some(Etat::Invalide)
                }
            }
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
