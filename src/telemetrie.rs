//! Rapports techniques du compte interactif. Les journaux libres et les rapports
//! détaillés du PC associé ne sont jamais des entrées du transport Internet.
use crate::config_moteur::{chiffrer_compte, dechiffrer_machine};
use crate::materiel::{self, Fabricant};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const DUREE: u64 = 72 * 3600;
const MAX: usize = 24;
const LIMITE: usize = 1_500_000;
const SEL: &[u8] = b"AccioPC/rapport/v1";
mod destination;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domaine {
    Installation,
    MiseAJour,
    Reparation,
    Desinstallation,
    Compagnon,
    Demarrage,
    Association,
    Reseau,
    Session,
    Pilote,
    Service,
    Plantage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Etat {
    Demarrage,
    Pret,
    Session,
    Pause,
    EnCours,
    Echec,
    Termine,
    Refus,
    HorsLigne,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evenement {
    pub domaine: Domaine,
    pub etat: Etat,
    pub code: Option<i64>,
    pub instant: u64,
}

fn maintenant() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Evenement {
    pub fn nouveau(domaine: Domaine, etat: Etat, code: Option<i64>) -> Self {
        Self {
            domaine,
            etat,
            code,
            instant: maintenant(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contexte {
    pub version: Option<[u32; 3]>,
    pub service: bool,
    pub session: bool,
    pub distant: bool,
    pub mise_a_jour_obligatoire: bool,
    pub mise_a_jour_auto: bool,
    pub qualite: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mobile: Option<[Option<u32>; 12]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encodage: Option<[u32; 2]>,
    pub evenements: Vec<Evenement>,
}

impl Contexte {
    pub fn noter(&mut self, evenement: Evenement) -> bool {
        if self.evenements.last().is_some_and(|e| {
            (e.domaine, e.etat, e.code) == (evenement.domaine, evenement.etat, evenement.code)
        }) {
            return false;
        }
        if self.evenements.len() >= 32 {
            self.evenements.remove(0);
        }
        self.evenements.push(evenement);
        true
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rapport {
    schema: u8,
    id: String,
    plateforme: String,
    cree: u64,
    automatique: bool,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    destinataire: String,
    contexte: Contexte,
    systeme: Option<[u32; 3]>,
    gpu: Option<u8>,
    ecran: Option<[u32; 4]>,
    capture: Option<String>,
}

impl Rapport {
    fn creer(
        contexte: Contexte,
        capture: Option<&[u8]>,
        automatique: bool,
    ) -> Result<Self, String> {
        if automatique && capture.is_some() {
            return Err("Les captures automatiques sont interdites.".into());
        }
        if capture.is_some_and(|c| !c.starts_with(b"\x89PNG\r\n\x1a\n") || c.len() > 1_000_000) {
            return Err(
                "La capture est invalide ou trop volumineuse. Retire-la pour continuer.".into(),
            );
        }
        let mut alea = [0; 16];
        getrandom::fill(&mut alea).map_err(|e| e.to_string())?;
        let id = format!("{:032x}", u128::from_be_bytes(alea));
        let machine = materiel::detecter().ok();
        let systeme = machine
            .as_ref()
            .map(|m| m.windows)
            .or_else(|| materiel::version_windows().ok())
            .map(|w| [w.majeure, w.mineure, w.build]);
        let gpu = machine
            .as_ref()
            .and_then(|m| m.carte_encodeur())
            .map(|c| match c.fabricant {
                Fabricant::Nvidia => 1,
                Fabricant::Amd => 2,
                Fabricant::Intel => 3,
                Fabricant::Autre => 0,
            });
        let ecran = machine
            .as_ref()
            .and_then(|m| m.ecrans.iter().find(|e| e.principal))
            .map(|e| [e.largeur, e.hauteur, e.frequence_hz, e.echelle_pourcent]);
        Ok(Self {
            schema: 1,
            id,
            cree: maintenant(),
            plateforme: "windows".into(),
            automatique,
            destinataire: String::new(),
            contexte,
            systeme,
            gpu,
            ecran,
            capture: capture.map(|c| STANDARD.encode(c)),
        })
    }
}

fn transmettre(url: &str, corps: &[u8], id: &str) -> Result<bool, String> {
    Ok(poster(url, corps, 128, &[b"200", b"201"])? == id.as_bytes())
}

/// Corps sur l’entrée standard, aucun secret dans la ligne de commande.
/// Même lecture bornée des en-têtes que pour le téléchargement des mises à jour.
pub(crate) fn poster(
    url: &str,
    corps: &[u8],
    limite: u64,
    acceptes: &[&[u8; 3]],
) -> Result<Vec<u8>, String> {
    let racine = crate::installation_windows::dossiers::windows()?;
    let systeme = racine.join("System32");
    let mut commande = Command::new(systeme.join("curl.exe"));
    commande
        .current_dir(&systeme)
        .env_clear()
        .env("SystemRoot", racine)
        .args([
            "--disable",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--fail",
            "--connect-timeout",
            "5",
            "--max-time",
            "15",
            "--max-filesize",
            &limite.to_string(),
            "--header",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            "--include",
            "--suppress-connect-headers",
            "--url",
            url,
        ]);
    #[cfg(test)]
    if url.starts_with("https://127.0.0.1:")
        && let Some(ca) = std::env::var_os("ACCIO_TEST_CA")
    {
        commande.arg("--cacert").arg(ca);
    }
    let mut enfant = commande
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| e.to_string())?;
    let ecrit = enfant
        .stdin
        .take()
        .ok_or("Canal d’envoi indisponible.")?
        .write_all(corps);
    let mut reponse = Vec::new();
    let lecture = enfant
        .stdout
        .take()
        .ok_or_else(|| "Canal de réponse indisponible.".to_string())
        .and_then(|flux| {
            crate::mises_a_jour::telechargement::lire_reponse_https(
                flux,
                limite,
                &mut reponse,
                acceptes,
            )
        });
    if lecture.is_err() && enfant.try_wait().is_ok_and(|s| s.is_none()) {
        let _ = enfant.kill();
    }
    let statut = enfant.wait().map_err(|e| e.to_string())?;
    lecture?;
    if ecrit.is_err() || !statut.success() {
        return Err("Envoi HTTPS interrompu.".into());
    }
    Ok(reponse)
}

#[derive(Clone)]
pub struct File(PathBuf);
fn erreur(e: std::io::Error) -> String {
    e.to_string()
}
impl File {
    pub fn compte() -> Result<Self, String> {
        let base = std::env::var_os("LOCALAPPDATA").ok_or("Profil Windows indisponible.")?;
        Ok(Self(
            PathBuf::from(base)
                .join("Accio PC")
                .join("Rapports en attente"),
        ))
    }
    pub fn hote(&self) -> Option<String> {
        destination::actuelle(&self.0)?.hote().map(str::to_owned)
    }
    fn accord(&self) -> Option<Vec<u8>> {
        let v = fs::read(self.0.join("accord-v1")).ok()?;
        (v.get(16..)? == self.hote()?.as_bytes()).then(|| v[..16].to_vec())
    }
    pub fn en_attente(&self) -> bool {
        self.chemins().is_ok_and(|v| !v.is_empty())
    }
    pub fn autorise(&self) -> bool {
        self.accord().is_some()
    }
    pub fn marquer_plantage(&self) -> Result<(), String> {
        if let Some(accord) = self.accord() {
            let chiffre = chiffrer_compte(&maintenant().to_be_bytes(), &accord)?;
            fs::write(self.0.join("plantage.dpapi"), chiffre).map_err(erreur)?;
        }
        Ok(())
    }
    fn reprendre_plantage(&self, hote: &str) -> Result<(), String> {
        let chemin = self.0.join("plantage.dpapi");
        if !chemin.try_exists().map_err(erreur)? {
            return Ok(());
        }
        if let Some(accord) = self.accord()
            && let Ok(bloc) = fs::read(&chemin)
            && let Ok(octets) = dechiffrer_machine(&bloc, &accord)
            && let Ok(tableau) = <[u8; 8]>::try_from(octets)
        {
            let instant = u64::from_be_bytes(tableau);
            if maintenant().saturating_sub(instant) < DUREE {
                let mut c = Contexte::default();
                c.noter(Evenement {
                    domaine: Domaine::Plantage,
                    etat: Etat::Echec,
                    code: None,
                    instant,
                });
                self.deposer(c, None, true, hote)?;
            }
        }
        supprimer(&chemin)
    }
    pub fn consentir(&self, destinataire: Option<&str>) -> Result<(), String> {
        let fichier = self.0.join("accord-v1");
        if let Some(hote) = destinataire {
            if self.hote().as_deref() != Some(hote) {
                return Err("La destination a changé. Vérifie le destinataire.".into());
            }
            if self.autorise() {
                return Ok(());
            }
            fs::create_dir_all(&self.0).map_err(erreur)?;
            let mut jeton = [0; 16];
            getrandom::fill(&mut jeton).map_err(|e| e.to_string())?;
            fs::write(fichier, [jeton.as_slice(), hote.as_bytes()].concat()).map_err(erreur)?;
        } else {
            supprimer(&fichier)?;
            supprimer(&self.0.join("plantage.dpapi"))?;
            for p in self.chemins()? {
                if p.extension().is_some_and(|e| e == "auto") {
                    supprimer(&p)?;
                }
            }
        }
        Ok(())
    }
    fn chemins(&self) -> Result<Vec<PathBuf>, String> {
        let mut chemins = Vec::new();
        if !self.0.try_exists().map_err(erreur)? {
            return Ok(chemins);
        }
        for entree in fs::read_dir(&self.0).map_err(erreur)? {
            let entree = entree.map_err(erreur)?;
            let p = entree.path();
            if entree.file_type().map_err(erreur)?.is_file()
                && matches!(
                    p.extension().and_then(|s| s.to_str()),
                    Some("auto" | "manuel")
                )
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                chemins.push(p);
            }
        }
        Ok(chemins)
    }
    pub fn deposer(
        &self,
        contexte: Contexte,
        capture: Option<&[u8]>,
        automatique: bool,
        hote_accepte: &str,
    ) -> Result<String, String> {
        let accord = if automatique {
            Some(self.accord().ok_or("Envoi automatique désactivé.")?)
        } else {
            None
        };
        let mut rapport = Rapport::creer(contexte, capture, automatique)?;
        if self.hote().as_deref() != Some(hote_accepte) {
            return Err("La destination a changé. Vérifie le destinataire.".into());
        }
        rapport.destinataire = hote_accepte.to_owned();
        self.enregistrer(rapport, accord)
    }
    fn enregistrer(&self, r: Rapport, accord: Option<Vec<u8>>) -> Result<String, String> {
        fs::create_dir_all(&self.0).map_err(erreur)?;
        let chemins = self.chemins()?;
        if chemins.len() >= MAX || (r.automatique && chemins.len() >= MAX - 4) {
            return Err("La file de rapports est pleine.".into());
        }
        let donnees = serde_json::to_vec(&r).map_err(|e| e.to_string())?;
        if donnees.len() > LIMITE {
            return Err("Le rapport est trop volumineux.".into());
        }
        let chiffre = chiffrer_compte(&donnees, accord.as_deref().unwrap_or(SEL))?;
        let cible =
            self.0
                .join(&r.id)
                .with_extension(if r.automatique { "auto" } else { "manuel" });
        let temp = cible.with_extension("tmp");
        let mut f = fs::File::create_new(&temp).map_err(erreur)?;
        let resultat = f.write_all(&chiffre).and_then(|()| f.sync_all());
        drop(f);
        if let Err(e) = resultat.and_then(|()| fs::rename(&temp, &cible)) {
            supprimer(&temp)?;
            return Err(e.to_string());
        }
        if r.automatique && (accord.is_none() || accord != self.accord()) {
            supprimer(&cible)?;
            return Err("L’envoi automatique a été désactivé.".into());
        }
        Ok(r.id)
    }
    pub fn reprendre(&self) -> Result<Vec<String>, String> {
        let destination = destination::rafraichir(&self.0);
        let d = destination.as_ref().ok();
        if d.is_some() && self.0.join("accord-v1").exists() && !self.autorise() {
            self.consentir(None)?;
        }
        if let Some(h) = d.and_then(|d| d.hote()) {
            self.reprendre_plantage(h)?;
        }
        self.traiter(d.and_then(|d| d.hote()), |corps, id| {
            match d.and_then(|d| d.url.as_deref()) {
                Some(url) => transmettre(url, corps, id),
                None => Ok(false),
            }
        })
    }
    pub fn exporter(&self, contexte: Contexte, capture: Option<&[u8]>) -> Result<PathBuf, String> {
        let rapport = Rapport::creer(contexte, capture, false)?;
        let dossier = self.0.with_file_name("Diagnostics");
        fs::create_dir_all(&dossier).map_err(erreur)?;
        let p = dossier.join(format!("diagnostic-{}.json", rapport.id));
        let f = fs::File::create_new(&p).map_err(erreur)?;
        serde_json::to_writer_pretty(&f, &rapport).map_err(|e| e.to_string())?;
        f.sync_all().map_err(erreur)?;
        Ok(p)
    }
    fn traiter(
        &self,
        destinataire: Option<&str>,
        mut envoi: impl FnMut(&[u8], &str) -> Result<bool, String>,
    ) -> Result<Vec<String>, String> {
        let mut recus = Vec::new();
        let mut en_ligne = true;
        for chemin in self.chemins()? {
            let auto = chemin.extension().is_some_and(|e| e == "auto");
            let accord = if auto { self.accord() } else { None };
            if auto && accord.is_none() {
                supprimer(&chemin)?;
                continue;
            }
            let chiffre = fs::read(&chemin).map_err(erreur)?;
            let rapport = dechiffrer_machine(&chiffre, accord.as_deref().unwrap_or(SEL))
                .ok()
                .and_then(|c| serde_json::from_slice::<Rapport>(&c).ok());
            let Some(r) = rapport.filter(|r| {
                r.schema == 1
                    && r.plateforme == "windows"
                    && r.automatique == auto
                    && (!auto || r.capture.is_none())
                    && chemin.file_stem() == Some(r.id.as_ref())
                    && maintenant().saturating_sub(r.cree) < DUREE
            }) else {
                supprimer(&chemin)?;
                continue;
            };
            if !en_ligne
                || destinataire != Some(r.destinataire.as_str())
                || r.destinataire.is_empty()
            {
                continue;
            }
            let mut r = r;
            r.destinataire.clear();
            let corps = serde_json::to_vec(&r).map_err(|e| e.to_string())?;
            if auto && self.accord() != accord {
                supprimer(&chemin)?;
                continue;
            }
            if envoi(&corps, &r.id)? {
                supprimer(&chemin)?;
                recus.push(r.id);
            } else {
                en_ligne = false;
            }
        }
        Ok(recus)
    }
}
fn supprimer(p: &Path) -> Result<(), String> {
    match fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jamais_de_redirection_ni_de_faux_acquittement() {
        use crate::mises_a_jour::telechargement::lire_reponse_https;
        let recu = |flux: &[u8]| {
            let mut corps = Vec::new();
            lire_reponse_https(flux, 128, &mut corps, &[b"200", b"201"]).is_ok()
                && corps == b"rapport"
        };
        assert!(!recu(b"HTTP/2 201\r\n\r\nautre"));
        assert!(!recu(b"HTTP/1.1 301 Moved\r\n\r\nrapport"));
        assert!(recu(
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 201\r\n\r\nrapport"
        ));
        assert!(recu(b"HTTP/2 200\r\n\r\nrapport"));
        assert!(!recu(b"HTTP/2 200\r\n\r\nrapport\n201"));
        assert!(
            lire_reponse_https(
                &b"HTTP/2 201\r\n\r\n{}"[..],
                2048,
                &mut Vec::new(),
                &[b"200"],
            )
            .is_err()
        );
    }
    #[test]
    fn hors_ligne_reprise_expiration_et_retrait() -> Result<(), String> {
        let file = File(
            std::env::temp_dir().join(format!("accio-diag-{:016x}", getrandom::u64().unwrap())),
        );
        assert!(!file.autorise());
        assert!(
            file.deposer(Contexte::default(), None, true, "premier.invalid")
                .is_err()
        );
        assert!(file.consentir(Some("premier.invalid")).is_err());
        assert!(
            file.deposer(Contexte::default(), Some(b"image"), true, "premier.invalid")
                .is_err()
        );
        let mut c = Contexte::default();
        for n in 0..50 {
            c.noter(Evenement::nouveau(Domaine::Service, Etat::Echec, Some(n)));
        }
        assert_eq!(c.evenements.len(), 32);
        // Le refus d’un accord sans destinataire n’a aucun effet sur le disque.
        assert!(!file.0.exists());
        fs::create_dir(&file.0).map_err(erreur)?;
        fs::write(
            file.0.join("00000000000000000000000000000000.auto"),
            b"refus",
        )
        .map_err(erreur)?;
        let mut r = Rapport::creer(c.clone(), None, false)?;
        r.destinataire = "premier.invalid".into();
        let id = file.enregistrer(r, None)?;
        assert!(
            file.traiter(Some("premier.invalid"), |_, _| Ok(false))?
                .is_empty()
        );
        for cible in [None, Some("autre.invalid")] {
            assert!(
                file.traiter(cible, |_, _| panic!("Mauvais destinataire"))?
                    .is_empty()
            );
        }
        assert_eq!(file.chemins()?.len(), 1);
        file.consentir(None)?;
        assert_eq!(file.chemins()?.len(), 1);
        let chiffre = fs::read(&file.chemins()?[0]).map_err(erreur)?;
        assert!(!String::from_utf8_lossy(&chiffre).contains("evenements"));
        let mut ancien = Rapport::creer(c, None, false)?;
        ancien.cree -= DUREE;
        file.enregistrer(ancien, None)?;

        let recus = file.traiter(Some("premier.invalid"), |corps, recu| {
            let r: Rapport = serde_json::from_slice(corps).unwrap();
            assert_eq!(r.id, recu);
            assert!(!r.automatique);
            assert_eq!(r.id, id);
            Ok(true)
        })?;
        assert_eq!(recus, [id]);
        assert!(file.chemins()?.is_empty());
        file.consentir(None)?;
        fs::remove_dir(file.0).map_err(erreur)
    }
}
