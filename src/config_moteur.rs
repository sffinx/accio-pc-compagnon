//! Configuration du moteur de streaming, écrite par le service avant chaque lancement.
//!
//! Le moteur est `accio-pc-moteur.exe`, compilé par `outils/construire-moteur.ps1` depuis le
//! source de Sunshine v2026.914.233613, noms remplacés (voir `moteur/LISEZMOI.md`). Ses noms de
//! réglages sont ceux d'origine. Tout ce qu'il lit est dans un dossier réservé au système et
//! aux administrateurs (`ProgramData\Accio PC\Moteur` en production), écrit en atomique :
//! - `moteur.conf` : ses réglages, donnés en argument au lancement ;
//! - `applis.json` : une seule appli, « Bureau » (l'appli iPhone prend la seule appli du PC) ;
//! - `identifiants.dpapi` : port, utilisateur et mot de passe aléatoires de son interface
//!   d'administration, chiffrés par DPAPI (clé de la machine), pour le service ;
//! - ses propres fichiers : accès haché (`acces.json`), appareils appairés (`etat.json`),
//!   certificat et clé, journal (`moteur.log`).
//!
//! Réglages qui comptent (raisons dans `texte_config`) : port de base choisi par `ports`,
//! administration réservée au PC, flux chiffré même sur le réseau local (le pont réseau arrive
//! par la boucle locale), aucune icône de notification, aucun réglage d'écran du moteur (les
//! commandes de session du compagnon s'en chargent), carte et encodeur choisis d'après le
//! matériel (`Materiel::carte_encodeur`, la même carte que l'écran virtuel).
//!
//! Le moteur lit sa config dans la page de code ANSI et coupe une ligne au premier `#` : chaque
//! valeur doit être en ASCII, sans `#` ni retour à la ligne, sinon la config est refusée.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::materiel::{Fabricant, Materiel};

/// Exécutable du moteur, dans son dossier (`engine`)
pub const EXECUTABLE: &str = "accio-pc-moteur.exe";
pub const FICHIER_CONFIG: &str = "moteur.conf";
pub const FICHIER_APPLIS: &str = "applis.json";
pub const FICHIER_IDENTIFIANTS: &str = "identifiants.dpapi";
/// Utilisateur et mot de passe haché de l'interface d'administration, écrits par le moteur
pub const FICHIER_ACCES: &str = "acces.json";
/// Appareils appairés, écrits par le moteur
pub const FICHIER_ETAT: &str = "etat.json";
pub const CERTIFICAT: &str = "certificat.pem";
/// Clé privée du moteur, chiffrée par DPAPI avec la clé de la machine (correctif
/// `moteur/correctifs/04-cle-dpapi.patch` : le moteur la lit et la crée ainsi ; voir `identite`)
pub const CLE: &str = "cle.dpapi";
/// Clé en clair des installations d'avant le chiffrement : chiffrée puis effacée par `preparer`
pub const CLE_EN_CLAIR: &str = "cle.pem";
pub const JOURNAL: &str = "moteur.log";
/// Nom de l'unique appli : l'appli iPhone lance « Desktop » s'il existe, sinon la seule appli
pub const NOM_APPLI: &str = "Bureau";

/// Identifiants de l'interface d'administration du moteur (chiffrés dans `identifiants.dpapi`)
#[derive(Serialize, Deserialize, Clone)]
pub struct Identifiants {
    pub port: u16,
    pub utilisateur: String,
    pub mot_de_passe: String,
    /// Dossier de configuration du moteur (certificat, journal)
    pub config: PathBuf,
}

/// Encodeur du moteur et carte qui encode
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encodage {
    /// Nom de l'encodeur pour le moteur (`encoder`) ; aucun : le moteur les essaie tous
    pub encodeur: Option<&'static str>,
    /// Description DXGI de la carte (`adapter_name`) ; aucune : carte par défaut du moteur
    pub carte: Option<String>,
}

impl Encodage {
    /// D'après le matériel : la carte de l'encodeur (`Materiel::carte_encodeur`, la même que
    /// celle du pilote d'écran) et son encodeur matériel ; sans carte connue, encodage logiciel.
    /// Si l'encodeur choisi ne marche pas (carte trop ancienne, pilote absent), le moteur essaie
    /// lui-même les autres, logiciel compris (vérifié dans son code, `video.cpp`).
    pub fn depuis(materiel: &Materiel) -> Self {
        match materiel.carte_encodeur() {
            Some(carte) => Encodage {
                encodeur: Some(match carte.fabricant {
                    Fabricant::Nvidia => "nvenc",
                    Fabricant::Amd => "amdvce",
                    Fabricant::Intel => "quicksync",
                    Fabricant::Autre => "software",
                }),
                carte: Some(carte.nom.clone()),
            },
            None => Encodage {
                encodeur: Some("software"),
                carte: None,
            },
        }
    }

    /// Pour le journal : « nvenc sur NVIDIA GeForce RTX 3070 »
    pub fn resume(&self) -> String {
        match (self.encodeur, &self.carte) {
            (None, _) => "encodeur choisi par le moteur".into(),
            (Some(e), Some(c)) => format!("{e} sur {c}"),
            (Some(e), None) => format!("{e} (aucune carte avec encodeur connu)"),
        }
    }
}

/// Ce dont dépend la config
pub struct Reglages<'a> {
    /// Port de base (`ports::base`)
    pub base: u16,
    /// `accio-pc.exe` : commandes de début et de fin de session
    pub compagnon: &'a Path,
    /// Dossier de configuration du moteur
    pub dossier: &'a Path,
    pub encodage: &'a Encodage,
    /// Journal détaillé (service d'essai : il note chaque étape d'un appairage)
    pub detaille: bool,
}

/// Valeur acceptée par le moteur : ASCII, ni `#` (commentaire), ni retour à la ligne
fn valeur(nom: &str, texte: &str) -> Result<String, String> {
    if texte.is_empty() || !texte.is_ascii() || texte.contains(['#', '\r', '\n']) {
        return Err(format!(
            "{nom} : « {texte} » refusé par le moteur (ASCII seulement, sans # ni retour à la ligne)"
        ));
    }
    Ok(texte.to_owned())
}

fn chemin(nom: &str, p: &Path) -> Result<String, String> {
    valeur(nom, &p.to_string_lossy())
}

/// Texte de `moteur.conf`
pub fn texte_config(r: &Reglages) -> Result<String, String> {
    texte_selon_mode(r, false)
}

pub fn texte_config_autonome(r: &Reglages) -> Result<String, String> {
    texte_selon_mode(r, true)
}

fn texte_selon_mode(r: &Reglages, autonome: bool) -> Result<String, String> {
    // Le moteur résout les chemins relatifs dans le dossier du .conf (correctif 08).
    let fichier = |nom: &str| {
        if autonome {
            Ok(nom.to_owned())
        } else {
            chemin(nom, &r.dossier.join(nom))
        }
    };
    let mut lignes = vec![
        "# Accio PC : réglages du moteur, réécrits par le service à chaque lancement.".to_owned(),
        format!("port = {}", r.base),
        // Administration réservée à ce PC ; flux chiffré partout : le pont réseau relaie par la
        // boucle locale, que le moteur compte comme réseau local
        "origin_web_ui_allowed = pc".into(),
        "lan_encryption_mode = 2".into(),
        "wan_encryption_mode = 2".into(),
        "upnp = disabled".into(),
        "address_family = ipv4".into(),
        // Rien de visible : ni icône de notification (et donc aucune notification), ni annonce
        // de nouvelle version ; le nom annoncé sur le réseau reste celui du PC (par défaut)
        "system_tray = disabled".into(),
        "notify_pre_releases = disabled".into(),
        "locale = fr".into(),
        format!(
            "min_log_level = {}",
            if r.detaille { "debug" } else { "info" }
        ),
        // L'écran de chaque session est fait par le compagnon : le moteur ne garde aucun réglage
        // d'écran en attente (un autre Sunshine du PC de développement rallumait tous les écrans
        // en n'arrivant pas à annuler le sien)
        "dd_configuration_option = disabled".into(),
    ];
    if autonome {
        lignes.extend([
            "controller = disabled".into(),
            "keyboard = enabled".into(),
            "mouse = enabled".into(),
        ]);
    } else {
        let compagnon = chemin("compagnon", r.compagnon)?;
        let commande = |action: &str| format!("\"{compagnon}\" session-ecran {action}");
        let session = serde_json::json!([{
            "do": commande("debut"), "undo": commande("fin"), "elevated": true,
        }]);
        lignes.push(format!("global_prep_cmd = {session}"));
    }
    if let Some(encodeur) = r.encodage.encodeur {
        lignes.push(format!("encoder = {encodeur}"));
    }
    if let Some(carte) = &r.encodage.carte {
        lignes.push(format!("adapter_name = {}", valeur("carte", carte)?));
    }
    if r.encodage.encodeur == Some("nvenc") {
        lignes.extend([
            // Réglages du profil téléphone validé (bureau et films, peu de données) : qualité
            // par bit plutôt que latence minimale
            "nvenc_preset = 4".to_owned(),
            "nvenc_twopass = quarter_res".into(),
            "nvenc_spatial_aq = enabled".into(),
            // Gels du pilote signalés avec la planification matérielle quand la mémoire vidéo
            // est presque pleine
            "nvenc_realtime_hags = disabled".into(),
            // Carte à pleine puissance pendant le flux : profil « Accio PC » du pilote NVIDIA,
            // pour accio-pc-moteur.exe seulement
            "nvenc_latency_over_power = enabled".into(),
            // Sinon le moteur change un réglage global du pilote NVIDIA (pour toutes les
            // applis) le temps de son exécution
            "nvenc_opengl_vulkan_on_dxgi = disabled".into(),
        ]);
    }
    lignes.extend([
        // Correction d'erreurs au minimum, comme le profil téléphone : pas de surcoût de données
        "fec_percentage = 1".to_owned(),
        // Manette : pilote libre ViGEmBus s'il est installé (pas le pilote sous licence payante
        // du moteur) ; aucun pilote audio tiers installé par le moteur
        "gamepad_driver = vigembus".into(),
        "gamepad = x360".into(),
        "install_steam_audio_drivers = disabled".into(),
        format!("file_apps = {}", fichier(FICHIER_APPLIS)?),
        format!("credentials_file = {}", fichier(FICHIER_ACCES)?),
        format!("file_state = {}", fichier(FICHIER_ETAT)?),
        format!("cert = {}", fichier(CERTIFICAT)?),
        format!("pkey = {}", fichier(CLE)?),
        format!("log_path = {}", fichier(JOURNAL)?),
    ]);
    Ok(lignes.join("\r\n") + "\r\n")
}

/// Texte de `applis.json` : la seule appli, le bureau (sans image : celle par défaut du moteur,
/// neutre)
pub fn texte_applis() -> String {
    let applis = serde_json::json!({ "env": {}, "apps": [{ "name": NOM_APPLI }] });
    format!("{applis:#}\n")
}

/// Écrit `octets` dans `chemin` sans jamais laisser un fichier à moitié écrit : fichier
/// temporaire voisin, écrit jusqu'au disque, puis renommé par-dessus l'ancien
pub fn ecrire_atomique(chemin: &Path, octets: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let mut nom = chemin.as_os_str().to_owned();
    nom.push(".tmp");
    let temporaire = PathBuf::from(nom);
    let ecrire = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&temporaire)?;
        f.write_all(octets)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temporaire, chemin)
    };
    ecrire().map_err(|e| {
        let _ = std::fs::remove_file(&temporaire);
        format!("{} : {e}", chemin.display())
    })
}

/// Écrit seulement si le contenu change. Rend vrai s'il a été écrit.
fn ecrire_si_change(chemin: &Path, texte: &str) -> Result<bool, String> {
    if std::fs::read(chemin).is_ok_and(|actuel| actuel == texte.as_bytes()) {
        return Ok(false);
    }
    ecrire_atomique(chemin, texte.as_bytes()).map(|()| true)
}

/// Texte aléatoire de lettres et de chiffres (aucun caractère que la ligne de commande du
/// moteur pourrait lire autrement)
fn aleatoire(longueur: usize) -> Result<String, String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut texte = String::with_capacity(longueur);
    while texte.len() < longueur {
        let mut octets = [0u8; 64];
        getrandom::fill(&mut octets).map_err(|e| format!("aléa du système indisponible : {e}"))?;
        // Rejet au-delà du dernier multiple de 62 : chaque caractère également probable
        for o in octets.iter().filter(|&&o| usize::from(o) < 248) {
            if texte.len() < longueur {
                texte.push(char::from(ALPHABET[usize::from(*o) % ALPHABET.len()]));
            }
        }
    }
    Ok(texte)
}

#[cfg(windows)]
pub use windows_impl::{
    Parametres, Preparation, dechiffrer_machine, lire_identifiants, preparer, preparer_autonome,
};

#[cfg(all(windows, test))]
pub(crate) use windows_impl::chiffrer_machine;

#[cfg(windows)]
mod windows_impl {
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN,
        CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    use super::*;

    /// Lié aux identifiants chiffrés : un autre secret DPAPI de la machine ne s'y substitue pas
    const ENTROPIE: &[u8] = b"Accio PC, identifiants du moteur";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DELAI_CREDS: Duration = Duration::from_secs(30);

    pub struct Parametres<'a> {
        /// Dossier de `accio-pc-moteur.exe`
        pub moteur: &'a Path,
        /// Fichier des identifiants chiffrés ; la config du moteur est dans son dossier
        pub identifiants: &'a Path,
        pub base: u16,
        /// `accio-pc.exe`
        pub compagnon: &'a Path,
        /// Journal détaillé du moteur (service d'essai)
        pub detaille: bool,
    }

    pub struct Preparation {
        /// `moteur.conf`, à donner au moteur
        pub config: PathBuf,
        pub identifiants: Identifiants,
        /// Pour le journal du service : port, encodeur, carte, ce qui a été écrit
        pub resume: String,
    }

    /// Écrit la config du moteur et crée ses identifiants s'il n'en a pas. Sous le compte
    /// système (service) ; le parent du dossier de config doit exister.
    pub fn preparer(p: &Parametres) -> Result<Preparation, String> {
        preparer_mode(p, false)
    }

    pub fn preparer_autonome(p: &Parametres) -> Result<Preparation, String> {
        preparer_mode(p, true)
    }

    fn preparer_mode(p: &Parametres, autonome: bool) -> Result<Preparation, String> {
        let dossier = p
            .identifiants
            .parent()
            .ok_or("dossier des identifiants du moteur absent")?;
        if autonome {
            std::fs::create_dir_all(dossier)
                .map_err(|e| format!("Dossier du moteur du compte : {e}"))?;
        } else {
            if let Some(parent) = dossier.parent() {
                crate::dossiers::proteger(parent, crate::dossiers::SYSTEME)?;
            }
            crate::dossiers::proteger(dossier, crate::dossiers::SYSTEME)?;
        }
        let exe = p.moteur.join(EXECUTABLE);
        if !exe.is_file() {
            return Err(format!("{} absent", exe.display()));
        }

        let mut notes = Vec::new();
        // Matériel illisible : config sans carte ni encodeur, le moteur choisit lui-même
        let encodage = match crate::materiel::detecter() {
            Ok(m) => Encodage::depuis(&m),
            Err(e) => {
                notes.push(format!("matériel illisible ({e}), choix laissé au moteur"));
                Encodage {
                    encodeur: None,
                    carte: None,
                }
            }
        };
        let reglages = Reglages {
            base: p.base,
            compagnon: p.compagnon,
            dossier,
            encodage: &encodage,
            detaille: p.detaille,
        };
        let texte = if autonome {
            texte_config_autonome(&reglages)
        } else {
            texte_config(&reglages)
        }?;
        let config = dossier.join(FICHIER_CONFIG);
        if ecrire_si_change(&config, &texte)? {
            notes.push("config écrite".into());
        }
        ecrire_si_change(&dossier.join(FICHIER_APPLIS), &texte_applis())?;
        if chiffrer_cle_en_clair(dossier)? {
            notes.push("clé du moteur chiffrée".into());
        }

        let identifiants = match lire_identifiants(p.identifiants) {
            Ok(mut i) if dossier.join(FICHIER_ACCES).is_file() => {
                if i.port != p.base || i.config != dossier {
                    i.port = p.base;
                    i.config = dossier.to_path_buf();
                    ecrire_identifiants(p.identifiants, &i)?;
                    notes.push("identifiants mis à jour".into());
                }
                i
            }
            lus => {
                if let Err(e) = lus
                    && p.identifiants.exists()
                {
                    notes.push(format!("identifiants illisibles ({e}), recréés"));
                }
                let i = creer_identifiants(&exe, &config, p.base, dossier)?;
                ecrire_identifiants(p.identifiants, &i)?;
                notes.push("identifiants créés".into());
                i
            }
        };
        let resume = format!(
            "port {}, {}{}",
            p.base,
            encodage.resume(),
            if notes.is_empty() {
                String::new()
            } else {
                format!(" ; {}", notes.join(", "))
            }
        );
        Ok(Preparation {
            config,
            identifiants,
            resume,
        })
    }

    /// Clé du moteur laissée en clair par une version d'avant (`cle.pem`) : chiffrée dans
    /// `cle.dpapi`, puis effacée. Le certificat ne change pas : les appareils appairés le
    /// reconnaissent toujours. Rend vrai si une clé a été chiffrée.
    fn chiffrer_cle_en_clair(dossier: &Path) -> Result<bool, String> {
        let ancienne = dossier.join(CLE_EN_CLAIR);
        let nouvelle = dossier.join(CLE);
        if !ancienne.is_file() {
            return Ok(false);
        }
        let pem =
            std::fs::read(&ancienne).map_err(|e| format!("lecture de l'ancienne clé : {e}"))?;
        if !nouvelle.exists() {
            let chiffre = chiffrer_machine(&pem, crate::identite::ENTROPIE_CLE)?;
            ecrire_atomique(&nouvelle, &chiffre)?;
        }
        // Une reprise après interruption ne doit jamais effacer la seule clé utilisable.
        let chiffre =
            std::fs::read(&nouvelle).map_err(|e| format!("relecture de la clé chiffrée : {e}"))?;
        let relue = dechiffrer_machine(&chiffre, crate::identite::ENTROPIE_CLE)
            .map_err(|e| format!("vérification de la clé chiffrée : {e}"))?;
        if relue != pem {
            return Err(
                "Migration interrompue : les deux clés diffèrent ; ancienne clé conservée.".into(),
            );
        }
        std::fs::remove_file(&ancienne).map_err(|e| format!("{} : {e}", ancienne.display()))?;
        Ok(true)
    }

    /// Utilisateur et mot de passe aléatoires, donnés au moteur (`--creds`, qui les garde
    /// hachés dans `acces.json`)
    fn creer_identifiants(
        exe: &Path,
        config: &Path,
        port: u16,
        dossier: &Path,
    ) -> Result<Identifiants, String> {
        let i = Identifiants {
            port,
            utilisateur: format!("accio{}", aleatoire(8)?),
            mot_de_passe: aleatoire(32)?,
            config: dossier.to_path_buf(),
        };
        let _ = std::fs::remove_file(dossier.join(FICHIER_ACCES));
        let mut enfant = Command::new(exe)
            .arg(config)
            .args(["--creds", &i.utilisateur, &i.mot_de_passe])
            .current_dir(exe.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("{} --creds : {e}", exe.display()))?;
        let debut = Instant::now();
        let statut = loop {
            match enfant.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if debut.elapsed() < DELAI_CREDS => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                Ok(None) => {
                    let _ = enfant.kill();
                    let _ = enfant.wait();
                    return Err(format!(
                        "le moteur n'a pas enregistré ses identifiants en {} s",
                        DELAI_CREDS.as_secs()
                    ));
                }
                Err(e) => return Err(format!("attente du moteur : {e}")),
            }
        };
        if !statut.success() || !dossier.join(FICHIER_ACCES).is_file() {
            return Err(format!(
                "le moteur n'a pas enregistré ses identifiants ({statut})"
            ));
        }
        Ok(i)
    }

    fn ecrire_identifiants(chemin: &Path, i: &Identifiants) -> Result<(), String> {
        let json = serde_json::to_vec(i).map_err(|e| e.to_string())?;
        ecrire_atomique(chemin, &chiffrer_machine(&json, ENTROPIE)?)
    }

    /// Lit les identifiants chiffrés (service, ou essais avec droits d'administrateur)
    pub fn lire_identifiants(chemin: &Path) -> Result<Identifiants, String> {
        let chiffre = std::fs::read(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
        let json = dechiffrer_machine(&chiffre, ENTROPIE)
            .map_err(|e| format!("{} : {e}", chemin.display()))?;
        serde_json::from_slice(&json).map_err(|e| format!("{} : {e}", chemin.display()))
    }

    fn blob(octets: &[u8]) -> Result<CRYPT_INTEGER_BLOB, String> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(octets.len()).map_err(|_| "données trop grandes")?,
            pbData: octets.as_ptr().cast_mut(),
        })
    }

    /// Copie le résultat de DPAPI puis libère sa mémoire
    fn prendre(sortie: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: tampon de `cbData` octets alloué par DPAPI, lu une fois puis libéré.
        let octets =
            unsafe { std::slice::from_raw_parts(sortie.pbData, sortie.cbData as usize).to_vec() };
        // SAFETY: tampon alloué par LocalAlloc dans DPAPI.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sortie.pbData.cast())));
        }
        octets
    }

    /// Chiffre par DPAPI avec la clé de la machine. `entropie` lie le résultat à son usage : un
    /// autre secret DPAPI de la machine ne peut pas lui être substitué.
    pub fn chiffrer_machine(clair: &[u8], entropie: &[u8]) -> Result<Vec<u8>, String> {
        let entree = blob(clair)?;
        let entropie = blob(entropie)?;
        let mut sortie = CRYPT_INTEGER_BLOB::default();
        // SAFETY: blobs valides pendant l'appel (ils empruntent `clair` et l'entropie) ; sortie
        // allouée par DPAPI, libérée par `prendre`.
        unsafe {
            CryptProtectData(
                &entree,
                PCWSTR::null(),
                Some(&entropie),
                None,
                None,
                CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN,
                &mut sortie,
            )
        }
        .map_err(|e| format!("chiffrement DPAPI : {e}"))?;
        Ok(prendre(sortie))
    }

    /// Déchiffre ce qu'a chiffré [`chiffrer_machine`] avec la même entropie
    pub fn dechiffrer_machine(chiffre: &[u8], entropie: &[u8]) -> Result<Vec<u8>, String> {
        let entree = blob(chiffre)?;
        let entropie = blob(entropie)?;
        let mut sortie = CRYPT_INTEGER_BLOB::default();
        // SAFETY: idem.
        unsafe {
            CryptUnprotectData(
                &entree,
                None,
                Some(&entropie),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut sortie,
            )
        }
        .map_err(|e| format!("déchiffrement DPAPI : {e}"))?;
        Ok(prendre(sortie))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dpapi_aller_retour_et_entropie() {
            let clair = br#"{"port":48889}"#;
            let chiffre = chiffrer_machine(clair, ENTROPIE).expect("chiffrement");
            assert!(!chiffre.windows(clair.len()).any(|w| w == clair));
            assert_eq!(
                dechiffrer_machine(&chiffre, ENTROPIE).expect("déchiffrement"),
                clair
            );
            // Sans la même entropie, refus
            let entree = blob(&chiffre).expect("blob");
            let mut sortie = CRYPT_INTEGER_BLOB::default();
            // SAFETY: blob valide pendant l'appel ; aucune sortie à libérer en cas d'échec.
            let r = unsafe {
                CryptUnprotectData(
                    &entree,
                    None,
                    None,
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut sortie,
                )
            };
            assert!(r.is_err());
        }

        #[test]
        fn identifiants_chiffres_relus() {
            let d = std::env::temp_dir().join(format!("accio-identifiants-{}", std::process::id()));
            std::fs::create_dir_all(&d).expect("dossier");
            let chemin = d.join(FICHIER_IDENTIFIANTS);
            let i = Identifiants {
                port: 48889,
                utilisateur: "accioABCDEFGH".into(),
                mot_de_passe: aleatoire(32).expect("aléa"),
                config: d.clone(),
            };
            ecrire_identifiants(&chemin, &i).expect("écriture");
            let brut = std::fs::read(&chemin).expect("lecture");
            assert!(!String::from_utf8_lossy(&brut).contains(&i.mot_de_passe));
            let relus = lire_identifiants(&chemin).expect("relecture");
            assert_eq!(
                (
                    relus.port,
                    relus.utilisateur,
                    relus.mot_de_passe,
                    relus.config
                ),
                (i.port, i.utilisateur, i.mot_de_passe, i.config)
            );
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn cle_en_clair_chiffree_puis_effacee() {
            let d = std::env::temp_dir().join(format!("accio-cle-{}", std::process::id()));
            std::fs::create_dir_all(&d).expect("dossier");
            let pem = b"-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\n";
            std::fs::write(d.join(CLE_EN_CLAIR), pem).expect("clé en clair");
            assert!(chiffrer_cle_en_clair(&d).expect("migration"));
            assert!(!d.join(CLE_EN_CLAIR).exists());
            let chiffre = std::fs::read(d.join(CLE)).expect("clé chiffrée");
            assert!(!String::from_utf8_lossy(&chiffre).contains("PRIVATE KEY"));
            // Même entropie que le moteur (`04-cle-dpapi.patch`) et que `identite`
            assert_eq!(
                dechiffrer_machine(&chiffre, crate::identite::ENTROPIE_CLE).expect("déchiffrement"),
                pem
            );
            // Rien à faire ensuite
            assert!(!chiffrer_cle_en_clair(&d).expect("migration"));
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn migration_conserve_la_cle_si_la_copie_chiffree_differe() {
            let d = std::env::temp_dir().join(format!("accio-cle-conflit-{}", std::process::id()));
            std::fs::create_dir_all(&d).expect("dossier");
            let pem = b"cle historique";
            std::fs::write(d.join(CLE_EN_CLAIR), pem).expect("ancienne clé");
            for chiffre in [
                b"copie corrompue".to_vec(),
                chiffrer_machine(b"autre cle", crate::identite::ENTROPIE_CLE).expect("chiffrement"),
            ] {
                std::fs::write(d.join(CLE), chiffre).expect("copie chiffrée");
                assert!(chiffrer_cle_en_clair(&d).is_err());
                assert_eq!(
                    std::fs::read(d.join(CLE_EN_CLAIR)).expect("clé gardée"),
                    pem
                );
            }
            std::fs::write(
                d.join(CLE),
                chiffrer_machine(pem, crate::identite::ENTROPIE_CLE).expect("chiffrement"),
            )
            .expect("copie identique");
            assert!(chiffrer_cle_en_clair(&d).expect("migration reprise"));
            assert!(!d.join(CLE_EN_CLAIR).exists());
            std::fs::remove_dir_all(&d).expect("nettoyage");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materiel::{Carte, VersionWindows};

    fn carte(nom: &str, fabricant: Fabricant, mo: u64) -> Carte {
        Carte {
            nom: nom.into(),
            fabricant,
            memoire_video_mo: mo,
            encodeur_attendu: fabricant.encodeur_attendu(),
        }
    }

    fn materiel(cartes: Vec<Carte>) -> Materiel {
        Materiel {
            windows: VersionWindows {
                majeure: 10,
                mineure: 0,
                build: 26100,
            },
            windows_11: true,
            cartes,
            ecrans: vec![],
        }
    }

    fn reglages_essai(encodage: &Encodage) -> String {
        texte_config(&Reglages {
            base: 48889,
            compagnon: Path::new(r"C:\Program Files\Accio PC\accio-pc.exe"),
            dossier: Path::new(r"C:\ProgramData\Accio PC\Moteur"),
            encodage,
            detaille: false,
        })
        .expect("config")
    }

    fn valeur_de<'a>(texte: &'a str, cle: &str) -> Option<&'a str> {
        texte
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{cle} = ")))
    }

    #[test]
    fn encodeur_selon_la_carte() {
        let hybride = materiel(vec![
            carte("Intel(R) UHD Graphics", Fabricant::Intel, 128),
            carte(
                "NVIDIA GeForce RTX 4060 Laptop GPU",
                Fabricant::Nvidia,
                8000,
            ),
        ]);
        assert_eq!(
            Encodage::depuis(&hybride),
            Encodage {
                encodeur: Some("nvenc"),
                carte: Some("NVIDIA GeForce RTX 4060 Laptop GPU".into())
            }
        );
        let amd = materiel(vec![carte("AMD Radeon RX 7600", Fabricant::Amd, 8000)]);
        assert_eq!(Encodage::depuis(&amd).encodeur, Some("amdvce"));
        let intel = materiel(vec![carte("Intel(R) Arc(TM) A380", Fabricant::Intel, 6000)]);
        assert_eq!(Encodage::depuis(&intel).encodeur, Some("quicksync"));
        // Aucune carte connue (machine virtuelle, rendu logiciel) : encodage logiciel
        let aucune = materiel(vec![carte(
            "Microsoft Basic Render Driver",
            Fabricant::Autre,
            0,
        )]);
        assert_eq!(
            Encodage::depuis(&aucune),
            Encodage {
                encodeur: Some("software"),
                carte: None
            }
        );
        assert_eq!(
            Encodage::depuis(&materiel(vec![])).encodeur,
            Some("software")
        );
    }

    #[test]
    fn config_attendue() {
        let nvidia = Encodage {
            encodeur: Some("nvenc"),
            carte: Some("NVIDIA GeForce RTX 3070".into()),
        };
        let t = reglages_essai(&nvidia);
        for (cle, attendu) in [
            ("port", "48889"),
            ("origin_web_ui_allowed", "pc"),
            ("min_log_level", "info"),
            ("lan_encryption_mode", "2"),
            ("wan_encryption_mode", "2"),
            ("upnp", "disabled"),
            ("address_family", "ipv4"),
            ("system_tray", "disabled"),
            ("dd_configuration_option", "disabled"),
            ("encoder", "nvenc"),
            ("adapter_name", "NVIDIA GeForce RTX 3070"),
            ("nvenc_opengl_vulkan_on_dxgi", "disabled"),
            ("file_apps", r"C:\ProgramData\Accio PC\Moteur\applis.json"),
            ("cert", r"C:\ProgramData\Accio PC\Moteur\certificat.pem"),
            ("pkey", r"C:\ProgramData\Accio PC\Moteur\cle.dpapi"),
            ("log_path", r"C:\ProgramData\Accio PC\Moteur\moteur.log"),
        ] {
            assert_eq!(valeur_de(&t, cle), Some(attendu), "{cle}");
        }
        // Jamais de nom pour le moteur : celui du PC
        assert_eq!(valeur_de(&t, "accio_name"), None);
        // Commandes de session : JSON valide, élevées, chemin du compagnon entre guillemets
        let session: serde_json::Value =
            serde_json::from_str(valeur_de(&t, "global_prep_cmd").expect("global_prep_cmd"))
                .expect("JSON");
        assert_eq!(
            session[0]["do"],
            r#""C:\Program Files\Accio PC\accio-pc.exe" session-ecran debut"#
        );
        assert_eq!(
            session[0]["undo"],
            r#""C:\Program Files\Accio PC\accio-pc.exe" session-ecran fin"#
        );
        assert_eq!(session[0]["elevated"], true);
        // Aucun # hors de la ligne de titre : le moteur couperait la ligne
        assert!(t.lines().skip(1).all(|l| !l.contains('#')));

        // AMD : ni réglage NVENC, ni carte NVIDIA
        let amd = reglages_essai(&Encodage {
            encodeur: Some("amdvce"),
            carte: Some("AMD Radeon RX 7600".into()),
        });
        assert_eq!(valeur_de(&amd, "encoder"), Some("amdvce"));
        assert!(!amd.contains("nvenc_"));
        // Logiciel : aucune carte imposée
        let logiciel = reglages_essai(&Encodage {
            encodeur: Some("software"),
            carte: None,
        });
        assert_eq!(valeur_de(&logiciel, "adapter_name"), None);
        // Matériel illisible : ni encodeur ni carte, le moteur choisit
        let libre = reglages_essai(&Encodage {
            encodeur: None,
            carte: None,
        });
        assert_eq!(valeur_de(&libre, "encoder"), None);
    }

    #[test]
    fn valeurs_refusees_par_le_moteur() {
        let encodage = Encodage {
            encodeur: Some("nvenc"),
            carte: None,
        };
        for compagnon in [
            r"C:\Program Files\C#\accio-pc.exe",
            r"C:\Données\accio-pc.exe",
        ] {
            let r = texte_config(&Reglages {
                base: 48889,
                compagnon: Path::new(compagnon),
                dossier: Path::new(r"C:\ProgramData\Accio PC\Moteur"),
                encodage: &encodage,
                detaille: false,
            });
            assert!(r.is_err(), "{compagnon}");
        }
    }

    #[test]
    fn autonome_garde_ecran_physique_et_entrees_utilisateur() {
        let t = texte_config_autonome(&Reglages {
            base: 48889,
            compagnon: Path::new("inutilisé"),
            dossier: Path::new("."),
            encodage: &Encodage {
                encodeur: None,
                carte: None,
            },
            detaille: false,
        })
        .expect("configuration du compte");
        assert_eq!(valeur_de(&t, "dd_configuration_option"), Some("disabled"));
        assert_eq!(valeur_de(&t, "controller"), Some("disabled"));
        assert_eq!(valeur_de(&t, "keyboard"), Some("enabled"));
        assert_eq!(valeur_de(&t, "mouse"), Some("enabled"));
        assert_eq!(valeur_de(&t, "file_apps"), Some(FICHIER_APPLIS));
        assert_eq!(valeur_de(&t, "global_prep_cmd"), None);
        assert_eq!(valeur_de(&t, "lan_encryption_mode"), Some("2"));
        assert_eq!(valeur_de(&t, "origin_web_ui_allowed"), Some("pc"));
    }

    #[test]
    fn une_seule_appli_bureau() {
        let v: serde_json::Value = serde_json::from_str(&texte_applis()).expect("JSON");
        assert_eq!(v["apps"].as_array().map(Vec::len), Some(1));
        assert_eq!(v["apps"][0]["name"], NOM_APPLI);
        assert!(v["apps"][0].get("image-path").is_none());
    }

    #[test]
    fn aleatoire_alphanumerique() {
        let a = aleatoire(32).expect("aléa");
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|o| o.is_ascii_alphanumeric()));
        assert_ne!(a, aleatoire(32).expect("aléa"));
    }

    #[test]
    fn ecriture_atomique() {
        let d = std::env::temp_dir().join(format!("accio-atomique-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dossier");
        let f = d.join(FICHIER_CONFIG);
        ecrire_atomique(&f, b"un").expect("écriture");
        assert!(ecrire_si_change(&f, "deux").expect("écriture"));
        assert!(!ecrire_si_change(&f, "deux").expect("écriture"));
        assert_eq!(std::fs::read_to_string(&f).expect("lecture"), "deux");
        assert!(!d.join("moteur.conf.tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
