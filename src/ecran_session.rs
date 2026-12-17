//! L'écran du PC pendant une session (conception, section 3.4) : modes, choix de chaque appareil,
//! ce que l'écran sait faire, session en cours.
//!
//! - Le choix appartient à l'appareil (réglage « Écran du PC » de l'appli) ; le PC dit ce qu'il
//!   sait faire. Le dernier choix de chaque appareil est gardé ici, sous le nom que le moteur lui
//!   donne (celui de l'appairage, `ACCIO_CLIENT_NAME` à chaque session). Sans choix : Éteint.
//! - Ce que l'écran sait faire se relève dans la session de la console (`accio-pc ecran-etat`) :
//!   le service, en session 0, ne voit aucun écran (essai du 2026-12-03 : `QueryDisplayConfig`
//!   refusé, aucun périphérique d'affichage, DXGI sans sortie).
//! - La session en cours est écrite par `session-ecran debut|fin`, qui préviennent le service par
//!   un événement réservé au système et aux administrateurs.
//!
//! Tous ces fichiers sont dans le dossier des réglages de l'écran (`ProgramData\Accio PC\
//! EcranVirtuel`), réservé au système et aux administrateurs. Écriture atomique (fichier
//! temporaire puis renommage).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use accio_pc_protocole::ecran::{Mode, Possibilite};

/// Ce que l'écran du PC sait faire, relevé dans la session de la console
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EtatEcran {
    /// Le pilote d'écran virtuel est installé
    pub pilote: bool,
    /// Écrans du PC branchés (hors écrans virtuels, d'Accio PC ou d'autres logiciels)
    pub ecrans_pc: u32,
    /// Définition de l'écran du PC (principal) : 0 si inconnue
    pub largeur: u32,
    pub hauteur: u32,
    /// Relevé (secondes Unix)
    pub releve: i64,
    /// Carte qui encode et rend l'écran virtuel (`Materiel::carte_encodeur`) : le pilote et le
    /// moteur (`adapter_name`) doivent prendre la même
    pub carte: Option<String>,
    /// Matériel et disposition, pour le diagnostic (rien de personnel)
    pub materiel: Vec<String>,
    /// Pourquoi le relevé est incomplet, s'il l'est
    pub erreur: Option<String>,
}

impl EtatEcran {
    pub fn possibilite(&self, mode: Mode) -> Possibilite {
        match mode {
            Mode::Eteint if self.pilote => Possibilite::Possible,
            Mode::Eteint => Possibilite::Impossible,
            _ if self.ecrans_pc == 0 => Possibilite::AucunEcran,
            Mode::Cote | Mode::Meme if self.pilote => Possibilite::Possible,
            Mode::Cote | Mode::Meme => Possibilite::Impossible,
            Mode::Telquel => Possibilite::Possible,
        }
    }

    pub fn modes(&self) -> BTreeMap<Mode, Possibilite> {
        Mode::TOUS
            .into_iter()
            .map(|m| (m, self.possibilite(m)))
            .collect()
    }

    /// « 2560 × 1440 », si connue
    pub fn definition(&self) -> Option<String> {
        (self.largeur > 0 && self.hauteur > 0)
            .then(|| format!("{} × {}", self.largeur, self.hauteur))
    }

    /// Mode appliqué pour un choix : le choix s'il est possible, sinon Éteint (ou Tel quel sans
    /// pilote), avec la raison
    pub fn appliquer(&self, choix: Mode) -> (Mode, Option<String>) {
        if self.possibilite(choix) == Possibilite::Possible {
            return (choix, None);
        }
        let raison = match self.possibilite(choix) {
            Possibilite::AucunEcran => "aucun écran branché au PC",
            _ => "écran virtuel non installé",
        }
        .to_owned();
        let repli = if self.pilote {
            Mode::Eteint
        } else {
            Mode::Telquel
        };
        (repli, Some(raison))
    }
}

/// Session en cours, écrite par `session-ecran`
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub active: bool,
    /// Une session inactive peut encore nécessiter la remise en état des écrans.
    pub ecran_restaure: bool,
    /// Nom de l'appareil dans le moteur
    pub appareil: Option<String>,
    /// « 2796 × 1290 à 120 Hz »
    pub definition: Option<String>,
    pub mode: Option<Mode>,
    /// Dernière connexion de chaque appareil (secondes Unix)
    pub connexions: BTreeMap<String, i64>,
}

impl Session {
    pub fn cloturer(&mut self, ecran_restaure: bool) {
        self.active = false;
        self.ecran_restaure = ecran_restaure;
        self.appareil = None;
        self.definition = None;
        self.mode = None;
    }

    pub fn restauration_confirmee(&self) -> bool {
        !self.active && self.ecran_restaure
    }

    /// Le pilote annonce un seul mode à son activation. Une sortie gardée pour la
    /// reconnexion ne peut pas servir un autre mode sans repasser par la fin normale.
    pub fn doit_recreer_sortie(&self, definition: &str) -> bool {
        self.active
            && matches!(self.mode, Some(Mode::Eteint | Mode::Cote | Mode::Meme))
            && self.definition.as_deref() != Some(definition)
    }
}

const FICHIER_CHOIX: &str = "choix-ecran.json";
const FICHIER_ETAT: &str = "etat-ecran.json";
const FICHIER_SESSION: &str = "session.json";
/// Événement « la session a changé », réservé au système et aux administrateurs
pub const SIGNAL_SESSION: &str = "Global\\AccioPC.Session";

/// Dossier des réglages de l'écran : `ProgramData\Accio PC\EcranVirtuel`
pub fn dossier() -> Result<PathBuf, String> {
    std::env::var_os("ProgramData")
        .map(|d| Path::new(&d).join("Accio PC").join("EcranVirtuel"))
        .ok_or_else(|| "ProgramData absent".into())
}

pub fn maintenant() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn lire<T: for<'de> Deserialize<'de> + Default>(chemin: &Path) -> T {
    std::fs::read_to_string(chemin)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Écriture atomique : fichier temporaire puis renommage
pub fn ecrire_json<T: Serialize>(chemin: &Path, valeur: &T) -> Result<(), String> {
    let texte = serde_json::to_string_pretty(valeur).map_err(|e| e.to_string())?;
    let temporaire = chemin.with_extension("json.tmp");
    std::fs::write(&temporaire, texte).map_err(|e| format!("{} : {e}", temporaire.display()))?;
    std::fs::rename(&temporaire, chemin).map_err(|e| format!("{} : {e}", chemin.display()))
}

// --- Choix de chaque appareil ---

pub fn lire_choix(dossier: &Path) -> BTreeMap<String, Mode> {
    lire(&dossier.join(FICHIER_CHOIX))
}

/// Garde le choix de l'appareil et rend le mode qui sera appliqué (et la raison d'un repli)
pub fn choisir(
    dossier: &Path,
    appareil: &str,
    mode: Mode,
) -> Result<(Mode, Option<String>), String> {
    let mut choix = lire_choix(dossier);
    choix.insert(appareil.to_owned(), mode);
    ecrire_json(&dossier.join(FICHIER_CHOIX), &choix)?;
    Ok(lire_etat_ecran(dossier).appliquer(mode))
}

/// Oublie le choix d'un appareil retiré
pub fn oublier(dossier: &Path, appareil: &str) -> Result<(), String> {
    let mut choix = lire_choix(dossier);
    if choix.remove(appareil).is_some() {
        ecrire_json(&dossier.join(FICHIER_CHOIX), &choix)?;
    }
    Ok(())
}

/// Mode choisi par l'appareil, Éteint sans choix
pub fn choix_de(dossier: &Path, appareil: Option<&str>) -> Mode {
    appareil
        .and_then(|a| lire_choix(dossier).get(a).copied())
        .unwrap_or(Mode::Eteint)
}

// --- Ce que l'écran sait faire ---

/// Fichier de ce que l'écran sait faire (sa date dit s'il a changé)
pub fn chemin_etat_ecran(dossier: &Path) -> PathBuf {
    dossier.join(FICHIER_ETAT)
}

pub fn lire_etat_ecran(dossier: &Path) -> EtatEcran {
    lire(&dossier.join(FICHIER_ETAT))
}

pub fn ecrire_etat_ecran(dossier: &Path, etat: &EtatEcran) -> Result<(), String> {
    ecrire_json(&dossier.join(FICHIER_ETAT), etat)
}

// --- Session en cours ---

pub fn lire_session(dossier: &Path) -> Session {
    lire(&dossier.join(FICHIER_SESSION))
}

pub fn ecrire_session(dossier: &Path, session: &Session) -> Result<(), String> {
    ecrire_json(&dossier.join(FICHIER_SESSION), session)
}

#[cfg(windows)]
mod signal {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent,
    };
    use windows::core::PCWSTR;

    fn large(texte: &str) -> Vec<u16> {
        texte.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Crée l'événement (service) : système et administrateurs seulement, réarmement automatique
    pub fn creer() -> Result<HANDLE, String> {
        let sddl = large("D:P(A;;GA;;;SY)(A;;GA;;;BA)");
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: texte terminé par un zéro ; descripteur libéré ci-dessous.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(|e| format!("droits de l'événement de session : {e}"))?;
        let attributs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let nom = large(super::SIGNAL_SESSION);
        // SAFETY: nom terminé par un zéro ; attributs valides pendant l'appel.
        let r = unsafe { CreateEventW(Some(&attributs), false, false, PCWSTR(nom.as_ptr())) };
        // SAFETY: descripteur alloué par ConvertString…, libéré une fois.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        r.map_err(|e| format!("événement de session : {e}"))
    }

    /// Prévient le service (s'il tourne) : sans lui, rien à faire
    pub fn envoyer() {
        let nom = large(super::SIGNAL_SESSION);
        // SAFETY: nom terminé par un zéro ; handle fermé ci-dessous.
        if let Ok(h) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(nom.as_ptr())) } {
            // SAFETY: handle ouvert ci-dessus.
            unsafe {
                let _ = SetEvent(h);
                let _ = CloseHandle(h);
            }
        }
    }
}

#[cfg(windows)]
pub use signal::{creer as creer_signal, envoyer as signaler};

#[cfg(test)]
mod tests {
    use super::*;

    fn etat(pilote: bool, ecrans_pc: u32) -> EtatEcran {
        EtatEcran {
            pilote,
            ecrans_pc,
            largeur: 2560,
            hauteur: 1440,
            ..Default::default()
        }
    }

    #[test]
    fn seule_une_fin_reussie_evite_le_second_retrait() -> Result<(), String> {
        let mut session: super::Session =
            serde_json::from_str(r#"{"active":false}"#).map_err(|e| e.to_string())?;
        assert!(!session.restauration_confirmee());
        session.active = true;
        session.connexions.insert("Tablette".into(), 42);
        session.cloturer(false);
        assert!(!session.restauration_confirmee());
        session.cloturer(true);
        assert!(session.restauration_confirmee());
        assert_eq!(session.connexions.get("Tablette"), Some(&42));
        session.active = true;
        assert!(!session.restauration_confirmee());
        Ok(())
    }

    #[test]
    fn reconnexion_change_de_cadence_ou_de_definition() {
        let ancien = "1920 × 1080 à 120 Hz";
        let nouveau = "1920 × 1080 à 240 Hz";
        let mut session = super::Session {
            active: true,
            definition: Some(ancien.into()),
            ..Default::default()
        };
        for mode in [Mode::Eteint, Mode::Cote, Mode::Meme] {
            session.mode = Some(mode);
            assert!(!session.doit_recreer_sortie(ancien));
            assert!(session.doit_recreer_sortie(nouveau));
            assert!(session.doit_recreer_sortie("2560 × 1440 à 120 Hz"));
        }
        session.mode = Some(Mode::Telquel);
        assert!(!session.doit_recreer_sortie(nouveau));
        session.mode = Some(Mode::Eteint);
        session.active = false;
        assert!(!session.doit_recreer_sortie(nouveau));
    }

    #[test]
    fn modes_selon_le_pc() {
        let e = etat(true, 1);
        assert_eq!(e.possibilite(Mode::Eteint), Possibilite::Possible);
        assert_eq!(e.possibilite(Mode::Cote), Possibilite::Possible);
        assert_eq!(e.possibilite(Mode::Meme), Possibilite::Possible);
        assert_eq!(e.possibilite(Mode::Telquel), Possibilite::Possible);
        assert_eq!(e.definition().as_deref(), Some("2560 × 1440"));

        let sans_ecran = etat(true, 0);
        assert_eq!(sans_ecran.possibilite(Mode::Eteint), Possibilite::Possible);
        for m in [Mode::Cote, Mode::Meme, Mode::Telquel] {
            assert_eq!(sans_ecran.possibilite(m), Possibilite::AucunEcran);
        }

        let sans_pilote = etat(false, 1);
        assert_eq!(
            sans_pilote.possibilite(Mode::Eteint),
            Possibilite::Impossible
        );
        assert_eq!(sans_pilote.possibilite(Mode::Cote), Possibilite::Impossible);
        assert_eq!(sans_pilote.possibilite(Mode::Meme), Possibilite::Impossible);
        assert_eq!(
            sans_pilote.possibilite(Mode::Telquel),
            Possibilite::Possible
        );
    }

    #[test]
    fn repli_avec_sa_raison() {
        assert_eq!(etat(true, 1).appliquer(Mode::Cote), (Mode::Cote, None));
        assert_eq!(etat(true, 1).appliquer(Mode::Meme), (Mode::Meme, None));
        let (m, raison) = etat(false, 1).appliquer(Mode::Meme);
        assert_eq!(m, Mode::Telquel);
        assert_eq!(raison.as_deref(), Some("écran virtuel non installé"));
        let (m, raison) = etat(true, 0).appliquer(Mode::Telquel);
        assert_eq!(m, Mode::Eteint);
        assert_eq!(raison.as_deref(), Some("aucun écran branché au PC"));
        let (m, _) = etat(false, 1).appliquer(Mode::Eteint);
        assert_eq!(m, Mode::Telquel);
    }

    #[test]
    fn json_des_modes() {
        let texte = serde_json::to_string(&etat(true, 1).modes()).expect("json");
        assert_eq!(
            texte,
            r#"{"eteint":"possible","cote":"possible","meme":"possible","telquel":"possible"}"#
        );
        assert_eq!(Mode::depuis("telquel"), Some(Mode::Telquel));
        assert_eq!(Mode::depuis("autre"), None);
    }

    #[test]
    fn choix_gardes_par_appareil() {
        let d = std::env::temp_dir().join(format!("accio-choix-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dossier");
        assert_eq!(choix_de(&d, Some("iPhone")), Mode::Eteint);
        ecrire_etat_ecran(&d, &etat(true, 1)).expect("état");
        assert_eq!(
            choisir(&d, "iPhone", Mode::Cote).expect("choix"),
            (Mode::Cote, None)
        );
        assert_eq!(
            choisir(&d, "iPhone 2", Mode::Meme).expect("choix").0,
            Mode::Meme
        );
        assert_eq!(choix_de(&d, Some("iPhone")), Mode::Cote);
        assert_eq!(choix_de(&d, Some("iPhone 2")), Mode::Meme);
        assert_eq!(choix_de(&d, None), Mode::Eteint);
        oublier(&d, "iPhone").expect("oubli");
        assert_eq!(choix_de(&d, Some("iPhone")), Mode::Eteint);
        assert!(!d.join("choix-ecran.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
